//! Handles one message of a client.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::SystemTime;

use stun::agent::*;
use stun::attributes::*;
use stun::error_code::*;
use stun::fingerprint::*;
use stun::message::*;
use stun::textattrs::*;
use stun::uattrs::*;
use stun::xoraddr::*;
use tokio::time::Duration;
use webrtc_util::Conn;

use super::integrity::Integrity;
use super::Context;
use crate::engine::allocation::manager::{CreateError, NewAllocation};
use crate::engine::auth::*;
use crate::engine::error::*;
use crate::engine::observer::{Ended, LoginFailure, Refusal};
use crate::engine::proto::chandata::ChannelData;
use crate::engine::proto::channum::ChannelNumber;
use crate::engine::proto::data::Data;
use crate::engine::proto::evenport::EvenPort;
use crate::engine::proto::lifetime::*;
use crate::engine::proto::peeraddr::PeerAddress;
use crate::engine::proto::relayaddr::RelayedAddress;
use crate::engine::proto::reqfamily::{RequestedAddressFamily, REQUESTED_FAMILY_IPV4};
use crate::engine::proto::reqtrans::RequestedTransport;
use crate::engine::proto::rsrvtoken::ReservationToken;
use crate::engine::proto::*;

/// The longest an allocation lives without a refresh
/// (RFC 8656 section 7.2 recommends an hour).
pub(crate) const MAXIMUM_ALLOCATION_LIFETIME: Duration = Duration::from_secs(3600);

/// Handles one message that `src_addr` sent to the listener of `ctx`.
pub(crate) async fn handle(ctx: &Context, src_addr: SocketAddr, buff: &[u8]) -> Result<()> {
    let request = Request { ctx, src_addr };
    if ChannelData::is_channel_data(buff) {
        request.handle_channel_data(buff).await
    } else if is_stun_datagram(buff) {
        match decode_stun_datagram(buff)? {
            Some(m) => request.process_message(&m).await,
            None => Ok(()),
        }
    } else {
        Ok(())
    }
}

/// A request that passed the checks of [`Request::authenticate_request`].
struct Authenticated {
    username: String,
    integrity: Integrity,
    /// When the credentials run out, if they do.
    valid_until: Option<SystemTime>,
}

/// One message of a client, and what answering it needs.
struct Request<'a> {
    ctx: &'a Context,
    src_addr: SocketAddr,
}

