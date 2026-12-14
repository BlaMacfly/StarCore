//! What an item gives the one who equips it: NexusForever's `ItemInfo.CalculateProperties`, ported formula by formula.
//!
//! The arithmetic follows NexusForever's operation by operation in single precision, quirks included: its unsigned
//! subtractions (`powerLevel - dataint0`) wrap before they are turned into floats, and `MathF.Pow(MathF.E, x)` is a
//! power of e, not `exp`.

use crate::game_data::{GameData, GameFormula, ItemEntry};
use std::collections::BTreeMap;
use std::f32::consts::E;

/// `Property` values the formulas write.
mod property {
    pub const BASE_HEALTH: u8 = 7;
    pub const ASSAULT_RATING: u8 = 35;
    pub const SUPPORT_RATING: u8 = 36;
    pub const SHIELD_CAPACITY_MAX: u8 = 41;
    pub const ARMOR: u8 = 42;
    pub const PVP_OFFENSIVE_RATING: u8 = 48;
    pub const PVP_DEFENSIVE_RATING: u8 = 49;
    pub const SHIELD_MITIGATION_MAX: u8 = 175;
    pub const SHIELD_REGEN_PCT: u8 = 176;
    pub const SHIELD_REBOOT_TIME: u8 = 178;
}

/// `ItemStatType.Standard`: the stat's data is a property.
const STAT_TYPE_STANDARD: u32 = 1;
/// `UnitPropertyFlags.Unknown04`: the property is worth its budget.
const UNIT_PROPERTY_BUDGETED: u32 = 0x04;
/// `SecondaryItemFlags.Unknown0400`, on the family, category or type: a shield generator.
const SECONDARY_SHIELD: u32 = 0x400;
/// `ItemFlags.PlayerVsPlayer`, on `Item2.flags`.
const ITEM_PVP: u32 = 0x8000;
/// `EquippedItem.Shields`.
const EQUIPPED_SHIELDS: u32 = 15;
/// `Item2Family` ids: armor, weapons, consumables (no primary stats) and runes.
const FAMILY_ARMOR: u32 = 1;
const FAMILY_WEAPON: u32 = 2;
const FAMILY_NO_PRIMARY: u32 = 26;
const FAMILY_RUNE: u32 = 33;

/// The properties an item adds when equipped, in NexusForever's order (its `ImmutableDictionary`, by property).
/// Empty for an unknown item.
pub fn item_properties(game: &GameData, item_id: u32) -> Vec<(u8, f32)> {
    let Some(item) = game.items.get(&item_id) else { return Vec::new() };
    let info = Info::new(game, item);
    let mut properties = BTreeMap::new();
    if game.item_budgets.contains_key(&item.item_budget_id) && game.item_stats.contains_key(&item.item_stat_id) {
        info.explicit(&mut properties);
    }
    info.implicit(&mut properties);
    properties.into_iter().collect()
}

struct Info<'a> {
    game: &'a GameData,
    item: &'a ItemEntry,
    /// `ItemInfo.SlotEntry`, as its id.
    slot: Option<u32>,
    item_power: f32,
}

impl<'a> Info<'a> {
    fn new(game: &'a GameData, item: &'a ItemEntry) -> Self {
        let slot = game.slot_entry(item);
        let mut info = Self { game, item, slot, item_power: 0.0 };
        info.item_power = info.item_power();
        info
    }

    fn formula(&self, id: u32) -> GameFormula {
        self.game.game_formulas.get(&id).copied().unwrap_or_default()
    }

    fn slot_armor_modifier(&self) -> Option<f32> {
        self.slot.map(|slot| self.game.slot_modifiers.get(&slot).copied().unwrap_or_default().armor)
    }

    /// `powerLevel - dataint`, unsigned as in NexusForever, then a float.
    fn relative_power(&self, dataint: u32) -> f32 {
        self.item.power_level.wrapping_sub(dataint) as f32
    }

    /// `ItemInfo.CalculateItemPower`.
    fn item_power(&self) -> f32 {
        let power_level = self.item.power_level;
        let id = if self.item.item2_family_id == FAMILY_RUNE {
            match power_level {
                0..50 => 991,
                50..130 => 65,
                _ => 253,
            }
        } else {
            match power_level {
                0..50 => 1028,
                50..130 => 1027,
                _ => 1255,
            }
        };
        let f = self.formula(id);
        let relative = self.relative_power(f.dataint0);
        let value = E.powf(f.datafloat01 * relative) * f.datafloat0 + relative.powf(f.datafloat03) * f.datafloat02;
        value * self.slot_armor_modifier().unwrap_or(1.0)
    }

