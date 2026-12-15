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
    /// The account's roles (`account_role`), or the default role when it has none.
    pub roles: Vec<u32>,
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

/// A `character_create` row: where new characters of a race and faction appear, per `CharacterCreationStart`
/// (3 Nexus, 4 pre-tutorial, 5 level 50).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StartLocation {
    pub race: u8,
    pub faction: u16,
    pub creation_start: u8,
    pub world_id: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
}

/// A `character_action_set_shortcut` row: an entry of a limited action set (the action bar).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActionShortcut {
    pub spec_index: u8,
    pub location: u16,
    pub shortcut_type: u8,
    pub object_id: u32,
    pub tier: u8,
}

/// An `item` row of a new character.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NewItem {
    pub id: u64,
    /// `Item2` id.
    pub item_id: u32,
    /// `InventoryLocation`: 0 equipped, 1 inventory.
    pub location: u16,
    pub bag_index: u32,
    pub stack_count: u32,
    pub charges: u32,
    pub durability: f32,
    pub expiration_time_left: u32,
}

/// A new character and the rows that come with it, written in one transaction. Columns not listed keep their
/// database defaults, as with NexusForever's EF Core inserts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewCharacter {
    pub id: u64,
    pub account_id: u32,
    pub name: String,
    pub race: u8,
    pub sex: u8,
    pub class: u8,
    pub faction_id: u16,
    pub active_path: u8,
    pub total_xp: u32,
    pub world_id: u16,
    pub location: [f32; 3],
    /// `character_path`: (path, unlocked).
    pub paths: Vec<(u8, bool)>,
    /// `character_customisation`: (label, value).
    pub customisations: Vec<(u32, u32)>,
    /// `character_appearance`: (item slot, display id).
    pub appearance: Vec<(u8, u16)>,
    /// `character_bone`, by bone index.
    pub bones: Vec<f32>,
    /// `character_spell`: (`Spell4Base` id, tier).
    pub spells: Vec<(u32, u8)>,
    pub shortcuts: Vec<ActionShortcut>,
    /// `character_stats`: (stat, value).
    pub stats: Vec<(u8, f32)>,
    pub items: Vec<NewItem>,
}

/// A character as the world server loads it to enter the game: its `character` row and the rows attached to it
/// (`Player.Initialise` reads them from NexusForever's `CharacterModel`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CharacterDetails {
    /// The row and the attached rows that characters are created with (paths, customisation, appearance, bones,
    /// spells, action set, stats, items of every location).
    pub character: NewCharacter,
    pub level: u8,
    pub title: u16,
    pub flags: u32,
    pub rest_bonus_xp: u32,
    pub active_spec: u8,
    pub active_costume_index: i8,
    pub innate_index: u8,
    pub input_key_set: i8,
    pub rotation: [f32; 3],
    pub world_zone_id: u16,
    pub time_played_total: u32,
    pub time_played_level: u32,
    /// `character_currency`: (currency id, amount), by currency id.
    pub currencies: Vec<(u8, u64)>,
    /// `character_path.totalXp` by path, for the paths that have a row.
    pub path_xp: Vec<(u8, u32)>,
    /// `character.pathActivatedTimestamp` (UTC); `None` where the store keeps none (taken as now).
    pub path_activated: Option<NaiveDateTime>,
    /// `character.lastOnline` (UTC): none before the first logout.
    pub last_online: Option<NaiveDateTime>,
    /// `character_quest` with its objectives, by quest id.
    pub quests: Vec<CharacterQuest>,
}

/// A `character_quest` row with its `character_quest_objective` rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CharacterQuest {
    pub quest_id: u16,
    /// `QuestState`.
    pub state: u8,
    /// `QuestStateFlags`.
    pub flags: u8,
    /// Milliseconds left to a timed quest.
    pub timer: Option<u32>,
    /// UTC time a completed repeatable quest can be taken again.
    pub reset: Option<NaiveDateTime>,
    /// (index, progress), by index.
    pub objectives: Vec<(u8, u32)>,
}

/// What happened to a character's quests while it played (NexusForever's `QuestManager.Save`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestChanges {
    /// Quests written whole, inserted or updated, with their objectives.
    pub saved: Vec<CharacterQuest>,
    /// Quests deleted with their objectives.
    pub deleted: Vec<u16>,
}

/// Where a character is in the world, as NexusForever saves it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CharacterPosition {
    pub world_id: u16,
    /// The `WorldZone` under the character, 0 when unknown.
    pub world_zone_id: u16,
    pub location: [f32; 3],
    pub rotation: [f32; 3],
}

