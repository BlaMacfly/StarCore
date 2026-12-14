//! The client tables quests read (NexusForever's `GlobalQuestManager`, `QuestInfo`, `QuestObjectiveInfo`, the target
//! groups of `AssetManager` and the `Prerequisite` table of `PrerequisiteManager`): quests and their objectives and
//! rewards, who gives and receives them, the communicator calls that deliver them, and the creatures that count for
//! an objective.

use starcore_data::{DataError, GameTable};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// `QuestObjectiveType` values StarCore counts.
pub mod objective_type {
    pub const KILL_CREATURE: u32 = 2;
    pub const TALK_TO: u32 = 3;
    pub const COLLECT_ITEM: u32 = 4;
    pub const ACTIVATE_ENTITY: u32 = 5;
    pub const KILL_TARGET_GROUPS: u32 = 8;
    /// `data` a creature, used once a client side interaction succeeds.
    pub const SUCCEED_CSI: u32 = 12;
    /// `data` a target group of creatures to use.
    pub const ACTIVATE_TARGET_GROUP_CHECKLIST: u32 = 14;
    pub const KILL_TARGET_GROUP: u32 = 16;
    pub const ENTER_ZONE: u32 = 17;
    pub const TALK_TO_TARGET_GROUP: u32 = 18;
    pub const ACTIVATE_TARGET_GROUP: u32 = 23;
    /// `data` a `VirtualItem`: quest items that take no room.
    pub const VIRTUAL_COLLECT: u32 = 32;
    pub const KILL_CREATURE2: u32 = 46;
}

/// `QuestObjectiveFlags` values.
pub mod objective_flags {
    pub const SEQUENTIAL: u32 = 0x0002;
    pub const HIDDEN: u32 = 0x0008;
    pub const OPTIONAL: u32 = 0x0020;
    pub const UNKNOWN_0200: u32 = 0x0200;
}

/// `Quest2.flags` values.
pub mod quest_flags {
    pub const AUTO_COMPLETE: u32 = 0x0001;
    pub const COMMUNICATOR_RECEIVED: u32 = 0x0008;
    pub const CANNOT_ABANDON: u32 = 0x4000;
    pub const CANNOT_ABANDON_WHEN_ACHIEVED: u32 = 0x8000;
    pub const CONTRACT: u32 = 0x8_0000;
}

/// `QuestRewardType` values NexusForever hands out.
pub mod reward_type {
    pub const ITEM: u32 = 1;
    pub const MONEY: u32 = 3;
}

/// `QuestRepeatPeriod` values.
pub mod repeat_period {
    pub const DAILY: u32 = 1;
    pub const WEEKLY: u32 = 2;
}

/// `TargetGroupType` values NexusForever's `AssetManager.AddToTargets` follows.
mod target_group_type {
    pub const CREATURE_ID_GROUP: u32 = 1;
    pub const OTHER_TARGET_GROUP: u32 = 10;
    pub const OTHER_TARGET_GROUP_CREATURES: u32 = 11;
}

/// A `QuestObjective` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ObjectiveEntry {
    pub id: u32,
    /// [`objective_type`].
    pub kind: u32,
    /// [`objective_flags`].
    pub flags: u32,
    /// A creature, target group, item, zone... by the type.
    pub data: u32,
    pub count: u32,
    /// The target group the quest window shows (`targetGroupIdRewardPane`).
    pub reward_pane: u32,
}

impl ObjectiveEntry {
    pub fn is_sequential(&self) -> bool {
        self.flags & objective_flags::SEQUENTIAL != 0
    }

    pub fn is_optional(&self) -> bool {
        self.flags & objective_flags::OPTIONAL != 0
    }

    /// `QuestObjective.IsDynamic`: a kill objective of more than one counts in thousandths of the whole.
    pub fn is_dynamic(&self) -> bool {
        use objective_type::*;
        matches!(self.kind, KILL_CREATURE | KILL_TARGET_GROUPS | 15 | KILL_TARGET_GROUP | KILL_CREATURE2)
            && self.count > 1
            && self.flags & objective_flags::UNKNOWN_0200 == 0
    }

