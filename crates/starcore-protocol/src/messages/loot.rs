//! Loot (NexusForever's `Message/Model/Loot`): what a dead creature carries, and taking it.

use super::world::Identity;
use crate::{Field, Message};

/// `LootItemType` values.
pub mod loot_type {
    pub const STATIC_ITEM: u32 = 0;
    pub const CASH: u32 = 2;
    pub const VIRTUAL_ITEM: u32 = 6;
    pub const ACCOUNT_CURRENCY: u32 = 9;
}

/// A thing to loot (`LootItem`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct LootItem {
    /// The id to take it with, 0 once delivered.
    pub loot_unit_id: u32,
    /// [`loot_type`].
    pub loot_type: u32,
    /// An `Item2`, `LootSpell`, `VirtualItem`, `AccountItem` or currency id, by the type.
    pub static_id: u32,
    pub amount: u32,
    pub can_loot: bool,
    pub requires_roll: bool,
    pub only_master_lootable: bool,
    pub delivered: bool,
    pub roll_time: u32,
    pub random_circuit_data: u64,
    pub random_glyph_data: u32,
    pub item_quality2_id: u32,
    pub master_list: Vec<Identity>,
}

/// What a unit carries, to those who may loot it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerLootNotify)]
pub struct ServerLootNotify {
    pub owner_unit_id: u32,
    pub parent_unit_id: u32,
    /// Personal loot, which bursts out of its owner.
    pub explosion: bool,
    pub loot_items: Vec<LootItem>,
}

/// Something looted, and by whom.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerLootGrant)]
pub struct ServerLootGrant {
    pub owner_unit_id: u32,
    pub looter_unit_id: u32,
    pub loot_item: LootItem,
}

/// Nothing left to loot on a unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerLootRemove)]
pub struct ServerLootRemove {
    pub owner_unit_id: u32,
}

/// A thing can now be looted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerLootCanLoot)]
pub struct ServerLootCanLoot {
    pub loot_unit_id: u32,
}

/// Takes a thing (or asks to, for loot to roll for).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientLootItem)]
pub struct ClientLootItem {
    pub owner_unit_id: u32,
    pub loot_unit_id: u32,
    /// A request rather than taking it.
    pub request: bool,
}

/// Takes everything around that can be looted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientLootVacuum)]
pub struct ClientLootVacuum;
