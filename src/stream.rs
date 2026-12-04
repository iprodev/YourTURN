//! TURN over TCP and TLS, for clients whose network blocks UDP.
//!
//! The TURN engine only speaks datagrams. This module accepts TCP (or TLS)
//! connections, cuts each byte stream into the messages TURN uses (STUN
//! messages and ChannelData frames, RFC 8656 §12.5) and hands them to the
//! engine as if they came from one datagram socket, with each client's TCP
//! address as the source. Replies go back down the right connection.
//! Relaying to peers stays UDP, as with every other TURN server.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use anyhow::Context as _;
use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::Instant;
use tokio_rustls::rustls::pki_types::pem::PemObject as _;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;
use webrtc_util::Conn;

use crate::engine::server::guard::client_group;
use crate::logging::Throttle;
use crate::relay::{Listener, Sessions};

/// Most connections served at the same time, unless the system allows
/// fewer open files.
pub const MAX_CONNECTIONS: usize = 4096;
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Relayed packets waiting to be written to one client: this many, or this
/// many bytes, whichever is less. More are dropped, like UDP packets on a
/// congested link.
const SEND_QUEUE: usize = 1024;
const SEND_QUEUE_BYTES: usize = 1 << 20;
/// Answers of the server waiting to be written to one client. They go out
/// before relayed packets, and are never dropped: a client that leaves this
/// many unread is not listening, and its connection is closed.
const CONTROL_QUEUE: usize = 128;
/// Frames read from all clients, waiting for the TURN server.
const RECEIVE_QUEUE: usize = 1024;
/// How often the TLS certificate files are looked at for a renewal.
const TLS_RELOAD_INTERVAL: Duration = Duration::from_secs(30);

/// What a listener allows.
///
/// Opening a TCP connection costs a stranger nothing, and each one costs
/// the server an open file. So a connection only stays while it is used: it
/// has to get a relay session soon (which takes the password), and keep
/// talking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Connections served at the same time.
    pub max_connections: usize,
    /// Connections without a relay session one address may hold at a time.
    /// A client gets its session a moment after connecting, so this does
    /// not limit how many people behind one address use the relay.
    pub waiting_per_ip: usize,
    /// A connection without a session is closed when no complete message
    /// arrives for this long…
    pub waiting_idle: Duration,
    /// …and in any case when it still has no session after this long.
    pub waiting_limit: Duration,
    /// A connection with a session is closed after this long without a
    /// message. Clients refresh their session well before its 10-minute
    /// lifetime ends.
    pub session_idle: Duration,
    /// How often a quiet connection checks whether its session is still
    /// there.
    pub session_check: Duration,
}

impl Limits {
    /// The limits for a process that may have `open_files` files open:
    /// connections get half of them, so relay sockets (one per session)
    /// and the other listeners always find room.
    pub fn for_open_files(open_files: Option<u64>) -> Self {
        let max_connections = match open_files {
            Some(limit) => usize::try_from(limit.saturating_sub(64) / 2)
                .unwrap_or(MAX_CONNECTIONS)
                .clamp(16, MAX_CONNECTIONS),
            None => MAX_CONNECTIONS,
        };
        Self {
            max_connections,
            waiting_per_ip: 16,
            waiting_idle: Duration::from_secs(20),
            waiting_limit: Duration::from_secs(60),
            session_idle: Duration::from_secs(11 * 60),
            session_check: Duration::from_secs(30),
        }
    }
}

/// A frame of a client.
type Frame = (Vec<u8>, SocketAddr);

/// The way to one connected client.
#[derive(Clone)]
struct Peer {
    /// Answers to its requests.
    control: mpsc::Sender<Vec<u8>>,
    /// Packets relayed from its peers.
    data: mpsc::Sender<Vec<u8>>,
    /// Bytes waiting in `data`.
    queued: Arc<AtomicUsize>,
    /// The local address it connected to.
    dialed: IpAddr,
}

type Peers = Mutex<HashMap<SocketAddr, Peer>>;

#[derive(Default)]
struct Connections {
    tasks: HashMap<SocketAddr, AbortHandle>,
    by_ip: HashMap<IpAddr, Vec<SocketAddr>>,
}

