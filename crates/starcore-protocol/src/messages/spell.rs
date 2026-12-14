//! Messages of spells (NexusForever's `Message/Model/Spell` and the spell parts of `Shared`): what the client asks to
//! cast or stop, and what the server shows of a cast: its start, its effects, its failures and cooldowns.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::{Field, Message};

/// `CastResult` values (written in 9 bits).
pub mod cast_result {
    pub const OK: u16 = 0x00;
    pub const SPELL_CANCELLED: u16 = 0x06;
    pub const SPELL_GLOBAL_COOLDOWN: u16 = 0x0E;
    pub const SPELL_COOLDOWN: u16 = 0x0F;
    pub const CASTER_CANNOT_BE_DEAD: u16 = 0x39;
    pub const SPELL_NO_CHARGES: u16 = 0xB6;
}

/// `CombatResult` values.
pub mod combat_result {
    pub const AVOID: u8 = 0;
    pub const CRITICAL: u8 = 1;
    pub const HIT: u8 = 2;
}

/// The client casts the spell of an ability book slot (`ClientCastSpell`). NexusForever ignores the target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientCastSpell)]
pub struct ClientCastSpell {
    pub client_spell_cast_unique_id: u32,
    pub bag_index: u16,
    pub target_unit_id: u32,
    pub button_pressed: bool,
}

/// The client presses or releases the key of a spell that repeats while held (`ClientCastSpellContinuous`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientCastSpellContinuous)]
pub struct ClientCastSpellContinuous {
    pub bag_index: u16,
    pub target_unit_id: u32,
    pub button_pressed: bool,
}

/// The client stops one of its casts (`ClientSpellStopCast`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientSpellStopCast)]
pub struct ClientSpellStopCast {
    pub server_unique_id: u32,
    #[field(bits = 9)]
    pub cast_result: u16,
    pub cancelled: bool,
}

/// Where a unit is when a spell starts or goes off (`InitialPosition`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct InitialPosition {
    pub unit_id: u32,
    pub target_flags: u8,
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

/// Where a telegraph of a spell is (`TelegraphPosition`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct TelegraphPosition {
    pub telegraph_id: u16,
    pub attached_unit_id: u32,
    pub target_flags: u8,
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

/// A spell starts: its cast bar and telegraphs (`ServerSpellStart`).
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerSpellStart)]
pub struct ServerSpellStart {
    pub server_unique_id: u32,
    #[field(bits = 18)]
    pub spell4_id: u32,
    #[field(bits = 18)]
    pub root_spell4_id: u32,
    #[field(bits = 18)]
    pub parent_spell4_id: u32,
    pub caster_id: u32,
    /// The official server sent values here, which the client does not use.
    pub unused: u16,
    pub primary_target_id: u32,
    pub field_position: [f32; 3],
    pub yaw: f32,
    #[field(count = 8)]
    pub initial_position_data: Vec<InitialPosition>,
    #[field(count = 8)]
    pub telegraph_position_data: Vec<TelegraphPosition>,
    pub user_initiated_spell_cast: bool,
    pub use_creature_overrides: bool,
}

/// What a damage effect did beyond the main hit (`SpellEffectResult.AdditionalEffectResult`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct AdditionalEffectResult {
    pub raw_damage: u32,
    pub amount: u32,
    pub overheal: u32,
    pub absorption: u32,
    pub shield: u32,
    pub glance_or_absorb: u32,
    pub overkill: u32,
    #[field(bits = 3)]
    pub combat_result: u8,
}

/// What a damage effect did to a target (`SpellEffectResult`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct SpellEffectResult {
    pub raw_damage: u32,
    pub raw_scaled_damage: u32,
    pub absorbed_amount: u32,
    pub shield_absorb_amount: u32,
    pub adjusted_damage: u32,
    pub overkill_amount: u32,
    pub glance: u32,
    pub killed_target: bool,
    #[field(bits = 4)]
    pub combat_result: u8,
    /// `DamageType`.
    #[field(bits = 3)]
    pub damage_type: u8,
    #[field(count = 8)]
    pub additional_effect_results: Vec<AdditionalEffectResult>,
}

/// An effect of a spell on a target (`EffectInfo`): type 1 carries what it did, the others a zero bit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectInfo {
    /// `Spell4Effects` id (19 bits).
    pub spell4_effect_id: u32,
    pub effect_unique_id: u32,
    pub delay_time: u32,
    pub time_remaining: i32,
    /// 2 bits.
    pub info_type: u8,
    /// Written only for type 1.
    pub effect_result_data: SpellEffectResult,
}

