//! Experience and levels (NexusForever's `XpManager`, `Player.Level` and `SpellManager.GrantSpells`), and the
//! experience StarCore gives for killing creatures.
//!
//! Deliberate differences with NexusForever:
//! - Killing a creature gives experience ([`kill_xp`]); NexusForever gives none yet ("TODO: Reward XP").
//! - The rest bonus of a kill is taken from the rested pool, which NexusForever never empties.
//! - New spells are not written to `character_spell`: StarCore grants them again at each login, as NexusForever does
//!   for the spells of the class and level.

use crate::character_create::Ids;
use crate::game_data::{CreatureRank, GameData};
use crate::player::{LOCATION_ABILITY, PlayerState, grant_spells, packet, stat};
use chrono::{DateTime, NaiveDateTime, Utc};
use starcore_protocol::messages::entity::{ServerEntityPropertiesUpdate, ServerEntityStatUpdateInteger};
use starcore_protocol::messages::player::{
    InventoryItem, Item, ItemLocation, ServerExperienceGained, ServerItemAdd, exp_reason,
};
use starcore_protocol::messages::spell::ServerSpellUpdate;

/// NexusForever's maximum level (`XpManager.GrantXp`).
pub const MAX_LEVEL: u32 = 50;
/// `Player.SignatureEnabled`: signature accounts gain a quarter more.
const SIGNATURE_BONUS: f32 = 0.25;
/// A kill gains half as much again from the rested pool.
const REST_BONUS: f32 = 0.5;
/// The world where rest accrues (NexusForever: only there), and how much of a level an hour there gives.
const REST_WORLD: u16 = 1229;
const REST_PER_HOUR: f32 = 0.0024;
/// Rest accrues up to a level and a half.
const REST_MAXIMUM: f32 = 1.5;
/// `ItemUpdateReason.NoReason`.
const ITEM_NO_REASON: u8 = 0x31;

/// A kill of a creature of standard rank at the player's level gives this much of the level's quest experience.
const KILL_SHARE: f32 = 0.5;
/// Below the creature levels `LevelDifferentialAttribute` covers, each level less takes this much of the experience
/// away.
const KILL_DECAY_PER_LEVEL: f32 = 0.2;

/// What gaining experience or levels sends, and what the world must learn of it.
#[derive(Debug, Default)]
pub struct Progress {
    /// To the player, in order.
    pub to_self: Vec<Vec<u8>>,
    /// To those who see the player, who also get its new entity.
    pub to_others: Vec<Vec<u8>>,
    /// The spells learnt, as (`Spell4Base` id, tier): the world must know them for the player to cast them.
    pub spells: Vec<(u32, u8)>,
    /// Whether the level changed.
    pub levelled: bool,
}

impl Progress {
    fn everyone(&mut self, message: Vec<u8>) {
        self.to_others.push(message.clone());
        self.to_self.push(message);
    }
}

/// `XpManager.CalculateRestXpAtLogin`: the pool kept at the last logout, with what resting since then earned, no
/// more than a level and a half. A character's first login has none, its saved pool not even read.
pub fn rest_xp_at_login(
    game: &GameData,
    level: u32,
    world_id: u16,
    saved: u32,
    last_online: Option<NaiveDateTime>,
    now: DateTime<Utc>,
) -> u32 {
    let Some(last_online) = last_online else { return 0 };
    let (Some(this_level), Some(next_level)) = (game.min_xp(level), game.min_xp(level + 1)) else { return 0 };
    let span = next_level.saturating_sub(this_level) as f32;
    let maximum = if level < MAX_LEVEL { (span * REST_MAXIMUM) as u32 } else { 0 };
    let hours = (now.naive_utc() - last_online).as_seconds_f64() / 3600.0;
    let earned = if world_id == REST_WORLD { hours * f64::from(REST_PER_HOUR) } else { 0.0 };
    let bonus = ((f64::from(span) * earned) as u32).min(maximum);
    saved.saturating_add(bonus).min(maximum)
}

