//! A character's quests (NexusForever's `QuestManager`, `Quest`, `QuestObjective` and the checks of
//! `PrerequisiteManager` and `CommunicatorMessage`): taking a quest from whoever gives it, from an item or from a
//! communicator call, the progress of its objectives, handing it in for its rewards, abandoning, retrying, ignoring and
//! tracking it, and its time limit.
//!
//! The log is the connection's, like the inventory: the world tells it what the character killed, talked to, used or
//! collected, and the connection moves the objectives on.
//!
//! Where StarCore differs from NexusForever, on purpose:
//! - Besides NexusForever's objectives, activating an object moves on those of a successful interaction with it
//!   (`SucceedCSI`) and of a checklist of objects, one bit per object by its quest checklist index; the creatures of
//!   the target group a virtual collect objective shows leave its items to the players whose quests want them (see
//!   [`crate::loot`]); a zone objective counts the zone the character walks in while the quest wants it.
//! - NexusForever never sends a communicator call. StarCore checks the calls that deliver a quest when the character
//!   enters the world, levels and changes a quest's state; a call whose conditions and quest prerequisites are met
//!   mentions its quest and rings ([`PlayerState::communicator_calls`]). The level window uses the call's minimum
//!   level, where NexusForever compares the level with the maximum twice; the call's race is checked too.
//! - A prerequisite of a type NexusForever has no check for counts as met (NexusForever refuses the quest): the client
//!   makes the same checks before it asks for a quest.
//! - A kill objective of more than one counts each kill as its share of the thousandths, rounded up and kept
//!   whole: NexusForever rounds each share down, so that an objective of 3 needs a fourth kill.
//! - A quest without objectives is achieved as it is taken (NexusForever leaves it under way until any other
//!   objective of the character moves on).
//! - A quest is handed in only if the bag can take its reward items: NexusForever hands it in and loses what does not
//!   fit. An invalid reward choice is refused before anything is taken.
//! - Only quests not under way nor done can be ignored (NexusForever loses an ignored quest's completion).
//! - Daily quests reset at the next 10:00 UTC and weekly ones at the next Tuesday 10:00 UTC; NexusForever skips the
//!   first reset after a start before 10:00.

use crate::character_create::Ids;
use crate::equipment::Outcome;
use crate::game_data::GameData;
use crate::inventory::{Creation, Event, location};
use crate::player::{PlayerState, packet};
use crate::quest_data::{CommunicatorEntry, ObjectiveEntry, QuestData, QuestEntry, objective_type, quest_flags};
use crate::quest_data::{repeat_period, reward_type};
use crate::xp::{Gain, Progress};
use chrono::{Datelike, NaiveDateTime, TimeDelta, Weekday};
use starcore_database::{CharacterQuest, QuestChanges};
use starcore_protocol::messages::item::reason;
use starcore_protocol::messages::player::{ItemLocation, ServerQuestInit, exp_reason};
use starcore_protocol::messages::quest::{
    NO_ITEM_LOCATION, QuestActive, QuestComplete, QuestInactive, QuestObjectiveProgress, ServerCommunicatorMessage,
    ServerQuestObjectiveUpdate, ServerQuestStateChange, quest_state, quest_state_flags,
};
use starcore_protocol::messages::vendor::{ServerGenericError, currency, generic_error};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};

/// `Faction` of each side.
const DOMINION: u32 = 166;
const EXILE: u32 = 167;
/// How deep prerequisites may refer to other prerequisites.
const MAX_PREREQUISITE_DEPTH: u32 = 8;

/// A quest of the log (`Quest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quest {
    pub id: u16,
    /// [`quest_state`].
    pub state: u8,
    /// [`quest_state_flags`].
    pub flags: u8,
    /// Each objective's progress, in the quest's order.
    pub progress: Vec<u32>,
    /// When a quest under way with a time limit fails.
    deadline: Option<Instant>,
    /// When a repeatable quest done can be taken again.
    pub reset: Option<NaiveDateTime>,
}

impl Quest {
    fn new(entry: &QuestEntry) -> Self {
        Self {
            id: entry.id,
            state: quest_state::UNKNOWN,
            flags: 0,
            progress: vec![0; entry.objectives.len()],
            deadline: None,
            reset: None,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, quest_state::ACCEPTED | quest_state::ACHIEVED)
    }

    fn is_inactive(&self) -> bool {
        matches!(self.state, quest_state::BOTCHED | quest_state::IGNORED | quest_state::MENTIONED)
    }

    fn complete(&self, entry: &QuestEntry, index: usize) -> bool {
        entry.objectives[index].is_done(self.progress.get(index).copied().unwrap_or_default())
    }
}

/// The quests a character knows, done, put aside or under way.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestLog {
    quests: BTreeMap<u16, Quest>,
    /// The quests to write at the next save.
    changed: BTreeSet<u16>,
    /// The quests to delete at the next save.
    deleted: BTreeSet<u16>,
}

impl QuestLog {
    /// `QuestManager`'s constructor: the saved quests the game tables know, in a state NexusForever keeps. The time
    /// left to a quest under way runs from now.
    pub fn load(data: &QuestData, saved: &[CharacterQuest], now: Instant) -> Self {
        let mut log = Self::default();
        for row in saved {
            let Some(entry) = data.entries.get(&row.quest_id) else {
                // NexusForever logs an error.
                tracing::warn!(quest = row.quest_id, "saved quest the game tables do not have, left out");
                continue;
            };
            let mut quest = Quest::new(entry);
            (quest.state, quest.flags, quest.reset) = (row.state, row.flags, row.reset);
            if !quest.is_active() && !quest.is_inactive() && quest.state != quest_state::COMPLETED {
                continue;
            }
            for &(index, progress) in &row.objectives {
                if let Some(slot) = quest.progress.get_mut(usize::from(index)) {
                    *slot = progress;
                }
            }
            if quest.is_active() {
                quest.deadline = row.timer.map(|ms| now + Duration::from_millis(u64::from(ms)));
            }
            log.quests.insert(row.quest_id, quest);
        }
        log
    }

