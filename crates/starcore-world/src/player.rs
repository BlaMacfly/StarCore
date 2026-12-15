//! A character entering the game: what NexusForever's `Player` builds from the character database and the game
//! tables when it is created (`Player.Initialise` and its managers), and the messages `Player.OnAddToMap` sends.
//!
//! Not loaded yet, and sent empty as for a new character: titles, costumes, quests, achievements, mail, datacubes,
//! explored zone maps, reputations, pets, amps, cooldowns, guilds, character entitlements and the supply satchel.
//! StarCore writes none of these, so nothing is lost when a character played with NexusForever enters the game with
//! StarCore. The items are in an [`Inventory`]; equipped ones add their properties (`Player.AddItemProperty`) and looks.

use crate::account::WorldAccount;
use crate::character_create::Ids;
use crate::game_data::GameData;
use crate::guilds::GuildLook;
use crate::inventory::{Inventory, network_item};
use crate::items::item_properties;
use crate::net_dictionary::NetDictionary;
use crate::quest::QuestLog;
use chrono::{DateTime, Utc};
use starcore_database::{BaseProperty, CharacterDetails};
use starcore_protocol::ServerMessage;
use starcore_protocol::message::inner_packet;
use starcore_protocol::messages::entity::{
    EntityModel, PlayerEntityModel, PropertyValue, ServerEntityCreate, ServerMovementControl, StatData, StatValue,
};
use starcore_protocol::messages::player::{
    AbilitySpell, ActionSetAction, Fixed, InventoryItem, Item, ItemLocation, PlayerFaction, RewardModifier,
    RewardProperty, ServerAbilityBook, ServerAbilityPoints, ServerAccountCurrencyGrant, ServerAchievementInit,
    ServerActionSet, ServerAmpList, ServerChangeWorld, ServerCharacterFlagsUpdated, ServerCooldownList,
    ServerCostumeItemList, ServerCostumeList, ServerDatacubeUpdateList, ServerHousingBasics, ServerHousingNeighbours,
    ServerInstanceSettings, ServerItemAdd, ServerMatchingQueueStatus, ServerPathInitialise, ServerPetCustomisationList,
    ServerPhaseVisibilityWorldLocation, ServerPlayerCreate, ServerPremiumRewards, ServerResurrectionState,
    ServerStanceChanged, ServerTimeOfDay, ServerTitles,
};
use starcore_protocol::messages::vendor::{BuybackItem, ServerBuybackItems};
use starcore_protocol::messages::world::{AccountCurrency, ItemVisual};
use std::collections::HashMap;

use crate::currency::Wallet;

/// `InventoryLocation.Ability`: the spells of the ability book, as items the client keeps (never saved).
pub const LOCATION_ABILITY: u16 = 4;
/// `Inventory.IsVisualItemSlot`: the equipped slots that show (chest, legs, head, shoulder, feet, hands and primary
/// weapon).
pub(crate) const VISUAL_BAG_INDEXES: [u32; 7] = [0, 1, 2, 3, 4, 5, 16];
/// NexusForever's (and retail's) location of an empty action bar slot.
const LOCATION_EMPTY_ACTION: u16 = 300;
/// `ItemUpdateReason.NoReason`.
const ITEM_NO_REASON: u8 = 0x31;
/// `ShortcutType.SpellbookItem`.
pub const SHORTCUT_SPELLBOOK_ITEM: u8 = 4;
/// `LimitedActionSetResult.Ok`.
const ACTION_SET_OK: u8 = 1;
/// `ActionSet.MaxActionSets`, `MaxActionCount` and `MaxTierPoints`.
pub const ACTION_SETS: u8 = 4;
const ACTIONS: u16 = 48;
const MAX_TIER_POINTS: u32 = 42;
/// `Spell4SpellTypes` of class abilities: known in each of the four action sets.
const SPELL_TYPE_CLASS_ABILITY: u32 = 5;
/// `UnitPropertyFlags.Static`.
const UNIT_PROPERTY_STATIC: u32 = 0x01;
/// `Property.MoveSpeedMultiplier`: `CreatureLevel` has 100 columns, so properties from here on use the last row,
/// at `property - 100`.
const PROPERTY_MOVE_SPEED_MULTIPLIER: u32 = 100;
pub(crate) const PROPERTY_BASE_HEALTH: u8 = 7;
pub(crate) const PROPERTY_SHIELD_CAPACITY_MAX: u8 = 41;
/// `AccountCurrencyType.PromotionToken`: NexusForever does not load it.
const CURRENCY_PROMOTION_TOKEN: u8 = 13;
/// `MatchType.None`.
const MATCH_TYPE_NONE: u8 = 16;
/// Length of an in-game day when the configuration gives none (live servers: 3.5 hours).
pub const DEFAULT_DAY_LENGTH: u32 = 12_600;