/// The experience a player gains for a creature its group killed, StarCore's own formula (NexusForever gives none):
/// - the quest experience of the creature's level (`XpPerLevel.baseQuestXpPerLevel`), but of no more than the
///   highest level above the player's that `LevelDifferentialAttribute` covers (four);
/// - half of it for a creature of standard rank, doubled by each rank above and halved by each rank below
///   (`Creature2Difficulty.rankValue`, from -3 to 2);
/// - times the size of the group the creature is meant for (`groupValue`), shared between the players who fought it;
/// - times the multiplier of the level difference (`questXpMultiplier`); a creature further below the player than
///   the table covers gives a fifth less by level, down to nothing.
pub fn kill_xp(game: &GameData, player_level: u32, creature_level: u32, rank: CreatureRank, sharers: usize) -> u32 {
    let differentials = &game.level_differentials;
    let (lowest, highest) = match (differentials.first(), differentials.last()) {
        (Some(&(low, _)), Some(&(high, _))) => (low, high),
        _ => (0, 0),
    };
    let multiplier = |difference: i32| {
        differentials.iter().find(|&&(d, _)| d == difference).map_or(1.0, |&(_, multiplier)| multiplier)
    };
    let difference = creature_level as i32 - player_level as i32;
    let (level, factor) = if difference > highest {
        ((player_level as i32 + highest) as u32, multiplier(highest))
    } else if difference < lowest {
        let decay = KILL_DECAY_PER_LEVEL * (lowest - difference) as f32;
        (creature_level, multiplier(lowest) * (1.0 - decay).max(0.0))
    } else {
        (creature_level, multiplier(difference))
    };
    let Some(&base) = game.base_quest_xp.get(&level) else { return 0 };
    let rank_factor = 2f32.powi(rank.rank.clamp(-3, 2));
    let group = rank.group.max(1) as f32;
    let sharers = sharers.max(1) as f32;
    (base as f32 * KILL_SHARE * rank_factor * group * factor / sharers) as u32
}

/// Experience to grant, and why.
#[derive(Debug, Clone, Copy)]
pub struct Gain {
    pub earned: u32,
    /// [`exp_reason`].
    pub reason: u32,
    /// The account is a signature account: a quarter more.
    pub signature: bool,
    /// The creature killed, if any.
    pub target: u32,
}

impl PlayerState {
    /// `XpManager.GrantXp`: the experience, its bonuses, and the levels it reaches.
    pub fn grant_xp(&mut self, game: &GameData, ids: &Ids, guid: u32, gain: Gain) -> Progress {
        let Gain { earned, reason, signature, target } = gain;
        let mut progress = Progress::default();
        if earned < 1 || self.level >= MAX_LEVEL {
            return progress;
        }
        let signature_xp = if signature { (earned as f32 * SIGNATURE_BONUS) as u32 } else { 0 };
        let rest_xp = if reason == exp_reason::KILL_CREATURE {
            ((earned as f32 * REST_BONUS) as u32).min(self.rest_bonus_xp)
        } else {
            0
        };
        self.rest_bonus_xp -= rest_xp;
        let gained = earned.saturating_add(signature_xp).saturating_add(rest_xp);
        progress.to_self.push(packet(&ServerExperienceGained {
            total_xp_gained: gained,
            rest_xp_amount: rest_xp,
            signature_xp_amount: signature_xp,
            reason,
            unit_target: target,
        }));
        let total = self.total_xp.saturating_add(gained);
        while self.level < MAX_LEVEL && game.min_xp(self.level + 1).is_some_and(|next| total >= next) {
            self.grant_level(game, ids, guid, self.level + 1, &mut progress);
        }
        self.total_xp = total;
        if progress.levelled {
            self.send_properties(guid, &mut progress);
        }
        progress
    }

    /// `XpManager.SetLevel`: straight to a level, with its minimum experience.
    pub fn set_level(&mut self, game: &GameData, ids: &Ids, guid: u32, level: u32) -> Progress {
        let mut progress = Progress::default();
        if level == self.level {
            return progress;
        }
        let Some(new_xp) = game.min_xp(level) else { return progress };
        progress.to_self.push(packet(&ServerExperienceGained {
            // NexusForever's unsigned subtraction.
            total_xp_gained: new_xp.wrapping_sub(self.total_xp),
            reason: exp_reason::CHEAT,
            ..Default::default()
        }));
        self.total_xp = new_xp;
        self.grant_level(game, ids, guid, level, &mut progress);
        if progress.levelled {
            self.send_properties(guid, &mut progress);
        }
        progress
    }