    pub fn quest(&self, id: u16) -> Option<&Quest> {
        self.quests.get(&id)
    }

    /// `QuestManager.GetQuestState`.
    pub fn state(&self, id: u16) -> Option<u8> {
        self.quests.get(&id).map(|q| q.state)
    }

    /// The quests under way, by id.
    pub fn active(&self) -> impl Iterator<Item = &Quest> {
        self.quests.values().filter(|q| q.is_active())
    }

    /// `QuestManager.SendInitialPackets`: done, put aside and under way. "Completed today" is a reset still to come.
    pub fn init(&self, now: NaiveDateTime, instant: Instant) -> ServerQuestInit {
        let mut init = ServerQuestInit::default();
        for quest in self.quests.values() {
            match quest.state {
                quest_state::COMPLETED => init.completed.push(QuestComplete {
                    quest_id: quest.id,
                    completed_today: quest.reset.is_some_and(|reset| now < reset),
                }),
                _ if quest.is_inactive() => {
                    init.inactive.push(QuestInactive { quest_id: quest.id, state: quest.state })
                }
                _ => init.active.push(QuestActive {
                    quest_id: quest.id,
                    state: quest.state,
                    quest_objective_id: 0,
                    flags: u32::from(quest.flags),
                    objectives: quest
                        .progress
                        .iter()
                        .map(|&progress| QuestObjectiveProgress { progress, time_elapsed: 0 })
                        .collect(),
                    // NexusForever's `Timer`: the time left, in milliseconds.
                    quest_time_elapsed: time_left(quest.deadline, instant).unwrap_or(0),
                }),
            }
        }
        init
    }

    /// What the next save writes and deletes (`QuestManager.Save`): the quests that changed, and those under way
    /// against the clock, whose time left changes all the time.
    pub fn changes(&self, now: Instant) -> QuestChanges {
        let saved = self
            .quests
            .values()
            .filter(|q| self.changed.contains(&q.id) || q.deadline.is_some())
            .map(|q| CharacterQuest {
                quest_id: q.id,
                state: q.state,
                flags: q.flags,
                timer: time_left(q.deadline, now),
                reset: q.reset,
                objectives: q.progress.iter().enumerate().map(|(i, &p)| (i as u8, p)).collect(),
            })
            .collect();
        QuestChanges { saved, deleted: self.deleted.iter().copied().collect() }
    }

    /// The virtual items the quests under way still want (`VirtualCollect` objectives that can move on).
    pub fn virtual_items_wanted(&self, data: &QuestData) -> Vec<u32> {
        let mut wanted: Vec<u32> = self
            .wanted_objectives(data)
            .filter(|o| o.kind == objective_type::VIRTUAL_COLLECT)
            .map(|o| o.data)
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        wanted
    }

    /// Whether a quest under way has an objective of this type that can move on.
    pub fn wants(&self, data: &QuestData, kind: u32) -> bool {
        self.wanted_objectives(data).any(|o| o.kind == kind)
    }

    fn wanted_objectives<'a>(&'a self, data: &'a QuestData) -> impl Iterator<Item = &'a ObjectiveEntry> + 'a {
        self.quests.values().filter(|q| q.state == quest_state::ACCEPTED).flat_map(move |quest| {
            let entry = data.entries.get(&quest.id);
            entry.into_iter().flat_map(move |entry| {
                (0..entry.objectives.len())
                    .filter(move |&i| !quest.complete(entry, i) && can_update(quest, entry, i))
                    .map(move |i| &entry.objectives[i])
            })
        })
    }

    fn touch(&mut self, id: u16) {
        self.changed.insert(id);
        self.deleted.remove(&id);
    }

    /// The `State` setter: the client is told, the save will write it.
    fn set_state(&mut self, id: u16, state: u8, out: &mut Vec<Vec<u8>>) {
        if let Some(quest) = self.quests.get_mut(&id) {
            quest.state = state;
            if !quest.is_active() {
                quest.deadline = None;
            }
            self.touch(id);
            out.push(packet(&ServerQuestStateChange {
                quest_id: id,
                quest_state: u32::from(state),
                quest_objective_id: 0,
            }));
        }
    }

    /// `QuestManager.QuestMention`: a quest a call talked about, put aside until it is taken.
    fn mention(&mut self, entry: &QuestEntry, out: &mut Vec<Vec<u8>>) {
        let mut quest = self.quests.remove(&entry.id).unwrap_or_else(|| Quest::new(entry));
        quest.progress.fill(0);
        self.quests.insert(entry.id, quest);
        self.set_state(entry.id, quest_state::MENTIONED, out);
    }

    /// `QuestManager.ObjectiveUpdate`: the objectives of the quests under way of this type and data move on. Returns
    /// whether a quest changed state.
    pub fn objective_update(
        &mut self,
        data: &QuestData,
        kind: u32,
        value: u32,
        amount: u32,
        out: &mut Vec<Vec<u8>>,
    ) -> bool {
        let ids: Vec<u16> = self.active().map(|q| q.id).collect();
        let mut state_changed = false;
        for id in ids {
            state_changed |= self.update_quest(data, id, |o| o.kind == kind && o.data == value, amount, out);
        }
        state_changed
    }

    /// `Quest.ObjectiveUpdate` on one quest under way, for the objectives `matches` picks. Returns whether the quest
    /// was achieved.
    fn update_quest(
        &mut self,
        data: &QuestData,
        id: u16,
        matches: impl Fn(&ObjectiveEntry) -> bool,
        amount: u32,
        out: &mut Vec<Vec<u8>>,
    ) -> bool {
        let (Some(entry), Some(quest)) = (data.entries.get(&id), self.quests.get_mut(&id)) else { return false };
        if quest.state != quest_state::ACCEPTED {
            return false;
        }
        let mut changed = false;
        // Highest index first, so that one action does not complete sequential steps one after the other.
        for index in (0..entry.objectives.len()).rev() {
            let objective = &entry.objectives[index];
            if !matches(objective) || quest.complete(entry, index) || !can_update(quest, entry, index) {
                continue;
            }
            let old = quest.progress[index];
            quest.progress[index] = advance(objective, old, amount);
            if quest.progress[index] != old {
                out.push(objective_message(id, index, quest.progress[index]));
                changed = true;
            }
        }
        let required_done = (0..entry.objectives.len())
            .filter(|&i| !entry.objectives[i].is_optional())
            .all(|i| quest.complete(entry, i));
        if required_done {
            // `CompleteOptionalObjectives`.
            for index in 0..entry.objectives.len() {
                if entry.objectives[index].is_optional() && !quest.complete(entry, index) {
                    quest.progress[index] = entry.objectives[index].full();
                    out.push(objective_message(id, index, quest.progress[index]));
                    changed = true;
                }
            }
        }
        let achieved = (0..entry.objectives.len()).all(|i| quest.complete(entry, i));
        if changed {
            self.touch(id);
        }
        if achieved {
            self.set_state(id, quest_state::ACHIEVED, out);
        }
        achieved
    }

    /// `Quest.Update`'s timer: a quest under way whose time is up fails. Returns whether one did.
    pub fn expire(&mut self, now: Instant, out: &mut Vec<Vec<u8>>) -> bool {
        let botched: Vec<u16> =
            self.active().filter(|q| q.deadline.is_some_and(|deadline| deadline <= now)).map(|q| q.id).collect();
        for &id in &botched {
            self.set_state(id, quest_state::BOTCHED, out);
        }
        !botched.is_empty()
    }

    /// The next time a quest under way runs out of time.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.active().filter_map(|q| q.deadline).min()
    }
}

