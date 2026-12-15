//! The game tables the world server reads, loaded once at startup from the client's extracted data (`tbl/`).
//!
//! Only the columns StarCore uses are kept. NexusForever loads the same tables through its `GameTableManager`.

use crate::customisation::Customisation;
use crate::loot::Drops;
use crate::names::NameFilter;
use crate::quest_data::QuestData;
use crate::spell_data::SpellData;
use starcore_data::table::Column;
use starcore_data::{DataError, GameTable};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// `SecondaryItemFlags.Bag`, on `Item2Family.flags`.
pub(crate) const FAMILY_BAG: u32 = 0x100;

/// An `Item2` row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ItemEntry {
    pub item2_type_id: u32,
    pub item_display_id: u32,
    pub item_source_id: u32,
    pub power_level: u32,
    pub item2_family_id: u32,
    pub max_stack_count: u32,
    pub item2_category_id: u32,
    pub item_budget_id: u32,
    pub item_stat_id: u32,
    pub item_imbuement_id: u32,
    /// `ItemFlags` of the table (0x200 bought for war coins, 0x4000 deprecated, 0x8000 player versus player).
    pub flags: u32,
    pub support_power_percentage: f32,
    /// `ItemQuality`: 1 inferior, 2 average, 3 good, 4 excellent, 5 superb, 6 legendary, 7 artifact.
    pub quality: u32,
    pub required_level: u32,
    /// How many a purchase from a vendor gives (`buyFromVendorStackCount`).
    pub buy_stack_count: u32,
    /// The price at vendors (`currencyTypeId0`/`1`, `currencyAmount0`/`1`); none: calculated.
    pub buy_price: [(u32, u32); 2],
    /// What vendors pay for it (`currencyTypeId0SellToVendor`…); none: calculated.
    pub sell_price: [(u32, u32); 2],
}

/// An `Item2Category` row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ItemCategory {
    /// `SecondaryItemFlags`.
    pub flags: u32,
    pub armor_modifier: f32,
    pub vendor_multiplier: f32,
}

/// The columns of a price of `Item2`: (currency, amount), twice.
type PriceColumns = [(Column<u32>, Column<u32>); 2];

/// A `CurrencyType` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CurrencyEntry {
    /// The most a character can have (0: no limit).
    pub cap: u64,
    /// Its name in the data (`description`), in English.
    pub description: String,
}

/// The modifiers of an `ItemSlot` row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SlotModifiers {
    pub armor: f32,
    pub item_level: f32,
}

/// A `GameFormula` row: the constants of a formula.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GameFormula {
    pub dataint0: u32,
    pub dataint01: u32,
    pub datafloat0: f32,
    pub datafloat01: f32,
    pub datafloat02: f32,
    pub datafloat03: f32,
}

/// A `CharacterCreation` row: a class, race, sex and faction choice of the creation screen, where it starts and
/// what it wears.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreationEntry {
    pub class_id: u32,
    pub race_id: u32,
    pub sex: u32,
    pub faction_id: u32,
    /// The starting items that are set (`itemId0` to `itemId015`, zeros left out), in order.
    pub item_ids: Vec<u32>,
    /// `CharacterCreationStart`: 3 Nexus, 4 pre-tutorial, 5 level 50 (costs a promotion token), 99 costume only.
    pub start: u32,
    pub xp: u32,
    pub entitlement_id_required: u32,
}

/// An `ItemDisplaySourceEntry` row: the look of a level-scaled item for one item type and level range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplaySource {
    pub item2_type_id: u32,
    pub item_min_level: u32,
    pub item_max_level: u32,
    pub item_display_id: u32,
}

/// A `RewardPropertyPremiumModifier` row: a benefit of an account tier.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PremiumModifier {
    /// `PremiumSystem`: 1 Hybrid (the one in use), 2 VIP (unfinished, unused).
    pub premium_system: u32,
    /// `AccountTier`: 0 Basic, 1 Signature.
    pub tier: u32,
    pub reward_property_id: u32,
    pub reward_property_data: u32,
    pub modifier_value_int: u32,
    pub modifier_value_float: f32,
    /// When not 0, the value is the account's amount of this entitlement.
    pub entitlement_id_modifier_count: u32,
    /// 1: also applies to the higher tiers ("fall through").
    pub flags: u32,
}

