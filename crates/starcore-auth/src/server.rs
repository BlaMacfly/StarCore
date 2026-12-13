//! The auth listener: `ServerHello` on connect, then `ClientHelloAuth` answered with the login outcome.

use crate::login::{self, AuthConfig, LoginError};
use futures::{SinkExt, StreamExt};
use starcore_database::AuthStore;
use starcore_protocol::frame::{FrameCodec, FrameError};
use starcore_protocol::message::{plain_frame, unwrap_client_frame};
use starcore_protocol::messages::auth::ClientHelloAuth;
use starcore_protocol::{Opcode, ReadError};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::codec::Framed;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::Instrument;

/// The port the client connects to (`/Auth=host` on its command line gives only the host).
pub const DEFAULT_PORT: u16 = 23115;

#[derive(Debug, thiserror::Error)]
enum ConnectionError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("invalid packet: {0}")]
    Packet(#[from] ReadError),
    #[error(transparent)]
    Login(#[from] LoginError),
}

/// Accepts auth connections until `shutdown` is cancelled, then waits for the open connections to close.
pub async fn serve<S: AuthStore>(listener: TcpListener, store: S, config: AuthConfig, shutdown: CancellationToken) {
    let tracker = TaskTracker::new();
    if let Ok(address) = listener.local_addr() {
        tracing::info!(%address, "auth server listening");
    }
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let connection = connection(stream, store.clone(), config.clone(), shutdown.clone());
                    tracker.spawn(connection.instrument(tracing::info_span!("auth", %peer)));
                }
                Err(error) => {
                    tracing::warn!(%error, "auth accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    tracker.close();
    tracker.wait().await;
    tracing::info!("auth server stopped");
}

async fn connection<S: AuthStore>(stream: TcpStream, store: S, config: AuthConfig, shutdown: CancellationToken) {
    tracing::debug!("connection opened");
    match run(stream, store, &config, &shutdown).await {
        Ok(()) => tracing::debug!("connection closed"),
        Err(error) => tracing::warn!(%error, "connection closed"),
    }
}

async fn run<S: AuthStore>(
    stream: TcpStream,
    store: S,
    config: &AuthConfig,
    shutdown: &CancellationToken,
) -> Result<(), ConnectionError> {
    stream.set_nodelay(true)?;
    let crypt = login::packet_crypt();
    let mut framed = Framed::new(stream, FrameCodec::default());
    framed.send(plain_frame(&login::server_hello())).await?;
    loop {
        let next = tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            next = tokio::time::timeout(config.idle_timeout, framed.next()) => next,
        };
        let Ok(next) = next else {
            tracing::debug!("idle timeout");
            return Ok(());
        };
        let Some(frame) = next.transpose()? else {
            return Ok(());
        };
        let packet = unwrap_client_frame(&frame, &crypt)?;
        match packet.known_opcode() {
            Some(Opcode::ClientHelloAuth) => {
                let (hello, unread) = packet.decode::<ClientHelloAuth>()?;
                if unread > 0 {
                    tracing::debug!(unread, "ClientHelloAuth not read entirely");
                }
                tracing::debug!(account = %hello.account, language = hello.language, "ClientHelloAuth");
                let now = chrono::Local::now().naive_local();
                for frame in login::hello_auth(&store, &hello, config, &crypt, now).await? {
                    framed.send(frame).await?;
                }
            }
            // NexusForever logs and ignores packets it has no handler for.
            _ => tracing::debug!(opcode = format_args!("0x{:04X}", packet.opcode), "ignoring packet"),
        }
    }
}