impl Connections {
    fn insert(&mut self, addr: SocketAddr, task: AbortHandle) {
        self.tasks.insert(addr, task);
        self.by_ip
            .entry(client_group(addr.ip()))
            .or_default()
            .push(addr);
    }

    fn remove(&mut self, addr: &SocketAddr) {
        self.tasks.remove(addr);
        let ip = client_group(addr.ip());
        if let Some(list) = self.by_ip.get_mut(&ip) {
            list.retain(|a| a != addr);
            if list.is_empty() {
                self.by_ip.remove(&ip);
            }
        }
    }
}

/// What the accept loop and every connection share.
struct Shared {
    listener: Arc<Listener>,
    sessions: Arc<Sessions>,
    limits: Limits,
    peers: Peers,
    connections: Mutex<Connections>,
    /// Connections turned away since start.
    refused: AtomicU64,
    refused_log: Throttle,
}

impl Shared {
    /// Why a new connection from `addr` can't be served, if so.
    fn refusal(&self, connections: &Connections, addr: SocketAddr) -> Option<String> {
        let limits = &self.limits;
        if connections.tasks.len() >= limits.max_connections {
            return Some(format!(
                "all {} connections are in use",
                limits.max_connections
            ));
        }
        // An IPv6 /64 is one customer, however many addresses it uses.
        let ip = client_group(addr.ip());
        let waiting = connections.by_ip.get(&ip).map_or(0, |list| {
            if list.len() < limits.waiting_per_ip {
                return 0;
            }
            list.iter()
                .filter(|a| !self.sessions.has_client(self.listener.id, **a))
                .count()
        });
        (waiting >= limits.waiting_per_ip)
            .then(|| format!("{ip} already has {waiting} connections that don't use the relay"))
    }

    /// Closes the connection of `addr` now, and its session with it.
    fn drop_connection(&self, addr: SocketAddr) {
        lock(&self.peers).remove(&addr);
        let task = {
            let mut connections = lock(&self.connections);
            let task = connections.tasks.get(&addr).cloned();
            connections.remove(&addr);
            task
        };
        if let Some(task) = task {
            task.abort();
        }
        self.sessions.client_gone(self.listener.id, addr);
    }
}

/// A TCP or TLS listener that looks like one datagram socket to the TURN
/// engine.
pub struct StreamConn {
    local_addr: SocketAddr,
    incoming: tokio::sync::Mutex<mpsc::Receiver<Frame>>,
    shared: Arc<Shared>,
    accept: Mutex<Option<JoinHandle<()>>>,
}

impl StreamConn {
    /// Starts accepting connections on `socket`; with `tls`, every
    /// connection starts with a TLS handshake. `sessions` is told when a
    /// client's connection ends.
    pub fn new(
        socket: TcpListener,
        tls: Option<Arc<TlsSource>>,
        listener: Arc<Listener>,
        sessions: Arc<Sessions>,
        limits: Limits,
    ) -> io::Result<Self> {
        let local_addr = socket.local_addr()?;
        let (incoming_tx, incoming_rx) = mpsc::channel(RECEIVE_QUEUE);
        let shared = Arc::new(Shared {
            listener,
            sessions,
            limits,
            peers: Mutex::default(),
            connections: Mutex::default(),
            refused: AtomicU64::new(0),
            refused_log: Throttle::new(1, Duration::from_secs(60)),
        });
        let accept = tokio::spawn(accept_loop(socket, tls, incoming_tx, Arc::clone(&shared)));
        Ok(Self {
            local_addr,
            incoming: tokio::sync::Mutex::new(incoming_rx),
            shared,
            accept: Mutex::new(Some(accept)),
        })
    }

    /// Connections open right now.
    pub fn connections(&self) -> usize {
        lock(&self.shared.connections).tasks.len()
    }

    /// Connections turned away since start (too many at once).
    pub fn refused(&self) -> u64 {
        self.shared.refused.load(Ordering::Relaxed)
    }

    /// The local address `client` connected to: on a device with several
    /// networks, the one that client is on.
    pub fn dialed(&self, client: SocketAddr) -> Option<IpAddr> {
        lock(&self.shared.peers).get(&client).map(|p| p.dialed)
    }