/// What happened to a character's items while it played (NexusForever's `Inventory.Save`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemChanges {
    /// New items, inserted.
    pub created: Vec<NewItem>,
    /// Items moved or changed: their location, slot, stack, charges, durability and expiration are written.
    pub changed: Vec<NewItem>,
    /// Ids of the items destroyed.
    pub deleted: Vec<u64>,
}

impl ItemChanges {
    pub fn is_empty(&self) -> bool {
        self.created.is_empty() && self.changed.is_empty() && self.deleted.is_empty()
    }
}

/// What the world server writes when a character leaves the game, or sends or empties a letter (NexusForever's
/// `Player.Save`, for the parts StarCore changes).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogoutSave {
    pub position: CharacterPosition,
    pub time_played_total: u32,
    pub time_played_level: u32,
    /// UTC time of the save (`lastOnline`).
    pub last_online: NaiveDateTime,
    pub items: ItemChanges,
    /// The `Level` stat (`character_stats`, which NexusForever's `StatValue.SaveCharacter` writes).
    pub level: u32,
    /// `XpManager.Save`: `totalXp` and `restBonusXp`.
    pub total_xp: u32,
    pub rest_bonus_xp: u32,
    /// `CurrencyManager.Save`: every currency the character has, as (currency id, amount), by currency id.
    pub currencies: Vec<(u8, u64)>,
    /// `QuestManager.Save`: the quests changed or dropped.
    pub quests: QuestChanges,
}

/// A letter: a `character_mail` row and what its `character_mail_attachment` rows point at.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Letter {
    pub id: u64,
    pub recipient_id: u64,
    /// `SenderType`: 0 a player, 1 a creature, 2 a game master…
    pub sender_type: u8,
    /// The character who sent it, 0 when nobody did.
    pub sender_id: u64,
    pub creature_id: u32,
    pub subject: String,
    pub message: String,
    /// `LocalizedText` ids, shown instead of `subject` and `message` when set (`textEntrySubject`,
    /// `textEntryMessage`).
    pub subject_text_id: u32,
    pub message_text_id: u32,
    pub currency_type: u8,
    /// What it gives, or asks for when `cash_on_delivery`.
    pub currency_amount: u64,
    pub cash_on_delivery: bool,
    /// The currency was taken, or what it asks for paid (`hasPaidOrCollectedCurrency`).
    pub settled: bool,
    /// `MailFlag`.
    pub flags: u8,
    /// `DeliverySpeed` (`deliveryTime`): 0 at once, 1 an hour, 2 a day.
    pub delivery_speed: u8,
    /// When it was sent, in local time as NexusForever writes it.
    pub create_time: NaiveDateTime,
    /// The items it carries, in order. Their rows have no owner meanwhile.
    pub items: Vec<NewItem>,
}

/// A change of the mail (`CharacterStore::save_mail`). Those of a letter that exists name its recipient: the whole
/// save fails if the letter is not there any more, or not that character's.
#[derive(Debug, Clone, PartialEq)]
pub enum MailWrite {
    /// A new letter. Its items leave their owner; those the database does not have yet are created.
    Create(Letter),
    /// `flags` and `hasPaidOrCollectedCurrency`.
    Update { id: u64, recipient_id: u64, flags: u8, settled: bool },
    /// A letter goes from `from` back to its sender, as `letter`: its recipient, subject, flags, currency and times
    /// are written, not its items.
    Return { from: u64, letter: Letter },
    /// A letter without items.
    Delete { id: u64, recipient_id: u64 },
    /// An item goes from a letter to its recipient.
    TakeItem { id: u64, recipient_id: u64, item_id: u64 },
}

/// A `property_base` row: a base value of a player property, for every player (`kind` 0) or one class (`kind` 1,
/// `subtype` the class).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BaseProperty {
    pub kind: u32,
    pub subtype: u32,
    pub property: u32,
    /// `ModType`: 0 base amount, 1 percentage, 2 flat value, 3 level scale (value times level).
    pub mod_type: u16,
    pub value: f32,
}

/// What keeps a character from being deleted (NexusForever's `CharacterDeleteHandler`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeletionBlockers {
    /// Mail addressed to the character still has attachments.
    pub mail_with_attachments: bool,
    /// Guilds the character leads.
    pub guilds_led: u32,
}

