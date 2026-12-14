//! Vendors, buyback and currencies (NexusForever's `Message/Model/Item` vendor messages, `ClientEntityInteract`,
//! `ServerCombatReward` and `ServerChannelUpdateLoot`).

use super::player::ItemLocation;
use crate::{Field, Message};

/// `InteractionType` values StarCore answers.
pub mod interaction {
    pub const TALK_TO: u8 = 0x25;
    pub const VENDOR: u8 = 0x31;
}

/// `CurrencyType` values.
pub mod currency {
    pub const NONE: u8 = 0;
    pub const CREDITS: u8 = 1;
    pub const WAR_COIN: u8 = 15;
}

/// `ItemExtraCostType` values.
pub mod extra_cost {
    pub const NONE: u8 = 0;
    pub const ITEM: u8 = 1;
    pub const CURRENCY: u8 = 2;
    pub const ACCOUNT_CURRENCY: u8 = 3;
}

/// `GenericError` values of vendors, written in 8 bits by [`ServerGenericError`].
pub mod generic_error {
    pub const VENDOR_NOT_ENOUGH_CASH: u8 = 0x14;
    pub const ITEM_INVENTORY_FULL: u8 = 0x1B;
}

/// An error the client shows (NexusForever's `Player.SendGenericError`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGenericError)]
pub struct ServerGenericError {
    /// [`generic_error`].
    pub error: u8,
}

/// The player interacts with a unit: talks to it, opens its vendor window…
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientEntityInteract)]
pub struct ClientEntityInteract {
    pub unit_id: u32,
    /// [`interaction`].
    #[field(bits = 7)]
    pub interaction: u8,
}

/// A category of a vendor's list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct VendorGroup {
    pub group_index: u32,
    pub localised_text_id: u32,
}

/// A second price, in items or currencies (`ItemExtraCost`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct ItemExtraCost {
    /// [`extra_cost`].
    #[field(bits = 3)]
    pub extra_cost_type: u8,
    pub quantity: u32,
    pub item_or_currency_id: u32,
}

/// An item a vendor sells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct VendorItem {
    pub stock_unique_id: u32,
    #[field(bits = 4)]
    pub vendor_item_type: u8,
    /// An `Item2`, a `Spell4` or a `CurrencyType` id, by the type.
    pub static_db_id: u32,
    pub reward_option: u32,
    pub stock_count: u32,
    #[field(bits = 17)]
    pub prerequisite_id: u32,
    pub exchange_rate: u32,
    pub vendor_group_id: u32,
    pub flags: u32,
    /// `CraftStats`, packed.
    pub circuit_data: u64,
    /// `RuneSlots`, packed.
    pub glyph_data: u32,
    pub extra_cost1: ItemExtraCost,
    pub extra_cost2: ItemExtraCost,
}

/// A vendor's list, as the vendor window opens.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerVendorItemsUpdated)]
pub struct ServerVendorItemsUpdated {
    pub vendor_unit_id: u32,
    pub vendor_groups: Vec<VendorGroup>,
    pub vendor_items: Vec<VendorItem>,
    pub buy_price_multiplier: f32,
    pub sell_price_multiplier: f32,
    pub initial_list: bool,
    pub failed: bool,
    pub clear_list: bool,
}

/// Buys an item of the open vendor's list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientVendorPurchase)]
pub struct ClientVendorPurchase {
    pub stock_unique_id: u32,
    pub purchase_quantity: u32,
}

/// Sells an item to the open vendor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientSellItemToVendor)]
pub struct ClientVendorSell {
    pub item_location: ItemLocation,
    pub quantity: u32,
}

/// Buys back an item sold to a vendor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientBuybackItemFromVendor)]
pub struct ClientBuybackItemFromVendor {
    pub unique_id: u32,
}

/// An item sold, which can be bought back for what it was sold for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct BuybackItem {
    pub unique_id: u32,
    #[field(bits = 18)]
    pub item2_id: u32,
    pub quantity: u32,
    /// `CraftStats`, `RuneSlots` and `ItemThresholds`, packed.
    pub circuit_data: u64,
    pub glyph_data: u32,
    pub threshold_data: u64,
    pub maker_character_id: u64,
    #[field(bits = 18)]
    pub world_requirement_item2_id: u32,
    pub charge_amounts: [u32; 5],
    pub glyph_item2_ids: [u32; 8],
    pub currency_amount: [u64; 2],
    /// [`currency`].
    #[field(bits = 4)]
    pub currency_type_id: [u8; 2],
    /// `WorldRequirements`, packed.
    pub world_requirements: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerBuybackItemUpdated)]
pub struct ServerBuybackItemUpdated {
    pub buyback_item: BuybackItem,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerBuybackItemRemoved)]
pub struct ServerBuybackItemRemoved {
    pub unique_id: u32,
}

/// The items a character can buy back, as it enters the world.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerBuybackItems)]
pub struct ServerBuybackItems {
    pub buyback_items: Vec<BuybackItem>,
}

/// A currency's new amount (NexusForever's `CurrencyManager` sends it as a combat reward).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCombatReward)]
pub struct ServerCombatReward {
    /// The currency id less one.
    #[field(bits = 5)]
    pub stat: u8,
    pub new_value: u64,
    pub combat_reward_id: u32,
    pub target_unit_id: u32,
}

/// A currency looted: what the loot channel of the chat shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChannelUpdateLoot)]
pub struct ServerChannelUpdateLoot {
    /// [`currency`].
    #[field(bits = 4)]
    pub currency_id: u8,
    pub amount: u64,
    pub signature_bonus: u64,
}
