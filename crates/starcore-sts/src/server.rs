//! The STS listener: one task per connection, RC4 switched on after the SRP6 exchange.

use crate::packet::{PacketError, RequestParser};
use crate::session::{Session, SessionError};
use starcore_crypto::Rc4;
use starcore_database::AuthStore;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::Instrument;

/// The port the client connects to (`/STS=host` on its command line gives only the host).
pub const DEFAULT_PORT: u16 = 6600;

#[derive(Debug, Clone)]
pub struct StsConfig {
    /// A connection that sends nothing for this long is closed. NexusForever's heartbeat allows 300 seconds between
    /// `/Sts/Ping` requests.
    pub idle_timeout: Duration,
}

impl Default for StsConfig {
    fn default() -> Self {
        Self { idle_timeout: Duration::from_secs(300) }
    }
}

#[derive(Debug, thiserror::Error)]
enum ConnectionError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Packet(#[from] PacketError),
    #[error(transparent)]
    Session(#[from] SessionError),
}

/// Accepts STS connections until `shutdown` is cancelled, then waits for the open connections to close.
pub async fn serve<S: AuthStore>(listener: TcpListener, store: S, config: StsConfig, shutdown: CancellationToken) {
    let tracker = TaskTracker::new();
    if let Ok(address) = listener.local_addr() {
        tracing::info!(%address, "STS server listening");
    }
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let connection = connection(stream, peer, store.clone(), config.clone(), shutdown.clone());
                    tracker.spawn(connection.instrument(tracing::info_span!("sts", %peer)));
                }
                Err(error) => {
                    tracing::warn!(%error, "STS accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    tracker.close();
    tracker.wait().await;
    tracing::info!("STS server stopped");
}

async fn connection<S: AuthStore>(
    mut stream: TcpStream,
    peer: SocketAddr,
    store: S,
    config: StsConfig,
    shutdown: CancellationToken,
) {
    tracing::debug!(%peer, "connection opened");
    match run(&mut stream, store, &config, &shutdown).await {
        Ok(()) => tracing::debug!("connection closed"),
        Err(error) => tracing::warn!(%error, "connection closed"),
    }
}

async fn run<S: AuthStore>(
    stream: &mut TcpStream,
    store: S,
    config: &StsConfig,
    shutdown: &CancellationToken,
) -> Result<(), ConnectionError> {
    stream.set_nodelay(true)?;
    let mut session = Session::new(store);
    let mut parser = RequestParser::default();
    let mut client_rc4: Option<Rc4> = None;
    let mut server_rc4: Option<Rc4> = None;
    let mut buffer = vec![0u8; 4096];
    loop {
        let read = tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            read = tokio::time::timeout(config.idle_timeout, stream.read(&mut buffer)) => read,
        };
        let Ok(read) = read else {
            tracing::debug!("idle timeout");
            return Ok(());
        };
        let length = read?;
        if length == 0 {
            return Ok(());
        }
        let data = &mut buffer[..length];
        if let Some(rc4) = client_rc4.as_mut() {
            rc4.apply(data);
        }
        parser.push(data);
        while let Some(request) = parser.next_request()? {
            tracing::trace!(method = %request.method, uri = %request.uri, "request");
            let output = session.handle(request).await?;
            if let Some(mut reply) = output.reply {
                if let Some(rc4) = server_rc4.as_mut() {
                    rc4.apply(&mut reply);
                }
                stream.write_all(&reply).await?;
            }
            if let Some(key) = output.encryption_key {
                let mut rc4 = Rc4::new(&key);
                rc4.apply(parser.pending_mut());
                client_rc4 = Some(rc4);
                server_rc4 = Some(Rc4::new(&key));
            }
        }
    }
}
