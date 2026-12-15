//! What the player's inventory operations change on the player, and who is told: the item messages go to its client;
//! an item equipped or taken off recalculates the properties it gives and changes the player's looks, which the
//! player and those who see it are told (NexusForever's `WorldEntity.Update` sends the visual update, then the property
//! update, on the next tick; StarCore sends them right after the operation).
//!
//! As NexusForever's `DependantStatBalance`, a maximum health or shield brought under the current value brings the
//! value down to it: those who see the player get a `ServerEntityHealthUpdate` (not the player itself, as with
//! NexusForever), everyone a shield stat update.

use crate::character_create::Ids;
use crate::game_data::GameData;
use crate::inventory::{Creation, Event, Refusal};
use crate::player::{PROPERTY_BASE_HEALTH, PROPERTY_SHIELD_CAPACITY_MAX, PlayerState, packet, stat};
use starcore_protocol::messages::entity::{
    PropertyValue, ServerEntityHealthUpdate, ServerEntityPropertiesUpdate, ServerEntityStatUpdateInteger,
    ServerEntityVisualUpdate,
};
use starcore_protocol::messages::item::{ServerItemError, error};
use starcore_protocol::messages::player::ItemLocation;

/// What an operation sends.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    /// To the player's client, in order.
    pub to_self: Vec<Vec<u8>>,
    /// To those who see the player, in order.
    pub to_others: Vec<Vec<u8>>,
    /// Whether the player's entity (looks, properties, health or shield) changed: new viewers must get the new one.
    pub entity_changed: bool,
}

impl Outcome {
    pub(crate) fn everyone(&mut self, message: Vec<u8>) {
        self.to_others.push(message.clone());
        self.to_self.push(message);
    }
}

impl PlayerState {
    /// `ClientItemMove`.
    pub fn move_item(&mut self, game: &GameData, guid: u32, from: ItemLocation, to: ItemLocation) -> Outcome {
        let result = self.inventory.move_item(game, from, to);
        self.conclude(game, guid, result)
    }

    /// `ClientItemSplit`.
    pub fn split_item(
        &mut self,
        game: &GameData,
        ids: &Ids,
        guid: u32,
        item_guid: u64,
        to: ItemLocation,
        count: u32,
    ) -> Outcome {
        let result = self.inventory.split_item(game, ids, item_guid, to, count);
        self.conclude(game, guid, result)
    }

    /// `ClientItemDelete`.
    pub fn delete_item(&mut self, game: &GameData, guid: u32, from: ItemLocation) -> Outcome {
        let result = self.inventory.delete_item(game, from);
        self.conclude(game, guid, result)
    }

    /// `Inventory.ItemCreate` (the `item add` command): `ItemInventoryFull` when the bag cannot take everything.
    pub fn create_item(&mut self, game: &GameData, ids: &Ids, guid: u32, creation: Creation) -> Outcome {
        let mut events = Vec::new();
        let left = self.inventory.create_item(game, ids, creation, &mut events);
        if left > 0 {
            events.push(Event::Message(packet(&ServerItemError {
                item_guid: 0,
                error_code: error::ITEM_INVENTORY_FULL,
            })));
        }
        self.apply(game, guid, events)
    }

    fn conclude(&mut self, game: &GameData, guid: u32, result: Result<Vec<Event>, Refusal>) -> Outcome {
        match result {
            Ok(events) => self.apply(game, guid, events),
            Err(Refusal::Error { item_guid, code }) => Outcome {
                to_self: vec![packet(&ServerItemError { item_guid, error_code: code })],
                ..Default::default()
            },
            Err(Refusal::Invalid(reason)) => {
                // NexusForever throws (`InvalidPacketValueException`): nothing is answered.
                tracing::debug!(reason, "inventory request refused");
                Outcome::default()
            }
        }
    }

