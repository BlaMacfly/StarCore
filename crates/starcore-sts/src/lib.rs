//! STS server of WildStar 16042 (NexusForever's `StsServer`): the client's first connection, on port 6600.
//!
//! It checks the password with SRP6 and hands out a game token, stored in the auth database, that the client then
//! presents to the Auth server. See [`session`] for the protocol flow and [`packet`] for the wire format.

pub mod packet;
pub mod reply;
pub mod request;
mod server;
pub mod session;

pub use server::{DEFAULT_PORT, StsConfig, serve};
pub use session::{Output, Session, SessionError};