    /// `ItemInfo.CalculatePropertyBudgets`: a budget per standard stat, in column order.
    fn budgets(&self) -> Vec<(u8, f32)> {
        let budgets = &self.game.item_budgets[&self.item.item_budget_id];
        let stats = &self.game.item_stats[&self.item.item_stat_id];
        let mut out: Vec<(u8, f32)> = Vec::new();
        for (&(stat_type, data), &budget) in stats.iter().zip(budgets) {
            // Random stat groups are not rolled (NexusForever's TODO); the property is the stat's data, as a byte.
            if stat_type == STAT_TYPE_STANDARD && !out.iter().any(|&(p, _)| p == data as u8) {
                out.push((data as u8, budget));
            }
        }
        out
    }

    /// `ItemInfo.CalculateExplicitProperties`: budgeted properties are worth budget × item power × value per point;
    /// the shield's budgets are kept for `shield`.
    fn explicit(&self, properties: &mut BTreeMap<u8, f32>) {
        for (property, budget) in self.budgets() {
            use property::*;
            if matches!(property, SHIELD_CAPACITY_MAX | SHIELD_MITIGATION_MAX | SHIELD_REGEN_PCT | SHIELD_REBOOT_TIME) {
                continue;
            }
            if let Some(entry) = self.game.unit_properties.get(&u32::from(property))
                && entry.flags & UNIT_PROPERTY_BUDGETED != 0
            {
                properties.insert(property, (budget * self.item_power) * entry.value_per_point);
            }
        }
    }

    /// `ItemInfo.CalculateImplicitProperties` (imbuements and runes are NexusForever TODOs).
    fn implicit(&self, properties: &mut BTreeMap<u8, f32>) {
        let Some(slot) = self.slot else { return };
        if self.item.power_level == 0 {
            return;
        }
        let flags = self.game.item_family_flags.get(&self.item.item2_family_id).copied().unwrap_or_default()
            | self.category().flags
            | self.game.item_type_flags.get(&self.item.item2_type_id).copied().unwrap_or_default();
        let slot_flags = self.game.equipped_slot_flags.get(&slot).copied().unwrap_or_default();
        if slot_flags & 1 << EQUIPPED_SHIELDS != 0 && flags & SECONDARY_SHIELD != 0 {
            self.shield(properties);
        } else {
            self.primary(properties);
            self.armor(properties);
            self.max_health(properties);
        }
    }

    fn category(&self) -> crate::game_data::ItemCategory {
        self.game.item_categories.get(&self.item.item2_category_id).copied().unwrap_or_default()
    }

    fn slot_modifiers(&self) -> crate::game_data::SlotModifiers {
        self.slot.and_then(|slot| self.game.slot_modifiers.get(&slot)).copied().unwrap_or_default()
    }

    /// `ItemInfo.CalculateShield`: capacity, mitigation, regeneration and reboot time, from their budgets (0.5
    /// without one).
    fn shield(&self, properties: &mut BTreeMap<u8, f32>) {
        use property::*;
        let budgets = if self.game.item_budgets.contains_key(&self.item.item_budget_id)
            && self.game.item_stats.contains_key(&self.item.item_stat_id)
        {
            self.budgets()
        } else {
            Vec::new()
        };
        let budget = |property| budgets.iter().find(|&&(p, _)| p == property).map_or(0.5, |&(_, b)| b);
        let power_level = self.item.power_level as f32;

        let f = self.formula(548);
        let b = self.formula(1260);
        let shield = (f.datafloat03 * f.datafloat0) + (power_level * f.datafloat02);
        let modifier = ((b.datafloat01 - b.datafloat0) * budget(SHIELD_CAPACITY_MAX)) + b.datafloat0;
        properties.insert(SHIELD_CAPACITY_MAX, shield * modifier);

        let f = self.formula(1261);
        properties.insert(
            SHIELD_MITIGATION_MAX,
            ((f.datafloat01 - f.datafloat0) * budget(SHIELD_MITIGATION_MAX)) + f.datafloat0,
        );

        let f = self.formula(1260);
        properties
            .insert(SHIELD_REGEN_PCT, ((f.datafloat03 - f.datafloat02) * budget(SHIELD_REGEN_PCT)) + f.datafloat02);

        let f = self.formula(1261);
        let span = f.dataint0.wrapping_sub(f.dataint01) as f32;
        let reboot = ((span * (1.0 - budget(SHIELD_REBOOT_TIME))) + f.dataint01 as f32) + 0.000_01;
        properties.insert(SHIELD_REBOOT_TIME, reboot);
    }

