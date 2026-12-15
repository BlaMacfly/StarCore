//! What creatures do in combat: StarCore's own behaviour, in the manner of TrinityCore, since NexusForever's creatures
//! stand still and never fight back.
//!
//! - A hostile creature attacks a living player that comes near: 15 metres, a metre more for each level the creature
//!   has above the player and a metre less for each level below, between 5 and 25 metres.
//! - A creature in combat goes for the enemy it hates most, runs to it and hits it in melee with its auto attack
//!   (`Spell4` 5649, five metres, every two seconds) through NexusForever's damage formulas.
//! - Dragged more than 40 metres from where it spawned, or left without an enemy, it goes back, fighting nobody on the
//!   way, and is whole again once there.
//!
//! Creatures run along straight paths, on the ground of the base map where it has one. The client is sent the path
//! (`SetPositionPath`), and the server follows it at the same speed: where the creature stands is where its attacks
//! and telegraphs start, and who sees it.

use crate::combat::UnitKind;
use crate::entities::WorldEntities;
use crate::game_data::GameData;
use crate::player::{packet, stat};
use crate::players::{State, shared};
use crate::spell::CastRequest;
use crate::spell_data::Disposition;
use starcore_protocol::messages::entity::{EntityCommand, PackedF32, PositionPath, ServerEntityCommand, entity_type};
use std::collections::HashMap;
use std::f32::consts::PI;
use std::time::{Duration, Instant};

/// How often creatures look around and decide.
pub const AI_INTERVAL: Duration = Duration::from_millis(250);
/// The auto attack creatures hit with (`Spell4` 5649: "Creature Auto Attack", cast at once, five metres).
pub const AUTO_ATTACK: u32 = 5649;
/// The reach of the auto attack (`targetMaxRange`).
pub const ATTACK_RANGE: f32 = 5.0;
/// Time between two auto attacks.
const ATTACK_INTERVAL: Duration = Duration::from_secs(2);
/// The aggro range against a player of the same level, and its bounds.
const AGGRO_RANGE: f32 = 15.0;
const AGGRO_RANGE_MIN: f32 = 5.0;
const AGGRO_RANGE_MAX: f32 = 25.0;
/// How far from its spawn place a creature follows its enemies.
pub const LEASH_RANGE: f32 = 40.0;
/// Running speed, as NexusForever's `MovementManager.Follow`.
const RUN_SPEED: f32 = 8.0;
/// The length of a path's segments.
const PATH_STEP: f32 = 2.0;
/// A creature runs to this share of its reach, to keep hitting a target that moves a little.
const CHASE_SHARE: f32 = 0.6;
/// How far its target moves before a running creature changes its path.
const REPLAN_DISTANCE: f32 = 1.5;
/// The ground of the base map is used when it is this close to the straight line (not under a bridge).
const GROUND_TOLERANCE: f32 = 4.0;
/// `EntityState.Move`: the running animation.
const STATE_MOVE: u32 = 0x02;

/// A creature that fought, until it is back where it spawned.
#[derive(Debug, Clone)]
pub struct Brain {
    pub home: [f32; 3],
    pub home_rotation: [f32; 3],
    /// Going back, fighting nobody.
    pub evading: bool,
    pub motion: Option<Motion>,
    pub next_attack: Option<Instant>,
}

/// A run along a path.
#[derive(Debug, Clone)]
pub struct Motion {
    pub path: Vec<[f32; 3]>,
    pub started: Instant,
    /// Where it runs to: its target's place when the path was made, or its spawn place.
    pub goal: [f32; 3],
    /// The unit it faces while running.
    pub facing: Option<u32>,
}

impl Motion {
    /// Where the creature is along the path, and whether it reached the end.
    fn at(&self, now: Instant) -> ([f32; 3], usize, bool) {
        let mut left = now.saturating_duration_since(self.started).as_secs_f32() * RUN_SPEED;
        for (index, pair) in self.path.windows(2).enumerate() {
            let length = distance3(pair[0], pair[1]);
            if left < length {
                let t = if length > 0.0 { left / length } else { 1.0 };
                return (lerp(pair[0], pair[1], t), index + 1, false);
            }
            left -= length;
        }
        (*self.path.last().unwrap_or(&[0.0; 3]), self.path.len(), true)
    }
}

fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt()
}

