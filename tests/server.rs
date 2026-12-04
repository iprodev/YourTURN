//! End-to-end tests: a real TURN client talks to a real YourTURN server over
//! loopback UDP.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use turn::client::{Client, ClientConfig};
use webrtc_util::Conn;
use yourturn::auth::generate_rest_credentials;
use yourturn::config::{ApiSettings, LanPeers, RuntimeConfig, TlsSettings};
use yourturn::controller::{Controller, Status};
use yourturn::net::{AddressBook, LocalAddress};
use yourturn::stream::{frame_for_stream, read_frame};
use yourturn::TurnServer;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn free_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn config(port: u16) -> RuntimeConfig {
    RuntimeConfig {
        listen_ip: LOCALHOST,
        port,
        relay_ip: LOCALHOST,
        relay_ip_auto: false,
        extra_ips: Vec::new(),
        local_nets: Vec::new(),
        username: "alice".into(),
        password: "wonderland".into(),
        users: Vec::new(),
        lan_peers: LanPeers::Auto,
        allowed_peers: Vec::new(),
        denied_peers: Vec::new(),
        max_sessions: None,
        max_sessions_per_ip: 0,
        max_sessions_per_user: 0,
        max_failed_logins: 0,
        warnings: Vec::new(),
        api: None,
        realm: "yourturn".into(),
        relay_ports: None,
        shared_secret: None,
        tcp: false,
        tls: None,
        domain: None,
    }
}

async fn client(server: SocketAddr, username: &str, password: &str) -> Client {
    let conn = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    client_on(conn, server, username, password).await
}

async fn client_on(
    conn: Arc<dyn Conn + Send + Sync>,
    server: SocketAddr,
    username: &str,
    password: &str,
) -> Client {
    let client = Client::new(ClientConfig {
        stun_serv_addr: server.to_string(),
        turn_serv_addr: server.to_string(),
        username: username.into(),
        password: password.into(),
        realm: "yourturn".into(),
        software: String::new(),
        rto_in_ms: 0,
        conn,
        vnet: None,
    })
    .await
    .unwrap();
    client.listen().await.unwrap();
    client
}

/// Allocates a relay and bounces a datagram through it in both directions.
async fn relay_roundtrip(client: &Client) -> anyhow::Result<SocketAddr> {
    let relay = client.allocate().await?;
    let relay_addr = relay.local_addr()?;
    let peer = UdpSocket::bind("127.0.0.1:0").await?;
    let peer_addr = peer.local_addr()?;

    // client -> relay -> peer (sending also installs the permission)
    relay.send_to(b"hello peer", peer_addr).await?;
    let mut buf = [0u8; 64];
    let (n, from) =
        tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf)).await??;
    assert_eq!(&buf[..n], b"hello peer");
    assert_eq!(from, relay_addr, "peer must see the relay address");

    // peer -> relay -> client
    peer.send_to(b"hello client", relay_addr).await?;
    let (n, from) =
        tokio::time::timeout(Duration::from_secs(5), relay.recv_from(&mut buf)).await??;
    assert_eq!(&buf[..n], b"hello client");
    assert_eq!(from, peer_addr);

    relay.close().await?;
    Ok(relay_addr)
}

#[tokio::test]
async fn relays_data_with_static_credentials() {
    let server = TurnServer::start(&config(free_port())).await.unwrap();
    let c = client(server.local_addr(), "alice", "wonderland").await;

    let relay_addr = relay_roundtrip(&c).await.unwrap();
    assert_eq!(relay_addr.ip(), LOCALHOST);

    // Statistics are refreshed once per second.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let stats = server.stats();
    assert_eq!(stats.total_allocations, 1, "{stats:?}");
    // "hello peer" out and "hello client" back: both directions count.
    assert_eq!(stats.relayed_bytes, 22, "{stats:?}");

    c.close().await.unwrap();
    server.stop().await.unwrap();
}

/// The receiving side of a transfer sends almost nothing itself; its session
/// must still show the traffic it received, while open and after it closed.
#[tokio::test]
async fn receiving_sessions_count_their_traffic() {
    let server = TurnServer::start(&config(free_port())).await.unwrap();
    let c = client(server.local_addr(), "alice", "wonderland").await;
    let relay = c.allocate().await.unwrap();
    let relay_addr = relay.local_addr().unwrap();
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer.local_addr().unwrap();

    // Two bytes out install the permission, then 20 KB come back in.
    relay.send_to(b"hi", peer_addr).await.unwrap();
    let mut buf = [0u8; 1500];
    tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    for _ in 0..20 {
        peer.send_to(&[7u8; 1000], relay_addr).await.unwrap();
        let (n, _) = tokio::time::timeout(Duration::from_secs(5), relay.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 1000);
    }

    tokio::time::sleep(Duration::from_millis(1500)).await;
    let open = server.stats();
    assert_eq!(
        (open.active_allocations, open.relayed_bytes),
        (1, 20_002),
        "{open:?}"
    );

    relay.close().await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let closed = server.stats();
    assert_eq!(
        (closed.active_allocations, closed.relayed_bytes),
        (0, 20_002),
        "{closed:?}"
    );

    c.close().await.unwrap();
    server.stop().await.unwrap();
}