/// A `Class` row, for what NexusForever's `Player.GetItemProficiencies` and `SpellManager.GrantSpells` read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassEntry {
    pub starting_item_proficiencies: u32,
    /// The `Spell4` ids every character of the class knows: innate active and passive abilities, primary and
    /// unarmed attacks, in that order (zeros left in, as in the table).
    pub spells: Vec<u32>,
}

/// A `SpellLevel` row: a spell a class learns at a level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpellLevel {
    pub class_id: u32,
    pub character_level: u32,
    pub prerequisite_id: u32,
    pub spell4_id: u32,
}

/// A `UnitProperty2` row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UnitProperty {
    pub default_value: f32,
    /// `UnitPropertyFlags`: 0x01 static (the default value at every level), 0x04 given by item budgets.
    pub flags: u32,
    /// What one point of an item's budget is worth.
    pub value_per_point: f32,
}

/// How strong a creature is meant to be (`Creature2Difficulty`): its rank, from -3 (the weakest) to 2, and the size
/// of the group it is meant for (0 for one player).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CreatureRank {
    pub rank: i32,
    pub group: u32,
}

/// The rows of `Creature2ArcheType`, `Creature2Difficulty` and `Creature2Tier` a `Creature2` row points to: their
/// `unitPropertyMultiplier`s scale a creature's properties.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CreatureEntry {
    pub archetype: u32,
    pub difficulty: u32,
    pub tier: u32,
}

#[derive(Debug, Clone, Default)]
pub struct GameData {
    /// `Item2` by id.
    pub items: HashMap<u32, ItemEntry>,
    /// `Item2Type.itemSlotId` by type id.
    pub item_slots: HashMap<u32, u32>,
    /// `ItemDisplaySourceEntry` rows by `itemSourceId`, in file order.
    pub display_sources: HashMap<u32, Vec<DisplaySource>>,
    /// `RewardProperty.rewardModifierValueTypeEnum` by id (0 additive scalar, 1 discrete, 2 multiplicative scalar).
    pub reward_value_types: HashMap<u32, u32>,
    /// `RewardPropertyPremiumModifier`, in file order.
    pub premium_modifiers: Vec<PremiumModifier>,
    /// `Entitlement.flags` by id (1 per character, 2 disabled).
    pub entitlement_flags: HashMap<u32, u32>,
    /// `Item2Family.flags` by id.
    pub item_family_flags: HashMap<u32, u32>,
    /// `ItemSlot.equippedSlotFlags` by id: bit n set when the slot can be equipped in equipped bag index n.
    pub equipped_slot_flags: HashMap<u32, u32>,
    /// `ItemSlot.armorModifier` and `itemLevelModifier` by id.
    pub slot_modifiers: HashMap<u32, SlotModifiers>,
    /// `Item2Type.flags` (`SecondaryItemFlags`) by id.
    pub item_type_flags: HashMap<u32, u32>,
    /// `Item2Category` by id.
    pub item_categories: HashMap<u32, ItemCategory>,
    /// `Item2Family.vendorMultiplier` by id.
    pub item_family_vendor_multipliers: HashMap<u32, f32>,
    /// `Item2Type.vendorMultiplier` by id.
    pub item_type_vendor_multipliers: HashMap<u32, f32>,
    /// `CurrencyType` by id.
    pub currencies: HashMap<u32, CurrencyEntry>,
    /// The equipment creatures drop when the world database gives them no loot (StarCore's own loot, see
    /// [`crate::loot`]).
    pub drops: Drops,
    /// `ItemBudget.budget00` to `04` by id.
    pub item_budgets: HashMap<u32, [f32; 5]>,
    /// `ItemStat` by id: (`itemStatTypeEnum`, `itemStatData`) of its five columns.
    pub item_stats: HashMap<u32, [(u32, u32); 5]>,
    /// `GameFormula` by id.
    pub game_formulas: HashMap<u32, GameFormula>,
    /// `CharacterCreation` by id.
    pub creation: HashMap<u32, CreationEntry>,
    /// `XpPerLevel` as (level, minXpForLevel), in file order.
    pub xp_per_level: Vec<(u32, u32)>,
    /// `XpPerLevel.baseQuestXpPerLevel` by level.
    pub base_quest_xp: HashMap<u32, u32>,
    /// `LevelDifferentialAttribute` as (levelDifferentialValue, questXpMultiplier), by difference.
    pub level_differentials: Vec<(i32, f32)>,
    /// The spells a class knows at level 1, as `Spell4Base` ids in `SpellLevel` order (spells missing from
    /// `Spell4` left out, as NexusForever does).
    pub level_one_spells: HashMap<u32, Vec<u32>>,
    /// `Class` by id.
    pub classes: HashMap<u32, ClassEntry>,
    /// `SpellLevel`, in file order.
    pub spell_levels: Vec<SpellLevel>,
    /// `Spell4.spell4BaseIdBaseSpell` by `Spell4` id, for the spells of `classes` and `spell_levels`.
    pub spell_bases: HashMap<u32, u32>,
    /// `Spell4Base.spell4SpellTypesIdSpellType` by id.
    pub spell_types: HashMap<u32, u32>,
    /// `UnitProperty2` by id.
    pub unit_properties: HashMap<u32, UnitProperty>,
    /// `CreatureLevel.unitPropertyValue00` to `99` by level (row id).
    pub creature_levels: HashMap<u32, Vec<f32>>,
    /// The number of `CreatureLevel` rows.
    pub creature_level_count: u32,
    /// `World.assetPath` by id.
    pub world_assets: HashMap<u32, String>,
    /// `WorldZone` ids.
    pub world_zones: HashSet<u32>,
    /// `WorldZone.parentZoneId` by id (0: a main zone, such as Algoroc or Thayd).
    pub zone_parents: HashMap<u32, u32>,
    /// `Creature2` by id.
    pub creatures: HashMap<u32, CreatureEntry>,
    /// `Creature2ArcheType.unitPropertyMultiplier000` to `199` by id.
    pub creature_archetypes: HashMap<u32, Vec<f32>>,
    /// `Creature2Difficulty.unitPropertyMultiplier000` to `199` by id.
    pub creature_difficulties: HashMap<u32, Vec<f32>>,
    /// `Creature2Difficulty` rank and group size by id.
    pub creature_ranks: HashMap<u32, CreatureRank>,
    /// `Creature2Tier.unitPropertyMultiplier000` to `199` by id.
    pub creature_tiers: HashMap<u32, Vec<f32>>,
    /// `Emotes` by id: the `StandState` the emote puts its performer in, when it changes it (`ChangesStandState`).
    pub emote_stand_states: HashMap<u32, Option<u32>>,
    /// `ChatChannel.flags` by `ChatChannelType` (`ChatChannelEntryFlags`: 0x10 chat bubble, 0x80 kept by the server).
    pub chat_channel_flags: HashMap<u32, u32>,
    /// `GuildStandardPart` by id: its `GuildStandardPartType` (3 background, 4 foreground, 5 scan lines) and the
    /// item display its holomark shows (`itemDisplayIdStandard`).
    pub guild_standard_parts: HashMap<u32, (u32, u32)>,
    /// `DyeColorRamp` ids.
    pub dye_color_ramps: HashSet<u32>,
    pub customisation: Customisation,
    pub names: NameFilter,
    pub spells: SpellData,
    pub quests: QuestData,
}