impl Request<'_> {
    async fn process_message(&self, m: &Message) -> Result<()> {
        if m.typ.class == CLASS_INDICATION {
            match m.typ.method {
                METHOD_SEND => {
                    if self.reject_unknown_attributes(m, None).await? {
                        return Ok(());
                    }
                    self.handle_send_indication(m).await
                }
                _ => Err(Error::ErrUnexpectedClass),
            }
        } else if m.typ.class == CLASS_REQUEST {
            match m.typ.method {
                METHOD_ALLOCATE => self.handle_allocate_request(m).await,
                METHOD_REFRESH => self.handle_refresh_request(m).await,
                METHOD_CREATE_PERMISSION => self.handle_create_permission_request(m).await,
                METHOD_CHANNEL_BIND => self.handle_channel_bind_request(m).await,
                METHOD_BINDING => self.handle_binding_request(m).await,
                _ => Ok(()),
            }
        } else {
            Err(Error::ErrUnexpectedClass)
        }
    }

    /// Checks the credentials of a request (RFC 8489 section 9.2.4) and
    /// answers it if they are missing or wrong.
    ///
    /// The nonce is looked at before the password: checking it is cheap,
    /// and only a client that receives what is sent to its address has a
    /// good one. So requests from made-up addresses cost next to nothing
    /// and cannot get anybody else's address paused.
    async fn authenticate_request(
        &self,
        m: &Message,
        calling_method: Method,
    ) -> Result<Option<Authenticated>> {
        if !m.contains(ATTR_MESSAGE_INTEGRITY) && !m.contains(ATTR_MESSAGE_INTEGRITY_SHA256) {
            self.challenge(m, calling_method, CODE_UNAUTHORIZED).await?;
            return Ok(None);
        }
        let mut nonce = Nonce::new(ATTR_NONCE, String::new());
        let mut username = Username::new(ATTR_USERNAME, String::new());
        let mut realm = Realm::new(ATTR_REALM, String::new());
        if nonce.get_from(m).is_err() || username.get_from(m).is_err() || realm.get_from(m).is_err()
        {
            self.respond_unverified(m, CODE_BAD_REQUEST).await?;
            return Ok(None);
        }
        let algorithms = m.get(ATTR_PASSWORD_ALGORITHMS).ok();
        let algorithm = m.get(ATTR_PASSWORD_ALGORITHM).ok();
        let negotiated = algorithms.is_some() || algorithm.is_some();
        let supported = self.ctx.auth_handler.password_algorithms();
        let advertised = password_algorithms_value(&supported);
        let password_algorithm = algorithm
            .as_ref()
            .and_then(|value| {
                (value.len() == 4 && value[2..] == [0, 0])
                    .then(|| u16::from_be_bytes([value[0], value[1]]))
            })
            .unwrap_or(1);
        if negotiated
            && (algorithms.as_deref() != Some(advertised.as_slice())
                || algorithm.is_none()
                || !supported.contains(&password_algorithm)
                || algorithm
                    .as_ref()
                    .is_some_and(|value| value.len() != 4 || value[2..] != [0, 0]))
        {
            self.respond_unverified(m, CODE_BAD_REQUEST).await?;
            return Ok(None);
        }
        if realm.text != self.ctx.realm {
            self.challenge(m, calling_method, CODE_UNAUTHORIZED).await?;
            return Ok(None);
        }
        let guard = &self.ctx.guard;
        if !guard.nonces.is_valid(&nonce.text, self.src_addr.ip()) {
            self.challenge(m, calling_method, CODE_STALE_NONCE).await?;
            return Ok(None);
        }
        let allocation = self.ctx.manager.get(self.src_addr);
        // An allocation keeps the key it was made with: its client stays
        // logged in whatever happens to logins from its address meanwhile.
        let cached = allocation.as_ref().and_then(|a| {
            if a.username() == username.text {
                let keys = a.auth_keys.lock().unwrap_or_else(|p| p.into_inner());
                keys.get(&password_algorithm)
                    .map(|key| (key.clone(), a.valid_until))
            } else {
                None
            }
        });
        let (key, valid_until) = match cached {
            Some(cached) => cached,
            None => {
                if guard.logins.paused(self.src_addr.ip()) {
                    self.challenge(m, calling_method, CODE_UNAUTHORIZED).await?;
                    return Ok(None);
                }
                match self
                    .ctx
                    .auth_handler
                    .key(&username.text, &self.ctx.realm, password_algorithm)
                {
                    Ok(found) => (found.key, found.valid_until),
                    Err(error) => {
                        let why = match error {
                            AuthError::Expired => LoginFailure::ExpiredCredentials,
                            _ => LoginFailure::UnknownUser,
                        };
                        self.login_failed(&username.text, why);
                        self.challenge(m, calling_method, CODE_UNAUTHORIZED).await?;
                        return Ok(None);
                    }
                }
            }
        };
        let mut integrity = Integrity {
            key,
            password_algorithm,
            sha256: m.contains(ATTR_MESSAGE_INTEGRITY_SHA256),
        };
        if integrity.check(m).is_err() {
            self.login_failed(&username.text, LoginFailure::WrongPassword);
            self.challenge(m, calling_method, CODE_UNAUTHORIZED).await?;
            return Ok(None);
        }
        integrity.sha256 = negotiated;
        if calling_method == METHOD_ALLOCATE && forbidden_tunnel(self.src_addr.ip()) {
            self.respond_error(m, CODE_FORBIDDEN, Some(integrity))
                .await?;
            return Ok(None);
        }
        if calling_method != METHOD_ALLOCATE {
            match allocation {
                None => {
                    self.respond_error(m, CODE_ALLOC_MISMATCH, Some(integrity))
                        .await?;
                    return Ok(None);
                }
                Some(a) if a.username() != username.text => {
                    self.respond_error(m, CODE_WRONG_CREDENTIALS, Some(integrity))
                        .await?;
                    return Ok(None);
                }
                _ => {}
            }
        }
        if self.reject_unknown_attributes(m, Some(&integrity)).await? {
            return Ok(None);
        }
        Ok(Some(Authenticated {
            username: username.text,
            integrity,
            valid_until,
        }))
    }

    /// Counts a failed login and tells the observer.
    fn login_failed(&self, username: &str, why: LoginFailure) {
        let paused = self.ctx.guard.logins.failed(self.src_addr.ip());
        self.ctx
            .manager
            .observer()
            .login_failed(self.src_addr, username, why, paused);
    }

    /// Sends an answer to a request whose sender is not known to be who it
    /// says. Over UDP anybody can put anybody's address on a request, so
    /// one address only gets so many of these per second: nobody can have
    /// this server send a flood to somebody else.
    async fn send_unverified(&self, msg: Message) -> Result<()> {
        if !self.ctx.connection_oriented && !self.ctx.guard.answers.allow(self.src_addr.ip()) {
            return Ok(());
        }
        build_and_send(&self.ctx.conn, self.src_addr, msg).await
    }

    async fn respond_unverified(&self, m: &Message, code: ErrorCode) -> Result<()> {
        let response = build_msg(
            m.transaction_id,
            MessageType::new(m.typ.method, CLASS_ERROR_RESPONSE),
            vec![Box::new(ErrorCodeAttribute {
                code,
                reason: vec![],
            })],
        )?;
        self.send_unverified(response).await
    }

    async fn reject_unknown_attributes(
        &self,
        m: &Message,
        integrity: Option<&Integrity>,
    ) -> Result<bool> {
        let known = [
            ATTR_USERNAME,
            ATTR_REALM,
            ATTR_NONCE,
            ATTR_MESSAGE_INTEGRITY,
            ATTR_MESSAGE_INTEGRITY_SHA256,
            ATTR_PASSWORD_ALGORITHM,
            ATTR_CHANNEL_NUMBER,
            ATTR_LIFETIME,
            ATTR_XOR_PEER_ADDRESS,
            ATTR_DATA,
            ATTR_EVEN_PORT,
            ATTR_REQUESTED_TRANSPORT,
            ATTR_RESERVATION_TOKEN,
            ATTR_REQUESTED_ADDRESS_FAMILY,
        ];
        let mut unknown: Vec<AttrType> = m
            .attributes
            .0
            .iter()
            .filter(|a| a.typ.required() && !known.contains(&a.typ))
            .map(|a| a.typ)
            .collect();
        unknown.sort_by_key(|a| a.0);
        unknown.dedup();
        if unknown.is_empty() {
            return Ok(false);
        }
        if m.typ.class == CLASS_REQUEST {
            let response = {
                let mut attrs: Vec<Box<dyn Setter>> = vec![
                    Box::new(ErrorCodeAttribute {
                        code: CODE_UNKNOWN_ATTRIBUTE,
                        reason: vec![],
                    }),
                    Box::new(UnknownAttributes(unknown)),
                ];
                if let Some(integrity) = integrity {
                    attrs.push(Box::new(integrity.clone()));
                }
                build_msg(
                    m.transaction_id,
                    MessageType::new(m.typ.method, CLASS_ERROR_RESPONSE),
                    attrs,
                )?
            };
            if integrity.is_some() {
                build_and_send(&self.ctx.conn, self.src_addr, response).await?;
            } else {
                self.send_unverified(response).await?;
            }
        }
        Ok(true)
    }

    async fn respond_error(
        &self,
        m: &Message,
        code: ErrorCode,
        integrity: Option<Integrity>,
    ) -> Result<()> {
        let response = {
            let mut attrs: Vec<Box<dyn Setter>> = vec![Box::new(ErrorCodeAttribute {
                code,
                reason: vec![],
            })];
            if let Some(integrity) = integrity {
                attrs.push(Box::new(integrity));
            }
            build_msg(
                m.transaction_id,
                MessageType::new(m.typ.method, CLASS_ERROR_RESPONSE),
                attrs,
            )?
        };
        build_and_send(&self.ctx.conn, self.src_addr, response).await
    }

    /// Asks the client to log in (401), or to log in again with a new
    /// nonce (438).
    async fn challenge(
        &self,
        m: &Message,
        calling_method: Method,
        response_code: ErrorCode,
    ) -> Result<()> {
        // Before the answer is built: a flood of requests should cost as
        // little as possible.
        if !self.ctx.connection_oriented && !self.ctx.guard.answers.allow(self.src_addr.ip()) {
            return Ok(());
        }
        let nonce = self.ctx.guard.nonces.issue(self.src_addr.ip());
        let msg = build_msg(
            m.transaction_id,
            MessageType::new(calling_method, CLASS_ERROR_RESPONSE),
            vec![
                Box::new(ErrorCodeAttribute {
                    code: response_code,
                    reason: vec![],
                }),
                Box::new(Nonce::new(ATTR_NONCE, nonce)),
                Box::new(Realm::new(ATTR_REALM, self.ctx.realm.clone())),
                Box::new(PasswordAlgorithms(
                    self.ctx.auth_handler.password_algorithms(),
                )),
            ],
        )?;
        build_and_send(&self.ctx.conn, self.src_addr, msg).await
    }

    async fn handle_binding_request(&self, m: &Message) -> Result<()> {
        if self.reject_unknown_attributes(m, None).await? {
            return Ok(());
        }
        let msg = build_msg(
            m.transaction_id,
            BINDING_SUCCESS,
            vec![
                Box::new(XorMappedAddress {
                    ip: self.src_addr.ip(),
                    port: self.src_addr.port(),
                }),
                Box::new(FINGERPRINT),
            ],
        )?;
        self.send_unverified(msg).await
    }

    async fn refuse(&self, m: &Message, refusal: Refusal, integrity: Integrity) -> Result<()> {
        let code = match refusal {
            Refusal::Quota => CODE_ALLOC_QUOTA_REACHED,
            Refusal::Capacity => CODE_INSUFFICIENT_CAPACITY,
        };
        self.respond_error(m, code, Some(integrity)).await
    }

    /// RFC 8656 section 7.2, with one configured relay address family.
    async fn handle_allocate_request(&self, m: &Message) -> Result<()> {
        let Some(Authenticated {
            username,
            integrity,
            valid_until,
        }) = self.authenticate_request(m, METHOD_ALLOCATE).await?
        else {
            return Ok(());
        };
        let manager = &self.ctx.manager;
        if let Some(allocation) = manager.get(self.src_addr) {
            let cached = allocation
                .allocate_response
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(response) = cached {
                if response.transaction_id == m.transaction_id && allocation.username() == username
                {
                    self.ctx.conn.send_to(&response.raw, self.src_addr).await?;
                    return Ok(());
                }
            }
            return self
                .respond_error(m, CODE_ALLOC_MISMATCH, Some(integrity))
                .await;
        }
        let mut transport = RequestedTransport::default();
        if transport.get_from(m).is_err() {
            return self
                .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                .await;
        }
        if transport.protocol != PROTO_UDP {
            return self
                .respond_error(m, CODE_UNSUPPORTED_TRANS_PROTO, Some(integrity))
                .await;
        }
        let has_token = m.contains(ATTR_RESERVATION_TOKEN);
        let has_family = m.contains(ATTR_REQUESTED_ADDRESS_FAMILY);
        let additional = m.get(AttrType(0x8000)).ok();
        let has_even = m.contains(ATTR_EVEN_PORT);
        let mut even = EvenPort::default();
        let mut token = ReservationToken::default();
        let mut family = REQUESTED_FAMILY_IPV4;
        if (has_token && (has_even || has_family || additional.is_some()))
            || (has_family && additional.is_some())
            || (has_even && even.get_from(m).is_err())
            || (has_token && token.get_from(m).is_err())
            || (m.contains(ATTR_LIFETIME) && m.get(ATTR_LIFETIME)?.len() != 4)
            || additional
                .as_ref()
                .is_some_and(|value| value.len() != 4 || value[0] != 2)
            || (additional.is_some() && has_even && even.reserve_port)
        {
            return self
                .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                .await;
        }
        if has_family {
            if m.get(ATTR_REQUESTED_ADDRESS_FAMILY)?.len() != 4 {
                return self
                    .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                    .await;
            }
            if family.get_from(m).is_err() {
                return self
                    .respond_error(m, CODE_ADDR_FAMILY_NOT_SUPPORTED, Some(integrity))
                    .await;
            }
        }
        let mut use_ipv4 = family == REQUESTED_FAMILY_IPV4;
        if additional.is_some() && !manager.supports_family(true) {
            use_ipv4 = false;
        }
        if !has_token && !manager.supports_family(use_ipv4) {
            return self
                .respond_error(m, CODE_ADDR_FAMILY_NOT_SUPPORTED, Some(integrity))
                .await;
        }
        // The credentials may run out any moment.
        let lifetime = crate::engine::allocation::Allocation::allowed_lifetime(
            valid_until,
            allocation_lifetime(m).max(DEFAULT_LIFETIME),
        );
        if lifetime.is_zero() {
            self.login_failed(&username, LoginFailure::ExpiredCredentials);
            return self.challenge(m, METHOD_ALLOCATE, CODE_UNAUTHORIZED).await;
        }
        // Before a socket is opened for it.
        if let Err(refusal) = manager.observer().admit(self.src_addr, &username) {
            return self.refuse(m, refusal, integrity).await;
        }
        let (relay, reserved) = if has_token {
            let Some(relay) = manager.take_reserved_relay(&token.0).await else {
                return self
                    .respond_error(m, CODE_INSUFFICIENT_CAPACITY, Some(integrity))
                    .await;
            };
            (relay, None)
        } else {
            let result = if has_even {
                manager
                    .allocate_even_relay(self.src_addr, use_ipv4, even.reserve_port)
                    .await
            } else {
                manager
                    .allocate_relay(self.src_addr, use_ipv4)
                    .await
                    .map(|relay| (relay, None))
            };
            match result {
                Ok(result) => result,
                Err(err) => {
                    log::debug!("no relay for {}: {err}", self.src_addr);
                    return self
                        .respond_error(m, CODE_INSUFFICIENT_CAPACITY, Some(integrity))
                        .await;
                }
            }
        };
        let created = manager
            .create(NewAllocation {
                client: self.src_addr,
                turn_socket: Arc::clone(&self.ctx.conn),
                lifetime,
                username,
                valid_until,
                relay,
            })
            .await;
        let allocation = match created {
            Ok(allocation) => allocation,
            Err(CreateError::Refused(refusal)) => return self.refuse(m, refusal, integrity).await,
            Err(CreateError::Failed(err)) => return Err(err),
        };
        {
            let mut keys = allocation
                .auth_keys
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            keys.insert(integrity.password_algorithm, integrity.key.clone());
            // The other algorithms too, so the client can switch later.
            for algorithm in self.ctx.auth_handler.password_algorithms() {
                if algorithm == integrity.password_algorithm {
                    continue;
                }
                if let Ok(found) =
                    self.ctx
                        .auth_handler
                        .key(allocation.username(), &self.ctx.realm, algorithm)
                {
                    keys.insert(algorithm, found.key);
                }
            }
        }
        let relay_addr = allocation.relay_addr();
        let msg = {
            let mut attrs: Vec<Box<dyn Setter>> = vec![
                Box::new(RelayedAddress {
                    ip: relay_addr.ip(),
                    port: relay_addr.port(),
                }),
                Box::new(Lifetime(lifetime)),
                Box::new(XorMappedAddress {
                    ip: self.src_addr.ip(),
                    port: self.src_addr.port(),
                }),
            ];
            if let Some(token) = reserved {
                attrs.push(Box::new(ReservationToken(token)));
            }
            if additional.is_some() {
                // This allocation stores one relay socket. Report capacity, rather
                // than an unsupported family, when a custom generator supports both.
                let code = if manager.supports_family(!use_ipv4) {
                    CODE_INSUFFICIENT_CAPACITY
                } else {
                    CODE_ADDR_FAMILY_NOT_SUPPORTED
                };
                attrs.push(Box::new(AddressError {
                    family: if use_ipv4 { 2 } else { 1 },
                    code,
                }));
            }
            attrs.push(Box::new(integrity));
            build_msg(
                m.transaction_id,
                MessageType::new(METHOD_ALLOCATE, CLASS_SUCCESS_RESPONSE),
                attrs,
            )?
        };
        *allocation
            .allocate_response
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(msg.clone());
        build_and_send(&self.ctx.conn, self.src_addr, msg).await
    }

    async fn handle_refresh_request(&self, m: &Message) -> Result<()> {
        let Some(Authenticated { integrity, .. }) =
            self.authenticate_request(m, METHOD_REFRESH).await?
        else {
            return Ok(());
        };
        let manager = &self.ctx.manager;
        let allocation = manager
            .get(self.src_addr)
            .ok_or(Error::ErrNoAllocationFound)?;
        if m.contains(ATTR_LIFETIME) && m.get(ATTR_LIFETIME)?.len() != 4 {
            return self
                .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                .await;
        }
        if m.contains(ATTR_REQUESTED_ADDRESS_FAMILY) {
            let mut family = RequestedAddressFamily::default();
            if family.get_from(m).is_err() {
                return self
                    .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                    .await;
            }
            if (family == REQUESTED_FAMILY_IPV4) != allocation.relay_addr().is_ipv4() {
                return self
                    .respond_error(m, CODE_PEER_ADDR_FAMILY_MISMATCH, Some(integrity))
                    .await;
            }
        }
        let wanted = allocation_lifetime(m);
        // An allocation made with time-limited credentials ends with them.
        let lifetime =
            crate::engine::allocation::Allocation::allowed_lifetime(allocation.valid_until, wanted);
        if lifetime.is_zero() {
            let why = if wanted.is_zero() {
                Ended::Released
            } else {
                Ended::Expired
            };
            manager.end(&allocation, why).await;
        } else {
            allocation.refresh(lifetime);
        }
        let response = build_msg(
            m.transaction_id,
            MessageType::new(METHOD_REFRESH, CLASS_SUCCESS_RESPONSE),
            vec![Box::new(Lifetime(lifetime)), Box::new(integrity)],
        )?;
        build_and_send(&self.ctx.conn, self.src_addr, response).await
    }

    async fn handle_create_permission_request(&self, m: &Message) -> Result<()> {
        let Some(Authenticated { integrity, .. }) = self
            .authenticate_request(m, METHOD_CREATE_PERMISSION)
            .await?
        else {
            return Ok(());
        };
        let a = self
            .ctx
            .manager
            .get(self.src_addr)
            .ok_or(Error::ErrNoAllocationFound)?;
        let mut peers = Vec::new();
        for attr in &m.attributes.0 {
            if attr.typ != ATTR_XOR_PEER_ADDRESS {
                continue;
            }
            let mut peer_message = Message::new();
            peer_message.transaction_id = m.transaction_id;
            peer_message.add(ATTR_XOR_PEER_ADDRESS, &attr.value);
            let mut peer = PeerAddress::default();
            if peer.get_from(&peer_message).is_err() {
                return self
                    .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                    .await;
            }
            if peer.ip.is_ipv4() != a.relay_addr().is_ipv4() {
                return self
                    .respond_error(m, CODE_PEER_ADDR_FAMILY_MISMATCH, Some(integrity))
                    .await;
            }
            if forbidden_tunnel(peer.ip) {
                return self.respond_error(m, CODE_FORBIDDEN, Some(integrity)).await;
            }
            peers.push(peer.ip);
        }
        if peers.is_empty() {
            return self
                .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                .await;
        }
        if a.add_permissions(&peers).is_err() {
            return self
                .respond_error(m, CODE_INSUFFICIENT_CAPACITY, Some(integrity))
                .await;
        }
        let msg = build_msg(
            m.transaction_id,
            MessageType::new(METHOD_CREATE_PERMISSION, CLASS_SUCCESS_RESPONSE),
            vec![Box::new(integrity)],
        )?;
        build_and_send(&self.ctx.conn, self.src_addr, msg).await
    }

    async fn handle_send_indication(&self, m: &Message) -> Result<()> {
        let a = self
            .ctx
            .manager
            .get(self.src_addr)
            .ok_or(Error::ErrNoAllocationFound)?;

        if m.contains(ATTR_DONT_FRAGMENT) {
            return Ok(());
        }
        let mut data_attr = Data::default();
        data_attr.get_from(m)?;

        let mut peer_address = PeerAddress::default();
        peer_address.get_from(m)?;

        if peer_address.ip.is_ipv4() != a.relay_addr().is_ipv4() {
            return Ok(());
        }
        if forbidden_tunnel(peer_address.ip) {
            return Ok(());
        }
        if !a.has_permission(peer_address.ip) {
            return Err(Error::ErrNoPermission);
        }
        let msg_dst = SocketAddr::new(peer_address.ip, peer_address.port);
        a.relay_socket.send_to(&data_attr.0, msg_dst).await?;
        Ok(())
    }

    async fn handle_channel_bind_request(&self, m: &Message) -> Result<()> {
        let Some(Authenticated { integrity, .. }) =
            self.authenticate_request(m, METHOD_CHANNEL_BIND).await?
        else {
            return Ok(());
        };
        let allocation = self
            .ctx
            .manager
            .get(self.src_addr)
            .ok_or(Error::ErrNoAllocationFound)?;
        let mut channel = ChannelNumber::default();
        let mut peer = PeerAddress::default();
        if channel.get_from(m).is_err() || !channel.valid() || peer.get_from(m).is_err() {
            return self
                .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                .await;
        }
        if peer.ip.is_ipv4() != allocation.relay_addr().is_ipv4() {
            return self
                .respond_error(m, CODE_PEER_ADDR_FAMILY_MISMATCH, Some(integrity))
                .await;
        }
        if forbidden_tunnel(peer.ip) {
            return self.respond_error(m, CODE_FORBIDDEN, Some(integrity)).await;
        }
        match allocation.bind_channel(
            channel,
            SocketAddr::new(peer.ip, peer.port),
            self.ctx.channel_bind_timeout,
        ) {
            Ok(()) => {}
            Err(Error::ErrTooManyPeers) => {
                return self
                    .respond_error(m, CODE_INSUFFICIENT_CAPACITY, Some(integrity))
                    .await;
            }
            Err(_) => {
                return self
                    .respond_error(m, CODE_BAD_REQUEST, Some(integrity))
                    .await;
            }
        }
        let response = build_msg(
            m.transaction_id,
            MessageType::new(METHOD_CHANNEL_BIND, CLASS_SUCCESS_RESPONSE),
            vec![Box::new(integrity)],
        )?;
        build_and_send(&self.ctx.conn, self.src_addr, response).await
    }

    /// Data for a peer the client has bound a channel to
    /// (`buff` passed [`ChannelData::is_channel_data`]).
    async fn handle_channel_data(&self, buff: &[u8]) -> Result<()> {
        let a = self
            .ctx
            .manager
            .get(self.src_addr)
            .ok_or(Error::ErrNoAllocationFound)?;
        let number = ChannelNumber(u16::from_be_bytes([buff[0], buff[1]]));
        let length = usize::from(u16::from_be_bytes([buff[2], buff[3]]));
        let data = buff
            .get(4..4 + length)
            .ok_or(Error::ErrBadChannelDataLength)?;
        let peer = a.channel_peer(number).ok_or(Error::ErrNoSuchChannelBind)?;
        a.relay_socket.send_to(data, peer).await?;
        Ok(())
    }
}

