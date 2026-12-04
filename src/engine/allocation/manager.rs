use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use tokio::time::Duration;
use webrtc_util::Conn;

use super::five_tuple::FiveTuple;
use super::reservation::Reservations;
use super::{Allocation, AllocationInfo};
use crate::engine::error::*;
use crate::engine::observer::{AllocationHandle, Ended, Observer, Refusal};
use crate::engine::proto::PROTO_UDP;
use crate::engine::relay::*;
use crate::engine::server::guard::Limits;

/// Why an allocation could not be created.
#[derive(Debug)]
pub(crate) enum CreateError {
    Refused(Refusal),
    Failed(Error),
}

/// What a new allocation starts with.
pub(crate) struct NewAllocation {
    pub client: SocketAddr,
    pub turn_socket: Arc<dyn Conn + Send + Sync>,
    pub lifetime: Duration,
    pub username: String,
    pub valid_until: Option<SystemTime>,
    pub relay: Relay,
}

/// Holds the allocations of one listener.
pub struct Manager {
    /// By client address.
    allocations: RwLock<HashMap<SocketAddr, Arc<Allocation>>>,
    /// The address the listener listens on.
    local_addr: SocketAddr,
    relays: Arc<dyn RelayAddressGenerator>,
    observer: Arc<dyn Observer>,
    reservations: Arc<Reservations>,
    /// Shared by all listeners of a server.
    ids: Arc<AtomicU64>,
    limits: Limits,
}

impl Manager {
    pub(crate) fn new(
        local_addr: SocketAddr,
        relays: Arc<dyn RelayAddressGenerator>,
        observer: Arc<dyn Observer>,
        reservations: Arc<Reservations>,
        ids: Arc<AtomicU64>,
        limits: Limits,
    ) -> Self {
        Self {
            allocations: RwLock::new(HashMap::new()),
            local_addr,
            relays,
            observer,
            reservations,
            ids,
            limits,
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, HashMap<SocketAddr, Arc<Allocation>>> {
        self.allocations.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<SocketAddr, Arc<Allocation>>> {
        self.allocations.write().unwrap_or_else(|p| p.into_inner())
    }

    /// The allocation of `client`.
    pub fn get(&self, client: SocketAddr) -> Option<Arc<Allocation>> {
        self.read().get(&client).cloned()
    }

    /// How many allocations there are.
    pub fn len(&self) -> usize {
        self.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn observer(&self) -> &dyn Observer {
        &*self.observer
    }

    /// Starts an allocation on `relay` and relays for it from now on.
    pub(crate) async fn create(
        self: &Arc<Self>,
        new: NewAllocation,
    ) -> std::result::Result<Arc<Allocation>, CreateError> {
        let (relay_socket, relay_addr) = new.relay;
        if new.lifetime.is_zero() || self.get(new.client).is_some() {
            let _ = relay_socket.close().await;
            return Err(CreateError::Failed(if new.lifetime.is_zero() {
                Error::ErrLifetimeZero
            } else {
                Error::ErrDupeFiveTuple
            }));
        }
        let info = AllocationInfo {
            id: self.ids.fetch_add(1, Ordering::Relaxed) + 1,
            five_tuple: FiveTuple {
                protocol: PROTO_UDP,
                src_addr: new.client,
                dst_addr: self.local_addr,
            },
            username: new.username,
            relay_addr,
        };
        let allocation = Arc::new(Allocation::new(
            info,
            new.turn_socket,
            relay_socket,
            new.lifetime,
            new.valid_until,
            self.limits.max_permissions,
            self.limits.max_channels,
        ));
        let handle = AllocationHandle {
            manager: Arc::downgrade(self),
            allocation: Arc::downgrade(&allocation),
        };
        if let Err(refusal) = self
            .observer
            .open(&allocation.info, &allocation.relay_socket, handle)
        {
            let _ = allocation.relay_socket.close().await;
            return Err(CreateError::Refused(refusal));
        }
        self.write().insert(new.client, Arc::clone(&allocation));

        let manager = Arc::downgrade(self);
        let running = Arc::clone(&allocation);
        tokio::spawn(async move {
            // `None`: somebody told it to stop.
            let why = running.relay_until_over().await.unwrap_or(Ended::Stopped);
            match manager.upgrade() {
                Some(manager) => manager.end(&running, why).await,
                None => {
                    running.finish();
                    let _ = running.relay_socket.close().await;
                }
            }
        });
        Ok(allocation)
    }

    /// Takes an allocation off the books, so that its client can get a new
    /// one. `false` if it was not on them any more.
    pub(crate) fn forget(&self, allocation: &Arc<Allocation>) -> bool {
        let mut allocations = self.write();
        let client = allocation.info.five_tuple.src_addr;
        // The client may hold a newer allocation by now.
        if allocations
            .get(&client)
            .is_some_and(|current| Arc::ptr_eq(current, allocation))
        {
            allocations.remove(&client);
            true
        } else {
            false
        }
    }

    /// Ends an allocation: takes it off the books, closes its relay socket
    /// and tells the observer. Does nothing if it already ended.
    pub(crate) async fn end(&self, allocation: &Arc<Allocation>, why: Ended) {
        self.forget(allocation);
        if !allocation.finish() {
            return;
        }
        // The observer first: once the socket is closed, its port may
        // belong to another allocation.
        self.observer
            .closed(&allocation.info, &allocation.relay_socket, why);
        let _ = allocation.relay_socket.close().await;
    }

    /// Ends every allocation.
    pub(crate) async fn close(&self) {
        let all: Vec<Arc<Allocation>> = self.write().drain().map(|(_, a)| a).collect();
        for allocation in all {
            self.end(&allocation, Ended::Shutdown).await;
        }
    }

    pub(crate) fn supports_family(&self, use_ipv4: bool) -> bool {
        self.relays.supports_family(use_ipv4)
    }

    pub(crate) async fn allocate_relay(&self, client: SocketAddr, use_ipv4: bool) -> Result<Relay> {
        self.relays.allocate_conn(client, use_ipv4, 0).await
    }

    /// A relay on an even port and, with `reserve`, the socket of the next
    /// port, kept until somebody asks for it with the token returned.
    pub(crate) async fn allocate_even_relay(
        &self,
        client: SocketAddr,
        use_ipv4: bool,
        reserve: bool,
    ) -> Result<(Relay, Option<Vec<u8>>)> {
        if reserve && self.reservations.is_full().await {
            return Err(Error::ErrNoCapacity);
        }
        for _ in 0..128 {
            let relay = self.allocate_relay(client, use_ipv4).await?;
            let port = relay.1.port();
            if port % 2 != 0 {
                let _ = relay.0.close().await;
                continue;
            }
            if !reserve {
                return Ok((relay, None));
            }
            let odd = match self.relays.allocate_conn(client, use_ipv4, port + 1).await {
                Ok(odd) => odd,
                Err(_) => {
                    let _ = relay.0.close().await;
                    continue;
                }
            };
            if odd.1.ip() != relay.1.ip() || odd.1.port() != port + 1 {
                let _ = odd.0.close().await;
                let _ = relay.0.close().await;
                continue;
            }
            let token = self.reservations.insert(odd).await;
            return Ok((relay, Some(token)));
        }
        Err(Error::ErrMaxRetriesExceeded)
    }

    pub(crate) async fn take_reserved_relay(&self, token: &[u8]) -> Option<Relay> {
        self.reservations.take(token).await
    }
}