/// On the ground, as NexusForever measures ranges for spells.
pub(crate) fn ground_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The yaw that faces `to` from `from` (yaw 0 looks along -z).
fn facing(from: [f32; 3], to: [f32; 3]) -> f32 {
    let mut yaw = (from[2] - to[2]).atan2(to[0] - from[0]) - PI / 2.0;
    if yaw < -PI {
        yaw += 2.0 * PI;
    }
    yaw
}

/// The aggro range of a creature against a player.
pub fn aggro_range(creature_level: u32, player_level: u32) -> f32 {
    (AGGRO_RANGE + creature_level as f32 - player_level as f32).clamp(AGGRO_RANGE_MIN, AGGRO_RANGE_MAX)
}

/// A straight path from `from` to `to` in [`PATH_STEP`] segments, on the ground where the map has one near the line.
fn plan(world: &WorldEntities, from: [f32; 3], to: [f32; 3]) -> Vec<[f32; 3]> {
    let steps = (ground_distance(from, to) / PATH_STEP).ceil().max(1.0) as usize;
    let mut path = vec![from];
    for step in 1..=steps {
        let mut point = lerp(from, to, step as f32 / steps as f32);
        if let Some(ground) = world.ground(point)
            && (ground - point[1]).abs() <= GROUND_TOLERANCE
        {
            point[1] = ground;
        }
        path.push(point);
    }
    path
}

/// A creature's movement commands, one per group: running along a path or standing, facing a unit or a way.
fn commands(position: EntityCommand, rotation: EntityCommand, running: bool) -> Vec<EntityCommand> {
    vec![
        EntityCommand::SetPlatform { unit_id: 0 },
        position,
        EntityCommand::SetVelocityDefaults { blend: false },
        EntityCommand::SetMoveDefaults { blend: false },
        rotation,
        EntityCommand::SetScale { scale: PackedF32(1.0), blend: false },
        if running {
            EntityCommand::SetState { state: STATE_MOVE }
        } else {
            EntityCommand::SetStateDefault { strafe: false }
        },
        EntityCommand::SetModeDefault { unused: false },
    ]
}

fn path_command(path: &[[f32; 3]]) -> EntityCommand {
    EntityCommand::SetPositionPath(PositionPath {
        positions: path.to_vec(),
        speed: RUN_SPEED,
        spline_type: 0,
        spline_mode: 0,
        offset: 0,
        blend: false,
    })
}

fn rotation_command(face: Option<u32>, rotation: [f32; 3]) -> EntityCommand {
    match face {
        Some(unit_id) => EntityCommand::SetRotationFaceUnit { unit_id, blend: false },
        None => EntityCommand::SetRotation { rotation, blend: false },
    }
}

impl State {
    /// Whether a creature is going back to its spawn place.
    pub(crate) fn is_evading(&self, guid: u32) -> bool {
        self.brains.get(&guid).is_some_and(|b| b.evading)
    }

    /// The creatures' update: they move along their paths, the hostile ones attack the players that come near, and
    /// those in combat fight or go back.
    pub(crate) fn update_creatures(&mut self, game: &GameData, now: Instant) {
        self.advance_motions(now);
        self.aggro(game);
        let mut fighting: Vec<u32> = self
            .units
            .iter()
            .filter(|&(guid, unit)| {
                !self.players.contains_key(guid) && (unit.in_combat || self.brains.contains_key(guid))
            })
            .map(|(&guid, _)| guid)
            .collect();
        fighting.sort_unstable();
        for guid in fighting {
            self.think(game, guid, now);
        }
    }

