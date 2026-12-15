//! Casting spells (NexusForever's `Spell`, `UnitEntity.CastSpell` and the cooldowns of `SpellManager`): the checks,
//! the start, the execution once the cast time is over, the targets, the effects, and what everyone around sees.
//!
//! A spell starts at once and executes on the first world update after its cast time, even a cast time of zero, as
//! with NexusForever. A player's telegraphs are placed when the spell executes, a creature's when it starts. The
//! spell is then over: none of the handled effects lasts.
//!
//! Effects NexusForever handles but StarCore does not port yet (property modifiers, teleports, mounts, unlocks...)
//! reach the client as NexusForever sends them but change nothing. Differences with NexusForever:
//! - Prerequisites are not checked (NexusForever checks the caster's for players).
//! - A player casts the tier of the spell it knows; NexusForever casts the first tier of the spells it loads.

use crate::combat::{Charges, Unit, UnitKind};
use crate::damage::{self, Damage, Outcome};
use crate::game_data::GameData;
use crate::player::packet;
use crate::players::State;
use crate::spell_data::{SpellEffect, SpellEntry, effect_type};
use crate::telegraph::{CELL_SIZE, HIT_RADIUS, Telegraph, cell_of};
use starcore_protocol::messages::combat::{CombatLog, CombatLogCastData, ServerCombatLog};
use starcore_protocol::messages::spell::{
    Cooldown, EffectInfo, InitialPosition, ServerSpellAbilityCharges, ServerSpellCastResult, ServerSpellCooldownStart,
    ServerSpellGo, ServerSpellInterrupted, ServerSpellStart, SpellEffectResult, TargetInfo, TelegraphPosition,
    cast_result, combat_result,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// `SpellEffectTargetFlags`.
pub mod target_flags {
    pub const CASTER: u8 = 1;
    /// The primary target.
    pub const TARGET: u8 = 2;
    pub const TELEGRAPH: u8 = 4;
}

/// `CooldownType.Spell4`.
const COOLDOWN_TYPE_SPELL4: u8 = 1;

/// A spell being cast.
#[derive(Debug, Clone)]
pub(crate) struct Spell {
    pub casting_id: u32,
    pub caster: u32,
    pub entry: SpellEntry,
    pub parent: u32,
    /// `RootSpellInfo`: the spell itself, or the one that started the chain of proxies.
    pub root: u32,
    pub user_initiated: bool,
    /// The player's ability it was cast from (`CharacterSpell`), by `Spell4Base` id: it spends its charges.
    pub ability: Option<u32>,
    /// `PrimaryTargetId` (0: none). Players cast without one, as with NexusForever; creatures attack with one.
    pub primary_target: u32,
    pub execute_at: Instant,
    pub telegraphs: Vec<Telegraph>,
}

/// What starts a cast (`SpellParameters`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CastRequest {
    pub caster: u32,
    pub entry: SpellEntry,
    pub parent: u32,
    pub root: Option<u32>,
    pub user_initiated: bool,
    pub ability: Option<u32>,
    pub primary_target: u32,
}

/// An effect applied to a target (`SpellTargetEffectInfo`).
#[derive(Debug, Clone)]
struct EffectResult {
    effect_id: u32,
    effect: SpellEffect,
    damage: Option<Damage>,
    dropped: bool,
    logs: Vec<CombatLog>,
}

/// A target and what the spell did to it (`SpellTargetInfo`).
#[derive(Debug, Clone)]
struct Target {
    guid: u32,
    flags: u8,
    effects: Vec<EffectResult>,
}

/// A player's combat state as it enters: its spells and the charges of its abilities, full
/// (`CharacterSpell.InitialiseAbilityCharges`).
pub fn player_unit(game: &GameData, spells: &[(u32, u8)]) -> Unit {
    let mut unit = Unit { spells: spells.iter().copied().collect(), ..Default::default() };
    for &(base, tier) in spells {
        let Some(entry) = game.spells.spell(base, tier) else { continue };
        if entry.ability_charge_count > 0 {
            let recharge_time = Duration::from_millis(u64::from(entry.ability_recharge_time));
            unit.charges.insert(
                base,
                Charges {
                    count: entry.ability_charge_count,
                    max: entry.ability_charge_count,
                    recharge_count: entry.ability_recharge_count,
                    recharge_time,
                    remaining: recharge_time,
                },
            );
        }
    }
    unit
}

