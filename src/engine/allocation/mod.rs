pub mod five_tuple;
pub mod manager;
pub(crate) mod reservation;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

use five_tuple::*;
use stun::agent::*;
use stun::message::*;
use tokio::sync::watch;
use tokio::time::{Duration, Instant};
use webrtc_util::Conn;

use crate::engine::error::*;
use crate::engine::proto::channum::*;
use crate::engine::proto::data::*;
use crate::engine::proto::peeraddr::*;

/// Room for the largest UDP datagram.
const MAX_DATAGRAM: usize = crate::engine::proto::UDP_RECEIVE_BUFFER_SIZE;
/// The header in front of the data in a ChannelData message.
const CHANNEL_HEADER: usize = 4;

/// How long a permission lasts unless it is refreshed (RFC 8656 section 9).
pub(crate) const PERMISSION_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Information about an [`Allocation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocationInfo {
    /// Unique among the allocations of one server run.
    pub id: u64,
    /// The client, the listener it talks to, and how.
    pub five_tuple: FiveTuple,
    pub username: String,
    /// The address peers reach this allocation at.
    pub relay_addr: SocketAddr,
}

struct Channel {
    peer: SocketAddr,
    expires: Instant,
}

/// The peers an allocation may talk to. Entries carry the time they run
/// out at and are dropped when somebody next looks, so none needs a timer.
#[derive(Default)]
struct Peers {
    /// Permissions by peer address, without the port.
    permissions: HashMap<IpAddr, Instant>,
    channels: HashMap<u16, Channel>,
    /// The channel bound to each peer.
    numbers: HashMap<SocketAddr, u16>,
}

impl Peers {
    fn permitted(&self, ip: IpAddr, now: Instant) -> bool {
        self.permissions.get(&ip).is_some_and(|until| now < *until)
    }

    fn channel(&self, number: u16, now: Instant) -> Option<SocketAddr> {
        self.channels
            .get(&number)
            .filter(|c| now < c.expires)
            .map(|c| c.peer)
    }

    fn drop_expired(&mut self, now: Instant) {
        self.permissions.retain(|_, until| now < *until);
        let numbers = &mut self.numbers;
        self.channels.retain(|_, c| {
            let keep = now < c.expires;
            if !keep {
                numbers.remove(&c.peer);
            }
            keep
        });
    }
}

/// What to do with a packet that arrived at the relay address.
enum Route {
    Channel(u16),
    Indication,
    Drop,
}

/// A relay address held by one client: what it may reach and until when.
pub struct Allocation {
    pub(crate) info: AllocationInfo,
    turn_socket: Arc<dyn Conn + Send + Sync>,
    pub(crate) relay_socket: Arc<dyn Conn + Send + Sync>,
    /// The keys its client logged in with, by password algorithm.
    pub(crate) auth_keys: Mutex<HashMap<u16, Vec<u8>>>,
    /// When the credentials it was made with run out.
    pub(crate) valid_until: Option<SystemTime>,
    /// The answer to the Allocate request, for retransmissions.
    pub(crate) allocate_response: Mutex<Option<Message>>,
    peers: RwLock<Peers>,
    max_permissions: usize,
    max_channels: usize,
    /// When it ends unless refreshed; `None` once it is over.
    deadline: watch::Sender<Option<Instant>>,
    closed: AtomicBool,
}

impl Allocation {
    pub(crate) fn new(
        info: AllocationInfo,
        turn_socket: Arc<dyn Conn + Send + Sync>,
        relay_socket: Arc<dyn Conn + Send + Sync>,
        lifetime: Duration,
        valid_until: Option<SystemTime>,
        max_permissions: usize,
        max_channels: usize,
    ) -> Self {
        Self {
            info,
            turn_socket,
            relay_socket,
            auth_keys: Mutex::new(HashMap::new()),
            valid_until,
            allocate_response: Mutex::new(None),
            peers: RwLock::new(Peers::default()),
            max_permissions,
            max_channels,
            deadline: watch::Sender::new(Some(Instant::now() + lifetime)),
            closed: AtomicBool::new(false),
        }
    }

    pub fn info(&self) -> &AllocationInfo {
        &self.info
    }

    pub(crate) fn username(&self) -> &str {
        &self.info.username
    }

    pub(crate) fn relay_addr(&self) -> SocketAddr {
        self.info.relay_addr
    }

    fn peers(&self) -> std::sync::RwLockReadGuard<'_, Peers> {
        self.peers.read().unwrap_or_else(|p| p.into_inner())
    }

    fn peers_mut(&self) -> std::sync::RwLockWriteGuard<'_, Peers> {
        self.peers.write().unwrap_or_else(|p| p.into_inner())
    }

    /// The lifetime an allocation gets when its client asks for `wanted`:
    /// no longer than the credentials it was made with are good for.
    pub(crate) fn allowed_lifetime(valid_until: Option<SystemTime>, wanted: Duration) -> Duration {
        match valid_until {
            Some(until) => {
                let left = until
                    .duration_since(SystemTime::now())
                    .unwrap_or(Duration::ZERO);
                // Whole seconds, as the client is told.
                wanted.min(Duration::from_secs(left.as_secs()))
            }
            None => wanted,
        }
    }

    /// Lets the allocation live for `lifetime` from now.
    pub(crate) fn refresh(&self, lifetime: Duration) {
        let deadline = Instant::now() + lifetime;
        self.deadline.send_if_modified(|current| {
            if current.is_some() {
                *current = Some(deadline);
                true
            } else {
                false
            }
        });
    }

    /// Whether packets from `ip` may be relayed to the client.
    pub fn has_permission(&self, ip: IpAddr) -> bool {
        self.peers().permitted(ip, Instant::now())
    }

    /// Installs or refreshes the permissions for `ips`: all of them, or
    /// none if they do not fit.
    pub(crate) fn add_permissions(&self, ips: &[IpAddr]) -> Result<()> {
        let now = Instant::now();
        let mut peers = self.peers_mut();
        let mut new: Vec<IpAddr> = Vec::new();
        for ip in ips {
            if !peers.permitted(*ip, now) && !new.contains(ip) {
                new.push(*ip);
            }
        }
        if peers.permissions.len() + new.len() > self.max_permissions {
            peers.drop_expired(now);
            if peers.permissions.len() + new.len() > self.max_permissions {
                return Err(Error::ErrTooManyPeers);
            }
        }
        for ip in ips {
            peers.permissions.insert(*ip, now + PERMISSION_TIMEOUT);
        }
        Ok(())
    }

    /// Binds `number` to `peer` for `lifetime`, or refreshes that binding.
    /// A channel also is a permission for its peer.
    pub(crate) fn bind_channel(
        &self,
        number: ChannelNumber,
        peer: SocketAddr,
        lifetime: Duration,
    ) -> Result<()> {
        let now = Instant::now();
        let mut peers = self.peers_mut();
        if peers
            .channel(number.0, now)
            .is_some_and(|bound| bound != peer)
        {
            return Err(Error::ErrSameChannelDifferentPeer);
        }
        if let Some(other) = peers.numbers.get(&peer).copied() {
            if other != number.0 && peers.channel(other, now).is_some() {
                return Err(Error::ErrSameChannelDifferentPeer);
            }
        }
        let is_new = peers.channel(number.0, now).is_none();
        let needs_permission = !peers.permitted(peer.ip(), now);
        if (is_new && peers.channels.len() >= self.max_channels)
            || (needs_permission && peers.permissions.len() >= self.max_permissions)
        {
            peers.drop_expired(now);
            if (is_new && peers.channels.len() >= self.max_channels)
                || (needs_permission && peers.permissions.len() >= self.max_permissions)
            {
                return Err(Error::ErrTooManyPeers);
            }
        }
        if is_new {
            // What is left of expired bindings of this number or this peer.
            if let Some(old) = peers.channels.remove(&number.0) {
                peers.numbers.remove(&old.peer);
            }
            if let Some(old) = peers.numbers.remove(&peer) {
                peers.channels.remove(&old);
            }
            peers.numbers.insert(peer, number.0);
        }
        peers.channels.insert(
            number.0,
            Channel {
                peer,
                expires: now + lifetime,
            },
        );
        peers
            .permissions
            .insert(peer.ip(), now + PERMISSION_TIMEOUT);
        Ok(())
    }

    /// The peer `number` is bound to.
    pub fn channel_peer(&self, number: ChannelNumber) -> Option<SocketAddr> {
        self.peers().channel(number.0, Instant::now())
    }

    /// The channel bound to `peer`.
    pub fn channel_number(&self, peer: SocketAddr) -> Option<ChannelNumber> {
        let now = Instant::now();
        let peers = self.peers();
        let number = peers.numbers.get(&peer).copied()?;
        peers.channel(number, now).map(|_| ChannelNumber(number))
    }

    fn route(&self, from: SocketAddr) -> Route {
        let now = Instant::now();
        let peers = self.peers();
        if let Some(number) = peers.numbers.get(&from) {
            if peers.channel(*number, now).is_some() {
                return Route::Channel(*number);
            }
        }
        if peers.permitted(from.ip(), now) {
            Route::Indication
        } else {
            Route::Drop
        }
    }

    /// Tells the allocation to stop relaying.
    pub(crate) fn stop(&self) {
        self.deadline.send_replace(None);
    }

    /// Marks the allocation as over. `false` if it already was.
    pub(crate) fn finish(&self) -> bool {
        if self.closed.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.stop();
        true
    }

    /// Relays what arrives at the relay address to the client until the
    /// allocation is over. Returns why it ended, unless somebody else ended
    /// it.
    ///
    /// RFC 8656 section 11.6: a datagram from a peer the client has a
    /// channel for travels as ChannelData, one from a peer it has a
    /// permission for as a Data indication, anything else is dropped.
    pub(crate) async fn relay_until_over(&self) -> Option<crate::engine::observer::Ended> {
        use crate::engine::observer::Ended;

        let mut deadline_rx = self.deadline.subscribe();
        let first = (*deadline_rx.borrow_and_update())?;
        let timer = tokio::time::sleep_until(first);
        tokio::pin!(timer);
        let client = self.info.five_tuple.src_addr;
        // The data is read behind room for a ChannelData header, so that a
        // packet for a channel is sent on as it lies.
        let mut buffer = vec![0u8; CHANNEL_HEADER + MAX_DATAGRAM];
        loop {
            let (n, from) = tokio::select! {
                result = self.relay_socket.recv_from(&mut buffer[CHANNEL_HEADER..]) => match result {
                    Ok(received) => received,
                    Err(_) => return Some(Ended::RelayStopped),
                },
                () = &mut timer => return Some(Ended::Expired),
                changed = deadline_rx.changed() => {
                    if changed.is_err() {
                        return None;
                    }
                    match *deadline_rx.borrow_and_update() {
                        Some(deadline) => timer.as_mut().reset(deadline),
                        None => return None,
                    }
                    continue;
                }
            };
            match self.route(from) {
                Route::Channel(number) => {
                    buffer[..2].copy_from_slice(&number.to_be_bytes());
                    buffer[2..4].copy_from_slice(&(n as u16).to_be_bytes());
                    let _ = self
                        .turn_socket
                        .send_to(&buffer[..CHANNEL_HEADER + n], client)
                        .await;
                }
                Route::Indication => {
                    let mut msg = Message::new();
                    let built = msg.build(&[
                        Box::new(TransactionId::new()),
                        Box::new(MessageType::new(METHOD_DATA, CLASS_INDICATION)),
                        Box::new(PeerAddress {
                            ip: from.ip(),
                            port: from.port(),
                        }),
                        Box::new(Data(buffer[CHANNEL_HEADER..CHANNEL_HEADER + n].to_vec())),
                    ]);
                    if built.is_ok() {
                        let _ = self.turn_socket.send_to(&msg.raw, client).await;
                    }
                }
                Route::Drop => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::proto::PROTO_UDP;

    struct Nowhere;

    #[async_trait::async_trait]
    impl Conn for Nowhere {
        async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
            Ok(())
        }
        async fn recv(&self, _buf: &mut [u8]) -> webrtc_util::Result<usize> {
            std::future::pending().await
        }
        async fn recv_from(&self, _buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
            std::future::pending().await
        }
        async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
            Ok(buf.len())
        }
        async fn send_to(&self, buf: &[u8], _target: SocketAddr) -> webrtc_util::Result<usize> {
            Ok(buf.len())
        }
        fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
            Ok("127.0.0.1:1".parse().unwrap())
        }
        fn remote_addr(&self) -> Option<SocketAddr> {
            None
        }
        async fn close(&self) -> webrtc_util::Result<()> {
            Ok(())
        }
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    fn allocation(lifetime: Duration, max: usize) -> Allocation {
        Allocation::new(
            AllocationInfo {
                id: 1,
                five_tuple: FiveTuple {
                    protocol: PROTO_UDP,
                    src_addr: "192.0.2.7:5000".parse().unwrap(),
                    dst_addr: "203.0.113.9:3478".parse().unwrap(),
                },
                username: "alice".into(),
                relay_addr: "203.0.113.9:50000".parse().unwrap(),
            },
            Arc::new(Nowhere),
            Arc::new(Nowhere),
            lifetime,
            None,
            max,
            max,
        )
    }

    fn ip(last: u8) -> IpAddr {
        IpAddr::from([198, 51, 100, last])
    }

    #[tokio::test(start_paused = true)]
    async fn permissions_run_out_and_are_limited() {
        let a = allocation(Duration::from_secs(600), 3);
        assert!(!a.has_permission(ip(1)));
        a.add_permissions(&[ip(1), ip(2)]).unwrap();
        assert!(a.has_permission(ip(1)) && a.has_permission(ip(2)));
        // All or none.
        assert_eq!(
            a.add_permissions(&[ip(3), ip(4)]),
            Err(Error::ErrTooManyPeers)
        );
        assert!(!a.has_permission(ip(3)));
        // Refreshing takes no room; the same address twice counts once.
        a.add_permissions(&[ip(1), ip(2), ip(3), ip(3)]).unwrap();

        tokio::time::advance(PERMISSION_TIMEOUT - Duration::from_secs(1)).await;
        assert!(a.has_permission(ip(3)));
        a.add_permissions(&[ip(3)]).unwrap();
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(!a.has_permission(ip(1)));
        assert!(a.has_permission(ip(3)));
        // Expired ones make room.
        a.add_permissions(&[ip(5), ip(6)]).unwrap();
        assert_eq!(a.add_permissions(&[ip(7)]), Err(Error::ErrTooManyPeers));
    }

    #[tokio::test(start_paused = true)]
    async fn channels_bind_one_peer_each() {
        let a = allocation(Duration::from_secs(600), 2);
        let peer = |last: u8| SocketAddr::new(ip(last), 4000);
        let ten_minutes = Duration::from_secs(600);
        a.bind_channel(ChannelNumber(0x4000), peer(1), ten_minutes)
            .unwrap();
        assert_eq!(a.channel_peer(ChannelNumber(0x4000)), Some(peer(1)));
        assert_eq!(a.channel_number(peer(1)), Some(ChannelNumber(0x4000)));
        assert!(a.has_permission(ip(1)), "a channel is a permission");
        // Again: a refresh.
        a.bind_channel(ChannelNumber(0x4000), peer(1), ten_minutes)
            .unwrap();
        // The number is taken, and so is the peer.
        assert_eq!(
            a.bind_channel(ChannelNumber(0x4000), peer(2), ten_minutes),
            Err(Error::ErrSameChannelDifferentPeer)
        );
        assert_eq!(
            a.bind_channel(ChannelNumber(0x4001), peer(1), ten_minutes),
            Err(Error::ErrSameChannelDifferentPeer)
        );
        a.bind_channel(ChannelNumber(0x4001), peer(2), ten_minutes)
            .unwrap();
        assert_eq!(
            a.bind_channel(ChannelNumber(0x4002), peer(3), ten_minutes),
            Err(Error::ErrTooManyPeers)
        );
        assert!(matches!(a.route(peer(1)), Route::Channel(0x4000)));
        assert!(matches!(
            a.route(SocketAddr::new(ip(1), 9)),
            Route::Indication
        ));
        assert!(matches!(a.route(peer(9)), Route::Drop));

        // Expired bindings free their number and their peer.
        tokio::time::advance(ten_minutes + Duration::from_secs(1)).await;
        assert_eq!(a.channel_peer(ChannelNumber(0x4000)), None);
        assert_eq!(a.channel_number(peer(1)), None);
        assert!(matches!(a.route(peer(1)), Route::Drop));
        a.bind_channel(ChannelNumber(0x4000), peer(2), ten_minutes)
            .unwrap();
        a.bind_channel(ChannelNumber(0x4001), peer(1), ten_minutes)
            .unwrap();
        assert_eq!(a.channel_number(peer(2)), Some(ChannelNumber(0x4000)));
        assert_eq!(a.channel_peer(ChannelNumber(0x4001)), Some(peer(1)));
    }

    #[tokio::test(start_paused = true)]
    async fn an_allocation_ends_when_its_time_is_up_unless_refreshed() {
        use crate::engine::observer::Ended;

        let a = Arc::new(allocation(Duration::from_secs(600), 4));
        let task = tokio::spawn({
            let a = Arc::clone(&a);
            async move { a.relay_until_over().await }
        });
        tokio::time::sleep(Duration::from_secs(590)).await;
        a.refresh(Duration::from_secs(600));
        tokio::time::sleep(Duration::from_secs(590)).await;
        assert!(!task.is_finished());
        tokio::time::sleep(Duration::from_secs(11)).await;
        assert_eq!(task.await.unwrap(), Some(Ended::Expired));

        // Ended by somebody else: the task just stops.
        let a = Arc::new(allocation(Duration::from_secs(600), 4));
        let task = tokio::spawn({
            let a = Arc::clone(&a);
            async move { a.relay_until_over().await }
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(a.finish());
        assert!(!a.finish());
        assert_eq!(task.await.unwrap(), None);
        // A refresh does not bring it back.
        a.refresh(Duration::from_secs(600));
        assert_eq!(a.relay_until_over().await, None);
    }

    #[test]
    fn a_lifetime_never_outlasts_the_credentials() {
        let wanted = Duration::from_secs(600);
        assert_eq!(Allocation::allowed_lifetime(None, wanted), wanted);
        let soon = SystemTime::now() + Duration::from_secs(100);
        let allowed = Allocation::allowed_lifetime(Some(soon), wanted);
        assert!((98..=100).contains(&allowed.as_secs()), "{allowed:?}");
        let later = SystemTime::now() + Duration::from_secs(10_000);
        assert_eq!(Allocation::allowed_lifetime(Some(later), wanted), wanted);
        let past = SystemTime::now() - Duration::from_secs(5);
        assert_eq!(
            Allocation::allowed_lifetime(Some(past), wanted),
            Duration::ZERO
        );
    }
}