#[tokio::test]
async fn long_sessions_are_counted_once() {
    let server = TurnServer::start(&config(free_port())).await.unwrap();
    let c = client(server.local_addr(), "alice", "wonderland").await;
    let relay = c.allocate().await.unwrap();

    tokio::time::sleep(Duration::from_millis(1500)).await;
    let open = server.stats();
    assert_eq!(
        (open.active_allocations, open.total_allocations),
        (1, 1),
        "{open:?}"
    );

    relay.close().await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let closed = server.stats();
    assert_eq!(
        (closed.active_allocations, closed.total_allocations),
        (0, 1),
        "{closed:?}"
    );

    c.close().await.unwrap();
    server.stop().await.unwrap();
}

#[tokio::test]
async fn stun_binding_is_answered() {
    let server = TurnServer::start(&config(free_port())).await.unwrap();
    let mapped = yourturn::net::stun_binding(server.local_addr())
        .await
        .unwrap();
    assert_eq!(mapped.ip(), LOCALHOST);
    server.stop().await.unwrap();
}

#[tokio::test]
async fn wrong_password_is_rejected() {
    let server = TurnServer::start(&config(free_port())).await.unwrap();
    let c = client(server.local_addr(), "alice", "wrong").await;
    assert!(c.allocate().await.is_err());
    let c = client(server.local_addr(), "mallory", "wonderland").await;
    assert!(c.allocate().await.is_err());
    server.stop().await.unwrap();
}