/// `Stat` values.
pub mod stat {
    pub const HEALTH: u8 = 0;
    pub const RESOURCE0: u8 = 2;
    pub const DASH: u8 = 9;
    pub const LEVEL: u8 = 10;
    pub const SHEATHED: u8 = 15;
    pub const SHIELD: u8 = 20;
}

/// The values of NexusForever's `Property` enum, in order: every property a unit has.
pub fn all_properties() -> impl Iterator<Item = u32> {
    (0..=30)
        .chain(32..=64)
        .chain(100..=112)
        .chain([114, 117, 118])
        .chain(122..=127)
        .chain(129..=173)
        .chain(175..=191)
        .chain([195, 196])
}

/// `StatType` of a stat, from the attributes of NexusForever's `Stat` enum: 0 integer, 1 float, 2 data.
pub(crate) fn stat_type(stat: u8) -> Option<u8> {
    match stat {
        0 | 10 | 11 | 13 | 14 | 15 | 17 | 20 | 21 | 22 | 26 => Some(0),
        1..=9 | 19 | 23..=25 => Some(1),
        12 => Some(2),
        _ => None,
    }
}

/// A stat as `StatValue` keeps it: the type decides how the value is sent.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stat {
    stat: u8,
    kind: u8,
    value: f32,
}

impl Stat {
    fn build(&self) -> StatValue {
        let value = match self.kind {
            0 => StatData::Integer(self.value as u32),
            1 => StatData::Float(self.value),
            // `character_stats.data` is not read: it is 0 for every stat StarCore and NexusForever write.
            _ => StatData::Data(self.value as u32, 0),
        };
        StatValue { stat: self.stat, value }
    }
}

/// A character as it enters the game.
#[derive(Debug, Clone)]
pub struct PlayerState {
    pub details: CharacterDetails,
    /// The `Level` stat (the `level` column when there is none).
    pub level: u32,
    stats: Vec<Stat>,
    /// Every property's base value and value (base plus what the equipped items add).
    pub properties: Vec<PropertyValue>,
    /// The looks of the equipped items and of the appearance, by `ItemSlot` (NexusForever's `itemVisuals`).
    pub visuals: NetDictionary<u8, ItemVisual>,
    pub inventory: Inventory,
    /// `Player.itemProperties`: what equipped items add to a property, by the `ItemSlot` they are equipped as (an item
    /// takes the place of another of the same slot).
    item_properties: HashMap<u8, NetDictionary<u32, f32>>,
    /// Known spells as (`Spell4Base` id, tier): the saved ones, then those of the class and level
    /// (`SpellManager.GrantSpells`, which NexusForever also runs at each login).
    pub spells: Vec<(u32, u8)>,
    /// The ability book as items, one per spell, with new item ids (NexusForever's `Inventory.SpellCreate`).
    pub ability_items: Vec<Item>,
    /// `XpManager.TotalXp`.
    pub total_xp: u32,
    /// `XpManager.RestBonusXp`: none until [`crate::xp::rest_xp_at_login`] sets it.
    pub rest_bonus_xp: u32,
    /// `CurrencyManager`: credits and the other currencies.
    pub wallet: Wallet,
    /// The `property_base` rows of every player and of the class, which set the base properties at each level.
    base_rows: Vec<BaseProperty>,
    /// `QuestManager`.
    pub quests: QuestLog,
    /// What its entity shows of its guilds.
    pub guild: GuildLook,
}