    /// Hostile creatures that stand idle attack the living players within their aggro range.
    fn aggro(&mut self, game: &GameData) {
        let mut players: Vec<(u32, u16, [f32; 3])> =
            self.players.iter().map(|(&guid, p)| (guid, p.world_id, p.movement.position)).collect();
        players.sort_unstable_by_key(|&(guid, ..)| guid);
        for (player, world_id, position) in players {
            if !self.is_alive(player) {
                continue;
            }
            let Some(world) = self.worlds.get(&world_id) else { continue };
            let mut near: Vec<u32> = world.in_range(position, AGGRO_RANGE_MAX).into_iter().collect();
            near.sort_unstable();
            let player_level = self.stat(player, stat::LEVEL).unwrap_or(1);
            for creature in near {
                if self.kind(creature) != Some(UnitKind::Entity(entity_type::NON_PLAYER))
                    || !self.is_alive(creature)
                    || self.is_evading(creature)
                    || self.units.get(&creature).is_some_and(|u| u.in_combat)
                    || !self.sees(player, creature)
                {
                    continue;
                }
                let (Some(own), Some(other)) = (self.faction(creature), self.faction(player)) else { continue };
                if game.spells.factions.disposition(u32::from(own), u32::from(other)) != Disposition::Hostile {
                    continue;
                }
                let Some((place, _)) = self.place(creature) else { continue };
                let creature_level = self.stat(creature, stat::LEVEL).unwrap_or(1);
                if ground_distance(place, position) < aggro_range(creature_level, player_level) {
                    self.update_threat(creature, player, 1);
                }
            }
        }
    }

    /// A creature in combat, or going back.
    fn think(&mut self, game: &GameData, guid: u32, now: Instant) {
        if !self.is_alive(guid) {
            return;
        }
        let Some(world_id) = self.world_of(guid) else { return };
        let Some((position, rotation)) = self.worlds.get(&world_id).and_then(|w| w.place(guid)) else { return };
        let brain = self.brains.entry(guid).or_insert_with(|| Brain {
            home: position,
            home_rotation: rotation,
            evading: false,
            motion: None,
            next_attack: None,
        });
        if brain.evading {
            return;
        }
        let home = brain.home;
        let target = self.most_hated(guid);
        let Some(target) = target.filter(|_| ground_distance(position, home) <= LEASH_RANGE) else {
            self.evade(guid, world_id, now);
            return;
        };
        if self.units.get(&guid).and_then(|u| u.target) != Some(target) {
            self.set_target(guid, Some(target));
        }
        let Some((target_position, _)) = self.place(target) else { return };
        if ground_distance(position, target_position) > ATTACK_RANGE {
            let replan =
                self.brains.get(&guid).and_then(|b| b.motion.as_ref()).is_none_or(|m| {
                    m.facing != Some(target) || ground_distance(m.goal, target_position) > REPLAN_DISTANCE
                });
            if replan {
                let toward = ground_distance(position, target_position);
                let share = 1.0 - (ATTACK_RANGE * CHASE_SHARE / toward).min(1.0);
                let end = lerp(position, target_position, share);
                self.run(guid, world_id, position, end, target_position, Some(target), now);
            }
            return;
        }
        if self.brains.get(&guid).is_some_and(|b| b.motion.is_some()) {
            self.stop(guid, world_id, Some(target));
        }
        // Face the target, for the telegraphs the attack may have.
        if let Some(world) = self.worlds.get_mut(&world_id) {
            world.relocate(guid, position, [facing(position, target_position), rotation[1], rotation[2]]);
        }
        let ready = self.brains.get(&guid).and_then(|b| b.next_attack).is_none_or(|at| at <= now);
        if ready && let Some(&entry) = game.spells.spells.get(&AUTO_ATTACK) {
            if let Some(brain) = self.brains.get_mut(&guid) {
                brain.next_attack = Some(now + ATTACK_INTERVAL);
            }
            let request = CastRequest {
                caster: guid,
                entry,
                parent: 0,
                root: None,
                user_initiated: false,
                ability: None,
                primary_target: target,
            };
            self.cast(game, request, now);
        }
    }

    /// The living enemy a creature hates most, the first of those it hates as much.
    fn most_hated(&self, guid: u32) -> Option<u32> {
        let unit = self.units.get(&guid)?;
        let mut best: Option<(u32, u32)> = None;
        for &(hated, threat) in &unit.threat {
            if self.is_alive(hated) && best.is_none_or(|(_, most)| threat > most) {
                best = Some((hated, threat));
            }
        }
        best.map(|(hated, _)| hated)
    }

    /// Leaves combat and goes back to the spawn place.
    fn evade(&mut self, guid: u32, world_id: u16, now: Instant) {
        self.clear_threat(guid);
        if self.units.get(&guid).is_some_and(|u| u.target.is_some()) {
            self.set_target(guid, None);
        }
        let Some(brain) = self.brains.get_mut(&guid) else { return };
        brain.evading = true;
        brain.next_attack = None;
        let home = brain.home;
        let Some((position, _)) = self.worlds.get(&world_id).and_then(|w| w.place(guid)) else { return };
        self.run(guid, world_id, position, home, home, None, now);
    }