    /// `ItemInfo.CalculatePrimary`: assault and support ratings, split by the item's support power (and the player
    /// versus player ratings of PvP items).
    fn primary(&self, properties: &mut BTreeMap<u8, f32>) {
        use property::*;
        if self.item.item2_family_id == FAMILY_NO_PRIMARY {
            return;
        }
        let f = self.formula(if self.item.item2_family_id == FAMILY_WEAPON { 1288 } else { 549 });
        let power = self.relative_power(f.dataint0);
        let value = (E.powf(power * f.datafloat01) * f.datafloat0) + (power.powf(f.datafloat03) * f.datafloat02);
        let support = self.item.support_power_percentage;
        let f2 = self.formula(1265);
        let v14 = (((1.0 - support.abs()) * f2.datafloat0) + 1.0) * (value * self.slot_modifiers().armor);
        let v25 = f2.datafloat01 * v14;
        if self.item.flags & ITEM_PVP != 0 {
            properties.insert(PVP_OFFENSIVE_RATING, v25 * f2.datafloat02);
            properties.insert(PVP_DEFENSIVE_RATING, v25 * f2.datafloat03);
        }
        let v19 = (support + 1.0) * 0.5;
        let v22 = v14 - v25;
        properties.insert(ASSAULT_RATING, (1.0 - v19) * v22);
        properties.insert(SUPPORT_RATING, v19 * v22);
    }

    /// `ItemInfo.CalculateArmor`, for armor only.
    fn armor(&self, properties: &mut BTreeMap<u8, f32>) {
        if self.item.item2_family_id != FAMILY_ARMOR {
            return;
        }
        let f = self.formula(match self.item.power_level {
            0..50 => 547,
            50..120 => 1286,
            _ => 1287,
        });
        let armor = ((f.datafloat0 * f.datafloat03) + (f.datafloat02 * self.relative_power(f.dataint0)))
            * (self.category().armor_modifier * self.slot_modifiers().armor);
        properties.insert(property::ARMOR, armor);
    }