impl PlayerState {
    pub fn new(game: &GameData, base_properties: &[BaseProperty], details: CharacterDetails, ids: &Ids) -> Self {
        let mut stats: Vec<Stat> = details
            .character
            .stats
            .iter()
            .filter_map(|&(stat, value)| Some(Stat { stat, kind: stat_type(stat)?, value }))
            .collect();
        // `Player.Initialise`: weapons sheathed, dash and endurance full.
        set_stat(&mut stats, stat::SHEATHED, 0, 1.0);
        set_stat(&mut stats, stat::DASH, 1, 200.0);
        set_stat(&mut stats, stat::RESOURCE0, 1, 500.0);

        let level =
            stats.iter().find(|s| s.stat == stat::LEVEL).map_or(u32::from(details.level), |s| s.value as u32).max(1);
        let class = u32::from(details.character.class);
        // `Player.SetBaseCharacterProperties`: the rows for every player, then those of the class.
        let base_rows: Vec<BaseProperty> = base_properties
            .iter()
            .filter(|p| p.kind == 0)
            .chain(base_properties.iter().filter(|p| p.kind == 1 && p.subtype == class))
            .copied()
            .collect();
        let properties = level_properties(game, level, &base_rows);
        let inventory = Inventory::load(game, &details.character.items);

        let spells = known_spells(game, &details, level);
        let ability_items = spells
            .iter()
            .enumerate()
            .map(|(slot, &(spell, _))| Item {
                guid: ids.next_item(),
                item2_id: spell,
                location: ItemLocation { location: LOCATION_ABILITY, bag_index: slot as u32 },
                stack_count: 1,
                ..Default::default()
            })
            .collect();
        let total_xp = details.character.total_xp;
        let wallet = Wallet::new(&details.currencies);
        let quests = QuestLog::load(&game.quests, &details.quests, std::time::Instant::now());
        let mut player = Self {
            details,
            level,
            stats,
            properties,
            visuals: NetDictionary::new(),
            inventory,
            item_properties: HashMap::new(),
            spells,
            ability_items,
            total_xp,
            rest_bonus_xp: 0,
            wallet,
            base_rows,
            quests,
            guild: GuildLook::default(),
        };
        // `Inventory`'s constructor: the equipped items, by id, add their properties and looks.
        let equipped: Vec<(u32, u32)> =
            player.inventory.equipped_by_id().iter().map(|item| (item.bag_index, item.item_id)).collect();
        for (bag_index, item_id) in equipped {
            player.equip_properties(game, item_id);
            player.show_item(game, bag_index, item_id);
        }
        // `AppearanceManager`: the appearance of the character screen takes over a slot both have.
        for &(slot, display_id) in &player.details.character.appearance.clone() {
            player.visuals.insert(slot, ItemVisual { slot, display_id, ..Default::default() });
        }
        // `DependantStatBalance`: health and shield no higher than their maximum.
        for (stat_id, max) in [(stat::HEALTH, PROPERTY_BASE_HEALTH), (stat::SHIELD, PROPERTY_SHIELD_CAPACITY_MAX)] {
            if let (Some(max), Some(stat)) = (player.property(max), player.stats.iter_mut().find(|s| s.stat == stat_id))
                && max < stat.value
            {
                stat.value = max.trunc();
            }
        }
        player
    }

    /// A property's current value.
    pub fn property(&self, property: u8) -> Option<f32> {
        self.properties.iter().find(|p| p.property == property).map(|p| p.value)
    }

    /// A stat's value.
    pub fn stat(&self, stat: u8) -> Option<f32> {
        self.stats.iter().find(|s| s.stat == stat).map(|s| s.value)
    }

    pub(crate) fn set_stat_value(&mut self, stat: u8, value: f32) {
        if let Some(existing) = self.stats.iter_mut().find(|s| s.stat == stat) {
            existing.value = value;
        }
    }

    /// Health and shield as the world has them now: combat changes them there.
    pub fn set_vitals(&mut self, (health, shield): (u32, u32)) {
        self.set_stat_value(stat::HEALTH, health as f32);
        self.set_stat_value(stat::SHIELD, shield as f32);
    }

    /// `Player.Level`'s setter: the `Level` stat, then every property of the new level
    /// (`CalculateDefaultProperties` and `SetBaseCharacterProperties`), with what the equipped items add.
    pub(crate) fn change_level(&mut self, game: &GameData, level: u32) {
        self.level = level;
        set_stat(&mut self.stats, stat::LEVEL, 0, level as f32);
        self.properties = level_properties(game, level, &self.base_rows);
        let added: Vec<u8> = self.item_properties.keys().copied().collect();
        for property in added {
            self.recalculate(game, property);
        }
    }

    /// `WorldEntity.CalculateProperty`: the base value plus what the equipped items add (a property no item had
    /// before is created at its default, as `GetProperty` does). Returns the new value.
    pub(crate) fn recalculate(&mut self, game: &GameData, property: u8) -> f32 {
        let index = match self.properties.iter().position(|p| p.property == property) {
            Some(index) => index,
            None => {
                let value = default_property(game, u32::from(property), self.level);
                self.properties.push(PropertyValue { property, base_value: value, value });
                self.properties.len() - 1
            }
        };
        let mut value = self.properties[index].base_value;
        if let Some(by_slot) = self.item_properties.get(&property) {
            for added in by_slot.values() {
                value += added;
            }
        }
        self.properties[index].value = value;
        value
    }