/// `Quest.CanUpdateObjective`: a sequential objective waits for those before it.
fn can_update(quest: &Quest, entry: &QuestEntry, index: usize) -> bool {
    !entry.objectives[index].is_sequential() || (0..index).all(|i| quest.complete(entry, i))
}

/// `QuestObjective.ObjectiveUpdate`. An objective counted in thousandths keeps a whole number of kills: the kills
/// done are read back from the thousandths, rounded, and the new count is written rounded up. A checklist takes the
/// bits of the objects activated.
fn advance(objective: &ObjectiveEntry, old: u32, amount: u32) -> u32 {
    if objective.is_checklist() {
        return old | amount;
    }
    if !objective.is_dynamic() {
        return old.saturating_add(amount).min(objective.max_value());
    }
    let count = u64::from(objective.count);
    let done = (u64::from(old) * count + 500) / 1000;
    let total = (done + u64::from(amount)).saturating_mul(1000).div_ceil(count);
    total.min(1000) as u32
}

fn objective_message(id: u16, index: usize, progress: u32) -> Vec<u8> {
    packet(&ServerQuestObjectiveUpdate { quest_id: id, quest_objective_index: index as u32, completed: progress })
}

fn time_left(deadline: Option<Instant>, now: Instant) -> Option<u32> {
    deadline.map(|d| u32::try_from(d.saturating_duration_since(now).as_millis()).unwrap_or(u32::MAX))
}

/// `GlobalQuestManager`'s resets: daily at 10:00 UTC, weekly on Tuesdays at 10:00 UTC, the next one after `now`.
pub fn next_reset(now: NaiveDateTime, period: u32) -> Option<NaiveDateTime> {
    let today = now.date().and_hms_opt(10, 0, 0)?;
    let next = |step: i64, first: NaiveDateTime| {
        let mut reset = first;
        while reset <= now {
            reset += TimeDelta::days(step);
        }
        reset
    };
    match period {
        repeat_period::DAILY => Some(next(1, today)),
        repeat_period::WEEKLY => {
            let days = (Weekday::Tue.num_days_from_monday() + 7 - now.weekday().num_days_from_monday()) % 7;
            Some(next(7, today + TimeDelta::days(i64::from(days))))
        }
        _ => None,
    }
}

/// What a quest operation did: messages to the player in order (items, currencies, experience, quests), and the
/// experience it gained, whose own messages are among them.
#[derive(Debug, Default)]
pub struct QuestOutcome {
    pub outcome: Outcome,
    pub progress: Progress,
}

impl QuestOutcome {
    fn message(&mut self, message: Vec<u8>) {
        self.outcome.to_self.push(message);
    }

    fn merge(&mut self, other: Outcome) {
        self.outcome.to_self.extend(other.to_self);
        self.outcome.to_others.extend(other.to_others);
        self.outcome.entity_changed |= other.entity_changed;
    }

    fn messages(&mut self, messages: Vec<Vec<u8>>) {
        self.outcome.to_self.extend(messages);
    }
}

/// Why a quest request was refused, where NexusForever throws: the client asked for something it should not have.
pub type Refused = &'static str;

fn inventory_full() -> Vec<u8> {
    packet(&ServerGenericError { error: generic_error::ITEM_INVENTORY_FULL })
}

impl PlayerState {
    fn faction(&self) -> u32 {
        u32::from(self.details.character.faction_id)
    }

    /// `PrerequisiteManager.Meets`.
    pub fn meets_prerequisite(&self, game: &GameData, id: u32) -> bool {
        self.meets_prerequisite_at(game, id, 0)
    }

    fn meets_prerequisite_at(&self, game: &GameData, id: u32, depth: u32) -> bool {
        let Some(entry) = game.quests.prerequisites.get(&id) else {
            // NexusForever throws.
            tracing::debug!(prerequisite = id, "unknown prerequisite counted as met");
            return true;
        };
        let mut checks = entry.checks.iter().filter(|check| check.0 != 0);
        match entry.mode {
            0 => checks.all(|&check| self.meets_check(game, check, depth)),
            1 => checks.any(|&check| self.meets_check(game, check, depth)),
            _ => false,
        }
    }