#[tokio::test]
async fn time_limited_credentials_work() {
    let secret = "a-long-shared-secret";
    let cfg = RuntimeConfig {
        shared_secret: Some(secret.into()),
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();

    let (user, pass) = generate_rest_credentials(secret, Duration::from_secs(300), Some("bob"));
    let c = client(server.local_addr(), &user, &pass).await;
    relay_roundtrip(&c).await.unwrap();
    c.close().await.unwrap();

    // The static user keeps working alongside the shared secret.
    let c = client(server.local_addr(), "alice", "wonderland").await;
    relay_roundtrip(&c).await.unwrap();
    c.close().await.unwrap();

    server.stop().await.unwrap();
}

#[tokio::test]
async fn relay_port_range_is_respected() {
    let base = free_port();
    let (min, max) = if base > 60000 {
        (base - 100, base - 50)
    } else {
        (base + 50, base + 100)
    };
    let cfg = RuntimeConfig {
        relay_ports: Some((min, max)),
        ..config(base)
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let c = client(server.local_addr(), "alice", "wonderland").await;
    let relay_addr = relay_roundtrip(&c).await.unwrap();
    assert!((min..=max).contains(&relay_addr.port()), "{relay_addr}");
    c.close().await.unwrap();
    server.stop().await.unwrap();
}

/// Every port of a small range can be used, even when it is almost full.
#[tokio::test]
async fn small_relay_range_fills_completely() {
    let base = free_port();
    let min = if base > 60000 { base - 200 } else { base + 100 };
    let (min, max) = (min, min + 5);
    let cfg = RuntimeConfig {
        relay_ports: Some((min, max)),
        ..config(base)
    };
    let server = TurnServer::start(&cfg).await.unwrap();

    let mut clients = Vec::new();
    let mut ports = Vec::new();
    for _ in min..=max {
        let c = client(server.local_addr(), "alice", "wonderland").await;
        let relay = c.allocate().await.expect("a port of the range is free");
        ports.push(relay.local_addr().unwrap().port());
        clients.push((c, relay));
    }
    ports.sort_unstable();
    assert_eq!(ports, (min..=max).collect::<Vec<_>>());

    // The range is full now.
    let extra = client(server.local_addr(), "alice", "wonderland").await;
    assert!(extra.allocate().await.is_err());

    extra.close().await.unwrap();
    for (c, relay) in clients {
        relay.close().await.unwrap();
        c.close().await.unwrap();
    }
    server.stop().await.unwrap();
}

#[tokio::test]
async fn restarts_repeatedly_on_the_same_port() {
    let port = free_port();
    for round in 0..15 {
        let server = TurnServer::start(&config(port))
            .await
            .unwrap_or_else(|e| panic!("round {round}: {e:#}"));
        if round % 5 == 0 {
            // Stop while a relay session is open.
            let c1 = client(server.local_addr(), "alice", "wonderland").await;
            relay_roundtrip(&c1).await.unwrap();
            let c2 = client(server.local_addr(), "alice", "wonderland").await;
            let _open = c2.allocate().await.unwrap();
            server.stop().await.unwrap();
            c1.close().await.unwrap();
            c2.close().await.unwrap();
        } else {
            server.stop().await.unwrap();
        }
        // The port must be free for anybody right away.
        std::net::UdpSocket::bind(("127.0.0.1", port))
            .unwrap_or_else(|e| panic!("round {round}: port still busy: {e}"));
    }
}

#[tokio::test]
async fn busy_port_gives_a_clear_error() {
    let blocker = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = blocker.local_addr().unwrap().port();
    let err = TurnServer::start(&config(port))
        .await
        .err()
        .expect("must fail");
    let message = format!("{err:#}");
    assert!(message.contains("already in use"), "{message}");
}

#[test]
fn controller_survives_rapid_toggling() {
    let port = free_port();
    let controller = Controller::new(|| {}).unwrap();

    // Hammer it: the worker serialises everything.
    for _ in 0..10 {
        controller.start(config(port));
        controller.stop();
    }
    controller.start(config(port));

    let wait_for = |pred: &dyn Fn(&Status) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !pred(&controller.status()) {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait_for(&|s| s.is_running());
    match controller.status() {
        Status::Running { info, .. } => assert_eq!(info.port(), port),
        _ => unreachable!(),
    }

    controller.stop();
    wait_for(&|s| matches!(s, Status::Stopped));
    std::net::UdpSocket::bind(("127.0.0.1", port)).expect("port released");

    // A failing start reports the problem and recovers afterwards.
    let blocker = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let busy = blocker.local_addr().unwrap().port();
    controller.start(config(busy));
    wait_for(&|s| matches!(s, Status::Failed(_)));
    drop(blocker);
    controller.start(config(busy));
    wait_for(&|s| s.is_running());

    drop(controller); // shuts down cleanly
    std::net::UdpSocket::bind(("127.0.0.1", busy)).expect("port released on drop");
}

/// The address the fake detector reports, as a `u32`.
static FAKE_LAN_IP: AtomicU32 = AtomicU32::new(0x7f00_0001);

fn fake_detect(_ipv6: bool) -> Option<AddressBook> {
    Some(AddressBook::fixed(IpAddr::V4(Ipv4Addr::from(
        FAKE_LAN_IP.load(Ordering::SeqCst),
    ))))
}

/// When the auto-detected address changes, the running server announces the
/// new one by itself: it is never seen stopped, or even restarting.
#[test]
fn controller_follows_the_network() {
    let port = free_port();
    let controller =
        Controller::with_detector(|| {}, fake_detect, Duration::from_millis(100)).unwrap();
    let relay_ip = |status: &Status| match status {
        Status::Running { info, .. } => Some(info.relay_ip),
        _ => None,
    };
    // `keeps_running`: fail if the server is ever seen stopped meanwhile.
    let wait_for_relay = |ip: &str, keeps_running: bool| {
        let ip: IpAddr = ip.parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = controller.status();
            assert!(!matches!(status, Status::Failed(_)), "start failed");
            assert!(
                !keeps_running || status.is_running(),
                "the server must keep running"
            );
            if relay_ip(&status) == Some(ip) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {ip}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    FAKE_LAN_IP.store(0x7f00_0001, Ordering::SeqCst);
    controller.start(RuntimeConfig {
        listen_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        relay_ip_auto: true,
        ..config(port)
    });
    wait_for_relay("127.0.0.1", false);

    FAKE_LAN_IP.store(0x7f00_0002, Ordering::SeqCst);
    wait_for_relay("127.0.0.2", true);

    // An address the user chose stays as it is.
    controller.stop();
    while !matches!(controller.status(), Status::Stopped) {
        std::thread::sleep(Duration::from_millis(10));
    }
    controller.start(RuntimeConfig {
        listen_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        relay_ip_auto: false,
        ..config(port)
    });
    wait_for_relay("127.0.0.1", false);
    FAKE_LAN_IP.store(0x7f00_0003, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(relay_ip(&controller.status()), Some(LOCALHOST));
}

/// The client side of TURN over a TCP or TLS stream, framed like a real
/// client does it.
struct StreamClient<S> {
    reader: tokio::sync::Mutex<ReadHalf<S>>,
    writer: tokio::sync::Mutex<WriteHalf<S>>,
    server: SocketAddr,
    local: SocketAddr,
}

impl<S: AsyncRead + AsyncWrite> StreamClient<S> {
    fn new(stream: S, server: SocketAddr, local: SocketAddr) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self {
            reader: tokio::sync::Mutex::new(reader),
            writer: tokio::sync::Mutex::new(writer),
            server,
            local,
        }
    }
}

#[async_trait]
impl<S: AsyncRead + AsyncWrite + Send + Sync + 'static> Conn for StreamClient<S> {
    async fn connect(&self, _: SocketAddr) -> webrtc_util::Result<()> {
        Ok(())
    }
    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        Ok(self.recv_from(buf).await?.0)
    }
    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let frame = read_frame(&mut *self.reader.lock().await)
            .await?
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::UnexpectedEof))?;
        buf[..frame.len()].copy_from_slice(&frame);
        Ok((frame.len(), self.server))
    }
    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        self.send_to(buf, self.server).await
    }
    async fn send_to(&self, buf: &[u8], _: SocketAddr) -> webrtc_util::Result<usize> {
        self.writer
            .lock()
            .await
            .write_all(&frame_for_stream(buf))
            .await?;
        Ok(buf.len())
    }
    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.local)
    }
    fn remote_addr(&self) -> Option<SocketAddr> {
        Some(self.server)
    }
    async fn close(&self) -> webrtc_util::Result<()> {
        let _ = self.writer.lock().await.shutdown().await;
        Ok(())
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[tokio::test]
async fn relays_data_over_tcp() {
    let port = free_port();
    let cfg = RuntimeConfig {
        tcp: true,
        ..config(port)
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    assert_eq!(
        server.info().turn_tcp_url().as_deref(),
        Some(format!("turn:127.0.0.1:{port}?transport=tcp").as_str())
    );

    let stream = TcpStream::connect(server.local_addr()).await.unwrap();
    let local = stream.local_addr().unwrap();
    let conn = Arc::new(StreamClient::new(stream, server.local_addr(), local));
    let c = client_on(conn, server.local_addr(), "alice", "wonderland").await;
    relay_roundtrip(&c).await.unwrap();

    tokio::time::sleep(Duration::from_millis(1500)).await;
    let stats = server.stats();
    assert_eq!(
        (stats.total_allocations, stats.relayed_bytes),
        (1, 22),
        "{stats:?}"
    );

    // UDP clients still work next to it.
    let udp = client(server.local_addr(), "alice", "wonderland").await;
    relay_roundtrip(&udp).await.unwrap();
    udp.close().await.unwrap();

    c.close().await.unwrap();
    server.stop().await.unwrap();
    TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("TCP port released");
}

#[tokio::test]
async fn relays_data_over_tls() {
    use tokio_rustls::rustls;

    let cert =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let dir = std::env::temp_dir().join(format!("yourturn-tls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (cert_path, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
    std::fs::write(&cert_path, cert.cert.pem()).unwrap();
    std::fs::write(&key_path, cert.signing_key.serialize_pem()).unwrap();

    let tls_port = free_port();
    let cfg = RuntimeConfig {
        tls: Some(TlsSettings {
            port: tls_port,
            cert: cert_path.clone(),
            key: key_path,
        }),
        domain: Some("localhost".into()),
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    assert_eq!(
        server.info().turns_url(),
        Some(format!("turns:localhost:{tls_port}?transport=tcp"))
    );

    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.cert.der().clone()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tls_addr = SocketAddr::new(LOCALHOST, tls_port);
    let tcp = TcpStream::connect(tls_addr).await.unwrap();
    let local = tcp.local_addr().unwrap();
    let stream = tokio_rustls::TlsConnector::from(Arc::new(tls))
        .connect("localhost".try_into().unwrap(), tcp)
        .await
        .expect("TLS handshake");
    let conn = Arc::new(StreamClient::new(stream, tls_addr, local));
    let c = client_on(conn, tls_addr, "alice", "wonderland").await;
    let relay_addr = relay_roundtrip(&c).await.unwrap();
    assert_eq!(relay_addr.ip(), LOCALHOST);

    c.close().await.unwrap();
    server.stop().await.unwrap();
    TcpListener::bind(tls_addr)
        .await
        .expect("TLS port released");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn bad_tls_files_give_a_clear_error() {
    let cfg = RuntimeConfig {
        tls: Some(TlsSettings {
            port: free_port(),
            cert: "/nonexistent/cert.pem".into(),
            key: "/nonexistent/key.pem".into(),
        }),
        ..config(free_port())
    };
    let err = TurnServer::start(&cfg).await.err().expect("must fail");
    let message = format!("{err:#}");
    assert!(
        message.contains("could not read the TLS certificate"),
        "{message}"
    );
}

async fn tcp_client(server: SocketAddr, username: &str, password: &str) -> Client {
    let stream = TcpStream::connect(server).await.unwrap();
    let local = stream.local_addr().unwrap();
    let conn = Arc::new(StreamClient::new(stream, server, local));
    client_on(conn, server, username, password).await
}

/// Waits (a few seconds at most) until `condition` holds.
async fn eventually(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Up to 0.3.1, the first TCP session that ended took the whole TCP
/// listener with it: nobody could connect over TCP until a restart.
#[tokio::test]
async fn the_tcp_listener_outlives_its_sessions() {
    let cfg = RuntimeConfig {
        tcp: true,
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    for round in 0..3 {
        let c = tcp_client(server.local_addr(), "alice", "wonderland").await;
        relay_roundtrip(&c)
            .await
            .unwrap_or_else(|e| panic!("round {round}: {e:#}"));
        c.close().await.unwrap();
    }
    assert_eq!(server.stats().total_allocations, 3);
    server.stop().await.unwrap();
}

/// A device that just vanishes (no goodbye, only its TCP connection closing)
/// must not keep its relay port until the session expires ten minutes later.
#[tokio::test]
async fn a_closed_tcp_connection_ends_its_session() {
    let port = free_port();
    let relay_port = if port > 60000 { port - 300 } else { port + 300 };
    let cfg = RuntimeConfig {
        tcp: true,
        // One relay port: a second session only fits once the first is gone.
        relay_ports: Some((relay_port, relay_port)),
        ..config(port)
    };
    let server = TurnServer::start(&cfg).await.unwrap();

    let stream = TcpStream::connect(server.local_addr()).await.unwrap();
    let local = stream.local_addr().unwrap();
    let conn = Arc::new(StreamClient::new(stream, server.local_addr(), local));
    let c = client_on(
        Arc::clone(&conn) as Arc<dyn Conn + Send + Sync>,
        server.local_addr(),
        "alice",
        "wonderland",
    )
    .await;
    let relay = c.allocate().await.unwrap();
    assert_eq!(relay.local_addr().unwrap().port(), relay_port);
    eventually("the session", || server.stats().active_allocations == 1).await;
    let sessions = server.sessions();
    assert_eq!(sessions[0].transport, yourturn::server::Transport::Tcp);
    assert_eq!(sessions[0].client, local);

    // The connection closes; the relay was never released.
    conn.close().await.unwrap();
    eventually("the session to end", || {
        server.stats().active_allocations == 0
    })
    .await;

    assert!(server.sessions().is_empty());
    c.close().await.unwrap();

    // The port is free again, for a UDP client as well.
    let again = client(server.local_addr(), "alice", "wonderland").await;
    let relay_addr = relay_roundtrip(&again).await.unwrap();
    assert_eq!(relay_addr.port(), relay_port);
    again.close().await.unwrap();
    assert_eq!(server.stats().total_allocations, 2);
    server.stop().await.unwrap();
}

#[tokio::test]
async fn sessions_are_listed_and_can_be_disconnected() {
    let server = TurnServer::start(&config(free_port())).await.unwrap();
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let local = socket.local_addr().unwrap();
    let c = client_on(socket, server.local_addr(), "alice", "wonderland").await;
    let relay = c.allocate().await.unwrap();
    let relay_addr = relay.local_addr().unwrap();

    // The session is there, with its user, the moment the client has its
    // relay.
    let sessions = server.sessions();
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.user, "alice");
    assert_eq!(session.client, local);
    assert_eq!(session.relay_addr, relay_addr);
    assert_eq!(session.transport, yourturn::server::Transport::Udp);

    assert!(server.disconnect(session.id));
    assert!(!server.disconnect(session.id), "it is gone already");
    assert!(!server.disconnect(9999));
    assert!(server.sessions().is_empty());
    assert_eq!(server.stats().active_allocations, 0);
    // Its relay port is free right away…
    eventually("the relay port", || {
        std::net::UdpSocket::bind(relay_addr).is_ok()
    })
    .await;
    // …and nothing reaches the device through it any more.
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    peer.send_to(b"anyone there?", relay_addr).await.unwrap();
    let mut buf = [0u8; 64];
    assert!(
        tokio::time::timeout(Duration::from_millis(300), relay.recv_from(&mut buf))
            .await
            .is_err()
    );

    // Disconnecting is not a ban: the device can come back.
    let back = client(server.local_addr(), "alice", "wonderland").await;
    relay_roundtrip(&back).await.unwrap();
    back.close().await.unwrap();
    assert_eq!(server.stats().total_allocations, 2);

    c.close().await.unwrap();
    server.stop().await.unwrap();
}

/// Two devices that both use this server talk through it without their
/// packets ever leaving it. With a public relay address that would need a
/// router that sends packets back where they came from; many don't.
#[tokio::test]
async fn sessions_of_one_server_reach_each_other_directly() {
    // An address no packet could really be sent to from here.
    let public: IpAddr = "203.0.113.9".parse().unwrap();
    let cfg = RuntimeConfig {
        relay_ip: public,
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let a = client(server.local_addr(), "alice", "wonderland").await;
    let b = client(server.local_addr(), "alice", "wonderland").await;
    let relay_a = a.allocate().await.unwrap();
    let relay_b = b.allocate().await.unwrap();
    let (addr_a, addr_b) = (relay_a.local_addr().unwrap(), relay_b.local_addr().unwrap());
    assert_eq!((addr_a.ip(), addr_b.ip()), (public, public));

    // Each side allows the other by sending to it first.
    relay_b.send_to(b"knock", addr_a).await.unwrap();
    relay_a.send_to(b"hello b", addr_b).await.unwrap();
    let mut buf = [0u8; 64];
    let (n, from) = tokio::time::timeout(Duration::from_secs(5), relay_b.recv_from(&mut buf))
        .await
        .expect("a's packet must reach b inside the server")
        .unwrap();
    assert_eq!((&buf[..n], from), (&b"hello b"[..], addr_a));

    relay_b.send_to(b"hello a", addr_a).await.unwrap();
    loop {
        let (n, from) = tokio::time::timeout(Duration::from_secs(5), relay_a.recv_from(&mut buf))
            .await
            .expect("b's packet must reach a inside the server")
            .unwrap();
        assert_eq!(from, addr_b);
        if &buf[..n] == b"hello a" {
            break;
        }
    }
    let stats = server.stats();
    assert!(
        stats.sent_bytes >= 14 && stats.received_bytes >= 14,
        "{stats:?}"
    );

    a.close().await.unwrap();
    b.close().await.unwrap();
    server.stop().await.unwrap();
}

/// Whoever has the password can send packets through the relay. From a
/// public relay address they must not reach this computer or its network.
#[tokio::test]
async fn a_public_relay_does_not_reach_this_computer() {
    for lan_peers in [LanPeers::Auto, LanPeers::Allow] {
        let cfg = RuntimeConfig {
            relay_ip: "203.0.113.9".parse().unwrap(),
            lan_peers,
            ..config(free_port())
        };
        let server = TurnServer::start(&cfg).await.unwrap();
        let c = client(server.local_addr(), "alice", "wonderland").await;
        let relay = c.allocate().await.unwrap();
        let relay_port = relay.local_addr().unwrap().port();

        // Something on this computer that only listens on 127.0.0.1.
        let local = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        relay
            .send_to(b"let me in", local.local_addr().unwrap())
            .await
            .unwrap();
        let mut buf = [0u8; 64];
        assert!(
            tokio::time::timeout(Duration::from_millis(400), local.recv_from(&mut buf))
                .await
                .is_err(),
            "{lan_peers:?}: a packet reached 127.0.0.1 through the relay"
        );
        // And nothing from there is passed on to the device.
        local
            .send_to(b"psst", (LOCALHOST, relay_port))
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(400), relay.recv_from(&mut buf))
                .await
                .is_err()
        );
        let stats = server.stats();
        assert_eq!(stats.blocked_packets, 2, "{stats:?}");
        assert_eq!(stats.relayed_bytes, 0, "{stats:?}");

        c.close().await.unwrap();
        server.stop().await.unwrap();
    }
}

/// What is listed under `allowed_peers` is reachable whatever the other
/// rules say; what is listed under `denied_peers` never is.
#[tokio::test]
async fn listed_peers_are_always_or_never_reachable() {
    // Two things on this computer; a public relay reaches neither.
    let allowed = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cfg = RuntimeConfig {
        relay_ip: "203.0.113.9".parse().unwrap(),
        allowed_peers: vec![
            format!("127.0.0.1:{}", allowed.local_addr().unwrap().port())
                .parse()
                .unwrap(),
        ],
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let c = client(server.local_addr(), "alice", "wonderland").await;
    let relay = c.allocate().await.unwrap();
    let relay_port = relay.local_addr().unwrap().port();
    let mut buf = [0u8; 64];

    relay
        .send_to(b"hello", allowed.local_addr().unwrap())
        .await
        .unwrap();
    relay
        .send_to(b"hello", other.local_addr().unwrap())
        .await
        .unwrap();
    let (n, _) = tokio::time::timeout(Duration::from_secs(5), allowed.recv_from(&mut buf))
        .await
        .expect("the listed address is reachable")
        .unwrap();
    assert_eq!(&buf[..n], b"hello");
    assert!(
        tokio::time::timeout(Duration::from_millis(300), other.recv_from(&mut buf))
            .await
            .is_err(),
        "only the listed port is"
    );
    // And back.
    allowed
        .send_to(b"welcome", (LOCALHOST, relay_port))
        .await
        .unwrap();
    let (n, _) = tokio::time::timeout(Duration::from_secs(5), relay.recv_from(&mut buf))
        .await
        .expect("the answer comes back")
        .unwrap();
    assert_eq!(&buf[..n], b"welcome");
    assert_eq!(server.stats().blocked_packets, 1);
    c.close().await.unwrap();
    server.stop().await.unwrap();

    // A relay for this computer reaches everything on it, except what is
    // denied.
    let denied = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cfg = RuntimeConfig {
        denied_peers: vec![format!("127.0.0.1:{}", denied.local_addr().unwrap().port())
            .parse()
            .unwrap()],
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let c = client(server.local_addr(), "alice", "wonderland").await;
    let relay = c.allocate().await.unwrap();
    let relay_port = relay.local_addr().unwrap().port();
    relay
        .send_to(b"hello", denied.local_addr().unwrap())
        .await
        .unwrap();
    relay
        .send_to(b"hello", other.local_addr().unwrap())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), other.recv_from(&mut buf))
        .await
        .expect("an address that is not listed is reachable")
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), denied.recv_from(&mut buf))
            .await
            .is_err(),
        "a packet reached a denied address"
    );
    // Nothing a denied address sends is passed on either.
    denied
        .send_to(b"psst", (LOCALHOST, relay_port))
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), relay.recv_from(&mut buf))
            .await
            .is_err()
    );
    assert_eq!(server.stats().blocked_packets, 2);
    c.close().await.unwrap();
    server.stop().await.unwrap();
}

