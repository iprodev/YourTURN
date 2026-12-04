//! A small control API for a running server: the open sessions, counters
//! for Prometheus, and disconnecting a session.
//!
//! ```text
//! GET  /status                     version, uptime, counters, addresses
//! GET  /sessions                   the open relay sessions
//! POST /sessions/<id>/disconnect   ends one
//! GET  /metrics                    the counters in Prometheus text format
//! ```
//!
//! Plain HTTP/1.1, one request per connection, written by hand so the
//! server needs no web framework. It is off unless `api_listen` is set, and
//! never shows passwords. Away from 127.0.0.1 it requires a token
//! (`Authorization: Bearer <token>`). There is no TLS here: the token
//! travels as it is, so anywhere but on a trusted network the API belongs
//! behind an SSH tunnel or a reverse proxy.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

use crate::config::ApiSettings;
use crate::info::ServerInfo;
use crate::server::{SessionInfo, StatsHandle, Transport};

/// Requests served at the same time. One more makes room for itself by
/// ending the one that has been open longest: connections that just sit
/// there cannot keep everybody else out.
const MAX_CLIENTS: usize = 32;
/// A request has to arrive within this time…
const HEAD_TIMEOUT: Duration = Duration::from_secs(5);
/// …and its answer has to have left within this one.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A wrong token is answered this much later: trying tokens takes time.
const WRONG_TOKEN_DELAY: Duration = Duration::from_millis(300);
const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;

/// The API of a running server.
pub struct ApiServer {
    local_addr: SocketAddr,
    task: JoinHandle<()>,
}

struct State {
    stats: StatsHandle,
    info: Arc<RwLock<Arc<ServerInfo>>>,
    started: Instant,
    token: Option<String>,
}

impl ApiServer {
    pub async fn start(
        settings: &ApiSettings,
        stats: StatsHandle,
        info: Arc<RwLock<Arc<ServerInfo>>>,
        started: Instant,
    ) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(settings.listen).await.map_err(|e| {
            anyhow!(
                "Could not open the API address {}: {e}. Choose another one (api_listen).",
                settings.listen
            )
        })?;
        let local_addr = listener.local_addr()?;
        let state = Arc::new(State {
            stats,
            info,
            started,
            token: settings.token.clone(),
        });
        log::info!(
            "Control API on http://{local_addr} ({})",
            if state.token.is_some() {
                "token required"
            } else {
                "this computer only"
            }
        );
        let task = tokio::spawn(accept_loop(listener, state));
        Ok(Self { local_addr, task })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Stops the API. When this returns, its port is free again.
    pub async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for ApiServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept_loop(listener: TcpListener, state: Arc<State>) {
    // Dropped with this task, which ends the requests still being served.
    let mut clients = JoinSet::new();
    // The same requests, oldest first.
    let mut order = VecDeque::new();
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        while clients.try_join_next().is_some() {}
        order.retain(|client: &tokio::task::AbortHandle| !client.is_finished());
        if order.len() >= MAX_CLIENTS {
            if let Some(oldest) = order.pop_front() {
                oldest.abort();
            }
        }
        let state = Arc::clone(&state);
        order.push_back(clients.spawn(async move {
            let _ = tokio::time::timeout(REQUEST_TIMEOUT, serve(stream, &state)).await;
        }));
    }
}

struct Request {
    method: String,
    path: String,
    host: Option<String>,
    authorization: Option<String>,
    origin: bool,
}

struct Response {
    status: &'static str,
    content_type: &'static str,
    body: String,
}

impl Response {
    fn json(status: &'static str, value: serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: format!("{value:#}\n"),
        }
    }

    fn error(status: &'static str, message: &str) -> Self {
        Self::json(status, json!({ "error": message }))
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut head = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nConnection: close\r\n",
            self.status,
            self.content_type,
            self.body.len()
        );
        if self.status.starts_with("401") {
            head.push_str("WWW-Authenticate: Bearer\r\n");
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(self.body.as_bytes());
        bytes
    }
}

async fn serve(mut stream: TcpStream, state: &State) -> std::io::Result<()> {
    let request = tokio::time::timeout(HEAD_TIMEOUT, read_request(&mut stream))
        .await
        .map_err(|_| std::io::ErrorKind::TimedOut)??;
    let response = match request {
        Ok(request) => respond(state, &request),
        Err(response) => response,
    };
    if response.status.starts_with("401") {
        tokio::time::sleep(WRONG_TOKEN_DELAY).await;
    }
    stream.write_all(&response.to_bytes()).await?;
    stream.shutdown().await
}

