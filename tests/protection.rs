//! The server under pressure: strangers who flood it or guess passwords,
//! and users who take more than their share. A client that says exactly
//! what each test needs talks to a real server over loopback.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use stun::agent::TransactionId;
use stun::attributes::*;
use stun::error_code::ErrorCodeAttribute;
use stun::integrity::MessageIntegrity;
use stun::message::*;
use stun::textattrs::{Nonce, Realm, Username};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpSocket, UdpSocket};
use yourturn::auth::generate_rest_credentials;
use yourturn::config::{LanPeers, RuntimeConfig};
use yourturn::engine::proto::channum::ChannelNumber;
use yourturn::engine::proto::lifetime::Lifetime;
use yourturn::engine::proto::peeraddr::PeerAddress;
use yourturn::engine::proto::reqtrans::RequestedTransport;
use yourturn::engine::proto::PROTO_UDP;
use yourturn::stream::read_frame;
use yourturn::TurnServer;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const REALM: &str = "yourturn";

fn free_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn config() -> RuntimeConfig {
    RuntimeConfig {
        listen_ip: LOCALHOST,
        port: free_port(),
        relay_ip: LOCALHOST,
        relay_ip_auto: false,
        extra_ips: Vec::new(),
        local_nets: Vec::new(),
        username: "alice".into(),
        password: "wonderland".into(),
        users: vec![("phone".into(), "pw-of-the-phone".into())],
        lan_peers: LanPeers::Auto,
        allowed_peers: Vec::new(),
        denied_peers: Vec::new(),
        max_sessions: None,
        max_sessions_per_ip: 0,
        max_sessions_per_user: 0,
        max_failed_logins: 0,
        warnings: Vec::new(),
        api: None,
        realm: REALM.into(),
        relay_ports: None,
        shared_secret: None,
        tcp: false,
        tls: None,
        domain: None,
    }
}

/// The error code of an answer; 0 for a success.
fn code(m: &Message) -> u16 {
    if m.typ.class == CLASS_SUCCESS_RESPONSE {
        return 0;
    }
    let mut code = ErrorCodeAttribute::default();
    code.get_from(m).expect("an error answer has a code");
    code.code.0
}

fn udp() -> Box<dyn Setter> {
    Box::new(RequestedTransport {
        protocol: PROTO_UDP,
    })
}

fn lifetime(seconds: u64) -> Box<dyn Setter> {
    Box::new(Lifetime(Duration::from_secs(seconds)))
}

fn peer(addr: SocketAddr) -> Box<dyn Setter> {
    Box::new(PeerAddress {
        ip: addr.ip(),
        port: addr.port(),
    })
}

/// Builds a request; with `login`, signed with these credentials.
fn request(
    method: Method,
    attrs: Vec<Box<dyn Setter>>,
    login: Option<(&str, &str, &str)>,
) -> Message {
    let mut setters: Vec<Box<dyn Setter>> = vec![
        Box::new(TransactionId::new()),
        Box::new(MessageType::new(method, CLASS_REQUEST)),
    ];
    setters.extend(attrs);
    if let Some((username, password, nonce)) = login {
        setters.push(Box::new(Username::new(ATTR_USERNAME, username.to_owned())));
        setters.push(Box::new(Realm::new(ATTR_REALM, REALM.to_owned())));
        setters.push(Box::new(Nonce::new(ATTR_NONCE, nonce.to_owned())));
        setters.push(Box::new(MessageIntegrity::new_long_term_integrity(
            username.to_owned(),
            REALM.to_owned(),
            password.to_owned(),
        )));
    }
    let mut message = Message::new();
    message.build(&setters).unwrap();
    message
}

fn decode(raw: &[u8]) -> Message {
    let mut message = Message::new();
    message.raw = raw.to_vec();
    message.decode().expect("the server speaks STUN");
    message
}

/// A TURN client over UDP that does what it is told and nothing else.
struct Raw {
    socket: UdpSocket,
    server: SocketAddr,
    username: String,
    password: String,
    nonce: String,
    /// Sends a request again while no answer comes, as real clients do
    /// over UDP. Off where a test counts what the server saw.
    patient: bool,
}

impl Raw {
    async fn new(server: SocketAddr, username: &str, password: &str) -> Self {
        Self::bound("127.0.0.1:0", server, username, password).await
    }