    /// `QuestObjective.GetMaxValue`: the progress that completes it.
    pub fn max_value(&self) -> u32 {
        if self.is_dynamic() { 1000 } else { self.count }
    }

    /// A checklist of objects to activate: its progress has one bit per object of the list, the entity's quest
    /// checklist index, and it is done when `count` bits are set (all 32, for the few lists that ask for more).
    pub fn is_checklist(&self) -> bool {
        self.kind == objective_type::ACTIVATE_TARGET_GROUP_CHECKLIST
    }

    /// Whether this progress completes the objective.
    pub fn is_done(&self, progress: u32) -> bool {
        if self.is_checklist() { progress.count_ones() >= self.count.min(32) } else { progress >= self.max_value() }
    }

    /// The progress of the objective done.
    pub fn full(&self) -> u32 {
        match self.count {
            _ if !self.is_checklist() => self.max_value(),
            32.. => u32::MAX,
            count => (1 << count) - 1,
        }
    }
}

/// A `Quest2` row, with its objectives.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestEntry {
    pub id: u16,
    /// [`quest_flags`].
    pub flags: u32,
    pub con_level: u32,
    /// 0 Exile, 1 Dominion, anything else both (`questPlayerFactionEnum`).
    pub faction: u32,
    pub prerequisite_level: u32,
    /// Bit 1: one of the prerequisite quests is enough.
    pub prerequisite_flags: u32,
    pub prerequisite_quests: Vec<u16>,
    pub prerequisite_race: u32,
    pub prerequisite_class: u32,
    /// A `Prerequisite` row.
    pub prerequisite_id: u32,
    pub reward_xp_override: u32,
    pub reward_cash_override: u32,
    /// Items given with the quest and taken back at its end: (item, count).
    pub pushed_items: Vec<(u32, u32)>,
    pub objectives: Vec<ObjectiveEntry>,
    pub difficulty: u32,
    pub max_time_ms: u32,
    pub share: u32,
    /// [`repeat_period`].
    pub repeat_period: u32,
}

impl QuestEntry {
    pub fn is_auto_complete(&self) -> bool {
        self.flags & quest_flags::AUTO_COMPLETE != 0
    }

    pub fn is_communicator_received(&self) -> bool {
        self.flags & quest_flags::COMMUNICATOR_RECEIVED != 0
    }

    pub fn is_contract(&self) -> bool {
        self.flags & quest_flags::CONTRACT != 0
    }
}

/// A `Quest2Reward` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RewardEntry {
    pub id: u32,
    /// [`reward_type`].
    pub kind: u32,
    pub object_id: u32,
    pub amount: u32,
    /// 0: always given; otherwise one to choose.
    pub flags: u32,
}

/// A `CommunicatorMessages` row that delivers a quest, and the conditions of its call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommunicatorEntry {
    pub id: u16,
    pub quest: u16,
    pub world_id: u32,
    pub min_level: u32,
    pub max_level: u32,
    /// The states other quests must be in: (quest, `QuestState`), quest 0 for none.
    pub quest_states: [(u16, u8); 3],
    pub faction_id: u32,
    pub class_id: u32,
    pub race_id: u32,
    pub prerequisite_id: u32,
}

/// A `Prerequisite` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrerequisiteEntry {
    /// 0: every check; 1: one of them (`EvaluationMode`).
    pub mode: u32,
    /// (`PrerequisiteType`, `PrerequisiteComparison`, object id, value).
    pub checks: [(u32, u32, u32, u32); 3],
}