impl GameData {
    /// The main zone a zone belongs to (Algoroc, Thayd, Célestion...): its farthest ancestor in `WorldZone`. The
    /// climb stops at a zone without a parent, or whose parent the table lacks (a few zones name one). A zone the
    /// table does not know is its own main zone.
    pub fn main_zone(&self, zone: u32) -> u32 {
        let mut zone = zone;
        // `WorldZone` nests 7 deep at most; the bound only guards against a cycle.
        for _ in 0..32 {
            match self.zone_parents.get(&zone) {
                Some(&parent) if self.zone_parents.contains_key(&parent) => zone = parent,
                _ => break,
            }
        }
        zone
    }

    /// Loads the tables from `tbl_dir` (StarHome: `Server/Data/tbl`).
    pub fn load(tbl_dir: &Path) -> Result<Self, DataError> {
        let open = |name: &str| GameTable::open(&tbl_dir.join(format!("{name}.tbl")));
        let mut data = Self::default();

        let table = open("Item2")?;
        let (type_id, display_id) = (table.column("item2TypeId")?, table.column("itemDisplayId")?);
        let (source_id, power_level) = (table.column("itemSourceId")?, table.column("powerLevel")?);
        let (family_id, max_stack) = (table.column("item2FamilyId")?, table.column("maxStackCount")?);
        let (category_id, budget_id) = (table.column("item2CategoryId")?, table.column("itemBudgetId")?);
        let (stat_id, imbuement_id) = (table.column("itemStatId")?, table.column("itemImbuementId")?);
        let (flags, support) = (table.column("flags")?, table.column("supportPowerPercentage")?);
        let (quality, required_level) = (table.column("itemQualityId")?, table.column("requiredLevel")?);
        let buy_stack = table.column("buyFromVendorStackCount")?;
        let price = |prefix: &str, suffix: &str| -> Result<PriceColumns, DataError> {
            Ok([
                (
                    table.column(&format!("{prefix}TypeId0{suffix}"))?,
                    table.column(&format!("{prefix}Amount0{suffix}"))?,
                ),
                (
                    table.column(&format!("{prefix}TypeId1{suffix}"))?,
                    table.column(&format!("{prefix}Amount1{suffix}"))?,
                ),
            ])
        };
        let (buy_price, sell_price) = (price("currency", "")?, price("currency", "SellToVendor")?);
        // What makes an item one a creature may drop, as far as its own row tells (see `Drops`).
        let requirements = ["classRequired", "raceRequired", "faction2IdRequired", "prerequisiteId"]
            .map(|name| table.column::<u32>(name))
            .into_iter()
            .chain(["quest2IdActivation", "quest2IdActivationRequired"].map(|name| table.column::<u32>(name)))
            .collect::<Result<Vec<_>, _>>()?;
        let name = table.column::<u32>("localizedTextIdName")?;
        let mut drop_candidates = Vec::new();
        data.items = table
            .rows()
            .map(|row| {
                let read = |columns: &PriceColumns| columns.map(|(c, a)| (row.get(c), row.get(a)));
                let entry = ItemEntry {
                    item2_type_id: row.get(type_id),
                    item_display_id: row.get(display_id),
                    item_source_id: row.get(source_id),
                    power_level: row.get(power_level),
                    item2_family_id: row.get(family_id),
                    max_stack_count: row.get(max_stack),
                    item2_category_id: row.get(category_id),
                    item_budget_id: row.get(budget_id),
                    item_stat_id: row.get(stat_id),
                    item_imbuement_id: row.get(imbuement_id),
                    flags: row.get(flags),
                    support_power_percentage: row.get(support),
                    quality: row.get(quality),
                    required_level: row.get(required_level),
                    buy_stack_count: row.get(buy_stack),
                    buy_price: read(&buy_price),
                    sell_price: read(&sell_price),
                };
                if row.get(name) != 0 && requirements.iter().all(|&c| row.get(c) == 0) {
                    drop_candidates.push(row.id());
                }
                (row.id(), entry)
            })
            .collect();

        let table = open("Item2Type")?;
        let (slot, flags) = (table.column("itemSlotId")?, table.column("flags")?);
        let vendor = table.column("vendorMultiplier")?;
        data.item_slots = table.rows().map(|row| (row.id(), row.get(slot))).collect();
        data.item_type_flags = table.rows().map(|row| (row.id(), row.get(flags))).collect();
        data.item_type_vendor_multipliers = table.rows().map(|row| (row.id(), row.get(vendor))).collect();

        let table = open("Item2Category")?;
        let (flags, armor) = (table.column("flags")?, table.column("armorModifier")?);
        let vendor = table.column("vendorMultiplier")?;
        data.item_categories = table
            .rows()
            .map(|row| {
                let category = ItemCategory {
                    flags: row.get(flags),
                    armor_modifier: row.get(armor),
                    vendor_multiplier: row.get(vendor),
                };
                (row.id(), category)
            })
            .collect();

        let table = open("CurrencyType")?;
        let (cap, description) = (table.column::<u64>("capAmount")?, table.column::<String>("description")?);
        data.currencies = table
            .rows()
            .map(|row| (row.id(), CurrencyEntry { cap: row.get(cap), description: row.get(description) }))
            .collect();

        let table = open("ItemBudget")?;
        let budgets = (0..5).map(|i| table.column::<f32>(&format!("budget{i:02}"))).collect::<Result<Vec<_>, _>>()?;
        data.item_budgets = table.rows().map(|row| (row.id(), std::array::from_fn(|i| row.get(budgets[i])))).collect();

        let table = open("ItemStat")?;
        let types =
            (0..5).map(|i| table.column::<u32>(&format!("itemStatTypeEnum{i:02}"))).collect::<Result<Vec<_>, _>>()?;
        let stat_data =
            (0..5).map(|i| table.column::<u32>(&format!("itemStatData{i:02}"))).collect::<Result<Vec<_>, _>>()?;
        data.item_stats = table
            .rows()
            .map(|row| (row.id(), std::array::from_fn(|i| (row.get(types[i]), row.get(stat_data[i])))))
            .collect();

        let table = open("GameFormula")?;
        let (int0, int1) = (table.column("dataint0")?, table.column("dataint01")?);
        let floats = ["datafloat0", "datafloat01", "datafloat02", "datafloat03"]
            .map(|name| table.column::<f32>(name))
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        data.game_formulas = table
            .rows()
            .map(|row| {
                let formula = GameFormula {
                    dataint0: row.get(int0),
                    dataint01: row.get(int1),
                    datafloat0: row.get(floats[0]),
                    datafloat01: row.get(floats[1]),
                    datafloat02: row.get(floats[2]),
                    datafloat03: row.get(floats[3]),
                };
                (row.id(), formula)
            })
            .collect();

        let table = open("ItemDisplaySourceEntry")?;
        let (source_id, type_id) = (table.column::<u32>("itemSourceId")?, table.column("item2TypeId")?);
        let (min_level, max_level) = (table.column("itemMinLevel")?, table.column("itemMaxLevel")?);
        let display_id = table.column("itemDisplayId")?;
        for row in table.rows() {
            data.display_sources.entry(row.get(source_id)).or_default().push(DisplaySource {
                item2_type_id: row.get(type_id),
                item_min_level: row.get(min_level),
                item_max_level: row.get(max_level),
                item_display_id: row.get(display_id),
            });
        }

        let table = open("RewardProperty")?;
        let value_type = table.column("rewardModifierValueTypeEnum")?;
        data.reward_value_types = table.rows().map(|row| (row.id(), row.get(value_type))).collect();

        let table = open("RewardPropertyPremiumModifier")?;
        let columns = (
            table.column("premiumSystemEnum")?,
            table.column("tier")?,
            table.column("rewardPropertyId")?,
            table.column("rewardPropertyData")?,
            table.column("modifierValueInt")?,
            table.column("modifierValueFloat")?,
            table.column("entitlementIdModifierCount")?,
            table.column("flags")?,
        );
        data.premium_modifiers = table
            .rows()
            .map(|row| PremiumModifier {
                premium_system: row.get(columns.0),
                tier: row.get(columns.1),
                reward_property_id: row.get(columns.2),
                reward_property_data: row.get(columns.3),
                modifier_value_int: row.get(columns.4),
                modifier_value_float: row.get(columns.5),
                entitlement_id_modifier_count: row.get(columns.6),
                flags: row.get(columns.7),
            })
            .collect();

        let table = open("Entitlement")?;
        let flags = table.column("flags")?;
        data.entitlement_flags = table.rows().map(|row| (row.id(), row.get(flags))).collect();

        let table = open("Item2Family")?;
        let (flags, vendor) = (table.column("flags")?, table.column("vendorMultiplier")?);
        data.item_family_flags = table.rows().map(|row| (row.id(), row.get(flags))).collect();
        data.item_family_vendor_multipliers = table.rows().map(|row| (row.id(), row.get(vendor))).collect();

        let table = open("ItemSlot")?;
        let flags = table.column("equippedSlotFlags")?;
        let (armor, item_level) = (table.column("armorModifier")?, table.column("itemLevelModifier")?);
        data.equipped_slot_flags = table.rows().map(|row| (row.id(), row.get(flags))).collect();
        data.slot_modifiers = table
            .rows()
            .map(|row| (row.id(), SlotModifiers { armor: row.get(armor), item_level: row.get(item_level) }))
            .collect();

        let table = open("CharacterCreation")?;
        let columns = (
            table.column("classId")?,
            table.column("raceId")?,
            table.column("sex")?,
            table.column("factionId")?,
            table.column("characterCreationStartEnum")?,
            table.column("xp")?,
            table.column("entitlementIdRequired")?,
        );
        let mut item_columns = vec![table.column::<u32>("itemId0")?];
        for i in 1..16 {
            item_columns.push(table.column(&format!("itemId0{i}"))?);
        }
        data.creation = table
            .rows()
            .map(|row| {
                let entry = CreationEntry {
                    class_id: row.get(columns.0),
                    race_id: row.get(columns.1),
                    sex: row.get(columns.2),
                    faction_id: row.get(columns.3),
                    item_ids: item_columns.iter().map(|&c| row.get(c)).filter(|&id| id != 0).collect(),
                    start: row.get(columns.4),
                    xp: row.get(columns.5),
                    entitlement_id_required: row.get(columns.6),
                };
                (row.id(), entry)
            })
            .collect();

        let table = open("XpPerLevel")?;
        let (min_xp, quest_xp) = (table.column("minXpForLevel")?, table.column("baseQuestXpPerLevel")?);
        data.xp_per_level = table.rows().map(|row| (row.id(), row.get(min_xp))).collect();
        data.base_quest_xp = table.rows().map(|row| (row.id(), row.get(quest_xp))).collect();

        let table = open("LevelDifferentialAttribute")?;
        let (difference, multiplier) =
            (table.column::<u32>("levelDifferentialValue")?, table.column::<f32>("questXpMultiplier")?);
        data.level_differentials = table.rows().map(|row| (row.get(difference) as i32, row.get(multiplier))).collect();
        data.level_differentials.sort_by_key(|&(difference, _)| difference);

        let table = open("SpellLevel")?;
        let (class, level) = (table.column("classId")?, table.column("characterLevel")?);
        let (prerequisite, spell) = (table.column("prerequisiteId")?, table.column("spell4Id")?);
        data.spell_levels = table
            .rows()
            .map(|row| SpellLevel {
                class_id: row.get(class),
                character_level: row.get(level),
                prerequisite_id: row.get(prerequisite),
                spell4_id: row.get(spell),
            })
            .collect();

        let table = open("Class")?;
        let proficiencies = table.column("startingItemProficiencies")?;
        let mut spell_columns = Vec::new();
        for (name, count) in [
            ("spell4IdInnateAbilityActive", 3),
            ("spell4IdInnateAbilityPassive", 3),
            ("spell4IdAttackPrimary", 2),
            ("spell4IdAttackUnarmed", 2),
        ] {
            for i in 0..count {
                spell_columns.push(table.column::<u32>(&format!("{name}{i:02}"))?);
            }
        }
        data.classes = table
            .rows()
            .map(|row| {
                let entry = ClassEntry {
                    starting_item_proficiencies: row.get(proficiencies),
                    spells: spell_columns.iter().map(|&c| row.get(c)).collect(),
                };
                (row.id(), entry)
            })
            .collect();

        let table = open("Spell4")?;
        let base = table.column::<u32>("spell4BaseIdBaseSpell")?;
        let wanted =
            data.spell_levels.iter().map(|s| s.spell4_id).chain(data.classes.values().flat_map(|c| c.spells.clone()));
        for spell in wanted {
            if let Some(row) = table.get(spell) {
                data.spell_bases.insert(spell, row.get(base));
            }
        }
        for entry in data.spell_levels.iter().filter(|s| s.character_level == 1) {
            if let Some(&base) = data.spell_bases.get(&entry.spell4_id) {
                data.level_one_spells.entry(entry.class_id).or_default().push(base);
            }
        }

        let table = open("Spell4Base")?;
        let spell_type = table.column("spell4SpellTypesIdSpellType")?;
        data.spell_types = table.rows().map(|row| (row.id(), row.get(spell_type))).collect();

        let table = open("UnitProperty2")?;
        let (default_value, flags) = (table.column("defaultValue")?, table.column("flags")?);
        let value_per_point = table.column("valuePerPoint")?;
        data.unit_properties = table
            .rows()
            .map(|row| {
                let property = UnitProperty {
                    default_value: row.get(default_value),
                    flags: row.get(flags),
                    value_per_point: row.get(value_per_point),
                };
                (row.id(), property)
            })
            .collect();

        let table = open("CreatureLevel")?;
        let mut value_columns = Vec::new();
        for i in 0..100 {
            value_columns.push(table.column::<f32>(&format!("unitPropertyValue{i:02}"))?);
        }
        data.creature_levels =
            table.rows().map(|row| (row.id(), value_columns.iter().map(|&c| row.get(c)).collect())).collect();
        data.creature_level_count = table.len() as u32;

        let table = open("World")?;
        let asset = table.column::<String>("assetPath")?;
        data.world_assets = table.rows().map(|row| (row.id(), row.get(asset))).collect();

        let table = open("WorldZone")?;
        let parent = table.column::<u32>("parentZoneId")?;
        data.zone_parents = table.rows().map(|row| (row.id(), row.get(parent))).collect();
        data.world_zones = data.zone_parents.keys().copied().collect();

        let table = open("Creature2")?;
        let (archetype, difficulty) = (table.column("creature2ArcheTypeId")?, table.column("creature2DifficultyId")?);
        let tier = table.column("creature2TierId")?;
        data.creatures = table
            .rows()
            .map(|row| {
                let entry = CreatureEntry {
                    archetype: row.get(archetype),
                    difficulty: row.get(difficulty),
                    tier: row.get(tier),
                };
                (row.id(), entry)
            })
            .collect();
        let multipliers = |name: &str| -> Result<HashMap<u32, Vec<f32>>, DataError> {
            let table = open(name)?;
            let columns = (0..200)
                .map(|i| table.column::<f32>(&format!("unitPropertyMultiplier{i:03}")))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(table.rows().map(|row| (row.id(), columns.iter().map(|&c| row.get(c)).collect())).collect())
        };
        data.creature_archetypes = multipliers("Creature2ArcheType")?;
        data.creature_difficulties = multipliers("Creature2Difficulty")?;
        let table = open("Creature2Difficulty")?;
        let (rank, group) = (table.column::<u32>("rankValue")?, table.column::<u32>("groupValue")?);
        data.creature_ranks = table
            .rows()
            .map(|row| (row.id(), CreatureRank { rank: row.get(rank) as i32, group: row.get(group) }))
            .collect();
        data.creature_tiers = multipliers("Creature2Tier")?;

        let table = open("Emotes")?;
        let (changes, stand_state) = (table.column::<bool>("ChangesStandState")?, table.column::<u32>("StandState")?);
        data.emote_stand_states =
            table.rows().map(|row| (row.id(), row.get(changes).then(|| row.get(stand_state)))).collect();

        let table = open("ChatChannel")?;
        let flags = table.column::<u32>("flags")?;
        data.chat_channel_flags = table.rows().map(|row| (row.id(), row.get(flags))).collect();

        let table = open("GuildStandardPart")?;
        let (part_type, display) =
            (table.column::<u32>("guildStandardPartTypeEnum")?, table.column("itemDisplayIdStandard")?);
        data.guild_standard_parts =
            table.rows().map(|row| (row.id(), (row.get(part_type), row.get(display)))).collect();

        data.dye_color_ramps = open("DyeColorRamp")?.rows().map(|row| row.id()).collect();

        data.customisation = Customisation::load(tbl_dir)?;
        data.names = NameFilter::load(tbl_dir)?;
        data.spells = SpellData::load(tbl_dir)?;
        data.quests = QuestData::load(tbl_dir)?;
        data.drops = Drops::new(&data, &drop_candidates);
        Ok(data)
    }

