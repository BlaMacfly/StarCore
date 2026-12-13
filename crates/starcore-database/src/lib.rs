//! Access to NexusForever's MariaDB databases.
//!
//! The schema belongs to NexusForever: its EF Core migrations create and evolve it, and StarCore never alters it nor
//! writes to `__EFMigrationsHistory`. StarCore only checks, at startup, that each database carries the migration it was
//! written against ([`schema`]).
//!
//! The login servers depend on the [`AuthStore`] trait rather than on MariaDB directly, so that they can be tested
//! against [`MemoryAuthStore`]. [`AuthDatabase`] is the MariaDB implementation.

mod config;
mod memory;
mod model;
mod mysql;
pub mod schema;

pub use config::DatabaseConfig;
pub use memory::MemoryAuthStore;
pub use model::{Account, AccountSummary, Realm, RealmMessageRow, Suspension};
pub use mysql::AuthDatabase;

use std::future::Future;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
    #[error("{0}")]
    Integrity(String),
    #[error("schema mismatch: {0}")]
    Schema(String),
}

/// What the STS and Auth servers need from the auth database (`nexus_forever_auth`).
///
/// Lookups by email use the database's own comparison, like NexusForever (`WHERE email = ?`): with StarHome's
/// `utf8mb4_general_ci` collation they ignore case.
pub trait AuthStore: Clone + Send + Sync + 'static {
    /// The account with this email (STS `/Auth/LoginStart`).
    fn account_by_email(&self, email: &str) -> impl Future<Output = Result<Option<Account>, DbError>> + Send;

    /// The account with this email and game token (upper-case hex), with its suspensions (Auth `ClientHelloAuth`).
    fn account_by_game_token(
        &self,
        email: &str,
        game_token: &str,
    ) -> impl Future<Output = Result<Option<(Account, Vec<Suspension>)>, DbError>> + Send;

    /// The account with this email and session key (upper-case hex) (World `ClientHelloRealm`).
    fn account_by_session_key(
        &self,
        email: &str,
        session_key: &str,
    ) -> impl Future<Output = Result<Option<Account>, DbError>> + Send;

    /// Stores a new game token (upper-case hex) for the account.
    fn set_game_token(&self, account_id: u32, game_token: &str) -> impl Future<Output = Result<(), DbError>> + Send;

    /// Stores a new world session key (upper-case hex) for the account.
    fn set_session_key(&self, account_id: u32, session_key: &str) -> impl Future<Output = Result<(), DbError>> + Send;

    /// The realms (`server` table).
    fn realms(&self) -> impl Future<Output = Result<Vec<Realm>, DbError>> + Send;

    /// The realm messages (`server_message` table).
    fn realm_messages(&self) -> impl Future<Output = Result<Vec<RealmMessageRow>, DbError>> + Send;
}