    /// `Inventory.ApplyProperties`: an equipped item's properties, recalculated one by one. Returns them in order.
    pub(crate) fn equip_properties(&mut self, game: &GameData, item_id: u32) -> Vec<(u8, f32)> {
        let Some(slot) = game.items.get(&item_id).and_then(|item| game.slot_entry(item)) else { return Vec::new() };
        item_properties(game, item_id)
            .into_iter()
            .map(|(property, value)| {
                self.item_properties.entry(property).or_default().insert(slot, value);
                (property, self.recalculate(game, property))
            })
            .collect()
    }

    /// `Inventory.RemoveProperties`: what the item's slot added goes. Returns the properties recalculated, in order.
    pub(crate) fn unequip_properties(&mut self, game: &GameData, item_id: u32) -> Vec<(u8, f32)> {
        let Some(slot) = game.items.get(&item_id).and_then(|item| game.slot_entry(item)) else { return Vec::new() };
        item_properties(game, item_id)
            .into_iter()
            .map(|(property, _)| {
                if let Some(by_slot) = self.item_properties.get_mut(&property) {
                    by_slot.remove(&slot);
                }
                (property, self.recalculate(game, property))
            })
            .collect()
    }

    /// `Player.AddVisual` for an item in a visible equipped slot. Returns whether the looks changed.
    pub(crate) fn show_item(&mut self, game: &GameData, bag_index: u32, item_id: u32) -> bool {
        if !VISUAL_BAG_INDEXES.contains(&bag_index) {
            return false;
        }
        // NexusForever throws for an item without a look; StarCore leaves the slot as it is.
        let (Some(slot), Some(display_id)) = (game.item_slot(item_id), game.item_display_id(item_id)) else {
            return false;
        };
        let slot = slot as u8;
        self.visuals.insert(slot, ItemVisual { slot, display_id, ..Default::default() });
        true
    }

    /// `Player.RemoveVisual` for an item leaving a visible equipped slot. Returns whether the looks changed.
    pub(crate) fn hide_item(&mut self, game: &GameData, bag_index: u32, item_id: u32) -> bool {
        if !VISUAL_BAG_INDEXES.contains(&bag_index) {
            return false;
        }
        let Some(slot) = game.item_slot(item_id) else { return false };
        self.visuals.remove(&(slot as u8));
        true
    }

    pub fn character_id(&self) -> u64 {
        self.details.character.id
    }

    pub fn name(&self) -> &str {
        &self.details.character.name
    }

    /// The player as other clients (and its own) create it, without its movement commands and time.
    pub fn entity(&self, guid: u32, realm_id: u16) -> ServerEntityCreate {
        let character = &self.details.character;
        ServerEntityCreate {
            guid,
            model: EntityModel::Player(PlayerEntityModel {
                id: character.id,
                realm_id,
                name: character.name.clone(),
                race: character.race,
                class: character.class,
                sex: character.sex,
                bones: character.bones.clone(),
                title: self.details.title,
                guild_name: self.guild.name.clone(),
                guild_type: self.guild.guild_type,
                guild_ids: self.guild.guild_ids.clone(),
                ..Default::default()
            }),
            stats: self.stats.iter().map(Stat::build).collect(),
            properties: self.properties.clone(),
            visible_items: self.visuals.values().cloned().collect(),
            faction1: character.faction_id,
            faction2: character.faction_id,
            ..Default::default()
        }
    }

    /// Ability points left in an action set: 42 less the cost of the tiers its spells are raised to.
    fn tier_points(&self, spec: u8) -> u32 {
        let spent: u32 = self
            .details
            .character
            .shortcuts
            .iter()
            .filter(|s| s.spec_index == spec && s.shortcut_type == SHORTCUT_SPELLBOOK_ITEM)
            .map(|s| tier_cost(s.tier))
            .sum();
        MAX_TIER_POINTS.saturating_sub(spent)
    }
}

/// `StatValue` update or insertion, as `UnitEntity.SetStat`.
fn set_stat(stats: &mut Vec<Stat>, stat: u8, kind: u8, value: f32) {
    match stats.iter_mut().find(|s| s.stat == stat) {
        Some(existing) => existing.value = value,
        None => stats.push(Stat { stat, kind, value }),
    }
}

fn set_base_property(properties: &mut Vec<PropertyValue>, property: u8, value: f32) {
    match properties.iter_mut().find(|p| p.property == property) {
        Some(existing) => (existing.base_value, existing.value) = (value, value),
        None => properties.push(PropertyValue { property, base_value: value, value }),
    }
}

