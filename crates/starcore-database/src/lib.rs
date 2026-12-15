//! Access to NexusForever's MariaDB databases.
//!
//! The schema belongs to NexusForever: its EF Core migrations create and evolve it, and StarCore never alters it nor
//! writes to `__EFMigrationsHistory`. StarCore only checks, at startup, that each database carries the migration it was
//! written against ([`schema`]).
//!
//! The login servers depend on the [`AuthStore`] trait rather than on MariaDB directly, so that they can be tested
//! against [`MemoryAuthStore`]. [`AuthDatabase`] is the MariaDB implementation. The world server likewise uses
//! [`CharacterStore`] ([`CharacterDatabase`] or [`MemoryCharacterStore`]) and [`WorldStore`] ([`WorldDatabase`] or
//! [`MemoryWorldStore`]), which it only reads, [`ChatStore`] ([`ChatDatabase`] or [`MemoryChatStore`]) for its chat
//! channels, [`FriendStore`] ([`FriendDatabase`] or [`MemoryFriendStore`]) for its friends, [`GroupStore`]
//! ([`GroupDatabase`] or [`MemoryGroupStore`]) for its groups and [`GuildStore`] ([`CharacterDatabase`], whose
//! database holds them, or [`MemoryGuildStore`]) for its guilds.

mod config;
mod memory;
mod model;
mod mysql;
pub mod rbac;
pub mod schema;

pub use config::DatabaseConfig;
pub use memory::{
    MemoryAuthStore, MemoryCharacterStore, MemoryChatCharacter, MemoryChatStore, MemoryFriendStore, MemoryGroupStore,
    MemoryGuildStore, MemoryWorldStore,
};
pub use model::{
    Account, AccountData, AccountFriendshipRow, AccountInviteRow, AccountSummary, ActionShortcut, BaseProperty,
    CharacterCard, CharacterDetails, CharacterPosition, CharacterQuest, CharacterSummary, ChatChannelRow,
    ChatCharacter, ChatMemberRow, ChatWrite, DeletionBlockers, EquippedItem, ExtraCost, FriendAccountRow,
    FriendCharacter, FriendCharacterRow, FriendInviteRow, FriendRows, FriendWrite, FriendshipRow, GroupCharacter,
    GroupCharacterRow, GroupMemberRow, GroupRow, GroupRows, GroupSettings, GroupWrite, GuildCharacterRow, GuildDataRow,
    GuildMemberRow, GuildRankRow, GuildRow, GuildRows, GuildWrite, ItemChanges, Letter, LogoutSave, LootGroup,
    LootItem, LootTables, MailWrite, NewCharacter, NewItem, QuestChanges, Realm, RealmMessageRow, StartLocation,
    Suspension, Vendor, VendorCategory, VendorItem, WorldEntity,
};
pub use mysql::{AuthDatabase, CharacterDatabase, ChatDatabase, FriendDatabase, GroupDatabase, WorldDatabase};

use chrono::NaiveDateTime;
use std::collections::BTreeSet;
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

    /// Takes `amount` of an account currency if the account has that much; `false` (and nothing taken) otherwise.
    fn spend_currency(
        &self,
        account_id: u32,
        currency: u8,
        amount: u64,
    ) -> impl Future<Output = Result<bool, DbError>> + Send;

    /// Creates an account the way NexusForever's `account create` command does: `account` row with salt and verifier
    /// (see `starcore_crypto::srp6::generate_salt_and_verifier`) and one `account_role` row. Returns the new id, or
    /// `None` if an account already has this email.
    ///
    /// The email must already be normalised (lower case); its uniqueness is checked here, since the schema has no
    /// unique index on it.
    fn create_account(
        &self,
        email: &str,
        salt: &str,
        verifier: &str,
        role: u32,
    ) -> impl Future<Output = Result<Option<u32>, DbError>> + Send;

    /// Deletes the account with this email (its child rows go with it, by foreign key cascade). Returns whether an
    /// account was deleted.
    fn delete_account(&self, email: &str) -> impl Future<Output = Result<bool, DbError>> + Send;

    /// The permissions of a role alone, like those of an account holding only that role (NexusForever's console
    /// command context uses the `Console` role).
    fn role_permissions(&self, role: u32) -> impl Future<Output = Result<BTreeSet<u32>, DbError>> + Send;
}