    async fn bound(local: &str, server: SocketAddr, username: &str, password: &str) -> Self {
        Self {
            socket: UdpSocket::bind(local).await.unwrap(),
            server,
            username: username.into(),
            password: password.into(),
            nonce: String::new(),
            patient: false,
        }
    }

    /// Sends a request and waits for its answer. `None` if none comes.
    async fn ask(
        &self,
        method: Method,
        attrs: Vec<Box<dyn Setter>>,
        login: bool,
    ) -> Option<Message> {
        let login = login.then_some((
            self.username.as_str(),
            self.password.as_str(),
            self.nonce.as_str(),
        ));
        let message = request(method, attrs, login);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut buf = [0u8; 2048];
        loop {
            self.socket
                .send_to(&message.raw, self.server)
                .await
                .unwrap();
            // A packet may get lost, above all while the server is being
            // flooded: a patient client asks again.
            let again = if self.patient {
                (Instant::now() + Duration::from_millis(200)).min(deadline)
            } else {
                deadline
            };
            while let Some(left) = again.checked_duration_since(Instant::now()) {
                let Ok(received) =
                    tokio::time::timeout(left, self.socket.recv_from(&mut buf)).await
                else {
                    break;
                };
                let (n, _) = received.unwrap();
                // Not relayed data, and not the late answer to something
                // else.
                if buf[0] >> 6 != 0 {
                    continue;
                }
                let answer = decode(&buf[..n]);
                if answer.transaction_id == message.transaction_id {
                    return Some(answer);
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
        }
    }

    /// Asks without credentials, as every client does first, and keeps the
    /// nonce of the answer.
    async fn challenge(&mut self) -> u16 {
        let answer = self
            .ask(METHOD_ALLOCATE, vec![udp()], false)
            .await
            .expect("an answer to a request without credentials");
        let mut nonce = Nonce::new(ATTR_NONCE, String::new());
        nonce.get_from(&answer).expect("a nonce");
        self.nonce = nonce.text;
        code(&answer)
    }

    /// Asks for a relay with the nonce it has. A 438 brings a new nonce,
    /// which is kept.
    async fn allocate(&mut self) -> u16 {
        let answer = self
            .ask(METHOD_ALLOCATE, vec![udp()], true)
            .await
            .expect("an answer to Allocate");
        let mut nonce = Nonce::new(ATTR_NONCE, String::new());
        if nonce.get_from(&answer).is_ok() {
            self.nonce = nonce.text;
        }
        code(&answer)
    }

    /// Logs in as a well-behaved client does. The code of the last answer.
    async fn login(&mut self) -> u16 {
        assert_eq!(self.challenge().await, 401);
        self.allocate().await
    }

    /// The code of the answer and the lifetime it grants.
    async fn refresh(&self, seconds: u64) -> (u16, Option<u64>) {
        let answer = self
            .ask(METHOD_REFRESH, vec![lifetime(seconds)], true)
            .await
            .expect("an answer to Refresh");
        let mut granted = Lifetime::default();
        let seconds = match granted.get_from(&answer) {
            Ok(()) => Some(granted.0.as_secs()),
            Err(_) => None,
        };
        (code(&answer), seconds)
    }
}

/// Waits (a few seconds at most) until `condition` holds.
async fn eventually(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Requests without a password cost the server nothing it keeps, and get
/// only so many answers: it is of no use for flooding somebody else, and a
/// flood does not get in the way of its users.
#[tokio::test(flavor = "multi_thread")]
async fn a_flood_of_requests_from_strangers_is_shrugged_off() {
    let server = TurnServer::start(&config()).await.unwrap();
    let addr = server.local_addr();

    // On Linux every 127.x.x.x address is this computer, so the flood can
    // come from another address than the user.
    let from = if cfg!(target_os = "linux") {
        "127.0.0.2:0"
    } else {
        "127.0.0.1:0"
    };
    let flood = UdpSocket::bind(from).await.unwrap();
    let junk = request(METHOD_ALLOCATE, vec![udp()], None);
    let started = Instant::now();
    let sender = async {
        for i in 0..20_000u32 {
            // Some systems refuse to send this fast now and then.
            let _ = flood.send_to(&junk.raw, addr).await;
            if i % 64 == 0 {
                tokio::task::yield_now().await;
            }
        }
    };
    let counter = async {
        let mut answers = 0u32;
        let mut buf = [0u8; 512];
        while let Ok(Ok(_)) =
            tokio::time::timeout(Duration::from_millis(400), flood.recv_from(&mut buf)).await
        {
            answers += 1;
        }
        answers
    };
    // A user logs in while the flood is on (where it comes from another
    // address), and right after it.
    let user = async {
        if cfg!(target_os = "linux") {
            let mut c = Raw::new(addr, "alice", "wonderland").await;
            c.patient = true;
            assert_eq!(c.login().await, 0, "during the flood");
        }
    };
    let ((), answers, ()) = tokio::join!(sender, counter, user);
    let seconds = started.elapsed().as_secs() + 2;
    assert!(answers > 0, "the first requests are answered");
    assert!(
        u64::from(answers) <= 200 * seconds,
        "{answers} answers to 20000 requests in about {seconds} s"
    );

    // A second later the address is served again, like everybody.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let mut c = Raw::new(addr, "alice", "wonderland").await;
    let asked = Instant::now();
    assert_eq!(c.login().await, 0);
    assert!(asked.elapsed() < Duration::from_secs(1));
    // Nobody got near a password.
    assert_eq!(server.stats().failed_logins, 0);
    server.stop().await.unwrap();
}

/// The nonce is checked before the password. Only a nonce this server
/// handed out to this address gets a password looked at, so a request with
/// a made-up sender can neither have passwords tried nor get the real
/// owner of the address paused.
#[tokio::test]
async fn a_request_without_a_good_nonce_is_asked_again_not_checked() {
    let server = TurnServer::start(&config()).await.unwrap();
    let mut c = Raw::new(server.local_addr(), "alice", "a wrong password").await;

    for made_up in [
        "obMatJos2gAAAffffffff000000000000000000000000",
        "whatever",
        "",
    ] {
        c.nonce = made_up.into();
        assert_eq!(c.allocate().await, 438, "{made_up:?}");
    }
    assert_eq!(server.stats().failed_logins, 0, "no password was looked at");

    // The 438 brought a good nonce. Now the password counts.
    assert_eq!(c.allocate().await, 401);
    assert_eq!(server.stats().failed_logins, 1);
    c.username = "nobody".into();
    assert_eq!(c.allocate().await, 401);
    assert_eq!(server.stats().failed_logins, 2);
    c.username = "alice".into();
    c.password = "wonderland".into();
    assert_eq!(c.allocate().await, 0);
    assert_eq!(server.sessions().len(), 1);
    server.stop().await.unwrap();
}

/// Whoever keeps guessing is ignored for a while, with the right password
/// too. Sessions that are open carry on.
#[tokio::test]
async fn an_address_that_guesses_passwords_is_paused() {
    yourturn::logging::init(false, false);
    let cfg = RuntimeConfig {
        max_failed_logins: 5,
        ..config()
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let addr = server.local_addr();

    let mut user = Raw::new(addr, "alice", "wonderland").await;
    assert_eq!(user.login().await, 0);

    let mut guesser = Raw::new(addr, "alice", "").await;
    assert_eq!(guesser.challenge().await, 401);
    for guess in ["123456", "password", "alice", "wonderland1", "letmein"] {
        guesser.password = guess.into();
        assert_eq!(guesser.allocate().await, 401);
    }
    assert_eq!(server.stats().failed_logins, 5);
    // The next guess would have been right.
    guesser.password = "wonderland".into();
    assert_eq!(guesser.allocate().await, 401, "paused");
    assert_eq!(server.stats().failed_logins, 5, "and not even looked at");
    // The same for everybody else at that address…
    let mut late = Raw::new(addr, "phone", "pw-of-the-phone").await;
    assert_eq!(late.login().await, 401);
    // …but not for the session that was open.
    assert_eq!(user.refresh(600).await, (0, Some(600)));
    assert_eq!(server.sessions().len(), 1);

    let log = yourturn::logging::text();
    assert!(
        log.contains("Too many failed logins from 127.0.0.1"),
        "{log}"
    );
    assert!(log.contains("wrong password"), "{log}");
    server.stop().await.unwrap();
}

/// One address, one user and the server as a whole each take only so many
/// sessions.
#[tokio::test]
async fn sessions_are_limited() {
    // Per address.
    let cfg = RuntimeConfig {
        max_sessions_per_ip: 2,
        ..config()
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let addr = server.local_addr();
    let mut a = Raw::new(addr, "alice", "wonderland").await;
    let mut b = Raw::new(addr, "phone", "pw-of-the-phone").await;
    let mut c = Raw::new(addr, "alice", "wonderland").await;
    assert_eq!(a.login().await, 0);
    assert_eq!(b.login().await, 0);
    assert_eq!(c.login().await, 486, "Allocation Quota Reached");
    assert_eq!(server.sessions().len(), 2);
    assert_eq!(server.stats().refused_sessions, 1);
    // Giving one back makes room.
    assert_eq!(a.refresh(0).await, (0, Some(0)));
    assert_eq!(c.allocate().await, 0);
    assert_eq!(server.sessions().len(), 2);
    server.stop().await.unwrap();

    // Per user.
    let cfg = RuntimeConfig {
        max_sessions_per_user: 1,
        ..config()
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let addr = server.local_addr();
    let mut a = Raw::new(addr, "alice", "wonderland").await;
    let mut b = Raw::new(addr, "alice", "wonderland").await;
    let mut c = Raw::new(addr, "phone", "pw-of-the-phone").await;
    assert_eq!(a.login().await, 0);
    assert_eq!(b.login().await, 486);
    assert_eq!(c.login().await, 0);
    server.stop().await.unwrap();

    // All in all.
    let cfg = RuntimeConfig {
        max_sessions: Some(2),
        ..config()
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let addr = server.local_addr();
    let mut a = Raw::new(addr, "alice", "wonderland").await;
    let mut b = Raw::new(addr, "alice", "wonderland").await;
    let mut c = Raw::new(addr, "phone", "pw-of-the-phone").await;
    assert_eq!(a.login().await, 0);
    assert_eq!(b.login().await, 0);
    assert_eq!(c.login().await, 508, "Insufficient Capacity");
    // Ending one here makes room at once.
    let first = server.sessions()[0].id;
    assert!(server.disconnect(first));
    assert_eq!(c.allocate().await, 0);
    // And its device gets a new one on the same socket straight away,
    // if there is room.
    let second = server.sessions()[0].id;
    assert!(server.disconnect(second));
    assert_eq!(a.allocate().await, 0);
    assert_eq!(server.sessions().len(), 2);
    assert_eq!(server.stats().refused_sessions, 1);
    server.stop().await.unwrap();
}

/// A session opened with time-limited credentials ends when they do, no
/// matter how often it is refreshed (it did not, up to 0.4.0).
#[tokio::test]
async fn a_session_ends_with_its_time_limited_credentials() {
    let secret = "a-shared-secret-for-the-tests";
    let cfg = RuntimeConfig {
        shared_secret: Some(secret.into()),
        ..config()
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let (username, password) = generate_rest_credentials(secret, Duration::from_secs(3), None);
    let made = Instant::now();
    let mut c = Raw::new(server.local_addr(), &username, &password).await;
    assert_eq!(c.challenge().await, 401);

    let answer = c.ask(METHOD_ALLOCATE, vec![udp()], true).await.unwrap();
    assert_eq!(code(&answer), 0);
    let mut granted = Lifetime::default();
    granted.get_from(&answer).unwrap();
    assert!(
        (1..=3).contains(&granted.0.as_secs()),
        "the session is promised {granted} at most"
    );
    // Asking for more does not get more.
    let (refreshed, seconds) = c.refresh(3600).await;
    assert_eq!(refreshed, 0);
    assert!(seconds.is_some_and(|s| s <= 3), "{seconds:?}");
    assert_eq!(server.sessions().len(), 1);

    eventually("the session to end", || server.sessions().is_empty()).await;
    assert!(
        made.elapsed() < Duration::from_millis(4500),
        "it ended {:?} after credentials good for 3 s were made",
        made.elapsed()
    );
    // And these credentials open no new one, once their last second is
    // over.
    tokio::time::sleep(
        (made + Duration::from_millis(3200)).saturating_duration_since(Instant::now()),
    )
    .await;
    assert_eq!(c.refresh(600).await.0, 401);
    assert_eq!(c.allocate().await, 401);
    assert!(server.sessions().is_empty());
    server.stop().await.unwrap();
}

/// One session holds only so many permissions and channels.
#[tokio::test]
async fn permissions_and_channels_are_limited_per_session() {
    let server = TurnServer::start(&config()).await.unwrap();
    let mut c = Raw::new(server.local_addr(), "alice", "wonderland").await;
    assert_eq!(c.login().await, 0);
    let address = |i: u32| SocketAddr::new(Ipv4Addr::from(0xc633_6400 + i).into(), 4000);

    // 256 fit, in any number of requests.
    for i in 0..256 {
        let answer = c
            .ask(METHOD_CREATE_PERMISSION, vec![peer(address(i))], true)
            .await
            .unwrap();
        assert_eq!(code(&answer), 0, "permission {i}");
    }
    let one_more = c
        .ask(METHOD_CREATE_PERMISSION, vec![peer(address(256))], true)
        .await
        .unwrap();
    assert_eq!(code(&one_more), 508);
    // Refreshing the ones it has still works.
    let again = c
        .ask(METHOD_CREATE_PERMISSION, vec![peer(address(7))], true)
        .await
        .unwrap();
    assert_eq!(code(&again), 0);

    // Channels: one per peer it has a permission for, and no more.
    for i in 0..256u32 {
        let channel = Box::new(ChannelNumber(0x4000 + i as u16));
        let answer = c
            .ask(METHOD_CHANNEL_BIND, vec![channel, peer(address(i))], true)
            .await
            .unwrap();
        assert_eq!(code(&answer), 0, "channel {i}");
    }
    let channel = Box::new(ChannelNumber(0x4000 + 300));
    let one_more = c
        .ask(METHOD_CHANNEL_BIND, vec![channel, peer(address(300))], true)
        .await
        .unwrap();
    assert_eq!(code(&one_more), 508);
    assert_eq!(server.sessions().len(), 1, "the session itself is fine");
    server.stop().await.unwrap();
}

/// Over TCP, the answers of the server are not lost behind relayed data a
/// device is slow to read (they were, up to 0.4.0: the queue to a device
/// was one, and an answer that found it full was dropped for good).
#[tokio::test(flavor = "multi_thread")]
async fn answers_get_through_to_a_slow_device() {
    let cfg = RuntimeConfig {
        tcp: true,
        ..config()
    };
    let server = TurnServer::start(&cfg).await.unwrap();
    let addr = server.local_addr();

    // A device with little room for what it has not read yet.
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(32 * 1024).unwrap();
    let mut stream = socket.connect(addr).await.unwrap();
    let ask = |method: Method, attrs: Vec<Box<dyn Setter>>, nonce: &str| {
        request(method, attrs, Some(("alice", "wonderland", nonce)))
    };
    let first = request(METHOD_ALLOCATE, vec![udp()], None);
    stream.write_all(&first.raw).await.unwrap();
    let challenge = decode(&read_frame(&mut stream).await.unwrap().unwrap());
    let mut nonce = Nonce::new(ATTR_NONCE, String::new());
    nonce.get_from(&challenge).unwrap();
    stream
        .write_all(&ask(METHOD_ALLOCATE, vec![udp()], &nonce.text).raw)
        .await
        .unwrap();
    let allocated = decode(&read_frame(&mut stream).await.unwrap().unwrap());
    assert_eq!(code(&allocated), 0);
    let relay = server.sessions()[0].relay_addr;

    // A peer it has a channel for sends far more than the device reads.
    let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let bind = ask(
        METHOD_CHANNEL_BIND,
        vec![
            Box::new(ChannelNumber(0x4000)),
            peer(sender.local_addr().unwrap()),
        ],
        &nonce.text,
    );
    stream.write_all(&bind.raw).await.unwrap();
    assert_eq!(
        code(&decode(&read_frame(&mut stream).await.unwrap().unwrap())),
        0
    );
    let packet = [7u8; 1200];
    for i in 0..20_000u32 {
        let _ = sender.send_to(&packet, relay).await;
        if i % 32 == 0 {
            tokio::task::yield_now().await;
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Now it asks something, and reads until the answer comes.
    let refresh = ask(METHOD_REFRESH, vec![lifetime(600)], &nonce.text);
    stream.write_all(&refresh.raw).await.unwrap();
    let answered = async {
        let mut data = 0usize;
        loop {
            let frame = read_frame(&mut stream).await.unwrap().expect("still open");
            if frame[0] >> 6 == 1 {
                data += 1;
                continue;
            }
            let answer = decode(&frame);
            if answer.transaction_id == refresh.transaction_id {
                return (code(&answer), data);
            }
        }
    };
    let (answer, data) = tokio::time::timeout(Duration::from_secs(20), answered)
        .await
        .expect("the answer to Refresh arrives");
    assert_eq!(answer, 0);
    assert!(data > 0, "relayed data arrived as well");
    assert!(
        data < 20_000,
        "what the device could not take was dropped, not kept: {data}"
    );
    server.stop().await.unwrap();
}
