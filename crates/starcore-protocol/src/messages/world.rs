//! Messages of the world server (port 24000), from NexusForever's `NexusForever.Network.World`: the handshake and the
//! character screen so far.
//!
//! Each message implements the trait its direction needs on the server, plus the opposite one for StarCore's test
//! client. Game identifiers (race, class, faction, item slot…) are kept as the integers the game tables use.

use super::shared::RealmMessage;
use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::{Field, Message};

// ---------------------------------------------------------------- shared structures

/// What an item looks like on a character (NexusForever's `ItemVisual`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct ItemVisual {
    /// `ItemSlot` (costume slot, or 100+ for body parts).
    #[field(bits = 7)]
    pub slot: u8,
    #[field(bits = 15)]
    pub display_id: u16,
    #[field(bits = 14)]
    pub colour_set_id: u16,
    pub dye_data: u32,
}

/// A character across realms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct Identity {
    #[field(bits = 14)]
    pub realm_id: u16,
    pub id: u64,
}

/// Position and orientation in a world.
#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct WorldLocation {
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

/// Character labels and their values: a 4-bit count, then the labels, then the values (two parallel lists).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Labels(pub Vec<(u32, u32)>);

impl Field for Labels {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.0.len() as u64, 4);
        for (label, _) in &self.0 {
            w.write_u32(*label);
        }
        for (_, value) in &self.0 {
            w.write_u32(*value);
        }
    }

    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(4)? as usize;
        let labels = (0..count).map(|_| r.read_u32()).collect::<Result<Vec<_>, _>>()?;
        let values = (0..count).map(|_| r.read_u32()).collect::<Result<Vec<_>, _>>()?;
        Ok(Self(labels.into_iter().zip(values).collect()))
    }
}

// ---------------------------------------------------------------- handshake

/// First message of the client on the world server: the session key issued by the auth server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientHelloRealm)]
pub struct ClientHelloRealm {
    pub account_id: u32,
    pub session_key: [u8; 16],
    pub unused: u64,
    /// The account email.
    pub account: String,
    /// Always 3.
    pub always_3: u32,
}

// ---------------------------------------------------------------- character screen: requests

/// Asks for the character list (sent after the handshake and when returning to the character screen).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientCharacterList)]
pub struct ClientCharacterList;

/// Asks for the realm list (realm selection screen).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientRealmList)]
pub struct ClientRealmList;

/// Sent regularly on the character screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientPregameKeepAlive)]
pub struct ClientPregameKeepAlive;

// ---------------------------------------------------------------- character screen: account state

/// An account currency (5-bit `AccountCurrencyType`) and its amount.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct AccountCurrency {
    #[field(bits = 5)]
    pub currency_type: u8,
    pub amount: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAccountCurrencies)]
pub struct ServerAccountCurrencies {
    pub currencies: Vec<AccountCurrency>,
}

/// Account-wide unlocks (`GenericUnlockEntry` ids).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGenericUnlockAccountList)]
pub struct ServerGenericUnlockAccountList {
    pub entry_ids: Vec<u32>,
}

/// An account entitlement (`Entitlement` id) and its count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct AccountEntitlement {
    pub entitlement_id: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAccountEntitlements)]
pub struct ServerAccountEntitlements {
    pub entitlements: Vec<AccountEntitlement>,
}

/// Subscription tier: Signature (subscriber) or Basic (free to play).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
#[field(bits = 5)]
pub enum AccountTier {
    #[default]
    Basic = 0,
    Signature = 1,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAccountTier)]
pub struct ServerAccountTier {
    pub tier: AccountTier,
}

/// Highest level reached by a character of the account (at least 1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMaxCharacterLevelAchieved)]
pub struct ServerMaxCharacterLevelAchieved {
    pub level: u32,
}

// ---------------------------------------------------------------- character list

