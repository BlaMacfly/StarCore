//! What creatures leave when they die (NexusForever's `LootManager`, `LootInstance` and loot generators), and what
//! players take of it.
//!
//! When a creature dies, each player on its threat list that it sees gets loot of their own (NexusForever's
//! `IndependentLootDistributor`): the client is told what there is (`ServerLootNotify`), the player takes it piece by
//! piece (`ClientLootItem`) or all at once (`ClientLootVacuum`), and the loot goes when everything was taken or ten
//! minutes after the death (`ServerLootRemove`).
//!
//! What there is comes from the loot groups of the world database the creature is linked to (`entity_loot`), drawn as
//! NexusForever draws them: a group linked to the creature is always drawn; within it, each item and group has its
//! chance, the group's maximum count keeps the likeliest of those drawn and its minimum count adds the likeliest of
//! those that were not; a group may be for one class only.
//!
//! Deliberate differences:
//! - NexusForever draws an item or group when the roll is *above* its chance (`Probability <= roll`), so that a 100%
//!   item never drops; StarCore draws it when the roll is below. An item's count is drawn from its minimum to its
//!   maximum included (NexusForever leaves the maximum out).
//! - The world database has no loot (its tables are empty), so NexusForever's creatures leave nothing. A creature
//!   linked to no loot group leaves StarCore's own loot ([`Drops`]): credits by its level and rank, and from time to
//!   time a piece of equipment of its level, average or good.
//! - Loot that cannot be delivered yet (account currencies) is not offered; NexusForever offers it.
//! - The world database names no creature that leaves the virtual items of quests. A creature of the target group an
//!   objective collecting a virtual item shows (`targetGroupIdRewardPane`) leaves one to each looter whose quests still
//!   want it ([`crate::quest`]).
//! - NexusForever tells a looter about a creature that left them nothing (an empty `ServerLootNotify`); StarCore does
//!   not. A looter's loot goes when they leave the game.

use crate::game_data::{CreatureRank, GameData};
use crate::player::packet;
use crate::players::{State, shared};
use crate::prices;
use starcore_database::{LootGroup, LootItem as LootItemRow};
use starcore_protocol::messages::loot::{LootItem, ServerLootGrant, ServerLootNotify, ServerLootRemove, loot_type};
use starcore_protocol::messages::vendor::currency;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long loot waits to be taken (`LootInstance.expiryTimer`).
pub const LOOT_LIFETIME: Duration = Duration::from_secs(600);
/// `LootConditionType.IsClass`, the only condition NexusForever checks (others are never met).
const CONDITION_IS_CLASS: u8 = 1;
/// Groups within groups deeper than this are not drawn: they can only be a loop in the data.
const MAX_DEPTH: usize = 16;
/// The highest level equipment drops for.
const MAX_LEVEL: usize = 50;
/// `ItemQuality.Average` and `Good`: the equipment creatures drop.
const QUALITY_AVERAGE: u32 = 2;
const QUALITY_GOOD: u32 = 3;
/// `ItemFlags` of equipment that does not drop: destroyed on logout or zoning, deprecated, player versus player.
const FLAGS_NOT_DROPPED: u32 = 0x40 | 0x80 | 0x4000 | 0x8000;
/// A creature of standard rank leaves a tenth of what its level's equipment is worth, in credits.
const CREDITS_SHARE: f32 = 0.1;
/// …and a piece of equipment once in ten kills.
const EQUIPMENT_CHANCE: f32 = 0.1;
/// Equipment drops for the creature's level and the levels below.
const EQUIPMENT_LEVELS: u32 = 4;

/// Loot to give: a [`loot_type`], what (an item, a currency) and how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loot {
    pub kind: u32,
    pub static_id: u32,
    pub count: u32,
}

/// A piece of loot waiting to be taken (`LootInstanceItem`), with its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drop {
    pub id: u32,
    pub loot: Loot,
}

impl Drop {
    /// `LootInstanceItem.Build`, not delivered.
    fn network(&self) -> LootItem {
        LootItem {
            loot_unit_id: self.id,
            loot_type: self.loot.kind,
            static_id: self.loot.static_id,
            amount: self.loot.count,
            can_loot: true,
            ..Default::default()
        }
    }
}

// ---------------------------------------------------------------------------------------------- the world database