    /// `ItemInfo.CalculateMaxHealth`, for armor only.
    fn max_health(&self, properties: &mut BTreeMap<u8, f32>) {
        if self.item.item2_family_id != FAMILY_ARMOR {
            return;
        }
        let f = self.formula(67);
        let slot = self.slot_modifiers();
        let health = ((f.datafloat03 * f.datafloat0) + (self.item.power_level as f32 * f.datafloat02))
            * (slot.armor * slot.item_level);
        properties.insert(property::BASE_HEALTH, health);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::{ItemCategory, SlotModifiers, UnitProperty};

    const CHEST_SLOT: u32 = 1;
    const SHIELD_SLOT: u32 = 43;

    fn game() -> GameData {
        let mut game = GameData::default();
        game.item_slots.extend([(10, CHEST_SLOT), (11, SHIELD_SLOT)]);
        game.equipped_slot_flags.extend([(CHEST_SLOT, 1), (SHIELD_SLOT, 1 << EQUIPPED_SHIELDS)]);
        game.slot_modifiers.insert(CHEST_SLOT, SlotModifiers { armor: 2.0, item_level: 0.5 });
        game.slot_modifiers.insert(SHIELD_SLOT, SlotModifiers { armor: 1.0, item_level: 1.0 });
        game.item_family_flags.extend([(FAMILY_ARMOR, 0), (FAMILY_WEAPON, 0)]);
        game.item_type_flags.extend([(10, 0), (11, SECONDARY_SHIELD)]);
        game.item_categories.insert(5, ItemCategory { flags: 0, armor_modifier: 3.0, ..Default::default() });
        game.item_budgets.insert(1, [0.25, 0.5, 0.0, 0.0, 0.0]);
        // A budgeted property (3), one without the flag (4), a random group and a shield budget.
        game.item_stats.insert(1, [(STAT_TYPE_STANDARD, 3), (2, 9), (STAT_TYPE_STANDARD, 4), (0, 0), (0, 0)]);
        game.item_stats.insert(2, [(STAT_TYPE_STANDARD, 41), (STAT_TYPE_STANDARD, 176), (0, 0), (0, 0), (0, 0)]);
        game.unit_properties
            .insert(3, UnitProperty { flags: UNIT_PROPERTY_BUDGETED, value_per_point: 4.0, ..Default::default() });
        game.unit_properties.insert(4, UnitProperty { value_per_point: 100.0, ..Default::default() });
        // Item power: e^(0.0 × r) × 2 + r^1 × 0.5, with r = power level - 10.
        let formula = GameFormula {
            dataint0: 10,
            datafloat0: 2.0,
            datafloat01: 0.0,
            datafloat02: 0.5,
            datafloat03: 1.0,
            ..Default::default()
        };
        for id in [1028, 1027, 1255, 549, 1288] {
            game.game_formulas.insert(id, formula);
        }
        game.game_formulas.insert(
            1265,
            GameFormula { datafloat0: 1.0, datafloat01: 0.5, datafloat02: 2.0, datafloat03: 3.0, ..Default::default() },
        );
        game.game_formulas.insert(
            547,
            GameFormula { dataint0: 20, datafloat0: 1.0, datafloat02: 0.5, datafloat03: 4.0, ..Default::default() },
        );
        game.game_formulas
            .insert(67, GameFormula { datafloat0: 10.0, datafloat02: 1.0, datafloat03: 2.0, ..Default::default() });
        game.game_formulas
            .insert(548, GameFormula { datafloat0: 2.0, datafloat02: 1.0, datafloat03: 3.0, ..Default::default() });
        game.game_formulas.insert(
            1260,
            GameFormula {
                datafloat0: 1.0,
                datafloat01: 3.0,
                datafloat02: 0.25,
                datafloat03: 0.75,
                ..Default::default()
            },
        );
        game.game_formulas.insert(
            1261,
            GameFormula { dataint0: 8, dataint01: 2, datafloat0: 0.1, datafloat01: 0.5, ..Default::default() },
        );
        game
    }

    fn item(item2_type_id: u32, item2_family_id: u32, power_level: u32) -> ItemEntry {
        ItemEntry { item2_type_id, item2_family_id, power_level, item2_category_id: 5, ..Default::default() }
    }

    #[test]
    fn armor_gets_budgets_ratings_armor_and_health() {
        let mut game = game();
        game.items.insert(
            1,
            ItemEntry {
                item_budget_id: 1,
                item_stat_id: 1,
                support_power_percentage: -0.5,
                ..item(10, FAMILY_ARMOR, 30)
            },
        );
        // Item power: (2 + 20 × 0.5) × slot armor modifier 2 = 24.
        let properties = item_properties(&game, 1);
        // Primary: value 12 (formula 549); v14 = ((1 - 0.5) × 1 + 1) × (12 × 2) = 36; v25 = 18; v19 = 0.25; v22 = 18.
        // Armor: (1 × 4 + 0.5 × (30 - 20)) × (3 × 2) = 54. Health: (2 × 10 + 30 × 1) × (2 × 0.5) = 50.
        assert_eq!(
            properties,
            [
                (3, 0.25 * 24.0 * 4.0),
                (property::BASE_HEALTH, 50.0),
                (property::ASSAULT_RATING, 13.5),
                (property::SUPPORT_RATING, 4.5),
                (property::ARMOR, 54.0)
            ],
            "budgeted property 3 only, then the implicit ones, by property"
        );
    }

    #[test]
    fn pvp_weapons_get_pvp_ratings_and_no_armor() {
        let mut game = game();
        game.items.insert(2, ItemEntry { flags: ITEM_PVP, ..item(10, FAMILY_WEAPON, 30) });
        let properties = item_properties(&game, 2);
        // value 12 (formula 1288), support 0: v14 = 2 × 24 = 48, v25 = 24, v19 = 0.5, v22 = 24.
        assert_eq!(
            properties,
            [
                (property::ASSAULT_RATING, 12.0),
                (property::SUPPORT_RATING, 12.0),
                (property::PVP_OFFENSIVE_RATING, 48.0),
                (property::PVP_DEFENSIVE_RATING, 72.0)
            ]
        );
    }

    #[test]
    fn shield_generators_get_shield_properties_from_their_budgets() {
        let mut game = game();
        game.items.insert(3, ItemEntry { item_budget_id: 1, item_stat_id: 2, ..item(11, FAMILY_WEAPON, 10) });
        let properties = item_properties(&game, 3);
        // Capacity: (3 × 2 + 10 × 1) × ((3 - 1) × 0.25 + 1) = 24; mitigation: (0.5 - 0.1) × 0.5 + 0.1;
        // regeneration: (0.75 - 0.25) × 0.5 + 0.25; reboot time: (8 - 2) × (1 - 0.5) + 2 + 0.00001.
        assert_eq!(
            properties,
            [
                (property::SHIELD_CAPACITY_MAX, 24.0),
                (property::SHIELD_MITIGATION_MAX, (0.5 - 0.1) * 0.5 + 0.1),
                (property::SHIELD_REGEN_PCT, 0.5),
                (property::SHIELD_REBOOT_TIME, 5.0 + 0.000_01),
            ]
        );
    }

    #[test]
    fn no_slot_or_power_level_no_implicit_properties() {
        let mut game = game();
        game.items.insert(4, item(99, FAMILY_ARMOR, 30));
        game.items.insert(5, item(10, FAMILY_ARMOR, 0));
        assert_eq!(item_properties(&game, 4), []);
        assert_eq!(item_properties(&game, 5), []);
        assert_eq!(item_properties(&game, 6), [], "unknown item");
    }

    #[test]
    fn unsigned_subtractions_wrap_as_in_nexusforever() {
        let mut game = game();
        // Power level 5 under dataint0 10: the relative power is 2^32 - 5, not -5.
        game.items.insert(7, item(99, FAMILY_ARMOR, 5));
        let info = Info::new(&game, &game.items[&7]);
        assert_eq!(info.relative_power(10), 4_294_967_291_u32 as f32);
    }
}
