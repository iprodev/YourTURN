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
use yourturn::config::RuntimeConfig;
use yourturn::config::TlsSettings;
use yourturn::controller::{Controller, Status};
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
        username: "alice".into(),
        password: "wonderland".into(),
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

fn fake_detect(_ipv6: bool) -> Option<IpAddr> {
    Some(IpAddr::V4(Ipv4Addr::from(
        FAKE_LAN_IP.load(Ordering::SeqCst),
    )))
}

/// When the auto-detected address changes, the server restarts with the new
/// one by itself, without ever reporting "stopped" in between.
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
                !keeps_running || !matches!(status, Status::Stopped),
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
