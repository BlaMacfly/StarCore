//! The characters in the game and the entities of their worlds, shared by every connection (NexusForever's maps): who
//! sees whom and what, the movement each client sends to those who see it, and local chat.
//!
//! NexusForever splits a map into grids and checks the distance to the entities of the grids around a player;
//! StarCore compares the distances between the players of a world directly, and files the world's entities by cell
//! ([`WorldEntities`]), which gives the same result. Everything one connection sends another goes through the other's
//! [`Outbox`] as an inner packet, which that connection encrypts with its own keys.

use crate::ai::{AI_INTERVAL, Brains};
use crate::combat::{REGEN_INTERVAL, Unit, keep_combat_stats};
use crate::damage::Rng;
use crate::death::Ghost;
use crate::entities::{Spawn, WorldEntities};
use crate::game_data::GameData;
use crate::guilds::GuildLook;
use crate::player::packet;
use crate::spell::Spell;
use starcore_data::MapFile;
use starcore_database::Letter;
use starcore_protocol::messages::entity::{
    EntityCommand, EntityModel, PackedF32, PackedVector3, ServerEntityCommand, ServerEntityCreate, ServerEntityDestroy,
    ServerPlayerChanged, ServerSetUnitPathType,
};
use starcore_protocol::messages::group::ServerEntityGroupAssociation;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// `BaseMap.DefaultVisionRange`.
pub const VISION_RANGE: f32 = 128.0;
/// `GlobalChatManager.LocalChatDistance`: how far say, yell and emote carry.
pub const LOCAL_CHAT_RANGE: f32 = 155.0;

/// An inner packet (opcode then message) for a connection to encrypt and send.
pub type Packet = Arc<[u8]>;
/// Where a connection receives what the world sends it.
pub type Outbox = mpsc::UnboundedSender<Mail>;

/// What the world sends a connection.
#[derive(Debug, Clone, PartialEq)]
pub enum Mail {
    /// An inner packet to encrypt and send.
    Packet(Packet),
    /// A creature the character helped kill (`UnitEntity.RewardKiller`): the experience its connection grants
    /// (`XpManager.GrantXp`, none when 0), and the quest objectives of the creature (its `Creature2` id).
    Kill { xp: u32, creature: u32, creature_id: u32 },
    /// What the character's entity now shows of its guilds ([`crate::guilds`]).
    Guild(GuildLook),
    /// A letter for the character ([`crate::mail`]), already in the database.
    Letter(Box<Letter>),
}

pub(crate) fn shared(message: Vec<u8>) -> Packet {
    message.into()
}

/// Whether `a` is closer than `range` to `b` (NexusForever's `SearchCheckRange`).
fn in_range(a: [f32; 3], b: [f32; 3], range: f32) -> bool {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>() < range * range
}

/// The command groups of NexusForever's `MovementManager`, in the order it sends them.
const PLATFORM: usize = 0;
const POSITION: usize = 1;
const VELOCITY: usize = 2;
const MOVE: usize = 3;
const ROTATION: usize = 4;
const SCALE: usize = 5;
const STATE: usize = 6;
const MODE: usize = 7;
const GROUPS: usize = 8;

/// Where an entity is and how it moves: the last command of each group.
#[derive(Debug, Clone, PartialEq)]
pub struct Movement {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    current: [Option<EntityCommand>; GROUPS],
}

impl Movement {
    pub fn new(position: [f32; 3], rotation: [f32; 3]) -> Self {
        Self { position, rotation, current: Default::default() }
    }

    /// The command each group starts with (the groups' `Initialise`): no platform, the position and rotation, the
    /// default velocity and move, normal scale, the default state and mode. NexusForever sends these until the
    /// client or the server sets another command.
    fn default_command(&self, group: usize) -> EntityCommand {
        match group {
            PLATFORM => EntityCommand::SetPlatform { unit_id: 0 },
            POSITION => EntityCommand::SetPosition { position: self.position, blend: false },
            VELOCITY => EntityCommand::SetVelocityDefaults { blend: false },
            MOVE => EntityCommand::SetMoveDefaults { blend: false },
            ROTATION => EntityCommand::SetRotation { rotation: self.rotation, blend: false },
            SCALE => EntityCommand::SetScale { scale: PackedF32(1.0), blend: false },
            STATE => EntityCommand::SetStateDefault { strafe: false },
            _ => EntityCommand::SetModeDefault { unused: false },
        }
    }

    /// Each group's `GetDefaultNetworkEntityCommand`: standing still at the current position and rotation, no state,
    /// walking.
    fn initial_command(&self, group: usize) -> EntityCommand {
        let zero = PackedVector3([0.0; 3]);
        match group {
            VELOCITY => EntityCommand::SetVelocity { velocity: zero, blend: false },
            MOVE => EntityCommand::SetMove { movement: zero, blend: false },
            STATE => EntityCommand::SetState { state: 0 },
            MODE => EntityCommand::SetMode { mode: 0 },
            _ => self.default_command(group),
        }
    }

    /// `MovementManager.GetInitialNetworkEntityCommands`: what a loading client is sent of an entity that needs
    /// synchronising once loaded (one following a spline; neither players nor the creatures StarCore spawns so far).
    pub fn initial_commands(&self) -> Vec<EntityCommand> {
        (0..GROUPS).map(|group| self.initial_command(group)).collect()
    }