impl Field for EffectInfo {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(u64::from(self.spell4_effect_id), 19);
        w.write_u32(self.effect_unique_id);
        w.write_u32(self.delay_time);
        self.time_remaining.write_field(w, None);
        w.write_bits(u64::from(self.info_type), 2);
        if self.info_type == 1 {
            self.effect_result_data.write_field(w, None);
        } else {
            w.write_bits(0, 1);
        }
    }

    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let spell4_effect_id = r.read_bits(19)? as u32;
        let effect_unique_id = r.read_u32()?;
        let delay_time = r.read_u32()?;
        let time_remaining = i32::read_field(r, None)?;
        let info_type = r.read_bits(2)? as u8;
        let effect_result_data = if info_type == 1 {
            SpellEffectResult::read_field(r, None)?
        } else {
            r.read_bits(1)?;
            SpellEffectResult::default()
        };
        Ok(Self { spell4_effect_id, effect_unique_id, delay_time, time_remaining, info_type, effect_result_data })
    }
}

/// A unit a spell reached, and its effects on it (`TargetInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct TargetInfo {
    pub unit_id: u32,
    pub ndx: u8,
    pub target_flags: u8,
    pub instance_count: u16,
    #[field(bits = 4)]
    pub combat_result: u8,
    #[field(count = 8)]
    pub effect_info_data: Vec<EffectInfo>,
}

/// A missile a spell fires (`ServerSpellGo.MissileInfo`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct MissileInfo {
    pub caster_position: [f32; 3],
    pub missile_travel_time: u32,
    pub target_id: u32,
    pub target_position: [f32; 3],
    pub hit_position: bool,
}

/// A spell goes off: whom it reached and what it did (`ServerSpellGo`).
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerSpellGo)]
pub struct ServerSpellGo {
    pub server_unique_id: u32,
    pub ignore_cooldown: bool,
    pub primary_destination: [f32; 3],
    #[field(count = 8)]
    pub target_info_data: Vec<TargetInfo>,
    #[field(count = 8)]
    pub initial_position_data: Vec<InitialPosition>,
    #[field(count = 8)]
    pub telegraph_position_data: Vec<TelegraphPosition>,
    #[field(count = 8)]
    pub missile_info_data: Vec<MissileInfo>,
    /// An `sbyte` NexusForever writes with its `int` overload, in 32 bits.
    pub phase: i32,
}

/// A cast failed before it started (`ServerSpellCastResult`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerSpellCastResult)]
pub struct ServerSpellCastResult {
    pub client_spell_cast_unique_id: u32,
    #[field(bits = 18)]
    pub spell4_id: u32,
    #[field(bits = 9)]
    pub cast_result: u16,
}

/// A cast of the player was stopped (`ServerSpellInterrupted1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerSpellInterrupted1)]
pub struct ServerSpellInterrupted {
    pub server_unique_id: u32,
    #[field(bits = 9)]
    pub cast_result: u16,
    pub caster_unit_id: u32,
    pub cancel_cast: bool,
}

/// A cooldown (`Cooldown`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct Cooldown {
    #[field(bits = 3)]
    pub cooldown_type: u8,
    #[field(bits = 18)]
    pub spell_id: u32,
    pub type_id: u32,
    /// Milliseconds.
    pub time_remaining: u32,
}

/// A spell's cooldown starts (`ServerSpellCooldownStart`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerSpellCooldownStart)]
pub struct ServerSpellCooldownStart {
    pub cooldown: Cooldown,
}

/// How many charges an ability has left (`ServerSpellAbilityCharges`); the spell is its `Spell4Base` id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerSpellAbilityCharges)]
pub struct ServerSpellAbilityCharges {
    #[field(bits = 18)]
    pub spell_id: u32,
    pub ability_charge_count: u32,
}

/// A spell learnt, or its tier changed (`ServerSpellUpdate`): `Spell4Base` id, tier, action set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerSpellUpdate)]
pub struct ServerSpellUpdate {
    #[field(bits = 18)]
    pub spell4_base_id: u32,
    #[field(bits = 4)]
    pub tier_index: u8,
    #[field(bits = 3)]
    pub spec_index: u8,
    pub activated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_info_without_result_has_a_zero_bit() {
        let info = EffectInfo { spell4_effect_id: 3, effect_unique_id: 4, time_remaining: -1, ..Default::default() };
        let mut w = BitWriter::new();
        info.write_field(&mut w, None);
        let bytes = w.finish();
        // 19 + 32 + 32 + 32 + 2 + 1 bits.
        assert_eq!(bytes.len(), 15);
        assert_eq!(EffectInfo::read_field(&mut BitReader::new(&bytes), None).unwrap(), info);
    }
}