/// The quest tables.
#[derive(Debug, Clone, Default)]
pub struct QuestData {
    pub entries: HashMap<u16, QuestEntry>,
    /// `Quest2Difficulty` as (xpMultiplier, cashRewardMultiplier) by id.
    pub difficulties: HashMap<u32, (f32, f32)>,
    pub rewards: HashMap<u16, Vec<RewardEntry>>,
    /// The creatures that give a quest (`Creature2.questIdGiven00` to `24`), by quest.
    pub givers: HashMap<u16, Vec<u32>>,
    /// The creatures a quest is handed in to (`questIdReceive00` to `24`), by quest.
    pub receivers: HashMap<u16, Vec<u32>>,
    /// The calls that deliver a quest.
    pub communicator: Vec<CommunicatorEntry>,
    pub prerequisites: HashMap<u32, PrerequisiteEntry>,
    /// The target groups a creature belongs to, directly or through groups of groups.
    pub creature_groups: HashMap<u32, Vec<u32>>,
    /// The virtual items of collect objectives a creature leaves, from the objectives' target groups.
    pub virtual_drops: HashMap<u32, Vec<u32>>,
    /// The quest an item starts (`Item2.quest2IdActivation`), by item.
    pub item_quests: HashMap<u32, u16>,
    /// `GameFormula` 655: the most quests under way (40 when the row is missing, as the client).
    pub max_active: u32,
    /// `GameFormula` 530: the exponent of the level in the credits a quest gives.
    pub cash_exponent: f32,
}