    /// `XpManager.GrantLevel`: the level, then the spells it brings.
    fn grant_level(&mut self, game: &GameData, ids: &Ids, guid: u32, level: u32, progress: &mut Progress) {
        if level == self.level {
            return;
        }
        self.change_level(game, level);
        progress.levelled = true;
        progress.everyone(packet(&ServerEntityStatUpdateInteger { unit_id: guid, stat: stat::LEVEL, value: level }));
        let before = self.spells.len();
        grant_spells(game, u32::from(self.details.character.class), level, &mut self.spells);
        for index in before..self.spells.len() {
            let (base, tier) = self.spells[index];
            // `Inventory.SpellCreate`: the spell's item in the next slot of the ability book.
            let item = Item {
                guid: ids.next_item(),
                item2_id: base,
                location: ItemLocation { location: LOCATION_ABILITY, bag_index: index as u32 },
                stack_count: 1,
                ..Default::default()
            };
            progress
                .to_self
                .push(packet(&ServerItemAdd { item: InventoryItem { item: item.clone(), reason: ITEM_NO_REASON } }));
            self.ability_items.push(item);
            progress.to_self.push(packet(&ServerSpellUpdate {
                spell4_base_id: base,
                tier_index: tier,
                spec_index: 0,
                activated: tier > 0,
            }));
            progress.spells.push((base, tier));
        }
    }