/// An `entity` row of the world database with its `entity_stats`: something a map spawns (NexusForever's
/// `EntityModel`). Splines are not read: NexusForever loads them but never starts them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldEntity {
    pub id: u32,
    /// `EntityType`.
    pub entity_type: u8,
    /// `Creature2` id.
    pub creature: u32,
    pub world: u16,
    pub area: u16,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub display_info: u32,
    pub outfit_info: u16,
    pub faction1: u16,
    pub faction2: u16,
    pub quest_checklist_idx: u8,
    pub active_prop_id: u64,
    pub world_socket_id: u16,
    /// `entity_stats` (stat, value), by stat.
    pub stats: Vec<(u8, f32)>,
    /// `entity_emote`: the emote it plays from the start.
    pub emote: Option<u16>,
    /// Its `entity_vendor` row, with its categories and items.
    pub vendor: Option<Vendor>,
}

/// What a vendor sells (`entity_vendor`, `entity_vendor_category` and `entity_vendor_item`, NexusForever's
/// `VendorInfo`).
#[derive(Debug, Clone, PartialEq)]
pub struct Vendor {
    pub buy_price_multiplier: f32,
    pub sell_price_multiplier: f32,
    /// By index.
    pub categories: Vec<VendorCategory>,
    /// By index.
    pub items: Vec<VendorItem>,
}

impl Default for Vendor {
    /// The columns' defaults.
    fn default() -> Self {
        Self { buy_price_multiplier: 1.0, sell_price_multiplier: 1.0, categories: Vec::new(), items: Vec::new() }
    }
}

/// An `entity_vendor_category` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VendorCategory {
    pub index: u32,
    pub localised_text_id: u32,
}

/// An `entity_vendor_item` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VendorItem {
    pub index: u32,
    pub category_index: u32,
    /// `Item2` id.
    pub item_id: u32,
    pub extra_costs: [ExtraCost; 2],
}

/// A price of a vendor item in items or currencies, instead of the item's own (`extraCost1*`, `extraCost2*`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtraCost {
    /// `ItemExtraCostType`: 0 none, 1 item, 2 currency, 3 account currency.
    pub cost_type: u8,
    pub quantity: u32,
    pub item_or_currency_id: u32,
}

/// The loot tables of the world database (`loot_group`, `loot_item`, `entity_loot`), read at startup like
/// NexusForever's `LootGroupManager`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LootTables {
    /// By id.
    pub groups: Vec<LootGroup>,
    /// By group, type and static id.
    pub items: Vec<LootItem>,
    /// `entity_loot`: (`Creature2` id, group id), by creature then group.
    pub creatures: Vec<(u32, u64)>,
}

/// A `loot_group` row: a draw of loot items and of other groups.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LootGroup {
    pub id: u64,
    /// The group it is drawn in; none for a group of its own.
    pub parent_id: Option<u64>,
    /// The chance, in percent, that the group is drawn in its parent.
    pub probability: f32,
    /// How many of its items and groups are drawn at least and at most (0: no limit).
    pub min_count: u32,
    pub max_count: u32,
    /// `LootConditionType`: who it is for (0 everyone, 1 a class).
    pub condition_type: u8,
    pub condition: u32,
}

/// A `loot_item` row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LootItem {
    /// The group it is drawn in.
    pub group_id: u64,
    /// `LootItemType`: 0 an item, 2 credits, …
    pub item_type: u8,
    pub static_id: u32,
    /// The chance, in percent, that it is drawn.
    pub probability: f32,
    pub min_count: u32,
    pub max_count: u32,
}

/// A character as the chat database knows it (`characterId`, `realmId`: NexusForever's `Identity`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChatCharacter {
    pub character_id: u64,
    pub realm_id: u16,
}

/// A `chat_channel` row, with its owner and members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatChannelRow {
    pub chat_id: u64,
    /// `ChatChannelType`.
    pub channel_type: u16,
    pub name: Option<String>,
    pub password: Option<String>,
    /// `ChatChannelReferenceType` (0 realm, 1 group, 2 guild) and its value (the realm id for a realm channel).
    pub reference: Option<(u8, u64)>,
    /// `chat_channel_owner`.
    pub owner: Option<ChatCharacter>,
    /// `chat_channel_member`, by character.
    pub members: Vec<ChatMemberRow>,
}

/// A `chat_channel_member` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMemberRow {
    pub character: ChatCharacter,
    /// `ChatChannelMemberFlags`: 1 owner, 2 moderator, 4 muted.
    pub flags: u32,
    /// The name in the chat database's `character` table (empty if it has none).
    pub name: String,
}

