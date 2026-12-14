//! Messages of the inventory (NexusForever's `Message/Model/Item`): moving, splitting and deleting items, and what the
//! server answers.

use super::player::ItemLocation;
use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::{Field, Message};

/// `InventoryLocation.None`: where an item that is in no bag is (`ushort.MaxValue`).
pub const LOCATION_NONE: u16 = u16::MAX;

/// `ItemUpdateReason` values.
pub mod reason {
    pub const CHEAT: u8 = 0x04;
    pub const VENDOR: u8 = 0x07;
    pub const LOOT: u8 = 0x0F;
    pub const BUYBACK: u8 = 0x10;
    pub const NO_REASON: u8 = 0x31;
}

/// `GenericError` values of the inventory (written in 64 bits, NexusForever's default enum width).
pub mod error {
    pub const ITEM_INVENTORY_FULL: u64 = 0x1B;
    pub const ITEM_NOT_VALID_FOR_SLOT: u64 = 0x1F;
    pub const ITEM_BAG_MUST_BE_EMPTY: u64 = 0x23;
}

/// Where an item is, as drag and drop knows it (`InventoryId`): bag slot, location and a count the client's UI uses,
/// packed in 64 bits as `bagSlot | location << 8 | count << 16`.
///
/// `InventoryLocation.None` (65535) overflows into the count, as NexusForever writes it: read back, it gives location
/// 0xFF and count 0xFF.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InventoryId {
    pub bag_slot: u8,
    pub location: u16,
    pub count: u16,
}

impl InventoryId {
    /// `Inventory.ItemLocationToDragDropData`: a bag index above 255 becomes `None` with bag slot 0xFF.
    pub fn of(location: u16, bag_index: u32) -> Self {
        // NexusForever casts the bag index to `ushort` first.
        match u8::try_from(bag_index as u16) {
            Ok(bag_slot) => Self { bag_slot, location, count: 0 },
            Err(_) => Self { bag_slot: 0xFF, location: LOCATION_NONE, count: 0 },
        }
    }
}

impl Field for InventoryId {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_u64(u64::from(self.bag_slot) | u64::from(self.location) << 8 | u64::from(self.count) << 16);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let packed = r.read_u64()?;
        Ok(Self { bag_slot: packed as u8, location: (packed >> 8) as u8 as u16, count: (packed >> 16) as u16 })
    }
}

/// An item and where it now is (`ItemDragDrop`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct ItemDragDrop {
    pub item_guid: u64,
    pub drag_drop: InventoryId,
}

impl ItemDragDrop {
    pub fn new(item_guid: u64, location: u16, bag_index: u32) -> Self {
        Self { item_guid, drag_drop: InventoryId::of(location, bag_index) }
    }
}

/// Drag and drop of an item, from where it is to a bag slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientItemMove)]
pub struct ClientItemMove {
    pub from: ItemLocation,
    pub to: ItemLocation,
}

/// Part of a stack, moved to an empty bag slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientItemSplit)]
pub struct ClientItemSplit {
    pub item_guid: u64,
    pub location: ItemLocation,
    pub count: u32,
}

/// Destroys the item at a location.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientItemDelete)]
pub struct ClientItemDelete {
    pub from: ItemLocation,
}

/// An item moved to an empty slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerItemMove)]
pub struct ServerItemMove {
    pub to: ItemDragDrop,
}

/// Two items swapped (also sent after a stack was merged, with where both items then are).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerItemSwap)]
pub struct ServerItemSwap {
    pub to: ItemDragDrop,
    pub from: ItemDragDrop,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerItemDelete)]
pub struct ServerItemDelete {
    pub item_guid: u64,
    /// `ItemUpdateReason`.
    #[field(bits = 6)]
    pub reason: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerItemStackCountUpdate)]
pub struct ServerItemStackCountUpdate {
    pub item_guid: u64,
    pub stack_count: u32,
    /// `ItemUpdateReason`.
    #[field(bits = 6)]
    pub reason: u8,
}

/// Why an item could not go where it was dropped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerItemError)]
pub struct ServerItemError {
    /// Not used by the client.
    pub item_guid: u64,
    /// `GenericError`.
    pub error_code: u64,
}