/// Reads the request head and skips a (small) body.
async fn read_request(stream: &mut TcpStream) -> std::io::Result<Result<Request, Response>> {
    let mut buf = Vec::with_capacity(1024);
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Ok(Err(Response::error(
                "431 Request Header Fields Too Large",
                "the request is too large",
            )));
        }
        if stream.read_buf(&mut buf).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
    };
    let Ok(head) = std::str::from_utf8(&buf[..head_end]) else {
        return Ok(Err(Response::error(
            "400 Bad Request",
            "not an HTTP request",
        )));
    };
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(path), Some(version)) = (first.next(), first.next(), first.next())
    else {
        return Ok(Err(Response::error(
            "400 Bad Request",
            "not an HTTP request",
        )));
    };
    if !version.starts_with("HTTP/1.") {
        return Ok(Err(Response::error(
            "400 Bad Request",
            "not an HTTP request",
        )));
    }
    let mut request = Request {
        method: method.to_owned(),
        path: path.split('?').next().unwrap_or_default().to_owned(),
        host: None,
        authorization: None,
        origin: false,
    };
    let mut body = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "host" => request.host = Some(value.to_owned()),
            "authorization" => request.authorization = Some(value.to_owned()),
            "origin" => request.origin = true,
            "content-length" => body = value.parse().unwrap_or(usize::MAX),
            _ => {}
        }
    }
    // The body means nothing here, but it has to be read before answering.
    if body > MAX_BODY {
        return Ok(Err(Response::error(
            "413 Content Too Large",
            "the request is too large",
        )));
    }
    let mut missing = body.saturating_sub(buf.len() - head_end - 4);
    while missing > 0 {
        buf.clear();
        let n = stream.read_buf(&mut buf).await?;
        if n == 0 {
            break;
        }
        missing = missing.saturating_sub(n);
    }
    Ok(Ok(request))
}

fn respond(state: &State, request: &Request) -> Response {
    // A web page open in a browser on this computer could send requests
    // here. Browsers mark those with an Origin header; and a page that
    // points its own domain name at 127.0.0.1 gives itself away in Host.
    if request.origin {
        return Response::error("403 Forbidden", "requests from web pages are not accepted");
    }
    match &state.token {
        Some(token) => {
            let given = request
                .authorization
                .as_deref()
                .and_then(|a| a.strip_prefix("Bearer "))
                .unwrap_or_default();
            if !same(given.trim().as_bytes(), token.as_bytes()) {
                return Response::error(
                    "401 Unauthorized",
                    "send the API token: Authorization: Bearer <token>",
                );
            }
        }
        None => {
            if !request.host.as_deref().is_some_and(is_local_host) {
                return Response::error("403 Forbidden", "use http://127.0.0.1 or set a token");
            }
        }
    }

    let method = request.method.as_str();
    let path = request.path.trim_end_matches('/');
    let disconnect = path
        .strip_prefix("/sessions/")
        .and_then(|rest| rest.strip_suffix("/disconnect"));
    match (method, path, disconnect) {
        ("GET", "/metrics", _) => Response {
            status: "200 OK",
            content_type: "text/plain; version=0.0.4; charset=utf-8",
            body: metrics(state),
        },
        ("GET", "/sessions", _) => {
            let sessions: Vec<_> = state.stats.sessions().iter().map(session_json).collect();
            Response::json("200 OK", json!(sessions))
        }
        ("GET", "/status" | "", _) => Response::json("200 OK", status(state)),
        ("POST", _, Some(id)) => match id.parse::<u64>() {
            Ok(id) if state.stats.disconnect(id) => {
                Response::json("200 OK", json!({ "disconnected": id }))
            }
            _ => Response::error("404 Not Found", "there is no open session with this number"),
        },
        (_, "/metrics" | "/sessions" | "/status" | "", _) | (_, _, Some(_)) => {
            Response::error("405 Method Not Allowed", "wrong method for this address")
        }
        _ => Response::error(
            "404 Not Found",
            "try /status, /sessions, /metrics or POST /sessions/<id>/disconnect",
        ),
    }
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `127.0.0.1`, `[::1]` or `localhost`, with or without a port.
fn is_local_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn transport_name(transport: Transport) -> &'static str {
    match transport {
        Transport::Udp => "udp",
        Transport::Tcp => "tcp",
        Transport::Tls => "tls",
    }
}

fn session_json(s: &SessionInfo) -> serde_json::Value {
    json!({
        "id": s.id,
        "user": s.user,
        "client": s.client.to_string(),
        "transport": transport_name(s.transport),
        "relay": s.relay_addr.to_string(),
        "seconds": s.seconds,
        "sent_bytes": s.sent,
        "received_bytes": s.received,
    })
}

fn status(state: &State) -> serde_json::Value {
    let stats = state.stats.get();
    let info = Arc::clone(&state.info.read().unwrap_or_else(|p| p.into_inner()));
    let addresses: Vec<String> = info.addresses().iter().map(ToString::to_string).collect();
    json!({
        "version": crate::VERSION,
        "uptime_seconds": state.started.elapsed().as_secs(),
        "port": info.port(),
        "addresses": addresses,
        "transports": info.transports(),
        "sessions": stats.active_allocations,
        "sessions_total": stats.total_allocations,
        "sent_bytes": stats.sent_bytes,
        "received_bytes": stats.received_bytes,
        "relayed_bytes": stats.relayed_bytes,
        "blocked_packets": stats.blocked_packets,
        "refused_sessions": stats.refused_sessions,
        "failed_logins": stats.failed_logins,
        "tcp_connections": state.stats.connections(),
        "tcp_refused": state.stats.refused_connections(),
    })
}