    /// One check of a prerequisite (`IPrerequisiteCheck.Meets`): (type, comparison, object, value).
    fn meets_check(
        &self,
        game: &GameData,
        (kind, comparison, object, value): (u32, u32, u32, u32),
        depth: u32,
    ) -> bool {
        const EQUAL: u32 = 1;
        const NOT_EQUAL: u32 = 2;
        let equality = |actual: u32| match comparison {
            EQUAL => actual == value,
            NOT_EQUAL => actual != value,
            _ => false,
        };
        let character = &self.details.character;
        match kind {
            // Level
            1 => match comparison {
                EQUAL => self.level == value,
                NOT_EQUAL => self.level != value,
                3 => self.level >= value,
                4 => self.level > value,
                5 => self.level <= value,
                6 => self.level < value,
                _ => false,
            },
            // Race
            2 => equality(u32::from(character.race)),
            // Class: NexusForever lets other comparisons through.
            3 => match comparison {
                EQUAL | NOT_EQUAL => equality(u32::from(character.class)),
                _ => true,
            },
            // QuestState: an unknown quest has no state, equal to none.
            6 => {
                let state = u16::try_from(object).ok().and_then(|quest| self.quests.state(quest)).map(u32::from);
                match comparison {
                    EQUAL => state == Some(value),
                    NOT_EQUAL => state != Some(value),
                    _ => false,
                }
            }
            // OtherPrerequisite
            11 if depth < MAX_PREREQUISITE_DEPTH => match comparison {
                EQUAL => self.meets_prerequisite_at(game, object, depth + 1),
                NOT_EQUAL => !self.meets_prerequisite_at(game, object, depth + 1),
                _ => false,
            },
            11 => false,
            // Path
            52 => comparison == EQUAL && u32::from(character.active_path) == value,
            // BaseFaction
            250 => equality(self.faction()),
            _ => true,
        }
    }

    /// `QuestManager.MeetsPrerequisites`; the number of quests under way is checked only when taking one.
    fn meets_quest_prerequisites(&self, game: &GameData, entry: &QuestEntry, taking: bool) -> bool {
        let character = &self.details.character;
        let side = match entry.faction {
            0 => Some(EXILE),
            1 => Some(DOMINION),
            _ => None,
        };
        if side.is_some_and(|side| side != self.faction())
            || (entry.prerequisite_race != 0 && entry.prerequisite_race != u32::from(character.race))
            || (entry.prerequisite_class != 0 && entry.prerequisite_class != u32::from(character.class))
            || self.level < entry.prerequisite_level
        {
            return false;
        }
        if !entry.prerequisite_quests.is_empty() {
            let done = |quest: &u16| self.quests.state(*quest) == Some(quest_state::COMPLETED);
            let met = if entry.prerequisite_flags & 1 != 0 {
                entry.prerequisite_quests.iter().any(done)
            } else {
                entry.prerequisite_quests.iter().all(done)
            };
            if !met {
                return false;
            }
        }
        if entry.prerequisite_id != 0 && !self.meets_prerequisite(game, entry.prerequisite_id) {
            return false;
        }
        // NexusForever (and the client) allow one more than the formula says.
        !taking || entry.is_contract() || self.quests.active().count() <= game.quests.max_active as usize
    }

    /// `CommunicatorMessage.Meets` (see the module's notes for the level window and the race).
    fn meets_call(&self, game: &GameData, call: &CommunicatorEntry) -> bool {
        let character = &self.details.character;
        if (call.world_id != 0 && call.world_id != u32::from(character.world_id))
            || (call.min_level != 0 && self.level < call.min_level)
            || (call.max_level != 0 && self.level > call.max_level)
            || (call.faction_id != 0 && call.faction_id != self.faction())
            || (call.class_id != 0 && call.class_id != u32::from(character.class))
            || (call.race_id != 0 && call.race_id != u32::from(character.race))
        {
            return false;
        }
        let states_met = call
            .quest_states
            .iter()
            .filter(|(quest, _)| *quest != 0)
            .all(|&(quest, state)| self.quests.state(quest) == Some(state));
        states_met && (call.prerequisite_id == 0 || self.meets_prerequisite(game, call.prerequisite_id))
    }

