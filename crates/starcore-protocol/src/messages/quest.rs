//! Quests (NexusForever's `Message/Model` quest messages): the quest log, its changes, and what the client asks of
//! it; the dialog of quest givers and the communicator.

use super::player::ItemLocation;
use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::{Field, Message};

/// `QuestState` values.
pub mod quest_state {
    pub const UNKNOWN: u8 = 0;
    pub const ACCEPTED: u8 = 1;
    pub const ACHIEVED: u8 = 2;
    pub const COMPLETED: u8 = 3;
    pub const BOTCHED: u8 = 4;
    pub const MENTIONED: u8 = 5;
    pub const ABANDONED: u8 = 6;
    pub const IGNORED: u8 = 7;
}

/// `QuestStateFlags` values.
pub mod quest_state_flags {
    pub const TRACKED: u32 = 0x02;
}

/// A quest done (`ServerQuestInit.QuestComplete`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct QuestComplete {
    #[field(bits = 15)]
    pub quest_id: u16,
    /// A repeatable quest that has not reset yet.
    pub completed_today: bool,
}

/// A quest known but not under way: mentioned, ignored or failed (`ServerQuestInit.QuestInactive`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct QuestInactive {
    #[field(bits = 15)]
    pub quest_id: u16,
    /// [`quest_state`].
    #[field(bits = 4)]
    pub state: u8,
}

/// An objective's progress (`ServerQuestInit.QuestActive.Objective`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuestObjectiveProgress {
    /// A count, or thousandths for an objective that counts in parts of a whole.
    pub progress: u32,
    pub time_elapsed: u32,
}

/// A quest under way (`ServerQuestInit.QuestActive`): the objectives' progress, the quest's time, then the objectives'
/// times.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestActive {
    pub quest_id: u16,
    /// [`quest_state`].
    pub state: u8,
    /// A `QuestObjective` id; NexusForever leaves it 0.
    pub quest_objective_id: u32,
    /// [`quest_state_flags`].
    pub flags: u32,
    pub objectives: Vec<QuestObjectiveProgress>,
    pub quest_time_elapsed: u32,
}

impl Field for QuestActive {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(u64::from(self.quest_id), 15);
        w.write_bits(u64::from(self.state), 4);
        w.write_u32(self.quest_objective_id);
        w.write_u32(self.flags);
        w.write_u32(self.objectives.len() as u32);
        for objective in &self.objectives {
            w.write_u32(objective.progress);
        }
        w.write_u32(self.quest_time_elapsed);
        for objective in &self.objectives {
            w.write_u32(objective.time_elapsed);
        }
    }

    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let quest_id = r.read_bits(15)? as u16;
        let state = r.read_bits(4)? as u8;
        let quest_objective_id = r.read_u32()?;
        let flags = r.read_u32()?;
        let count = r.read_u32()?;
        let mut objectives = Vec::new();
        for _ in 0..count {
            objectives.push(QuestObjectiveProgress { progress: r.read_u32()?, time_elapsed: 0 });
        }
        let quest_time_elapsed = r.read_u32()?;
        for objective in &mut objectives {
            objective.time_elapsed = r.read_u32()?;
        }
        Ok(Self { quest_id, state, quest_objective_id, flags, objectives, quest_time_elapsed })
    }
}

/// A quest changes state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerQuestStateChange)]
pub struct ServerQuestStateChange {
    #[field(bits = 15)]
    pub quest_id: u16,
    /// [`quest_state`], on 32 bits.
    pub quest_state: u32,
    pub quest_objective_id: u32,
}

/// An objective's progress changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerQuestObjectiveUpdate)]
pub struct ServerQuestObjectiveUpdate {
    #[field(bits = 15)]
    pub quest_id: u16,
    /// The objective's place in its quest, not its `QuestObjective` id.
    pub quest_objective_index: u32,
    /// Its progress: a count, or thousandths.
    pub completed: u32,
}

/// Takes a quest, from a quest giver, the communicator or an item (`ItemLocation` 300 when there is none).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientQuestAccept)]
pub struct ClientQuestAccept {
    pub item_location: ItemLocation,
    #[field(bits = 15)]
    pub quest_id: u16,
}

/// The `ItemLocation` of a quest not taken from an item.
pub const NO_ITEM_LOCATION: u16 = 300;

/// Hands a quest in, with the reward chosen (0: none).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientQuestComplete)]
pub struct ClientQuestComplete {
    #[field(bits = 15)]
    pub quest_id: u16,
    #[field(bits = 15)]
    pub reward_selection: u16,
    /// Handed in through the communicator rather than to a quest receiver.
    pub is_communicator_msg: bool,
}

/// Gives a quest up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientQuestAbandon)]
pub struct ClientQuestAbandon {
    #[field(bits = 15)]
    pub quest_id: u16,
}

/// Shows a quest in the tracker or not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientQuestSetTracked)]
pub struct ClientQuestSetTracked {
    #[field(bits = 15)]
    pub quest_id: u16,
    pub tracked: bool,
}

/// Ignores a quest, or stops ignoring it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientQuestSetIgnore)]
pub struct ClientQuestSetIgnore {
    #[field(bits = 15)]
    pub quest_id: u16,
    pub ignore: bool,
}

/// Starts a failed quest again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientQuestRetry)]
pub struct ClientQuestRetry {
    #[field(bits = 15)]
    pub quest_id: u16,
}

/// Opens the dialog of a unit, where its quests are offered and handed in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerDialogStart)]
pub struct ServerDialogStart {
    pub dialog_unit_id: u32,
    pub unused: bool,
}

/// A call on the communicator (a `CommunicatorMessages` row).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCommunicatorMessage)]
pub struct ServerCommunicatorMessage {
    #[field(bits = 15)]
    pub communicator_messages_id: u16,
    /// The client checks the message's conditions before it shows it.
    pub check_conditions: bool,
}

/// The player answers a call on the communicator, or lets it go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientCommunicatorAction)]
pub struct ClientCommunicatorAction {
    #[field(bits = 15)]
    pub quest_id: u32,
    pub engaged: bool,
}

/// Uses a unit at the end of its activation cast (a client side interaction).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientActivateUnitCast)]
pub struct ClientActivateUnitCast {
    pub client_spell_cast_unique_id: u32,
    pub unit_id: u32,
}

/// Uses a unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientActivateUnit)]
pub struct ClientActivateUnit {
    pub unit_id: u32,
}