    /// Stops listening and closes every connection. When this returns, the
    /// port is free again.
    pub async fn shutdown(&self) {
        let accept = lock(&self.accept).take();
        if let Some(accept) = accept {
            accept.abort();
            // The listener is dropped once the task has finished.
            let _ = accept.await;
        }
        self.abort_connections();
    }

    fn abort_connections(&self) {
        let mut connections = lock(&self.shared.connections);
        for (_, task) in connections.tasks.drain() {
            task.abort();
        }
        connections.by_ip.clear();
        drop(connections);
        lock(&self.shared.peers).clear();
    }
}

impl Drop for StreamConn {
    fn drop(&mut self) {
        if let Some(accept) = lock(&self.accept).take() {
            accept.abort();
        }
        self.abort_connections();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[async_trait]
impl Conn for StreamConn {
    async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported).into())
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        Ok(self.recv_from(buf).await?.0)
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let (frame, from) = self
            .incoming
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        let n = frame.len().min(buf.len());
        buf[..n].copy_from_slice(&frame[..n]);
        Ok((n, from))
    }

    async fn send(&self, _buf: &[u8]) -> webrtc_util::Result<usize> {
        Err(io::Error::from(io::ErrorKind::Unsupported).into())
    }

    /// Queues `buf` for the connection of `target`.
    ///
    /// Relayed packets are what UDP packets are: a client that can't keep
    /// up loses some. The server's own answers are not: over TCP nobody
    /// asks twice, so an answer that got lost would leave its client
    /// waiting for good. They have a queue of their own that is written
    /// first.
    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        let peer = lock(&self.shared.peers).get(&target).cloned();
        let Some(peer) = peer else {
            return Ok(buf.len());
        };
        let frame = frame_for_stream(buf);
        if is_relayed_data(buf) {
            let len = frame.len();
            let waiting = peer.queued.fetch_add(len, Ordering::Relaxed);
            if (waiting != 0 && waiting + len > SEND_QUEUE_BYTES)
                || peer.data.try_send(frame).is_err()
            {
                peer.queued.fetch_sub(len, Ordering::Relaxed);
            }
        } else if peer.control.try_send(frame).is_err() {
            self.shared.drop_connection(target);
            log::debug!("closed the TCP connection from {target}: it does not read its answers");
        }
        Ok(buf.len())
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.local_addr)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }

    /// Does nothing: only [`StreamConn::shutdown`] stops the listener.
    async fn close(&self) -> webrtc_util::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

/// Over TCP, ChannelData is padded to a multiple of four bytes (RFC 8656
/// §12.5); STUN messages always are.
pub fn frame_for_stream(message: &[u8]) -> Vec<u8> {
    let mut frame = message.to_vec();
    if is_channel_data(message) {
        frame.resize(message.len().next_multiple_of(4), 0);
    }
    frame
}

fn is_channel_data(message: &[u8]) -> bool {
    message.first().is_some_and(|b| b >> 6 == 1)
}

/// Whether `message` carries a packet of a peer (ChannelData, or a STUN
/// Data indication) and is not an answer of the server.
fn is_relayed_data(message: &[u8]) -> bool {
    is_channel_data(message) || message.starts_with(&[0x00, 0x17])
}

/// Reads one STUN message or ChannelData frame. `Ok(None)` at the end of
/// the stream.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut head = [0u8; 4];
    match reader.read_exact(&mut head).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = usize::from(u16::from_be_bytes([head[2], head[3]]));
    let (body, keep) = match head[0] >> 6 {
        // STUN: a 20-byte header; the length counts what follows it.
        0 => (16 + len, 16 + len),
        // ChannelData: a 4-byte header, the data, then padding.
        1 => (len.next_multiple_of(4), len),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a STUN message or ChannelData",
            ))
        }
    };
    let mut frame = vec![0u8; 4 + body];
    frame[..4].copy_from_slice(&head);
    reader.read_exact(&mut frame[4..]).await?;
    frame.truncate(4 + keep);
    Ok(Some(frame))
}