/// A group's items and groups (`ILootGenerator`): its groups first, then its items, as NexusForever lists them.
#[derive(Debug, Clone, Copy)]
enum Generator {
    Group(u64),
    Item(LootItemRow),
}

#[derive(Debug, Clone)]
struct Group {
    row: LootGroup,
    generators: Vec<(Generator, f32)>,
}

/// The loot tables of the world database (`LootGroupManager`).
#[derive(Debug, Clone, Default)]
pub struct LootTables {
    groups: HashMap<u64, Group>,
    /// `entity_loot`: the groups each creature (`Creature2` id) is linked to.
    creatures: HashMap<u32, Vec<u64>>,
}

impl LootTables {
    pub fn new(tables: starcore_database::LootTables) -> Self {
        let mut groups: HashMap<u64, Group> =
            tables.groups.iter().map(|&row| (row.id, Group { row, generators: Vec::new() })).collect();
        for row in &tables.groups {
            if let Some(parent) = row.parent_id.and_then(|parent| groups.get_mut(&parent)) {
                parent.generators.push((Generator::Group(row.id), row.probability));
            }
        }
        for &item in &tables.items {
            if let Some(group) = groups.get_mut(&item.group_id) {
                group.generators.push((Generator::Item(item), item.probability));
            }
        }
        let mut creatures: HashMap<u32, Vec<u64>> = HashMap::new();
        for &(creature, group) in &tables.creatures {
            creatures.entry(creature).or_default().push(group);
        }
        Self { groups, creatures }
    }

    /// Whether the world database gives this creature loot.
    pub fn has(&self, creature_id: u32) -> bool {
        self.creatures.contains_key(&creature_id)
    }

    /// `LootManager.GenerateLoot` for one looter of this class: the creature's groups, each drawn.
    pub fn draw(&self, creature_id: u32, class: u8, rng: &mut crate::damage::Rng) -> Vec<Loot> {
        let mut loot = Vec::new();
        for &group in self.creatures.get(&creature_id).into_iter().flatten() {
            self.draw_group(group, class, rng, 0, &mut loot);
        }
        loot
    }

