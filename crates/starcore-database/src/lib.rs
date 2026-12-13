//! Access to NexusForever's MariaDB databases.
//!
//! The schema belongs to NexusForever: its EF Core migrations create and evolve it, and StarCore never alters it nor
//! writes to `__EFMigrationsHistory`. StarCore only checks, at startup, that each database carries the migration it was
//! written against ([`schema`]).
//!
//! The login servers depend on the [`AuthStore`] trait rather than on MariaDB directly, so that they can be tested
//! against [`MemoryAuthStore`]. [`AuthDatabase`] is the MariaDB implementation. The world server likewise uses
//! [`CharacterStore`]: [`CharacterDatabase`] or [`MemoryCharacterStore`].

mod config;
mod memory;
mod model;
mod mysql;
pub mod rbac;
pub mod schema;

pub use config::DatabaseConfig;
pub use memory::{MemoryAuthStore, MemoryCharacterStore};
pub use model::{
    Account, AccountData, AccountSummary, CharacterSummary, EquippedItem, Realm, RealmMessageRow, Suspension,
};
pub use mysql::{AuthDatabase, CharacterDatabase};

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
    /// The account's currencies, entitlements, unlocks and permissions. `default_role` stands in for the account's
    /// roles when it has none (NexusForever's `RealmConfig.DefaultRole`, `Player` by default).
    fn account_data(
        &self,
        account_id: u32,
        default_role: u32,
    ) -> impl Future<Output = Result<AccountData, DbError>> + Send;
}

/// What the world server needs from the character database (`nexus_forever_character`).
pub trait CharacterStore: Clone + Send + Sync + 'static {
    /// The account's characters that are not deleted, by id.
    fn characters(&self, account_id: u32) -> impl Future<Output = Result<Vec<CharacterSummary>, DbError>> + Send;
}