/// What else runs on the server computer is none of a session's business:
/// packets to the computer's own address never pass a firewall.
#[tokio::test]
async fn a_public_relay_does_not_reach_the_computers_own_address() {
    // An address of this computer that is not 127.0.0.1, if it has one
    // that can be used.
    let mut service = None;
    for own in yourturn::net::own_addresses() {
        let usable = matches!(own, IpAddr::V4(v4) if !v4.is_link_local());
        if !usable {
            continue;
        }
        if let Ok(socket) = UdpSocket::bind((own, 0)).await {
            service = Some((own, socket));
            break;
        }
    }
    let Some((own, service)) = service else {
        return;
    };
    let service_addr = service.local_addr().unwrap();
    for allowed in [false, true] {
        let cfg = RuntimeConfig {
            listen_ip: "0.0.0.0".parse().unwrap(),
            relay_ip: "203.0.113.9".parse().unwrap(),
            // Even where local networks are reachable.
            lan_peers: LanPeers::Allow,
            allowed_peers: if allowed {
                vec![service_addr.to_string().parse().unwrap()]
            } else {
                Vec::new()
            },
            ..config(free_port())
        };
        let server = TurnServer::start(&cfg).await.unwrap();
        let port = server.local_addr().port();
        let c = client((LOCALHOST, port).into(), "alice", "wonderland").await;
        let relay = c.allocate().await.unwrap();
        relay.send_to(b"let me in", service_addr).await.unwrap();
        let mut buf = [0u8; 64];
        let arrived = tokio::time::timeout(Duration::from_millis(500), service.recv_from(&mut buf))
            .await
            .is_ok();
        assert_eq!(server.stats().blocked_packets, u64::from(!allowed));
        // (Whether an allowed packet arrives is up to the system: a
        // firewall on Windows may have its own opinion.)
        if !allowed || cfg!(unix) {
            assert_eq!(arrived, allowed, "own address {own}, listed: {allowed}");
        }
        c.close().await.unwrap();
        server.stop().await.unwrap();
    }
}

