//! A character's bags: NexusForever's `Inventory` and `Bag`, for what the client does with its items — moving, swapping,
//! stacking, splitting and destroying them — and the equipped bags that widen the inventory and the bank.
//!
//! Each operation works on a copy of the bags and replaces them only when it succeeds, so that a refused operation
//! leaves nothing half done. What the client must be told comes back as [`Event`]s, in NexusForever's order; items going
//! into or out of an equipped slot come back as events too, for the player to update its properties and looks.
//!
//! Deliberate differences, where NexusForever loses or corrupts items:
//! - a bag taken out of a bag slot (moved, swapped or destroyed) shrinks the inventory, whose items beyond the new size
//!   move down to free slots as NexusForever's `InventoryResize` moves them; when they do not all fit, the operation is
//!   refused with `ItemBagMustBeEmpty` (NexusForever checks a looser condition and drops what does not fit). Swapping
//!   two bags of different sizes resizes the inventory whichever of them was dragged, and destroying an equipped bag
//!   resizes it too (NexusForever does neither);
//! - when two items are swapped, the one at the destination must be allowed where the other came from (an equipped
//!   weapon dropped on a potion is refused; NexusForever equips the potion);
//! - a swap or a stack into a full bag is allowed (NexusForever refuses any move into a full bag with
//!   `ItemInventoryFull`, although a swap needs no free slot);
//! - an item dropped on itself changes nothing (NexusForever deletes a stack dropped on itself), a split of 0 is
//!   ignored and a split into an equipped slot refused;
//! - destroying an equipped item takes its properties and looks away (NexusForever leaves them until the next login).
//!
//! The ability book's bag (`InventoryLocation.Ability`) is not here: its items are the player's spells.

use crate::character_create::Ids;
use crate::game_data::GameData;
use crate::player::packet;
use starcore_database::{ItemChanges, NewItem};
use starcore_protocol::messages::item::{
    ItemDragDrop, LOCATION_NONE, ServerItemDelete, ServerItemMove, ServerItemStackCountUpdate, ServerItemSwap, error,
    reason,
};
use starcore_protocol::messages::player::{InventoryItem, Item, ItemLocation, ServerItemAdd};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;

/// `InventoryLocation` values.
pub mod location {
    pub const EQUIPPED: u16 = 0;
    pub const INVENTORY: u16 = 1;
    pub const PLAYER_BANK: u16 = 2;
    pub const ABILITY: u16 = 4;
}

/// `EquippedItem.Bag0` to `Bag3`: the bags that add their slots to the inventory.
const BAG_SLOTS: RangeInclusive<u32> = 17..=20;
/// `EquippedItem.BankBag0` to `BankBag9`: the bags that add their slots to the bank.
const BANK_BAG_SLOTS: RangeInclusive<u32> = 21..=30;

/// The slots a bag has before equipped bags add theirs (`InventoryLocationAttribute`).
fn default_capacity(location: u16) -> Option<u32> {
    match location {
        location::EQUIPPED => Some(30),
        location::INVENTORY => Some(16),
        location::PLAYER_BANK => Some(32),
        // Shared bank, guild bank tabs, war party bank tabs.
        10 | 100..=109 | 200..=209 => Some(128),
        _ => None,
    }
}

/// An item as the client sees it (NexusForever's `Item.Build`).
pub fn network_item(item: &NewItem) -> Item {
    Item {
        guid: item.id,
        item2_id: item.item_id,
        location: ItemLocation { location: item.location, bag_index: item.bag_index },
        stack_count: item.stack_count,
        charges: item.charges,
        durability: item.durability,
        ..Default::default()
    }
}

/// What an operation did, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A message for the player's client.
    Message(Vec<u8>),
    /// An item left an equipped slot (`Inventory.RemoveItem`): its properties and look go.
    Unequipped { bag_index: u32, item_id: u32 },
    /// An item went into an equipped slot (`Inventory.AddItem`).
    Equipped { bag_index: u32, item_id: u32 },
}

/// Items to create (`Inventory.ItemCreate`'s arguments).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Creation {
    /// `InventoryLocation`.
    pub bag: u16,
    pub item_id: u32,
    pub count: u32,
    pub charges: u32,
    /// `ItemUpdateReason`.
    pub reason: u8,
}