    /// The `ItemSlot` id of an item's type, if that slot exists (NexusForever's `ItemInfo.SlotEntry`).
    pub(crate) fn slot_entry(&self, item: &ItemEntry) -> Option<u32> {
        let slot = *self.item_slots.get(&item.item2_type_id)?;
        self.equipped_slot_flags.contains_key(&slot).then_some(slot)
    }

    /// Whether an item can be equipped (`ItemInfo.IsEquippable`).
    pub fn is_equippable(&self, item_id: u32) -> bool {
        self.items
            .get(&item_id)
            .and_then(|item| self.slot_entry(item))
            .is_some_and(|slot| self.equipped_slot_flags[&slot] != 0)
    }

    /// The equipped bag indexes an item can go to, in order (`ItemManager.GetEquippedBagIndexes`: indexes 0 to 29).
    pub fn equipped_bag_indexes(&self, item_id: u32) -> Vec<u32> {
        let Some(slot) = self.items.get(&item_id).and_then(|item| self.slot_entry(item)) else {
            return Vec::new();
        };
        let flags = self.equipped_slot_flags[&slot];
        (0..30).filter(|i| flags & (1 << i) != 0).collect()
    }

    /// Whether an item is a bag (`ItemInfo.IsEquippableBag`).
    pub fn is_bag(&self, item_id: u32) -> bool {
        self.items
            .get(&item_id)
            .and_then(|item| self.item_family_flags.get(&item.item2_family_id))
            .is_some_and(|flags| flags & FAMILY_BAG != 0)
    }

