//! Combat in the shared world (NexusForever's `UnitEntity`, `CreatureEntity` and `ThreatManager`): targets, threat
//! and combat state, damage, death, regeneration, and creatures coming back.
//!
//! Units are the players and the world entities NexusForever makes `UnitEntity`s: non-player creatures and simple
//! entities. A player's combat state lives from its entry; a creature's from the first time combat touches it,
//! with its own copy of its stats (health, shield, sheathed, stand state) which those who come to see it receive.
//!
//! The world owns the health and shield of players too: their connections read them before changing what depends on
//! them (`Players::vitals`).
//!
//! Deliberate differences with NexusForever:
//! - A kill gives experience to the players on the creature's threat list ([`crate::xp::kill_xp`]); NexusForever
//!   counts quest objectives and distributes loot, which come later.
//! - NexusForever never brings a dead creature back but reloads its grid ten minutes after the last player left;
//!   StarCore brings a creature back ten minutes after its death, once no player sees it, at its spawn place.

use crate::damage::{Combatant, Damage};
use crate::game_data::{CreatureRank, GameData};
use crate::player::{packet, stat};
use crate::players::{Mail, Packet, State};
use crate::spell_data::Disposition;
use starcore_protocol::messages::combat::{
    ServerEntityAggroSwitch, ServerEntityDeathState, ServerEntityStandState, ServerEntityTargetUnit,
    ServerEntityThreatListUpdate, ServerEntityThreatUpdate, ServerPlayerHealthUpdate, ServerUnitEnteredCombat,
    stand_state, update_health_mask,
};
use starcore_protocol::messages::entity::{
    PropertyValue, ServerEntityHealthUpdate, ServerEntityStatUpdateInteger, StatData, StatValue, entity_type,
};
use starcore_protocol::messages::spell::cast_result;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

/// `UnitEntity.statUpdateTimer`: health and shields regenerate four times a second.
pub const REGEN_INTERVAL: Duration = Duration::from_millis(250);
/// How long a dead creature stays dead at least (NexusForever's grid unload delay).
pub const RESPAWN_DELAY: Duration = Duration::from_secs(600);
/// `Stat.StandState`.
const STAT_STAND_STATE: u8 = 12;
/// `Property.ShieldRegenPct`.
const PROPERTY_SHIELD_REGEN_PCT: u8 = 176;

/// What a unit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitKind {
    Player,
    /// A world entity, by `EntityType`.
    Entity(u8),
}

impl UnitKind {
    /// Whether NexusForever makes it a `UnitEntity`: telegraphs find only those.
    pub fn is_unit(self) -> bool {
        matches!(self, Self::Player | Self::Entity(entity_type::NON_PLAYER | entity_type::SIMPLE))
    }

    /// `UnitEntity.IsValidAttackTarget`: players and non-player creatures.
    pub fn is_valid_attack_target(self) -> bool {
        matches!(self, Self::Player | Self::Entity(entity_type::NON_PLAYER))
    }
}

/// An ability's charges (`CharacterSpell`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Charges {
    pub count: u32,
    pub max: u32,
    pub recharge_count: u32,
    pub recharge_time: Duration,
    /// The recharge timer, which runs only while charges are missing.
    pub remaining: Duration,
}

/// A unit's combat state.
#[derive(Debug, Default)]
pub struct Unit {
    /// A creature's stats as combat left them (a player's are those of its entity).
    pub stats: Option<Vec<StatValue>>,
    /// `deathState` is set.
    pub dead: bool,
    pub died: Option<Instant>,
    /// The threat list (`ThreatManager.hostiles`) in the order units joined it.
    pub threat: Vec<(u32, u32)>,
    pub in_combat: bool,
    pub target: Option<u32>,
    /// The units targeting this one (`targetingGuids`).
    pub targeted_by: BTreeSet<u32>,
    /// A player's spells: tier by `Spell4Base` id.
    pub spells: HashMap<u32, u8>,
    /// A player's spell cooldowns, by `Spell4` id.
    pub cooldowns: HashMap<u32, Instant>,
    pub global_cooldown: Option<Instant>,
    /// A player's abilities with charges, by `Spell4Base` id.
    pub charges: HashMap<u32, Charges>,
}

