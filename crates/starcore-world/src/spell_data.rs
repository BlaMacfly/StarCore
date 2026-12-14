//! The client tables spells and combat read (NexusForever's `GlobalSpellManager` caches, `SpellInfo` and
//! `FactionManager`): spells by tier, their effects and telegraphs, cooldowns, and how factions regard each other.

use starcore_data::{DataError, GameTable};
use std::collections::HashMap;
use std::path::Path;

/// The `SpellEffectType` values NexusForever has a handler for.
pub mod effect_type {
    pub const DAMAGE: u32 = 0x08;
    pub const UNIT_PROPERTY_MODIFIER: u32 = 0x0B;
    pub const RESURRECT: u32 = 0x10;
    pub const FLUFF: u32 = 0x11;
    pub const PROXY: u32 = 0x1A;
    pub const DISGUISE: u32 = 0x1F;
    pub const SUMMON_MOUNT: u32 = 0x24;
    pub const TELEPORT: u32 = 0x41;
    pub const TITLE_GRANT: u32 = 0x42;
    pub const FULL_SCREEN_EFFECT: u32 = 0x5F;
    pub const LEARN_DYE_COLOR: u32 = 0x6E;
    pub const UNLOCK_PET_FLAIR: u32 = 0x7B;
    pub const UNLOCK_MOUNT: u32 = 0x7D;
    pub const UNLOCK_VANITY_PET: u32 = 0x88;
    pub const SUMMON_VANITY_PET: u32 = 0x89;
    pub const RAPID_TRANSPORT: u32 = 0x8B;
}

/// The effect types NexusForever has a handler for, the only ones a spell keeps: it skips the others with a warning,
/// without an effect id or anything sent to the client.
const HANDLED_EFFECTS: [u32; 16] = [
    effect_type::DAMAGE,
    effect_type::UNIT_PROPERTY_MODIFIER,
    effect_type::RESURRECT,
    effect_type::FLUFF,
    effect_type::PROXY,
    effect_type::DISGUISE,
    effect_type::SUMMON_MOUNT,
    effect_type::TELEPORT,
    effect_type::TITLE_GRANT,
    effect_type::FULL_SCREEN_EFFECT,
    effect_type::LEARN_DYE_COLOR,
    effect_type::UNLOCK_PET_FLAIR,
    effect_type::UNLOCK_MOUNT,
    effect_type::UNLOCK_VANITY_PET,
    effect_type::SUMMON_VANITY_PET,
    effect_type::RAPID_TRANSPORT,
];

/// A `Spell4` row: one tier of a spell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpellEntry {
    pub id: u32,
    /// `spell4BaseIdBaseSpell`.
    pub base: u32,
    pub tier: u32,
    /// Milliseconds.
    pub cast_time: u32,
    /// `spellCoolDown`, milliseconds.
    pub cooldown: u32,
    /// `spellCoolDownIdGlobal`: the `SpellCoolDown` row of the global cooldown it starts.
    pub global_cooldown_id: u32,
    /// `globalCooldownEnum`: 0 when the global cooldown stops the spell.
    pub global_cooldown_enum: u32,
    pub ability_charge_count: u32,
    /// Milliseconds.
    pub ability_recharge_time: u32,
    pub ability_recharge_count: u32,
}

/// A `Spell4Effects` row whose type StarCore handles.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpellEffect {
    pub id: u32,
    /// `SpellEffectTargetFlags`: 1 the caster, 2 its target, 4 the units in its telegraphs.
    pub target_flags: u32,
    pub effect_type: u32,
    /// `DamageType`.
    pub damage_type: u32,
    /// `dataBits00` to `03`.
    pub data_bits: [u32; 4],
    /// `SpellEffectParameterType` of `parameterType00` to `03`.
    pub parameter_types: [u32; 4],
    pub parameter_values: [f32; 4],
}

/// A `TelegraphDamage` row: the shape a spell hits.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TelegraphDamage {
    pub id: u32,
    /// `DamageShape`.
    pub shape: u32,
    /// `param00` to `param02`.
    pub params: [f32; 3],
    pub x_position_offset: f32,
    pub y_position_offset: f32,
    pub z_position_offset: f32,
    pub rotation_degrees: f32,
}