impl QuestData {
    pub fn load(tbl_dir: &Path) -> Result<Self, DataError> {
        let open = |name: &str| GameTable::open(&tbl_dir.join(format!("{name}.tbl")));
        let mut data = Self { max_active: 40, ..Default::default() };

        let table = open("QuestObjective")?;
        let column = |name: &str| table.column::<u32>(name);
        let (kind, flags, value, count) = (column("type")?, column("flags")?, column("data")?, column("count")?);
        let pane = column("targetGroupIdRewardPane")?;
        let objectives: HashMap<u32, ObjectiveEntry> = table
            .rows()
            .map(|row| {
                let entry = ObjectiveEntry {
                    id: row.id(),
                    kind: row.get(kind),
                    flags: row.get(flags),
                    data: row.get(value),
                    count: row.get(count),
                    reward_pane: row.get(pane),
                };
                (row.id(), entry)
            })
            .collect();

        let table = open("Quest2")?;
        let column = |name: &str| table.column::<u32>(name);
        let (flags, con_level, faction) = (column("flags")?, column("conLevel")?, column("questPlayerFactionEnum")?);
        let (preq_level, preq_flags) = (column("preq_level")?, column("preq_flags")?);
        let preq_quests = ["preq_quest0", "preq_quest01", "preq_quest02"].map(column);
        let (preq_race, preq_class, prerequisite) =
            (column("preq_race")?, column("preq_class")?, column("prerequisiteId")?);
        let (xp_override, cash_override) = (column("reward_xpOverride")?, column("reward_cashOverride")?);
        let suffixes = ["0", "01", "02", "03", "04", "05"];
        let pushed_ids = suffixes.map(|s| column(&format!("pushed_itemId{s}")));
        let pushed_counts = suffixes.map(|s| column(&format!("pushed_itemCount{s}")));
        let objective_ids = suffixes.map(|s| column(&format!("objective{s}")));
        let (difficulty, max_time) = (column("quest2DifficultyId")?, column("maxTimeAllowedMS")?);
        let (share, repeat) = (column("questShareEnum")?, column("questRepeatPeriodEnum")?);
        let preq_quests = preq_quests.into_iter().collect::<Result<Vec<_>, _>>()?;
        let pushed_ids = pushed_ids.into_iter().collect::<Result<Vec<_>, _>>()?;
        let pushed_counts = pushed_counts.into_iter().collect::<Result<Vec<_>, _>>()?;
        let objective_ids = objective_ids.into_iter().collect::<Result<Vec<_>, _>>()?;
        for row in table.rows() {
            // Quest ids travel on 15 bits.
            let Ok(id) = u16::try_from(row.id()) else { continue };
            if id > 0x7FFF {
                continue;
            }
            let entry = QuestEntry {
                id,
                flags: row.get(flags),
                con_level: row.get(con_level),
                faction: row.get(faction),
                prerequisite_level: row.get(preq_level),
                prerequisite_flags: row.get(preq_flags),
                prerequisite_quests: preq_quests
                    .iter()
                    .map(|&c| row.get(c))
                    .filter(|&q| q != 0)
                    .filter_map(|q| u16::try_from(q).ok())
                    .collect(),
                prerequisite_race: row.get(preq_race),
                prerequisite_class: row.get(preq_class),
                prerequisite_id: row.get(prerequisite),
                reward_xp_override: row.get(xp_override),
                reward_cash_override: row.get(cash_override),
                pushed_items: pushed_ids
                    .iter()
                    .zip(&pushed_counts)
                    .map(|(&i, &c)| (row.get(i), row.get(c)))
                    .filter(|&(item, _)| item != 0)
                    .collect(),
                // `QuestInfo.InitialiseObjectives` (an objective missing from its table: NexusForever throws).
                objectives: objective_ids
                    .iter()
                    .map(|&c| row.get(c))
                    .filter(|&o| o != 0)
                    .filter_map(|o| objectives.get(&o).copied())
                    .collect(),
                difficulty: row.get(difficulty),
                max_time_ms: row.get(max_time),
                share: row.get(share),
                repeat_period: row.get(repeat),
            };
            data.entries.insert(id, entry);
        }

        let table = open("Quest2Difficulty")?;
        let (xp, cash) = (table.column::<f32>("xpMultiplier")?, table.column::<f32>("cashRewardMultiplier")?);
        data.difficulties = table.rows().map(|row| (row.id(), (row.get(xp), row.get(cash)))).collect();

        let table = open("Quest2Reward")?;
        let column = |name: &str| table.column::<u32>(name);
        let (quest, kind, object, amount, flags) = (
            column("quest2Id")?,
            column("quest2RewardTypeId")?,
            column("objectId")?,
            column("objectAmount")?,
            column("flags")?,
        );
        for row in table.rows() {
            let Ok(quest) = u16::try_from(row.get(quest)) else { continue };
            let reward = RewardEntry {
                id: row.id(),
                kind: row.get(kind),
                object_id: row.get(object),
                amount: row.get(amount),
                flags: row.get(flags),
            };
            data.rewards.entry(quest).or_default().push(reward);
        }

        let table = open("Creature2")?;
        let given =
            (0..25).map(|i| table.column::<u32>(&format!("questIdGiven{i:02}"))).collect::<Result<Vec<_>, _>>()?;
        let received =
            (0..25).map(|i| table.column::<u32>(&format!("questIdReceive{i:02}"))).collect::<Result<Vec<_>, _>>()?;
        for row in table.rows() {
            for (columns, map) in [(&given, &mut data.givers), (&received, &mut data.receivers)] {
                for &column in columns {
                    if let Ok(quest) = u16::try_from(row.get(column))
                        && quest != 0
                    {
                        map.entry(quest).or_default().push(row.id());
                    }
                }
            }
        }

        let table = open("CommunicatorMessages")?;
        let column = |name: &str| table.column::<u32>(name);
        let (world, min_level, max_level) = (column("worldId")?, column("minLevel")?, column("maxLevel")?);
        let quests = ["quest00", "quest01", "quest02"].map(column);
        let states = ["state00", "state01", "state02"].map(column);
        let (faction, class, race) = (column("factionId")?, column("classId")?, column("raceId")?);
        let (delivered, prerequisite) = (column("questIdDelivered")?, column("prerequisiteId")?);
        let quests = quests.into_iter().collect::<Result<Vec<_>, _>>()?;
        let states = states.into_iter().collect::<Result<Vec<_>, _>>()?;
        for row in table.rows() {
            let (Ok(id), Ok(quest)) = (u16::try_from(row.id()), u16::try_from(row.get(delivered))) else { continue };
            if quest == 0 {
                continue;
            }
            let mut quest_states = [(0, 0); 3];
            for (i, state) in quest_states.iter_mut().enumerate() {
                *state = (u16::try_from(row.get(quests[i])).unwrap_or(0), row.get(states[i]) as u8);
            }
            data.communicator.push(CommunicatorEntry {
                id,
                quest,
                world_id: row.get(world),
                min_level: row.get(min_level),
                max_level: row.get(max_level),
                quest_states,
                faction_id: row.get(faction),
                class_id: row.get(class),
                race_id: row.get(race),
                prerequisite_id: row.get(prerequisite),
            });
        }
        data.communicator.sort_by_key(|c| c.id);

        let table = open("Prerequisite")?;
        let column = |name: &str| table.column::<u32>(name);
        let mode = column("flags")?;
        let types = ["prerequisiteTypeId0", "prerequisiteTypeId1", "prerequisiteTypeId2"].map(column);
        let comparisons =
            ["prerequisiteComparisonId0", "prerequisiteComparisonId1", "prerequisiteComparisonId2"].map(column);
        let objects = ["objectId0", "objectId1", "objectId2"].map(column);
        let values = ["value0", "value1", "value2"].map(column);
        let types = types.into_iter().collect::<Result<Vec<_>, _>>()?;
        let comparisons = comparisons.into_iter().collect::<Result<Vec<_>, _>>()?;
        let objects = objects.into_iter().collect::<Result<Vec<_>, _>>()?;
        let values = values.into_iter().collect::<Result<Vec<_>, _>>()?;
        for row in table.rows() {
            let mut checks = [(0, 0, 0, 0); 3];
            for (i, check) in checks.iter_mut().enumerate() {
                *check = (row.get(types[i]), row.get(comparisons[i]), row.get(objects[i]), row.get(values[i]));
            }
            data.prerequisites.insert(row.id(), PrerequisiteEntry { mode: row.get(mode), checks });
        }

        // Target groups: the creatures of each, groups of groups followed (`AssetManager.AddToTargets`).
        let table = open("TargetGroup")?;
        let kind = table.column::<u32>("type")?;
        let entries = (0..7).map(|i| table.column::<u32>(&format!("data{i}"))).collect::<Result<Vec<_>, _>>()?;
        let groups: HashMap<u32, (u32, Vec<u32>)> = table
            .rows()
            .map(|row| (row.id(), (row.get(kind), entries.iter().map(|&c| row.get(c)).filter(|&d| d != 0).collect())))
            .collect();
        let mut members: HashMap<u32, HashSet<u32>> = HashMap::new();
        for &id in groups.keys() {
            let creatures = group_creatures(&groups, id);
            for &creature in &creatures {
                data.creature_groups.entry(creature).or_default().push(id);
            }
            members.insert(id, creatures);
        }
        for groups in data.creature_groups.values_mut() {
            groups.sort_unstable();
        }
        for entry in data.entries.values() {
            for objective in &entry.objectives {
                if objective.kind != objective_type::VIRTUAL_COLLECT || objective.reward_pane == 0 {
                    continue;
                }
                for &creature in members.get(&objective.reward_pane).into_iter().flatten() {
                    let drops = data.virtual_drops.entry(creature).or_default();
                    if !drops.contains(&objective.data) {
                        drops.push(objective.data);
                    }
                }
            }
        }

        let table = open("Item2")?;
        let activation = table.column::<u32>("quest2IdActivation")?;
        data.item_quests = table
            .rows()
            .filter_map(|row| Some((row.id(), u16::try_from(row.get(activation)).ok().filter(|&q| q != 0)?)))
            .collect();

        let table = open("GameFormula")?;
        let (int0, float0) = (table.column::<u32>("dataint0")?, table.column::<f32>("datafloat0")?);
        for row in table.rows() {
            match row.id() {
                655 => data.max_active = row.get(int0),
                530 => data.cash_exponent = row.get(float0),
                _ => {}
            }
        }
        Ok(data)
    }

