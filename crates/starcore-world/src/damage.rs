//! How much a damage effect deals (NexusForever's `DamageCalculator`): deflection, base damage from the caster's
//! properties and the effect's parameters, variance, armour, critical hits, glances and shields.
//!
//! Integer conversions saturate like .NET's, and roundings go to even like its `Math.Round`.

use crate::game_data::GameData;
use crate::player::stat;
use crate::spell_data::SpellEffect;
use starcore_protocol::messages::entity::{PropertyValue, StatData, StatValue};
use starcore_protocol::messages::spell::combat_result;

/// `Property` values the calculator reads.
mod property {
    pub const STRENGTH: u8 = 0;
    pub const DEXTERITY: u8 = 1;
    pub const TECHNOLOGY: u8 = 2;
    pub const MAGIC: u8 = 3;
    pub const WISDOM: u8 = 4;
    pub const BASE_HEALTH: u8 = 7;
    pub const RATING_AVOID_INCREASE: u8 = 33;
    pub const RATING_CRIT_CHANCE_INCREASE: u8 = 34;
    pub const ASSAULT_RATING: u8 = 35;
    pub const SUPPORT_RATING: u8 = 36;
    pub const STAMINA: u8 = 40;
    pub const SHIELD_CAPACITY_MAX: u8 = 41;
    pub const ARMOR: u8 = 42;
    pub const RATING_CRIT_SEVERITY_INCREASE: u8 = 47;
    pub const RATING_GLANCE_CHANCE: u8 = 58;
    pub const RATING_GLANCE_AMOUNT: u8 = 61;
    pub const BASE_AVOID_CHANCE: u8 = 101;
    pub const BASE_CRIT_CHANCE: u8 = 102;
    /// `DamageDealtMultiplierSpell`, followed by the physical, tech and magic ones: 140 plus the `DamageType`.
    pub const DAMAGE_DEALT_MULTIPLIER: u8 = 140;
    pub const DAMAGE_MITIGATION_PCT_OFFSET_TECH: u8 = 145;
    pub const DAMAGE_MITIGATION_PCT_OFFSET_MAGIC: u8 = 146;
    pub const BASE_GLANCE_CHANCE: u8 = 164;
    pub const SHIELD_MITIGATION_MAX: u8 = 175;
    pub const BASE_GLANCE_AMOUNT: u8 = 195;
}

/// `DamageType` values.
pub mod damage_type {
    pub const PHYSICAL: u32 = 1;
    pub const TECH: u32 = 2;
    pub const MAGIC: u32 = 3;
}

/// `SpellEffectParameterType` values.
mod parameter {
    pub const BRUTALITY: u32 = 1;
    pub const FINESSE: u32 = 2;
    pub const TECH: u32 = 3;
    pub const MOXIE: u32 = 4;
    pub const INSIGHT: u32 = 5;
    pub const TARGET_MAX_HEALTH: u32 = 7;
    pub const CASTER_MAX_HEALTH: u32 = 8;
    pub const PER_LEVEL: u32 = 10;
    pub const GRIT: u32 = 11;
    pub const ASSAULT_POWER: u32 = 12;
    pub const SUPPORT_POWER: u32 = 13;
    pub const CASTER_SHIELD_CAPACITY: u32 = 14;
    pub const TARGET_SHIELD_CAPACITY: u32 = 15;
    pub const CASTER_MAX_SHIELD_CAPACITY: u32 = 16;
    pub const TARGET_MAX_SHIELD_CAPACITY: u32 = 17;
    pub const ITEM_BUDGET: u32 = 18;
    pub const TARGET_CURRENT_HEALTH: u32 = 19;
    pub const TARGET_MISSING_HEALTH: u32 = 21;
    pub const TARGET_MISSING_SHIELDS: u32 = 22;
    pub const CASTER_CURRENT_HEALTH: u32 = 23;
    pub const CASTER_MISSING_HEALTH: u32 = 25;
    pub const CASTER_MISSING_SHIELDS: u32 = 26;
}

/// `GameFormula` rows.
mod formula {
    pub const RATING_CRIT_CHANCE: u32 = 1231;
    pub const RATING_CRIT_SEVERITY: u32 = 1232;
    pub const ARMOR: u32 = 1234;
    pub const RATING_AVOID: u32 = 1235;
    pub const RATING_GLANCE_CHANCE: u32 = 1245;
    pub const POWER: u32 = 1266;
    pub const RATING_GLANCE_AMOUNT: u32 = 1271;
}

