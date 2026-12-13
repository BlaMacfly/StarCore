//! The characters in the game, shared by every connection (NexusForever's maps): who sees whom, the movement each
//! client sends to those who see it, and local chat.
//!
//! NexusForever splits a map into grids and checks the distance to the entities of the grids around a player;
//! StarCore compares the distances between the players of a world directly, which gives the same result for players.
//! Everything one connection sends another goes through the other's [`Outbox`] as an inner packet, which that
//! connection encrypts with its own keys.

use crate::player::packet;
use starcore_protocol::messages::entity::{
    EntityCommand, PackedF32, PackedVector3, ServerEntityCommand, ServerEntityCreate, ServerEntityDestroy,
    ServerPlayerChanged, ServerSetUnitPathType,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use tokio::sync::mpsc;

/// `BaseMap.DefaultVisionRange`.
pub const VISION_RANGE: f32 = 128.0;
/// `GlobalChatManager.LocalChatDistance`: how far say, yell and emote carry.
pub const LOCAL_CHAT_RANGE: f32 = 155.0;

/// An inner packet (opcode then message) for a connection to encrypt and send.
pub type Packet = Arc<[u8]>;
/// Where a connection receives what the others send it.
pub type Outbox = mpsc::UnboundedSender<Packet>;

fn shared(message: Vec<u8>) -> Packet {
    message.into()
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt()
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
}

#[derive(Debug)]
struct Present {
    account_id: u32,
    character_id: u64,
    world_id: u16,
    path: u8,
    entity: ServerEntityCreate,
    movement: Movement,
    /// The entity's time counts from here (`TimeCommandGroup`, reset when the entity is created).
    entered: Instant,
    visible: HashSet<u32>,
    outbox: Outbox,
    /// While the player enters: what it is sent, which [`Players::enter`] returns instead of the outbox, so that the
    /// entities it sees come before the rest of the entry, as with NexusForever.
    held: Option<Vec<Packet>>,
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

    fn send(&mut self, packet: &Packet) {
        match &mut self.held {
            Some(held) => held.push(packet.clone()),
            // A connection that has gone has nobody left to tell.
            None => drop(self.outbox.send(packet.clone())),
        }
    }
}

#[derive(Debug, Default)]
struct State {
    last_guid: u32,
    players: HashMap<u32, Present>,
}

impl State {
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
                other != guid && p.world_id == world_id && distance(p.movement.position, position) <= VISION_RANGE
            })
            .map(|(&other, _)| other)
            .collect();
        let before = me.visible.clone();
        let mut appearing: Vec<u32> = now.difference(&before).copied().collect();
        let mut leaving: Vec<u32> = before.difference(&now).copied().collect();
        appearing.sort_unstable();
        leaving.sort_unstable();
        for other in leaving {
            self.hide(guid, other);
            self.hide(other, guid);
        }
        for other in appearing {
            self.show(guid, other);
            self.show(other, guid);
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

    fn state(&self) -> MutexGuard<'_, State> {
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

    /// Adds a player to its world (`Player.OnAddToMap`'s vision update). Returns its guid and what its client must
    /// receive now: its own entity, then those of the players it sees. Those who see it are sent its entity through
    /// their outboxes.
    pub fn enter(&self, arrival: Arrival) -> (u32, Vec<Packet>) {
        let mut state = self.state();
        state.last_guid = state.last_guid.wrapping_add(1).max(1);
        while state.players.contains_key(&state.last_guid) {
            state.last_guid = state.last_guid.wrapping_add(1).max(1);
        }
        let guid = state.last_guid;
        let present = Present {
            account_id: arrival.account_id,
            character_id: arrival.character_id,
            world_id: arrival.world_id,
            path: arrival.path,
            entity: arrival.entity,
            movement: arrival.movement,
            entered: Instant::now(),
            visible: HashSet::new(),
            outbox: arrival.outbox,
            held: Some(Vec::new()),
        };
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
    pub fn talk(&self, guid: u32, range: f32, message: Vec<u8>) {
        let mut state = self.state();
        let Some(me) = state.players.get(&guid) else { return };
        let (world_id, position) = (me.world_id, me.movement.position);
        let message = shared(message);
        for (&other, player) in &mut state.players {
            if other != guid && player.world_id == world_id && distance(player.movement.position, position) <= range {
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

    /// Where a player is: its world and movement.
    pub fn position(&self, guid: u32) -> Option<(u16, Movement)> {
        self.state().players.get(&guid).map(|p| (p.world_id, p.movement.clone()))
    }

    /// Takes a player out of the game; those who saw it are told. Returns where it was.
    pub fn leave(&self, guid: u32) -> Option<(u16, Movement)> {
        let mut state = self.state();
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_protocol::Opcode;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// Returns the guid, the outbox, and what else the player saw on entering.
    fn arrive(players: &Players, account_id: u32, position: [f32; 3]) -> (u32, UnboundedReceiver<Packet>, Vec<Opcode>) {
        let (outbox, inbox) = mpsc::unbounded_channel();
        let arrival = Arrival {
            account_id,
            character_id: u64::from(account_id) * 10,
            world_id: 870,
            path: 2,
            entity: ServerEntityCreate::default(),
            movement: Movement::new(position, [0.0; 3]),
            outbox,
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

    fn received(inbox: &mut UnboundedReceiver<Packet>) -> Vec<Opcode> {
        std::iter::from_fn(|| inbox.try_recv().ok()).map(|p| opcode(&p)).collect()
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

        players.talk(b, LOCAL_CHAT_RANGE, packet(&ServerPlayerChanged::default()));
        assert_eq!(received(&mut inbox_c), [Opcode::ServerPlayerChanged], "within chat range");
        assert!(received(&mut inbox_a).is_empty() && received(&mut inbox_b).is_empty());

        let (world, movement) = players.leave(b).unwrap();
        assert_eq!((world, movement.position), (870, [300.0, 0.0, 0.0]));
        assert_eq!(received(&mut inbox_c), [Opcode::ServerEntityDestroy]);
        assert_eq!(players.len(), 2);
        assert!(players.leave(b).is_none());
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