    /// `QuestInfo.GetRewardExperience`.
    pub fn reward_xp(&self, entry: &QuestEntry, base_quest_xp: &HashMap<u32, u32>) -> u32 {
        if entry.reward_xp_override != 0 {
            return entry.reward_xp_override;
        }
        let multiplier = self.difficulties.get(&entry.difficulty).map_or(0.0, |d| d.0);
        let base = base_quest_xp.get(&entry.con_level).copied().unwrap_or(0);
        (multiplier * base as f32) as u32
    }

    /// `QuestInfo.GetRewardMoney`: credits.
    pub fn reward_money(&self, entry: &QuestEntry) -> u32 {
        if entry.reward_cash_override != 0 {
            return entry.reward_cash_override;
        }
        let multiplier = self.difficulties.get(&entry.difficulty).map_or(0.0, |d| d.1);
        ((entry.con_level as f32).powf(self.cash_exponent) * multiplier) as u32
    }

    /// Whether a creature counts for a target group.
    pub fn in_group(&self, creature: u32, group: u32) -> bool {
        self.creature_groups.get(&creature).is_some_and(|groups| groups.binary_search(&group).is_ok())
    }
}

/// The creatures of a target group, through its groups of groups (at most 8 deep, against loops).
fn group_creatures(groups: &HashMap<u32, (u32, Vec<u32>)>, id: u32) -> HashSet<u32> {
    fn walk(groups: &HashMap<u32, (u32, Vec<u32>)>, id: u32, depth: u32, out: &mut HashSet<u32>) {
        let Some((kind, entries)) = groups.get(&id) else { return };
        match *kind {
            target_group_type::CREATURE_ID_GROUP => out.extend(entries.iter().copied()),
            target_group_type::OTHER_TARGET_GROUP | target_group_type::OTHER_TARGET_GROUP_CREATURES if depth < 8 => {
                for &child in entries {
                    walk(groups, child, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = HashSet::new();
    walk(groups, id, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_of_groups_are_followed() {
        let groups = HashMap::from([
            (1, (target_group_type::CREATURE_ID_GROUP, vec![100, 101])),
            (2, (target_group_type::CREATURE_ID_GROUP, vec![102])),
            (3, (target_group_type::OTHER_TARGET_GROUP, vec![1, 2, 3])),
            (4, (3, vec![100])),
        ]);
        assert_eq!(group_creatures(&groups, 3), HashSet::from([100, 101, 102]), "a loop is cut");
        assert!(group_creatures(&groups, 4).is_empty(), "factions are not creatures");
    }

    #[test]
    fn kill_objectives_of_many_count_in_thousandths() {
        let kill = ObjectiveEntry { kind: objective_type::KILL_CREATURE, count: 8, ..Default::default() };
        assert_eq!(kill.max_value(), 1000);
        assert_eq!(ObjectiveEntry { count: 1, ..kill }.max_value(), 1);
        assert_eq!(ObjectiveEntry { flags: objective_flags::UNKNOWN_0200, ..kill }.max_value(), 8);
        assert_eq!(ObjectiveEntry { kind: objective_type::TALK_TO, ..kill }.max_value(), 8);
    }

    #[test]
    fn rewards_follow_the_formulas() {
        let data =
            QuestData { difficulties: HashMap::from([(1, (1.5, 2.0))]), cash_exponent: 2.0, ..Default::default() };
        let entry = QuestEntry { con_level: 10, difficulty: 1, ..Default::default() };
        assert_eq!(data.reward_xp(&entry, &HashMap::from([(10, 400)])), 600);
        assert_eq!(data.reward_money(&entry), 200);
        let fixed = QuestEntry { reward_xp_override: 7, reward_cash_override: 9, ..entry };
        assert_eq!((data.reward_xp(&fixed, &HashMap::new()), data.reward_money(&fixed)), (7, 9));
        let unknown = QuestEntry { difficulty: 5, con_level: 0, ..Default::default() };
        assert_eq!((data.reward_xp(&unknown, &HashMap::new()), data.reward_money(&unknown)), (0, 0));
    }
}