/// A small random generator (SplitMix64) for combat rolls, standing in for .NET's `Random`.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn seeded(seed: u64) -> Self {
        Self(seed)
    }

    /// Seeded from the system's entropy, or the clock if it has none.
    pub fn from_entropy() -> Self {
        let seed = starcore_crypto::random_bytes::<8>().map(u64::from_le_bytes).unwrap_or_else(|_| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
        });
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `Random.Next(low, high)`: from `low` to `high` excluded.
    pub fn range(&mut self, low: u32, high: u32) -> u32 {
        low + (self.next_u64() % u64::from(high - low)) as u32
    }

    /// `Random.NextDouble`: from 0 to 1 excluded.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl Default for Rng {
    fn default() -> Self {
        Self::from_entropy()
    }
}

/// What the calculator reads of a unit: its entity's properties and stats.
#[derive(Debug, Clone, Copy)]
pub struct Combatant<'a> {
    pub properties: &'a [PropertyValue],
    pub stats: &'a [StatValue],
}

impl Combatant<'_> {
    /// `GetPropertyValue`; the entities StarCore builds carry every property.
    pub fn property(&self, property: u8) -> f32 {
        self.properties.iter().find(|p| p.property == property).map_or(0.0, |p| p.value)
    }

    fn integer_stat(&self, id: u8) -> Option<u32> {
        self.stats.iter().find(|s| s.stat == id).and_then(|s| match s.value {
            StatData::Integer(value) => Some(value),
            StatData::Float(value) => Some(value as u32),
            _ => None,
        })
    }

    /// `Level`: the stat, 1 without it.
    pub fn level(&self) -> u32 {
        self.integer_stat(stat::LEVEL).unwrap_or(1)
    }

    pub fn health(&self) -> u32 {
        self.integer_stat(stat::HEALTH).unwrap_or(0)
    }

    pub fn shield(&self) -> u32 {
        self.integer_stat(stat::SHIELD).unwrap_or(0)
    }

    pub fn max_health(&self) -> u32 {
        self.property(property::BASE_HEALTH) as u32
    }

    pub fn max_shield(&self) -> u32 {
        self.property(property::SHIELD_CAPACITY_MAX) as u32
    }
}

/// What a damage effect does to its target (`DamageDescription`); what NexusForever leaves at zero is not here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Damage {
    /// `DamageType`.
    pub damage_type: u32,
    /// `CombatResult`: a hit or a critical hit.
    pub combat_result: u8,
    pub raw_damage: u32,
    pub raw_scaled_damage: u32,
    pub shield_absorb_amount: u32,
    pub adjusted_damage: u32,
}

/// The outcome of a damage effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The target deflected it: the effect is dropped.
    Deflected,
    Hit(Damage),
}

/// `Math.Round` of a `double`: halves go to the even neighbour.
fn round(value: f64) -> u32 {
    value.round_ties_even() as u32
}

/// `DamageCalculator.CalculateDamage`.
pub fn calculate(
    game: &GameData,
    attacker: &Combatant,
    victim: &Combatant,
    effect: &SpellEffect,
    rng: &mut Rng,
) -> Outcome {
    if deflects(game, victim, rng) {
        return Outcome::Deflected;
    }
    let mut result =
        Damage { damage_type: effect.damage_type, combat_result: combat_result::HIT, ..Default::default() };
    let mut damage = base_damage(game, attacker, victim, effect);
    result.raw_damage = damage;
    result.raw_scaled_damage = damage;
    damage = (damage as f32 * (rng.range(95, 103) as f32 / 100.0)) as u32;
    damage = after_armor(game, victim, effect.damage_type, damage);

    let crit_rate = rating_percent(game, property::RATING_CRIT_CHANCE_INCREASE, attacker);
    if crit_rate > 0.0 && successful(crit_rate, rng) {
        let severity = rating_percent(game, property::RATING_CRIT_SEVERITY_INCREASE, attacker);
        damage = round(f64::from(damage as f32 * severity));
        result.combat_result = combat_result::CRITICAL;
    }
    let glance_chance = rating_percent(game, property::RATING_GLANCE_CHANCE, victim);
    if glance_chance > 0.0 && successful(glance_chance, rng) {
        let glance = rating_percent(game, property::RATING_GLANCE_AMOUNT, victim);
        damage = round(f64::from(damage as f32 * (1.0 - glance)));
    }

    let shielded = victim.shield().min((damage as f32 * victim.property(property::SHIELD_MITIGATION_MAX)) as u32);
    result.shield_absorb_amount = shielded;
    result.adjusted_damage = damage - shielded;
    Outcome::Hit(result)
}