/// The charges a player's client is told of as its spells load, by `Spell4Base` id.
pub fn charge_messages(unit: &Unit) -> Vec<Vec<u8>> {
    let mut charges: Vec<(u32, u32)> = unit.charges.iter().map(|(&base, c)| (base, c.count)).collect();
    charges.sort_unstable();
    charges
        .into_iter()
        .map(|(spell_id, ability_charge_count)| packet(&ServerSpellAbilityCharges { spell_id, ability_charge_count }))
        .collect()
}

fn millis(duration: u32) -> Duration {
    Duration::from_millis(u64::from(duration))
}

impl State {
    fn next_casting_id(&mut self) -> u32 {
        self.last_casting_id = self.last_casting_id.wrapping_add(1);
        self.last_casting_id
    }

    fn next_effect_id(&mut self) -> u32 {
        self.last_effect_id = self.last_effect_id.wrapping_add(1);
        self.last_effect_id
    }

    /// A player casts one of its abilities (`CharacterSpell.Cast`).
    pub(crate) fn cast_ability(&mut self, game: &GameData, caster: u32, base: u32, now: Instant) {
        let Some(&tier) = self.units.get(&caster).and_then(|u| u.spells.get(&base)) else {
            tracing::debug!(caster, spell = base, "cast of an unknown ability");
            return;
        };
        let Some(&entry) = game.spells.spell(base, tier) else {
            tracing::warn!(caster, spell = base, tier, "ability without a spell");
            return;
        };
        let request = CastRequest {
            caster,
            entry,
            parent: 0,
            root: None,
            user_initiated: true,
            ability: Some(base),
            primary_target: 0,
        };
        self.cast(game, request, now);
    }

    /// `UnitEntity.CastSpell` and `Spell.Cast`.
    pub(crate) fn cast(&mut self, game: &GameData, request: CastRequest, now: Instant) {
        let caster = request.caster;
        if !self.is_alive(caster) {
            return;
        }
        // The id is taken before the checks, as NexusForever's constructor does.
        let casting_id = self.next_casting_id();
        let entry = request.entry;
        let player = self.is_player(caster);
        if player {
            let result = self.check_cast(&request, now);
            if result != cast_result::OK {
                let message =
                    ServerSpellCastResult { client_spell_cast_unique_id: 0, spell4_id: entry.id, cast_result: result };
                self.send_to(caster, &packet(&message).into());
                return;
            }
            if let Some(&cooldown) = game.spells.cooldowns.get(&entry.global_cooldown_id)
                && let Some(unit) = self.units.get_mut(&caster)
            {
                unit.global_cooldown = Some(now + millis(cooldown));
            }
        }
        let mut spell = Spell {
            casting_id,
            caster,
            entry,
            parent: request.parent,
            root: request.root.unwrap_or(entry.id),
            user_initiated: request.user_initiated,
            ability: request.ability,
            primary_target: request.primary_target,
            execute_at: now + millis(entry.cast_time),
            telegraphs: Vec::new(),
        };
        // Creatures are assumed to stand still while they cast.
        if !player {
            spell.telegraphs = self.telegraphs(game, caster, &entry);
        }
        self.send_spell_start(&spell);
        self.spells.push(spell);
    }

    /// `Spell.CheckCast`, for a player: cooldowns and charges.
    fn check_cast(&self, request: &CastRequest, now: Instant) -> u16 {
        let Some(unit) = self.units.get(&request.caster) else { return cast_result::OK };
        if unit.cooldowns.get(&request.entry.id).is_some_and(|&until| until > now) {
            return cast_result::SPELL_COOLDOWN;
        }
        if request.entry.global_cooldown_enum == 0 && unit.global_cooldown.is_some_and(|until| until > now) {
            return cast_result::SPELL_GLOBAL_COOLDOWN;
        }
        let charges = request.ability.and_then(|base| unit.charges.get(&base));
        if charges.is_some_and(|c| c.max > 0 && c.count == 0) {
            return cast_result::SPELL_NO_CHARGES;
        }
        cast_result::OK
    }

