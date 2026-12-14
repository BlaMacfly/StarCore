//! Messages that bring a player into the world and out of it, from NexusForever's `NexusForever.Network.World`
//! (`Player.OnAddToMap`, `SendPacketsAfterAddToMap`, `OnLogin`, `OnEnteredWorld` and the logout).
//!
//! Lists StarCore always sends empty for now are [`NoEntries`]: their element types are not modelled yet.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::messages::entity::NoEntries;
use crate::messages::world::{AccountCurrency, Identity};
use crate::{Field, Message};

// ---------------------------------------------------------------- shared structures

/// Exactly `N` values: the list, padded with defaults (or cut) to `N` when written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed<T, const N: usize>(pub Vec<T>);

impl<T, const N: usize> Default for Fixed<T, N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Field + Default, const N: usize> Field for Fixed<T, N> {
    fn write_field(&self, w: &mut BitWriter, bits: Option<u32>) {
        let padding = N.saturating_sub(self.0.len());
        self.0.iter().take(N).for_each(|value| value.write_field(w, bits));
        (0..padding).for_each(|_| T::default().write_field(w, bits));
    }
    fn read_field(r: &mut BitReader<'_>, bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(Self((0..N).map(|_| T::read_field(r, bits)).collect::<Result<_, _>>()?))
    }
}

/// Where an item is (`ItemLocation`): 9-bit `InventoryLocation` and the index in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct ItemLocation {
    #[field(bits = 9)]
    pub location: u16,
    pub bag_index: u32,
}

/// `Item.PriceInfo` (its `AltAmount` and `CurrencyId` are not written).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct PriceInfo {
    #[field(bits = 3)]
    pub cost_type: u8,
    pub amount: u32,
    pub value: u32,
}

/// An item as the client sees it (NexusForever's network `Item`). The crafting values are kept as NexusForever
/// packs them (`CraftStats`, `RuneSlots`, `ItemThresholds`, `WorldRequirements`).
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct Item {
    pub guid: u64,
    pub maker_character_id: u64,
    #[field(bits = 18)]
    pub item2_id: u32,
    pub location: ItemLocation,
    pub stack_count: u32,
    pub charges: u32,
    pub circuit_data: u64,
    pub glyph_data: u32,
    pub threshold_data: u64,
    pub durability: f32,
    pub dye_data: u32,
    /// `ItemFlags`.
    pub flags: u8,
    pub return_time_remaining: u32,
    pub expire_time_remaining: u32,
    pub update_time_offset: u32,
    pub sell_price_primary: PriceInfo,
    pub sell_price_secondary: PriceInfo,
    #[field(bits = 18)]
    pub power_core_item2_id: u32,
    #[field(count = 3)]
    pub microchips: Vec<u32>,
    #[field(count = 4)]
    pub glyphs: Vec<u32>,
    #[field(count = 6)]
    pub trading_partners: Vec<Identity>,
    pub world_requirements: u32,
}

/// An item and why it changed (6-bit `ItemUpdateReason`; 0x31 `NoReason`).
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct InventoryItem {
    pub item: Item,
    #[field(bits = 6)]
    pub reason: u8,
}

// ---------------------------------------------------------------- entering the world

/// Loads the game screen (from the character screen) or another world.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerChangeWorld)]
pub struct ServerChangeWorld {
    #[field(bits = 15)]
    pub world_id: u16,
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

/// `CharacterFlag`s. NexusForever sends it before the player's entity: the client's UI reads them (the Holomark
/// options) when its document loads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCharacterFlagsUpdated)]
pub struct ServerCharacterFlagsUpdated {
    pub flags: u32,
}

/// Game time, in seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerTimeOfDay)]
pub struct ServerTimeOfDay {
    pub time_of_day: u32,
    pub season: u32,
    pub length_of_day: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerPathInitialise)]
pub struct ServerPathInitialise {
    #[field(bits = 3)]
    pub active_path: u8,
    /// Xp of each path.
    pub path_progress: [u32; 4],
    /// `PathUnlockedMask`.
    #[field(bits = 4)]
    pub unlocked_mask: u8,
    /// Days since the active path was chosen, negative.
    pub time_since_last_activate_in_days: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerHousingBasics)]
pub struct ServerHousingBasics {
    pub residence_id: u64,
    pub neighbourhood_id: u64,
    /// `ResidencePrivacyLevelFlags`.
    pub privacy_level: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerHousingNeighbours)]
pub struct ServerHousingNeighbours {
    pub neighbours: NoEntries,
}