/// A change to the chat database (`nexus_forever_chat`), which the world server makes as its channels change and
/// writes in the same order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatWrite {
    /// Creates or updates the chat database's copy of a character (`character`), as NexusForever's chat server does
    /// when the character logs in.
    Character {
        character: ChatCharacter,
        name: String,
        realm_name: String,
        faction: u32,
        online: bool,
    },
    /// The character logged out.
    Offline {
        character: ChatCharacter,
    },
    CreateChannel {
        chat_id: u64,
        channel_type: u16,
        name: Option<String>,
        password: Option<String>,
        reference: Option<(u8, u64)>,
    },
    /// Deletes a channel and, with it, its members and owner.
    DeleteChannel {
        chat_id: u64,
    },
    /// A member joins (`chat_channel_member` and `character_chat_channel`).
    AddMember {
        chat_id: u64,
        character: ChatCharacter,
        flags: u32,
    },
    /// A member leaves (both rows; the owner row with them if it was the owner).
    RemoveMember {
        chat_id: u64,
        character: ChatCharacter,
    },
    SetFlags {
        chat_id: u64,
        character: ChatCharacter,
        flags: u32,
    },
    SetOwner {
        chat_id: u64,
        owner: Option<ChatCharacter>,
    },
    SetPassword {
        chat_id: u64,
        password: Option<String>,
    },
}

/// A character as the friendship database keys it (`characterId`, `realmId`): the same pair as the chat database's.
pub type FriendCharacter = ChatCharacter;

/// An `account` row of the friendship database (`nexus_forever_friendship`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendAccountRow {
    pub account_id: u32,
    pub email: Option<String>,
    /// The display name its account friends see (else the email).
    pub nickname: Option<String>,
    /// The public note its account friends see.
    pub status: Option<String>,
    /// `AccountPresenceState`.
    pub presence: u8,
    /// Refuses account friend requests.
    pub block_requests: bool,
    pub invites_suspended: bool,
    /// The character in the game, if any.
    pub active_character: Option<FriendCharacter>,
    /// UTC; none while online.
    pub last_online: Option<NaiveDateTime>,
}

/// A `character` row of the friendship database, with its `Level` stat (`character_stat`, stat 10).
#[derive(Debug, Clone, PartialEq)]
pub struct FriendCharacterRow {
    pub character: FriendCharacter,
    pub realm_name: Option<String>,
    pub name: Option<String>,
    pub account_id: u32,
    pub race: u8,
    pub class: u8,
    pub path: u8,
    pub faction: u32,
    pub world_zone_id: u16,
    pub world_id: u32,
    /// UTC; none while online.
    pub last_online: Option<NaiveDateTime>,
    pub level: Option<f32>,
}

/// A `friendship` row: `inviter` has `friend` as a friend, rival or ignored character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendshipRow {
    pub id: u64,
    pub inviter: FriendCharacter,
    pub friend: FriendCharacter,
    pub note: Option<String>,
    /// `FriendshipType`.
    pub friendship_type: i32,
}

/// A `friendship_invite` row: `inviter` asked `invitee` to be friends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendInviteRow {
    pub id: u64,
    pub invitee: FriendCharacter,
    pub inviter: FriendCharacter,
    pub seen: bool,
    pub note: Option<String>,
    /// UTC.
    pub expiration: NaiveDateTime,
}

/// A `friendship_account` row: one direction of an account friendship (NexusForever stores both).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountFriendshipRow {
    pub id: u64,
    pub inviter: u32,
    pub invitee: u32,
    /// The inviter's private note on the invitee.
    pub note: Option<String>,
}

/// A `friendship_account_invite` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInviteRow {
    pub id: u64,
    pub invitee: u32,
    pub inviter: u32,
    pub seen: bool,
    pub note: Option<String>,
    /// UTC.
    pub expiration: NaiveDateTime,
}

/// Everything the friendship database holds, by id.
///
/// NexusForever also links each friendship and invite to its characters or accounts (`character_friend`,
/// `character_friend_inverse`, `character_friend_invite`, `character_friend_invite_pending` and the `account_` ones);
/// these links always follow the rows' own columns, so StarCore reads the rows and writes the links with them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FriendRows {
    pub accounts: Vec<FriendAccountRow>,
    pub characters: Vec<FriendCharacterRow>,
    pub friendships: Vec<FriendshipRow>,
    pub invites: Vec<FriendInviteRow>,
    pub account_friendships: Vec<AccountFriendshipRow>,
    pub account_invites: Vec<AccountInviteRow>,
}