    /// `Spell.InitialiseTelegraphs`: where the caster stands now.
    fn telegraphs(&self, game: &GameData, caster: u32, entry: &SpellEntry) -> Vec<Telegraph> {
        let Some((position, yaw)) = self.place(caster) else { return Vec::new() };
        let player = self.is_player(caster);
        let rows = game.spells.telegraphs.get(&entry.id).map(Vec::as_slice).unwrap_or_default();
        rows.iter().map(|&damage| Telegraph::new(damage, position, yaw, player)).collect()
    }

    /// A unit's position, for the start and the end of spells.
    fn caster_position(&self, caster: u32) -> InitialPosition {
        let (position, yaw) = self.place(caster).unwrap_or_default();
        InitialPosition { unit_id: caster, target_flags: 3, position, yaw, pitch: 0.0 }
    }

    /// The primary target, if the caster sees it (`GetVisible`).
    fn primary_target(&self, spell: &Spell) -> Option<u32> {
        let target = spell.primary_target;
        (target != 0 && self.sees(spell.caster, target) && self.kind(target).is_some_and(UnitKind::is_unit))
            .then_some(target)
    }

    fn telegraph_positions(spell: &Spell, attached: u32) -> Vec<TelegraphPosition> {
        spell
            .telegraphs
            .iter()
            .map(|t| TelegraphPosition {
                telegraph_id: t.damage.id as u16,
                attached_unit_id: attached,
                target_flags: 3,
                position: t.position,
                yaw: t.yaw,
                pitch: 0.0,
            })
            .collect()
    }

    /// `Spell.SendSpellStart`: the initial position is the primary target's when there is one (NexusForever throws
    /// when it cannot see it; StarCore falls back on the caster).
    fn send_spell_start(&mut self, spell: &Spell) {
        let (field_position, yaw) = self.place(spell.caster).unwrap_or_default();
        let unit = self.primary_target(spell).unwrap_or(spell.caster);
        let initial = self.caster_position(unit);
        let message = ServerSpellStart {
            server_unique_id: spell.casting_id,
            spell4_id: spell.entry.id,
            root_spell4_id: spell.root,
            parent_spell4_id: spell.parent,
            caster_id: spell.caster,
            primary_target_id: spell.caster,
            field_position,
            yaw,
            initial_position_data: vec![initial],
            telegraph_position_data: Self::telegraph_positions(spell, unit),
            user_initiated_spell_cast: spell.user_initiated,
            ..Default::default()
        };
        self.send_to_viewers(spell.caster, packet(&message), true);
    }

    /// `UnitEntity.CancelSpellCast`: a player stops one of its casts.
    pub(crate) fn cancel_cast(&mut self, caster: u32, casting_id: u32) {
        if let Some(index) = self.spells.iter().position(|s| s.caster == caster && s.casting_id == casting_id) {
            let spell = self.spells.remove(index);
            self.interrupt(&spell, cast_result::SPELL_CANCELLED);
        }
    }

    /// Stops every cast of a unit (on death).
    pub(crate) fn cancel_casts(&mut self, caster: u32, result: u16) {
        let (cancelled, kept): (Vec<Spell>, Vec<Spell>) =
            std::mem::take(&mut self.spells).into_iter().partition(|s| s.caster == caster);
        self.spells = kept;
        for spell in cancelled {
            self.interrupt(&spell, result);
        }
    }

    /// `Spell.CancelCast`: only the caster is told.
    fn interrupt(&mut self, spell: &Spell, result: u16) {
        let message = ServerSpellInterrupted {
            server_unique_id: spell.casting_id,
            cast_result: result,
            caster_unit_id: 0,
            cancel_cast: true,
        };
        self.send_to(spell.caster, &packet(&message).into());
    }

    /// Executes the spells whose cast time is over; those cast meanwhile wait for the next update, as with
    /// NexusForever.
    pub(crate) fn execute_due(&mut self, game: &GameData, now: Instant) {
        let due: Vec<u32> = self.spells.iter().filter(|s| s.execute_at <= now).map(|s| s.casting_id).collect();
        for casting_id in due {
            // An earlier spell may have killed the caster, which cancelled this one.
            let Some(index) = self.spells.iter().position(|s| s.casting_id == casting_id) else { continue };
            let spell = self.spells.remove(index);
            self.execute(game, spell, now);
        }
    }