    /// `MovementManager.GetNetworkEntityCommands`: the current command of each group.
    pub fn commands(&self) -> Vec<EntityCommand> {
        (0..GROUPS).map(|group| self.current[group].clone().unwrap_or_else(|| self.default_command(group))).collect()
    }

    /// Applies a command from the controlling client (`MovementManager.HandleClientEntityCommands`): only position,
    /// velocity, move, rotation, state, mode and platform are taken; time is only checked by NexusForever, the
    /// others ignored. Returns whether it was taken.
    pub fn apply(&mut self, command: &EntityCommand) -> bool {
        let group = match command {
            EntityCommand::SetPosition { position, .. } => {
                self.position = *position;
                POSITION
            }
            EntityCommand::SetRotation { rotation, .. } => {
                self.rotation = *rotation;
                ROTATION
            }
            EntityCommand::SetVelocity { .. } => VELOCITY,
            EntityCommand::SetMove { .. } => MOVE,
            EntityCommand::SetState { .. } => STATE,
            EntityCommand::SetMode { .. } => MODE,
            EntityCommand::SetPlatform { .. } => PLATFORM,
            _ => return false,
        };
        self.current[group] = Some(command.clone());
        true
    }
}

/// `Stat` and `Property` values a group shows of its members (NexusForever's group server keeps these).
const STAT_HEALTH: u8 = 0;
const STAT_FOCUS: u8 = 1;
const STAT_LEVEL: u8 = 10;
const STAT_SHIELD: u8 = 20;
const STAT_INTERRUPT_ARMOUR: u8 = 21;
const PROPERTY_BASE_FOCUS_POOL: u8 = 5;
const PROPERTY_BASE_HEALTH: u8 = 7;
const PROPERTY_SHIELD_CAPACITY_MAX: u8 = 41;
const PROPERTY_INTERRUPT_ARMOR_THRESHOLD: u8 = 44;

/// Where a character in a group is and how it fares, as its group's members see it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MemberSnapshot {
    pub world_id: u16,
    pub position: [f32; 3],
    pub level: f32,
    pub health: f32,
    pub health_max: f32,
    pub shield: f32,
    pub shield_max: f32,
    pub interrupt_armour: f32,
    pub interrupt_armour_max: f32,
    pub focus: f32,
    pub focus_max: f32,
}

/// The group a player's entity names (`PlayerEntityModel.GroupId`).
fn set_group_id(entity: &mut ServerEntityCreate, group_id: u64) {
    if let EntityModel::Player(model) = &mut entity.model {
        model.group_id = group_id;
    }
}

/// A player joining the game.
#[derive(Debug)]
pub struct Arrival {
    pub account_id: u32,
    pub character_id: u64,
    pub world_id: u16,
    /// `Path`, which those who see the player are told.
    pub path: u8,
    /// The entity as `Player.BuildCreatePacket` makes it; guid, time and commands are filled in here.
    pub entity: ServerEntityCreate,
    pub movement: Movement,
    pub outbox: Outbox,
    /// Its spells and charges ([`crate::spell::player_unit`]).
    pub unit: Unit,
}

#[derive(Debug)]
pub(crate) struct Present {
    pub account_id: u32,
    pub character_id: u64,
    pub world_id: u16,
    pub path: u8,
    pub entity: ServerEntityCreate,
    pub movement: Movement,
    /// The entity's time counts from here (`TimeCommandGroup`, reset when the entity is created).
    pub entered: Instant,
    /// The players it sees.
    pub visible: HashSet<u32>,
    /// The world entities it sees.
    pub seen_entities: HashSet<u32>,
    pub outbox: Outbox,
    /// While the player enters: what it is sent, which [`Players::enter`] returns instead of the outbox, so that the
    /// entities it sees come before the rest of the entry, as with NexusForever.
    pub held: Option<Vec<Packet>>,
    /// The entity it controls instead of itself (`ControlGuid`): its ghost while dead.
    pub control: Option<u32>,
    /// The ways it was shown to come back from death (`ResurrectionManager.resurrectionType`).
    pub rez_flags: u8,
    /// The virtual items its quests want, which the creatures that drop them leave it (see [`crate::loot`]).
    pub virtual_wanted: Vec<u32>,
    /// Its group (`Player.GroupAssociation`), 0 for none: in its entity, and sharing the rewards of its kills.
    pub group_id: u64,
}

impl Present {
    fn time(&self) -> u32 {
        u32::try_from(self.entered.elapsed().as_millis()).unwrap_or(u32::MAX)
    }

    /// `WorldEntity.BuildCreatePacket`: players need no synchronisation, so a loading viewer gets the current
    /// commands too.
    fn create(&self, guid: u32) -> ServerEntityCreate {
        ServerEntityCreate { guid, time: self.time(), commands: self.movement.commands(), ..self.entity.clone() }
    }

    pub(crate) fn send(&mut self, packet: &Packet) {
        match &mut self.held {
            Some(held) => held.push(packet.clone()),
            // A connection that has gone has nobody left to tell.
            None => drop(self.outbox.send(Mail::Packet(packet.clone()))),
        }
    }

