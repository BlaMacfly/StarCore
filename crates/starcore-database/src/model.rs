//! Rows of the auth database, as StarCore uses them.

use chrono::NaiveDateTime;
use std::collections::BTreeSet;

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

/// What the world server loads for an account once it is logged in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountData {
    /// `account_currency`: (currency id, amount), by currency id.
    pub currencies: Vec<(u8, u64)>,
    /// `account_entitlement`: (entitlement id, amount), by entitlement id.
    pub entitlements: Vec<(u8, u32)>,
    /// `account_generic_unlock` entries, ascending.
    pub generic_unlocks: Vec<u32>,
    /// The permissions the account holds (see [`crate::rbac::effective_permissions`]).
    pub permissions: BTreeSet<u32>,
}

/// An item in a character's equipment (`item` row with `location` 0, `Equipped`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquippedItem {
    /// `EquippedItem` slot (0 chest, 1 legs, 2 head…).
    pub bag_index: u32,
    /// `Item2` id.
    pub item_id: u32,
}

/// A character as the character screen shows it: its `character` row (not deleted), appearance, bones, level stat
/// and equipped items.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CharacterSummary {
    pub id: u64,
    pub account_id: u32,
    pub name: String,
    pub sex: u8,
    pub race: u8,
    pub class: u8,
    /// `character.level`; the `Level` stat, when present, takes precedence (see `level_stat`).
    pub level: u8,
    pub faction_id: u16,
    pub active_path: u32,
    pub world_id: u16,
    pub world_zone_id: u16,
    pub location: [f32; 3],
    /// -1: no costume.
    pub active_costume_index: i8,
    /// UTC.
    pub last_online: Option<NaiveDateTime>,
    /// `character_appearance`: (item slot, display id), by slot.
    pub appearance: Vec<(u8, u16)>,
    /// `character_bone` values, by bone index.
    pub bones: Vec<f32>,
    /// `character_stats` value of the `Level` stat (10).
    pub level_stat: Option<f32>,
    /// Equipped items, by slot.
    pub equipped: Vec<EquippedItem>,
}