    /// The properties a new level changed: all of them, as NexusForever sends them on its next update.
    fn send_properties(&self, guid: u32, progress: &mut Progress) {
        progress.everyone(packet(&ServerEntityPropertiesUpdate { unit_id: guid, properties: self.properties.clone() }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::{ClassEntry, SpellLevel, UnitProperty};
    use starcore_database::{CharacterDetails, NewCharacter};
    use starcore_protocol::Opcode;

    fn cheat(earned: u32) -> Gain {
        Gain { earned, reason: exp_reason::CHEAT, signature: false, target: 0 }
    }

    fn game() -> GameData {
        let mut game = GameData {
            xp_per_level: vec![(1, 0), (2, 100), (3, 300), (4, 600), (5, 1000)],
            base_quest_xp: [(1, 100), (2, 100), (3, 150), (4, 200), (5, 300), (8, 600)].into(),
            level_differentials: (-4..=4).map(|d| (d, 1.0)).collect(),
            ..Default::default()
        };
        game.unit_properties.insert(7, UnitProperty { default_value: 100.0, ..Default::default() });
        for level in 1..=5 {
            let mut values = vec![0.0; 100];
            values[7] = 100.0 * level as f32;
            game.creature_levels.insert(level, values);
        }
        game.creature_level_count = 5;
        game.classes.insert(1, ClassEntry { spells: vec![900], ..Default::default() });
        game.spell_levels = vec![
            SpellLevel { class_id: 1, character_level: 3, prerequisite_id: 0, spell4_id: 800 },
            SpellLevel { class_id: 1, character_level: 4, prerequisite_id: 0, spell4_id: 801 },
        ];
        game.spell_bases.extend([(800, 50), (801, 51), (900, 60)]);
        game
    }

    fn character(game: &GameData, level: f32, total_xp: u32) -> PlayerState {
        let details = CharacterDetails {
            character: NewCharacter {
                class: 1,
                total_xp,
                stats: vec![(stat::HEALTH, 100.0), (stat::LEVEL, level)],
                ..Default::default()
            },
            ..Default::default()
        };
        PlayerState::new(game, &[], details, &Ids::after(0, 99))
    }

    fn opcodes(messages: &[Vec<u8>]) -> Vec<Opcode> {
        messages.iter().map(|m| Opcode::from_u16(u16::from_le_bytes([m[0], m[1]])).unwrap()).collect()
    }

    #[test]
    fn experience_brings_levels_and_their_spells() {
        let game = game();
        let ids = Ids::after(0, 199);
        let mut player = character(&game, 1.0, 50);
        assert_eq!(player.spells, [(60, 1)]);
        player.rest_bonus_xp = 40;
        // 200 earned, 40 of rest (all the pool has, not 100), 50 of signature: 290 more, 340 in all, level 3.
        let kill = Gain { earned: 200, reason: exp_reason::KILL_CREATURE, signature: true, target: 9 };
        let progress = player.grant_xp(&game, &ids, 7, kill);
        assert_eq!((player.level, player.total_xp, player.rest_bonus_xp), (3, 340, 0));
        assert!(progress.levelled);
        assert_eq!(progress.spells, [(50, 1)]);
        assert_eq!(
            opcodes(&progress.to_self),
            [
                Opcode::ServerExperienceGained,
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerItemAdd,
                Opcode::ServerSpellUpdate,
                Opcode::ServerEntityPropertiesUpdate,
            ]
        );
        assert_eq!(
            progress.to_self[0],
            packet(&ServerExperienceGained {
                total_xp_gained: 290,
                rest_xp_amount: 40,
                signature_xp_amount: 50,
                reason: exp_reason::KILL_CREATURE,
                unit_target: 9,
            })
        );
        assert_eq!(
            opcodes(&progress.to_others),
            [
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerEntityStatUpdateInteger,
                Opcode::ServerEntityPropertiesUpdate
            ]
        );
        assert_eq!(player.property(7), Some(300.0), "the properties of level 3");
        assert_eq!(player.stat(stat::LEVEL), Some(3.0));
        assert_eq!(player.ability_items.last().map(|i| (i.guid, i.item2_id, i.location.bag_index)), Some((200, 50, 1)));

        // Without rest left nor signature, experience is as earned; none for a quest's rest.
        let progress = player.grant_xp(&game, &ids, 7, cheat(10));
        assert_eq!((player.total_xp, progress.levelled), (350, false));
        assert_eq!(opcodes(&progress.to_self), [Opcode::ServerExperienceGained]);
    }

    #[test]
    fn levels_set_by_command() {
        let game = game();
        let ids = Ids::after(0, 99);
        let mut player = character(&game, 1.0, 50);
        let progress = player.set_level(&game, &ids, 7, 4);
        assert_eq!((player.level, player.total_xp), (4, 600));
        assert_eq!(progress.spells, [(50, 1), (51, 1)], "every spell up to the level, at once");
        assert!(player.set_level(&game, &ids, 7, 4).to_self.is_empty());
        // No experience at the maximum level.
        let mut capped = character(&game, MAX_LEVEL as f32, 0);
        assert!(capped.grant_xp(&game, &ids, 7, cheat(100)).to_self.is_empty());
    }

    #[test]
    fn rest_accrues_only_where_nexusforever_lets_it() {
        let game = game();
        let now = DateTime::from_timestamp(1_000_000, 0).unwrap();
        let hours_ago = |hours: i64| Some(now.naive_utc() - chrono::Duration::hours(hours));
        // Level 2 to 3 is 200 experience: at most 300 of rest.
        assert_eq!(rest_xp_at_login(&game, 2, 870, 50, None, now), 0, "first login: not even the saved pool");
        assert_eq!(rest_xp_at_login(&game, 2, 870, 50, hours_ago(100), now), 50, "no rest outside world 1229");
        assert_eq!(rest_xp_at_login(&game, 2, REST_WORLD, 50, hours_ago(100), now), 50 + 48);
        assert_eq!(rest_xp_at_login(&game, 2, REST_WORLD, 50, hours_ago(10_000), now), 300);
    }

    #[test]
    fn kills_give_experience_by_level_rank_and_group() {
        let game = game();
        let standard = CreatureRank { rank: 0, group: 0 };
        assert_eq!(kill_xp(&game, 3, 3, standard, 1), 75);
        assert_eq!(kill_xp(&game, 3, 3, standard, 2), 37, "shared");
        assert_eq!(kill_xp(&game, 3, 3, CreatureRank { rank: 2, group: 0 }, 1), 300);
        assert_eq!(kill_xp(&game, 3, 3, CreatureRank { rank: -1, group: 5 }, 1), 187);
        assert_eq!(kill_xp(&game, 3, 5, standard, 1), 150, "higher: its own level's experience");
        assert_eq!(kill_xp(&game, 4, 12, standard, 1), 300, "no more than four levels above");
        assert_eq!(kill_xp(&game, 7, 3, standard, 1), 75, "four below: in the table");
        assert_eq!(kill_xp(&game, 8, 3, standard, 1), 60, "five below: a fifth less");
        assert_eq!(kill_xp(&game, 20, 3, standard, 1), 0, "far below: nothing");
    }
}