    /// Whether copies of an item stack (`ItemInfo.IsStackable`).
    pub fn is_stackable(&self, item_id: u32) -> bool {
        !self.is_bag(item_id) && self.items.get(&item_id).is_some_and(|item| item.max_stack_count > 1)
    }

    /// The level for an amount of experience, like NexusForever's character creation: the first level whose
    /// minimum is at least that amount (so an amount between two minimums gives the higher level).
    pub fn level_for_xp(&self, xp: u32) -> Option<u32> {
        self.xp_per_level.iter().find(|&&(_, min)| min >= xp).map(|&(level, _)| level)
    }

    /// `XpPerLevel.minXpForLevel` of a level.
    pub fn min_xp(&self, level: u32) -> Option<u32> {
        self.xp_per_level.iter().find(|&&(l, _)| l == level).map(|&(_, min)| min)
    }

    /// The display id of an item, like NexusForever's `ItemInfo.GetDisplayId`: its own, or for level-scaled items
    /// (`itemSourceId`) the `ItemDisplaySourceEntry` of its type, picked by power level when there are several.
    /// `None` where NexusForever throws (unknown item, no matching entry).
    pub fn item_display_id(&self, item_id: u32) -> Option<u16> {
        let item = self.items.get(&item_id)?;
        if item.item_source_id == 0 {
            return Some(item.item_display_id as u16);
        }
        let entries: Vec<&DisplaySource> = self
            .display_sources
            .get(&item.item_source_id)?
            .iter()
            .filter(|e| e.item2_type_id == item.item2_type_id)
            .collect();
        match entries.as_slice() {
            [] => None,
            [entry] => Some(entry.item_display_id as u16),
            _ if item.item_display_id > 0 => Some(item.item_display_id as u16),
            _ => entries
                .iter()
                .find(|e| item.power_level >= e.item_min_level && item.power_level <= e.item_max_level)
                .map(|e| e.item_display_id as u16),
        }
    }

