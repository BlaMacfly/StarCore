//! Messages of combat (NexusForever's `Message/Model/Combat`, `ServerCombatLog` and the unit updates combat sends):
//! targets, threat, combat state, death, and the combat log.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::{Field, Message};

/// `CombatLogType` values StarCore sends.
pub mod combat_log_type {
    pub const DEFLECT: u8 = 17;
}

/// `StandState` values (4 bits).
pub mod stand_state {
    /// Standing in a combat pose.
    pub const STAND: u8 = 0;
    /// Standing idle.
    pub const STATE0: u8 = 3;
}

/// The client selects a unit, or nothing with 0 (`ClientEntitySelect`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientEntitySelect)]
pub struct ClientEntitySelect {
    pub guid: u32,
}

/// A unit's target changed (`ServerEntityTargetUnit`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityTargetUnit)]
pub struct ServerEntityTargetUnit {
    pub unit_id: u32,
    pub new_target_id: u32,
    pub threat_level: u32,
}

/// A unit died or came back (`ServerEntityDeathState`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityDeathState)]
pub struct ServerEntityDeathState {
    pub unit_id: u32,
    pub dead: bool,
    #[field(bits = 5)]
    pub reason: u8,
    pub rez_health: u32,
}

/// A unit entered or left combat (`ServerUnitEnteredCombat`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerUnitEnteredCombat)]
pub struct ServerUnitEnteredCombat {
    pub unit_id: u32,
    pub in_combat: bool,
}

/// The five units a unit hates most, with their threat (`ServerEntityThreatListUpdate`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityThreatListUpdate)]
pub struct ServerEntityThreatListUpdate {
    pub src_unit_id: u32,
    pub threat_unit_ids: [u32; 5],
    pub threat_levels: [u32; 5],
}

/// A unit's threat towards another (`ServerEntityThreatUpdate`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityThreatUpdate)]
pub struct ServerEntityThreatUpdate {
    pub unit_id: u32,
    pub target_id: u32,
    pub threat_level: u32,
}

/// `UpdateHealthMask` values (18 bits) of [`ServerPlayerHealthUpdate`].
pub mod update_health_mask {
    pub const NONE: u32 = 0;
    pub const FALL_DAMAGE: u32 = 0x0040;
    pub const SUFFOCATE_DAMAGE: u32 = 0x0200;
}

/// A creature turned on a player (`ServerEntityAggroSwitch`): the client plays its aggro sound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityAggroSwitch)]
pub struct ServerEntityAggroSwitch {
    pub unit_id: u32,
    pub target_id: u32,
}

/// A player's own health, as only it is told (`ServerPlayerHealthUpdate`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerPlayerHealthUpdate)]
pub struct ServerPlayerHealthUpdate {
    pub unit_id: u32,
    pub health: u32,
    /// `UpdateHealthMask`.
    #[field(bits = 18)]
    pub mask: u32,
}

/// A unit's stand state changed (`ServerEntityStandState`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityStandState)]
pub struct ServerEntityStandState {
    pub guid: u32,
    #[field(bits = 4)]
    pub stand_state: u8,
    #[field(bits = 14)]
    pub emote_id: u32,
}

/// Who cast what on whom, in a combat log entry (`CombatLogCastData`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct CombatLogCastData {
    pub caster_id: u32,
    pub target_id: u32,
    #[field(bits = 18)]
    pub spell_id: u32,
    #[field(bits = 4)]
    pub combat_result: u8,
}

/// A combat log entry, written as its 6-bit `CombatLogType` then its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombatLog {
    /// `CombatLogDeflect`: the target deflected the effect.
    Deflect { multi_hit: bool, cast_data: CombatLogCastData },
}

impl Field for CombatLog {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        match self {
            Self::Deflect { multi_hit, cast_data } => {
                w.write_bits(u64::from(combat_log_type::DEFLECT), 6);
                w.write_bool(*multi_hit);
                cast_data.write_field(w, None);
            }
        }
    }

    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        match r.read_bits(6)? as u8 {
            combat_log_type::DEFLECT => {
                Ok(Self::Deflect { multi_hit: r.read_bool()?, cast_data: CombatLogCastData::read_field(r, None)? })
            }
            _ => Err(ReadError::InvalidValue("combat log type")),
        }
    }
}

/// An entry for the combat log (`ServerCombatLog`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Message)]
#[message(server, opcode = ServerCombatLog)]
pub struct ServerCombatLog {
    pub combat_log: CombatLog,
}