/// What the world server needs from the character database (`nexus_forever_character`).
pub trait CharacterStore: Clone + Send + Sync + 'static {
    /// One of the account's characters (not deleted), with everything needed to enter the world.
    fn character_details(
        &self,
        account_id: u32,
        character_id: u64,
    ) -> impl Future<Output = Result<Option<CharacterDetails>, DbError>> + Send;

    /// The account's characters that are not deleted, by id.
    fn characters(&self, account_id: u32) -> impl Future<Output = Result<Vec<CharacterSummary>, DbError>> + Send;

    /// The highest character id and item id in use (0 when there is none): new ids follow them, as in NexusForever.
    fn max_ids(&self) -> impl Future<Output = Result<(u64, u64), DbError>> + Send;

    /// The start locations (`character_create`).
    fn start_locations(&self) -> impl Future<Output = Result<Vec<StartLocation>, DbError>> + Send;

    /// How many characters of the account are not deleted.
    fn character_count(&self, account_id: u32) -> impl Future<Output = Result<u32, DbError>> + Send;

    /// Whether a character has this name, compared like the database does (deleted characters have none).
    fn name_exists(&self, name: &str) -> impl Future<Output = Result<bool, DbError>> + Send;

    /// A character that is not deleted, by id (any account).
    fn character_card(&self, character_id: u64) -> impl Future<Output = Result<Option<CharacterCard>, DbError>> + Send;

    /// A character that is not deleted, by name, in any case (any account).
    fn character_card_by_name(&self, name: &str)
    -> impl Future<Output = Result<Option<CharacterCard>, DbError>> + Send;

    /// Writes a new character and all its rows, or nothing.
    fn create_character(&self, character: &NewCharacter) -> impl Future<Output = Result<(), DbError>> + Send;

    /// What keeps one of the account's characters from being deleted; `None` if the account has no such character.
    fn deletion_blockers(
        &self,
        account_id: u32,
        character_id: u64,
    ) -> impl Future<Output = Result<Option<DeletionBlockers>, DbError>> + Send;

    /// Deletes one of the account's characters the way NexusForever does: `deleteTime` set, the name moved to
    /// `originalName` (freeing it). `false` if the account has no such character.
    fn delete_character(
        &self,
        account_id: u32,
        character_id: u64,
        delete_time: NaiveDateTime,
    ) -> impl Future<Output = Result<bool, DbError>> + Send;

    /// The base values of player properties (`property_base`), read at startup like NexusForever.
    fn base_properties(&self) -> impl Future<Output = Result<Vec<BaseProperty>, DbError>> + Send;

    /// Marks a character online as it enters the world (`isOnline`, NexusForever's save on login).
    fn set_online(&self, character_id: u64) -> impl Future<Output = Result<(), DbError>> + Send;

    /// Writes where a character left the game, its play time, experience, items and currencies, and marks it offline,
    /// in one transaction.
    fn save_logout(&self, character_id: u64, save: &LogoutSave) -> impl Future<Output = Result<(), DbError>> + Send;

    /// The highest letter id in use (0 when there is none): new ids follow it, as in NexusForever.
    fn max_mail_id(&self) -> impl Future<Output = Result<u64, DbError>> + Send;

    /// The letters addressed to a character, by id, those still on their way included.
    fn letters(&self, recipient_id: u64) -> impl Future<Output = Result<Vec<Letter>, DbError>> + Send;

    /// The letters delivered before `before` (local time) whose time is over, by id from `after_id` on, a batch at a
    /// time: those with items or currency left that a character (not deleted) sent and can have back, and those read
    /// and empty.
    fn expired_letters(
        &self,
        before: NaiveDateTime,
        after_id: u64,
    ) -> impl Future<Output = Result<Vec<Letter>, DbError>> + Send;

    /// Writes changes of the mail in one transaction with the character they come from or go to, as it is now (it
    /// stays online), so that no item nor currency is ever in two places, or in none.
    fn save_mail(
        &self,
        character: Option<(u64, &LogoutSave)>,
        writes: &[MailWrite],
    ) -> impl Future<Output = Result<(), DbError>> + Send;
}

/// What the world server reads from the world database (`nexus_forever_world`). StarCore never writes to it.
pub trait WorldStore: Clone + Send + Sync + 'static {
    /// The entities a world's map spawns, by id, with their stats (`WorldDatabase.GetEntities`): those of public
    /// events (`entity_event`) are left out, as the events spawn them.
    fn entities(&self, world_id: u16) -> impl Future<Output = Result<Vec<WorldEntity>, DbError>> + Send;

    /// The loot tables, read once at startup.
    fn loot(&self) -> impl Future<Output = Result<LootTables, DbError>> + Send;
}

/// What the world server keeps of its chat channels in the chat database (`nexus_forever_chat`, owned by NexusForever's
/// chat server).
pub trait ChatStore: Clone + Send + Sync + 'static {
    /// Every channel, by id, with its owner and members.
    fn chat_channels(&self) -> impl Future<Output = Result<Vec<ChatChannelRow>, DbError>> + Send;

    /// Marks the realm's characters offline: nobody is in a world that starts.
    fn realm_offline(&self, realm_id: u16) -> impl Future<Output = Result<(), DbError>> + Send;

    /// Writes one change.
    fn write(&self, write: &ChatWrite) -> impl Future<Output = Result<(), DbError>> + Send;
}

/// What the world server keeps of friendships in the friendship database (`nexus_forever_friendship`, owned by
/// NexusForever's friendship server).
pub trait FriendStore: Clone + Send + Sync + 'static {
    /// Everything the database holds.
    fn friend_rows(&self) -> impl Future<Output = Result<FriendRows, DbError>> + Send;

    /// Writes one change.
    fn write(&self, write: &FriendWrite) -> impl Future<Output = Result<(), DbError>> + Send;
}

/// NexusForever's group database, which the world reads at startup and writes behind its groups.
pub trait GroupStore: Clone + Send + Sync + 'static {
    /// Everything the database holds, but the invites and requests to join.
    fn group_rows(&self) -> impl Future<Output = Result<GroupRows, DbError>> + Send;

    /// Writes one change.
    fn write(&self, write: &GroupWrite) -> impl Future<Output = Result<(), DbError>> + Send;
}

/// The guilds of the character database (NexusForever's `GlobalGuildManager` tables), which the world reads at startup
/// and writes behind its guilds.
pub trait GuildStore: Clone + Send + Sync + 'static {
    /// The live guilds, the highest guild id ever used and the characters that are their members.
    fn guild_rows(&self) -> impl Future<Output = Result<GuildRows, DbError>> + Send;

    /// Writes one change.
    fn write(&self, write: &GuildWrite) -> impl Future<Output = Result<(), DbError>> + Send;
}