/// The client answers with `ClientCombatOptions` and `ClientPlayerMovementSpeedUpdate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerInstanceSettings)]
pub struct ServerInstanceSettings {
    #[field(bits = 2)]
    pub difficulty: u8,
    pub prime_level: u32,
    /// `WorldSetting` flags.
    pub flags: u8,
    /// Milliseconds between the client's movement updates (NexusForever: 125).
    pub client_entity_send_update_interval: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCostumeList)]
pub struct ServerCostumeList {
    pub costumes: NoEntries,
}

/// The account's unlocked costume items.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCostumeItemList)]
pub struct ServerCostumeItemList {
    pub item2_ids: Vec<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct FactionReputation {
    #[field(bits = 14)]
    pub faction_id: u16,
    pub value: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct PlayerFaction {
    #[field(bits = 14)]
    pub faction_id: u16,
    #[field(count = 16)]
    pub reputations: Vec<FactionReputation>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct Pet {
    pub guid: u32,
    #[field(bits = 18)]
    pub summoning_spell: u32,
    #[field(bits = 5)]
    pub valid_stances: u8,
    #[field(bits = 5)]
    pub stance: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct CharacterEntitlement {
    #[field(bits = 14)]
    pub entitlement: u16,
    pub count: u32,
}

/// The player's own state: inventory, money, experience, faction…
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerPlayerCreate)]
pub struct ServerPlayerCreate {
    pub inventory: Vec<InventoryItem>,
    /// By `CurrencyType` - 1.
    pub money: [u64; 16],
    pub xp: u32,
    pub rest_bonus_xp: u32,
    /// `ItemProficiency` flags.
    pub item_proficiencies: u32,
    pub elder_points: u32,
    pub daily_elder_points: u32,
    #[field(bits = 3)]
    pub spec_index: u8,
    pub bonus_power: u16,
    pub unknown_a0: u32,
    pub faction: PlayerFaction,
    pub pets: Vec<Pet>,
    pub input_key_set: u32,
    pub unknown_bc: u16,
    pub active_costume_index: i32,
    pub unknown_c4: u32,
    pub unknown_c8: u32,
    #[field(count = 6)]
    pub known_dyes: Vec<u16>,
    pub tradeskill_materials: Fixed<u16, 512>,
    pub gear_score: f32,
    pub is_pvp_server: bool,
    pub matching_eligibility_flag_mask: u32,
    pub character_entitlements: Vec<CharacterEntitlement>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct Title {
    #[field(bits = 14)]
    pub title_id: u16,
    pub revoked: bool,
    pub in_schedule: bool,
    pub time_remaining: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerTitles)]
pub struct ServerTitles {
    pub titles: Vec<Title>,
}

/// One item added to the inventory (NexusForever sends the ability items this way).
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerItemAdd)]
pub struct ServerItemAdd {
    pub item: InventoryItem,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct AbilitySpell {
    #[field(bits = 18)]
    pub spell4_base_id: u32,
    #[field(bits = 4)]
    pub tier_index_achieved: u8,
    #[field(bits = 3)]
    pub spec_index: u8,
}

/// The ability book (NexusForever's `ServerAbilities`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAbilityBook)]
pub struct ServerAbilityBook {
    pub spells: Vec<AbilitySpell>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAbilityPoints)]
pub struct ServerAbilityPoints {
    pub ability_points: u32,
    pub total_ability_points: u32,
}

/// An action bar slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct ActionSetAction {
    /// `ShortcutType`.
    #[field(bits = 4)]
    pub shortcut_type: u8,
    pub location: ItemLocation,
    pub object_id: u32,
}

/// One spec's action bar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerActionSet)]
pub struct ServerActionSet {
    #[field(bits = 3)]
    pub spec_index: u8,
    #[field(bits = 2)]
    pub unlocked: u8,
    /// `LimitedActionSetResult`.
    #[field(bits = 6)]
    pub result: u8,
    #[field(count = 6)]
    pub actions: Vec<ActionSetAction>,
}

/// One spec's AMPs (`EldanAugmentation` ids).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAmpList)]
pub struct ServerAmpList {
    #[field(bits = 3)]
    pub spec_index: u8,
    #[field(count = 7)]
    pub amps: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCooldownList)]
pub struct ServerCooldownList {
    pub cooldowns: NoEntries,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerPetCustomisationList)]
pub struct ServerPetCustomisationList {
    /// 512 flags, most significant bit first.
    pub unlocked_flair: Fixed<u8, 64>,
    pub pet_customisations: NoEntries,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerDatacubeUpdateList)]
pub struct ServerDatacubeUpdateList {
    pub datacubes: NoEntries,
    pub volumes: NoEntries,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMailAvailable)]
pub struct ServerMailAvailable {
    pub new_mail: bool,
    pub mails: NoEntries,
}

