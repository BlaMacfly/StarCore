//! The game tables the world server reads, loaded once at startup from the client's extracted data (`tbl/`).
//!
//! Only the columns StarCore uses are kept. NexusForever loads the same tables through its `GameTableManager`.

use starcore_data::{DataError, GameTable};
use std::collections::HashMap;
use std::path::Path;

/// An `Item2` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemEntry {
    pub item2_type_id: u32,
    pub item_display_id: u32,
    pub item_source_id: u32,
    pub power_level: u32,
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
}

impl GameData {
    /// Loads the tables from `tbl_dir` (StarHome: `Server/Data/tbl`).
    pub fn load(tbl_dir: &Path) -> Result<Self, DataError> {
        let open = |name: &str| GameTable::open(&tbl_dir.join(format!("{name}.tbl")));
        let mut data = Self::default();

        let table = open("Item2")?;
        let (type_id, display_id) = (table.column("item2TypeId")?, table.column("itemDisplayId")?);
        let (source_id, power_level) = (table.column("itemSourceId")?, table.column("powerLevel")?);
        data.items = table
            .rows()
            .map(|row| {
                let entry = ItemEntry {
                    item2_type_id: row.get(type_id),
                    item_display_id: row.get(display_id),
                    item_source_id: row.get(source_id),
                    power_level: row.get(power_level),
                };
                (row.id(), entry)
            })
            .collect();

        let table = open("Item2Type")?;
        let slot = table.column("itemSlotId")?;
        data.item_slots = table.rows().map(|row| (row.id(), row.get(slot))).collect();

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
        Ok(data)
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
