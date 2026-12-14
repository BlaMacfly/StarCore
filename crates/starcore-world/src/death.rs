//! A player's death and resurrection (NexusForever's `Player.OnDeath`, `GhostEntity` and `ResurrectionManager`): the
//! dead player's ghost, which its client moves instead of the body, and waking up where the body lies.
//!
//! Deliberate differences with NexusForever:
//! - Only waking here is offered, free and at once, as NexusForever offers it outside instances; NexusForever's
//!   holocrypts and resurrection spells come later.
//! - The ghost's movement reaches those who see it but its owner; NexusForever's `MovementManager` sends it back to
//!   the owner too.

use crate::combat::put_stat;
use crate::entities::Spawn;
use crate::game_data::GameData;
use crate::player::{PROPERTY_BASE_HEALTH, packet, stat};
use crate::players::{Movement, State, shared};
use starcore_protocol::messages::entity::{
    EntityCommand, EntityModel, GhostEntityModel, PropertyValue, ServerEntityCreate, ServerMovementControl, StatData,
    StatValue,
};
use starcore_protocol::messages::player::{ServerResurrectionShow, resurrection_type};

/// `EntityCreateFlag.UseDefaultBirthSequence`.
const CREATE_FLAG_USE_DEFAULT_BIRTH_SEQUENCE: u8 = 0x01;
/// A ghost's health and base health: "sniffs showed" (NexusForever's `GhostEntity`).
const GHOST_HEALTH: u32 = 101;
/// `Player.SetControl`'s ticket.
const CONTROL_TICKET: u32 = 1;
/// `ResurrectionManager.ShowResurrection` outside instances: waking here, or with a service token.
const REZ_FLAGS: u8 = resurrection_type::WAKE_HERE | resurrection_type::WAKE_HERE_SERVICE_TOKEN;

/// A dead player's ghost.
#[derive(Debug, Clone)]
pub struct Ghost {
    pub owner: u32,
    pub world_id: u16,
    pub movement: Movement,
}

/// `GhostEntity.Initialise`: the owner's looks, names and factions, 101 health.
fn ghost_entity(owner: &ServerEntityCreate) -> ServerEntityCreate {
    let mut model = GhostEntityModel::default();
    if let EntityModel::Player(player) = &owner.model {
        model.name.clone_from(&player.name);
        model.race = player.race;
        model.class = player.class;
        model.sex = player.sex;
        model.guild_name.clone_from(&player.guild_name);
        model.guild_type = player.guild_type;
        model.guild_ids.clone_from(&player.guild_ids);
        model.title = player.title;
    }
    let level = owner.stats.iter().find(|s| s.stat == stat::LEVEL).map_or(StatData::Integer(1), |s| s.value);
    let health = GHOST_HEALTH as f32;
    ServerEntityCreate {
        model: EntityModel::Ghost(model),
        create_flags: CREATE_FLAG_USE_DEFAULT_BIRTH_SEQUENCE,
        stats: vec![
            StatValue { stat: stat::HEALTH, value: StatData::Integer(GHOST_HEALTH) },
            StatValue { stat: stat::LEVEL, value: level },
            StatValue { stat: stat::SHEATHED, value: StatData::Integer(1) },
        ],
        properties: vec![PropertyValue { property: PROPERTY_BASE_HEALTH, base_value: health, value: health }],
        visible_items: owner.visible_items.clone(),
        faction1: owner.faction1,
        faction2: owner.faction2,
        ..Default::default()
    }
}

impl State {
    /// `Player.OnDeath`, after `UnitEntity.OnDeath`: a ghost rises where the player fell, which the player controls,
    /// and the player is shown how to come back.
    pub(crate) fn player_died(&mut self, guid: u32) {
        let Some(player) = self.players.get(&guid) else { return };
        let (world_id, position, rotation) = (player.world_id, player.movement.position, player.movement.rotation);
        let entity = ghost_entity(&player.entity);
        let ghost = self.next_guid();
        // A world without entities from the database has none to keep the ghost with yet.
        self.worlds.entry(world_id).or_default().add(ghost, Spawn::made(position, rotation, entity));
        self.ghosts.insert(ghost, Ghost { owner: guid, world_id, movement: Movement::new(position, rotation) });
        if let Some(player) = self.players.get_mut(&guid) {
            player.control = Some(ghost);
        }
        // `Map.EnqueueAdd`: those around see the ghost, its owner first of all.
        self.entity_moved(world_id, ghost);
        // `GhostEntity.OnAddToMap`: `SetControl`, then `ShowResurrection`.
        let control = ServerMovementControl { ticket: CONTROL_TICKET, immediate: true, unit_id: ghost };
        self.send_to(guid, &shared(packet(&control)));
        if let Some(player) = self.players.get_mut(&guid) {
            player.rez_flags = REZ_FLAGS;
        }
        let show =
            ServerResurrectionShow { ghost_id: ghost, dead: true, show_rez_flags: REZ_FLAGS, ..Default::default() };
        self.send_to(guid, &shared(packet(&show)));
    }

    /// `ClientEntityCommandHandler` for the ghost a dead player controls.
    pub(crate) fn move_ghost(&mut self, owner: u32, ghost: u32, commands: &[EntityCommand]) {
        let Some(state) = self.ghosts.get_mut(&ghost) else { return };
        let mut changed = false;
        for command in commands {
            changed |= state.movement.apply(command);
        }
        if !changed {
            return;
        }
        let (world_id, position, rotation) = (state.world_id, state.movement.position, state.movement.rotation);
        let commands = state.movement.commands();
        let Some(world) = self.worlds.get_mut(&world_id) else { return };
        world.relocate(ghost, position, rotation);
        world.set_commands(ghost, Some(commands));
        self.send_entity_commands(world_id, ghost, false, owner);
        self.entity_moved(world_id, ghost);
    }