/// The stats combat owns on a player's entity, which its connection does not set.
const COMBAT_STATS: [u8; 4] = [stat::HEALTH, stat::SHIELD, stat::SHEATHED, STAT_STAND_STATE];

/// A player's new entity keeps the stats combat set on the old one.
pub(crate) fn keep_combat_stats(old: &[StatValue], new: &mut Vec<StatValue>) {
    for id in COMBAT_STATS {
        if let Some(existing) = old.iter().find(|s| s.stat == id) {
            put_stat(new, id, existing.value);
        }
    }
}

fn find_stat(stats: &[StatValue], id: u8) -> Option<u32> {
    stats.iter().find(|s| s.stat == id).and_then(|s| match s.value {
        StatData::Integer(value) | StatData::Data(value, _) => Some(value),
        StatData::Float(value) => Some(value as u32),
        StatData::None => None,
    })
}

pub(crate) fn put_stat(stats: &mut Vec<StatValue>, id: u8, value: StatData) {
    match stats.iter_mut().find(|s| s.stat == id) {
        Some(existing) => existing.value = value,
        None => stats.push(StatValue { stat: id, value }),
    }
}

impl State {
    /// The world a unit is in.
    pub(crate) fn world_of(&self, guid: u32) -> Option<u16> {
        if let Some(player) = self.players.get(&guid) {
            return Some(player.world_id);
        }
        self.worlds.iter().find(|(_, world)| world.contains(guid)).map(|(&id, _)| id)
    }

    pub(crate) fn kind(&self, guid: u32) -> Option<UnitKind> {
        if self.players.contains_key(&guid) {
            return Some(UnitKind::Player);
        }
        self.worlds.values().find_map(|world| world.spawn(guid)).map(|s| UnitKind::Entity(s.model().entity_type()))
    }

    pub(crate) fn is_player(&self, guid: u32) -> bool {
        self.players.contains_key(&guid)
    }

    /// Where a unit stands and which way it faces.
    pub(crate) fn place(&self, guid: u32) -> Option<([f32; 3], f32)> {
        if let Some(player) = self.players.get(&guid) {
            return Some((player.movement.position, player.movement.rotation[0]));
        }
        let (position, rotation) = self.worlds.values().find_map(|world| world.place(guid))?;
        Some((position, rotation[0]))
    }

    pub(crate) fn faction(&self, guid: u32) -> Option<u16> {
        if let Some(player) = self.players.get(&guid) {
            return Some(player.entity.faction1);
        }
        self.worlds.values().find_map(|world| world.spawn(guid)).map(|s| s.faction1())
    }

    fn stats(&self, guid: u32) -> Option<&[StatValue]> {
        if let Some(player) = self.players.get(&guid) {
            return Some(&player.entity.stats);
        }
        if let Some(stats) = self.units.get(&guid).and_then(|u| u.stats.as_deref()) {
            return Some(stats);
        }
        self.worlds.values().find_map(|world| world.spawn(guid)).map(|s| s.stats())
    }

    fn properties(&self, guid: u32) -> Option<&[PropertyValue]> {
        if let Some(player) = self.players.get(&guid) {
            return Some(&player.entity.properties);
        }
        self.worlds.values().find_map(|world| world.spawn(guid)).map(|s| s.properties())
    }

