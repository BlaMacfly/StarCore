//! Vendors: the list a vendor shows, buying, selling and buying back (NexusForever's `NonPlayerEntity.HandleVendor`,
//! the `ClientVendor*` handlers and its `BuybackManager`).
//!
//! Talking to a vendor opens its list and makes it the vendor the player buys from and sells to. What is sold can be
//! bought back for what it paid during thirty minutes, from any vendor, until the server stops: the buyback list is
//! the character's, kept by the world across logins.
//!
//! Deliberate differences:
//! - the world database has no vendor lists: NexusForever throws for a vendor without one; StarCore opens it empty,
//!   where items can still be sold and bought back. NexusForever cannot send a list with items (it leaves their circuit
//!   and glyph data unset), StarCore sends them;
//! - a purchase is refused when the inventory has no room, before anything is paid (NexusForever charges, then creates
//!   what fits); a purchase or a buyback the player cannot afford is answered with `VendorNotEnoughCash`
//!   (NexusForever answers nothing). Items as a price are not supported yet: such a purchase is refused;
//! - an item is paid once, its own sell price if it has one, the calculated price otherwise (NexusForever pays an item
//!   with a sell price both); part of a stack can be sold (NexusForever destroys the whole stack whatever the
//!   quantity); only items of the inventory bag are sold.