    pub(crate) fn mail(&self, mail: Mail) {
        drop(self.outbox.send(mail));
    }
}

#[derive(Debug, Default)]
pub(crate) struct State {
    pub last_guid: u32,
    pub players: HashMap<u32, Present>,
    /// The entities of the worlds loaded so far.
    pub worlds: HashMap<u16, WorldEntities>,
    /// The combat state of the players, and of the creatures combat touched.
    pub units: HashMap<u32, Unit>,
    /// The spells being cast, in the order they started.
    pub spells: Vec<Spell>,
    /// `GlobalSpellManager`'s counters.
    pub last_casting_id: u32,
    pub last_effect_id: u32,
    pub rng: Rng,
    pub last_tick: Option<Instant>,
    /// Time towards the next regeneration.
    pub regen: Duration,
    /// Time towards the next update of the creatures' behaviour.
    pub ai: Duration,
    /// The ghosts of dead players, by guid.
    pub ghosts: HashMap<u32, Ghost>,
    /// The creatures that fought, until they are back where they spawned.
    pub brains: Brains,
    /// The loot waiting to be taken.
    pub loot: crate::loot::Instances,
    /// What the characters sold, waiting to be bought back.
    pub buybacks: crate::vendor::Buybacks,
}

impl State {
    /// The next guid no player or entity has (`EntityManager`'s counter, shared by every entity).
    pub(crate) fn next_guid(&mut self) -> u32 {
        loop {
            self.last_guid = self.last_guid.wrapping_add(1).max(1);
            let guid = self.last_guid;
            if !self.players.contains_key(&guid) && !self.worlds.values().any(|world| world.contains(guid)) {
                return guid;
            }
        }
    }

    /// `Player.AddVisible`: the viewer receives the entity and its path.
    fn show(&mut self, viewer: u32, seen: u32) {
        let (Some(seen_player), Some(viewer_player)) = (self.players.get(&seen), self.players.get(&viewer)) else {
            return;
        };
        if viewer_player.visible.contains(&seen) {
            return;
        }
        let create = shared(packet(&seen_player.create(seen)));
        let path = shared(packet(&ServerSetUnitPathType { unit_id: seen, path: seen_player.path }));
        if let Some(viewer_player) = self.players.get_mut(&viewer) {
            viewer_player.send(&create);
            viewer_player.send(&path);
            viewer_player.visible.insert(seen);
        }
    }

    /// `Player.RemoveVisible`.
    fn hide(&mut self, viewer: u32, seen: u32) {
        if let Some(viewer_player) = self.players.get_mut(&viewer)
            && viewer_player.visible.remove(&seen)
        {
            viewer_player.send(&shared(packet(&ServerEntityDestroy { guid: seen, unknown0: true })));
        }
    }

    /// `WorldEntity.UpdateVision`, both ways: players come into view within the vision range, and go.
    fn update_visibility(&mut self, guid: u32) {
        let Some(me) = self.players.get(&guid) else { return };
        let (world_id, position) = (me.world_id, me.movement.position);
        let now: HashSet<u32> = self
            .players
            .iter()
            .filter(|&(&other, p)| {
                other != guid && p.world_id == world_id && in_range(p.movement.position, position, VISION_RANGE)
            })
            .map(|(&other, _)| other)
            .collect();
        let before = me.visible.clone();
        let mut appearing: Vec<u32> = now.difference(&before).copied().collect();
        let mut leaving: Vec<u32> = before.difference(&now).copied().collect();
        appearing.sort_unstable();
        leaving.sort_unstable();
        for other in leaving {
            self.lose_sight(guid, other);
            self.hide(guid, other);
            self.hide(other, guid);
        }
        for other in appearing {
            self.show(guid, other);
            self.show(other, guid);
        }
        self.update_entity_visibility(guid);
    }

    /// The world entities a player sees: `Player.AddVisible` sends their `ServerEntityCreate`, `RemoveVisible` a
    /// `ServerEntityDestroy`.
    fn update_entity_visibility(&mut self, guid: u32) {
        let Some(me) = self.players.get(&guid) else { return };
        let Some(world) = self.worlds.get(&me.world_id) else { return };
        let now = world.in_range(me.movement.position, VISION_RANGE);
        let mut leaving: Vec<u32> = me.seen_entities.difference(&now).copied().collect();
        let mut appearing: Vec<u32> = now.difference(&me.seen_entities).copied().collect();
        leaving.sort_unstable();
        appearing.sort_unstable();
        let control = me.control;
        // The player always sees the entity it controls.
        leaving.retain(|&entity| Some(entity) != control);
        for entity in leaving {
            self.hide_entity(guid, entity);
        }
        for entity in appearing {
            self.show_entity(guid, entity);
        }
    }

    /// `Player.AddVisible` of a world entity: as combat left it.
    pub(crate) fn show_entity(&mut self, viewer: u32, entity: u32) {
        let State { players, worlds, units, .. } = self;
        let Some(me) = players.get_mut(&viewer) else { return };
        if me.seen_entities.contains(&entity) {
            return;
        }
        let Some(mut create) = worlds.get(&me.world_id).and_then(|world| world.create(entity)) else { return };
        if let Some(stats) = units.get(&entity).and_then(|u| u.stats.as_ref()) {
            create.stats.clone_from(stats);
        }
        me.send(&shared(packet(&create)));
        me.seen_entities.insert(entity);
    }