    /// `Spell.Execute`.
    fn execute(&mut self, game: &GameData, mut spell: Spell, now: Instant) {
        let caster = spell.caster;
        let player = self.is_player(caster);
        if player && spell.entry.cooldown != 0 {
            if let Some(unit) = self.units.get_mut(&caster) {
                unit.cooldowns.insert(spell.entry.id, now + millis(spell.entry.cooldown));
            }
            let cooldown = Cooldown {
                cooldown_type: COOLDOWN_TYPE_SPELL4,
                spell_id: spell.entry.id,
                type_id: spell.entry.id,
                time_remaining: spell.entry.cooldown,
            };
            self.send_to(caster, &packet(&ServerSpellCooldownStart { cooldown }).into());
        }

        // `SelectTargets`: the caster, the primary target, then whoever stands in the telegraphs.
        let mut targets = vec![Target { guid: caster, flags: target_flags::CASTER, effects: Vec::new() }];
        if let Some(guid) = self.primary_target(&spell) {
            targets.push(Target { guid, flags: target_flags::TARGET, effects: Vec::new() });
        }
        if player {
            spell.telegraphs = self.telegraphs(game, caster, &spell.entry);
        }
        for telegraph in &spell.telegraphs {
            for guid in self.telegraph_targets(caster, telegraph) {
                targets.push(Target { guid, flags: target_flags::TELEGRAPH, effects: Vec::new() });
            }
        }

        // `ExecuteEffects`: each effect takes an id and is applied to its targets in turn.
        let effects = game.spells.effects.get(&spell.entry.id).cloned().unwrap_or_default();
        for effect in effects {
            let effect_id = self.next_effect_id();
            for target in targets.iter_mut().filter(|t| u32::from(t.flags) & effect.target_flags != 0) {
                let result = self.apply_effect(game, &spell, target.guid, effect, effect_id, now);
                target.effects.push(result);
            }
        }

        // `CostSpell`.
        if let Some(base) = spell.ability
            && let Some(charges) = self.units.get_mut(&caster).and_then(|u| u.charges.get_mut(&base))
            && charges.max > 0
        {
            if charges.count == 0 {
                // NexusForever throws: two casts started while one charge was left.
                tracing::warn!(caster, spell = base, "cast without a charge left");
            } else {
                charges.count -= 1;
                let message = ServerSpellAbilityCharges { spell_id: base, ability_charge_count: charges.count };
                self.send_to(caster, &packet(&message).into());
            }
        }
        self.send_spell_go(&spell, &targets);
    }

    /// `Telegraph.GetTargets`: the units other than the caster in the map cells NexusForever searches, inside the
    /// telegraph. NexusForever searches around the telegraph by a size that is the height of squares and rectangles,
    /// and nothing around pies: those may miss units they cover.
    fn telegraph_targets(&self, caster: u32, telegraph: &Telegraph) -> Vec<u32> {
        let Some(world_id) = self.world_of(caster) else { return Vec::new() };
        let cells = telegraph.search_cells();
        let order: HashMap<(i32, i32), usize> = cells.iter().enumerate().map(|(i, &c)| (c, i)).collect();
        let xs = cells.iter().map(|c| c.0);
        let zs = cells.iter().map(|c| c.1);
        let (Some(min_x), Some(max_x), Some(min_z), Some(max_z)) =
            (xs.clone().min(), xs.max(), zs.clone().min(), zs.max())
        else {
            return Vec::new();
        };
        let low = [min_x as f32 * CELL_SIZE, min_z as f32 * CELL_SIZE];
        let high = [(max_x + 1) as f32 * CELL_SIZE, (max_z + 1) as f32 * CELL_SIZE];

        let mut found: Vec<(usize, u32)> = Vec::new();
        let mut consider = |guid: u32, position: [f32; 3]| {
            if guid == caster {
                return;
            }
            if let Some(&index) = order.get(&cell_of(position))
                && telegraph.contains(position, HIT_RADIUS)
            {
                found.push((index, guid));
            }
        };
        for (&guid, player) in &self.players {
            if player.world_id == world_id {
                consider(guid, player.movement.position);
            }
        }
        if let Some(world) = self.worlds.get(&world_id) {
            for (guid, spawn, position) in world.within(low, high) {
                if UnitKind::Entity(spawn.model().entity_type()).is_unit() {
                    consider(guid, position);
                }
            }
        }
        found.sort_unstable();
        found.into_iter().map(|(_, guid)| guid).collect()
    }