/// A character as shown on the character screen.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct CharacterListEntry {
    pub id: u64,
    pub name: String,
    #[field(bits = 2)]
    pub sex: u8,
    #[field(bits = 5)]
    pub race: u8,
    #[field(bits = 5)]
    pub class: u8,
    pub faction: u32,
    pub level: u32,
    /// Body: customisation turned into item visuals.
    pub appearance: Vec<ItemVisual>,
    pub gear: Vec<ItemVisual>,
    #[field(bits = 15)]
    pub world_id: u16,
    #[field(bits = 15)]
    pub world_zone_id: u16,
    #[field(bits = 14)]
    pub realm_id: u16,
    pub location: WorldLocation,
    #[field(bits = 3)]
    pub path: u8,
    pub is_locked: bool,
    pub requires_rename: bool,
    /// Gear slots to show.
    pub gear_mask: u32,
    /// Customisation: (label, value) pairs.
    pub labels: Labels,
    /// Face and body sliders.
    pub bones: Vec<f32>,
    pub last_logged_out_days: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerCharacterList)]
pub struct ServerCharacterList {
    /// FILETIME (100 ns since 1601) of the server's local time.
    pub server_time: u64,
    pub characters: Vec<CharacterListEntry>,
    /// `CharacterCreation` ids; the client does not seem to use them.
    pub enabled_character_creation_ids: Vec<u32>,
    pub disabled_character_creation_ids: Vec<u32>,
    #[field(bits = 14)]
    pub realm_id: u16,
    pub character_remove_identity: Identity,
    pub character_remove_time: u32,
    pub character_reservation_count: u32,
    /// Characters the account can still create.
    pub max_number_characters: u32,
    pub additional_count: u32,
    /// Faction the account is limited to (0: none).
    #[field(bits = 14)]
    pub faction_restriction: u16,
    pub free_level_50: bool,
}

// ---------------------------------------------------------------- realm list

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
#[field(bits = 3)]
pub enum RealmStatus {
    #[default]
    Unknown = 0,
    Offline = 1,
    Down = 2,
    Standby = 3,
    Up = 4,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
#[field(bits = 3)]
pub enum RealmPopulation {
    #[default]
    Low = 0,
    Medium = 1,
    High = 2,
    Full = 3,
}

/// The account's data on a realm.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct AccountRealmData {
    #[field(bits = 14)]
    pub realm_id: u16,
    pub character_count: u32,
    pub last_played_character: String,
    pub last_played_time: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct RealmInfo {
    pub realm_id: u32,
    pub realm_name: String,
    pub realm_note_string_id: u32,
    /// `RealmFlag` bits.
    pub flags: u32,
    pub realm_type: super::auth::RealmType,
    pub status: RealmStatus,
    pub population: RealmPopulation,
    pub unused1: u32,
    pub unused2: [u8; 16],
    pub account_realm_data: AccountRealmData,
    pub unused3: u16,
    pub unused4: u16,
    pub unused5: u16,
    pub unused6: u16,
}

/// The realm list; the client only reads it on the realm selection screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerRealmList)]
pub struct ServerRealmList {
    pub unused: u64,
    pub realms: Vec<RealmInfo>,
    pub messages: Vec<RealmMessage>,
}

// ---------------------------------------------------------------- character creation, deletion and selection

/// Customisation choices: a 32-bit count, then the labels, then the values (two parallel lists).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Customisations(pub Vec<(u32, u32)>);

impl Field for Customisations {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_u32(self.0.len() as u32);
        for (label, _) in &self.0 {
            w.write_u32(*label);
        }
        for (_, value) in &self.0 {
            w.write_u32(*value);
        }
    }

    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_u32()? as usize;
        // Each entry takes 64 bits: a count beyond what is left is malformed, not a reason to allocate.
        if count > r.bytes_remaining() / 8 {
            return Err(ReadError::InvalidValue("customisation count beyond the end of the packet"));
        }
        let labels = (0..count).map(|_| r.read_u32()).collect::<Result<Vec<_>, _>>()?;
        let values = (0..count).map(|_| r.read_u32()).collect::<Result<Vec<_>, _>>()?;
        Ok(Self(labels.into_iter().zip(values).collect()))
    }
}

/// Creates a character from a `CharacterCreation` entry (class, race, sex, faction, start, starting items).
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(client, opcode = ClientCharacterCreate)]
pub struct ClientCharacterCreate {
    pub character_creation_id: u32,
    pub name: String,
    #[field(bits = 3)]
    pub path: u8,
    pub customisations: Customisations,
    pub bones: Vec<f32>,
}