/// `WorldEntity.CalculateDefaultProperty` for a player: the `UnitProperty2` default for static properties, else the
/// value of the `CreatureLevel` row of the level.
pub fn default_property(game: &GameData, property: u32, level: u32) -> f32 {
    let Some(entry) = game.unit_properties.get(&property) else { return 0.0 };
    if entry.flags & UNIT_PROPERTY_STATIC != 0 {
        return entry.default_value;
    }
    let (level, column) = if property >= PROPERTY_MOVE_SPEED_MULTIPLIER {
        (game.creature_level_count, property - PROPERTY_MOVE_SPEED_MULTIPLIER)
    } else {
        (level, property)
    };
    game.creature_levels
        .get(&level)
        .and_then(|values| values.get(column as usize))
        .copied()
        .unwrap_or(entry.default_value)
}

fn default_properties(game: &GameData, level: u32) -> Vec<PropertyValue> {
    all_properties()
        .map(|property| {
            let value = default_property(game, property, level);
            PropertyValue { property: property as u8, base_value: value, value }
        })
        .collect()
}

/// A player's base properties at a level: the defaults, then the `property_base` rows.
fn level_properties(game: &GameData, level: u32, rows: &[BaseProperty]) -> Vec<PropertyValue> {
    let mut properties = default_properties(game, level);
    for row in rows {
        let value = if row.mod_type == 3 { row.value * level as f32 } else { row.value };
        set_base_property(&mut properties, row.property as u8, value);
    }
    properties
}

/// The saved spells, then `SpellManager.GrantSpells`.
fn known_spells(game: &GameData, details: &CharacterDetails, level: u32) -> Vec<(u32, u8)> {
    let mut spells = details.character.spells.clone();
    grant_spells(game, u32::from(details.character.class), level, &mut spells);
    spells
}

/// `SpellManager.GrantSpells`: the class's spells up to the level (those with a prerequisite left out), then its
/// innate abilities and attacks, each at tier 1 unless already known. Returns how many were added.
pub(crate) fn grant_spells(game: &GameData, class: u32, level: u32, spells: &mut Vec<(u32, u8)>) -> usize {
    let before = spells.len();
    let mut grant = |spell4_id: u32| {
        if let Some(&base) = game.spell_bases.get(&spell4_id)
            && !spells.iter().any(|&(known, _)| known == base)
        {
            spells.push((base, 1));
        }
    };
    let mut levels: Vec<_> =
        game.spell_levels.iter().filter(|s| s.class_id == class && s.character_level <= level).collect();
    levels.sort_by_key(|s| s.character_level);
    for entry in levels.into_iter().filter(|s| s.prerequisite_id == 0) {
        grant(entry.spell4_id);
    }
    for &spell in game.classes.get(&class).map(|c| c.spells.as_slice()).unwrap_or_default() {
        grant(spell);
    }
    spells.len() - before
}

/// `ActionSet.CalculateTierCost`: tiers 5 and 9 cost 5 points, the others 1 (tier 1 is free).
fn tier_cost(tier: u8) -> u32 {
    (2..=tier).map(|t| if t == 5 || t == 9 { 5 } else { 1 }).sum()
}

/// The time of day the client shows: the same for everyone, from the Unix time (`Player.SendInGameTime`).
pub fn time_of_day(now: DateTime<Utc>, day_length: u32) -> ServerTimeOfDay {
    let day_length = if day_length == 0 { DEFAULT_DAY_LENGTH } else { day_length };
    let seconds = now.timestamp() as f64 + f64::from(now.timestamp_subsec_millis()) / 1000.0;
    let fraction = (seconds / f64::from(day_length)) % 1.0;
    ServerTimeOfDay { time_of_day: (fraction * 86_400.0) as u32, season: 0, length_of_day: day_length }
}

/// Encodes a message as the inner packet a connection encrypts.
pub fn packet<M: ServerMessage>(message: &M) -> Vec<u8> {
    inner_packet(message)
}

/// What the session sends to enter the world, around the entities it sees (`Player.OnAddToMap`).
#[derive(Debug, Clone)]
pub struct EntryMessages {
    /// `ServerChangeWorld` and `ServerCharacterFlagsUpdated`: before any entity.
    pub before_entities: Vec<Vec<u8>>,
    /// The rest of `OnAddToMap` and `OnLogin`.
    pub after_entities: Vec<Vec<u8>>,
}