    /// Turns an operation's events into messages, updating properties and looks on the way.
    pub(crate) fn apply(&mut self, game: &GameData, guid: u32, events: Vec<Event>) -> Outcome {
        let mut outcome = Outcome::default();
        // `WorldEntity.dirtyProperties`, in the order they changed.
        let mut changed: Vec<u8> = Vec::new();
        let mut looks_changed = false;
        for event in events {
            let recalculated = match event {
                Event::Message(message) => {
                    outcome.to_self.push(message);
                    continue;
                }
                Event::Unequipped { bag_index, item_id } => {
                    // `RemoveItem`: the properties go first, the look after the item left its bag.
                    let recalculated = self.unequip_properties(game, item_id);
                    looks_changed |= self.hide_item(game, bag_index, item_id);
                    recalculated
                }
                Event::Equipped { bag_index, item_id } => {
                    let recalculated = self.equip_properties(game, item_id);
                    looks_changed |= self.show_item(game, bag_index, item_id);
                    recalculated
                }
            };
            for (property, value) in recalculated {
                if !changed.contains(&property) {
                    changed.push(property);
                }
                self.balance(guid, property, value, &mut outcome);
            }
        }
        if looks_changed {
            let character = &self.details.character;
            outcome.everyone(packet(&ServerEntityVisualUpdate {
                unit_id: guid,
                race: character.race,
                sex: character.sex,
                item_visuals: self.visuals.values().cloned().collect(),
                ..Default::default()
            }));
        }
        if !changed.is_empty() {
            let properties: Vec<PropertyValue> = changed
                .iter()
                .filter_map(|&property| self.properties.iter().find(|p| p.property == property).copied())
                .collect();
            outcome.everyone(packet(&ServerEntityPropertiesUpdate { unit_id: guid, properties }));
        }
        outcome.entity_changed |= looks_changed || !changed.is_empty();
        outcome
    }