    /// `Player.RemoveVisible` of a world entity.
    pub(crate) fn hide_entity(&mut self, viewer: u32, entity: u32) {
        if !self.players.get(&viewer).is_some_and(|p| p.seen_entities.contains(&entity)) {
            return;
        }
        self.lose_sight(viewer, entity);
        if let Some(me) = self.players.get_mut(&viewer) {
            me.seen_entities.remove(&entity);
            me.send(&shared(packet(&ServerEntityDestroy { guid: entity, unknown0: true })));
        }
    }

    /// A world entity moved (`WorldEntity.Relocate` and `UpdateVision`): the players of its world it came near see it,
    /// those it left lose sight of it.
    pub(crate) fn entity_moved(&mut self, world_id: u16, entity: u32) {
        let Some((position, _)) = self.worlds.get(&world_id).and_then(|world| world.place(entity)) else { return };
        let mut players: Vec<(u32, bool)> = self
            .players
            .iter()
            .filter(|(_, p)| p.world_id == world_id)
            .map(|(&guid, p)| {
                (guid, p.control == Some(entity) || in_range(p.movement.position, position, VISION_RANGE))
            })
            .collect();
        players.sort_unstable();
        for (player, near) in players {
            if near {
                self.show_entity(player, entity);
            } else {
                self.hide_entity(player, entity);
            }
        }
    }

    /// Sends a world entity's movement to those who see it but `except` (`BroadcastNetworkEntityCommands`).
    pub(crate) fn send_entity_commands(&mut self, world_id: u16, entity: u32, server_controlled: bool, except: u32) {
        let Some(world) = self.worlds.get(&world_id) else { return };
        let Some(create) = world.create(entity) else { return };
        let message = shared(packet(&ServerEntityCommand {
            guid: entity,
            time: create.time,
            time_reset: false,
            server_controlled,
            commands: create.commands,
        }));
        for viewer in self.viewers(entity) {
            if viewer != except {
                self.send_to(viewer, &message);
            }
        }
    }
}

/// The players in the game.
#[derive(Debug, Default)]
pub struct Players {
    state: Mutex<State>,
}

impl Players {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn len(&self) -> usize {
        self.state().players.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether one of the account's characters is in the game (NexusForever refuses to select another).
    pub fn account_in_game(&self, account_id: u32) -> bool {
        self.state().players.values().any(|p| p.account_id == account_id)
    }

    /// The character ids in the game.
    pub fn characters(&self) -> Vec<u64> {
        self.state().players.values().map(|p| p.character_id).collect()
    }

    /// Whether the entities of this world are loaded.
    pub fn has_world(&self, world_id: u16) -> bool {
        self.state().worlds.contains_key(&world_id)
    }

    /// Spawns the entities of a world, unless they are already, and shows them to the players there. Returns how
    /// many the world has.
    pub fn add_world(&self, world_id: u16, spawns: Vec<Spawn>) -> usize {
        let mut state = self.state();
        if let Some(world) = state.worlds.get(&world_id) {
            return world.len();
        }
        let world = WorldEntities::new(spawns, || state.next_guid());
        let count = world.len();
        state.worlds.insert(world_id, world);
        let present: Vec<u32> = state.players.iter().filter(|(_, p)| p.world_id == world_id).map(|(&g, _)| g).collect();
        for guid in present {
            state.update_entity_visibility(guid);
        }
        count
    }

    /// The guids of the world entities a player sees.
    pub fn seen_entities(&self, guid: u32) -> Vec<u32> {
        let state = self.state();
        let mut seen: Vec<u32> =
            state.players.get(&guid).map(|p| p.seen_entities.iter().copied().collect()).unwrap_or_default();
        seen.sort_unstable();
        seen
    }

    /// Adds a player to its world (`Player.OnAddToMap`'s vision update). Returns its guid and what its client must
    /// receive now: its own entity, then those of the players and the world entities it sees. Those who see it are
    /// sent its entity through their outboxes.
    pub fn enter(&self, arrival: Arrival) -> (u32, Vec<Packet>) {
        let mut state = self.state();
        let guid = state.next_guid();
        let present = Present {
            account_id: arrival.account_id,
            character_id: arrival.character_id,
            world_id: arrival.world_id,
            path: arrival.path,
            entity: arrival.entity,
            movement: arrival.movement,
            entered: Instant::now(),
            visible: HashSet::new(),
            seen_entities: HashSet::new(),
            outbox: arrival.outbox,
            held: Some(Vec::new()),
            control: None,
            rez_flags: 0,
            virtual_wanted: Vec::new(),
            group_id: 0,
        };
        state.units.insert(guid, arrival.unit);
        let mut own: Vec<Packet> = vec![
            shared(packet(&present.create(guid))),
            shared(packet(&ServerSetUnitPathType { unit_id: guid, path: present.path })),
            shared(packet(&ServerPlayerChanged { guid, unknown1: 1 })),
        ];
        state.players.insert(guid, present);
        state.update_visibility(guid);
        if let Some(held) = state.players.get_mut(&guid).and_then(|p| p.held.take()) {
            own.extend(held);
        }
        (guid, own)
    }

