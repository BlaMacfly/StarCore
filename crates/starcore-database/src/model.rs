//! Rows of the auth database, as StarCore uses them.

use chrono::NaiveDateTime;

/// An `account` row. Salt, verifier, game token and session key are upper-case hex strings, exactly as NexusForever
/// stores them; empty strings mean "none".
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    pub id: u32,
    pub email: String,
    /// `account.s`: 16-byte salt.
    pub salt: String,
    /// `account.v`: SRP6 verifier (signed little-endian encoding).
    pub verifier: String,
    /// `account.gameToken`.
    pub game_token: String,
    /// `account.sessionKey`.
    pub session_key: String,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // credentials and tokens stay out of logs
        f.debug_struct("Account").field("id", &self.id).field("email", &self.email).finish_non_exhaustive()
    }
}

/// An `account_suspension` row. A suspension without end time is a permanent ban.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suspension {
    pub start: NaiveDateTime,
    pub end: Option<NaiveDateTime>,
}

/// A `server` row: a realm the auth server can send players to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Realm {
    pub id: u8,
    pub name: String,
    /// IPv4 address or host name resolving to IPv4 (the client only supports IPv4).
    pub host: String,
    pub port: u16,
    /// 0 PvE, 1 PvP.
    pub realm_type: u8,
}

/// A `server_message` row: one realm message in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealmMessageRow {
    pub index: u8,
    /// The client's language index (0 English, 1 German…).
    pub language: u8,
    pub message: String,
}

/// An account as listed by `starcore account list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSummary {
    pub id: u32,
    pub email: String,
    pub created: Option<NaiveDateTime>,
    pub roles: Vec<u32>,
}