/// `Disposition`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Disposition {
    Hostile,
    Neutral,
    Friendly,
}

/// `Faction2` and `Faction2Relationship`: the faction trees and the friendships between them.
#[derive(Debug, Clone, Default)]
pub struct Factions {
    /// `faction2IdParent` by id.
    parents: HashMap<u32, u32>,
    /// The children of a faction, in file order.
    children: HashMap<u32, Vec<u32>>,
    /// A faction's friendships as (`factionId1`, `factionLevel`): the first row for each other faction, in file
    /// order, leaving out factions that do not exist.
    relationships: HashMap<u32, Vec<(u32, u32)>>,
}

impl Factions {
    pub fn new(parents: HashMap<u32, u32>, rows: &[(u32, u32, u32)], order: &[u32]) -> Self {
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for &id in order {
            if let Some(&parent) = parents.get(&id) {
                children.entry(parent).or_default().push(id);
            }
        }
        let mut relationships: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for &(from, to, level) in rows {
            if !parents.contains_key(&from) || !parents.contains_key(&to) {
                continue;
            }
            let list = relationships.entry(from).or_default();
            if !list.iter().any(|&(other, _)| other == to) {
                list.push((to, level));
            }
        }
        Self { parents, children, relationships }
    }

    fn exists(&self, faction: u32) -> bool {
        self.parents.contains_key(&faction)
    }

    /// `FactionNode.GetDescendent`, depth first.
    fn has_descendant(&self, faction: u32, descendant: u32) -> bool {
        self.children
            .get(&faction)
            .into_iter()
            .flatten()
            .any(|&child| child == descendant || self.has_descendant(child, descendant))
    }

    /// `FactionNode.GetFriendshipFactionLevel`: the level of the node's first friendship with `faction` itself or with
    /// a faction `faction` descends from.
    fn friendship_level(&self, node: u32, faction: u32) -> Option<u32> {
        self.relationships
            .get(&node)?
            .iter()
            .find(|&&(other, _)| other == faction || self.has_descendant(other, faction))
            .map(|&(_, level)| level)
    }

    /// `WorldEntity.GetDispositionFromFactionFriendship`: the node's friendship, else its parents'.
    fn disposition_from_friendship(&self, node: u32, faction: u32) -> Option<Disposition> {
        let mut node = Some(node).filter(|&n| self.exists(n));
        while let Some(current) = node {
            if let Some(level) = self.friendship_level(current, faction) {
                return Some(disposition(level));
            }
            node = self.parents.get(&current).copied().filter(|&p| self.exists(p));
        }
        None
    }

    /// `WorldEntity.GetDispositionTo`: how a unit of faction `own` regards faction `target`. NexusForever throws for
    /// a target faction that does not exist; StarCore regards it as neutral, the default.
    pub fn disposition(&self, own: u32, target: u32) -> Disposition {
        if !self.exists(target) {
            return Disposition::Neutral;
        }
        self.disposition_from_friendship(target, own)
            .or_else(|| self.disposition_from_friendship(own, target))
            .unwrap_or(Disposition::Neutral)
    }
}

/// `FactionNode.GetDisposition`: Popular and above are friends, Reviled to Shunned enemies.
fn disposition(level: u32) -> Disposition {
    const POPULAR: u32 = 8;
    const DISLIKED: u32 = 3;
    if level >= POPULAR {
        Disposition::Friendly
    } else if level >= DISLIKED {
        Disposition::Neutral
    } else {
        Disposition::Hostile
    }
}

#[derive(Debug, Clone, Default)]
pub struct SpellData {
    /// `Spell4` by id.
    pub spells: HashMap<u32, SpellEntry>,
    /// `Spell4` ids by (base, tier); for a tier listed twice, the last row (`SpellBaseInfo`'s store).
    pub tiers: HashMap<(u32, u32), u32>,
    /// The handled effects of a spell, by `orderIndex` (file order between equals).
    pub effects: HashMap<u32, Vec<SpellEffect>>,
    /// The telegraphs of a spell, in `Spell4Telegraph` order.
    pub telegraphs: HashMap<u32, Vec<TelegraphDamage>>,
    /// `SpellCoolDown.cooldownTime` by id, milliseconds.
    pub cooldowns: HashMap<u32, u32>,
    pub factions: Factions,
}