    /// The movement a client sends for its player: applied, then sent to those who see the player as a
    /// `ServerEntityCommand` with every group's current command (NexusForever's
    /// `MovementManager.BroadcastNetworkEntityCommands`, which runs on the next map update). A new position may bring
    /// players into view or take them out of it.
    pub fn moved(&self, guid: u32, commands: &[EntityCommand]) {
        let mut state = self.state();
        let Some(me) = state.players.get_mut(&guid) else { return };
        // `ClientEntityCommandHandler`: the commands move what the player controls.
        if let Some(controlled) = me.control {
            state.move_ghost(guid, controlled, commands);
            return;
        }
        let old_position = me.movement.position;
        let mut changed = false;
        for command in commands {
            changed |= me.movement.apply(command);
        }
        if !changed {
            return;
        }
        let relocated = me.movement.position != old_position;
        let message = shared(packet(&ServerEntityCommand {
            guid,
            time: me.time(),
            time_reset: false,
            server_controlled: false,
            commands: me.movement.commands(),
        }));
        let viewers: Vec<u32> = me.visible.iter().copied().collect();
        for other in viewers {
            if let Some(player) = state.players.get_mut(&other) {
                player.send(&message);
            }
        }
        if relocated {
            state.update_visibility(guid);
        }
    }

    /// Sends a message to the players of the same world within `range`, but not to the player itself
    /// (`WorldEntity.Talk`).
    /// Leaves out the characters `deaf` names, by character id.
    pub fn talk(&self, guid: u32, range: f32, message: Vec<u8>, deaf: impl Fn(u64) -> bool) {
        let mut state = self.state();
        let Some(me) = state.players.get(&guid) else { return };
        let (world_id, position) = (me.world_id, me.movement.position);
        let message = shared(message);
        for (&other, player) in &mut state.players {
            let near = player.world_id == world_id && in_range(player.movement.position, position, range);
            if other != guid && near && !deaf(player.character_id) {
                player.send(&message);
            }
        }
    }

    /// Sends a message to every player in the game.
    pub fn broadcast(&self, message: Vec<u8>) {
        let message = shared(message);
        for player in self.state().players.values_mut() {
            player.send(&message);
        }
    }

    /// A player's entity changed (looks, properties, level): those who come to see it get the new one, and those who
    /// see it now get `messages` (`WorldEntity.EnqueueToVisible`, without the player itself). Health and shield stay
    /// as combat left them, no higher than the new maximums (the connection told who needed telling).
    pub fn update(&self, guid: u32, entity: ServerEntityCreate, messages: Vec<Vec<u8>>) {
        let mut state = self.state();
        let Some(me) = state.players.get_mut(&guid) else { return };
        let mut entity = entity;
        keep_combat_stats(&me.entity.stats, &mut entity.stats);
        set_group_id(&mut entity, me.group_id);
        me.entity = entity;
        state.cap_vitals(guid);
        let Some(me) = state.players.get(&guid) else { return };
        let viewers: Vec<u32> = me.visible.iter().copied().collect();
        for message in messages.into_iter().map(shared) {
            for other in &viewers {
                if let Some(player) = state.players.get_mut(other) {
                    player.send(&message);
                }
            }
        }
    }

    /// Where a player is: its world and movement.
    pub fn position(&self, guid: u32) -> Option<(u16, Movement)> {
        self.state().players.get(&guid).map(|p| (p.world_id, p.movement.clone()))
    }

    /// Whether a player sees a unit (itself included).
    pub fn sees(&self, viewer: u32, guid: u32) -> bool {
        self.state().sees(viewer, guid)
    }

    /// A character's group (`PlayerGroupAssociationUpdatedHandler`): its entity carries it, and the character and
    /// those who see it are told (`ServerEntityGroupAssociation`). Nothing if the character is not in the game.
    pub fn set_group(&self, character_id: u64, group_id: u64) {
        let mut state = self.state();
        let Some((&guid, me)) = state.players.iter_mut().find(|(_, p)| p.character_id == character_id) else { return };
        me.group_id = group_id;
        set_group_id(&mut me.entity, group_id);
        let message = shared(packet(&ServerEntityGroupAssociation { unit_id: guid, group_id }));
        me.send(&message);
        for viewer in state.viewers(guid) {
            if let Some(player) = state.players.get_mut(&viewer) {
                player.send(&message);
            }
        }
    }