/// `IsSuccessfulChance`: `Random.Next(1, 10000)` against the chance.
fn successful(chance: f32, rng: &mut Rng) -> bool {
    rng.range(1, 10_000) as f32 <= chance * 10_000.0
}

/// `CalculateDeflect`.
fn deflects(game: &GameData, victim: &Combatant, rng: &mut Rng) -> bool {
    successful(rating_percent(game, property::RATING_AVOID_INCREASE, victim), rng)
}

/// `CalculateBaseDamage`, for a damage effect: the multiplier is the float in `dataBits00`, the base `dataBits01`.
fn base_damage(game: &GameData, caster: &Combatant, target: &Combatant, effect: &SpellEffect) -> u32 {
    let type_multiplier = f32::from_bits(effect.data_bits[0]);
    let type_base_damage = effect.data_bits[1] as f32;
    let base = base_property_damage(game, caster, effect)
        + (type_base_damage + base_entity_damage(caster, target, effect)) * type_multiplier;
    let multiplier_property = (u32::from(property::DAMAGE_DEALT_MULTIPLIER) + effect.damage_type).min(255) as u8;
    (caster.property(multiplier_property) * base) as u32
}

/// `CalculateBasePropertyDamage`: the caster's attributes and powers, rounded away from zero.
fn base_property_damage(game: &GameData, caster: &Combatant, effect: &SpellEffect) -> f32 {
    let power = game.game_formulas.get(&formula::POWER);
    let mut value = 0.0;
    for (&kind, &weight) in effect.parameter_types.iter().zip(&effect.parameter_values) {
        let intermediate = match kind {
            parameter::BRUTALITY => caster.property(property::STRENGTH),
            parameter::FINESSE => caster.property(property::DEXTERITY),
            parameter::TECH => caster.property(property::TECHNOLOGY),
            parameter::MOXIE => caster.property(property::MAGIC),
            parameter::INSIGHT => caster.property(property::WISDOM),
            parameter::GRIT => caster.property(property::STAMINA),
            // Without the formula NexusForever's `rating * formula?.Datafloat0 ?? 0.25f` is 0.25, not the rating
            // times 0.25.
            parameter::ASSAULT_POWER => {
                power.map_or(0.25, |f| caster.property(property::ASSAULT_RATING) * f.datafloat0)
            }
            parameter::SUPPORT_POWER => {
                power.map_or(0.25, |f| caster.property(property::SUPPORT_RATING) * f.datafloat01)
            }
            _ => 0.0,
        };
        value += intermediate * weight;
    }
    if value >= 0.0 { value.ceil() } else { value.floor() }
}

/// `CalculateBaseEntityDamage`: health, shields and level. The item budget is its own weight, so it counts squared.
fn base_entity_damage(caster: &Combatant, target: &Combatant, effect: &SpellEffect) -> f32 {
    let mut value = 0.0;
    for (&kind, &weight) in effect.parameter_types.iter().zip(&effect.parameter_values) {
        let intermediate = match kind {
            parameter::TARGET_MAX_HEALTH => target.max_health() as f32,
            parameter::CASTER_MAX_HEALTH => caster.max_health() as f32,
            parameter::CASTER_SHIELD_CAPACITY => caster.shield() as f32,
            parameter::TARGET_SHIELD_CAPACITY => target.shield() as f32,
            parameter::CASTER_MAX_SHIELD_CAPACITY => caster.max_shield() as f32,
            parameter::TARGET_MAX_SHIELD_CAPACITY => target.max_shield() as f32,
            parameter::ITEM_BUDGET => weight,
            parameter::TARGET_CURRENT_HEALTH => target.health() as f32,
            parameter::TARGET_MISSING_HEALTH => target.max_health().wrapping_sub(target.health()) as f32,
            parameter::TARGET_MISSING_SHIELDS => target.max_shield().wrapping_sub(target.shield()) as f32,
            parameter::CASTER_CURRENT_HEALTH => caster.health() as f32,
            parameter::CASTER_MISSING_HEALTH => caster.max_health().wrapping_sub(caster.health()) as f32,
            parameter::CASTER_MISSING_SHIELDS => caster.max_shield().wrapping_sub(caster.shield()) as f32,
            parameter::PER_LEVEL => caster.level() as f32,
            _ => 0.0,
        };
        value += intermediate * weight;
    }
    value
}