    /// The calls now due: each mentions a quest the character does not know yet and whose prerequisites it meets,
    /// then rings.
    pub fn communicator_calls(&mut self, game: &GameData) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for call in &game.quests.communicator {
            let Some(entry) = game.quests.entries.get(&call.quest) else { continue };
            if self.quests.quest(call.quest).is_some()
                || !self.meets_call(game, call)
                || !self.meets_quest_prerequisites(game, entry, false)
            {
                continue;
            }
            self.quests.mention(entry, &mut out);
            out.push(packet(&ServerCommunicatorMessage { communicator_messages_id: call.id, check_conditions: true }));
            tracing::debug!(call = call.id, quest = call.quest, "communicator call");
        }
        out
    }

    /// Objectives move on (see [`QuestLog::objective_update`]); calls a new state brings ring.
    pub fn quest_event(&mut self, game: &GameData, kind: u32, value: u32, amount: u32) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if self.quests.objective_update(&game.quests, kind, value, amount, &mut out) {
            out.extend(self.communicator_calls(game));
        }
        out
    }

    /// `UnitEntity.RewardKiller` (and the `quest kill` command): the kill objectives of a creature.
    pub fn quest_kill(&mut self, game: &GameData, creature_id: u32, amount: u32) -> Vec<Vec<u8>> {
        let mut out = self.quest_event(game, objective_type::KILL_CREATURE, creature_id, amount);
        out.extend(self.quest_event(game, objective_type::KILL_CREATURE2, creature_id, amount));
        for &group in game.quests.creature_groups.get(&creature_id).into_iter().flatten() {
            out.extend(self.quest_event(game, objective_type::KILL_TARGET_GROUP, group, amount));
            out.extend(self.quest_event(game, objective_type::KILL_TARGET_GROUPS, group, amount));
        }
        out
    }

    /// `ClientEntityInteract`: using or talking to a creature.
    pub fn quest_interact(&mut self, game: &GameData, creature_id: u32) -> Vec<Vec<u8>> {
        let mut out = self.quest_event(game, objective_type::ACTIVATE_ENTITY, creature_id, 1);
        out.extend(self.quest_event(game, objective_type::TALK_TO, creature_id, 1));
        for &group in game.quests.creature_groups.get(&creature_id).into_iter().flatten() {
            out.extend(self.quest_event(game, objective_type::TALK_TO_TARGET_GROUP, group, 1));
        }
        out
    }

    /// `ClientActivateUnitCast` and `ClientActivateUnit`: activating an object, whose place in a checklist is its
    /// quest checklist index. Besides NexusForever's objectives, StarCore moves on those of a successful interaction
    /// with it and of a checklist of objects (see [`ObjectiveEntry::is_checklist`]).
    pub fn quest_activate(&mut self, game: &GameData, creature_id: u32, checklist_index: u8) -> Vec<Vec<u8>> {
        let mut out = self.quest_event(game, objective_type::ACTIVATE_ENTITY, creature_id, 1);
        out.extend(self.quest_event(game, objective_type::SUCCEED_CSI, creature_id, 1));
        let bit = 1u32.checked_shl(u32::from(checklist_index)).unwrap_or(0);
        for &group in game.quests.creature_groups.get(&creature_id).into_iter().flatten() {
            out.extend(self.quest_event(game, objective_type::ACTIVATE_TARGET_GROUP, group, 1));
            out.extend(self.quest_event(game, objective_type::ACTIVATE_TARGET_GROUP_CHECKLIST, group, bit));
        }
        out
    }

    /// `QuestManager.QuestAdd(questId, item)`: from an item, or from a creature in sight that gives it or a call that
    /// delivers it. `seen` holds the creature ids of the entities the character sees.
    #[allow(clippy::too_many_arguments)]
    pub fn accept_quest(
        &mut self,
        game: &GameData,
        ids: &Ids,
        guid: u32,
        quest_id: u16,
        item: Option<ItemLocation>,
        seen: &HashSet<u32>,
        now: NaiveDateTime,
    ) -> Result<QuestOutcome, Refused> {
        let entry = game.quests.entries.get(&quest_id).ok_or("unknown quest")?;
        match self.quests.quest(quest_id) {
            Some(quest) if quest.is_active() => return Err("quest already under way"),
            Some(quest) if quest.state == quest_state::COMPLETED => {
                if entry.repeat_period == 0 {
                    return Err("quest already done");
                }
                if quest.reset.is_some_and(|reset| now < reset) {
                    return Err("quest not reset yet");
                }
            }
            _ => {}
        }
        match item.filter(|at| at.location != NO_ITEM_LOCATION) {
            Some(at) => {
                let item = self.inventory.item_at(at).ok_or("no item there")?;
                if game.quests.item_quests.get(&item.item_id) != Some(&quest_id) {
                    return Err("the item does not start that quest");
                }
            }
            None => {
                let giver = game.quests.givers.get(&quest_id).is_some_and(|g| g.iter().any(|c| seen.contains(c)));
                let call = game.quests.communicator.iter().any(|c| c.quest == quest_id && self.meets_call(game, c));
                if !giver && !call {
                    return Err("no quest giver in sight and no call");
                }
            }
        }
        // NexusForever sends no error: the client makes the same checks.
        if !self.meets_quest_prerequisites(game, entry, true) {
            return Err("quest prerequisites not met");
        }
        Ok(self.add_quest(game, ids, guid, entry))
    }

    /// `QuestManager.QuestRetry`: a failed quest taken again, with the same checks.
    pub fn retry_quest(
        &mut self,
        game: &GameData,
        ids: &Ids,
        guid: u32,
        quest_id: u16,
        seen: &HashSet<u32>,
        now: NaiveDateTime,
    ) -> Result<QuestOutcome, Refused> {
        if self.quests.state(quest_id) != Some(quest_state::BOTCHED) {
            return Err("quest not failed");
        }
        self.accept_quest(game, ids, guid, quest_id, None, seen, now)
    }

    /// The `quest add` command (`QuestManager.QuestAdd(info)`): no giver, item nor prerequisite needed.
    pub fn add_quest_by_command(
        &mut self,
        game: &GameData,
        ids: &Ids,
        guid: u32,
        quest_id: u16,
    ) -> Result<QuestOutcome, Refused> {
        let entry = game.quests.entries.get(&quest_id).ok_or("unknown quest")?;
        if self.quests.quest(quest_id).is_some_and(Quest::is_active) {
            return Err("quest already under way");
        }
        Ok(self.add_quest(game, ids, guid, entry))
    }

    /// `QuestManager.QuestAdd(info)`: the items the quest gives, then the quest under way and tracked.
    fn add_quest(&mut self, game: &GameData, ids: &Ids, guid: u32, entry: &QuestEntry) -> QuestOutcome {
        let mut result = QuestOutcome::default();
        if (self.inventory.free_slots(location::INVENTORY) as usize) < entry.pushed_items.len() {
            result.message(inventory_full());
            return result;
        }
        let mut events = Vec::new();
        for &(item_id, count) in &entry.pushed_items {
            let creation = Creation { bag: location::INVENTORY, item_id, count, charges: 0, reason: reason::NO_REASON };
            self.inventory.create_item(game, ids, creation, &mut events);
        }
        let applied = self.apply(game, guid, events);
        result.merge(applied);
        let id = entry.id;
        let mut quest = self.quests.quests.remove(&id).unwrap_or_else(|| Quest::new(entry));
        quest.progress.fill(0);
        quest.flags |= quest_state_flags::TRACKED as u8;
        quest.deadline =
            (entry.max_time_ms != 0).then(|| Instant::now() + Duration::from_millis(u64::from(entry.max_time_ms)));
        self.quests.quests.insert(id, quest);
        let mut out = Vec::new();
        self.quests.set_state(id, quest_state::ACCEPTED, &mut out);
        if entry.objectives.is_empty() {
            self.quests.set_state(id, quest_state::ACHIEVED, &mut out);
        }
        tracing::debug!(quest = id, "quest taken");
        result.messages(out);
        let calls = self.communicator_calls(game);
        result.messages(calls);
        result
    }

    /// `QuestManager.QuestComplete`: an achieved quest handed in to a creature in sight that receives it, or through
    /// the communicator for a quest that allows it. An auto-complete quest not taken yet is taken and handed in at
    /// once. The quest's items go back, its rewards come: the items, the chosen reward, experience and credits.
    #[allow(clippy::too_many_arguments)]
    pub fn complete_quest(
        &mut self,
        game: &GameData,
        ids: &Ids,
        guid: u32,
        request: (u16, u16, bool),
        seen: &HashSet<u32>,
        signature: bool,
        now: NaiveDateTime,
    ) -> Result<QuestOutcome, Refused> {
        let (quest_id, reward, communicator) = request;
        let entry = game.quests.entries.get(&quest_id).ok_or("unknown quest")?;
        let mut result = QuestOutcome::default();
        if !self.quests.quest(quest_id).is_some_and(Quest::is_active) {
            if !entry.is_auto_complete() {
                return Err("quest not under way");
            }
            result = self.accept_quest(game, ids, guid, quest_id, None, seen, now)?;
            if !self.quests.quest(quest_id).is_some_and(Quest::is_active) {
                return Ok(result);
            }
            let mut out = Vec::new();
            if self.quests.state(quest_id) != Some(quest_state::ACHIEVED) {
                self.quests.set_state(quest_id, quest_state::ACHIEVED, &mut out);
            }
            result.messages(out);
        }
        if self.quests.state(quest_id) != Some(quest_state::ACHIEVED) {
            return Err("quest not achieved");
        }
        if communicator {
            if !entry.is_communicator_received() {
                return Err("quest not handed in through the communicator");
            }
        } else if !game.quests.receivers.get(&quest_id).is_some_and(|r| r.iter().any(|c| seen.contains(c))) {
            return Err("no quest receiver in sight");
        }
        let rewards = game.quests.rewards.get(&quest_id).map(Vec::as_slice).unwrap_or_default();
        let chosen = match reward {
            0 => None,
            id => Some(*rewards.iter().find(|r| r.id == u32::from(id)).ok_or("invalid reward")?),
        };
        let given: Vec<_> = rewards.iter().filter(|r| r.flags == 0).copied().chain(chosen).collect();
        let reward_items: Vec<(u32, u32)> = given
            .iter()
            .filter(|r| r.kind == reward_type::ITEM && game.items.contains_key(&r.object_id))
            .map(|r| (r.object_id, r.amount))
            .collect();
        // StarCore: the reward items must fit, once the quest's own items are back.
        let mut after = self.inventory.clone();
        for &(item_id, count) in &entry.pushed_items {
            after.take_items(item_id, count, &mut Vec::new());
        }
        if !after.room_for_all(game, &reward_items) {
            result.message(inventory_full());
            return Ok(result);
        }

        let mut events = Vec::new();
        for &(item_id, count) in &entry.pushed_items {
            self.inventory.take_items(item_id, count, &mut events);
        }
        for reward in &given {
            match reward.kind {
                reward_type::ITEM => {
                    let creation = Creation {
                        bag: location::INVENTORY,
                        item_id: reward.object_id,
                        count: reward.amount,
                        charges: 0,
                        reason: reason::NO_REASON,
                    };
                    self.inventory.create_item(game, ids, creation, &mut events);
                }
                reward_type::MONEY => {
                    let messages = u8::try_from(reward.object_id)
                        .map(|c| self.wallet.add(game, c, u64::from(reward.amount), false))
                        .unwrap_or_default();
                    events.extend(messages.into_iter().map(Event::Message));
                }
                kind => tracing::debug!(quest = quest_id, kind, "quest reward of a type not handled"),
            }
        }
        let applied = self.apply(game, guid, events);
        result.merge(applied);
        let xp = game.quests.reward_xp(entry, &game.base_quest_xp);
        if xp != 0 {
            let gain = Gain { earned: xp, reason: exp_reason::QUEST, signature, target: 0 };
            let mut progress = self.grant_xp(game, ids, guid, gain);
            result.messages(std::mem::take(&mut progress.to_self));
            result.progress = progress;
        }
        let money = game.quests.reward_money(entry);
        if money != 0 {
            let credits = self.wallet.add(game, currency::CREDITS, u64::from(money), false);
            result.messages(credits);
        }
        let mut out = Vec::new();
        self.quests.set_state(quest_id, quest_state::COMPLETED, &mut out);
        if let Some(quest) = self.quests.quests.get_mut(&quest_id) {
            quest.reset = next_reset(now, entry.repeat_period);
        }
        result.messages(out);
        let calls = self.communicator_calls(game);
        result.messages(calls);
        tracing::debug!(quest = quest_id, xp, money, "quest handed in");
        Ok(result)
    }

    /// `QuestManager.QuestAbandon`: a quest a call mentioned goes back to being mentioned, others leave the log.
    pub fn abandon_quest(&mut self, game: &GameData, quest_id: u16) -> Result<Vec<Vec<u8>>, Refused> {
        let entry = game.quests.entries.get(&quest_id).ok_or("unknown quest")?;
        let quest = self.quests.quest(quest_id).filter(|q| q.is_active() || q.is_inactive()).ok_or("no such quest")?;
        // `Quest.CanAbandon`.
        if (quest.state != quest_state::BOTCHED && entry.flags & quest_flags::CANNOT_ABANDON != 0)
            || (quest.state == quest_state::ACHIEVED && entry.flags & quest_flags::CANNOT_ABANDON_WHEN_ACHIEVED != 0)
        {
            return Err("quest cannot be abandoned");
        }
        let mut out = Vec::new();
        if game.quests.communicator.iter().any(|c| c.quest == quest_id) {
            self.quests.mention(entry, &mut out);
        } else {
            self.quests.set_state(quest_id, quest_state::ABANDONED, &mut out);
            self.quests.quests.remove(&quest_id);
            self.quests.changed.remove(&quest_id);
            self.quests.deleted.insert(quest_id);
        }
        out.extend(self.communicator_calls(game));
        Ok(out)
    }

    /// `QuestManager.QuestIgnore`: a quest not under way nor done, set aside or back to mentioned.
    pub fn ignore_quest(&mut self, game: &GameData, quest_id: u16, ignored: bool) -> Result<Vec<Vec<u8>>, Refused> {
        let entry = game.quests.entries.get(&quest_id).ok_or("unknown quest")?;
        if self.quests.quest(quest_id).is_some_and(|q| q.is_active() || q.state == quest_state::COMPLETED) {
            return Err("quest under way or done");
        }
        let mut quest = self.quests.quests.remove(&quest_id).unwrap_or_else(|| Quest::new(entry));
        quest.progress.fill(0);
        self.quests.quests.insert(quest_id, quest);
        let mut out = Vec::new();
        let state = if ignored { quest_state::IGNORED } else { quest_state::MENTIONED };
        self.quests.set_state(quest_id, state, &mut out);
        out.extend(self.communicator_calls(game));
        Ok(out)
    }

    /// `QuestManager.QuestTrack`: the tracker shows a quest under way or not (nothing is sent).
    pub fn track_quest(&mut self, quest_id: u16, tracked: bool) -> Result<(), Refused> {
        let quest = self.quests.quests.get_mut(&quest_id).filter(|q| q.is_active()).ok_or("quest not under way")?;
        let flag = quest_state_flags::TRACKED as u8;
        if tracked {
            quest.flags |= flag;
        } else {
            quest.flags &= !flag;
        }
        self.quests.touch(quest_id);
        Ok(())
    }

    /// The `quest achieve` and `quest achieveobjective` commands (`QuestManager.QuestAchieve` and
    /// `QuestAchieveObjective`): an objective, or each, moves on by its whole count, along with those of the same
    /// type and data.
    pub fn achieve_quest(
        &mut self,
        game: &GameData,
        quest_id: u16,
        index: Option<usize>,
    ) -> Result<Vec<Vec<u8>>, Refused> {
        let entry = game.quests.entries.get(&quest_id).ok_or("unknown quest")?;
        if self.quests.state(quest_id) != Some(quest_state::ACCEPTED) {
            return Err("quest not under way");
        }
        let objectives: Vec<ObjectiveEntry> = match index {
            Some(index) => vec![*entry.objectives.get(index).ok_or("no such objective")?],
            None => entry.objectives.clone(),
        };
        let mut out = Vec::new();
        let mut achieved = false;
        for objective in objectives {
            let matches = |o: &ObjectiveEntry| o.kind == objective.kind && o.data == objective.data;
            achieved |= self.quests.update_quest(&game.quests, quest_id, matches, objective.full(), &mut out);
        }
        if achieved {
            out.extend(self.communicator_calls(game));
        }
        Ok(out)
    }

    /// Quests under way whose time is up fail.
    pub fn quest_timers(&mut self, game: &GameData, now: Instant) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if self.quests.expire(now, &mut out) {
            out.extend(self.communicator_calls(game));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quest_data::objective_flags;
    use chrono::NaiveDate;

    fn kill(data: u32, count: u32) -> ObjectiveEntry {
        ObjectiveEntry { id: 1, kind: objective_type::KILL_CREATURE, flags: 0, data, count, reward_pane: 0 }
    }

    fn data_with(entries: Vec<QuestEntry>) -> QuestData {
        QuestData { entries: entries.into_iter().map(|e| (e.id, e)).collect(), max_active: 40, ..Default::default() }
    }

    fn log_with(data: &QuestData, quests: &[(u16, u8)]) -> QuestLog {
        let saved: Vec<CharacterQuest> =
            quests.iter().map(|&(quest_id, state)| CharacterQuest { quest_id, state, ..Default::default() }).collect();
        QuestLog::load(data, &saved, Instant::now())
    }

    fn opcode(message: &[u8]) -> u16 {
        u16::from_le_bytes([message[0], message[1]])
    }

    #[test]
    fn kills_counted_in_thousandths_stay_whole() {
        let three = kill(5, 3);
        let mut progress = 0;
        let mut seen = Vec::new();
        for _ in 0..3 {
            progress = advance(&three, progress, 1);
            seen.push(progress);
        }
        assert_eq!(seen, [334, 667, 1000], "three kills complete an objective of three");
        assert_eq!(advance(&three, 333, 1), 667, "NexusForever's rounded down share still counts one kill");
        assert_eq!(advance(&kill(5, 80), 0, 1), 13);
        assert_eq!(advance(&kill(5, 8), 0, 8), 1000);
        assert_eq!(advance(&kill(5, 1), 0, 4), 1, "an objective of one is a plain count");
        let talk = ObjectiveEntry { kind: objective_type::TALK_TO, ..kill(5, 3) };
        assert_eq!(advance(&talk, 2, 5), 3);
    }

    #[test]
    fn objectives_move_on_in_order_and_achieve_the_quest() {
        let first = kill(100, 1);
        let second = ObjectiveEntry { flags: objective_flags::SEQUENTIAL, ..kill(100, 1) };
        let optional = ObjectiveEntry { flags: objective_flags::OPTIONAL, ..kill(200, 2) };
        let data =
            data_with(vec![QuestEntry { id: 7, objectives: vec![first, second, optional], ..Default::default() }]);
        let mut log = log_with(&data, &[(7, quest_state::ACCEPTED)]);
        let mut out = Vec::new();
        assert!(!log.objective_update(&data, objective_type::KILL_CREATURE, 100, 1, &mut out));
        assert_eq!(log.quest(7).unwrap().progress, [1, 0, 0], "the sequential step waits for the first");
        assert_eq!(out.len(), 1);
        out.clear();
        assert!(log.objective_update(&data, objective_type::KILL_CREATURE, 100, 1, &mut out));
        let quest = log.quest(7).unwrap();
        let progress = [1, 1, 1000];
        assert_eq!((quest.progress.as_slice(), quest.state), (progress.as_slice(), quest_state::ACHIEVED));
        let opcodes: Vec<u16> = out.iter().map(|m| opcode(m)).collect();
        let (update, state) = (
            starcore_protocol::Opcode::ServerQuestObjectiveUpdate as u16,
            starcore_protocol::Opcode::ServerQuestStateChange as u16,
        );
        assert_eq!(opcodes, [update, update, state], "the step, the optional objective completed, the state");
        out.clear();
        assert!(!log.objective_update(&data, objective_type::KILL_CREATURE, 100, 1, &mut out));
        assert!(out.is_empty(), "an achieved quest no longer moves");
        let changes = log.changes(Instant::now());
        assert_eq!(changes.saved[0].objectives, [(0, 1), (1, 1), (2, 1000)]);
    }

    #[test]
    fn the_init_lists_done_set_aside_and_under_way_quests() {
        let data = data_with(
            [1, 2, 3, 4]
                .into_iter()
                .map(|id| QuestEntry { id, objectives: vec![kill(1, 1)], ..Default::default() })
                .collect(),
        );
        let now = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(12, 0, 0).unwrap();
        let mut saved = vec![
            CharacterQuest {
                quest_id: 1,
                state: quest_state::COMPLETED,
                reset: Some(now + TimeDelta::hours(1)),
                ..Default::default()
            },
            CharacterQuest { quest_id: 2, state: quest_state::MENTIONED, ..Default::default() },
            CharacterQuest {
                quest_id: 3,
                state: quest_state::ACCEPTED,
                flags: 2,
                timer: Some(60_000),
                objectives: vec![(0, 1), (7, 9)],
                ..Default::default()
            },
            CharacterQuest { quest_id: 4, state: quest_state::ABANDONED, ..Default::default() },
            CharacterQuest { quest_id: 9, state: quest_state::ACCEPTED, ..Default::default() },
        ];
        saved.sort_by_key(|q| q.quest_id);
        let instant = Instant::now();
        let log = QuestLog::load(&data, &saved, instant);
        let init = log.init(now, instant);
        assert_eq!(init.completed, [QuestComplete { quest_id: 1, completed_today: true }]);
        assert_eq!(init.inactive, [QuestInactive { quest_id: 2, state: quest_state::MENTIONED }]);
        assert_eq!(init.active.len(), 1, "an abandoned or unknown quest is left out");
        let active = &init.active[0];
        assert_eq!((active.quest_id, active.flags, active.quest_time_elapsed), (3, 2, 60_000));
        assert_eq!(active.objectives, [QuestObjectiveProgress { progress: 1, time_elapsed: 0 }]);
        let changes = log.changes(instant + Duration::from_secs(20));
        assert_eq!(changes.saved.len(), 1, "a quest against the clock is saved with its time left");
        assert_eq!(changes.saved[0].timer, Some(40_000));
    }

    #[test]
    fn time_up_fails_the_quest() {
        let data = data_with(vec![QuestEntry { id: 3, objectives: vec![kill(1, 1)], ..Default::default() }]);
        let start = Instant::now();
        let saved =
            [CharacterQuest { quest_id: 3, state: quest_state::ACCEPTED, timer: Some(1_000), ..Default::default() }];
        let mut log = QuestLog::load(&data, &saved, start);
        let mut out = Vec::new();
        assert!(!log.expire(start + Duration::from_millis(999), &mut out));
        assert_eq!(log.next_deadline(), Some(start + Duration::from_secs(1)));
        assert!(log.expire(start + Duration::from_secs(1), &mut out));
        assert_eq!((log.state(3), log.next_deadline()), (Some(quest_state::BOTCHED), None));
        assert_eq!(log.changes(start).saved[0].timer, None);
    }

    #[test]
    fn virtual_items_are_wanted_while_their_objective_can_move_on() {
        let collect = ObjectiveEntry { kind: objective_type::VIRTUAL_COLLECT, ..kill(55, 2) };
        let later = ObjectiveEntry { flags: objective_flags::SEQUENTIAL, ..collect };
        let first = ObjectiveEntry { kind: objective_type::VIRTUAL_COLLECT, data: 66, ..kill(66, 1) };
        let data = data_with(vec![QuestEntry { id: 1, objectives: vec![first, later], ..Default::default() }]);
        let mut log = log_with(&data, &[(1, quest_state::ACCEPTED)]);
        assert_eq!(log.virtual_items_wanted(&data), [66], "the second waits for the first");
        log.objective_update(&data, objective_type::VIRTUAL_COLLECT, 66, 1, &mut Vec::new());
        assert_eq!(log.virtual_items_wanted(&data), [55]);
        assert!(log.wants(&data, objective_type::VIRTUAL_COLLECT));
        assert!(!log.wants(&data, objective_type::ENTER_ZONE));
    }

    #[test]
    fn resets_come_at_ten_utc() {
        let at = |d, h| NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(h, 0, 0).unwrap();
        // 14 December 2026 is a Monday.
        assert_eq!(next_reset(at(14, 9), repeat_period::DAILY), Some(at(14, 10)));
        assert_eq!(next_reset(at(14, 10), repeat_period::DAILY), Some(at(15, 10)));
        assert_eq!(next_reset(at(14, 9), repeat_period::WEEKLY), Some(at(15, 10)));
        assert_eq!(next_reset(at(15, 11), repeat_period::WEEKLY), Some(at(22, 10)));
        assert_eq!(next_reset(at(14, 9), 0), None);
    }

    #[test]
    fn a_checklist_counts_the_objects_activated_once_each() {
        let list = ObjectiveEntry { kind: objective_type::ACTIVATE_TARGET_GROUP_CHECKLIST, ..kill(9, 3) };
        assert_eq!(list.full(), 0b111);
        let mut progress = advance(&list, 0, 1 << 2);
        progress = advance(&list, progress, 1 << 2);
        assert_eq!(progress, 0b100, "the same object twice counts once");
        assert!(!list.is_done(progress));
        progress = advance(&list, advance(&list, progress, 1 << 0), 1 << 4);
        assert!(list.is_done(progress), "three objects of the list, wherever they stand in it");
        let long = ObjectiveEntry { count: 99, ..list };
        assert!(long.is_done(long.full()), "a list longer than the progress holds");
    }
}