/// Identify STUN framing; callers must still decode and validate the complete datagram.
fn is_stun_datagram(data: &[u8]) -> bool {
    data.first().is_some_and(|first| first & 0xc0 == 0)
}

fn decode_stun_datagram(data: &[u8]) -> Result<Option<Message>> {
    let mut m = Message {
        raw: data.to_vec(),
        ..Default::default()
    };
    m.decode()?;
    if m.raw.len() != 20 + m.length as usize || !m.length.is_multiple_of(4) {
        return Ok(None);
    }
    if m.contains(ATTR_FINGERPRINT)
        && (m.attributes.0.last().map(|a| a.typ) != Some(ATTR_FINGERPRINT)
            || FINGERPRINT.check(&m).is_err())
    {
        return Ok(None);
    }
    // Attributes after MESSAGE-INTEGRITY are not authenticated and must not
    // affect permissions, lifetime or routing (RFC 8489, 9.2.4).
    if let Some(index) = m
        .attributes
        .0
        .iter()
        .position(|a| a.typ == ATTR_MESSAGE_INTEGRITY || a.typ == ATTR_MESSAGE_INTEGRITY_SHA256)
    {
        // SHA-256 integrity is the only authenticated attribute allowed
        // after legacy integrity. Keep its wire bytes for verification while
        // hiding every intervening semantic attribute from the handlers.
        let sha256 = m
            .attributes
            .0
            .iter()
            .position(|a| a.typ == ATTR_MESSAGE_INTEGRITY_SHA256);
        let last = sha256.unwrap_or(index).max(index);
        let end = 20
            + m.attributes.0[..=last]
                .iter()
                .map(|a| 4 + (a.length as usize).div_ceil(4) * 4)
                .sum::<usize>();
        m.attributes.0 = m
            .attributes
            .0
            .iter()
            .enumerate()
            .filter(|(i, _)| *i <= index || Some(*i) == sha256)
            .map(|(_, attr)| attr.clone())
            .collect();
        m.raw.truncate(end);
        m.length = (end - 20) as u32;
        m.write_length();
    }
    Ok(Some(m))
}