/// Outcome of a character creation, deletion, rename or transfer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
#[field(bits = 6)]
pub enum CharacterModifyResult {
    #[default]
    DeleteOk = 0x00,
    DeleteFailed = 0x01,
    DeleteFailedGuildMaster = 0x02,
    CreateOk = 0x03,
    CreateFailed = 0x04,
    CreateFailedItems = 0x05,
    CreateFailedUniqueName = 0x06,
    CreateFailedActionBar = 0x07,
    CreateFailedQuests = 0x08,
    CreateFailedAccountFull = 0x09,
    CreateFailedInvalidName = 0x0A,
    CreateFailedFaction = 0x0B,
    CreateFailedInternal = 0x0C,
    RenameFailed = 0x0D,
    RenameFailedInternal = 0x0E,
    RenameFailedInvalidName = 0x0F,
    RenameFailedUniqueName = 0x10,
    RenameFailedNoRename = 0x11,
    RenameOk = 0x12,
    RenameFailedNoCurrency = 0x13,
    RealmTransferFailedInvalidRealm = 0x14,
    RealmTransferOk = 0x15,
    RealmTransferFailedServerDown = 0x16,
    RealmTransferFailedCharacterOnline = 0x17,
    RealmTransferFailedInvalidCharacter = 0x18,
    RealmTransferFailedCharacterLocked = 0x19,
    RealmTransferFailedNoCurrency = 0x1A,
    RealmTransferFailedDbError = 0x1B,
    RealmTransferFailedHasAuction = 0x1C,
    RealmTransferFailedInGuild = 0x1D,
    RealmTransferFailedHasCreddExchange = 0x1E,
    RealmTransferFailedCharacterBusy = 0x1F,
    RealmTransferFailedHasMail = 0x20,
    RealmTransferFailedServerFull = 0x21,
    RedeemCreddFailedNoCredd = 0x22,
    RedeemCreddFailedNoEntitlement = 0x23,
    RedeemCreddFailedInternal = 0x24,
    RedeemCreddOk = 0x25,
    RedeemCreddFailedInvalidCredd = 0x26,
    RedeemCreddFailedPlatformError = 0x27,
    RedeemCreddFailedPlatformPermaFail = 0x28,
    RedeemCreddFailedPlatformTempFail = 0x29,
    DeleteFailedCharacterOnline = 0x2A,
    RenameFailedCharacterOnline = 0x2B,
    CreateFailedCharacterOnline = 0x2C,
    RealmTransferFailedNoSubscription = 0x2D,
    RealmTransferFailedInternal = 0x2E,
    RealmTransferFailedMoney = 0x2F,
    RealmTransferFailedCharacterCooldown = 0x30,
    RenameFailedGameSessionMissing = 0x31,
    RealmTransferFailedHasSavedInstance = 0x33,
    UndeleteOk = 0x34,
    UndeleteFailed = 0x35,
    RealmTransferFailedFactionRestricted = 0x37,
    CreateFailedMaxLevel = 0x38,
    CreateFailedInsufficientFunds = 0x39,
    CreateFailedMissingEntitlement = 0x3A,
}

/// Answer to `ClientCharacterCreate`.
///
/// NexusForever quirk kept: the result is written on 3 bits, so only results 0 to 7 reach the client intact
/// (`CreateFailedInvalidName`, 0x0A, arrives as 0x02).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCharacterCreate)]
pub struct ServerCharacterCreate {
    pub character_id: u64,
    pub world_id: u32,
    #[field(bits = 3)]
    pub result: CharacterModifyResult,
}

/// Deletes one of the account's characters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientCharacterDelete)]
pub struct ClientCharacterDelete {
    pub character_id: u64,
}

/// Answer to `ClientCharacterDelete`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCharacterDeleteResult)]
pub struct ServerCharacterDeleteResult {
    pub result: CharacterModifyResult,
    /// With `DeleteFailedGuildMaster`, selects the kind of guild named in the error.
    pub data: u32,
}

/// Enters the world with one of the account's characters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientCharacterSelect)]
pub struct ClientCharacterSelect {
    pub character_id: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
#[field(bits = 3)]
pub enum CharacterSelectResult {
    FailedRename = 1,
    #[default]
    Failed = 2,
    FailedDisabled = 3,
    FailedCharacterInWorld = 4,
}

/// Refuses a `ClientCharacterSelect`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCharacterSelectFail)]
pub struct ServerCharacterSelectFail {
    pub result: CharacterSelectResult,
}