    /// The effect handlers NexusForever has: damage and proxies act, the others change nothing yet.
    fn apply_effect(
        &mut self,
        game: &GameData,
        spell: &Spell,
        target: u32,
        effect: SpellEffect,
        effect_id: u32,
        now: Instant,
    ) -> EffectResult {
        let mut result = EffectResult { effect_id, effect, damage: None, dropped: false, logs: Vec::new() };
        match effect.effect_type {
            effect_type::DAMAGE => {
                if !self.can_attack(game, target, spell.caster) {
                    return result;
                }
                let mut rng = std::mem::replace(&mut self.rng, damage::Rng::seeded(0));
                let outcome = match (self.combatant(spell.caster), self.combatant(target)) {
                    (Some(attacker), Some(victim)) => {
                        Some(damage::calculate(game, &attacker, &victim, &effect, &mut rng))
                    }
                    _ => None,
                };
                self.rng = rng;
                let Some(outcome) = outcome else { return result };
                match outcome {
                    Outcome::Deflected => {
                        result.dropped = true;
                        result.logs.push(CombatLog::Deflect {
                            multi_hit: false,
                            cast_data: CombatLogCastData {
                                caster_id: spell.caster,
                                target_id: target,
                                spell_id: spell.entry.id,
                                combat_result: combat_result::HIT,
                            },
                        });
                    }
                    Outcome::Hit(damage) => {
                        result.damage = Some(damage);
                        self.take_damage(game, spell.caster, target, &damage);
                    }
                }
            }
            effect_type::PROXY => match game.spells.spells.get(&effect.data_bits[0]) {
                Some(&entry) => {
                    let request = CastRequest {
                        caster: target,
                        entry,
                        parent: spell.entry.id,
                        root: Some(spell.root),
                        user_initiated: false,
                        ability: None,
                        primary_target: 0,
                    };
                    self.cast(game, request, now);
                }
                // NexusForever throws.
                None => {
                    tracing::warn!(spell = spell.entry.id, proxy = effect.data_bits[0], "proxy of an unknown spell")
                }
            },
            _ => {}
        }
        result
    }