impl SpellData {
    pub fn load(tbl_dir: &Path) -> Result<Self, DataError> {
        let open = |name: &str| GameTable::open(&tbl_dir.join(format!("{name}.tbl")));
        let mut data = Self::default();

        let table = open("Spell4")?;
        let column = |name: &str| table.column::<u32>(name);
        let (base, tier, cast_time) = (column("spell4BaseIdBaseSpell")?, column("tierIndex")?, column("castTime")?);
        let (cooldown, global_id) = (column("spellCoolDown")?, column("spellCoolDownIdGlobal")?);
        let global_enum = column("globalCooldownEnum")?;
        let (charges, recharge_time) = (column("abilityChargeCount")?, column("abilityRechargeTime")?);
        let recharge_count = column("abilityRechargeCount")?;
        for row in table.rows() {
            let entry = SpellEntry {
                id: row.id(),
                base: row.get(base),
                tier: row.get(tier),
                cast_time: row.get(cast_time),
                cooldown: row.get(cooldown),
                global_cooldown_id: row.get(global_id),
                global_cooldown_enum: row.get(global_enum),
                ability_charge_count: row.get(charges),
                ability_recharge_time: row.get(recharge_time),
                ability_recharge_count: row.get(recharge_count),
            };
            if entry.tier > 0 {
                data.tiers.insert((entry.base, entry.tier), entry.id);
            }
            data.spells.insert(entry.id, entry);
        }

        let table = open("Spell4Effects")?;
        let column = |name: &str| table.column::<u32>(name);
        let (spell, flags, kind, damage) =
            (column("spellId")?, column("targetFlags")?, column("effectType")?, column("damageType")?);
        let order = column("orderIndex")?;
        let bits = ["dataBits00", "dataBits01", "dataBits02", "dataBits03"].map(column);
        let types = ["parameterType00", "parameterType01", "parameterType02", "parameterType03"].map(column);
        let values = ["parameterValue00", "parameterValue01", "parameterValue02", "parameterValue03"]
            .map(|name| table.column::<f32>(name));
        let (bits, types, values) = (collect(bits)?, collect(types)?, collect(values)?);
        let mut effects: HashMap<u32, Vec<(u32, SpellEffect)>> = HashMap::new();
        for row in table.rows().filter(|row| HANDLED_EFFECTS.contains(&row.get(kind))) {
            let effect = SpellEffect {
                id: row.id(),
                target_flags: row.get(flags),
                effect_type: row.get(kind),
                damage_type: row.get(damage),
                data_bits: bits.map(|c| row.get(c)),
                parameter_types: types.map(|c| row.get(c)),
                parameter_values: values.map(|c| row.get(c)),
            };
            effects.entry(row.get(spell)).or_default().push((row.get(order), effect));
        }
        data.effects = effects
            .into_iter()
            .map(|(spell, mut list)| {
                list.sort_by_key(|&(order, _)| order);
                (spell, list.into_iter().map(|(_, effect)| effect).collect())
            })
            .collect();

        let table = open("TelegraphDamage")?;
        let (shape, rotation) = (table.column::<u32>("damageShapeEnum")?, table.column::<f32>("rotationDegrees")?);
        let params = collect(["param00", "param01", "param02"].map(|name| table.column::<f32>(name)))?;
        let offsets =
            collect(["xPositionOffset", "yPositionOffset", "zPositionOffset"].map(|name| table.column::<f32>(name)))?;
        let shapes: HashMap<u32, TelegraphDamage> = table
            .rows()
            .map(|row| {
                let telegraph = TelegraphDamage {
                    id: row.id(),
                    shape: row.get(shape),
                    params: params.map(|c| row.get(c)),
                    x_position_offset: row.get(offsets[0]),
                    y_position_offset: row.get(offsets[1]),
                    z_position_offset: row.get(offsets[2]),
                    rotation_degrees: row.get(rotation),
                };
                (row.id(), telegraph)
            })
            .collect();
        let table = open("Spell4Telegraph")?;
        let (spell, telegraph) = (table.column::<u32>("spell4Id")?, table.column::<u32>("telegraphDamageId")?);
        for row in table.rows() {
            // NexusForever keeps a missing row as null and fails on it later; StarCore leaves it out.
            if let Some(&shape) = shapes.get(&row.get(telegraph)) {
                data.telegraphs.entry(row.get(spell)).or_default().push(shape);
            }
        }

        let table = open("SpellCoolDown")?;
        let time = table.column::<u32>("cooldownTime")?;
        data.cooldowns = table.rows().map(|row| (row.id(), row.get(time))).collect();

        let table = open("Faction2")?;
        let parent = table.column::<u32>("faction2IdParent")?;
        let parents = table.rows().map(|row| (row.id(), row.get(parent))).collect();
        let order: Vec<u32> = table.rows().map(|row| row.id()).collect();
        let table = open("Faction2Relationship")?;
        let column = |name: &str| table.column::<u32>(name);
        let (from, to, level) = (column("factionId0")?, column("factionId1")?, column("factionLevel")?);
        let rows: Vec<(u32, u32, u32)> = table.rows().map(|row| (row.get(from), row.get(to), row.get(level))).collect();
        data.factions = Factions::new(parents, &rows, &order);
        Ok(data)
    }