    /// `WorldEntity.DependantStatBalance`, once the player is in the world.
    fn balance(&mut self, guid: u32, property: u8, value: f32, outcome: &mut Outcome) {
        if property == PROPERTY_BASE_HEALTH
            && let Some(health) = self.stat(stat::HEALTH)
            && value < health
        {
            // `Health = MaxHealth`.
            let health = value as u32;
            self.set_stat_value(stat::HEALTH, health as f32);
            outcome.to_others.push(packet(&ServerEntityHealthUpdate { unit_id: guid, health, unknown0: false }));
            outcome.entity_changed = true;
        }
        if property == PROPERTY_SHIELD_CAPACITY_MAX
            && let Some(shield) = self.stat(stat::SHIELD)
            && value < shield
        {
            let shield = value as u32;
            self.set_stat_value(stat::SHIELD, shield as f32);
            outcome.everyone(packet(&ServerEntityStatUpdateInteger {
                unit_id: guid,
                stat: stat::SHIELD,
                value: shield,
            }));
            outcome.entity_changed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::{GameFormula, SlotModifiers, UnitProperty};
    use crate::inventory::tests::{CHEST, POTION, at, game, item};
    use starcore_database::{CharacterDetails, NewCharacter};
    use starcore_protocol::messages::item::{ItemDragDrop, ServerItemMove};
    use starcore_protocol::messages::world::ItemVisual;

    const GUID: u32 = 7;

    /// The chest gives 50 maximum health (and zero ratings and armor).
    fn armory() -> GameData {
        let mut game = game();
        game.items.get_mut(&CHEST).unwrap().power_level = 30;
        game.slot_modifiers.insert(1, SlotModifiers { armor: 1.0, item_level: 1.0 });
        game.game_formulas
            .insert(67, GameFormula { datafloat0: 10.0, datafloat02: 1.0, datafloat03: 2.0, ..Default::default() });
        game.unit_properties.insert(7, UnitProperty { default_value: 100.0, ..Default::default() });
        game
    }

    fn player(game: &GameData) -> PlayerState {
        let details = CharacterDetails {
            character: NewCharacter {
                race: 4,
                sex: 1,
                stats: vec![(stat::HEALTH, 200.0), (stat::SHIELD, 30.0)],
                items: vec![item(1, CHEST, 0, 0, 1), item(2, POTION, 1, 0, 5)],
                appearance: vec![(100, 7)],
                ..Default::default()
            },
            active_costume_index: -1,
            ..Default::default()
        };
        PlayerState::new(game, &[], details, &Ids::after(0, 99))
    }

    fn looks(visuals: &[(u8, u16)]) -> Vec<u8> {
        packet(&ServerEntityVisualUpdate {
            unit_id: GUID,
            race: 4,
            sex: 1,
            item_visuals: visuals
                .iter()
                .map(|&(slot, display_id)| ItemVisual { slot, display_id, ..Default::default() })
                .collect(),
            ..Default::default()
        })
    }

    fn properties(health: f32) -> Vec<u8> {
        let value = |property, base_value, value| PropertyValue { property, base_value, value };
        packet(&ServerEntityPropertiesUpdate {
            unit_id: GUID,
            properties: vec![value(7, 100.0, health), value(35, 0.0, 0.0), value(36, 0.0, 0.0), value(42, 0.0, 0.0)],
        })
    }

    fn moved(guid: u64, location: u16, bag_index: u32) -> Vec<u8> {
        packet(&ServerItemMove { to: ItemDragDrop::new(guid, location, bag_index) })
    }

    #[test]
    fn equipped_items_add_their_properties_and_looks() {
        let game = armory();
        let mut player = player(&game);
        assert_eq!(player.property(7), Some(150.0));
        assert_eq!(player.stat(stat::HEALTH), Some(150.0), "no more than the maximum, the chest's 50 included");
        let shown: Vec<(u8, u16)> = player.visuals.values().map(|v| (v.slot, v.display_id)).collect();
        assert_eq!(shown, [(1, 55), (100, 7)]);

        // Taken off: maximum health back to 100, and health with it.
        let outcome = player.move_item(&game, GUID, at(0, 0), at(1, 1));
        let health = packet(&ServerEntityHealthUpdate { unit_id: GUID, health: 100, unknown0: false });
        assert_eq!(outcome.to_self, [moved(1, 1, 1), looks(&[(100, 7)]), properties(100.0)]);
        assert_eq!(outcome.to_others, [health, looks(&[(100, 7)]), properties(100.0)]);
        assert!(outcome.entity_changed);
        assert_eq!((player.property(7), player.stat(stat::HEALTH)), (Some(100.0), Some(100.0)));

        // Worn again: health stays.
        let outcome = player.move_item(&game, GUID, at(1, 1), at(0, 0));
        assert_eq!(outcome.to_self, [moved(1, 0, 0), looks(&[(1, 55), (100, 7)]), properties(150.0)]);
        assert_eq!(outcome.to_others, [looks(&[(1, 55), (100, 7)]), properties(150.0)]);
        assert_eq!((player.property(7), player.stat(stat::HEALTH)), (Some(150.0), Some(100.0)));
        let entity = player.entity(GUID, 1);
        assert_eq!(entity.visible_items.len(), 2);
    }

    #[test]
    fn refusals_answer_only_the_player() {
        let game = armory();
        let mut player = player(&game);
        let outcome = player.move_item(&game, GUID, at(1, 0), at(0, 0));
        let error = packet(&ServerItemError { item_guid: 2, error_code: error::ITEM_NOT_VALID_FOR_SLOT });
        assert_eq!(outcome, Outcome { to_self: vec![error], ..Default::default() });
        assert_eq!(player.move_item(&game, GUID, at(1, 9), at(1, 10)), Outcome::default(), "nothing there");
        // Moving the potion changes nothing on the player.
        let outcome = player.move_item(&game, GUID, at(1, 0), at(1, 3));
        assert_eq!(outcome, Outcome { to_self: vec![moved(2, 1, 3)], ..Default::default() });
    }

    #[test]
    fn a_lower_shield_capacity_lowers_the_shield_for_everyone() {
        let mut game = armory();
        game.unit_properties.insert(41, UnitProperty { default_value: 50.0, ..Default::default() });
        let mut player = player(&game);
        assert_eq!(player.stat(stat::SHIELD), Some(30.0));
        let mut outcome = Outcome::default();
        player.balance(GUID, PROPERTY_SHIELD_CAPACITY_MAX, 12.5, &mut outcome);
        let shield = packet(&ServerEntityStatUpdateInteger { unit_id: GUID, stat: stat::SHIELD, value: 12 });
        assert_eq!(outcome.to_self, outcome.to_others);
        assert_eq!(outcome.to_others, [shield]);
        assert_eq!(player.stat(stat::SHIELD), Some(12.0));
    }

    #[test]
    fn created_items_reach_the_player_and_a_full_bag_says_so() {
        let game = armory();
        let mut player = player(&game);
        let ids = Ids::after(0, 99);
        let chests = Creation { bag: 1, item_id: CHEST, count: 16, charges: 0, reason: 4 };
        let outcome = player.create_item(&game, &ids, GUID, chests);
        assert_eq!(outcome.to_self.len(), 16, "15 free slots, then the error");
        let full = packet(&ServerItemError { item_guid: 0, error_code: error::ITEM_INVENTORY_FULL });
        assert_eq!(outcome.to_self.last(), Some(&full));
        assert!(outcome.to_others.is_empty());
    }
}