    /// What a group shows of a character in the game: where it is and its vitals, from its entity.
    pub fn member_snapshot(&self, character_id: u64) -> Option<MemberSnapshot> {
        let state = self.state();
        let (&guid, me) = state.players.iter().find(|(_, p)| p.character_id == character_id)?;
        let property = |id| me.entity.properties.iter().find(|p| p.property == id).map_or(0.0, |p| p.value);
        let stat = |id| state.stat(guid, id).unwrap_or(0) as f32;
        Some(MemberSnapshot {
            world_id: me.world_id,
            position: me.movement.position,
            level: stat(STAT_LEVEL),
            health: stat(STAT_HEALTH),
            health_max: property(PROPERTY_BASE_HEALTH),
            shield: stat(STAT_SHIELD),
            shield_max: property(PROPERTY_SHIELD_CAPACITY_MAX),
            interrupt_armour: stat(STAT_INTERRUPT_ARMOUR),
            interrupt_armour_max: property(PROPERTY_INTERRUPT_ARMOR_THRESHOLD),
            focus: stat(STAT_FOCUS),
            focus_max: property(PROPERTY_BASE_FOCUS_POOL),
        })
    }

    /// A unit's health and shield as combat left them.
    pub fn vitals(&self, guid: u32) -> Option<(u32, u32)> {
        let state = self.state();
        state.kind(guid)?;
        Some((state.health(guid), state.shield(guid)))
    }

    /// The ground of a world, for the creatures that move there.
    pub fn set_terrain(&self, world_id: u16, terrain: Option<Arc<MapFile>>) {
        if let Some(world) = self.state().worlds.get_mut(&world_id) {
            world.set_terrain(terrain);
        }
    }

    /// The creature ids of the world entities a player sees (whom it may take quests from and hand them in to).
    pub fn seen_creatures(&self, guid: u32) -> HashSet<u32> {
        let state = self.state();
        let Some(player) = state.players.get(&guid) else { return HashSet::new() };
        let Some(world) = state.worlds.get(&player.world_id) else { return HashSet::new() };
        player.seen_entities.iter().filter_map(|&entity| world.spawn(entity)?.creature_id()).collect()
    }

    /// A world entity the player sees: its creature id and quest checklist index (`GetVisible<IWorldEntity>`).
    pub fn creature_in_sight(&self, guid: u32, unit: u32) -> Option<(u32, u8)> {
        let state = self.state();
        let player = state.players.get(&guid)?;
        if !player.seen_entities.contains(&unit) {
            return None;
        }
        let spawn = state.worlds.get(&player.world_id)?.spawn(unit)?;
        Some((spawn.creature_id()?, spawn.checklist_index()))
    }

    /// Whether a player sees an entity of this type closer than `range`.
    pub fn is_near(&self, guid: u32, unit: u32, entity_type: u8, range: f32) -> bool {
        let state = self.state();
        let Some(player) = state.players.get(&guid).filter(|p| p.seen_entities.contains(&unit)) else { return false };
        let spawn = state.worlds.get(&player.world_id).and_then(|world| world.spawn(unit));
        spawn.is_some_and(|spawn| {
            spawn.model().entity_type() == entity_type && in_range(player.movement.position, spawn.position, range)
        })
    }

    /// The virtual items a player's quests want, for the loot of the creatures it kills.
    pub fn set_virtual_wanted(&self, guid: u32, wanted: Vec<u32>) {
        if let Some(player) = self.state().players.get_mut(&guid) {
            player.virtual_wanted = wanted;
        }
    }

    /// A player learnt spells, as (`Spell4Base` id, tier): it may cast them, with full charges.
    pub fn learn_spells(&self, game: &GameData, guid: u32, spells: &[(u32, u8)]) {
        let mut state = self.state();
        let Some(unit) = state.units.get_mut(&guid) else { return };
        let learnt = crate::spell::player_unit(game, spells);
        unit.spells.extend(learnt.spells);
        unit.charges.extend(learnt.charges);
    }

    /// `Player.OnAddToMap`: a player that enters without health dies at once.
    pub fn die_if_dead(&self, game: &GameData, guid: u32) {
        let mut state = self.state();
        if state.health(guid) == 0 && !state.units.get(&guid).is_some_and(|u| u.dead) {
            state.on_death(game, guid);
        }
    }

    /// A dead player chose how to come back (`ResurrectionManager.Resurrect`).
    pub fn resurrect(&self, game: &GameData, guid: u32, rez_type: u32) {
        self.state().resurrect(game, guid, rez_type);
    }

    /// Takes a player out of the game; those who saw it are told. Returns where it was.
    pub fn leave(&self, guid: u32) -> Option<(u16, Movement)> {
        let mut state = self.state();
        // `Player.Cleanup`: the ghost goes with its owner.
        state.remove_ghost(guid);
        state.forget_loot(guid);
        state.remove_unit(guid);
        let present = state.players.remove(&guid)?;
        let destroy = shared(packet(&ServerEntityDestroy { guid, unknown0: true }));
        for other in &present.visible {
            if let Some(player) = state.players.get_mut(other) {
                player.visible.remove(&guid);
                player.send(&destroy);
            }
        }
        Some((present.world_id, present.movement))
    }

    /// A player casts one of its abilities, by `Spell4Base` id.
    pub fn cast_ability(&self, game: &GameData, guid: u32, base: u32) {
        self.cast_ability_at(game, guid, base, Instant::now());
    }

    /// [`Self::cast_ability`] at a given time, for tests that run the clock themselves.
    pub fn cast_ability_at(&self, game: &GameData, guid: u32, base: u32, now: Instant) {
        self.state().cast_ability(game, guid, base, now);
    }