/// The explored hexes of a zone map.
///
/// NexusForever quirk: its bit array has `size` bits, `size` being the hex count plus 8 when that count is not a
/// multiple of 8; the message gives `size / 8` and then every byte of the array, one more than announced in that case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerZoneMap)]
pub struct ServerZoneMap {
    pub zone_map_id: u32,
    pub bits: ZoneMapBits,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ZoneMapBits {
    /// Size in bits, as NexusForever computes it.
    pub size: u32,
    /// `(size - 1) / 8 + 1` bytes, least significant bit first.
    pub bytes: Vec<u8>,
}

impl ZoneMapBits {
    /// An empty map of `hexes` hexes, sized like NexusForever's `ZoneMap`.
    pub fn new(hexes: u32) -> Self {
        let size = hexes + if hexes.is_multiple_of(8) { 0 } else { 8 };
        Self { size, bytes: vec![0; (size.max(1) as usize - 1) / 8 + 1] }
    }
}

impl Field for ZoneMapBits {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_u32(self.size / 8);
        self.bytes.iter().for_each(|&b| w.write_u8(b));
    }
    /// Reads the announced bytes (what the client reads).
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_u32()?;
        let bytes = (0..count).map(|_| r.read_u8()).collect::<Result<_, _>>()?;
        Ok(Self { size: count * 8, bytes })
    }
}

/// An account currency's amount.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAccountCurrencyGrant)]
pub struct ServerAccountCurrencyGrant {
    pub currency: AccountCurrency,
    pub new_amount: u64,
    pub signature_bonus_amount: u64,
    pub essence_bonus_amount: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerQuestInit)]
pub struct ServerQuestInit {
    pub completed: Vec<super::quest::QuestComplete>,
    pub inactive: Vec<super::quest::QuestInactive>,
    pub active: Vec<super::quest::QuestActive>,
    pub daily_random_seed: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerAchievementInit)]
pub struct ServerAchievementInit {
    pub achievements: NoEntries,
}

/// A reward modifier: 2-bit `RewardModifierValueType`, then a float (additive or multiplicative scalar) or an
/// integer (discrete).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RewardModifier {
    AdditiveScalar(f32),
    Discrete(u32),
    MultiplicativeScalar(f32),
    /// Type 3: no value.
    Other,
}

impl Default for RewardModifier {
    fn default() -> Self {
        Self::AdditiveScalar(0.0)
    }
}

impl Field for RewardModifier {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        match *self {
            Self::AdditiveScalar(value) => {
                w.write_bits(0, 2);
                w.write_f32(value);
            }
            Self::Discrete(value) => {
                w.write_bits(1, 2);
                w.write_u32(value);
            }
            Self::MultiplicativeScalar(value) => {
                w.write_bits(2, 2);
                w.write_f32(value);
            }
            Self::Other => w.write_bits(3, 2),
        }
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(match r.read_bits(2)? {
            0 => Self::AdditiveScalar(r.read_f32()?),
            1 => Self::Discrete(r.read_u32()?),
            2 => Self::MultiplicativeScalar(r.read_f32()?),
            _ => Self::Other,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct RewardOwnerMultiplier {
    /// `RewardModifierOwner`.
    #[field(bits = 4)]
    pub owner_type: u8,
    pub owner_id: u32,
    pub modifier: RewardModifier,
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct RewardProperty {
    /// `RewardPropertyType`.
    #[field(bits = 6)]
    pub id: u8,
    pub data: u32,
    pub modifier: RewardModifier,
    #[field(count = 8)]
    pub owner_multipliers: Vec<RewardOwnerMultiplier>,
}

/// The reward properties of the account (bag slots, character slots, bonuses…).
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerPremiumRewards)]
pub struct ServerPremiumRewards {
    #[field(count = 8)]
    pub properties: Vec<RewardProperty>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerResurrectionState)]
pub struct ServerResurrectionState {
    pub forbidden: bool,
    /// `ResurrectionType` (written as 64 bits).
    pub rez_type: u64,
}

/// `ResurrectionType` flags.
pub mod resurrection_type {
    pub const NONE: u8 = 0;
    pub const WAKE_HERE: u8 = 1;
    pub const HOLOCRYPT: u8 = 2;
    pub const SPELL_CASTER_LOCATION: u8 = 4;
    pub const EXIT_INSTANCE: u8 = 32;
    pub const WAKE_HERE_SERVICE_TOKEN: u8 = 64;
}

/// A dead player is shown how it may come back (`ServerResurrectionShow`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerResurrectionShow)]
pub struct ServerResurrectionShow {
    /// The ghost the player controls.
    pub ghost_id: u32,
    pub rez_cost: u32,
    pub time_until_rez_ms: u32,
    pub dead: bool,
    /// `ResurrectionType` flags.
    #[field(bits = 8)]
    pub show_rez_flags: u8,
    pub has_caster_rez_request: bool,
    pub time_until_wake_here_ms: u32,
    pub time_until_force_rez_ms: u32,
}

/// The ways a dead player may come back changed (`ServerResurrectionUpdate`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerResurrectionUpdate)]
pub struct ServerResurrectionUpdate {
    #[field(bits = 8)]
    pub show_rez_flags: u8,
    pub has_caster_rez_request: bool,
}

/// A dead player chose how to come back (`ClientResurrectAccept`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientResurrectAccept)]
pub struct ClientResurrectAccept {
    pub unit_id: u32,
    /// Seven bits of unknown purpose.
    #[field(bits = 7)]
    pub unknown1: u8,
    /// `ResurrectionType`, 32 bits.
    pub rez_type: u32,
}

/// `ExpReason` values StarCore sends.
pub mod exp_reason {
    pub const CHEAT: u32 = 1;
    pub const KILL_CREATURE: u32 = 2;
    pub const QUEST: u32 = 3;
}

/// Experience a player gained (`ServerExperienceGained`): the total counts the rest and signature bonuses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerExperienceGained)]
pub struct ServerExperienceGained {
    pub total_xp_gained: u32,
    pub rest_xp_amount: u32,
    pub signature_xp_amount: u32,
    /// `ExpReason`, 32 bits.
    pub reason: u32,
    pub unit_target: u32,
}

/// The active innate ability.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerStanceChanged)]
pub struct ServerStanceChanged {
    #[field(bits = 2)]
    pub innate_index: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerPhaseVisibilityWorldLocation)]
pub struct ServerPhaseVisibilityWorldLocation {
    pub phases_that_perceive_me: u32,
    pub phases_i_perceive: u32,
}

/// The player's guilds. NexusForever writes the guild count, the nameplate guild's index, then the guilds and two
/// lists without counts; StarCore sends no guild.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildInit)]
pub struct ServerGuildInit {
    pub guilds: NoEntries,
    pub show_nameplate_index: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMatchingQueueStatus)]
pub struct ServerMatchingQueueStatus {
    /// `MatchingQueueStatus`.
    #[field(bits = 4)]
    pub status: u8,
    #[field(bits = 5)]
    pub joined_match_type: u8,
    #[field(bits = 5)]
    pub ready_match_type: u8,
    /// 16 flags, least significant bit first.
    pub queues_joined: [u8; 2],
}

/// Sent by the client once it has what it needs to leave the loading screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientEnteredWorld)]
pub struct ClientEnteredWorld {
    #[field(bits = 15)]
    pub world_zone_id: u16,
}

/// Removes the loading screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerPlayerEnteredWorld)]
pub struct ServerPlayerEnteredWorld;

// ---------------------------------------------------------------- leaving

/// Starts (or, with `initiated` false, cancels) the logout timer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientLogoutRequest)]
pub struct ClientLogoutRequest {
    pub initiated: bool,
}

/// Sent when the logout timer ends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientLogoutConfirm)]
pub struct ClientLogoutConfirm;

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerLogoutUpdate)]
pub struct ServerLogoutUpdate {
    /// Milliseconds.
    pub time_till_logout: u32,
    pub cancel_camp: bool,
    pub signature_bonus_xp: u32,
    pub signature_bonus_elder_points: u32,
    pub signature_bonus_currencies: [u64; 15],
    pub signature_bonus_account_currencies: [u64; 19],
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerLogout)]
pub struct ServerLogout {
    pub requested: bool,
    /// `LogoutReason`.
    #[field(bits = 5)]
    pub reason: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_map_sizes() {
        assert_eq!(ZoneMapBits::new(16), ZoneMapBits { size: 16, bytes: vec![0; 2] });
        // 10 hexes: 18 bits, 3 bytes, but "2" announced.
        let bits = ZoneMapBits::new(10);
        assert_eq!((bits.size, bits.bytes.len()), (18, 3));
        let mut w = BitWriter::default();
        bits.write_field(&mut w, None);
        assert_eq!(w.finish(), [2, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn fixed_lists_are_padded() {
        let mut w = BitWriter::default();
        Fixed::<u16, 3>(vec![7]).write_field(&mut w, None);
        let bytes = w.finish();
        assert_eq!(bytes, [7, 0, 0, 0, 0, 0]);
        let read = Fixed::<u16, 3>::read_field(&mut BitReader::new(&bytes), None).unwrap();
        assert_eq!(read.0, [7, 0, 0]);
    }
}
