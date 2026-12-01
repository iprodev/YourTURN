//! TURN over TCP and TLS, for clients whose network blocks UDP.
//!
//! The TURN library only speaks datagrams. This module accepts TCP (or TLS)
//! connections, cuts each byte stream into the messages TURN uses (STUN
//! messages and ChannelData frames, RFC 8656 §12.5) and hands them to the
//! library as if they came from one datagram socket, with each client's TCP
//! address as the source. Replies go back down the right connection.
//! Relaying to peers stays UDP, as with every other TURN server.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinHandle};
use tokio_rustls::rustls::pki_types::pem::PemObject as _;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;
use webrtc_util::Conn;

/// Most connections served at the same time (each one is a socket).
pub const MAX_CONNECTIONS: usize = 1024;
/// A connection that sends nothing for this long is closed. Clients refresh
/// their allocation well before its 10-minute lifetime ends.
const IDLE_TIMEOUT: Duration = Duration::from_secs(11 * 60);
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Frames waiting to be written to one client; more are dropped, like UDP
/// packets on a congested link.
const SEND_QUEUE: usize = 1024;
/// Frames read from all clients, waiting for the TURN server.
const RECEIVE_QUEUE: usize = 1024;

type Peers = Arc<Mutex<HashMap<SocketAddr, mpsc::Sender<Vec<u8>>>>>;
type Tasks = Arc<Mutex<HashMap<SocketAddr, AbortHandle>>>;

/// A TCP or TLS listener that looks like one datagram socket to the TURN
/// library.
pub struct StreamConn {
    local_addr: SocketAddr,
    incoming: tokio::sync::Mutex<mpsc::Receiver<(Vec<u8>, SocketAddr)>>,
    peers: Peers,
    tasks: Tasks,
    accept: Mutex<Option<JoinHandle<()>>>,
}

impl StreamConn {
    /// Starts accepting connections on `listener`; with `tls`, every
    /// connection starts with a TLS handshake.
    pub fn new(listener: TcpListener, tls: Option<TlsAcceptor>) -> io::Result<Self> {
        let local_addr = listener.local_addr()?;
        let (incoming_tx, incoming_rx) = mpsc::channel(RECEIVE_QUEUE);
        let peers: Peers = Arc::default();
        let tasks: Tasks = Arc::default();
        let accept = tokio::spawn(accept_loop(
            listener,
            tls,
            incoming_tx,
            Arc::clone(&peers),
            Arc::clone(&tasks),
        ));
        Ok(Self {
            local_addr,
            incoming: tokio::sync::Mutex::new(incoming_rx),
            peers,
            tasks,
            accept: Mutex::new(Some(accept)),
        })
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
        for (_, task) in lock(&self.tasks).drain() {
            task.abort();
        }
        lock(&self.peers).clear();
    }
}

impl Drop for StreamConn {
    fn drop(&mut self) {
        if let Some(accept) = lock(&self.accept).take() {
            accept.abort();
        }
        for (_, task) in lock(&self.tasks).drain() {
            task.abort();
        }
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

    /// Queues `buf` for the connection of `target`. A client that is gone or
    /// can't keep up loses the message, as it would over UDP.
    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        let sender = lock(&self.peers).get(&target).cloned();
        if let Some(sender) = sender {
            let _ = sender.try_send(frame_for_stream(buf));
        }
        Ok(buf.len())
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.local_addr)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }

    async fn close(&self) -> webrtc_util::Result<()> {
        self.shutdown().await;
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
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    incoming: mpsc::Sender<(Vec<u8>, SocketAddr)>,
    peers: Peers,
    tasks: Tasks,
) {
    loop {
        let (stream, addr) = match listener.accept().await {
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
        let mut running = lock(&tasks);
        if running.len() >= MAX_CONNECTIONS {
            log::debug!("too many TCP connections; refusing {addr}");
            continue;
        }
        let task = tokio::spawn(serve(
            stream,
            addr,
            tls.clone(),
            incoming.clone(),
            Arc::clone(&peers),
            Arc::clone(&tasks),
        ));
        running.insert(addr, task.abort_handle());
    }
}

/// Serves one connection until the client goes away.
async fn serve(
    stream: TcpStream,
    addr: SocketAddr,
    tls: Option<TlsAcceptor>,
    incoming: mpsc::Sender<(Vec<u8>, SocketAddr)>,
    peers: Peers,
    tasks: Tasks,
) {
    match tls {
        Some(acceptor) => {
            match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                Ok(Ok(stream)) => exchange(stream, addr, incoming, &peers).await,
                Ok(Err(e)) => log::debug!("TLS handshake with {addr} failed: {e}"),
                Err(_) => log::debug!("TLS handshake with {addr} timed out"),
            }
        }
        None => exchange(stream, addr, incoming, &peers).await,
    }
    lock(&peers).remove(&addr);
    lock(&tasks).remove(&addr);
}

/// Passes frames from the client to the TURN server and back.
async fn exchange<S>(
    stream: S,
    addr: SocketAddr,
    incoming: mpsc::Sender<(Vec<u8>, SocketAddr)>,
    peers: &Peers,
) where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(SEND_QUEUE);
    lock(peers).insert(addr, tx);

    let write = async move {
        while let Some(frame) = rx.recv().await {
            if writer.write_all(&frame).await.is_err() {
                break;
            }
        }
        let _ = writer.shutdown().await;
    };
    let read = async {
        loop {
            match tokio::time::timeout(IDLE_TIMEOUT, read_frame(&mut reader)).await {
                Ok(Ok(Some(frame))) => {
                    if incoming.send((frame, addr)).await.is_err() {
                        break; // server closed
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    log::debug!("closing TCP connection from {addr}: {e}");
                    break;
                }
                Err(_) => {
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
}