    /// Starts a run along a straight path, which those who see the creature are sent.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        guid: u32,
        world_id: u16,
        from: [f32; 3],
        to: [f32; 3],
        goal: [f32; 3],
        face: Option<u32>,
        now: Instant,
    ) {
        let Some(world) = self.worlds.get_mut(&world_id) else { return };
        let path = plan(world, from, to);
        let rotation = [facing(from, to), 0.0, 0.0];
        world.set_commands(guid, Some(commands(path_command(&path), rotation_command(face, rotation), true)));
        if let Some(brain) = self.brains.get_mut(&guid) {
            brain.motion = Some(Motion { path, started: now, goal, facing: face });
        }
        self.broadcast_movement(world_id, guid);
    }

    /// Stops where it is, facing its target or the way it ran.
    fn stop(&mut self, guid: u32, world_id: u16, face: Option<u32>) {
        if let Some(brain) = self.brains.get_mut(&guid) {
            brain.motion = None;
        }
        let Some(world) = self.worlds.get_mut(&world_id) else { return };
        let Some((position, rotation)) = world.place(guid) else { return };
        let position_command = EntityCommand::SetPosition { position, blend: true };
        world.set_commands(guid, Some(commands(position_command, rotation_command(face, rotation), false)));
        self.broadcast_movement(world_id, guid);
    }

    /// `MovementManager.BroadcastNetworkEntityCommands`: the creature's commands, to those who see it.
    fn broadcast_movement(&mut self, world_id: u16, guid: u32) {
        let Some(world) = self.worlds.get(&world_id) else { return };
        let Some(create) = world.create(guid) else { return };
        let message = shared(packet(&ServerEntityCommand {
            guid,
            time: create.time,
            time_reset: false,
            server_controlled: true,
            commands: create.commands,
        }));
        for viewer in self.viewers(guid) {
            self.send_to(viewer, &message);
        }
    }

    /// The running creatures move on: newcomers see them where they are now, running the rest of their path.
    fn advance_motions(&mut self, now: Instant) {
        let mut running: Vec<u32> =
            self.brains.iter().filter(|(_, b)| b.motion.is_some()).map(|(&guid, _)| guid).collect();
        running.sort_unstable();
        for guid in running {
            let Some(world_id) = self.world_of(guid) else { continue };
            let Some(motion) = self.brains.get(&guid).and_then(|b| b.motion.clone()) else { continue };
            let (position, next, arrived) = motion.at(now);
            let Some(world) = self.worlds.get_mut(&world_id) else { continue };
            let Some((_, rotation)) = world.place(guid) else { continue };
            let ahead = motion.path.get(next).copied().unwrap_or(position);
            let yaw = if arrived { rotation[0] } else { facing(position, ahead) };
            world.relocate(guid, position, [yaw, rotation[1], rotation[2]]);
            if !arrived {
                let mut rest = vec![position];
                rest.extend_from_slice(&motion.path[next..]);
                let rotation = [yaw, 0.0, 0.0];
                world.set_commands(
                    guid,
                    Some(commands(path_command(&rest), rotation_command(motion.facing, rotation), true)),
                );
            }
            self.entity_moved(world_id, guid);
            if arrived {
                if self.is_evading(guid) {
                    self.arrive_home(guid, world_id);
                } else {
                    self.stop(guid, world_id, motion.facing);
                }
            }
        }
    }

    /// Back where it spawned: whole again, facing its spawn way, and done with combat.
    fn arrive_home(&mut self, guid: u32, world_id: u16) {
        let Some(brain) = self.brains.remove(&guid) else { return };
        if let Some(world) = self.worlds.get_mut(&world_id) {
            world.relocate(guid, brain.home, brain.home_rotation);
            world.set_commands(guid, None);
        }
        if let Some(unit) = self.combatant(guid).map(|c| (c.max_health(), c.max_shield())) {
            let (health, shield) = unit;
            if self.health(guid) < health {
                self.set_health(guid, health);
            }
            if self.shield(guid) < shield {
                self.set_shield(guid, shield);
            }
        }
        self.broadcast_movement(world_id, guid);
    }

    /// A creature died: it stops where it is.
    pub(crate) fn creature_died(&mut self, guid: u32) {
        let Some(world_id) = self.world_of(guid) else { return };
        if self.brains.get(&guid).is_some_and(|b| b.motion.is_some()) {
            self.stop(guid, world_id, None);
        }
        if let Some(brain) = self.brains.get_mut(&guid) {
            brain.next_attack = None;
        }
    }

    /// A creature coming back: at its spawn place, standing.
    pub(crate) fn send_home(&mut self, guid: u32) {
        let Some(brain) = self.brains.remove(&guid) else { return };
        let Some(world_id) = self.world_of(guid) else { return };
        if let Some(world) = self.worlds.get_mut(&world_id) {
            world.relocate(guid, brain.home, brain.home_rotation);
            world.set_commands(guid, None);
        }
    }
}

