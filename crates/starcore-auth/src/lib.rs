//! Auth server of WildStar 16042 (NexusForever's `AuthServer`): the client's second connection, on port 23115.
//!
//! It exchanges the game token issued by the STS server for a world session key and the address of an online realm.
//! See [`login`] for the rules.

pub mod login;
pub mod realm;
mod server;

pub use login::{AuthConfig, LoginError};
pub use server::{DEFAULT_PORT, serve};
