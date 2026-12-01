//! End-to-end tests: a real TURN client talks to a real YourTURN server over
//! loopback UDP.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use turn::client::{Client, ClientConfig};
use webrtc_util::Conn;
use yourturn::auth::generate_rest_credentials;
use yourturn::config::RuntimeConfig;
use yourturn::controller::{Controller, Status};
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
    }
}

async fn client(server: SocketAddr, username: &str, password: &str) -> Client {
    let conn = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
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