async fn accept_loop(
    socket: TcpListener,
    tls: Option<Arc<TlsSource>>,
    incoming: mpsc::Sender<Frame>,
    shared: Arc<Shared>,
) {
    let mut reload = tokio::time::interval(TLS_RELOAD_INTERVAL);
    reload.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let accepted = tokio::select! {
            accepted = socket.accept() => accepted,
            _ = reload.tick() => {
                if let Some(tls) = &tls {
                    tls.reload_if_changed();
                }
                continue;
            }
        };
        let (stream, addr) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => {
                // E.g. out of file descriptors: wait a little instead of spinning.
                log::debug!("accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        // The lock is held until the task is registered, so a connection
        // that ends right away can't unregister itself first.
        let mut connections = lock(&shared.connections);
        if let Some(reason) = shared.refusal(&connections, addr) {
            drop(connections);
            shared.refused.fetch_add(1, Ordering::Relaxed);
            if let Some(more) = shared.refused_log.check() {
                log::warn!(
                    "Refused a {} connection from {addr}: {reason}{}",
                    shared.listener.transport.as_str(),
                    if more > 0 {
                        format!(" ({more} more refused since the last such message)")
                    } else {
                        String::new()
                    }
                );
            }
            continue;
        }
        let task = tokio::spawn(serve(
            stream,
            addr,
            tls.as_ref().map(|tls| tls.acceptor()),
            incoming.clone(),
            Arc::clone(&shared),
        ));
        connections.insert(addr, task.abort_handle());
    }
}

/// Serves one connection until the client goes away.
async fn serve(
    stream: TcpStream,
    addr: SocketAddr,
    tls: Option<TlsAcceptor>,
    incoming: mpsc::Sender<Frame>,
    shared: Arc<Shared>,
) {
    let dialed = stream.local_addr().map(|a| a.ip().to_canonical());
    match (dialed, tls) {
        (Err(e), _) => log::debug!("closing TCP connection from {addr}: {e}"),
        (Ok(dialed), Some(acceptor)) => {
            match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                Ok(Ok(stream)) => exchange(stream, addr, dialed, incoming, &shared).await,
                Ok(Err(e)) => log::debug!("TLS handshake with {addr} failed: {e}"),
                Err(_) => log::debug!("TLS handshake with {addr} timed out"),
            }
        }
        (Ok(dialed), None) => exchange(stream, addr, dialed, incoming, &shared).await,
    }
    lock(&shared.peers).remove(&addr);
    lock(&shared.connections).remove(&addr);
    // A session lives on its connection: without it, nobody could use the
    // relay any more, and its port would stay taken until it expires.
    shared.sessions.client_gone(shared.listener.id, addr);
}

/// Passes frames from the client to the TURN server and back.
async fn exchange<S>(
    stream: S,
    addr: SocketAddr,
    dialed: IpAddr,
    incoming: mpsc::Sender<Frame>,
    shared: &Shared,
) where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (control, mut control_rx) = mpsc::channel::<Vec<u8>>(CONTROL_QUEUE);
    let (data, mut data_rx) = mpsc::channel::<Vec<u8>>(SEND_QUEUE);
    let queued = Arc::new(AtomicUsize::new(0));
    lock(&shared.peers).insert(
        addr,
        Peer {
            control,
            data,
            queued: Arc::clone(&queued),
            dialed,
        },
    );

    let write = async move {
        loop {
            // Answers first; both queues close together.
            let frame = tokio::select! {
                biased;
                frame = control_rx.recv() => frame,
                frame = data_rx.recv() => {
                    if let Some(frame) = &frame {
                        queued.fetch_sub(frame.len(), Ordering::Relaxed);
                    }
                    frame
                }
            };
            let Some(frame) = frame else { break };
            if writer.write_all(&frame).await.is_err() {
                break;
            }
        }
        let _ = writer.shutdown().await;
    };
    let read = async {
        let mut last_frame = Instant::now();
        let mut no_session_since = last_frame;
        loop {
            // Reading a frame can't be restarted half-way, so the timer
            // only ever watches it.
            let frame = read_frame(&mut reader);
            tokio::pin!(frame);
            let result = loop {
                let now = Instant::now();
                let limits = &shared.limits;
                let deadline = if shared.sessions.has_client(shared.listener.id, addr) {
                    no_session_since = now;
                    // Looks again soon: the session may end meanwhile.
                    (last_frame + limits.session_idle).min(now + limits.session_check)
                } else {
                    (last_frame + limits.waiting_idle).min(no_session_since + limits.waiting_limit)
                };
                if now >= deadline {
                    break None;
                }
                tokio::select! {
                    biased;
                    result = &mut frame => break Some(result),
                    () = tokio::time::sleep_until(deadline) => {}
                }
            };
            match result {
                Some(Ok(Some(frame))) => {
                    last_frame = Instant::now();
                    if incoming.send((frame, addr)).await.is_err() {
                        break; // server closed
                    }
                }
                Some(Ok(None)) => break,
                Some(Err(e)) => {
                    log::debug!("closing TCP connection from {addr}: {e}");
                    break;
                }
                None => {
                    log::debug!("closing idle TCP connection from {addr}");
                    break;
                }
            }
        }
    };
    // Whichever side ends first ends the connection.
    tokio::select! {
        () = read => {}
        () = write => {}
    }
}