    /// A player stops one of its casts.
    pub fn cancel_cast(&self, guid: u32, casting_id: u32) {
        self.state().cancel_cast(guid, casting_id);
    }

    /// A player selects a target, or none.
    pub fn select(&self, guid: u32, target: Option<u32>) {
        self.state().set_target(guid, target);
    }

    /// Health, shields and threat as they stand, for tests and commands: (health, shield, in combat, dead).
    pub fn unit_status(&self, guid: u32) -> Option<(u32, u32, bool, bool)> {
        let state = self.state();
        state.kind(guid)?;
        let unit = state.units.get(&guid);
        let in_combat = unit.is_some_and(|u| u.in_combat);
        Some((state.health(guid), state.shield(guid), in_combat, !state.is_alive(guid)))
    }

    /// The world's update (NexusForever's map and entity updates): spells whose cast time is over execute, health and
    /// shields come back, charges too, creatures fight and move, and dead creatures nobody sees come back after a
    /// while.
    pub fn tick(&self, game: &GameData, now: Instant) {
        let mut state = self.state();
        let elapsed = state.last_tick.map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        state.last_tick = Some(now);
        state.execute_due(game, now);
        state.recharge(elapsed);
        state.regen += elapsed;
        // `UpdateTimer.Reset`: what went past the interval is lost.
        if state.regen >= REGEN_INTERVAL {
            state.regen = Duration::ZERO;
            state.regenerate(game);
        }
        state.ai += elapsed;
        if state.ai >= AI_INTERVAL {
            state.ai = Duration::ZERO;
            state.update_creatures(game, now);
        }
        state.respawn(now);
        state.expire_loot(now);
        state.expire_buybacks(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_protocol::Opcode;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// Returns the guid, the outbox, and what else the player saw on entering.
    fn arrive(players: &Players, account_id: u32, position: [f32; 3]) -> (u32, UnboundedReceiver<Mail>, Vec<Opcode>) {
        let (outbox, inbox) = mpsc::unbounded_channel();
        let arrival = Arrival {
            account_id,
            character_id: u64::from(account_id) * 10,
            world_id: 870,
            path: 2,
            entity: ServerEntityCreate::default(),
            movement: Movement::new(position, [0.0; 3]),
            outbox,
            unit: Unit::default(),
        };
        let (guid, own) = players.enter(arrival);
        assert_eq!(
            opcodes(&own[..3]),
            [Opcode::ServerEntityCreate, Opcode::ServerSetUnitPathType, Opcode::ServerPlayerChanged]
        );
        (guid, inbox, opcodes(&own[3..]))
    }

    fn opcode(packet: &[u8]) -> Opcode {
        Opcode::from_u16(u16::from_le_bytes([packet[0], packet[1]])).unwrap()
    }

    fn opcodes(packets: &[Packet]) -> Vec<Opcode> {
        packets.iter().map(|p| opcode(p)).collect()
    }

    fn received(inbox: &mut UnboundedReceiver<Mail>) -> Vec<Opcode> {
        std::iter::from_fn(|| inbox.try_recv().ok())
            .filter_map(|mail| match mail {
                Mail::Packet(packet) => Some(opcode(&packet)),
                Mail::Kill { .. } | Mail::Guild(_) | Mail::Letter(_) => None,
            })
            .collect()
    }

    #[test]
    fn players_see_each_other_within_range() {
        let players = Players::new();
        let (a, mut inbox_a, seen) = arrive(&players, 1, [0.0; 3]);
        assert!(seen.is_empty());
        let (b, mut inbox_b, seen) = arrive(&players, 2, [100.0, 0.0, 0.0]);
        assert_eq!(seen, [Opcode::ServerEntityCreate, Opcode::ServerSetUnitPathType], "a is there");
        let (_, mut inbox_c, seen) = arrive(&players, 3, [400.0, 0.0, 0.0]);
        assert!(seen.is_empty(), "too far");
        assert_ne!(a, b);
        assert!(players.account_in_game(2) && !players.account_in_game(4));
        assert_eq!(received(&mut inbox_a), [Opcode::ServerEntityCreate, Opcode::ServerSetUnitPathType], "b appears");
        assert!(received(&mut inbox_b).is_empty() && received(&mut inbox_c).is_empty());

        // b walks away from a: a's client is told what b does, then b goes out of view.
        players.moved(b, &[EntityCommand::SetMove { movement: PackedVector3([0.0, 0.0, 1.0]), blend: false }]);
        assert_eq!(received(&mut inbox_a), [Opcode::ServerEntityCommand]);
        players.moved(b, &[EntityCommand::SetTime { time: 5 }]);
        assert!(received(&mut inbox_a).is_empty(), "time alone changes nothing");
        players.moved(b, &[EntityCommand::SetPosition { position: [300.0, 0.0, 0.0], blend: true }]);
        assert_eq!(received(&mut inbox_a), [Opcode::ServerEntityCommand, Opcode::ServerEntityDestroy]);
        assert_eq!(
            received(&mut inbox_b),
            [Opcode::ServerEntityDestroy, Opcode::ServerEntityCreate, Opcode::ServerSetUnitPathType]
        );
        assert_eq!(received(&mut inbox_c), [Opcode::ServerEntityCreate, Opcode::ServerSetUnitPathType]);

        players.talk(b, LOCAL_CHAT_RANGE, packet(&ServerPlayerChanged::default()), |_| false);
        assert_eq!(received(&mut inbox_c), [Opcode::ServerPlayerChanged], "within chat range");
        assert!(received(&mut inbox_a).is_empty() && received(&mut inbox_b).is_empty());

        let (world, movement) = players.leave(b).unwrap();
        assert_eq!((world, movement.position), (870, [300.0, 0.0, 0.0]));
        assert_eq!(received(&mut inbox_c), [Opcode::ServerEntityDestroy]);
        assert_eq!(players.len(), 2);
        assert!(players.leave(b).is_none());
    }

    #[test]
    fn players_see_the_world_entities_within_range() {
        use crate::entities::spawns;
        use crate::game_data::GameData;
        use starcore_database::WorldEntity;

        let players = Players::new();
        // A player already there sees the entities as soon as the world loads.
        let (first, mut first_inbox, _) = arrive(&players, 1, [0.0; 3]);
        let row = |id: u32, x: f32| WorldEntity {
            id,
            entity_type: 5,
            creature: 7,
            world: 870,
            position: [x, 0.0, 0.0],
            ..Default::default()
        };
        let (spawned, left_out) = spawns(&GameData::default(), &[row(1, 50.0), row(2, 200.0), row(3, 1000.0)]);
        assert!(left_out.is_empty());
        assert!(!players.has_world(870));
        assert_eq!(players.add_world(870, spawned.clone()), 3);
        assert!(players.has_world(870));
        assert_eq!(players.add_world(870, spawned), 3, "loaded once");
        assert_eq!(received(&mut first_inbox), [Opcode::ServerEntityCreate]);
        let near = players.seen_entities(first);
        assert_eq!(near.len(), 1);
        assert!(near[0] != first, "players and entities share the guids");

        // A newcomer gets the entities it sees with its entry; walking brings others into view and takes them away.
        let (second, mut second_inbox, seen) = arrive(&players, 2, [100.0, 0.0, 0.0]);
        assert_eq!(
            seen,
            [
                Opcode::ServerEntityCreate,
                Opcode::ServerSetUnitPathType,
                Opcode::ServerEntityCreate,
                Opcode::ServerEntityCreate
            ],
            "the first player, then the entities at 50 and 200"
        );
        assert_eq!(players.seen_entities(second).len(), 2);
        assert_eq!(received(&mut first_inbox), [Opcode::ServerEntityCreate, Opcode::ServerSetUnitPathType]);
        players.moved(second, &[EntityCommand::SetPosition { position: [950.0, 0.0, 0.0], blend: false }]);
        assert_eq!(
            received(&mut second_inbox),
            [
                Opcode::ServerEntityDestroy,
                Opcode::ServerEntityDestroy,
                Opcode::ServerEntityDestroy,
                Opcode::ServerEntityCreate
            ],
            "the first player and both entities go, the one at 1000 comes"
        );
        let (_, _, seen) = arrive(&players, 3, [0.0, 0.0, 50.0]);
        assert_eq!(seen.len(), 3, "the first player (entity and path) and the entity at 50");
    }

    #[test]
    fn commands_by_group() {
        let mut movement = Movement::new([1.0, 2.0, 3.0], [0.5, 0.0, 0.0]);
        assert_eq!(
            movement.commands(),
            [
                EntityCommand::SetPlatform { unit_id: 0 },
                EntityCommand::SetPosition { position: [1.0, 2.0, 3.0], blend: false },
                EntityCommand::SetVelocityDefaults { blend: false },
                EntityCommand::SetMoveDefaults { blend: false },
                EntityCommand::SetRotation { rotation: [0.5, 0.0, 0.0], blend: false },
                EntityCommand::SetScale { scale: PackedF32(1.0), blend: false },
                EntityCommand::SetStateDefault { strafe: false },
                EntityCommand::SetModeDefault { unused: false },
            ],
            "what each group starts with"
        );
        assert_eq!(movement.initial_commands()[STATE], EntityCommand::SetState { state: 0 });
        assert_eq!(
            movement.initial_commands()[VELOCITY],
            EntityCommand::SetVelocity { velocity: PackedVector3([0.0; 3]), blend: false }
        );
        assert!(movement.apply(&EntityCommand::SetState { state: 0x41 }));
        assert!(movement.apply(&EntityCommand::SetPosition { position: [4.0, 5.0, 6.0], blend: true }));
        assert!(!movement.apply(&EntityCommand::SetScale { scale: PackedF32(2.0), blend: false }));
        let commands = movement.commands();
        assert_eq!(commands[POSITION], EntityCommand::SetPosition { position: [4.0, 5.0, 6.0], blend: true });
        assert_eq!(commands[STATE], EntityCommand::SetState { state: 0x41 });
        assert_eq!(commands[SCALE], EntityCommand::SetScale { scale: PackedF32(1.0), blend: false });
        assert_eq!(
            movement.initial_commands()[POSITION],
            EntityCommand::SetPosition { position: [4.0, 5.0, 6.0], blend: false },
            "defaults keep the current position"
        );
    }
}
