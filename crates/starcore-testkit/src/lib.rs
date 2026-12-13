//! A headless client that logs in the way the WildStar 16042 client does, for StarCore's integration tests and for
//! checking a running server.
//!
//! - [`StsClient`]: SRP6 login on the STS server, then a game token.
//! - [`AuthClient`]: the game token exchanged on the auth server for a realm address and a world session key.
//! - [`WorldClient`]: the session key presented to the world server, then the character screen.
//! - [`mariadb::DisposableMariaDb`]: a throwaway MariaDB with NexusForever's auth schema, for database tests.

mod auth;
pub mod mariadb;
mod sts;
mod world;

pub use auth::{AuthClient, AuthOutcome};
pub use sts::StsClient;
pub use world::WorldClient;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("the server refused the login (STS error reply)")]
    Refused,
    #[error("the server closed the connection")]
    Closed,
    #[error("no answer within the time limit")]
    Timeout,
}

impl ClientError {
    fn protocol(error: impl std::fmt::Display) -> Self {
        Self::Protocol(error.to_string())
    }
}