/// The counters in the Prometheus text format.
fn metrics(state: &State) -> String {
    let stats = state.stats.get();
    let sessions = state.stats.sessions();
    let open = |t: Transport| sessions.iter().filter(|s| s.transport == t).count();
    let mut out = String::new();
    let mut metric = |name: &str, kind: &str, help: &str, samples: &[(&str, u64)]| {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
        for (labels, value) in samples {
            out.push_str(&format!("{name}{labels} {value}\n"));
        }
    };
    metric(
        "yourturn_build_info",
        "gauge",
        "The running version.",
        &[(&format!("{{version=\"{}\"}}", crate::VERSION), 1)],
    );
    metric(
        "yourturn_uptime_seconds",
        "gauge",
        "Seconds since the server started.",
        &[("", state.started.elapsed().as_secs())],
    );
    metric(
        "yourturn_sessions",
        "gauge",
        "Relay sessions open right now.",
        &[
            ("{transport=\"udp\"}", open(Transport::Udp) as u64),
            ("{transport=\"tcp\"}", open(Transport::Tcp) as u64),
            ("{transport=\"tls\"}", open(Transport::Tls) as u64),
        ],
    );
    metric(
        "yourturn_sessions_total",
        "counter",
        "Relay sessions since the server started.",
        &[("", stats.total_allocations)],
    );
    metric(
        "yourturn_relayed_bytes_total",
        "counter",
        "Bytes relayed since the server started.",
        &[
            ("{direction=\"sent\"}", stats.sent_bytes),
            ("{direction=\"received\"}", stats.received_bytes),
        ],
    );
    metric(
        "yourturn_blocked_packets_total",
        "counter",
        "Packets not relayed because their address is not allowed.",
        &[("", stats.blocked_packets)],
    );
    metric(
        "yourturn_refused_sessions_total",
        "counter",
        "Relay sessions refused because a limit was reached.",
        &[("", stats.refused_sessions)],
    );
    metric(
        "yourturn_failed_logins_total",
        "counter",
        "Logins rejected: unknown user, wrong password or expired credentials.",
        &[("", stats.failed_logins)],
    );
    metric(
        "yourturn_tcp_connections",
        "gauge",
        "Open TCP and TLS connections of clients.",
        &[("", state.stats.connections() as u64)],
    );
    metric(
        "yourturn_tcp_refused_total",
        "counter",
        "TCP and TLS connections turned away because too many were open.",
        &[("", state.stats.refused_connections())],
    );
    out
}

/// Sends one request to the API of a running server and returns the status
/// code and the body. For the `sessions` and `disconnect` commands.
pub async fn request(
    api: SocketAddr,
    token: Option<&str>,
    method: &str,
    path: &str,
) -> anyhow::Result<(u16, String)> {
    let exchange = async {
        let mut stream = TcpStream::connect(api).await?;
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {api}\r\nConnection: close\r\n");
        if let Some(token) = token {
            head.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        if method == "POST" {
            head.push_str("Content-Length: 0\r\n");
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).await?;
        let mut answer = Vec::new();
        stream
            .take(4 * 1024 * 1024)
            .read_to_end(&mut answer)
            .await?;
        std::io::Result::Ok(answer)
    };
    let answer = tokio::time::timeout(Duration::from_secs(5), exchange)
        .await
        .map_err(|_| anyhow!("the server at {api} did not answer"))?
        .with_context(|| {
            format!("could not reach the API at {api} (is the server running with the API on?)")
        })?;
    let answer = String::from_utf8_lossy(&answer);
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow!("{api} did not answer like the YourTURN API"))?;
    let Some(code) = head
        .strip_prefix("HTTP/1.1 ")
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse().ok())
    else {
        bail!("{api} did not answer like the YourTURN API");
    };
    Ok((code, body.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_hosts_and_tokens() {
        for host in [
            "127.0.0.1",
            "127.0.0.1:3480",
            "localhost:3480",
            "LOCALHOST",
            "[::1]:3480",
        ] {
            assert!(is_local_host(host), "{host}");
        }
        for host in [
            "evil.example",
            "evil.example:3480",
            "192.168.1.5:3480",
            "",
            "127.0.0.1.evil.example",
        ] {
            assert!(!is_local_host(host), "{host}");
        }
        assert!(same(b"secret", b"secret"));
        assert!(!same(b"secret", b"secreT"));
        assert!(!same(b"secret", b"secret2"));
        assert!(!same(b"", b"x"));
    }
}