/// Why an operation was not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Where NexusForever throws: the client asked for something impossible. Nothing is answered.
    Invalid(&'static str),
    /// Answered with a `ServerItemError`.
    Error { item_guid: u64, code: u64 },
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Bag {
    capacity: u32,
    items: BTreeMap<u32, NewItem>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inventory {
    bags: BTreeMap<u16, Bag>,
    /// Items NexusForever could not load (unknown bag, slot outside the bag or taken): kept as they are and never
    /// sent nor saved. NexusForever fails to load such a character.
    stray: Vec<NewItem>,
    /// The items as loaded, to save only what changed.
    loaded: HashMap<u64, NewItem>,
}

impl Inventory {
    /// Places the items as NexusForever's `Inventory` constructor does: by location, then id, so that equipped bags
    /// widen the inventory before its items are placed. Ability items are left out.
    pub fn load(game: &GameData, items: &[NewItem]) -> Self {
        let mut inventory = Self::default();
        for location in [0, 1, 2, 10].into_iter().chain(100..=109).chain(200..=209) {
            if let Some(capacity) = default_capacity(location) {
                inventory.bags.insert(location, Bag { capacity, items: BTreeMap::new() });
            }
        }
        let mut sorted: Vec<&NewItem> = items.iter().filter(|i| i.location != location::ABILITY).collect();
        sorted.sort_by_key(|i| (i.location, i.id));
        for item in sorted {
            match inventory.bags.get_mut(&item.location) {
                Some(bag) if item.bag_index < bag.capacity && !bag.items.contains_key(&item.bag_index) => {
                    bag.items.insert(item.bag_index, *item);
                    if item.location == location::EQUIPPED {
                        inventory.refresh_capacities(game);
                    }
                }
                _ => {
                    tracing::warn!(
                        item = item.id,
                        location = item.location,
                        bag_index = item.bag_index,
                        "item outside its bags, left as it is"
                    );
                    inventory.stray.push(*item);
                }
            }
        }
        inventory.loaded = items.iter().filter(|i| i.location != location::ABILITY).map(|i| (i.id, *i)).collect();
        inventory
    }

    /// The items in their bags, by location then slot (the order of NexusForever's `ServerPlayerCreate`).
    pub fn items(&self) -> impl Iterator<Item = &NewItem> {
        self.bags.values().flat_map(|bag| bag.items.values())
    }

    /// The equipped items, by id (the order NexusForever loads them in).
    pub fn equipped_by_id(&self) -> Vec<&NewItem> {
        let mut equipped: Vec<&NewItem> =
            self.bags.get(&location::EQUIPPED).map(|bag| bag.items.values().collect()).unwrap_or_default();
        equipped.sort_by_key(|i| i.id);
        equipped
    }

    pub fn find(&self, guid: u64) -> Option<&NewItem> {
        self.items().find(|i| i.id == guid)
    }

    /// The slots a bag has now, equipped bags included.
    pub fn capacity(&self, location: u16) -> Option<u32> {
        self.bags.get(&location).map(|bag| bag.capacity)
    }

    /// What to save: the items created, moved or changed, and those destroyed.
    pub fn changes(&self) -> ItemChanges {
        let mut changes = ItemChanges::default();
        for item in self.items() {
            match self.loaded.get(&item.id) {
                None => changes.created.push(*item),
                Some(loaded) if loaded != item => changes.changed.push(*item),
                Some(_) => {}
            }
        }
        let present: HashSet<u64> = self.items().chain(&self.stray).map(|i| i.id).collect();
        changes.deleted = self.loaded.keys().filter(|id| !present.contains(id)).copied().collect();
        changes.deleted.sort_unstable();
        changes
    }

    /// The save is done: what is now in the bags is what the database has.
    pub fn saved(&mut self) {
        self.loaded = self.items().chain(&self.stray).map(|i| (i.id, *i)).collect();
    }

    // ------------------------------------------------------------ operations

    /// `ClientItemMove`: `CanMoveItem`, then `ItemMove`.
    pub fn move_item(&mut self, game: &GameData, from: ItemLocation, to: ItemLocation) -> Result<Vec<Event>, Refusal> {
        let item = *self.get(from)?;
        if from == to {
            return Ok(Vec::new());
        }
        self.can_move(game, &item, to).map_err(|code| Refusal::Error { item_guid: item.id, code })?;
        let mut next = self.clone();
        let mut events = Vec::new();
        match self.bags[&to.location].items.get(&to.bag_index).cloned() {
            None if from.location == to.location => {
                // `Bag.MoveItem`: within a bag nothing is equipped or taken off.
                let bag = next.bag_mut(from.location);
                let mut moved = bag.items.remove(&from.bag_index).expect("item checked above");
                moved.bag_index = to.bag_index;
                bag.items.insert(to.bag_index, moved);
                // A bag moved from a bag slot to a bank bag slot moves its slots too.
                next.settle(game, &[item.id], &mut events)
                    .map_err(|_| Refusal::Error { item_guid: item.id, code: error::ITEM_BAG_MUST_BE_EMPTY })?;
                events.push(moved_message(item.id, to.location, to.bag_index));
            }
            None => {
                let mut moved = next.remove(from, &mut events);
                moved.location = to.location;
                moved.bag_index = to.bag_index;
                next.add(moved, &mut events);
                next.settle(game, &[item.id], &mut events)
                    .map_err(|_| Refusal::Error { item_guid: item.id, code: error::ITEM_BAG_MUST_BE_EMPTY })?;
                let at = next.location_of(item.id).expect("item placed above");
                events.push(moved_message(item.id, at.location, at.bag_index));
            }
            Some(target) if game.is_stackable(target.item_id) && target.item_id == item.item_id => {
                next.stack(game, item, target, &mut events);
            }
            Some(target) if from.location == to.location => {
                // `Bag.SwapItem`; between two equipped slots, the other item must fit the first one's slot too.
                self.can_move(game, &target, from).map_err(|code| Refusal::Error { item_guid: item.id, code })?;
                let bag = next.bag_mut(from.location);
                let mut moved = bag.items.remove(&from.bag_index).expect("item checked above");
                let mut other = bag.items.remove(&to.bag_index).expect("target checked above");
                moved.bag_index = to.bag_index;
                other.bag_index = from.bag_index;
                bag.items.insert(to.bag_index, moved);
                bag.items.insert(from.bag_index, other);
                next.settle(game, &[item.id, target.id], &mut events)
                    .map_err(|_| Refusal::Error { item_guid: item.id, code: error::ITEM_BAG_MUST_BE_EMPTY })?;
                events.push(swapped_message(item.id, to, target.id, from));
            }
            Some(target) => {
                self.can_move(game, &target, from).map_err(|code| Refusal::Error { item_guid: item.id, code })?;
                let mut moved = next.remove(from, &mut events);
                let mut other = next.remove(to, &mut events);
                (moved.location, moved.bag_index) = (to.location, to.bag_index);
                (other.location, other.bag_index) = (from.location, from.bag_index);
                next.add(moved, &mut events);
                next.add(other, &mut events);
                next.settle(game, &[item.id, target.id], &mut events)
                    .map_err(|_| Refusal::Error { item_guid: item.id, code: error::ITEM_BAG_MUST_BE_EMPTY })?;
                let (item_at, target_at) = (next.location_of(item.id), next.location_of(target.id));
                events.push(swapped_message(item.id, item_at.expect("placed"), target.id, target_at.expect("placed")));
            }
        }
        *self = next;
        Ok(events)
    }

    /// `ClientItemSplit`: part of a stack into an empty slot, as a new item.
    pub fn split_item(
        &mut self,
        game: &GameData,
        ids: &Ids,
        item_guid: u64,
        to: ItemLocation,
        count: u32,
    ) -> Result<Vec<Event>, Refusal> {
        let item = *self.find(item_guid).ok_or(Refusal::Invalid("split of an unknown item"))?;
        let max = game.items.get(&item.item_id).map_or(0, |entry| entry.max_stack_count);
        if game.is_bag(item.item_id) || max <= 1 || count == 0 || count >= item.stack_count {
            return Err(Refusal::Invalid("split of an item that does not split so"));
        }
        let bag = self.bags.get(&to.location).ok_or(Refusal::Invalid("split into an unknown bag"))?;
        if to.bag_index >= bag.capacity || bag.items.contains_key(&to.bag_index) {
            return Err(Refusal::Invalid("split into a slot that is not free"));
        }
        self.can_move(game, &item, to).map_err(|code| Refusal::Error { item_guid, code })?;
        let new = NewItem {
            id: ids.next_item(),
            item_id: item.item_id,
            location: to.location,
            bag_index: to.bag_index,
            stack_count: count.min(max),
            charges: 0,
            durability: 1.0,
            expiration_time_left: 0,
        };
        let added = ServerItemAdd { item: InventoryItem { item: network_item(&new), reason: reason::NO_REASON } };
        self.bag_mut(to.location).items.insert(to.bag_index, new);
        let left = item.stack_count - count;
        self.set_stack(item_guid, left);
        Ok(vec![Event::Message(packet(&added)), stack_message(item_guid, left)])
    }

    /// `ClientItemDelete`: destroys the item at a location.
    pub fn delete_item(&mut self, game: &GameData, from: ItemLocation) -> Result<Vec<Event>, Refusal> {
        let item = *self.get(from)?;
        let mut next = self.clone();
        let mut events = Vec::new();
        next.remove(from, &mut events);
        next.settle(game, &[], &mut events)
            .map_err(|_| Refusal::Error { item_guid: item.id, code: error::ITEM_BAG_MUST_BE_EMPTY })?;
        events.push(Event::Message(packet(&ServerItemDelete { item_guid: item.id, reason: reason::LOOT })));
        *self = next;
        Ok(events)
    }

    /// `Inventory.ItemCreate`: fills the stacks of the item that are not full, then new stacks in the first free
    /// slots. Returns what is left when the bag is full (NexusForever then answers `ItemInventoryFull`).
    pub fn create_item(&mut self, game: &GameData, ids: &Ids, creation: Creation, events: &mut Vec<Event>) -> u32 {
        let Creation { bag, item_id, mut count, charges, reason: update_reason } = creation;
        let Some(entry) = game.items.get(&item_id) else { return count };
        let max = entry.max_stack_count;
        if game.is_stackable(item_id) {
            let stacks: Vec<(u64, u32)> = self
                .bags
                .get(&bag)
                .map(|b| b.items.values().filter(|i| i.item_id == item_id).map(|i| (i.id, i.stack_count)).collect())
                .unwrap_or_default();
            for (guid, stack) in stacks {
                if count == 0 {
                    break;
                }
                if stack >= max {
                    continue;
                }
                let new_stack = stack.saturating_add(count).min(max);
                count -= new_stack - stack;
                self.set_stack(guid, new_stack);
                events.push(Event::Message(packet(&ServerItemStackCountUpdate {
                    item_guid: guid,
                    stack_count: new_stack,
                    reason: update_reason,
                })));
            }
        }
        while count > 0 {
            let free = if bag == location::EQUIPPED {
                let equipped = &self.bags[&location::EQUIPPED];
                game.equipped_bag_indexes(item_id)
                    .into_iter()
                    .find(|i| *i < equipped.capacity && !equipped.items.contains_key(i))
            } else {
                self.lowest_free(bag)
            };
            let Some(bag_index) = free else { return count };
            let stack_count = if game.is_stackable(item_id) { count.min(max) } else { 1 };
            let item = NewItem {
                id: ids.next_item(),
                item_id,
                location: bag,
                bag_index,
                stack_count,
                charges,
                durability: 1.0,
                expiration_time_left: 0,
            };
            let added = ServerItemAdd { item: InventoryItem { item: network_item(&item), reason: update_reason } };
            self.add(item, events);
            if bag == location::EQUIPPED {
                // A bag created into a bag slot widens the inventory.
                self.refresh_capacities(game);
            }
            events.push(Event::Message(packet(&added)));
            count -= stack_count;
        }
        0
    }

    /// Whether the inventory bag can take `count` of an item, in the stacks it has and its free slots.
    pub fn room_for(&self, game: &GameData, item_id: u32, count: u32) -> bool {
        let (Some(entry), Some(bag)) = (game.items.get(&item_id), self.bags.get(&location::INVENTORY)) else {
            return false;
        };
        let free = u64::from(self.free_slots(location::INVENTORY));
        if !game.is_stackable(item_id) {
            return free >= u64::from(count);
        }
        let max = u64::from(entry.max_stack_count.max(1));
        let in_stacks: u64 = bag
            .items
            .values()
            .filter(|i| i.item_id == item_id)
            .map(|i| max.saturating_sub(u64::from(i.stack_count)))
            .sum();
        in_stacks + free * max >= u64::from(count)
    }

    /// Whether the inventory bag can take all these items at once, (item, count), as [`Self::create_item`] would
    /// place them one after the other. Items the game does not know are left out, as they would not be created.
    pub fn room_for_all(&self, game: &GameData, items: &[(u32, u32)]) -> bool {
        let Some(bag) = self.bags.get(&location::INVENTORY) else { return items.is_empty() };
        let mut free = u64::from(self.free_slots(location::INVENTORY));
        let mut room_in_stacks: HashMap<u32, u64> = HashMap::new();
        for &(item_id, count) in items {
            let Some(entry) = game.items.get(&item_id) else { continue };
            let mut count = u64::from(count);
            if !game.is_stackable(item_id) {
                if count > free {
                    return false;
                }
                free -= count;
                continue;
            }
            let max = u64::from(entry.max_stack_count.max(1));
            let room = room_in_stacks.entry(item_id).or_insert_with(|| {
                bag.items
                    .values()
                    .filter(|i| i.item_id == item_id)
                    .map(|i| max.saturating_sub(i.stack_count.into()))
                    .sum()
            });
            let stacked = count.min(*room);
            *room -= stacked;
            count -= stacked;
            let slots = count.div_ceil(max);
            if slots > free {
                return false;
            }
            free -= slots;
            *room += slots * max - count;
        }
        true
    }

    /// `Inventory.ItemDelete(itemId, count)`: takes `count` of an item from its stacks in the inventory bag, in slot
    /// order (the items a quest gave, back when it is handed in).
    pub fn take_items(&mut self, item_id: u32, mut count: u32, events: &mut Vec<Event>) {
        let Some(bag) = self.bags.get_mut(&location::INVENTORY) else { return };
        let stacks: Vec<(u32, u64, u32)> = bag
            .items
            .iter()
            .filter(|(_, i)| i.item_id == item_id)
            .map(|(&slot, i)| (slot, i.id, i.stack_count))
            .collect();
        for (slot, guid, stack) in stacks {
            if count == 0 {
                break;
            }
            if stack > count {
                let left = stack - count;
                if let Some(item) = bag.items.get_mut(&slot) {
                    item.stack_count = left;
                }
                events.push(stack_message(guid, left));
                count = 0;
            } else {
                bag.items.remove(&slot);
                events.push(Event::Message(packet(&ServerItemDelete { item_guid: guid, reason: reason::LOOT })));
                count -= stack;
            }
        }
    }

    /// The item at a location, if there is one.
    pub fn item_at(&self, at: ItemLocation) -> Option<&NewItem> {
        self.get(at).ok()
    }

    /// `Inventory.GetInventorySlotsRemaining`.
    pub fn free_slots(&self, location: u16) -> u32 {
        self.bags
            .get(&location)
            .map_or(0, |bag| (0..bag.capacity).filter(|i| !bag.items.contains_key(i)).count() as u32)
    }

    /// `ClientVendorSell`: takes `quantity` of the item at a location of the inventory bag (all of it when the
    /// quantity is 0 or more than the stack). Returns what was sold: the item itself, or a new item for part of a
    /// stack. NexusForever destroys the whole item whatever the quantity.
    pub fn sell_item(&mut self, ids: &Ids, at: ItemLocation, quantity: u32) -> Result<(Vec<Event>, NewItem), Refusal> {
        if at.location != location::INVENTORY {
            return Err(Refusal::Invalid("only items of the inventory bag are sold"));
        }
        let item = *self.get(at)?;
        if quantity == 0 || quantity >= item.stack_count {
            self.bag_mut(at.location).items.remove(&at.bag_index);
            let deleted = ServerItemDelete { item_guid: item.id, reason: reason::VENDOR };
            return Ok((vec![Event::Message(packet(&deleted))], item));
        }
        let left = item.stack_count - quantity;
        self.set_stack(item.id, left);
        let update = ServerItemStackCountUpdate { item_guid: item.id, stack_count: left, reason: reason::VENDOR };
        let sold = NewItem { id: ids.next_item(), stack_count: quantity, ..item };
        Ok((vec![Event::Message(packet(&update))], sold))
    }

    /// `Inventory.AddItem` into the inventory bag (bought back): the first free slot, `None` when there is none.
    pub fn add_back(&mut self, item: NewItem) -> Option<Vec<Event>> {
        let bag_index = self.lowest_free(location::INVENTORY)?;
        let item = NewItem { location: location::INVENTORY, bag_index, ..item };
        let added = ServerItemAdd { item: InventoryItem { item: network_item(&item), reason: reason::NO_REASON } };
        self.bag_mut(location::INVENTORY).items.insert(bag_index, item);
        Some(vec![Event::Message(packet(&added))])
    }

    /// `Inventory.ItemRemove`: an item of the inventory bag leaves the character for good, into a letter. It is no
    /// longer the inventory's to save, nor to delete.
    pub fn take_out(&mut self, guid: u64) -> Option<(Event, NewItem)> {
        let at = self.location_of(guid).filter(|at| at.location == location::INVENTORY)?;
        let item = self.bag_mut(at.location).items.remove(&at.bag_index)?;
        self.loaded.remove(&guid);
        let deleted = ServerItemDelete { item_guid: guid, reason: reason::NO_REASON };
        Some((Event::Message(packet(&deleted)), item))
    }

    /// `Inventory.AddItem` into the inventory bag, for an item the database has and gives to the character (out of a
    /// letter): the first free slot, `None` when there is none.
    pub fn put_in(&mut self, item: NewItem) -> Option<Vec<Event>> {
        let events = self.add_back(item)?;
        self.loaded.insert(item.id, item);
        Some(events)
    }

    // ------------------------------------------------------------ helpers

    fn bag_mut(&mut self, location: u16) -> &mut Bag {
        self.bags.get_mut(&location).expect("bag checked before")
    }

    /// `Inventory.GetItem(location, bagIndex)`: NexusForever throws for an unknown bag, a slot outside it or an empty
    /// one.
    fn get(&self, at: ItemLocation) -> Result<&NewItem, Refusal> {
        let bag = self.bags.get(&at.location).ok_or(Refusal::Invalid("unknown bag"))?;
        bag.items.get(&at.bag_index).ok_or(Refusal::Invalid("no item there"))
    }

    fn location_of(&self, guid: u64) -> Option<ItemLocation> {
        self.find(guid).map(|i| ItemLocation { location: i.location, bag_index: i.bag_index })
    }

    fn set_stack(&mut self, guid: u64, stack_count: u32) {
        if let Some(item) = self.bags.values_mut().flat_map(|bag| bag.items.values_mut()).find(|i| i.id == guid) {
            item.stack_count = stack_count;
        }
    }

    /// `Inventory.CanMoveItem`: the slot must exist, and an equipped slot must fit the item.
    fn can_move(&self, game: &GameData, item: &NewItem, to: ItemLocation) -> Result<(), u64> {
        let bag = self.bags.get(&to.location).ok_or(error::ITEM_NOT_VALID_FOR_SLOT)?;
        if to.bag_index >= bag.capacity {
            return Err(error::ITEM_NOT_VALID_FOR_SLOT);
        }
        if to.location == location::EQUIPPED
            && (!game.is_equippable(item.item_id) || !game.equipped_bag_indexes(item.item_id).contains(&to.bag_index))
        {
            return Err(error::ITEM_NOT_VALID_FOR_SLOT);
        }
        Ok(())
    }

    /// `Inventory.RemoveItem`, without its resize (see [`Self::settle`]).
    fn remove(&mut self, at: ItemLocation, events: &mut Vec<Event>) -> NewItem {
        let item = self.bag_mut(at.location).items.remove(&at.bag_index).expect("item checked before");
        if at.location == location::EQUIPPED {
            events.push(Event::Unequipped { bag_index: at.bag_index, item_id: item.item_id });
        }
        item
    }

    /// `Inventory.AddItem` at the item's location and slot, without its resize.
    fn add(&mut self, item: NewItem, events: &mut Vec<Event>) {
        if item.location == location::EQUIPPED {
            events.push(Event::Equipped { bag_index: item.bag_index, item_id: item.item_id });
        }
        self.bag_mut(item.location).items.insert(item.bag_index, item);
    }

    /// The first free slot of a bag (`Bag.GetFirstAvailableBagIndex`).
    fn lowest_free(&self, location: u16) -> Option<u32> {
        let bag = self.bags.get(&location)?;
        (0..bag.capacity).find(|i| !bag.items.contains_key(i))
    }

    fn refresh_capacities(&mut self, game: &GameData) {
        let equipped = self.bags.get(&location::EQUIPPED).map(|bag| bag.items.clone()).unwrap_or_default();
        let slots = |range: &RangeInclusive<u32>| -> u32 {
            equipped
                .range(range.clone())
                .map(|(_, item)| game.items.get(&item.item_id).map_or(0, |entry| entry.max_stack_count))
                .sum()
        };
        for (location, range) in [(location::INVENTORY, BAG_SLOTS), (location::PLAYER_BANK, BANK_BAG_SLOTS)] {
            let capacity = default_capacity(location).unwrap_or_default() + slots(&range);
            if let Some(bag) = self.bags.get_mut(&location) {
                bag.capacity = capacity;
            }
        }
    }

    /// `Inventory.InventoryResize`: the inventory and the bank take the size their equipped bags give them; items
    /// beyond it move, from the last slot down, to the first free slots, each with a `ServerItemMove`. The items the
    /// operation itself placed (`subjects`) move last and without a message: the operation's own message says where
    /// they end up. Fails when they do not all fit.
    fn settle(&mut self, game: &GameData, subjects: &[u64], events: &mut Vec<Event>) -> Result<(), ()> {
        self.refresh_capacities(game);
        for location in [location::INVENTORY, location::PLAYER_BANK] {
            let capacity = self.bags[&location].capacity;
            let over: Vec<(u32, bool)> = self.bags[&location]
                .items
                .range(capacity..)
                .rev()
                .map(|(&index, item)| (index, subjects.contains(&item.id)))
                .collect();
            for subject in [false, true] {
                for &(index, _) in over.iter().filter(|&&(_, s)| s == subject) {
                    let to = self.lowest_free(location).ok_or(())?;
                    let bag = self.bag_mut(location);
                    let mut item = bag.items.remove(&index).expect("listed above");
                    item.bag_index = to;
                    let guid = item.id;
                    bag.items.insert(to, item);
                    if !subject {
                        events.push(moved_message(guid, location, to));
                    }
                }
            }
        }
        Ok(())
    }

    /// `Inventory.ItemMove` onto the same item: the dropped stack fills the other, and is destroyed if nothing is left
    /// of it. Both stay where they are; NexusForever then sends a swap with where each is.
    fn stack(&mut self, game: &GameData, item: NewItem, target: NewItem, events: &mut Vec<Event>) {
        let max = game.items.get(&target.item_id).map_or(0, |entry| entry.max_stack_count);
        let total = target.stack_count.saturating_add(item.stack_count).min(max).max(target.stack_count);
        let left = item.stack_count - (total - target.stack_count).min(item.stack_count);
        self.set_stack(target.id, total);
        events.push(stack_message(target.id, total));
        let item_at = if left == 0 {
            // `ItemDelete` takes the item out of its bag without the rest of `RemoveItem` (stacks are not equipped).
            self.bag_mut(item.location).items.remove(&item.bag_index);
            events.push(Event::Message(packet(&ServerItemDelete { item_guid: item.id, reason: reason::LOOT })));
            ItemLocation { location: LOCATION_NONE, bag_index: 0 }
        } else {
            self.set_stack(item.id, left);
            events.push(stack_message(item.id, left));
            ItemLocation { location: item.location, bag_index: item.bag_index }
        };
        let target_at = ItemLocation { location: target.location, bag_index: target.bag_index };
        events.push(swapped_message(item.id, item_at, target.id, target_at));
    }
}

fn moved_message(guid: u64, location: u16, bag_index: u32) -> Event {
    Event::Message(packet(&ServerItemMove { to: ItemDragDrop::new(guid, location, bag_index) }))
}

fn swapped_message(guid: u64, at: ItemLocation, other: u64, other_at: ItemLocation) -> Event {
    Event::Message(packet(&ServerItemSwap {
        to: ItemDragDrop::new(guid, at.location, at.bag_index),
        from: ItemDragDrop::new(other, other_at.location, other_at.bag_index),
    }))
}

fn stack_message(guid: u64, stack_count: u32) -> Event {
    Event::Message(packet(&ServerItemStackCountUpdate { item_guid: guid, stack_count, reason: reason::NO_REASON }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::game_data::{FAMILY_BAG, ItemEntry};
    use starcore_protocol::messages::player::Item;

    pub(crate) const CHEST: u32 = 100;
    const OTHER_CHEST: u32 = 101;
    pub(crate) const POTION: u32 = 200;
    const BAG: u32 = 300;
    const SMALL_BAG: u32 = 301;
    const NOT_VALID: u64 = error::ITEM_NOT_VALID_FOR_SLOT;

    pub(crate) fn game() -> GameData {
        let mut game = GameData::default();
        // Chests (type 10) go to equipped slot 0, bags (type 30) to the bag slots 17 to 20 and 21 to 30.
        game.item_slots.extend([(10, 1), (30, 2)]);
        game.equipped_slot_flags.extend([(1, 1), (2, 0x7FFE_0000)]);
        game.item_family_flags.insert(3, FAMILY_BAG);
        let entry = |item2_type_id, item2_family_id, max_stack_count| ItemEntry {
            item2_type_id,
            item2_family_id,
            max_stack_count,
            item_display_id: 55,
            ..Default::default()
        };
        game.items.extend([
            (CHEST, entry(10, 1, 1)),
            (OTHER_CHEST, entry(10, 1, 1)),
            (POTION, entry(0, 0, 20)),
            (BAG, entry(30, 3, 8)),
            (SMALL_BAG, entry(30, 3, 4)),
        ]);
        game
    }

    pub(crate) fn item(id: u64, item_id: u32, location: u16, bag_index: u32, stack_count: u32) -> NewItem {
        NewItem { id, item_id, location, bag_index, stack_count, durability: 1.0, ..Default::default() }
    }

    pub(crate) fn at(location: u16, bag_index: u32) -> ItemLocation {
        ItemLocation { location, bag_index }
    }

    fn moved(guid: u64, location: u16, bag_index: u32) -> Event {
        moved_message(guid, location, bag_index)
    }

    fn swapped(guid: u64, guid_at: ItemLocation, other: u64, other_at: ItemLocation) -> Event {
        swapped_message(guid, guid_at, other, other_at)
    }

    fn stacked(guid: u64, stack_count: u32) -> Event {
        stack_message(guid, stack_count)
    }

    fn deleted(guid: u64) -> Event {
        Event::Message(packet(&ServerItemDelete { item_guid: guid, reason: reason::LOOT }))
    }

    fn added(item: &NewItem, update_reason: u8) -> Event {
        Event::Message(packet(&ServerItemAdd {
            item: InventoryItem { item: network_item(item), reason: update_reason },
        }))
    }

    fn refused(item_guid: u64, code: u64) -> Refusal {
        Refusal::Error { item_guid, code }
    }

    #[test]
    fn equipped_bags_widen_the_inventory_before_its_items_are_placed() {
        let game = game();
        // The bag has a higher id than the item in its slots, but the equipped bag goes first.
        let items = [
            item(1, POTION, 1, 20, 5),
            item(2, BAG, 0, 17, 1),
            item(3, POTION, 9, 0, 1),
            item(4, POTION, 1, 24, 1),
            item(5, 900, location::ABILITY, 0, 1),
            item(6, POTION, 1, 20, 1),
        ];
        let inventory = Inventory::load(&game, &items);
        assert_eq!(
            (inventory.capacity(location::INVENTORY), inventory.capacity(location::PLAYER_BANK)),
            (Some(24), Some(32))
        );
        assert_eq!(inventory.items().map(|i| i.id).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(
            inventory.stray.iter().map(|i| i.id).collect::<Vec<_>>(),
            [4, 6, 3],
            "outside the bag, taken, unknown bag"
        );
        assert!(inventory.changes().is_empty(), "neither the stray items nor the ability's are deleted");
        assert_eq!(inventory.equipped_by_id().iter().map(|i| i.id).collect::<Vec<_>>(), [2]);
        assert_eq!(
            network_item(&items[0]),
            Item {
                guid: 1,
                item2_id: POTION,
                location: at(1, 20),
                stack_count: 5,
                durability: 1.0,
                ..Default::default()
            }
        );
    }

    #[test]
    fn moving_within_a_bag_and_saving_the_change() {
        let game = game();
        let mut inventory = Inventory::load(&game, &[item(1, POTION, 1, 3, 5)]);
        assert_eq!(inventory.move_item(&game, at(1, 3), at(1, 5)).unwrap(), [moved(1, 1, 5)]);
        assert_eq!(inventory.changes(), ItemChanges { changed: vec![item(1, POTION, 1, 5, 5)], ..Default::default() });
        inventory.saved();
        assert!(inventory.changes().is_empty());

        assert_eq!(inventory.move_item(&game, at(1, 5), at(1, 16)), Err(refused(1, NOT_VALID)), "past the last slot");
        assert_eq!(inventory.move_item(&game, at(1, 5), at(7, 0)), Err(refused(1, NOT_VALID)), "unknown bag");
        assert_eq!(inventory.move_item(&game, at(1, 4), at(1, 6)), Err(Refusal::Invalid("no item there")));
        assert_eq!(inventory.move_item(&game, at(4, 0), at(1, 6)), Err(Refusal::Invalid("unknown bag")));
        assert_eq!(inventory.move_item(&game, at(1, 5), at(1, 5)), Ok(Vec::new()), "onto itself");
        assert!(inventory.changes().is_empty());
    }

    #[test]
    fn equipping_and_swapping_equipment() {
        let game = game();
        let mut inventory =
            Inventory::load(&game, &[item(1, CHEST, 1, 0, 1), item(2, OTHER_CHEST, 1, 1, 1), item(3, POTION, 1, 2, 5)]);
        assert_eq!(
            inventory.move_item(&game, at(1, 0), at(0, 0)).unwrap(),
            [Event::Equipped { bag_index: 0, item_id: CHEST }, moved(1, 0, 0)]
        );
        // Another chest takes its place: the first goes where the other was.
        assert_eq!(
            inventory.move_item(&game, at(1, 1), at(0, 0)).unwrap(),
            [
                Event::Unequipped { bag_index: 0, item_id: CHEST },
                Event::Equipped { bag_index: 0, item_id: OTHER_CHEST },
                swapped(2, at(0, 0), 1, at(1, 1)),
            ]
        );
        assert_eq!(inventory.move_item(&game, at(1, 2), at(0, 0)), Err(refused(3, NOT_VALID)), "a potion is not worn");
        assert_eq!(
            inventory.move_item(&game, at(0, 0), at(1, 2)),
            Err(refused(2, NOT_VALID)),
            "nor swapped for a chest"
        );
        assert_eq!(inventory.move_item(&game, at(1, 1), at(0, 1)), Err(refused(1, NOT_VALID)), "not the chest's slot");
        // Between two equipped slots, each item must fit the other's.
        let mut equipped = Inventory::load(&game, &[item(5, BAG, 0, 17, 1), item(6, CHEST, 0, 0, 1)]);
        assert_eq!(equipped.move_item(&game, at(0, 17), at(0, 0)), Err(refused(5, NOT_VALID)));
        assert_eq!(equipped.move_item(&game, at(0, 0), at(0, 17)), Err(refused(6, NOT_VALID)));
        assert_eq!(inventory.find(2).map(|i| (i.location, i.bag_index)), Some((0, 0)));
    }

    #[test]
    fn stacks_fill_and_an_emptied_stack_is_destroyed() {
        let game = game();
        let mut inventory =
            Inventory::load(&game, &[item(1, POTION, 1, 0, 15), item(2, POTION, 1, 1, 10), item(3, POTION, 1, 2, 3)]);
        // 10 onto 15: the stack is full at 20, 5 stay.
        assert_eq!(
            inventory.move_item(&game, at(1, 1), at(1, 0)).unwrap(),
            [stacked(1, 20), stacked(2, 5), swapped(2, at(1, 1), 1, at(1, 0))]
        );
        // 3 onto 5: nothing is left of the dropped stack.
        assert_eq!(
            inventory.move_item(&game, at(1, 2), at(1, 1)).unwrap(),
            [stacked(2, 8), deleted(3), swapped(3, at(LOCATION_NONE, 0), 2, at(1, 1))]
        );
        assert_eq!(
            inventory.changes(),
            ItemChanges {
                changed: vec![item(1, POTION, 1, 0, 20), item(2, POTION, 1, 1, 8)],
                deleted: vec![3],
                ..Default::default()
            }
        );
    }

    #[test]
    fn splitting_a_stack() {
        let game = game();
        let ids = Ids::after(0, 50);
        let mut inventory = Inventory::load(&game, &[item(1, POTION, 1, 0, 15), item(2, CHEST, 1, 1, 1)]);
        let new = item(51, POTION, 1, 9, 5);
        assert_eq!(
            inventory.split_item(&game, &ids, 1, at(1, 9), 5).unwrap(),
            [added(&new, reason::NO_REASON), stacked(1, 10)]
        );
        assert_eq!(
            inventory.changes(),
            ItemChanges { created: vec![new], changed: vec![item(1, POTION, 1, 0, 10)], ..Default::default() }
        );
        // Nothing, all of it, a chest, onto an item, past the bag.
        for (guid, to, count) in
            [(1, at(1, 10), 0), (1, at(1, 10), 10), (2, at(1, 10), 1), (1, at(1, 9), 1), (1, at(1, 16), 1)]
        {
            assert!(
                matches!(inventory.split_item(&game, &ids, guid, to, count), Err(Refusal::Invalid(_))),
                "{guid} {count}"
            );
        }
        assert_eq!(inventory.split_item(&game, &ids, 1, at(0, 0), 1), Err(refused(1, NOT_VALID)), "equipped");
        assert_eq!(ids.next_item(), 52, "no id spent on a refused split");
    }

    #[test]
    fn taking_a_bag_off_moves_what_was_in_its_slots() {
        let game = game();
        let mut items: Vec<NewItem> = (0..14).map(|i| item(10 + u64::from(i), POTION, 1, i, 1)).collect();
        items.extend([item(1, BAG, 0, 17, 1), item(2, POTION, 1, 22, 1), item(3, POTION, 1, 23, 2)]);

        // No room left for them: refused, nothing changes.
        let mut full = items.clone();
        full.extend([item(30, POTION, 1, 14, 1), item(31, POTION, 1, 15, 1)]);
        let mut inventory = Inventory::load(&game, &full);
        let before = inventory.clone();
        assert_eq!(inventory.delete_item(&game, at(0, 17)), Err(refused(1, error::ITEM_BAG_MUST_BE_EMPTY)));
        assert_eq!(inventory.move_item(&game, at(0, 17), at(0, 21)), Err(refused(1, error::ITEM_BAG_MUST_BE_EMPTY)));
        assert_eq!(inventory, before);

        // From the last slot down, to the first free slots.
        let mut inventory = Inventory::load(&game, &items);
        assert_eq!(
            inventory.delete_item(&game, at(0, 17)).unwrap(),
            [Event::Unequipped { bag_index: 17, item_id: BAG }, moved(3, 1, 14), moved(2, 1, 15), deleted(1)]
        );
        assert_eq!(inventory.capacity(location::INVENTORY), Some(16));
    }

    #[test]
    fn bags_moved_or_swapped_resize_the_inventory_and_the_bank() {
        let game = game();
        let mut inventory =
            Inventory::load(&game, &[item(1, BAG, 0, 17, 1), item(2, SMALL_BAG, 1, 0, 1), item(3, POTION, 1, 22, 1)]);
        // The small bag in place of the bag: 20 slots, the potion moves down to the first free one.
        assert_eq!(
            inventory.move_item(&game, at(1, 0), at(0, 17)).unwrap(),
            [
                Event::Unequipped { bag_index: 17, item_id: BAG },
                Event::Equipped { bag_index: 17, item_id: SMALL_BAG },
                moved(3, 1, 1),
                swapped(2, at(0, 17), 1, at(1, 0)),
            ]
        );
        assert_eq!(inventory.capacity(location::INVENTORY), Some(20));
        // To a bank bag slot: its slots go to the bank.
        assert_eq!(inventory.move_item(&game, at(0, 17), at(0, 21)).unwrap(), [moved(2, 0, 21)]);
        assert_eq!(
            (inventory.capacity(location::INVENTORY), inventory.capacity(location::PLAYER_BANK)),
            (Some(16), Some(36))
        );
        // A bag dropped into its own slots goes to the first free slot left.
        let mut inventory = Inventory::load(&game, &[item(1, BAG, 0, 17, 1)]);
        assert_eq!(
            inventory.move_item(&game, at(0, 17), at(1, 20)).unwrap(),
            [Event::Unequipped { bag_index: 17, item_id: BAG }, moved(1, 1, 0)]
        );
    }

    #[test]
    fn items_go_into_letters_and_come_out_of_them() {
        let game = game();
        let (one, two) = (item(1, POTION, 1, 0, 5), item(2, CHEST, 0, 0, 1));
        let mut inventory = Inventory::load(&game, &[one, two]);
        assert_eq!(
            inventory.take_out(1),
            Some((Event::Message(packet(&ServerItemDelete { item_guid: 1, reason: 0x31 })), one))
        );
        assert!(inventory.changes().is_empty(), "neither deleted nor changed: the letter has it");
        assert_eq!(inventory.take_out(1), None, "not there any more");
        assert_eq!(inventory.take_out(2), None, "equipped");

        let letter = NewItem { location: LOCATION_NONE, bag_index: 0, ..item(7, POTION, 1, 0, 3) };
        let events = inventory.put_in(letter).unwrap();
        let placed = item(7, POTION, 1, 0, 3);
        assert_eq!(events, [added(&placed, 0x31)]);
        let changes = inventory.changes();
        assert_eq!((changes.created, changes.changed), (vec![], vec![placed]), "the database has it, elsewhere");
        for id in 10..25 {
            inventory.put_in(item(id, CHEST, 1, 0, 1)).unwrap();
        }
        assert_eq!(inventory.put_in(item(25, CHEST, 1, 0, 1)), None, "full");
    }

    #[test]
    fn created_items_fill_stacks_then_free_slots() {
        let game = game();
        let ids = Ids::after(0, 50);
        let mut inventory = Inventory::load(&game, &[item(1, POTION, 1, 0, 15), item(2, CHEST, 1, 1, 1)]);
        let mut events = Vec::new();
        let potions =
            Creation { bag: location::INVENTORY, item_id: POTION, count: 30, charges: 0, reason: reason::CHEAT };
        assert_eq!(inventory.create_item(&game, &ids, potions, &mut events), 0);
        let update = ServerItemStackCountUpdate { item_guid: 1, stack_count: 20, reason: reason::CHEAT };
        assert_eq!(
            events,
            [
                Event::Message(packet(&update)),
                added(&item(51, POTION, 1, 2, 20), reason::CHEAT),
                added(&item(52, POTION, 1, 3, 5), reason::CHEAT),
            ]
        );
        // 12 slots left for 20 chests.
        let mut events = Vec::new();
        let chests = Creation { item_id: CHEST, count: 20, ..potions };
        assert_eq!(inventory.create_item(&game, &ids, chests, &mut events), 8);
        assert_eq!(events.len(), 12);
        assert_eq!(inventory.items().count(), 16);
        // Into an equipped slot: the item's own, and a bag widens the inventory.
        let mut events = Vec::new();
        let bag = Creation { bag: location::EQUIPPED, item_id: BAG, count: 1, ..potions };
        assert_eq!(inventory.create_item(&game, &ids, bag, &mut events), 0);
        assert_eq!(events[0], Event::Equipped { bag_index: 17, item_id: BAG });
        assert_eq!(inventory.capacity(location::INVENTORY), Some(24));
    }
}