/// The creatures that fought, by guid.
pub type Brains = HashMap<u32, Brain>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage;
    use crate::entities::spawns;
    use crate::game_data::{CreatureEntry, UnitProperty};
    use crate::players::{Arrival, Mail, Movement, Players};
    use crate::spell::{player_unit, target_flags};
    use crate::spell_data::{Factions, SpellEffect, SpellEntry, effect_type};
    use starcore_database::WorldEntity;
    use starcore_protocol::Opcode;
    use starcore_protocol::messages::entity::{PropertyValue, ServerEntityCreate, StatData, StatValue};
    use starcore_protocol::messages::player::resurrection_type;
    use tokio::sync::mpsc::{self, UnboundedReceiver};

    const WORLD: u16 = 870;
    const HOSTILE: u16 = 281;
    const PLAYERS: u16 = 166;

    /// Creatures of level 1 with 1000 health whose auto attack hits for `damage`, hostile to the players.
    fn game(damage: u32) -> GameData {
        let mut game = GameData::default();
        for property in [7, 41, 141] {
            game.unit_properties.insert(property, UnitProperty::default());
        }
        let mut values = vec![0.0; 100];
        values[7] = 1000.0;
        values[41] = 1.0;
        game.creature_levels.insert(1, values);
        game.creature_level_count = 1;
        game.creatures.insert(500, CreatureEntry { archetype: 1, difficulty: 1, tier: 1 });
        game.creature_archetypes.insert(1, vec![1.0; 200]);
        game.creature_difficulties.insert(1, vec![1.0; 200]);
        game.spells
            .spells
            .insert(AUTO_ATTACK, SpellEntry { id: AUTO_ATTACK, base: 4947, tier: 1, ..Default::default() });
        let hit = SpellEffect {
            id: 9000,
            target_flags: u32::from(target_flags::TARGET),
            effect_type: effect_type::DAMAGE,
            damage_type: damage::damage_type::PHYSICAL,
            data_bits: [1.0f32.to_bits(), damage, 0, 0],
            ..Default::default()
        };
        game.spells.effects.insert(AUTO_ATTACK, vec![hit]);
        let parents = [(u32::from(HOSTILE), 0), (u32::from(PLAYERS), 0)].into();
        game.spells.factions =
            Factions::new(parents, &[(u32::from(HOSTILE), u32::from(PLAYERS), 0)], &[u32::from(HOSTILE), 166]);
        game
    }

    fn creature(position: [f32; 3]) -> WorldEntity {
        WorldEntity {
            id: 1,
            entity_type: entity_type::NON_PLAYER,
            creature: 500,
            world: WORLD,
            position,
            faction1: HOSTILE,
            stats: vec![(stat::LEVEL, 1.0)],
            ..Default::default()
        }
    }

    /// A hostile creature at `at`, and a player of level 1 with 500 health at the origin.
    fn setup(game: &GameData, at: [f32; 3]) -> (Players, u32, u32, UnboundedReceiver<Mail>) {
        let players = Players::new();
        let (spawned, _) = spawns(game, &[creature(at)]);
        players.add_world(WORLD, spawned);
        let (outbox, inbox) = mpsc::unbounded_channel();
        let entity = ServerEntityCreate {
            faction1: PLAYERS,
            stats: vec![
                StatValue { stat: stat::HEALTH, value: StatData::Integer(500) },
                StatValue { stat: stat::LEVEL, value: StatData::Integer(1) },
            ],
            properties: vec![
                PropertyValue { property: 7, base_value: 500.0, value: 500.0 },
                PropertyValue { property: 141, base_value: 1.0, value: 1.0 },
            ],
            ..Default::default()
        };
        let arrival = Arrival {
            account_id: 1,
            character_id: 1,
            world_id: WORLD,
            path: 0,
            entity,
            movement: Movement::new([0.0; 3], [0.0; 3]),
            outbox,
            unit: player_unit(game, &[]),
        };
        let (player, _) = players.enter(arrival);
        let creature = players.seen_entities(player)[0];
        (players, player, creature, inbox)
    }

    fn received(inbox: &mut UnboundedReceiver<Mail>) -> Vec<Opcode> {
        std::iter::from_fn(|| inbox.try_recv().ok())
            .filter_map(|mail| match mail {
                Mail::Packet(p) => Some(Opcode::from_u16(u16::from_le_bytes([p[0], p[1]])).unwrap()),
                Mail::Kill { .. } | Mail::Guild(_) | Mail::Letter(_) => None,
            })
            .collect()
    }

    /// Runs the world's updates for `duration`, a quarter of a second at a time.
    fn run(players: &Players, game: &GameData, clock: &mut Instant, duration: Duration) {
        let end = *clock + duration;
        while *clock < end {
            *clock += AI_INTERVAL;
            players.tick(game, *clock);
        }
    }

    fn place(players: &Players, guid: u32) -> [f32; 3] {
        players.state().place(guid).unwrap().0
    }

    #[test]
    fn hostile_creatures_attack_chase_and_go_home() {
        let game = game(40);
        let (players, player, creature, mut inbox) = setup(&game, [10.0, 0.0, 0.0]);
        let mut clock = Instant::now();
        players.tick(&game, clock);
        run(&players, &game, &mut clock, AI_INTERVAL);
        assert!(players.unit_status(creature).unwrap().2, "ten metres away: within the aggro range");
        let opcodes = received(&mut inbox);
        for expected in [
            Opcode::ServerUnitEnteredCombat,
            Opcode::ServerEntityTargetUnit,
            Opcode::ServerEntityAggroSwitch,
            Opcode::ServerEntityCommand,
        ] {
            assert!(opcodes.contains(&expected), "{expected:?} in {opcodes:?}");
        }

        // It runs to the player and hits it every two seconds.
        run(&players, &game, &mut clock, Duration::from_secs(5));
        assert!(ground_distance(place(&players, creature), [0.0; 3]) <= ATTACK_RANGE);
        let opcodes = received(&mut inbox);
        let hits = opcodes.iter().filter(|&&o| o == Opcode::ServerSpellGo).count();
        assert!((2..=3).contains(&hits), "{hits} hits");
        assert!(opcodes.contains(&Opcode::ServerPlayerHealthUpdate));
        let (health, _) = players.vitals(player).unwrap();
        assert!(health < 500, "{health}");

        // Dragged too far from where it spawned, it goes back, fights nobody, and is whole again.
        players.moved(player, &[EntityCommand::SetPosition { position: [70.0, 0.0, 0.0], blend: false }]);
        run(&players, &game, &mut clock, Duration::from_secs(7));
        assert!(players.state().is_evading(creature), "beyond {LEASH_RANGE} metres");
        assert!(!players.unit_status(player).unwrap().2, "the player left combat");
        run(&players, &game, &mut clock, Duration::from_secs(10));
        assert_eq!(place(&players, creature), [10.0, 0.0, 0.0]);
        assert!(!players.state().brains.contains_key(&creature));
        assert_eq!(players.unit_status(creature).unwrap(), (1000, 1, false, false));

        // Out of its aggro range, it stays where it is.
        run(&players, &game, &mut clock, Duration::from_secs(2));
        assert!(!players.unit_status(creature).unwrap().2);
    }

    #[test]
    fn players_die_leave_a_ghost_and_wake_up() {
        let game = game(100_000);
        let (players, player, creature, mut inbox) = setup(&game, [3.0, 0.0, 0.0]);
        let mut clock = Instant::now();
        players.tick(&game, clock);
        run(&players, &game, &mut clock, Duration::from_secs(1));
        assert_eq!(players.unit_status(player).unwrap(), (0, 0, false, true), "one hit");
        let opcodes = received(&mut inbox);
        let death = opcodes.iter().position(|&o| o == Opcode::ServerEntityDeathState).unwrap();
        assert_eq!(
            opcodes[death..death + 7],
            [
                Opcode::ServerEntityDeathState,
                // It leaves combat, then the creature forgets it and leaves combat too.
                Opcode::ServerUnitEnteredCombat,
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerEntityThreatUpdate,
                Opcode::ServerUnitEnteredCombat,
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerEntityStandState,
            ]
        );
        let ghost_at = opcodes.iter().position(|&o| o == Opcode::ServerEntityCreate).unwrap();
        assert_eq!(
            opcodes[ghost_at..ghost_at + 3],
            [Opcode::ServerEntityCreate, Opcode::ServerMovementControl, Opcode::ServerResurrectionShow]
        );
        assert!(opcodes.contains(&Opcode::ServerPlayerHealthUpdate));
        let ghost = *players.seen_entities(player).iter().find(|&&g| g != creature).unwrap();

        // The client moves the ghost, not the body; the creature has gone home.
        players.moved(player, &[EntityCommand::SetPosition { position: [200.0, 0.0, 5.0], blend: false }]);
        assert_eq!(place(&players, ghost), [200.0, 0.0, 5.0]);
        assert_eq!(players.position(player).unwrap().1.position, [0.0; 3]);
        assert!(players.seen_entities(player).contains(&ghost), "its owner always sees it");
        run(&players, &game, &mut clock, Duration::from_secs(2));
        assert!(!players.unit_status(creature).unwrap().2);
        received(&mut inbox);

        // Only waking here is offered: half health, alive, the ghost gone, the body controlled again.
        players.resurrect(&game, player, u32::from(resurrection_type::HOLOCRYPT));
        assert!(players.unit_status(player).unwrap().3, "not offered");
        players.resurrect(&game, player, u32::from(resurrection_type::WAKE_HERE));
        assert_eq!(players.unit_status(player).unwrap(), (250, 0, false, false));
        assert_eq!(
            received(&mut inbox),
            [
                Opcode::ServerPlayerHealthUpdate,
                Opcode::ServerEntityDeathState,
                Opcode::ServerEntityDestroy,
                Opcode::ServerMovementControl,
                Opcode::ServerEntityStatUpdateInteger,
            ]
        );
        assert!(!players.seen_entities(player).contains(&ghost));
        players.resurrect(&game, player, u32::from(resurrection_type::WAKE_HERE));
        assert!(received(&mut inbox).is_empty(), "alive: nothing to do");
    }

    #[test]
    fn aggro_ranges_follow_levels() {
        assert_eq!(aggro_range(10, 10), 15.0);
        assert_eq!(aggro_range(13, 10), 18.0);
        assert_eq!(aggro_range(1, 50), 5.0);
        assert_eq!(aggro_range(50, 1), 25.0);
    }

    #[test]
    fn facing_matches_the_telegraph_convention() {
        assert!(facing([0.0; 3], [0.0, 0.0, -1.0]).abs() < 1e-5, "yaw 0 looks along -z");
        assert!((facing([0.0; 3], [1.0, 0.0, 0.0]) + PI / 2.0).abs() < 1e-5);
        assert!((facing([0.0; 3], [-1.0, 0.0, 0.0]) - PI / 2.0).abs() < 1e-5);
    }

    #[test]
    fn motions_run_along_their_path() {
        let world = WorldEntities::default();
        let path = plan(&world, [0.0, 1.0, 0.0], [5.0, 3.0, 0.0]);
        assert_eq!(path.len(), 4, "three segments of 2 m at most");
        assert_eq!(path[0], [0.0, 1.0, 0.0]);
        assert_eq!(path[3], [5.0, 3.0, 0.0]);
        let started = Instant::now();
        let motion = Motion { path, started, goal: [5.0, 3.0, 0.0], facing: None };
        let (position, next, arrived) = motion.at(started + Duration::from_millis(250));
        assert!(!arrived && next >= 1);
        assert!((distance3(position, [0.0, 1.0, 0.0]) - 2.0).abs() < 0.01, "{position:?}");
        let (position, _, arrived) = motion.at(started + Duration::from_secs(2));
        assert!(arrived);
        assert_eq!(position, [5.0, 3.0, 0.0]);
    }
}