/// A change to the friendship database, written in the order the world makes them.
#[derive(Debug, Clone, PartialEq)]
pub enum FriendWrite {
    /// Inserts or updates an account.
    Account(FriendAccountRow),
    /// Inserts or updates a character (its account must exist) and its level.
    Character(FriendCharacterRow),
    /// A friendship and its links (both characters must exist).
    AddFriendship(FriendshipRow),
    SetFriendship {
        id: u64,
        note: Option<String>,
        friendship_type: i32,
    },
    RemoveFriendship {
        id: u64,
    },
    AddInvite(FriendInviteRow),
    SeenInvite {
        id: u64,
    },
    RemoveInvite {
        id: u64,
    },
    AddAccountFriendship(AccountFriendshipRow),
    SetAccountFriendshipNote {
        id: u64,
        note: Option<String>,
    },
    RemoveAccountFriendship {
        id: u64,
    },
    AddAccountInvite(AccountInviteRow),
    SeenAccountInvite {
        id: u64,
    },
    RemoveAccountInvite {
        id: u64,
    },
}

/// A character of the character database, as the social systems see it (`CharacterStore::character_card`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CharacterCard {
    pub id: u64,
    pub account_id: u32,
    pub name: String,
    pub race: u8,
    pub class: u8,
    pub sex: u8,
    pub path: u8,
    pub faction_id: u16,
    /// The `Level` stat when present, else `character.level`.
    pub level: u8,
    pub world_id: u16,
    pub world_zone_id: u16,
    /// UTC.
    pub last_online: Option<NaiveDateTime>,
}

/// A character as the group database keys it (`characterId`, `realmId`): the same pair as the chat database's.
pub type GroupCharacter = ChatCharacter;

/// A `character` row of the group database (`nexus_forever_group`): what a group shows of a member, kept for those
/// who are not in the game, with the `character_stat` and `character_property` rows NexusForever keeps for it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupCharacterRow {
    pub character: GroupCharacter,
    pub realm_name: String,
    pub name: String,
    pub sex: u8,
    pub race: u8,
    pub class: u8,
    pub path: u8,
    pub faction: u32,
    pub current_realm: u16,
    pub world_zone_id: u16,
    /// The world (NexusForever's `mapId`).
    pub map_id: u32,
    pub position: [f32; 3],
    /// `Stat` and value: level, health, shield, interrupt armour, focus.
    pub stats: Vec<(u8, f32)>,
    /// `Property` and value: the maximums of the same.
    pub properties: Vec<(u8, f32)>,
}

/// A `group` row's settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroupSettings {
    pub group_id: u64,
    /// `GroupFlags`.
    pub flags: u32,
    /// `LootRule` under the threshold, then for the threshold and over, the `LootThreshold` and the
    /// `HarvestLootRule`.
    pub loot_rule: u8,
    pub loot_rule_threshold: u8,
    pub loot_threshold: u8,
    pub loot_rule_harvest: u8,
}

/// A `group_member` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroupMemberRow {
    pub character: GroupCharacter,
    /// Its place in the group, from 1.
    pub index: u32,
    /// `GroupMemberInfoFlags`.
    pub flags: u32,
}

/// A group: its `group` row, its leader (`group_leader`), members (`group_member`, with their `character_group`
/// links) and target markers (`group_marker`: `GroupMarker` and unit).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupRow {
    pub settings: GroupSettings,
    /// A group of a match (`match` set): NexusForever's instance groups, which StarCore leaves alone.
    pub in_match: bool,
    pub leader: Option<GroupCharacter>,
    pub members: Vec<GroupMemberRow>,
    pub markers: Vec<(i32, u32)>,
}

/// What the group database holds, but the invites and requests to join (which StarCore keeps in memory: they last
/// 30 seconds).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupRows {
    pub characters: Vec<GroupCharacterRow>,
    pub groups: Vec<GroupRow>,
}