    /// `LootGroup.GenerateLoot`.
    fn draw_group(&self, id: u64, class: u8, rng: &mut crate::damage::Rng, depth: usize, loot: &mut Vec<Loot>) {
        let Some(group) = self.groups.get(&id) else { return };
        if depth > MAX_DEPTH {
            tracing::warn!(group = id, "loot groups nested too deep (a loop?): not drawn");
            return;
        }
        let row = group.row;
        let meets = match row.condition_type {
            0 => true,
            CONDITION_IS_CLASS => row.condition == u32::from(class),
            _ => false,
        };
        if !meets {
            return;
        }
        // `CanGenerateLoot`, then the maximum and minimum counts; `OrderBy` keeps the order of equal chances.
        let generators = &group.generators;
        let mut drawn: Vec<usize> =
            (0..generators.len()).filter(|&i| rng.unit() * 100.0 < f64::from(generators[i].1)).collect();
        let max = row.max_count as usize;
        if max != 0 && drawn.len() > max {
            let mut by_chance = drawn.clone();
            by_chance.sort_by(|&a, &b| generators[a].1.total_cmp(&generators[b].1));
            let dropped: Vec<usize> = by_chance.into_iter().take(drawn.len() - max).collect();
            drawn.retain(|i| !dropped.contains(i));
        }
        let min = row.min_count as usize;
        if min != 0 && drawn.len() < min {
            let mut others: Vec<usize> = (0..generators.len()).filter(|i| !drawn.contains(i)).collect();
            others.sort_by(|&a, &b| generators[b].1.total_cmp(&generators[a].1));
            let wanted = min - drawn.len();
            drawn.extend(others.into_iter().take(wanted));
        }
        for i in drawn {
            match generators[i].0 {
                Generator::Group(child) => self.draw_group(child, class, rng, depth + 1, loot),
                Generator::Item(item) => {
                    let (low, high) = (item.min_count, item.max_count.max(item.min_count));
                    let count = if high > low { rng.range(low, high + 1) } else { low };
                    if count > 0 {
                        loot.push(Loot { kind: u32::from(item.item_type), static_id: item.static_id, count });
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------- StarCore's own loot

/// The equipment creatures drop when the world database gives them no loot, and what it is worth: items that can
/// be equipped, have a name and stats, need no class, race, faction, quest or prerequisite, do not stack, are of
/// average or good quality and need a level from 1 to 50.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drops {
    /// By required level, then quality (average, good).
    items: Vec<[Vec<u32>; 2]>,
    /// By level: the median of what vendors pay for that level's equipment, in credits (from the nearest level with
    /// equipment where a level has none).
    values: Vec<u64>,
}

impl Drops {
    /// From the items whose row sets no requirement (see [`crate::game_data::GameData::load`]).
    pub fn new(game: &GameData, candidates: &[u32]) -> Self {
        let mut items: Vec<[Vec<u32>; 2]> = vec![Default::default(); MAX_LEVEL + 1];
        let mut prices: Vec<Vec<u64>> = vec![Vec::new(); MAX_LEVEL + 1];
        for &id in candidates {
            let Some(item) = game.items.get(&id) else { continue };
            let level = item.required_level as usize;
            let quality = match item.quality {
                QUALITY_AVERAGE => 0,
                QUALITY_GOOD => 1,
                _ => continue,
            };
            if !(1..=MAX_LEVEL).contains(&level)
                || item.max_stack_count > 1
                || item.item_budget_id == 0
                || item.flags & FLAGS_NOT_DROPPED != 0
                || !game.is_equippable(id)
            {
                continue;
            }
            items[level][quality].push(id);
            if let Some([(currency::CREDITS, price), _]) = prices::sell_price(game, id) {
                prices[level].push(u64::from(price));
            }
        }
        for level in &mut items {
            level.iter_mut().for_each(|ids| ids.sort_unstable());
        }
        let medians: Vec<Option<u64>> = prices
            .iter_mut()
            .map(|prices| {
                prices.sort_unstable();
                prices.get(prices.len() / 2).copied()
            })
            .collect();
        let values = (0..=MAX_LEVEL)
            .map(|level| {
                // The nearest level with equipment, the lower first.
                (0..=MAX_LEVEL)
                    .flat_map(|distance| [level.checked_sub(distance), Some(level + distance)])
                    .flatten()
                    .find_map(|l| medians.get(l).copied().flatten())
                    .unwrap_or(0)
            })
            .collect();
        Self { items, values }
    }

    /// What a creature of this level and rank leaves one looter.
    pub fn draw(&self, level: u32, rank: CreatureRank, rng: &mut crate::damage::Rng) -> Vec<Loot> {
        let level = (level as usize).clamp(1, MAX_LEVEL);
        let factor = 2f32.powi(rank.rank.clamp(-3, 2)) * rank.group.max(1) as f32;
        let mut loot = Vec::new();
        let value = self.values.get(level).copied().unwrap_or(0) as f32;
        let credits = (value * CREDITS_SHARE * factor * (0.75 + 0.5 * rng.unit() as f32)) as u32;
        if value > 0.0 {
            loot.push(Loot { kind: loot_type::CASH, static_id: u32::from(currency::CREDITS), count: credits.max(1) });
        }
        if rng.unit() < f64::from((EQUIPMENT_CHANCE * factor).min(1.0))
            && let Some(item) = self.equipment(level, rng)
        {
            loot.push(Loot { kind: loot_type::STATIC_ITEM, static_id: item, count: 1 });
        }
        loot
    }

    /// A piece of equipment of the level or of the few below: good once in three, average otherwise (or the other
    /// quality, where there is none).
    fn equipment(&self, level: usize, rng: &mut crate::damage::Rng) -> Option<u32> {
        let lowest = level.saturating_sub(EQUIPMENT_LEVELS as usize).max(1);
        // No equipment at all (game data without items): nothing to draw from.
        let levels = self.items.get(lowest..=level).unwrap_or_default();
        let pool = |quality: usize| -> Vec<u32> {
            levels.iter().flat_map(|qualities| qualities[quality].iter().copied()).collect()
        };
        let preferred = if rng.range(0, 3) == 0 { 1 } else { 0 };
        let pool = Some(pool(preferred)).filter(|p| !p.is_empty()).unwrap_or_else(|| pool(1 - preferred));
        (!pool.is_empty()).then(|| pool[rng.range(0, pool.len() as u32) as usize])
    }

    /// How many pieces of equipment drop at a level (for tests and the data checks).
    pub fn count(&self, level: usize) -> usize {
        self.items.get(level).map_or(0, |qualities| qualities.iter().map(Vec::len).sum())
    }

    /// The credits value of a level's equipment (for tests and the data checks).
    pub fn value(&self, level: usize) -> u64 {
        self.values.get(level).copied().unwrap_or(0)
    }
}

// ---------------------------------------------------------------------------------------------- loot waiting

/// The loot of one creature for one looter (`LootInstance`).
#[derive(Debug, Clone)]
pub(crate) struct Instance {
    owner: u32,
    looter: u32,
    drops: Vec<Drop>,
    expires: Instant,
}

/// The loot waiting to be taken (`LootManager`).
#[derive(Debug, Default)]
pub(crate) struct Instances {
    /// `LootInstanceIdProvider`: ids of loot, shared by every creature.
    last_id: u32,
    list: Vec<Instance>,
    tables: std::sync::Arc<LootTables>,
}

/// What taking a piece of loot sends, around delivering it: the grant before, the removal of the loot after (when
/// nothing is left of it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Taken {
    pub loot: Option<Loot>,
    pub before: Vec<Vec<u8>>,
    pub after: Vec<Vec<u8>>,
}

impl Instances {
    pub(crate) fn set_tables(&mut self, tables: LootTables) {
        self.tables = std::sync::Arc::new(tables);
    }
}

impl State {
    /// `IndependentLootDistributor.Distribute`: each looter gets loot of their own, and is told.
    pub(crate) fn drop_loot(&mut self, game: &GameData, creature: u32, looters: &[u32]) {
        let spawn = self.worlds.values().find_map(|world| world.spawn(creature));
        let Some(creature_id) = spawn.and_then(|s| s.creature_id()) else { return };
        let level = self.stat(creature, crate::player::stat::LEVEL).unwrap_or(1);
        let rank = self.creature_rank(game, creature);
        let tables = std::sync::Arc::clone(&self.loot.tables);
        for &looter in looters {
            let Some(class) = self.players.get(&looter).and_then(|p| match &p.entity.model {
                starcore_protocol::messages::entity::EntityModel::Player(model) => Some(model.class),
                _ => None,
            }) else {
                continue;
            };
            let mut loot = if tables.has(creature_id) {
                tables.draw(creature_id, class, &mut self.rng)
            } else {
                game.drops.draw(level, rank, &mut self.rng)
            };
            let wanted = self.players.get(&looter).map(|p| p.virtual_wanted.as_slice()).unwrap_or_default();
            let quest_items =
                game.quests.virtual_drops.get(&creature_id).into_iter().flatten().filter(|v| wanted.contains(v));
            loot.extend(quest_items.map(|&item| Loot { kind: loot_type::VIRTUAL_ITEM, static_id: item, count: 1 }));
            let drops: Vec<Drop> = loot
                .into_iter()
                .filter(|loot| deliverable(game, loot))
                .map(|loot| {
                    self.loot.last_id = self.loot.last_id.wrapping_add(1).max(1);
                    Drop { id: self.loot.last_id, loot }
                })
                .collect();
            if drops.is_empty() {
                continue;
            }
            let notify = ServerLootNotify {
                owner_unit_id: creature,
                parent_unit_id: 0,
                explosion: false,
                loot_items: drops.iter().map(Drop::network).collect(),
            };
            if let Some(player) = self.players.get_mut(&looter) {
                player.send(&shared(packet(&notify)));
            }
            let expires = Instant::now() + LOOT_LIFETIME;
            self.loot.list.push(Instance { owner: creature, looter, drops, expires });
        }
    }

    /// `LootManager.TakeLoot`: a piece of the player's loot of a creature, if `fits` says the player can take it.
    pub(crate) fn take_loot(&mut self, guid: u32, owner: u32, id: u32, fits: impl Fn(&Loot) -> bool) -> Taken {
        let at = self.loot.list.iter().position(|i| i.looter == guid && i.owner == owner);
        let Some(at) = at else { return Taken::default() };
        let Some(index) = self.loot.list[at].drops.iter().position(|d| d.id == id) else { return Taken::default() };
        let drop = self.loot.list[at].drops[index];
        if !fits(&drop.loot) {
            return Taken::default();
        }
        let mut taken = Taken { loot: Some(drop.loot), ..Default::default() };
        taken.before.push(packet(&ServerLootGrant {
            owner_unit_id: owner,
            looter_unit_id: guid,
            loot_item: drop.network(),
        }));
        let instance = &mut self.loot.list[at];
        instance.drops.remove(index);
        if instance.drops.is_empty() {
            self.loot.list.remove(at);
            taken.after.push(packet(&ServerLootRemove { owner_unit_id: owner }));
        }
        taken
    }

    /// The pieces of loot the player could take with `ClientLootVacuum`: those of the creatures it sees, by creature
    /// then in order.
    pub(crate) fn vacuum_loot(&self, guid: u32) -> Vec<(u32, u32)> {
        let Some(player) = self.players.get(&guid) else { return Vec::new() };
        self.loot
            .list
            .iter()
            .filter(|i| i.looter == guid && player.seen_entities.contains(&i.owner))
            .flat_map(|i| i.drops.iter().map(|d| (i.owner, d.id)))
            .collect()
    }

    /// Loot left too long goes, and its looter is told.
    pub(crate) fn expire_loot(&mut self, now: Instant) {
        let (expired, kept): (Vec<Instance>, Vec<Instance>) =
            std::mem::take(&mut self.loot.list).into_iter().partition(|i| i.expires <= now);
        self.loot.list = kept;
        for instance in expired {
            if let Some(player) = self.players.get_mut(&instance.looter) {
                player.send(&shared(packet(&ServerLootRemove { owner_unit_id: instance.owner })));
            }
        }
    }

    /// A looter leaving the game leaves its loot.
    pub(crate) fn forget_loot(&mut self, guid: u32) {
        self.loot.list.retain(|i| i.looter != guid);
    }
}

impl crate::players::Players {
    /// The loot tables of the world database (none: every creature leaves StarCore's own loot).
    pub fn set_loot_tables(&self, tables: LootTables) {
        self.state().loot.set_tables(tables);
    }

    /// `ClientLootItem`: a piece of the player's loot of a creature, if `fits` says the player can take it.
    pub fn take_loot(&self, guid: u32, owner: u32, id: u32, fits: impl Fn(&Loot) -> bool) -> Taken {
        self.state().take_loot(guid, owner, id, fits)
    }

    /// `ClientLootVacuum`: the pieces of loot the player may take, as (creature, loot id).
    pub fn vacuum_loot(&self, guid: u32) -> Vec<(u32, u32)> {
        self.state().vacuum_loot(guid)
    }
}

/// Whether StarCore can give this loot: credits and the other currencies the game has, and items it knows.
fn deliverable(game: &GameData, loot: &Loot) -> bool {
    match loot.kind {
        loot_type::CASH => game.currencies.contains_key(&loot.static_id),
        loot_type::STATIC_ITEM => game.items.contains_key(&loot.static_id),
        loot_type::VIRTUAL_ITEM => true,
        _ => {
            tracing::debug!(kind = loot.kind, id = loot.static_id, "loot that cannot be delivered yet left out");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::Rng;
    use crate::game_data::ItemEntry;

    fn group(id: u64, parent_id: Option<u64>, probability: f32, min_count: u32, max_count: u32) -> LootGroup {
        LootGroup { id, parent_id, probability, min_count, max_count, condition_type: 0, condition: 0 }
    }

    fn item(group_id: u64, static_id: u32, probability: f32, count: u32) -> LootItemRow {
        LootItemRow { group_id, item_type: 0, static_id, probability, min_count: count, max_count: count }
    }

    #[test]
    fn groups_of_the_world_database() {
        let tables = LootTables::new(starcore_database::LootTables {
            groups: vec![
                group(1, None, 0.0, 0, 0),
                // Drawn in group 1, one of its two items at most.
                group(2, Some(1), 100.0, 0, 1),
                // For warriors (class 1) only.
                LootGroup { condition_type: CONDITION_IS_CLASS, condition: 1, ..group(3, Some(1), 100.0, 0, 0) },
                // Never drawn, but its item comes as the minimum count of group 4 wants one.
                group(4, None, 0.0, 1, 0),
            ],
            items: vec![
                item(2, 10, 100.0, 1),
                item(2, 11, 90.0, 1),
                item(3, 12, 100.0, 2),
                item(4, 13, 0.0, 1),
                item(4, 14, 5.0, 3),
                LootItemRow { item_type: 2, min_count: 5, max_count: 9, ..item(1, 1, 100.0, 0) },
            ],
            creatures: vec![(100, 1), (200, 4)],
        });
        let mut rng = Rng::seeded(7);
        for _ in 0..50 {
            let warrior = tables.draw(100, 1, &mut rng);
            let kinds: Vec<(u32, u32)> = warrior.iter().map(|l| (l.kind, l.static_id)).collect();
            assert_eq!(kinds, [(0, 10), (0, 12), (2, 1)], "groups first; the likelier of group 2's items");
            assert_eq!(warrior[1].count, 2);
            assert!((5..=9).contains(&warrior[2].count), "from the minimum to the maximum included");
            let other: Vec<u32> = tables.draw(100, 2, &mut rng).iter().map(|l| l.static_id).collect();
            assert_eq!(other, [10, 1], "group 3 is for warriors");
            let min: Vec<u32> = tables.draw(200, 2, &mut rng).iter().map(|l| l.static_id).collect();
            assert_eq!(min, [14], "drawn, or added for the minimum count; never the item of 0%");
        }
        assert!(tables.has(100) && !tables.has(300));
        assert!(tables.draw(300, 1, &mut rng).is_empty());
    }

    #[test]
    fn loops_in_the_groups_end() {
        let tables = LootTables::new(starcore_database::LootTables {
            groups: vec![group(1, Some(2), 100.0, 0, 0), group(2, Some(1), 100.0, 0, 0)],
            items: vec![item(1, 10, 100.0, 1)],
            creatures: vec![(100, 1)],
        });
        assert_eq!(tables.draw(100, 1, &mut Rng::seeded(1)).len(), MAX_DEPTH / 2 + 1);
    }

    fn equipment(game: &mut GameData, id: u32, level: u32, quality: u32) {
        game.items.insert(
            id,
            ItemEntry {
                item2_type_id: 10,
                required_level: level,
                quality,
                item_budget_id: 1,
                max_stack_count: 1,
                sell_price: [(1, level * 100), (0, 0)],
                ..Default::default()
            },
        );
    }

    #[test]
    fn creatures_without_loot_drop_credits_and_equipment() {
        let mut game = GameData::default();
        game.item_slots.insert(10, 1);
        game.equipped_slot_flags.insert(1, 1);
        equipment(&mut game, 1, 3, QUALITY_AVERAGE);
        equipment(&mut game, 2, 5, QUALITY_GOOD);
        equipment(&mut game, 3, 5, QUALITY_AVERAGE);
        equipment(&mut game, 4, 9, 4);
        equipment(&mut game, 5, 0, QUALITY_AVERAGE);
        game.items.insert(6, ItemEntry { item_budget_id: 0, ..game.items[&3] });
        let drops = Drops::new(&game, &[1, 2, 3, 4, 5, 6]);
        assert_eq!((drops.count(3), drops.count(5), drops.count(9)), (1, 2, 0), "excellent, level 0, no stats: out");
        assert_eq!((drops.value(1), drops.value(3), drops.value(4), drops.value(5)), (300, 300, 300, 500));
        assert_eq!(drops.value(50), 500, "the nearest level with equipment");

        let mut rng = Rng::seeded(3);
        let standard = CreatureRank { rank: 0, group: 1 };
        let mut items = HashMap::new();
        for _ in 0..1000 {
            let loot = drops.draw(5, standard, &mut rng);
            assert_eq!((loot[0].kind, loot[0].static_id), (loot_type::CASH, 1));
            assert!((37..=62).contains(&loot[0].count), "a tenth of 500, give or take a quarter: {}", loot[0].count);
            for item in &loot[1..] {
                *items.entry(item.static_id).or_insert(0) += 1;
            }
        }
        let total: u32 = items.values().sum();
        assert!((60..=140).contains(&total), "one kill in ten: {total}");
        assert!(items[&2] < items[&1] + items[&3], "good once in three: {items:?}");
        // A prime (rank 2) creature for a group of five always drops equipment.
        let loot = drops.draw(3, CreatureRank { rank: 2, group: 5 }, &mut rng);
        assert_eq!(loot.len(), 2);
        assert_eq!(loot[1].static_id, 1, "level 3 has only one piece");
    }

    #[test]
    fn no_equipment_no_drop() {
        // Game data without items: a creature that would drop equipment leaves nothing.
        let drops = Drops::default();
        let loot = drops.draw(3, CreatureRank { rank: 2, group: 5 }, &mut Rng::seeded(1));
        assert!(loot.is_empty(), "{loot:?}");
    }
}