/// What the certificate files looked like when they were last read: time
/// of the last change and size of each.
type Stamp = [Option<(SystemTime, u64)>; 2];

/// The TLS certificate of a listener, read again when its files change:
/// certificates are renewed every few weeks, and a server that only reads
/// them at start would one day present an expired one.
pub struct TlsSource {
    cert: PathBuf,
    key: PathBuf,
    current: RwLock<TlsAcceptor>,
    /// The files as last looked at, whether they could be loaded or not.
    seen: Mutex<Stamp>,
}

impl TlsSource {
    /// Loads the certificate chain and private key (PEM files).
    pub fn load(cert: &Path, key: &Path) -> anyhow::Result<Self> {
        let seen = stamp(cert, key);
        Ok(Self {
            current: RwLock::new(load_tls(cert, key)?),
            cert: cert.to_owned(),
            key: key.to_owned(),
            seen: Mutex::new(seen),
        })
    }

    /// For new connections.
    pub fn acceptor(&self) -> TlsAcceptor {
        self.current
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Reads the files again if they changed. A certificate that cannot be
    /// loaded (half written, or not matching its key yet) leaves the one in
    /// use in place. Returns whether a new certificate is in use now.
    pub fn reload_if_changed(&self) -> bool {
        let now = stamp(&self.cert, &self.key);
        {
            let mut seen = lock(&self.seen);
            if *seen == now {
                return false;
            }
            *seen = now;
        }
        match load_tls(&self.cert, &self.key) {
            Ok(acceptor) => {
                *self.current.write().unwrap_or_else(|p| p.into_inner()) = acceptor;
                log::info!(
                    "The TLS certificate {} changed and was loaded again",
                    self.cert.display()
                );
                true
            }
            Err(e) => {
                log::warn!(
                    "The TLS certificate files changed but can't be used ({e:#}). The \
                     certificate loaded before stays in use."
                );
                false
            }
        }
    }
}

fn stamp(cert: &Path, key: &Path) -> Stamp {
    [cert, key].map(|path| {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    })
}

/// Loads a PEM certificate chain and private key for TURN over TLS.
pub fn load_tls(cert: &Path, key: &Path) -> anyhow::Result<TlsAcceptor> {
    let certs = CertificateDer::pem_file_iter(cert)
        .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
        .with_context(|| format!("could not read the TLS certificate {}", cert.display()))?;
    if certs.is_empty() {
        anyhow::bail!("{} contains no certificate", cert.display());
    }
    let key = PrivateKeyDer::from_pem_file(key)
        .with_context(|| format!("could not read the TLS private key {}", key.display()))?;
    // ring builds everywhere this program does without more tools than a C
    // compiler, which the provider rustls now prefers does not.
    #[allow(deprecated)]
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("TLS setup failed")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("the TLS certificate and private key don't match")?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::Transport;

    #[test]
    fn channel_data_is_padded() {
        assert_eq!(frame_for_stream(&[0x40, 0x00, 0x00, 0x01, 7]).len(), 8);
        assert_eq!(
            frame_for_stream(&[0x40, 0x00, 0x00, 0x04, 1, 2, 3, 4]).len(),
            8
        );
        // STUN messages are left alone.
        let stun = [0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42];
        assert_eq!(frame_for_stream(&stun), stun);
    }

    #[tokio::test]
    async fn frames_are_cut_from_a_stream() {
        let mut stun = vec![0x00, 0x01, 0x00, 0x04, 0x21, 0x12, 0xa4, 0x42];
        stun.extend([0u8; 12]); // transaction id
        stun.extend([9u8; 4]); // 4 bytes of attributes
        let channel = [0x40, 0x01, 0x00, 0x03, 1, 2, 3, 0]; // padded to 8
        let mut bytes = stun.clone();
        bytes.extend(channel);
        bytes.extend([0xC0, 0, 0, 0]); // invalid

        let mut reader = &bytes[..];
        assert_eq!(read_frame(&mut reader).await.unwrap().unwrap(), stun);
        assert_eq!(
            read_frame(&mut reader).await.unwrap().unwrap(),
            [0x40, 0x01, 0x00, 0x03, 1, 2, 3]
        );
        assert!(read_frame(&mut reader).await.is_err());
        assert!(read_frame(&mut &[][..]).await.unwrap().is_none());
    }

    #[test]
    fn connections_leave_room_for_sessions() {
        assert_eq!(Limits::for_open_files(Some(1024)).max_connections, 480);
        assert_eq!(Limits::for_open_files(Some(256)).max_connections, 96);
        assert_eq!(Limits::for_open_files(Some(20)).max_connections, 16);
        assert_eq!(
            Limits::for_open_files(Some(1 << 20)).max_connections,
            MAX_CONNECTIONS
        );
        assert_eq!(
            Limits::for_open_files(Some(u64::MAX)).max_connections,
            MAX_CONNECTIONS
        );
        assert_eq!(
            Limits::for_open_files(None).max_connections,
            MAX_CONNECTIONS
        );
    }

    /// A STUN binding request: a complete message that needs no password.
    fn binding_request() -> Vec<u8> {
        let mut m = vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42];
        m.extend([7u8; 12]);
        m
    }