/// A change to the group database, written in the order the world makes them.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupWrite {
    /// Inserts or updates a character, and the stats and properties it lists.
    Character(GroupCharacterRow),
    /// A new group, without members yet.
    AddGroup(GroupSettings),
    /// Its flags and loot rules.
    SetGroup(GroupSettings),
    /// The group and everything of it.
    RemoveGroup {
        group_id: u64,
    },
    /// A member (its character must exist) and its `character_group` link, as its primary group.
    AddMember {
        group_id: u64,
        member: GroupMemberRow,
    },
    SetMemberFlags {
        group_id: u64,
        character: GroupCharacter,
        flags: u32,
    },
    /// A member, its link, and the group's leader row if it was the leader.
    RemoveMember {
        group_id: u64,
        character: GroupCharacter,
    },
    /// The leader (a member).
    SetLeader {
        group_id: u64,
        leader: GroupCharacter,
    },
    /// A target marker on a unit (no other marker of the group may be on it).
    SetMarker {
        group_id: u64,
        marker: i32,
        unit_id: u32,
    },
    RemoveMarker {
        group_id: u64,
        marker: i32,
    },
}

/// A character as a guild roster shows it (`character` with its `Level` stat), and the guild it shows under its name
/// (`guildAffiliation`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuildCharacterRow {
    pub character_id: u64,
    pub name: String,
    pub sex: u8,
    pub class: u8,
    /// `activePath`.
    pub path: u8,
    /// `factionId`.
    pub faction: u16,
    pub level: u8,
    /// UTC: none before the first logout.
    pub last_online: Option<NaiveDateTime>,
    pub guild_affiliation: Option<u64>,
}

/// A `guild_rank` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuildRankRow {
    /// 0 the leader's, 9 the lowest.
    pub index: u8,
    pub name: String,
    /// `GuildRankPermission`.
    pub permission: u32,
    pub bank_withdraw_permission: u64,
    pub money_withdrawal_limit: u64,
    pub repair_limit: u64,
}

/// A `guild_member` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuildMemberRow {
    pub character_id: u64,
    pub rank: u8,
    pub note: String,
    /// -1: none.
    pub community_plot_reservation: i32,
}

/// A `guild_guild_data` row: what only guilds (of the `Guild` type) have. NexusForever keeps the standard's parts
/// but not their dyes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuildDataRow {
    pub message_of_the_day: String,
    pub additional_info: String,
    pub background_icon_part_id: u16,
    pub foreground_icon_part_id: u16,
    pub scan_lines_part_id: u16,
}

/// A live guild (no `deleteTime`): its `guild` row, ranks by index, members by character and data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuildRow {
    pub id: u64,
    /// `GuildType`.
    pub guild_type: u8,
    pub name: String,
    /// `GuildFlag`.
    pub flags: u32,
    pub leader_id: Option<u64>,
    /// UTC.
    pub create_time: NaiveDateTime,
    pub ranks: Vec<GuildRankRow>,
    pub members: Vec<GuildMemberRow>,
    pub data: Option<GuildDataRow>,
}

/// What the character database holds of guilds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuildRows {
    /// The live guilds, by id.
    pub guilds: Vec<GuildRow>,
    /// The highest guild id in use, deleted guilds included (0 if none): new ids follow it, as in NexusForever.
    pub max_guild_id: u64,
    /// The characters (not deleted) that are members of a live guild or show one under their name, by id.
    pub characters: Vec<GuildCharacterRow>,
}

/// A change to the guilds of the character database, written in the order the world makes them.
#[derive(Debug, Clone, PartialEq)]
pub enum GuildWrite {
    /// A new guild with its ranks, members and data.
    AddGuild(GuildRow),
    /// Deletes a guild the way NexusForever does: `deleteTime` set, the name moved to `originalName` (freeing it),
    /// the leader to `originalLeaderId`. Its ranks and members stay.
    DeleteGuild {
        id: u64,
        delete_time: NaiveDateTime,
    },
    SetLeader {
        id: u64,
        leader_id: u64,
    },
    SetFlags {
        id: u64,
        flags: u32,
    },
    SetMessageOfTheDay {
        id: u64,
        message: String,
    },
    SetAdditionalInfo {
        id: u64,
        info: String,
    },
    /// Inserts or replaces a rank.
    SetRank {
        id: u64,
        rank: GuildRankRow,
    },
    RemoveRank {
        id: u64,
        index: u8,
    },
    /// Inserts or replaces a member.
    SetMember {
        id: u64,
        member: GuildMemberRow,
    },
    RemoveMember {
        id: u64,
        character_id: u64,
    },
    /// The guild a character shows under its name (`character.guildAffiliation`).
    SetAffiliation {
        character_id: u64,
        guild_id: Option<u64>,
    },
    /// A character's `CharacterFlag`s (`character.flags`), where its holomark settings are.
    SetCharacterFlags {
        character_id: u64,
        flags: u32,
    },
}