    /// The spell of a base at a tier (`SpellBaseInfo.GetSpellInfo`: tier 0 is tier 1).
    pub fn spell(&self, base: u32, tier: u8) -> Option<&SpellEntry> {
        let id = self.tiers.get(&(base, u32::from(tier.max(1))))?;
        self.spells.get(id)
    }
}

fn collect<T, const N: usize>(columns: [Result<T, DataError>; N]) -> Result<[T; N], DataError> {
    let columns: Vec<T> = columns.into_iter().collect::<Result<_, _>>()?;
    Ok(columns.try_into().unwrap_or_else(|_| unreachable!("as many columns as names")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exile (1) has children 10 and 11; 11 has child 12. Dominion (2) has child 20. Exile likes Exile's
    /// children (`Popular`), Dominion hates Exile (`Hated`).
    fn factions() -> Factions {
        let parents = HashMap::from([(1, 0), (2, 0), (10, 1), (11, 1), (12, 11), (20, 2), (30, 0)]);
        let rows = [(1, 1, 8), (2, 1, 1), (2, 1, 9), (20, 99, 1)];
        Factions::new(parents, &rows, &[1, 2, 10, 11, 12, 20, 30])
    }

    #[test]
    fn dispositions_follow_friendships_parents_and_descendants() {
        let f = factions();
        // Dominion's friendship with Exile is the first row: Hated, the duplicate is ignored.
        assert_eq!(f.disposition(2, 1), Disposition::Hostile);
        // From the target's side first: Exile (and its descendants) has no friendship with Dominion's child, but
        // Dominion, the child's parent, hates Exile.
        assert_eq!(f.disposition(20, 1), Disposition::Hostile);
        // The target's parents count: 12 descends from Exile, which likes Exile.
        assert_eq!(f.disposition(1, 12), Disposition::Friendly);
        // So do the descendants of a friendship's faction: Dominion hates Exile, so 12, Exile's grandchild.
        assert_eq!(f.disposition(12, 2), Disposition::Hostile);
        // Relationships to factions that do not exist are left out.
        assert_eq!(f.disposition(20, 30), Disposition::Neutral);
        // Unknown target factions are neutral.
        assert_eq!(f.disposition(1, 5000), Disposition::Neutral);
    }

    #[test]
    fn dispositions_by_level() {
        assert_eq!(disposition(10), Disposition::Friendly);
        assert_eq!(disposition(8), Disposition::Friendly);
        assert_eq!(disposition(7), Disposition::Neutral);
        assert_eq!(disposition(3), Disposition::Neutral);
        assert_eq!(disposition(2), Disposition::Hostile);
    }
}