/// `GetDamageAfterArmorMitigation`. NexusForever adds the magic mitigation offset to physical damage.
fn after_armor(game: &GameData, victim: &Combatant, damage_type: u32, damage: u32) -> u32 {
    let Some(armor) = game.game_formulas.get(&formula::ARMOR) else { return damage };
    let maximum = (f64::from(armor.dataint01) * 0.01) as f32;
    let mut mitigation =
        armor.datafloat0 / victim.level() as f32 * armor.datafloat01 * victim.property(property::ARMOR) / 100.0;
    mitigation += match damage_type {
        damage_type::PHYSICAL | damage_type::MAGIC => victim.property(property::DAMAGE_MITIGATION_PCT_OFFSET_MAGIC),
        damage_type::TECH => victim.property(property::DAMAGE_MITIGATION_PCT_OFFSET_TECH),
        _ => 0.0,
    };
    if mitigation > 0.0 {
        return round(f64::from(damage as f32 * (1.0 - mitigation.clamp(0.0, maximum))));
    }
    damage
}

/// `GetRatingPercentMod`: a rating as a chance or a share, with its base property, capped by the formula.
fn rating_percent(game: &GameData, rating: u8, entity: &Combatant) -> f32 {
    let (formula, base) = match rating {
        property::RATING_AVOID_INCREASE => (formula::RATING_AVOID, Some(property::BASE_AVOID_CHANCE)),
        property::RATING_CRIT_CHANCE_INCREASE => (formula::RATING_CRIT_CHANCE, Some(property::BASE_CRIT_CHANCE)),
        property::RATING_CRIT_SEVERITY_INCREASE => (formula::RATING_CRIT_SEVERITY, None),
        property::RATING_GLANCE_CHANCE => (formula::RATING_GLANCE_CHANCE, Some(property::BASE_GLANCE_CHANCE)),
        property::RATING_GLANCE_AMOUNT => (formula::RATING_GLANCE_AMOUNT, Some(property::BASE_GLANCE_AMOUNT)),
        _ => return 0.0,
    };
    // NexusForever fails on a missing formula; none is missing from the client's table.
    let Some(formula) = game.game_formulas.get(&formula) else { return 0.0 };
    let rating = formula.datafloat0 / entity.level() as f32 * formula.datafloat01 * entity.property(rating);
    let base = base.map_or(0.0, |p| entity.property(p));
    ((base + rating) * 100.0).min(formula.dataint01 as f32) / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::GameFormula;

    fn values(list: &[(u8, f32)]) -> Vec<PropertyValue> {
        list.iter().map(|&(property, value)| PropertyValue { property, base_value: value, value }).collect()
    }

    fn game() -> GameData {
        let mut game = GameData::default();
        let f = |dataint01, datafloat0, datafloat01| GameFormula {
            dataint01,
            datafloat0,
            datafloat01,
            ..Default::default()
        };
        game.game_formulas.insert(formula::POWER, f(0, 0.5, 0.25));
        // Armour: 10 / level × 2 × armour / 100, at most 50 %.
        game.game_formulas.insert(formula::ARMOR, f(50, 10.0, 2.0));
        game.game_formulas.insert(formula::RATING_AVOID, f(100, 1.0, 1.0));
        game.game_formulas.insert(formula::RATING_CRIT_CHANCE, f(100, 1.0, 1.0));
        game.game_formulas.insert(formula::RATING_CRIT_SEVERITY, f(1000, 1.0, 1.0));
        game.game_formulas.insert(formula::RATING_GLANCE_CHANCE, f(100, 1.0, 1.0));
        game.game_formulas.insert(formula::RATING_GLANCE_AMOUNT, f(100, 1.0, 1.0));
        game
    }

    fn effect() -> SpellEffect {
        SpellEffect {
            effect_type: crate::spell_data::effect_type::DAMAGE,
            damage_type: damage_type::TECH,
            // × 1.5, base 10.
            data_bits: [1.5f32.to_bits(), 10, 0, 0],
            parameter_types: [parameter::ASSAULT_POWER, parameter::PER_LEVEL, 0, 0],
            parameter_values: [2.0, 3.0, 0.0, 0.0],
            ..Default::default()
        }
    }

    fn level(level: u32) -> Vec<StatValue> {
        vec![StatValue { stat: stat::LEVEL, value: StatData::Integer(level) }]
    }

    #[test]
    fn base_damage_from_powers_and_level() {
        let game = game();
        let caster_properties = values(&[(property::ASSAULT_RATING, 101.0), (142, 2.0)]);
        let caster_stats = level(4);
        let caster = Combatant { properties: &caster_properties, stats: &caster_stats };
        let target = Combatant { properties: &[], stats: &[] };
        // Powers: 101 × 0.5 × 2 = 101; then (10 + 4 × 3) × 1.5 = 33; times the tech multiplier 2.
        assert_eq!(base_damage(&game, &caster, &target, &effect()), 268);
        // Without the formula, assault power is 0.25 whatever the rating.
        let mut no_power = game.clone();
        no_power.game_formulas.remove(&formula::POWER);
        assert_eq!(base_damage(&no_power, &caster, &target, &effect()), 2 * (1 + 33));
    }

    #[test]
    fn armor_and_its_offsets() {
        let game = game();
        let properties = values(&[(property::ARMOR, 10.0), (property::DAMAGE_MITIGATION_PCT_OFFSET_MAGIC, 0.05)]);
        let stats = level(2);
        let victim = Combatant { properties: &properties, stats: &stats };
        // 10 / 2 × 2 × 10 / 100 = 1, capped at 0.5.
        assert_eq!(after_armor(&game, &victim, damage_type::TECH, 101), 50);
        let properties = values(&[(property::ARMOR, 1.0), (property::DAMAGE_MITIGATION_PCT_OFFSET_MAGIC, 0.05)]);
        let victim = Combatant { properties: &properties, stats: &stats };
        // 0.1, plus the magic offset for physical damage too: 0.15; 50 × 0.85 = 42.5, rounded to even.
        assert_eq!(after_armor(&game, &victim, damage_type::PHYSICAL, 50), 42);
        assert_eq!(after_armor(&game, &victim, damage_type::TECH, 50), 45);
    }

    #[test]
    fn deflects_crits_glances_and_shields() {
        let game = game();
        let caster_properties = values(&[(property::ASSAULT_RATING, 100.0), (142, 1.0)]);
        let one = level(1);
        let caster = Combatant { properties: &caster_properties, stats: &one };
        let mut rng = Rng::seeded(7);
        let always_deflects = values(&[(property::BASE_AVOID_CHANCE, 1.0)]);
        let victim = Combatant { properties: &always_deflects, stats: &one };
        assert_eq!(calculate(&game, &caster, &victim, &effect(), &mut rng), Outcome::Deflected);

        // Never deflects; shields absorb up to half the damage, from the 30 it has.
        let shielded = values(&[(property::SHIELD_MITIGATION_MAX, 0.5)]);
        let shield = vec![
            StatValue { stat: stat::LEVEL, value: StatData::Integer(1) },
            StatValue { stat: stat::SHIELD, value: StatData::Integer(30) },
        ];
        let victim = Combatant { properties: &shielded, stats: &shield };
        for _ in 0..100 {
            let Outcome::Hit(hit) = calculate(&game, &caster, &victim, &effect(), &mut rng) else { panic!() };
            // 100 + (10 + 3) × 1.5 = 119.5, one each way; varied by 95 % to 102 %.
            assert_eq!((hit.raw_damage, hit.combat_result), (119, combat_result::HIT));
            assert_eq!(hit.shield_absorb_amount, 30);
            assert!((113 - 30..=121 - 30).contains(&hit.adjusted_damage), "{hit:?}");
        }

        // Always critical, with a severity of 2.
        let critical = values(&[(property::ASSAULT_RATING, 100.0), (142, 1.0), (102, 1.0), (47, 2.0)]);
        let caster = Combatant { properties: &critical, stats: &one };
        let victim = Combatant { properties: &[], stats: &one };
        let Outcome::Hit(hit) = calculate(&game, &caster, &victim, &effect(), &mut rng) else { panic!() };
        assert_eq!(hit.combat_result, combat_result::CRITICAL);
        assert!((226..=242).contains(&hit.adjusted_damage), "{hit:?}");

        // Always glancing, for a quarter less.
        let glancing = values(&[(property::BASE_GLANCE_CHANCE, 1.0), (property::BASE_GLANCE_AMOUNT, 0.25)]);
        let victim = Combatant { properties: &glancing, stats: &one };
        let Outcome::Hit(hit) = calculate(&game, &caster, &victim, &effect(), &mut rng) else { panic!() };
        assert!((170..=182).contains(&hit.adjusted_damage), "{hit:?}");
    }

    #[test]
    fn rolls_stay_in_range() {
        let mut rng = Rng::seeded(1);
        let rolls: Vec<u32> = (0..2000).map(|_| rng.range(95, 103)).collect();
        assert!(rolls.iter().all(|r| (95..103).contains(r)));
        assert!(rolls.contains(&95) && rolls.contains(&102));
    }
}