// RFC 8656 section 21.4 forbids relaying to Teredo and 6to4 tunnel endpoints.
fn forbidden_tunnel(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V6(ip) => {
            let segments = ip.segments();
            segments[0] == 0x2002 || (segments[0] == 0x2001 && segments[1] == 0)
        }
        _ => false,
    }
}

struct AddressError {
    family: u8,
    code: ErrorCode,
}
impl Setter for AddressError {
    fn add_to(&self, message: &mut Message) -> std::result::Result<(), stun::Error> {
        let mut value = vec![
            self.family,
            0,
            (self.code.0 / 100) as u8,
            (self.code.0 % 100) as u8,
        ];
        value.extend_from_slice(if self.code == CODE_INSUFFICIENT_CAPACITY {
            b"Insufficient Capacity"
        } else {
            b"Address Family not Supported"
        });
        message.add(AttrType(0x8001), &value);
        Ok(())
    }
}

fn password_algorithms_value(algorithms: &[u16]) -> Vec<u8> {
    algorithms
        .iter()
        .flat_map(|algorithm| {
            let bytes = algorithm.to_be_bytes();
            [bytes[0], bytes[1], 0, 0]
        })
        .collect()
}

struct PasswordAlgorithms(Vec<u16>);
impl Setter for PasswordAlgorithms {
    fn add_to(&self, message: &mut Message) -> std::result::Result<(), stun::Error> {
        message.add(
            ATTR_PASSWORD_ALGORITHMS,
            &password_algorithms_value(&self.0),
        );
        Ok(())
    }
}

pub(crate) async fn build_and_send(
    conn: &Arc<dyn Conn + Send + Sync>,
    dst: SocketAddr,
    msg: Message,
) -> Result<()> {
    let _ = conn.send_to(&msg.raw, dst).await?;
    Ok(())
}

pub(crate) fn build_msg(
    transaction_id: TransactionId,
    msg_type: MessageType,
    mut additional: Vec<Box<dyn Setter>>,
) -> Result<Message> {
    let mut attrs: Vec<Box<dyn Setter>> = vec![
        Box::new(Message {
            transaction_id,
            ..Default::default()
        }),
        Box::new(msg_type),
    ];

    attrs.append(&mut additional);

    let mut msg = Message::new();
    msg.build(&attrs)?;
    Ok(msg)
}

pub(crate) fn allocation_lifetime(m: &Message) -> Duration {
    let mut lifetime = Lifetime::default();
    if lifetime.get_from(m).is_err() {
        return DEFAULT_LIFETIME;
    }
    if lifetime.0.is_zero() {
        return Duration::ZERO;
    }
    lifetime
        .0
        .clamp(DEFAULT_LIFETIME, MAXIMUM_ALLOCATION_LIFETIME)
}