    struct Fixture {
        conn: StreamConn,
        listener: Arc<Listener>,
        sessions: Arc<Sessions>,
        addr: SocketAddr,
    }

    async fn fixture(limits: Limits) -> Fixture {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let listener = Listener::new(1, Transport::Tcp);
        let sessions = Arc::new(Sessions::default());
        let conn = StreamConn::new(
            socket,
            None,
            Arc::clone(&listener),
            Arc::clone(&sessions),
            limits,
        )
        .unwrap();
        Fixture {
            conn,
            listener,
            sessions,
            addr,
        }
    }

    fn quick() -> Limits {
        Limits {
            max_connections: 8,
            waiting_per_ip: 3,
            waiting_idle: Duration::from_millis(300),
            waiting_limit: Duration::from_millis(900),
            session_idle: Duration::from_millis(1500),
            session_check: Duration::from_millis(100),
        }
    }

    /// How long until the server closes `stream`; `None` if it is still
    /// open after `limit`.
    async fn closed_within(stream: &mut TcpStream, limit: Duration) -> Option<Duration> {
        let start = Instant::now();
        let mut buf = [0u8; 64];
        loop {
            match tokio::time::timeout_at(start + limit, stream.read(&mut buf)).await {
                Ok(Ok(0)) | Ok(Err(_)) => return Some(start.elapsed()),
                Ok(Ok(_)) => {}
                Err(_) => return None,
            }
        }
    }