#[tokio::test]
async fn every_user_has_a_password_of_their_own() {
    let cfg = RuntimeConfig {
        users: vec![
            ("phone".into(), "pw-of-the-phone".into()),
            ("laptop".into(), "pw-of-the-laptop".into()),
        ],
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    for (user, password) in [
        ("alice", "wonderland"),
        ("phone", "pw-of-the-phone"),
        ("laptop", "pw-of-the-laptop"),
    ] {
        let c = client(server.local_addr(), user, password).await;
        relay_roundtrip(&c)
            .await
            .unwrap_or_else(|e| panic!("{user}: {e:#}"));
        c.close().await.unwrap();
    }
    // Not with somebody else's password.
    let c = client(server.local_addr(), "phone", "pw-of-the-laptop").await;
    assert!(c.allocate().await.is_err());
    c.close().await.unwrap();

    // The session list says who is who.
    let c = client(server.local_addr(), "laptop", "pw-of-the-laptop").await;
    let _relay = c.allocate().await.unwrap();
    assert_eq!(server.sessions()[0].user, "laptop");
    c.close().await.unwrap();
    server.stop().await.unwrap();
}

/// A device on two networks serves both: a client gets a relay on the
/// address of the network it is on. And when the device moves to another
/// network, the running server follows.
#[tokio::test]
async fn every_network_is_served_and_changes_apply_live() {
    let port = free_port();
    let elsewhere: IpAddr = "192.0.2.1".parse().unwrap();
    let net = |interface: &str, ip: IpAddr, prefix| LocalAddress {
        interface: interface.into(),
        ip,
        is_virtual: false,
        prefix,
    };
    let cfg = RuntimeConfig {
        listen_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        // The main address is on another network than the clients here.
        relay_ip: elsewhere,
        relay_ip_auto: true,
        extra_ips: vec![LOCALHOST],
        local_nets: vec![net("eth0", elsewhere, 24), net("lo", LOCALHOST, 8)],
        tcp: true,
        ..config(port)
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let info = server.info();
    assert_eq!(info.addresses(), [elsewhere, LOCALHOST]);
    assert_eq!(info.turn_urls().len(), 4);
    let addr = SocketAddr::new(LOCALHOST, port);

    // Over UDP the client's own address tells its network…
    let udp = client(addr, "alice", "wonderland").await;
    assert_eq!(relay_roundtrip(&udp).await.unwrap().ip(), LOCALHOST);
    // …over TCP, the address it connected to.
    let tcp = tcp_client(addr, "alice", "wonderland").await;
    assert_eq!(relay_roundtrip(&tcp).await.unwrap().ip(), LOCALHOST);

    // The device moves to another network. Open sessions stay.
    let staying = client(addr, "alice", "wonderland").await;
    let open = staying.allocate().await.unwrap();
    let moved: IpAddr = "127.0.0.2".parse().unwrap();
    assert!(server.set_addresses(AddressBook::fixed(moved)));
    assert!(
        !server.set_addresses(AddressBook::fixed(moved)),
        "no change"
    );
    let info = server.info();
    assert_eq!(info.addresses(), [moved]);
    assert_eq!(
        info.turn_url(),
        format!("turn:127.0.0.2:{port}?transport=udp")
    );
    let other = client(addr, "alice", "wonderland").await;
    let relay = other.allocate().await.unwrap();
    assert_eq!(relay.local_addr().unwrap().ip(), moved);
    assert_eq!(server.stats().active_allocations, 2);
    assert_eq!(open.local_addr().unwrap().ip(), LOCALHOST);

    for c in [udp, tcp, staying, other] {
        c.close().await.unwrap();
    }
    server.stop().await.unwrap();
}

/// Sends raw text to the API and returns the whole answer.
async fn raw_http(api: SocketAddr, request: &str) -> String {
    use tokio::io::AsyncReadExt;
    let mut stream = TcpStream::connect(api).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

#[tokio::test]
async fn the_api_lists_and_disconnects_sessions() {
    use yourturn::api::request;
    let cfg = RuntimeConfig {
        api: Some(ApiSettings {
            listen: "127.0.0.1:0".parse().unwrap(),
            token: None,
        }),
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let api = server.api_addr().expect("the API is on");

    let c = client(server.local_addr(), "alice", "wonderland").await;
    let _relay = c.allocate().await.unwrap();

    let (code, body) = request(api, None, "GET", "/status").await.unwrap();
    assert_eq!(code, 200, "{body}");
    let status: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status["version"], yourturn::VERSION);
    assert_eq!(status["sessions"], 1);
    assert_eq!(status["port"], server.local_addr().port());

    let (code, sessions_body) = request(api, None, "GET", "/sessions").await.unwrap();
    assert_eq!(code, 200);
    let sessions: serde_json::Value = serde_json::from_str(&sessions_body).unwrap();
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["user"], "alice");
    assert_eq!(sessions[0]["transport"], "udp");
    let id = sessions[0]["id"].as_u64().unwrap();

    let (code, metrics) = request(api, None, "GET", "/metrics").await.unwrap();
    assert_eq!(code, 200);
    assert!(
        metrics.contains("yourturn_sessions{transport=\"udp\"} 1\n"),
        "{metrics}"
    );
    assert!(metrics.contains("yourturn_sessions_total 1\n"), "{metrics}");
    assert!(metrics.contains("# TYPE yourturn_relayed_bytes_total counter\n"));
    // The API never shows a password.
    for text in [&body, &sessions_body, &metrics] {
        assert!(!text.contains("wonderland"));
    }

    let (code, _) = request(api, None, "POST", "/sessions/9999/disconnect")
        .await
        .unwrap();
    assert_eq!(code, 404);
    let path = format!("/sessions/{id}/disconnect");
    let (code, _) = request(api, None, "GET", &path).await.unwrap();
    assert_eq!(code, 405, "reading must never disconnect");
    assert_eq!(server.sessions().len(), 1);
    let (code, body) = request(api, None, "POST", &path).await.unwrap();
    assert_eq!(code, 200, "{body}");
    assert!(server.sessions().is_empty());
    assert_eq!(request(api, None, "GET", "/nope").await.unwrap().0, 404);
    assert_eq!(request(api, None, "POST", "/status").await.unwrap().0, 405);

    // A web page in a browser on this computer must not get in: neither
    // with a request of its own, nor by pointing its domain at 127.0.0.1.
    let from_a_page = format!(
        "POST /sessions/1/disconnect HTTP/1.1\r\nHost: {api}\r\nOrigin: https://evil.example\r\n\r\n"
    );
    assert!(raw_http(api, &from_a_page)
        .await
        .starts_with("HTTP/1.1 403"));
    let rebound = "GET /sessions HTTP/1.1\r\nHost: evil.example:3480\r\n\r\n";
    assert!(raw_http(api, rebound).await.starts_with("HTTP/1.1 403"));
    assert!(raw_http(api, "nonsense\r\n\r\n")
        .await
        .starts_with("HTTP/1.1 400"));

    c.close().await.unwrap();
    server.stop().await.unwrap();
    TcpListener::bind(api).await.expect("API port released");
}

/// Connections that are opened and then say nothing must not keep the API
/// from answering (they did, up to 0.4.0: sixteen were enough).
#[tokio::test]
async fn idle_connections_do_not_block_the_api() {
    use yourturn::api::request;
    let cfg = RuntimeConfig {
        api: Some(ApiSettings {
            listen: "127.0.0.1:0".parse().unwrap(),
            token: None,
        }),
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let api = server.api_addr().unwrap();
    let mut idle = Vec::new();
    for _ in 0..100 {
        idle.push(TcpStream::connect(api).await.unwrap());
    }
    for _ in 0..3 {
        let (code, body) = request(api, None, "GET", "/status").await.unwrap();
        assert_eq!(code, 200, "{body}");
    }
    server.stop().await.unwrap();
}

#[tokio::test]
async fn the_api_asks_for_its_token() {
    use yourturn::api::request;
    let cfg = RuntimeConfig {
        api: Some(ApiSettings {
            listen: "127.0.0.1:0".parse().unwrap(),
            token: Some("s3cret-token".into()),
        }),
        ..config(free_port())
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let api = server.api_addr().unwrap();
    for path in ["/status", "/sessions", "/metrics"] {
        assert_eq!(request(api, None, "GET", path).await.unwrap().0, 401);
        assert_eq!(
            request(api, Some("wrong"), "GET", path).await.unwrap().0,
            401
        );
        assert_eq!(
            request(api, Some("s3cret-token"), "GET", path)
                .await
                .unwrap()
                .0,
            200
        );
    }
    let (code, _) = request(api, None, "POST", "/sessions/1/disconnect")
        .await
        .unwrap();
    assert_eq!(code, 401);
    // With a token, any host name will do (a server reached by its name).
    let named = "GET /status HTTP/1.1\r\nHost: turn.example.com\r\nAuthorization: Bearer s3cret-token\r\n\r\n";
    assert!(raw_http(api, named).await.starts_with("HTTP/1.1 200"));
    server.stop().await.unwrap();

    // A busy API port is a clear error, and nothing is left running.
    let blocker = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = free_port();
    let cfg = RuntimeConfig {
        api: Some(ApiSettings {
            listen: blocker.local_addr().unwrap(),
            token: None,
        }),
        ..config(port)
    };
    let message = format!(
        "{:#}",
        TurnServer::start(&cfg).await.err().expect("must fail")
    );
    assert!(message.contains("API address"), "{message}");
    std::net::UdpSocket::bind(("127.0.0.1", port)).expect("TURN port not kept");
}

/// A user name is whatever a stranger sends. It must not be able to add
/// lines to the log or send control codes to the terminal showing it.
#[tokio::test]
async fn a_user_name_cannot_forge_log_lines() {
    yourturn::logging::init(false, false);
    let server = TurnServer::start(&config(free_port())).await.unwrap();
    let name = "eve\n23:59:59 INFO  New relay session: user \"admin\"\u{1b}[2J";
    let c = client(server.local_addr(), name, "whatever").await;
    assert!(c.allocate().await.is_err());
    c.close().await.unwrap();
    server.stop().await.unwrap();

    let log = yourturn::logging::text();
    let line = log
        .lines()
        .find(|l| l.contains("Rejected login of user \"eve"))
        .unwrap_or_else(|| panic!("the rejected login is logged:\n{log}"));
    assert!(
        line.contains("eve\\n23:59:59 INFO  New relay session: user \"admin\"\\u{1b}[2J"),
        "{line}"
    );
    assert!(!log.contains('\u{1b}'));
    assert!(!log
        .lines()
        .any(|l| l.starts_with("23:59:59 INFO  New relay session")));
}