use crate::character_create::Ids;
use crate::equipment::Outcome;
use crate::game_data::GameData;
use crate::inventory::{Creation, Event, location};
use crate::player::{PlayerState, packet};
use crate::players::{State, shared};
use crate::prices;
use starcore_database::{NewItem, Vendor};
use starcore_protocol::messages::item::reason;
use starcore_protocol::messages::player::ItemLocation;
use starcore_protocol::messages::vendor::{
    BuybackItem, ItemExtraCost, ServerBuybackItemRemoved, ServerBuybackItemUpdated, ServerGenericError,
    ServerVendorItemsUpdated, VendorGroup, VendorItem, extra_cost, generic_error,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a sold item can be bought back (`BuybackItem.timeToExpire`).
pub const BUYBACK_LIFETIME: Duration = Duration::from_secs(1800);

/// The vendor a player talks to (`Player.SelectedVendorInfo`).
#[derive(Debug, Clone)]
pub struct OpenVendor {
    pub unit: u32,
    pub vendor: Arc<Vendor>,
}

/// `VendorInfo.Build`: the whole list, as the vendor opens.
pub fn vendor_list(unit: u32, vendor: &Vendor) -> ServerVendorItemsUpdated {
    let extra = |cost: &starcore_database::ExtraCost| ItemExtraCost {
        extra_cost_type: cost.cost_type,
        quantity: cost.quantity,
        item_or_currency_id: cost.item_or_currency_id,
    };
    ServerVendorItemsUpdated {
        vendor_unit_id: unit,
        vendor_groups: vendor
            .categories
            .iter()
            .map(|c| VendorGroup { group_index: c.index, localised_text_id: c.localised_text_id })
            .collect(),
        vendor_items: vendor
            .items
            .iter()
            .map(|item| VendorItem {
                stock_unique_id: item.index,
                static_db_id: item.item_id,
                vendor_group_id: item.category_index,
                extra_cost1: extra(&item.extra_costs[0]),
                extra_cost2: extra(&item.extra_costs[1]),
                ..Default::default()
            })
            .collect(),
        buy_price_multiplier: vendor.buy_price_multiplier,
        sell_price_multiplier: vendor.sell_price_multiplier,
        initial_list: true,
        failed: true,
        clear_list: false,
    }
}

/// An item sold, waiting to be bought back (`BuybackItem`).
#[derive(Debug, Clone, PartialEq)]
pub struct Buyback {
    /// `UniqueId`, counted by character.
    pub id: u32,
    pub item: NewItem,
    pub quantity: u32,
    /// What the vendor paid, which buying it back costs.
    pub paid: Vec<(u8, u64)>,
    sold: Instant,
}

impl Buyback {
    /// `BuybackItem.Build`.
    pub fn network(&self) -> BuybackItem {
        let mut item = BuybackItem {
            unique_id: self.id,
            item2_id: self.item.item_id,
            quantity: self.quantity,
            ..Default::default()
        };
        for (i, &(currency, amount)) in self.paid.iter().take(2).enumerate() {
            item.currency_type_id[i] = currency;
            item.currency_amount[i] = amount;
        }
        item
    }
}

/// The buyback lists of the characters (`BuybackManager`), by character id; a list goes when it is empty, and its ids
/// start again from 0.
#[derive(Debug, Default)]
pub(crate) struct Buybacks {
    lists: HashMap<u64, (u32, Vec<Buyback>)>,
}

impl State {
    /// `BuybackManager.AddItem`: the player is told.
    pub(crate) fn add_buyback(
        &mut self,
        character_id: u64,
        item: NewItem,
        quantity: u32,
        paid: Vec<(u8, u64)>,
    ) -> Buyback {
        let (next_id, list) = self.buybacks.lists.entry(character_id).or_default();
        let buyback = Buyback { id: *next_id, item, quantity, paid, sold: Instant::now() };
        *next_id = next_id.wrapping_add(1);
        list.push(buyback.clone());
        buyback
    }

    pub(crate) fn buyback(&self, character_id: u64, id: u32) -> Option<Buyback> {
        self.buybacks.lists.get(&character_id).and_then(|(_, list)| list.iter().find(|b| b.id == id)).cloned()
    }

    /// `BuybackManager.RemoveItem`.
    pub(crate) fn remove_buyback(&mut self, character_id: u64, id: u32) {
        if let Some((_, list)) = self.buybacks.lists.get_mut(&character_id) {
            list.retain(|b| b.id != id);
            if list.is_empty() {
                self.buybacks.lists.remove(&character_id);
            }
        }
    }

    /// `BuybackManager.SendBuybackItems`: none when the character has sold nothing.
    pub(crate) fn buybacks_of(&self, character_id: u64) -> Vec<BuybackItem> {
        self.buybacks
            .lists
            .get(&character_id)
            .map(|(_, list)| list.iter().map(Buyback::network).collect())
            .unwrap_or_default()
    }

    /// `BuybackManager.Update`: what was sold too long ago can no longer be bought back; its seller, if in the game,
    /// is told.
    pub(crate) fn expire_buybacks(&mut self, now: Instant) {
        let mut expired = Vec::new();
        for (&character_id, (_, list)) in &mut self.buybacks.lists {
            list.retain(|b| {
                let keep = now.saturating_duration_since(b.sold) < BUYBACK_LIFETIME;
                if !keep {
                    expired.push((character_id, b.id));
                }
                keep
            });
        }
        self.buybacks.lists.retain(|_, (_, list)| !list.is_empty());
        for (character_id, id) in expired {
            let removed = shared(packet(&ServerBuybackItemRemoved { unique_id: id }));
            if let Some(player) = self.players.values_mut().find(|p| p.character_id == character_id) {
                player.send(&removed);
            }
        }
    }
}

impl crate::players::Players {
    /// What an entity the player sees sells: its list of the world database, or an empty one (see the module).
    pub fn vendor(&self, guid: u32, unit: u32) -> Option<Arc<Vendor>> {
        let state = self.state();
        let player = state.players.get(&guid)?;
        if !player.seen_entities.contains(&unit) {
            return None;
        }
        let spawn = state.worlds.get(&player.world_id)?.spawn(unit)?;
        Some(spawn.vendor().cloned().unwrap_or_default())
    }

    /// Keeps what a character sold for a buyback.
    pub fn add_buyback(&self, character_id: u64, sale: Sale) -> Buyback {
        self.state().add_buyback(character_id, sale.item, sale.quantity, sale.paid)
    }

    pub fn buyback(&self, character_id: u64, id: u32) -> Option<Buyback> {
        self.state().buyback(character_id, id)
    }

    pub fn remove_buyback(&self, character_id: u64, id: u32) {
        self.state().remove_buyback(character_id, id);
    }

    /// What a character can buy back, for its entry into the game.
    pub fn buybacks(&self, character_id: u64) -> Vec<BuybackItem> {
        self.state().buybacks_of(character_id)
    }
}

/// What selling left to do: the world keeps the item for a buyback.
#[derive(Debug, Clone, PartialEq)]
pub struct Sale {
    pub item: NewItem,
    pub quantity: u32,
    pub paid: Vec<(u8, u64)>,
}

impl PlayerState {
    /// `CurrencyManager.CurrencyAddAmount`.
    pub fn add_currency(&mut self, game: &GameData, currency: u8, amount: u64, loot: bool) -> Outcome {
        Outcome { to_self: self.wallet.add(game, currency, amount, loot), ..Default::default() }
    }

    /// `ClientVendorPurchase`: an item of the vendor's list, `quantity` times its stack.
    pub fn purchase(
        &mut self,
        game: &GameData,
        ids: &Ids,
        guid: u32,
        vendor: &Vendor,
        stock: u32,
        quantity: u32,
    ) -> Outcome {
        let Some(item) = vendor.items.iter().find(|item| item.index == stock) else {
            tracing::debug!(stock, "purchase of an item the vendor does not have");
            return Outcome::default();
        };
        let Some(entry) = game.items.get(&item.item_id) else { return Outcome::default() };
        let costs = if item.extra_costs.iter().all(|c| c.cost_type == extra_cost::NONE) {
            let Some(price) = prices::buy_price(game, item.item_id) else { return Outcome::default() };
            prices::purchase(price, vendor.buy_price_multiplier, quantity)
        } else {
            let mut costs = Vec::new();
            for cost in item.extra_costs.iter().filter(|c| c.cost_type != extra_cost::NONE) {
                if cost.cost_type != extra_cost::CURRENCY {
                    tracing::debug!(item = item.item_id, cost = cost.cost_type, "purchase paid in items refused");
                    return Outcome::default();
                }
                let Ok(currency) = u8::try_from(cost.item_or_currency_id) else { return Outcome::default() };
                costs.push((currency, u64::from(cost.quantity)));
            }
            costs
        };
        let count = quantity.saturating_mul(entry.buy_stack_count.max(1));
        if count == 0 {
            return Outcome::default();
        }
        if !self.wallet.can_afford_all(&costs) {
            return error(generic_error::VENDOR_NOT_ENOUGH_CASH);
        }
        if !self.inventory.room_for(game, item.item_id, count) {
            return error(generic_error::ITEM_INVENTORY_FULL);
        }
        let mut to_self: Vec<Vec<u8>> = costs.iter().flat_map(|&(c, amount)| self.wallet.subtract(c, amount)).collect();
        let creation =
            Creation { bag: location::INVENTORY, item_id: item.item_id, count, charges: 1, reason: reason::VENDOR };
        let mut events = Vec::new();
        self.inventory.create_item(game, ids, creation, &mut events);
        let mut outcome = self.apply(game, guid, events);
        to_self.append(&mut outcome.to_self);
        outcome.to_self = to_self;
        outcome
    }

    /// `ClientVendorSell`: the vendor pays for `quantity` of the item at a location. Returns what to keep for a
    /// buyback.
    pub fn sell(
        &mut self,
        game: &GameData,
        ids: &Ids,
        guid: u32,
        vendor: &Vendor,
        at: ItemLocation,
        quantity: u32,
    ) -> (Outcome, Option<Sale>) {
        let (events, sold) = match self.inventory.sell_item(ids, at, quantity) {
            Ok(sold) => sold,
            Err(refusal) => {
                tracing::debug!(?refusal, "sale refused");
                return (Outcome::default(), None);
            }
        };
        let quantity = sold.stack_count;
        let paid: Vec<(u8, u64)> = prices::sell_price(game, sold.item_id)
            .map(|price| prices::sale(price, vendor.sell_price_multiplier, quantity))
            .unwrap_or_default();
        let mut to_self: Vec<Vec<u8>> =
            paid.iter().flat_map(|&(c, amount)| self.wallet.add(game, c, amount, false)).collect();
        let mut outcome = self.apply(game, guid, events);
        to_self.append(&mut outcome.to_self);
        outcome.to_self = to_self;
        (outcome, Some(Sale { item: sold, quantity, paid }))
    }

    /// `ClientBuybackItemFromVendor`: the item comes back for what it was sold, in the first free slot of the
    /// inventory bag. Returns whether it came back.
    pub fn buy_back(&mut self, game: &GameData, guid: u32, buyback: &Buyback) -> (Outcome, bool) {
        if self.inventory.free_slots(location::INVENTORY) < 1 {
            return (error(generic_error::ITEM_INVENTORY_FULL), false);
        }
        if !self.wallet.can_afford_all(&buyback.paid) {
            return (error(generic_error::VENDOR_NOT_ENOUGH_CASH), false);
        }
        let mut to_self: Vec<Vec<u8>> =
            buyback.paid.iter().flat_map(|&(c, amount)| self.wallet.subtract(c, amount)).collect();
        let events: Vec<Event> = self.inventory.add_back(buyback.item).unwrap_or_default();
        let mut outcome = self.apply(game, guid, events);
        to_self.append(&mut outcome.to_self);
        to_self.push(packet(&ServerBuybackItemRemoved { unique_id: buyback.id }));
        outcome.to_self = to_self;
        (outcome, true)
    }
}

/// `Player.SendGenericError`.
fn error(error: u8) -> Outcome {
    Outcome { to_self: vec![packet(&ServerGenericError { error })], ..Default::default() }
}

/// The message telling the player an item can be bought back.
pub fn buyback_updated(buyback: &Buyback) -> Vec<u8> {
    packet(&ServerBuybackItemUpdated { buyback_item: buyback.network() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::currency::Wallet;
    use crate::game_data::{CurrencyEntry, ItemEntry};
    use crate::inventory::tests::{CHEST, POTION, game as inventory_game};
    use starcore_database::{CharacterDetails, ExtraCost, VendorItem as VendorRow};
    use starcore_protocol::messages::item::{ServerItemDelete, ServerItemStackCountUpdate};
    use starcore_protocol::messages::player::{InventoryItem, ServerItemAdd};
    use starcore_protocol::messages::vendor::ServerCombatReward;

    fn game() -> GameData {
        let mut game = inventory_game();
        game.currencies.insert(1, CurrencyEntry::default());
        game.currencies.insert(15, CurrencyEntry::default());
        let potion = game.items[&POTION];
        game.items.insert(
            POTION,
            ItemEntry { buy_price: [(1, 30), (0, 0)], sell_price: [(1, 5), (0, 0)], buy_stack_count: 5, ..potion },
        );
        let chest = game.items[&CHEST];
        game.items.insert(CHEST, ItemEntry { sell_price: [(1, 100), (0, 0)], ..chest });
        game
    }

    fn player(game: &GameData, items: Vec<NewItem>, credits: u64) -> PlayerState {
        let mut details = CharacterDetails::default();
        details.character.items = items;
        details.currencies = vec![(1, credits)];
        let player = PlayerState::new(game, &[], details, &Ids::after(1, 1000));
        assert_eq!(player.wallet, Wallet::new(&[(1, credits)]));
        player
    }

    fn vendor() -> Vendor {
        Vendor {
            buy_price_multiplier: 1.0,
            sell_price_multiplier: 1.0,
            categories: Vec::new(),
            items: vec![
                VendorRow { index: 0, item_id: POTION, ..Default::default() },
                VendorRow {
                    index: 1,
                    item_id: CHEST,
                    extra_costs: [
                        ExtraCost { cost_type: extra_cost::CURRENCY, quantity: 3, item_or_currency_id: 15 },
                        ExtraCost::default(),
                    ],
                    ..Default::default()
                },
            ],
        }
    }

    fn reward(currency: u8, total: u64) -> Vec<u8> {
        packet(&ServerCombatReward { stat: currency - 1, new_value: total, ..Default::default() })
    }

    #[test]
    fn purchases() {
        let game = game();
        let ids = Ids::after(1, 1000);
        let mut player = player(&game, Vec::new(), 100);
        let outcome = player.purchase(&game, &ids, 7, &vendor(), 0, 3);
        assert_eq!(outcome.to_self[0], reward(1, 10), "three potions for 30 each");
        assert_eq!(player.inventory.items().map(|i| (i.item_id, i.stack_count)).collect::<Vec<_>>(), [(POTION, 15)]);
        let added = &outcome.to_self[1];
        assert_eq!(added[..2], packet(&ServerItemAdd::default())[..2]);
        assert_eq!(
            player.purchase(&game, &ids, 7, &vendor(), 0, 1).to_self,
            [packet(&ServerGenericError { error: generic_error::VENDOR_NOT_ENOUGH_CASH })]
        );
        assert_eq!(
            player.purchase(&game, &ids, 7, &vendor(), 1, 1).to_self,
            [packet(&ServerGenericError { error: generic_error::VENDOR_NOT_ENOUGH_CASH })],
            "three war coins"
        );
        player.wallet.add(&game, 15, 3, false);
        let outcome = player.purchase(&game, &ids, 7, &vendor(), 1, 1);
        assert_eq!(outcome.to_self[0], reward(15, 0));
        assert!(player.inventory.items().any(|i| i.item_id == CHEST));
        assert!(player.purchase(&game, &ids, 7, &vendor(), 9, 1).to_self.is_empty(), "not on the list");
    }

    #[test]
    fn purchases_need_room() {
        let game = game();
        let ids = Ids::after(1, 1000);
        // The inventory bag's 16 slots full of chests.
        let items = (0..16)
            .map(|i| NewItem {
                id: 10 + u64::from(i),
                item_id: CHEST,
                location: 1,
                bag_index: i,
                stack_count: 1,
                ..Default::default()
            })
            .collect();
        let mut player = player(&game, items, 1000);
        assert_eq!(
            player.purchase(&game, &ids, 7, &vendor(), 0, 1).to_self,
            [packet(&ServerGenericError { error: generic_error::ITEM_INVENTORY_FULL })]
        );
        assert_eq!(player.wallet.amount(1), 1000, "nothing paid");
    }

    #[test]
    fn sales_and_buybacks() {
        let game = game();
        let ids = Ids::after(1, 1000);
        let potions =
            NewItem { id: 10, item_id: POTION, location: 1, bag_index: 3, stack_count: 8, ..Default::default() };
        let chest = NewItem { id: 11, item_id: CHEST, location: 1, bag_index: 4, stack_count: 1, ..Default::default() };
        let mut player = player(&game, vec![potions, chest], 0);
        let half = Vendor { sell_price_multiplier: 0.5, ..vendor() };

        // Part of the stack: a new item is kept for the buyback.
        let (outcome, sale) = player.sell(&game, &ids, 7, &half, ItemLocation { location: 1, bag_index: 3 }, 3);
        let sale = sale.unwrap();
        assert_eq!(
            outcome.to_self,
            [
                reward(1, 7),
                packet(&ServerItemStackCountUpdate { item_guid: 10, stack_count: 5, reason: reason::VENDOR })
            ]
        );
        assert_eq!(
            (sale.item.item_id, sale.item.stack_count, sale.quantity, sale.paid.as_slice()),
            (POTION, 3, 3, [(1, 7)].as_slice())
        );
        assert_ne!(sale.item.id, 10);
        // The whole item.
        let (outcome, chest_sale) =
            player.sell(&game, &ids, 7, &vendor(), ItemLocation { location: 1, bag_index: 4 }, 0);
        assert_eq!(
            outcome.to_self,
            [reward(1, 107), packet(&ServerItemDelete { item_guid: 11, reason: reason::VENDOR })]
        );
        let chest_sale = chest_sale.unwrap();
        assert_eq!(chest_sale.item.id, 11);
        let (outcome, none) = player.sell(&game, &ids, 7, &vendor(), ItemLocation { location: 1, bag_index: 4 }, 0);
        assert!(outcome.to_self.is_empty() && none.is_none(), "nothing there");

        let buyback =
            Buyback { id: 4, item: chest_sale.item, quantity: 1, paid: chest_sale.paid, sold: Instant::now() };
        let (outcome, done) = player.buy_back(&game, 7, &buyback);
        assert!(done);
        assert_eq!(outcome.to_self[0], reward(1, 7));
        let back = NewItem { location: 1, bag_index: 0, ..chest };
        assert_eq!(
            outcome.to_self[1],
            packet(&ServerItemAdd {
                item: InventoryItem { item: crate::inventory::network_item(&back), reason: reason::NO_REASON }
            })
        );
        assert_eq!(outcome.to_self[2], packet(&ServerBuybackItemRemoved { unique_id: 4 }));
        assert!(player.inventory.changes().deleted.is_empty(), "the chest is the same item");
        let (outcome, done) = player.buy_back(&game, 7, &buyback);
        assert!(!done);
        assert_eq!(outcome.to_self, [packet(&ServerGenericError { error: generic_error::VENDOR_NOT_ENOUGH_CASH })]);
    }

    #[test]
    fn lists() {
        let list = vendor_list(42, &vendor());
        assert_eq!((list.vendor_unit_id, list.vendor_items.len(), list.initial_list, list.failed), (42, 2, true, true));
        assert_eq!(list.vendor_items[1].extra_cost1.item_or_currency_id, 15);
        let empty = vendor_list(43, &Vendor::default());
        assert!(empty.vendor_items.is_empty() && empty.vendor_groups.is_empty());
        assert_eq!((empty.buy_price_multiplier, empty.sell_price_multiplier), (1.0, 1.0));
        let buyback = Buyback {
            id: 2,
            item: NewItem { item_id: POTION, ..Default::default() },
            quantity: 3,
            paid: vec![(1, 15), (15, 2), (3, 9)],
            sold: Instant::now(),
        };
        let network = buyback.network();
        assert_eq!((network.unique_id, network.item2_id, network.quantity), (2, POTION, 3));
        assert_eq!((network.currency_type_id, network.currency_amount), ([1, 15], [15, 2]), "two currencies at most");
    }
}