    /// Waits (a few seconds at most) until `condition` holds.
    async fn eventually(what: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn connections_that_do_nothing_are_closed() {
        let f = fixture(quick()).await;

        // Silent: gone after `waiting_idle`.
        let connected = Instant::now();
        let mut silent = TcpStream::connect(f.addr).await.unwrap();
        // Half a message, slowly: no better.
        let mut slow = TcpStream::connect(f.addr).await.unwrap();
        slow.write_all(&binding_request()[..10]).await.unwrap();
        // Complete messages but never a session: gone after `waiting_limit`.
        let mut chatty = TcpStream::connect(f.addr).await.unwrap();
        let talk = tokio::spawn(async move {
            let start = Instant::now();
            loop {
                if chatty.write_all(&binding_request()).await.is_err() {
                    break start.elapsed();
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                let mut buf = [0u8; 64];
                if let Ok(Ok(0)) =
                    tokio::time::timeout(Duration::from_millis(1), chatty.read(&mut buf)).await
                {
                    break start.elapsed();
                }
            }
        });
        // The frames reach the server side (nobody answers them here).
        let mut buf = [0u8; 64];
        let (n, from) = f.conn.recv_from(&mut buf).await.unwrap();
        assert_eq!(n, 20);
        assert_eq!(from.ip(), f.addr.ip());
        let drain = async {
            loop {
                let mut buf = [0u8; 64];
                let _ = f.conn.recv_from(&mut buf).await;
            }
        };

        let check = async {
            let gone = closed_within(&mut silent, Duration::from_secs(4)).await;
            let after = connected.elapsed();
            assert!(
                gone.is_some() && after >= Duration::from_millis(290),
                "silent: {gone:?} ({after:?} after connecting)"
            );
            let gone = closed_within(&mut slow, Duration::from_secs(4)).await;
            assert!(gone.is_some(), "slow: {gone:?}");
            // Talking keeps a connection past `waiting_idle`, but not past
            // `waiting_limit`.
            let lasted = talk.await.unwrap();
            assert!(
                lasted >= Duration::from_millis(600) && lasted < Duration::from_secs(4),
                "chatty: {lasted:?}"
            );
        };
        tokio::select! {
            () = check => {}
            () = drain => {}
        }
        eventually("every connection to close", || f.conn.connections() == 0).await;
    }

    #[tokio::test]
    async fn a_connection_with_a_session_stays_and_takes_the_session_along() {
        let f = fixture(quick()).await;
        let mut stream = TcpStream::connect(f.addr).await.unwrap();
        let client = stream.local_addr().unwrap();
        let relay: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        let live = f
            .sessions
            .open(&f.listener, client, "alice", relay)
            .unwrap();

        // Well past the limits for connections without a session.
        assert_eq!(
            closed_within(&mut stream, Duration::from_millis(1200)).await,
            None
        );
        // …but not for ever without a word (`session_idle`).
        let gone = closed_within(&mut stream, Duration::from_secs(3)).await;
        assert!(gone.is_some(), "idle with a session");
        // Its session went with it.
        assert!(live.is_ended());
        assert!(f.sessions.list().is_empty());

        // A session that ends leaves its connection the short limits again.
        let mut stream = TcpStream::connect(f.addr).await.unwrap();
        let client = stream.local_addr().unwrap();
        let live = f
            .sessions
            .open(&f.listener, client, "alice", relay)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        f.sessions.client_gone(f.listener.id, client);
        assert!(live.is_ended());
        let gone = closed_within(&mut stream, Duration::from_secs(3)).await;
        assert!(
            gone.is_some_and(|t| t < Duration::from_millis(1400)),
            "after its session: {gone:?}"
        );

        // Closing the connection from the client side ends the session.
        let stream = TcpStream::connect(f.addr).await.unwrap();
        let client = stream.local_addr().unwrap();
        let live = f
            .sessions
            .open(&f.listener, client, "alice", relay)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!live.is_ended());
        drop(stream);
        eventually("the session to end", || live.is_ended()).await;
    }

    #[tokio::test]
    async fn one_address_cannot_take_every_connection() {
        let f = fixture(Limits {
            waiting_idle: Duration::from_secs(30),
            waiting_limit: Duration::from_secs(30),
            ..quick()
        })
        .await;
        let relay = |port: u16| SocketAddr::from(([127, 0, 0, 1], port));

        // Three connections that don't use the relay are the most one
        // address gets.
        let mut waiting = Vec::new();
        for _ in 0..3 {
            waiting.push(TcpStream::connect(f.addr).await.unwrap());
        }
        eventually("three connections", || f.conn.connections() == 3).await;
        let mut refused = TcpStream::connect(f.addr).await.unwrap();
        assert!(
            closed_within(&mut refused, Duration::from_secs(2))
                .await
                .is_some(),
            "the fourth must be refused"
        );
        assert_eq!(f.conn.connections(), 3);
        assert_eq!(f.conn.refused(), 1);

        // Connections with a session don't count: people behind one
        // address are not limited.
        let mut lives = Vec::new();
        for (i, stream) in waiting.iter().enumerate() {
            let client = stream.local_addr().unwrap();
            lives.push(
                f.sessions
                    .open(&f.listener, client, "alice", relay(50000 + i as u16))
                    .unwrap(),
            );
        }
        let mut more = Vec::new();
        for i in 0..3u16 {
            let mut stream = TcpStream::connect(f.addr).await.unwrap();
            assert_eq!(
                closed_within(&mut stream, Duration::from_millis(150)).await,
                None
            );
            let client = stream.local_addr().unwrap();
            lives.push(
                f.sessions
                    .open(&f.listener, client, "alice", relay(50010 + i))
                    .unwrap(),
            );
            more.push(stream);
        }
        eventually("six connections", || f.conn.connections() == 6).await;

        // All in all, the listener serves `max_connections` (8).
        for i in 0..2u16 {
            let stream = TcpStream::connect(f.addr).await.unwrap();
            let client = stream.local_addr().unwrap();
            lives.push(
                f.sessions
                    .open(&f.listener, client, "alice", relay(50020 + i))
                    .unwrap(),
            );
            more.push(stream);
        }
        eventually("eight connections", || f.conn.connections() == 8).await;
        let mut refused = TcpStream::connect(f.addr).await.unwrap();
        assert!(closed_within(&mut refused, Duration::from_secs(2))
            .await
            .is_some());

        // Stopping closes them all and frees the port.
        f.conn.shutdown().await;
        assert_eq!(f.conn.connections(), 0);
        TcpListener::bind(f.addr).await.expect("port released");
    }

    /// Certificates are renewed every few weeks. The files are read again
    /// when they change; a file that cannot be used changes nothing.
    #[test]
    fn a_renewed_certificate_is_loaded() {
        let dir = std::env::temp_dir().join(format!("yourturn-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
        let mut age = 0u64;
        // Writes a new certificate (or `junk`) and makes the files look a
        // little newer each time, whatever the clock of the file system.
        let mut write = |junk: Option<&str>| {
            let made = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
            let pem = junk.map_or_else(|| made.cert.pem(), str::to_owned);
            std::fs::write(&cert, pem).unwrap();
            std::fs::write(&key, made.signing_key.serialize_pem()).unwrap();
            age += 10;
            let time = SystemTime::now() + Duration::from_secs(age);
            for path in [&cert, &key] {
                let file = std::fs::File::options().write(true).open(path).unwrap();
                file.set_modified(time).unwrap();
            }
        };
        write(None);
        let source = TlsSource::load(&cert, &key).unwrap();
        assert!(!source.reload_if_changed(), "nothing changed");

        write(None);
        assert!(source.reload_if_changed(), "the new certificate is in use");
        assert!(!source.reload_if_changed());

        // Half-written files, or a certificate without its key: the one in
        // use stays, and nobody is asked again until the files change.
        write(Some("-----BEGIN CERTIFICATE-----\nnot one\n"));
        assert!(!source.reload_if_changed());
        assert!(!source.reload_if_changed());
        let _ = source.acceptor();
        write(None);
        assert!(source.reload_if_changed());

        // Files that are gone change nothing either.
        std::fs::remove_file(&cert).unwrap();
        assert!(!source.reload_if_changed());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Closing the socket object the engine holds must not stop the
    /// listener (it did, up to 0.3.1).
    #[tokio::test]
    async fn closing_the_socket_object_does_not_stop_the_listener() {
        let f = fixture(quick()).await;
        f.conn.close().await.unwrap();
        let mut stream = TcpStream::connect(f.addr).await.unwrap();
        stream.write_all(&binding_request()).await.unwrap();
        let mut buf = [0u8; 64];
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), f.conn.recv_from(&mut buf))
            .await
            .expect("the listener still accepts connections")
            .unwrap();
        assert_eq!(n, 20);
    }
}