    /// `Spell.SendSpellGo`: the combat logs, then what the spell did.
    fn send_spell_go(&mut self, spell: &Spell, targets: &[Target]) {
        let mut logs: Vec<CombatLog> = Vec::new();
        let mut target_info_data = Vec::new();
        for target in targets.iter().filter(|t| !t.effects.is_empty()) {
            if target.effects.iter().all(|e| e.dropped) {
                logs.extend(target.effects.iter().flat_map(|e| e.logs.iter().cloned()));
                continue;
            }
            let mut info = TargetInfo {
                unit_id: target.guid,
                target_flags: 1,
                instance_count: 1,
                combat_result: combat_result::HIT,
                ..Default::default()
            };
            for effect in &target.effects {
                if effect.dropped {
                    logs.extend(effect.logs.iter().cloned());
                    continue;
                }
                if effect.effect.effect_type == effect_type::PROXY {
                    continue;
                }
                let mut effect_info = EffectInfo {
                    spell4_effect_id: effect.effect.id,
                    effect_unique_id: effect.effect_id,
                    time_remaining: -1,
                    ..Default::default()
                };
                if let Some(damage) = effect.damage {
                    effect_info.info_type = 1;
                    effect_info.effect_result_data = SpellEffectResult {
                        raw_damage: damage.raw_damage,
                        raw_scaled_damage: damage.raw_scaled_damage,
                        shield_absorb_amount: damage.shield_absorb_amount,
                        adjusted_damage: damage.adjusted_damage,
                        combat_result: damage.combat_result,
                        damage_type: damage.damage_type as u8,
                        ..Default::default()
                    };
                }
                info.effect_info_data.push(effect_info);
                logs.extend(effect.logs.iter().cloned());
            }
            target_info_data.push(info);
        }
        let initial = self.caster_position(spell.caster);
        let message = ServerSpellGo {
            server_unique_id: spell.casting_id,
            ignore_cooldown: false,
            primary_destination: initial.position,
            target_info_data,
            initial_position_data: vec![initial],
            telegraph_position_data: Self::telegraph_positions(spell, spell.caster),
            missile_info_data: Vec::new(),
            phase: -1,
        };
        for combat_log in logs {
            self.send_to_viewers(spell.caster, packet(&ServerCombatLog { combat_log }), true);
        }
        self.send_to_viewers(spell.caster, packet(&message), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::RESPAWN_DELAY;
    use crate::entities::spawns;
    use crate::game_data::{CreatureEntry, UnitProperty};
    use crate::player::stat;
    use crate::players::{Arrival, Mail, Movement, Players};
    use crate::spell_data::TelegraphDamage;
    use crate::telegraph::shape;
    use starcore_database::WorldEntity;
    use starcore_protocol::Opcode;
    use starcore_protocol::messages::entity::{PropertyValue, ServerEntityCreate, StatData, StatValue, entity_type};
    use tokio::sync::mpsc::{self, UnboundedReceiver};

    const WORLD: u16 = 870;
    /// A spell hitting for 380 to 408 around its caster, from ability 10.
    const BOLT: u32 = 100;
    /// The same, with a 2 s cooldown and two charges, from ability 11.
    const CHARGED: u32 = 101;
    /// Proxies [`BOLT`] on its caster, from ability 12.
    const RELAY: u32 = 102;

    fn game() -> GameData {
        let mut game = GameData::default();
        for property in [7, 41] {
            game.unit_properties.insert(property, UnitProperty { default_value: 0.0, flags: 0, ..Default::default() });
        }
        let mut values = vec![0.0; 100];
        values[7] = 1000.0;
        game.creature_levels.insert(1, values);
        game.creature_level_count = 1;
        game.creatures.insert(500, CreatureEntry { archetype: 1, difficulty: 1, tier: 1 });
        game.creature_archetypes.insert(1, vec![1.0; 200]);
        game.creature_difficulties.insert(1, vec![1.0; 200]);
        game.base_quest_xp.insert(1, 100);

        let spells = &mut game.spells;
        let spell = |id, base| SpellEntry { id, base, tier: 1, ..Default::default() };
        spells.spells.insert(BOLT, spell(BOLT, 10));
        spells.spells.insert(
            CHARGED,
            SpellEntry {
                cooldown: 2000,
                ability_charge_count: 2,
                ability_recharge_time: 5000,
                ability_recharge_count: 1,
                ..spell(CHARGED, 11)
            },
        );
        spells.spells.insert(RELAY, SpellEntry { cast_time: 500, ..spell(RELAY, 12) });
        for (id, base) in [(BOLT, 10), (CHARGED, 11), (RELAY, 12)] {
            spells.tiers.insert((base, 1), id);
        }
        let damage = SpellEffect {
            id: 1000,
            target_flags: u32::from(target_flags::TELEGRAPH),
            effect_type: effect_type::DAMAGE,
            damage_type: damage::damage_type::PHYSICAL,
            data_bits: [1.0f32.to_bits(), 400, 0, 0],
            ..Default::default()
        };
        spells.effects.insert(BOLT, vec![damage]);
        spells.effects.insert(CHARGED, vec![SpellEffect { id: 1001, ..damage }]);
        let proxy = SpellEffect {
            id: 1002,
            target_flags: u32::from(target_flags::CASTER),
            effect_type: effect_type::PROXY,
            data_bits: [BOLT, 0, 0, 0],
            ..Default::default()
        };
        spells.effects.insert(RELAY, vec![proxy]);
        let circle = TelegraphDamage { id: 7, shape: shape::CIRCLE, params: [10.0, 0.0, 0.0], ..Default::default() };
        spells.telegraphs.insert(BOLT, vec![circle]);
        spells.telegraphs.insert(CHARGED, vec![circle]);
        game
    }

    fn creature(id: u32, position: [f32; 3]) -> WorldEntity {
        WorldEntity {
            id,
            entity_type: entity_type::NON_PLAYER,
            creature: 500,
            world: WORLD,
            position,
            faction1: 281,
            stats: vec![(stat::LEVEL, 1.0)],
            ..Default::default()
        }
    }

    /// A world with a creature next to the origin and one 50 away, and a player at the origin. Returns the guids
    /// of the player and of the two creatures.
    fn setup(game: &GameData) -> (Players, u32, u32, u32, UnboundedReceiver<Mail>) {
        let players = Players::new();
        let (spawned, left_out) = spawns(game, &[creature(1, [3.0, 0.0, 0.0]), creature(2, [50.0, 0.0, 0.0])]);
        assert!(left_out.is_empty());
        players.add_world(WORLD, spawned);
        let (outbox, inbox) = mpsc::unbounded_channel();
        let entity = ServerEntityCreate {
            faction1: 166,
            stats: vec![
                StatValue { stat: stat::HEALTH, value: StatData::Integer(500) },
                StatValue { stat: stat::LEVEL, value: StatData::Integer(1) },
            ],
            // `DamageDealtMultiplierPhysical`.
            properties: vec![PropertyValue { property: 141, base_value: 1.0, value: 1.0 }],
            ..Default::default()
        };
        let unit = player_unit(game, &[(10, 1), (11, 1), (12, 1)]);
        let arrival = Arrival {
            account_id: 1,
            character_id: 1,
            world_id: WORLD,
            path: 0,
            entity,
            movement: Movement::new([0.0; 3], [0.0; 3]),
            outbox,
            unit,
        };
        let (player, _) = players.enter(arrival);
        let seen = players.seen_entities(player);
        assert_eq!(seen.len(), 2);
        (players, player, seen[0], seen[1], inbox)
    }

    fn received(inbox: &mut UnboundedReceiver<Mail>) -> Vec<Opcode> {
        std::iter::from_fn(|| inbox.try_recv().ok())
            .filter_map(|mail| match mail {
                Mail::Packet(p) => Some(Opcode::from_u16(u16::from_le_bytes([p[0], p[1]])).unwrap()),
                Mail::Kill { .. } | Mail::Guild(_) | Mail::Letter(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_bolt_hits_what_stands_in_its_telegraph_until_it_dies() {
        let game = game();
        let (players, player, near, far, mut inbox) = setup(&game);
        players.cast_ability(&game, player, 10);
        assert_eq!(received(&mut inbox), [Opcode::ServerSpellStart], "nothing happens before the next update");
        players.tick(&game, Instant::now());
        let (health, _, in_combat, dead) = players.unit_status(near).unwrap();
        assert!((1000 - 408..=1000 - 380).contains(&health), "{health}");
        assert!(in_combat && !dead);
        assert_eq!(players.unit_status(far).unwrap(), (1000, 0, false, false), "out of the telegraph");
        assert!(players.unit_status(player).unwrap().2, "the player is in combat too");
        assert_eq!(
            received(&mut inbox),
            [
                // The creature enters combat: weapons out, standing ready.
                Opcode::ServerUnitEnteredCombat,
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerEntityStandState,
                // So does the player (its own stand state goes to the others only).
                Opcode::ServerUnitEnteredCombat,
                Opcode::ServerEntityStatUpdateInteger,
                // The creature's shield and health.
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerEntityHealthUpdate,
                Opcode::ServerSpellGo,
            ]
        );

        for _ in 0..2 {
            players.cast_ability(&game, player, 10);
            players.tick(&game, Instant::now());
        }
        assert_eq!(players.unit_status(near).unwrap(), (0, 0, false, true), "dead, out of combat");
        assert!(!players.unit_status(player).unwrap().2, "nobody left to fight");
        let mails: Vec<Mail> = std::iter::from_fn(|| inbox.try_recv().ok()).collect();
        assert!(
            mails.iter().any(|mail| matches!(mail, Mail::Kill { xp: 50, creature, .. } if *creature == near)),
            "the killer gains experience"
        );
        let opcodes: Vec<Opcode> = mails
            .iter()
            .filter_map(|mail| match mail {
                Mail::Packet(p) => Some(Opcode::from_u16(u16::from_le_bytes([p[0], p[1]])).unwrap()),
                Mail::Kill { .. } | Mail::Guild(_) | Mail::Letter(_) => None,
            })
            .collect();
        assert!(opcodes.contains(&Opcode::ServerEntityDeathState) && opcodes.ends_with(&[Opcode::ServerSpellGo]));

        // Hitting the corpse does nothing.
        players.cast_ability(&game, player, 10);
        players.tick(&game, Instant::now());
        assert_eq!(players.unit_status(near).unwrap(), (0, 0, false, true));

        // It comes back once nobody sees it, ten minutes after its death.
        players.tick(&game, Instant::now() + RESPAWN_DELAY);
        assert!(players.unit_status(near).unwrap().3, "the player still sees it");
        players.leave(player);
        players.tick(&game, Instant::now() + RESPAWN_DELAY);
        assert_eq!(players.unit_status(near).unwrap(), (1000, 0, false, false));
    }

    #[test]
    fn cooldowns_and_charges() {
        let game = game();
        let (players, player, near, _, mut inbox) = setup(&game);
        let start = Instant::now();
        players.state().cast_ability(&game, player, 11, start);
        players.tick(&game, start);
        let opcodes = received(&mut inbox);
        assert_eq!(opcodes[..2], [Opcode::ServerSpellStart, Opcode::ServerSpellCooldownStart]);
        assert!(opcodes.contains(&Opcode::ServerSpellAbilityCharges));
        // On cooldown: refused, with a charge left.
        players.state().cast_ability(&game, player, 11, start + Duration::from_millis(1000));
        assert_eq!(received(&mut inbox), [Opcode::ServerSpellCastResult]);
        assert_eq!(players.state().units[&player].charges[&11].count, 1);
        // Two seconds later it casts again, and spends the last charge.
        players.state().cast_ability(&game, player, 11, start + Duration::from_millis(2000));
        players.tick(&game, start + Duration::from_millis(2000));
        assert_eq!(players.state().units[&player].charges[&11].count, 0);
        players.state().cast_ability(&game, player, 11, start + Duration::from_millis(4500));
        assert_eq!(received(&mut inbox).last(), Some(&Opcode::ServerSpellCastResult), "no charge left");
        // Five seconds of recharge bring one back.
        players.tick(&game, start + Duration::from_millis(7000));
        assert_eq!(players.state().units[&player].charges[&11].count, 1);
        assert!(received(&mut inbox).contains(&Opcode::ServerSpellAbilityCharges));
        // Two hits of 380 at least, less what two regenerations (a 200th of 1000 each) gave back.
        let health = players.unit_status(near).unwrap().0;
        assert!(health <= 1000 - 2 * 380 + 2 * 5, "{health}");
    }

    #[test]
    fn proxies_cast_on_their_targets_and_casts_can_be_cancelled() {
        let game = game();
        let (players, player, near, _, mut inbox) = setup(&game);
        let start = Instant::now();
        players.state().cast_ability(&game, player, 12, start);
        players.tick(&game, start);
        assert_eq!(players.unit_status(near).unwrap().0, 1000, "half a second of cast time");
        players.tick(&game, start + Duration::from_millis(500));
        // The relay ends with its proxy started; the bolt it cast executes on the next update.
        assert_eq!(players.unit_status(near).unwrap().0, 1000);
        {
            let state = players.state();
            let spells = &state.spells;
            assert_eq!((spells.len(), spells[0].entry.id, spells[0].parent, spells[0].root), (1, BOLT, RELAY, RELAY));
        }
        players.tick(&game, start + Duration::from_millis(510));
        assert!(players.unit_status(near).unwrap().0 < 1000);
        let opcodes = received(&mut inbox);
        let starts = opcodes.iter().filter(|&&o| o == Opcode::ServerSpellStart).count();
        let gos = opcodes.iter().filter(|&&o| o == Opcode::ServerSpellGo).count();
        assert_eq!((starts, gos), (2, 2));

        players.state().cast_ability(&game, player, 12, start);
        let casting_id = players.state().spells[0].casting_id;
        players.cancel_cast(player, casting_id + 1);
        players.cancel_cast(player, casting_id);
        assert!(players.state().spells.is_empty());
        assert_eq!(received(&mut inbox), [Opcode::ServerSpellStart, Opcode::ServerSpellInterrupted1]);
    }

    #[test]
    fn targets_and_threat_lists() {
        let game = game();
        let (players, player, near, far, mut inbox) = setup(&game);
        players.select(player, Some(far));
        assert_eq!(players.state().units[&player].target, Some(far));
        assert!(players.state().units[&far].targeted_by.contains(&player));
        players.select(player, Some(near));
        assert!(!players.state().units[&far].targeted_by.contains(&player));
        // Nobody else sees the player: no message.
        assert!(received(&mut inbox).is_empty());
        // Targeted, the creature shows its threat list as it changes.
        players.cast_ability(&game, player, 10);
        players.tick(&game, Instant::now());
        assert!(received(&mut inbox).contains(&Opcode::ServerEntityThreatListUpdate));
        players.select(player, Some(4242));
        assert_eq!(players.state().units[&player].target, None, "not an entity it sees");
    }
}