/// What a character finds on entering the game that is not kept with it.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// What it can buy back.
    pub buybacks: Vec<BuybackItem>,
    /// Its letters ([`crate::mail::Mailbox::available`]).
    pub mail: Vec<u8>,
}

/// Everything `Player.OnAddToMap` sends, with what NexusForever's managers send for a character without titles or
/// costumes.
pub fn entry_messages(
    player: &PlayerState,
    account: &WorldAccount,
    game: &GameData,
    guid: u32,
    now: DateTime<Utc>,
    day_length: u32,
    Found { buybacks, mail }: Found,
) -> EntryMessages {
    let details = &player.details;
    let character = &details.character;
    let before_entities = vec![
        packet(&ServerChangeWorld {
            world_id: character.world_id,
            position: character.location,
            yaw: details.rotation[0],
            pitch: 0.0,
        }),
        // Must come before the entity: the client's UI reads the holomark flags when it loads.
        packet(&ServerCharacterFlagsUpdated { flags: details.flags }),
    ];

    let mut out = Vec::new();
    out.push(packet(&time_of_day(now, day_length)));
    // `PathManager.SendPathLogPacket`.
    let mut path_progress = [0u32; 4];
    for &(path, xp) in &details.path_xp {
        if let Some(progress) = path_progress.get_mut(usize::from(path)) {
            *progress = xp;
        }
    }
    let unlocked_mask = character.paths.iter().filter(|(_, unlocked)| *unlocked).fold(0u8, |m, &(p, _)| m | 1 << p);
    let activated = details.path_activated.map_or(now, |t| t.and_utc());
    out.push(packet(&ServerPathInitialise {
        active_path: character.active_path,
        path_progress,
        unlocked_mask,
        time_since_last_activate_in_days: -((now - activated).as_seconds_f64() / 86_400.0) as f32,
    }));
    // `BuybackManager.SendBuybackItems`: what the character sold since the server started, if any.
    if !buybacks.is_empty() {
        out.push(packet(&ServerBuybackItems { buyback_items: buybacks }));
    }
    // No residence: public privacy.
    out.push(packet(&ServerHousingBasics::default()));
    out.push(packet(&ServerHousingNeighbours::default()));
    out.push(packet(&ServerInstanceSettings { client_entity_send_update_interval: 125, ..Default::default() }));
    out.push(packet(&ServerMovementControl { ticket: 1, immediate: true, unit_id: guid }));
    out.push(packet(&ServerCostumeList::default()));
    out.push(packet(&ServerCostumeItemList::default()));

    let money = player.wallet.money();
    let inventory = player
        .inventory
        .items()
        .map(|item| InventoryItem { item: network_item(item), reason: ITEM_NO_REASON })
        .collect();
    out.push(packet(&ServerPlayerCreate {
        inventory,
        money,
        xp: player.total_xp,
        rest_bonus_xp: player.rest_bonus_xp,
        item_proficiencies: game.classes.get(&u32::from(character.class)).map_or(0, |c| c.starting_item_proficiencies),
        spec_index: details.active_spec,
        faction: PlayerFaction { faction_id: character.faction_id, reputations: Vec::new() },
        // NexusForever casts the signed column to `uint`.
        input_key_set: i32::from(details.input_key_set) as u32,
        active_costume_index: if details.active_costume_index < 0 { -1 } else { details.active_costume_index.into() },
        tradeskill_materials: Fixed(vec![0; 512]),
        ..Default::default()
    }));
    out.push(packet(&ServerTitles::default()));

    // `SpellManager.SendInitialPackets`.
    for item in &player.ability_items {
        out.push(packet(&ServerItemAdd { item: InventoryItem { item: item.clone(), reason: ITEM_NO_REASON } }));
    }
    let mut book = ServerAbilityBook::default();
    for &(spell, tier) in &player.spells {
        let Some(&spell_type) = game.spell_types.get(&spell) else { continue };
        for spec in 0..ACTION_SETS {
            let shortcut = character
                .shortcuts
                .iter()
                .find(|s| s.spec_index == spec && s.shortcut_type == SHORTCUT_SPELLBOOK_ITEM && s.object_id == spell);
            book.spells.push(AbilitySpell {
                spell4_base_id: spell,
                tier_index_achieved: shortcut.map_or(tier, |s| s.tier),
                spec_index: spec,
            });
            if spell_type != SPELL_TYPE_CLASS_ABILITY {
                break;
            }
        }
    }
    out.push(packet(&book));
    out.push(packet(&ServerAbilityPoints {
        ability_points: player.tier_points(details.active_spec),
        total_ability_points: MAX_TIER_POINTS,
    }));
    for spec in 0..ACTION_SETS {
        let actions = (0..ACTIONS)
            .map(|slot| match character.shortcuts.iter().find(|s| s.spec_index == spec && s.location == slot) {
                Some(s) => ActionSetAction {
                    shortcut_type: s.shortcut_type,
                    location: ItemLocation { location: LOCATION_ABILITY, bag_index: u32::from(s.location) },
                    object_id: s.object_id,
                },
                None => ActionSetAction {
                    shortcut_type: 0,
                    location: ItemLocation { location: LOCATION_EMPTY_ACTION, bag_index: u32::from(slot) },
                    object_id: 0,
                },
            })
            .collect();
        out.push(packet(&ServerActionSet { spec_index: spec, unlocked: 1, result: ACTION_SET_OK, actions }));
    }
    for spec in 0..ACTION_SETS {
        out.push(packet(&ServerAmpList { spec_index: spec, amps: Vec::new() }));
    }
    out.push(packet(&ServerCooldownList::default()));

    out.push(packet(&ServerPetCustomisationList { unlocked_flair: Fixed(vec![0; 64]), ..Default::default() }));
    out.push(packet(&ServerDatacubeUpdateList::default()));
    out.push(mail);
    for &(currency_type, amount) in account.data.currencies.iter().filter(|(c, _)| *c != CURRENCY_PROMOTION_TOKEN) {
        out.push(packet(&ServerAccountCurrencyGrant {
            currency: AccountCurrency { currency_type, amount },
            ..Default::default()
        }));
    }
    out.push(packet(&player.quests.init(now.naive_utc(), std::time::Instant::now())));
    out.push(packet(&ServerAchievementInit::default()));
    let properties = account
        .reward_properties(game)
        .into_iter()
        .flat_map(|property| {
            let (id, value_type) = (property.id, property.value_type);
            property.values.into_iter().map(move |(data, value)| RewardProperty {
                id: id as u8,
                data,
                modifier: match value_type {
                    0 => RewardModifier::AdditiveScalar(value),
                    1 => RewardModifier::Discrete(value as u32),
                    2 => RewardModifier::MultiplicativeScalar(value),
                    _ => RewardModifier::Other,
                },
                owner_multipliers: Vec::new(),
            })
        })
        .collect();
    out.push(packet(&ServerPremiumRewards { properties }));
    out.push(packet(&ServerResurrectionState::default()));
    out.push(packet(&ServerStanceChanged { innate_index: details.innate_index }));
    out.push(packet(&ServerPhaseVisibilityWorldLocation { phases_that_perceive_me: 1, phases_i_perceive: 1 }));

    // `Player.OnLogin` (the message of the day and the guilds come from the session, before this).
    out.push(packet(&ServerMatchingQueueStatus {
        status: 0,
        joined_match_type: MATCH_TYPE_NONE,
        ready_match_type: MATCH_TYPE_NONE,
        queues_joined: [0; 2],
    }));
    EntryMessages { before_entities, after_entities: out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::{ClassEntry, SpellLevel, UnitProperty};
    use starcore_database::{ActionShortcut, NewCharacter};

    #[test]
    fn nexusforever_has_150_properties() {
        let properties: Vec<u32> = all_properties().collect();
        assert_eq!(properties.len(), 150);
        assert!(properties.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn tier_costs() {
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9].map(tier_cost), [0, 0, 1, 2, 3, 8, 9, 10, 11, 16]);
    }

    fn game() -> GameData {
        let mut game = GameData::default();
        game.unit_properties.insert(0, UnitProperty { default_value: 5.0, flags: 0, ..Default::default() });
        game.unit_properties.insert(7, UnitProperty { default_value: 100.0, flags: 0, ..Default::default() });
        game.unit_properties
            .insert(8, UnitProperty { default_value: 3.5, flags: UNIT_PROPERTY_STATIC, ..Default::default() });
        game.unit_properties.insert(100, UnitProperty { default_value: 1.0, flags: 0, ..Default::default() });
        let mut row = |level: u32, value: f32| {
            let mut values = vec![0.0; 100];
            values[0] = value;
            values[7] = value * 10.0;
            game.creature_levels.insert(level, values);
        };
        row(1, 1.0);
        row(2, 2.0);
        row(3, 7.0);
        game.creature_level_count = 3;
        game.classes.insert(1, ClassEntry { starting_item_proficiencies: 0x401, spells: vec![900, 0, 901] });
        game.spell_levels = vec![
            SpellLevel { class_id: 1, character_level: 2, prerequisite_id: 0, spell4_id: 800 },
            SpellLevel { class_id: 1, character_level: 1, prerequisite_id: 0, spell4_id: 801 },
            SpellLevel { class_id: 1, character_level: 1, prerequisite_id: 5, spell4_id: 802 },
            SpellLevel { class_id: 1, character_level: 3, prerequisite_id: 0, spell4_id: 803 },
            SpellLevel { class_id: 2, character_level: 1, prerequisite_id: 0, spell4_id: 804 },
        ];
        for (spell, base) in [(800, 50), (801, 51), (802, 52), (803, 53), (804, 54), (900, 60), (901, 51)] {
            game.spell_bases.insert(spell, base);
        }
        game.spell_types.extend([(50, 5), (51, 1), (60, 2), (70, 5)]);
        game
    }

    fn details() -> CharacterDetails {
        CharacterDetails {
            character: NewCharacter {
                id: 41,
                name: "Étoile Filante".into(),
                class: 1,
                faction_id: 167,
                stats: vec![(stat::HEALTH, 800.0), (stat::LEVEL, 2.0), (12, 3.0), (stat::DASH, 50.0)],
                spells: vec![(70, 2)],
                shortcuts: vec![
                    ActionShortcut { spec_index: 0, location: 3, shortcut_type: 4, object_id: 70, tier: 5 },
                    ActionShortcut { spec_index: 1, location: 0, shortcut_type: 4, object_id: 50, tier: 2 },
                ],
                appearance: vec![(100, 7)],
                ..Default::default()
            },
            active_costume_index: -1,
            ..Default::default()
        }
    }

    #[test]
    fn stats_properties_and_spells_follow_nexusforever() {
        let game = game();
        let base = [
            BaseProperty { kind: 0, subtype: 0, property: 8, mod_type: 0, value: 4.0 },
            BaseProperty { kind: 1, subtype: 1, property: 7, mod_type: 3, value: 30.0 },
            BaseProperty { kind: 1, subtype: 2, property: 8, mod_type: 0, value: 9.0 },
        ];
        let player = PlayerState::new(&game, &base, details(), &Ids::after(0, 99));
        assert_eq!(player.level, 2);
        let property = |id| player.properties.iter().find(|p| p.property == id).copied().unwrap();
        assert_eq!(property(0).value, 2.0, "level 2 row");
        assert_eq!(property(7).value, 60.0, "class base property, scaled by level");
        assert_eq!(property(8).value, 4.0, "base property for every player; the other class's ignored");
        assert_eq!(property(100).value, 7.0, "from 100 on: last row, column - 100");
        assert_eq!(property(1).value, 0.0, "no UnitProperty2 row");

        let entity = player.entity(5, 1);
        assert_eq!(
            entity.stats,
            [
                StatValue { stat: 0, value: StatData::Integer(60) },
                StatValue { stat: 10, value: StatData::Integer(2) },
                StatValue { stat: 12, value: StatData::Data(3, 0) },
                StatValue { stat: 9, value: StatData::Float(200.0) },
                StatValue { stat: 15, value: StatData::Integer(1) },
                StatValue { stat: 2, value: StatData::Float(500.0) },
            ],
            "health brought down to the maximum; sheathed, dash and endurance set"
        );
        assert_eq!(entity.visible_items, [ItemVisual { slot: 100, display_id: 7, ..Default::default() }]);
        assert_eq!(player.spells, [(70, 2), (51, 1), (50, 1), (60, 1)], "saved, then by level, then class spells");
        assert_eq!(
            player.ability_items.iter().map(|i| (i.guid, i.item2_id, i.location.bag_index)).collect::<Vec<_>>(),
            [(100, 70, 0), (101, 51, 1), (102, 50, 2), (103, 60, 3)]
        );
        assert_eq!(player.tier_points(0), 42 - 8);
        assert_eq!(player.tier_points(1), 41);
    }

    #[test]
    fn time_of_day_wraps_with_the_day() {
        let at = |seconds| DateTime::from_timestamp(seconds, 0).unwrap();
        assert_eq!(time_of_day(at(0), 0).time_of_day, 0);
        assert_eq!(time_of_day(at(6300), 0), ServerTimeOfDay { time_of_day: 43_200, season: 0, length_of_day: 12_600 });
        assert_eq!(time_of_day(at(12_600 * 3 + 3150), 12_600).time_of_day, 21_600);
    }
}