    /// The `ItemSlot` of an item (from its `Item2Type`).
    pub fn item_slot(&self, item_id: u32) -> Option<u32> {
        self.item_slots.get(&self.items.get(&item_id)?.item2_type_id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> GameData {
        let mut data = GameData::default();
        let item = |item2_type_id, item_display_id, item_source_id, power_level| ItemEntry {
            item2_type_id,
            item_display_id,
            item_source_id,
            power_level,
            ..Default::default()
        };
        data.items.insert(1, item(10, 500, 0, 1));
        data.items.insert(2, item(10, 0, 7, 1));
        data.items.insert(3, item(11, 0, 7, 25));
        data.items.insert(4, item(11, 900, 7, 25));
        data.items.insert(5, item(12, 0, 7, 25));
        data.item_slots.insert(10, 2);
        let source = |item2_type_id, item_min_level, item_max_level, item_display_id| DisplaySource {
            item2_type_id,
            item_min_level,
            item_max_level,
            item_display_id,
        };
        data.display_sources.insert(7, vec![source(10, 1, 50, 601), source(11, 1, 20, 602), source(11, 21, 50, 603)]);
        data
    }

    #[test]
    fn main_zones_are_the_farthest_known_ancestors() {
        // Algoroc (13) holds 100, which holds 101; 200's parent is not in the table.
        let zone_parents = HashMap::from([(13, 0), (100, 13), (101, 100), (200, 999)]);
        let data = GameData { zone_parents, ..Default::default() };
        assert_eq!(data.main_zone(101), 13);
        assert_eq!(data.main_zone(13), 13);
        assert_eq!(data.main_zone(200), 200, "a missing parent ends the climb");
        assert_eq!(data.main_zone(7), 7, "an unknown zone is its own main zone");
    }

    #[test]
    fn display_ids_follow_nexusforever() {
        let data = data();
        assert_eq!(data.item_display_id(1), Some(500));
        assert_eq!(data.item_display_id(2), Some(601), "single source entry");
        assert_eq!(data.item_display_id(3), Some(603), "several entries: by power level");
        assert_eq!(data.item_display_id(4), Some(900), "several entries: the item's own display id first");
        assert_eq!(data.item_display_id(5), None, "no entry for the type");
        assert_eq!(data.item_display_id(99), None);
        assert_eq!(data.item_slot(1), Some(2));
        assert_eq!(data.item_slot(3), None);
    }
}