    /// What the damage calculator reads of a unit.
    pub(crate) fn combatant(&self, guid: u32) -> Option<Combatant<'_>> {
        Some(Combatant { properties: self.properties(guid)?, stats: self.stats(guid)? })
    }

    /// A unit's combat state, made for a creature the first time combat touches it.
    pub(crate) fn unit_mut(&mut self, guid: u32) -> Option<&mut Unit> {
        if !self.units.contains_key(&guid) {
            if self.players.contains_key(&guid) {
                return None;
            }
            let stats = self.worlds.values().find_map(|world| world.spawn(guid))?.stats().to_vec();
            self.units.insert(guid, Unit { stats: Some(stats), ..Default::default() });
        }
        self.units.get_mut(&guid)
    }

    pub(crate) fn stat(&self, guid: u32, id: u8) -> Option<u32> {
        find_stat(self.stats(guid)?, id)
    }

    /// `WorldEntity.SetStat`, without its message.
    fn put_stat(&mut self, guid: u32, id: u8, value: StatData) {
        if let Some(player) = self.players.get_mut(&guid) {
            put_stat(&mut player.entity.stats, id, value);
        } else if let Some(stats) = self.unit_mut(guid).and_then(|u| u.stats.as_mut()) {
            put_stat(stats, id, value);
        }
    }

    pub(crate) fn health(&self, guid: u32) -> u32 {
        self.stat(guid, stat::HEALTH).unwrap_or(0)
    }

    pub(crate) fn shield(&self, guid: u32) -> u32 {
        self.stat(guid, stat::SHIELD).unwrap_or(0)
    }

    /// `UnitEntity.IsAlive`.
    pub(crate) fn is_alive(&self, guid: u32) -> bool {
        self.health(guid) > 0 && !self.units.get(&guid).is_some_and(|u| u.dead)
    }

    /// The players a unit is visible to (`visibleEntities`, as far as messages go), in guid order.
    pub(crate) fn viewers(&self, guid: u32) -> Vec<u32> {
        let mut viewers: Vec<u32> = match self.players.get(&guid) {
            Some(player) => player.visible.iter().copied().collect(),
            None => self.players.iter().filter(|(_, p)| p.seen_entities.contains(&guid)).map(|(&g, _)| g).collect(),
        };
        viewers.sort_unstable();
        viewers
    }

    /// Whether `viewer` sees the entity `guid` (`GetVisible`: an entity sees itself).
    pub(crate) fn sees(&self, viewer: u32, guid: u32) -> bool {
        viewer == guid
            || self.players.get(&viewer).is_some_and(|p| p.visible.contains(&guid) || p.seen_entities.contains(&guid))
            || self.players.get(&guid).is_some_and(|p| p.seen_entities.contains(&viewer))
    }

    /// `Session.EnqueueMessageEncrypted`: to a player only.
    pub(crate) fn send_to(&mut self, guid: u32, message: &Packet) {
        if let Some(player) = self.players.get_mut(&guid) {
            player.send(message);
        }
    }

    /// `WorldEntity.EnqueueToVisible`.
    pub(crate) fn send_to_viewers(&mut self, guid: u32, message: Vec<u8>, include_self: bool) {
        let message: Packet = message.into();
        for viewer in self.viewers(guid) {
            self.send_to(viewer, &message);
        }
        if include_self {
            self.send_to(guid, &message);
        }
    }

    /// `SetStat` of an integer stat, with its `ServerEntityStatUpdateInteger` to those who see the unit and itself.
    fn set_integer_stat(&mut self, guid: u32, id: u8, value: u32) {
        self.put_stat(guid, id, StatData::Integer(value));
        self.send_to_viewers(guid, packet(&ServerEntityStatUpdateInteger { unit_id: guid, stat: id, value }), true);
    }

    /// The `Health` setter: clamped to the maximum, and shown to those who see the unit.
    pub(crate) fn set_health(&mut self, guid: u32, health: u32) {
        let max = self.combatant(guid).map_or(0, |c| c.max_health());
        let health = health.min(max);
        self.put_stat(guid, stat::HEALTH, StatData::Integer(health));
        let message = ServerEntityHealthUpdate { unit_id: guid, health, unknown0: false };
        self.send_to_viewers(guid, packet(&message), false);
    }

    /// The `Shield` setter.
    pub(crate) fn set_shield(&mut self, guid: u32, shield: u32) {
        let max = self.combatant(guid).map_or(0, |c| c.max_shield());
        self.set_integer_stat(guid, stat::SHIELD, shield.min(max));
    }

    /// `WorldEntity.SetStandState`.
    fn set_stand_state(&mut self, guid: u32, state: u8) {
        self.put_stat(guid, STAT_STAND_STATE, StatData::Data(u32::from(state), 0));
        let message = ServerEntityStandState { guid, stand_state: state, emote_id: 0 };
        self.send_to_viewers(guid, packet(&message), false);
    }

    // ---------------------------------------------------------------- targets

    /// `UnitEntity.SetTarget`: the target must be an entity the unit sees; anything else clears it.
    pub(crate) fn set_target(&mut self, guid: u32, target: Option<u32>) {
        let target = target.filter(|&t| self.sees(guid, t) && self.kind(t).is_some());
        let Some(old) = self.units.get(&guid).map(|u| u.target) else { return };
        if let Some(old) = old
            && self.sees(guid, old)
            && let Some(unit) = self.units.get_mut(&old)
        {
            unit.targeted_by.remove(&guid);
        }
        if let Some(target) = target {
            self.on_targeted(target, guid);
        }
        let message = ServerEntityTargetUnit { unit_id: guid, new_target_id: target.unwrap_or(0), threat_level: 0 };
        self.send_to_viewers(guid, packet(&message), false);
        if let Some(unit) = self.units.get_mut(&guid) {
            unit.target = target;
        }
        // `CreatureEntity.SetTarget`: "plays aggro sound at client".
        if let Some(target) = target
            && !self.is_player(guid)
            && self.is_player(target)
        {
            let message = ServerEntityAggroSwitch { unit_id: guid, target_id: target };
            self.send_to(target, &packet(&message).into());
        }
    }

    /// `OnTargeted`; a creature in combat shows a player targeting it its threat list (the client only reads the
    /// list of its target).
    fn on_targeted(&mut self, guid: u32, source: u32) {
        let Some(unit) = self.unit_mut(guid) else { return };
        unit.targeted_by.insert(source);
        let in_combat = unit.in_combat;
        if in_combat && !self.is_player(guid) && self.is_player(source) {
            let list = packet(&self.threat_list(guid)).into();
            self.send_to(source, &list);
        }
    }

    // ---------------------------------------------------------------- threat

    fn threat_list(&self, guid: u32) -> ServerEntityThreatListUpdate {
        let mut list = ServerEntityThreatListUpdate { src_unit_id: guid, ..Default::default() };
        let mut hostiles = self.units.get(&guid).map(|u| u.threat.clone()).unwrap_or_default();
        hostiles.sort_by_key(|&(_, threat)| std::cmp::Reverse(threat));
        for (i, (hated, threat)) in hostiles.into_iter().take(5).enumerate() {
            list.threat_unit_ids[i] = hated;
            list.threat_levels[i] = threat;
        }
        list
    }

    /// `ThreatManager.BroadcastThreatList`: to the players targeting a creature (players broadcast nothing).
    fn broadcast_threat_list(&mut self, guid: u32) {
        if self.is_player(guid) {
            return;
        }
        let message: Packet = packet(&self.threat_list(guid)).into();
        let targeting: Vec<u32> =
            self.units.get(&guid).map(|u| u.targeted_by.iter().copied().collect()).unwrap_or_default();
        for source in targeting {
            if self.is_player(source) && self.sees(source, guid) {
                self.send_to(source, &message);
            }
        }
    }

    /// `ThreatManager.UpdateThreat`.
    pub(crate) fn update_threat(&mut self, owner: u32, target: u32, threat: i64) {
        let Some(unit) = self.unit_mut(owner) else { return };
        match unit.threat.iter().position(|&(hated, _)| hated == target) {
            Some(index) => {
                let current = &mut unit.threat[index].1;
                *current = (i64::from(*current) + threat).clamp(0, i64::from(u32::MAX)) as u32;
                if *current != 0 {
                    // `OnThreatChange`.
                    self.broadcast_threat_list(owner);
                } else {
                    self.remove_hostile(owner, target);
                }
            }
            None => {
                // `CreateHostile`: the hostile joins with its threat, even none.
                unit.threat.push((target, threat.clamp(0, i64::from(u32::MAX)) as u32));
                self.broadcast_threat_list(owner);
                self.update_combat_state(owner);
                let target_knows = self.units.get(&target).is_some_and(|u| u.threat.iter().any(|&(h, _)| h == owner));
                if !target_knows {
                    self.update_threat(target, owner, 1);
                }
            }
        }
    }

    /// `ThreatManager.RemoveHostile`, both ways while the other still sees it.
    pub(crate) fn remove_hostile(&mut self, owner: u32, hated: u32) {
        let Some(unit) = self.units.get_mut(&owner) else { return };
        let Some(index) = unit.threat.iter().position(|&(h, _)| h == hated) else { return };
        unit.threat.remove(index);
        // Despite its name, only sent on removal, to set the threat to 0.
        let message = ServerEntityThreatUpdate { unit_id: owner, target_id: hated, threat_level: 0 };
        self.send_to_viewers(owner, packet(&message), false);
        self.broadcast_threat_list(owner);
        self.update_combat_state(owner);
        if self.sees(hated, owner) || self.sees(owner, hated) {
            self.remove_hostile(hated, owner);
        }
    }

    /// `ThreatManager.ClearThreatList`.
    pub(crate) fn clear_threat(&mut self, owner: u32) {
        let hostiles: Vec<u32> =
            self.units.get(&owner).map(|u| u.threat.iter().map(|&(h, _)| h).collect()).unwrap_or_default();
        for hated in hostiles {
            self.remove_hostile(owner, hated);
        }
    }

    /// `UnitEntity.UpdateCombatState`: in combat while threatened, weapons out and standing ready.
    fn update_combat_state(&mut self, guid: u32) {
        let Some(unit) = self.units.get_mut(&guid) else { return };
        let threatened = !unit.threat.is_empty();
        if threatened == unit.in_combat {
            return;
        }
        unit.in_combat = threatened;
        let message = ServerUnitEnteredCombat { unit_id: guid, in_combat: threatened };
        self.send_to_viewers(guid, packet(&message), true);
        self.set_integer_stat(guid, stat::SHEATHED, u32::from(!threatened));
        self.set_stand_state(guid, if threatened { stand_state::STAND } else { stand_state::STATE0 });
    }

    // ---------------------------------------------------------------- damage and death

    /// `UnitEntity.CanAttack` (players attack no players: no PvP yet). A creature going home fights nobody.
    pub(crate) fn can_attack(&self, game: &GameData, attacker: u32, target: u32) -> bool {
        let (Some(kind), Some(target_kind)) = (self.kind(attacker), self.kind(target)) else { return false };
        if !self.is_alive(attacker) || !kind.is_valid_attack_target() || !target_kind.is_valid_attack_target() {
            return false;
        }
        if self.is_evading(attacker) || self.is_evading(target) {
            return false;
        }
        if kind == UnitKind::Player && target_kind == UnitKind::Player {
            return false;
        }
        let (Some(own), Some(other)) = (self.faction(attacker), self.faction(target)) else { return false };
        game.spells.factions.disposition(u32::from(own), u32::from(other)) < Disposition::Friendly
    }

    /// `UnitEntity.TakeDamage`.
    pub(crate) fn take_damage(&mut self, game: &GameData, attacker: u32, victim: u32, damage: &Damage) {
        if !self.is_alive(victim) || !self.is_alive(attacker) {
            return;
        }
        self.update_threat(victim, attacker, i64::from(damage.raw_damage));
        let shield = self.shield(victim).saturating_sub(damage.shield_absorb_amount);
        self.set_shield(victim, shield);
        self.modify_health(game, victim, damage.adjusted_damage, false);
    }

    /// `UnitEntity.ModifyHealth`, and `Player.ModifyHealth`: a player is told its health, and comes back to life
    /// when healed while dead.
    pub(crate) fn modify_health(&mut self, game: &GameData, guid: u32, amount: u32, heal: bool) {
        let health = i64::from(self.health(guid));
        let health = if heal { health + i64::from(amount) } else { health - i64::from(amount) };
        self.set_health(guid, health.clamp(0, i64::from(u32::MAX)) as u32);
        let health = self.health(guid);
        if health == 0 {
            self.on_death(game, guid);
        }
        if self.is_player(guid) {
            let message = ServerPlayerHealthUpdate { unit_id: guid, health, mask: update_health_mask::NONE };
            self.send_to(guid, &packet(&message).into());
            if health > 0 && self.units.get(&guid).is_some_and(|u| u.dead) {
                self.on_resurrection(guid);
            }
        }
    }

    /// `UnitEntity.OnDeath`: everyone sees it die, its casts stop, those who fought it are rewarded, and it forgets
    /// its enemies. A creature stops where it is; a player leaves its ghost.
    pub(crate) fn on_death(&mut self, game: &GameData, guid: u32) {
        let Some(unit) = self.unit_mut(guid) else { return };
        unit.dead = true;
        unit.died = Some(Instant::now());
        let message = ServerEntityDeathState { unit_id: guid, dead: true, reason: 0, rez_health: 0 };
        self.send_to_viewers(guid, packet(&message), true);
        self.cancel_casts(guid, cast_result::CASTER_CANNOT_BE_DEAD);
        if self.is_player(guid) {
            self.clear_threat(guid);
            self.player_died(guid);
        } else {
            self.reward_killers(game, guid);
            self.clear_threat(guid);
            self.creature_died(guid);
        }
    }

    /// `UnitEntity.GenerateRewards` and `RewardKiller`: the players on a creature's threat list that it sees share
    /// the experience of the kill and are told of it for their quests, and each gets loot (see [`crate::loot`]).
    ///
    /// StarCore: the members of their groups that see the creature count as having fought it too (NexusForever's
    /// groups change nothing to rewards).
    fn reward_killers(&mut self, game: &GameData, guid: u32) {
        let killers: Vec<u32> =
            self.units.get(&guid).map(|u| u.threat.iter().map(|&(hated, _)| hated).collect()).unwrap_or_default();
        let mut killers: Vec<u32> = killers.into_iter().filter(|&k| self.is_player(k) && self.sees(guid, k)).collect();
        let groups: HashSet<u64> = killers.iter().filter_map(|k| self.players.get(k)).map(|p| p.group_id).collect();
        let mut members: Vec<u32> = self
            .players
            .iter()
            .filter(|(g, p)| p.group_id != 0 && groups.contains(&p.group_id) && !killers.contains(g))
            .map(|(&g, _)| g)
            .filter(|&member| self.sees(guid, member))
            .collect();
        members.sort_unstable();
        killers.extend(members);
        if killers.is_empty() {
            return;
        }
        let creature_level = self.stat(guid, stat::LEVEL).unwrap_or(1);
        let rank = self.creature_rank(game, guid);
        let creature_id = self.worlds.values().find_map(|world| world.spawn(guid)).and_then(|s| s.creature_id());
        for killer in &killers {
            let level = self.stat(*killer, stat::LEVEL).unwrap_or(1);
            let xp = crate::xp::kill_xp(game, level, creature_level, rank, killers.len());
            if let Some(player) = self.players.get(killer) {
                player.mail(Mail::Kill { xp, creature: guid, creature_id: creature_id.unwrap_or(0) });
            }
        }
        self.drop_loot(game, guid, &killers);
    }

    /// How strong a creature is meant to be (`Creature2.creature2DifficultyId`).
    pub(crate) fn creature_rank(&self, game: &GameData, guid: u32) -> CreatureRank {
        let creature = self.worlds.values().find_map(|world| world.spawn(guid)).and_then(|s| s.creature_id());
        creature
            .and_then(|id| game.creatures.get(&id))
            .and_then(|entry| game.creature_ranks.get(&entry.difficulty))
            .copied()
            .unwrap_or_default()
    }

    // ---------------------------------------------------------------- visibility and the passing of time

    /// `UnitEntity.RemoveVisible`, both ways: a unit out of sight is no target and no enemy any more.
    pub(crate) fn lose_sight(&mut self, viewer: u32, seen: u32) {
        for (a, b) in [(viewer, seen), (seen, viewer)] {
            if self.units.get(&a).is_some_and(|u| u.target == Some(b)) {
                self.set_target(a, None);
            }
            self.remove_hostile(a, b);
        }
    }

    /// A player leaves the world: those it saw lose sight of it, and its casts and combat state go.
    pub(crate) fn remove_unit(&mut self, guid: u32) {
        let mut seen: Vec<u32> = self
            .players
            .get(&guid)
            .map(|p| p.visible.iter().chain(&p.seen_entities).copied().collect())
            .unwrap_or_default();
        seen.sort_unstable();
        for other in seen {
            self.lose_sight(guid, other);
        }
        self.spells.retain(|spell| spell.caster != guid);
        self.units.remove(&guid);
        for unit in self.units.values_mut() {
            unit.targeted_by.remove(&guid);
        }
    }

    /// `UnitEntity.HandleStatUpdate`, for the players and the creatures combat touched: health comes back by a 200th
    /// of the maximum, shields by their regeneration rate.
    pub(crate) fn regenerate(&mut self, game: &GameData) {
        let mut guids: Vec<u32> = self
            .units
            .iter()
            .filter(|&(guid, u)| u.stats.is_some() || self.players.contains_key(guid))
            .map(|(&g, _)| g)
            .collect();
        guids.sort_unstable();
        for guid in guids {
            if !self.is_alive(guid) {
                continue;
            }
            let Some(unit) = self.combatant(guid) else { continue };
            let (health, max_health) = (unit.health(), unit.max_health());
            let (shield, max_shield) = (unit.shield(), unit.max_shield());
            let shield_regen = unit.property(PROPERTY_SHIELD_REGEN_PCT);
            if health < max_health {
                self.modify_health(game, guid, (max_health as f32 / 200.0) as u32, true);
            }
            if shield < max_shield {
                let gain = (max_shield as f32 * shield_regen * REGEN_INTERVAL.as_secs_f32()) as u32;
                self.set_shield(guid, shield.saturating_add(gain));
            }
        }
    }

    /// Dead creatures nobody sees come back as they spawned, where they spawned, once their time is up.
    pub(crate) fn respawn(&mut self, now: Instant) {
        let due: Vec<u32> = self
            .units
            .iter()
            .filter(|(_, u)| u.died.is_some_and(|died| now.duration_since(died) >= RESPAWN_DELAY))
            .map(|(&guid, _)| guid)
            .collect();
        for guid in due {
            if !self.is_player(guid) && self.viewers(guid).is_empty() {
                self.units.remove(&guid);
                self.send_home(guid);
            }
        }
    }

    /// Charges come back while missing (`CharacterSpell.Update`).
    pub(crate) fn recharge(&mut self, elapsed: Duration) {
        let mut updates = Vec::new();
        for (&guid, unit) in &mut self.units {
            for (&ability, charges) in &mut unit.charges {
                if charges.max == 0 || charges.count >= charges.max {
                    continue;
                }
                charges.remaining = charges.remaining.saturating_sub(elapsed);
                if charges.remaining.is_zero() {
                    charges.count = (charges.count + charges.recharge_count).min(charges.max);
                    charges.remaining = charges.recharge_time;
                    updates.push((guid, ability, charges.count));
                }
            }
        }
        updates.sort_unstable();
        for (guid, ability, count) in updates {
            let message = starcore_protocol::messages::spell::ServerSpellAbilityCharges {
                spell_id: ability,
                ability_charge_count: count,
            };
            self.send_to(guid, &packet(&message).into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_kinds() {
        assert!(UnitKind::Player.is_unit() && UnitKind::Player.is_valid_attack_target());
        assert!(UnitKind::Entity(entity_type::SIMPLE).is_unit());
        assert!(!UnitKind::Entity(entity_type::SIMPLE).is_valid_attack_target());
        assert!(!UnitKind::Entity(entity_type::DOOR).is_unit());
    }

    #[test]
    fn stats_are_replaced_or_added() {
        let mut stats = vec![StatValue { stat: stat::HEALTH, value: StatData::Integer(5) }];
        put_stat(&mut stats, stat::HEALTH, StatData::Integer(3));
        put_stat(&mut stats, STAT_STAND_STATE, StatData::Data(3, 0));
        assert_eq!(find_stat(&stats, stat::HEALTH), Some(3));
        assert_eq!(find_stat(&stats, STAT_STAND_STATE), Some(3));
        assert_eq!(stats.len(), 2);
    }
}