    /// `ResurrectionManager.Resurrect`: only waking here is offered, and only while dead.
    pub(crate) fn resurrect(&mut self, game: &GameData, guid: u32, rez_type: u32) {
        let Some(player) = self.players.get(&guid) else { return };
        if self.is_alive(guid) || rez_type == u32::from(resurrection_type::NONE) {
            return;
        }
        // `CanWakeHere`; waking with a service token fails while waking here is offered.
        if rez_type != u32::from(resurrection_type::WAKE_HERE) || player.rez_flags & resurrection_type::WAKE_HERE == 0 {
            tracing::debug!(guid, rez_type, "resurrection refused");
            return;
        }
        if let Some(player) = self.players.get_mut(&guid) {
            player.rez_flags = 0;
        }
        let max_health = self.combatant(guid).map_or(0, |c| c.max_health());
        self.modify_health(game, guid, max_health / 2, true);
        self.set_shield(guid, 0);
    }

    /// `Player.OnResurrection`: everyone sees it alive, and its ghost goes.
    pub(crate) fn on_resurrection(&mut self, guid: u32) {
        if let Some(unit) = self.units.get_mut(&guid) {
            unit.dead = false;
            unit.died = None;
        }
        let health = self.health(guid);
        let message = starcore_protocol::messages::combat::ServerEntityDeathState {
            unit_id: guid,
            dead: false,
            reason: 0,
            rez_health: health,
        };
        self.send_to_viewers(guid, packet(&message), true);
        self.remove_control_unit(guid);
    }

    /// `Player.RemoveControlUnit`: the ghost leaves the world and the player controls itself again.
    fn remove_control_unit(&mut self, guid: u32) {
        if !self.remove_ghost(guid) {
            return;
        }
        let control = ServerMovementControl { ticket: CONTROL_TICKET, immediate: true, unit_id: guid };
        self.send_to(guid, &shared(packet(&control)));
    }

    /// Takes a player's ghost out of the world, if it has one. Returns whether it had.
    pub(crate) fn remove_ghost(&mut self, owner: u32) -> bool {
        let Some(ghost) = self.players.get_mut(&owner).and_then(|p| p.control.take()) else { return false };
        let Some(state) = self.ghosts.remove(&ghost) else { return false };
        let viewers = self.viewers(ghost);
        for viewer in viewers {
            self.hide_entity(viewer, ghost);
        }
        if let Some(world) = self.worlds.get_mut(&state.world_id) {
            world.remove(ghost);
        }
        true
    }

    /// A player's health and shield no higher than its maximums, without a message: its connection told whom to
    /// tell (`equipment::balance`).
    pub(crate) fn cap_vitals(&mut self, guid: u32) {
        let Some((max_health, max_shield)) = self.combatant(guid).map(|c| (c.max_health(), c.max_shield())) else {
            return;
        };
        let (health, shield) = (self.health(guid), self.shield(guid));
        let Some(player) = self.players.get_mut(&guid) else { return };
        if health > max_health {
            put_stat(&mut player.entity.stats, stat::HEALTH, StatData::Integer(max_health));
        }
        if shield > max_shield {
            put_stat(&mut player.entity.stats, stat::SHIELD, StatData::Integer(max_shield));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_protocol::messages::entity::PlayerEntityModel;
    use starcore_protocol::messages::world::ItemVisual;

    #[test]
    fn ghosts_look_like_their_owner() {
        let owner = ServerEntityCreate {
            guid: 5,
            model: EntityModel::Player(PlayerEntityModel {
                id: 41,
                name: "Étoile".into(),
                race: 4,
                class: 5,
                sex: 1,
                guild_name: "Nexus".into(),
                guild_type: 1,
                title: 7,
                ..Default::default()
            }),
            stats: vec![
                StatValue { stat: stat::HEALTH, value: StatData::Integer(0) },
                StatValue { stat: stat::LEVEL, value: StatData::Integer(12) },
            ],
            visible_items: vec![ItemVisual { slot: 1, display_id: 9, ..Default::default() }],
            faction1: 166,
            faction2: 166,
            ..Default::default()
        };
        let ghost = ghost_entity(&owner);
        let EntityModel::Ghost(model) = &ghost.model else { panic!("{:?}", ghost.model) };
        assert_eq!(
            (model.id, model.name.as_str(), model.race, model.class, model.sex, model.title),
            (0, "Étoile", 4, 5, 1, 7)
        );
        assert_eq!((model.guild_name.as_str(), model.guild_type), ("Nexus", 1));
        assert_eq!(ghost.create_flags, CREATE_FLAG_USE_DEFAULT_BIRTH_SEQUENCE);
        assert_eq!(
            ghost.stats,
            [
                StatValue { stat: stat::HEALTH, value: StatData::Integer(101) },
                StatValue { stat: stat::LEVEL, value: StatData::Integer(12) },
                StatValue { stat: stat::SHEATHED, value: StatData::Integer(1) },
            ]
        );
        assert_eq!(ghost.properties, [PropertyValue { property: 7, base_value: 101.0, value: 101.0 }]);
        assert_eq!((ghost.faction1, ghost.faction2, ghost.visible_items.len()), (166, 166, 1));
    }
}
