//! An account once logged in to the world server: what NexusForever's `Account` and its managers compute from the
//! auth database.

use crate::game_data::GameData;
use starcore_database::rbac::permission;
use starcore_database::{Account, AccountData};
use starcore_protocol::messages::world::AccountTier;

/// `RewardPropertyType.CharacterSlots`.
pub const REWARD_CHARACTER_SLOTS: u32 = 29;
/// Character slots when the tables give none (NexusForever's fallback).
pub const DEFAULT_CHARACTER_SLOTS: u32 = 2;
/// `AccountCurrencyType.PromotionToken`: NexusForever does not load it (level 50 creation is unsupported).
pub const CURRENCY_PROMOTION_TOKEN: u8 = 13;

const PREMIUM_SYSTEM_HYBRID: u32 = 1;
const MODIFIER_FALL_THROUGH: u32 = 0x1;
const ENTITLEMENT_FLAG_CHARACTER: u32 = 0x1;
const ENTITLEMENT_FLAG_DISABLED: u32 = 0x2;

#[derive(Debug, Clone)]
pub struct WorldAccount {
    pub id: u32,
    pub email: String,
    pub data: AccountData,
}

impl WorldAccount {
    pub fn new(account: &Account, data: AccountData) -> Self {
        Self { id: account.id, email: account.email.clone(), data }
    }

    /// Signature when the account holds the `Signature` permission, Basic otherwise.
    pub fn tier(&self) -> AccountTier {
        if self.data.permissions.contains(&permission::SIGNATURE) { AccountTier::Signature } else { AccountTier::Basic }
    }

    /// Whether the account bypasses the login queue (`GMFlag` permission).
    pub fn is_game_master(&self) -> bool {
        self.data.permissions.contains(&permission::GM_FLAG)
    }

    fn entitlement(&self, id: u32) -> u32 {
        self.data.entitlements.iter().find(|(e, _)| u32::from(*e) == id).map_or(0, |&(_, amount)| amount)
    }

    /// How many characters the account may have, like NexusForever's `RewardPropertyManager`: the sum of the tier's
    /// `CharacterSlots` modifiers (with the tier's own data, the 16042 client gives 2 plus the `BaseCharacterSlots`
    /// entitlement), or 2 when there is none.
    pub fn character_slots(&self, game: &GameData) -> u32 {
        let tier = self.tier() as u32;
        let hybrid = || game.premium_modifiers.iter().filter(|m| m.premium_system == PREMIUM_SYSTEM_HYBRID);
        // NexusForever groups the modifiers by the tiers that have some: a tier without its own modifiers gets none,
        // even those falling through from lower tiers.
        if !hybrid().any(|m| m.tier == tier) {
            return DEFAULT_CHARACTER_SLOTS;
        }
        let mut slots: Option<f32> = None;
        for modifier in hybrid().filter(|m| m.tier == tier || (m.tier < tier && m.flags & MODIFIER_FALL_THROUGH != 0)) {
            if modifier.reward_property_id != REWARD_CHARACTER_SLOTS || modifier.reward_property_data != 0 {
                continue;
            }
            let value = if modifier.entitlement_id_modifier_count != 0 {
                let flags = game.entitlement_flags.get(&modifier.entitlement_id_modifier_count).copied().unwrap_or(0);
                if flags & (ENTITLEMENT_FLAG_DISABLED | ENTITLEMENT_FLAG_CHARACTER) != 0 {
                    // Disabled, or a per-character entitlement (no character yet on this screen).
                    0.0
                } else {
                    self.entitlement(modifier.entitlement_id_modifier_count) as f32
                }
            } else {
                match game.reward_value_types.get(&REWARD_CHARACTER_SLOTS) {
                    Some(1) => modifier.modifier_value_int as f32,
                    Some(0 | 2) => modifier.modifier_value_float,
                    _ => 0.0,
                }
            };
            *slots.get_or_insert(0.0) += value;
        }
        slots.map_or(DEFAULT_CHARACTER_SLOTS, |value| value.max(0.0) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::PremiumModifier;

    fn game() -> GameData {
        // The three CharacterSlots rows of the 16042 client.
        let mut game = GameData::default();
        game.reward_value_types.insert(REWARD_CHARACTER_SLOTS, 1);
        game.entitlement_flags.insert(12, 0);
        let modifier = |premium_system, modifier_value_int, entitlement_id_modifier_count| PremiumModifier {
            premium_system,
            tier: 0,
            reward_property_id: REWARD_CHARACTER_SLOTS,
            modifier_value_int,
            entitlement_id_modifier_count,
            flags: 1,
            ..Default::default()
        };
        game.premium_modifiers = vec![modifier(1, 2, 0), modifier(1, 0, 12), modifier(2, 3, 0)];
        // Some other Signature benefit, so that tier 1 exists.
        game.premium_modifiers.push(PremiumModifier {
            premium_system: 1,
            tier: 1,
            reward_property_id: 5,
            ..Default::default()
        });
        game
    }

    fn account(entitlements: Vec<(u8, u32)>, permissions: &[u32]) -> WorldAccount {
        WorldAccount {
            id: 1,
            email: "a@b.c".into(),
            data: AccountData {
                entitlements,
                permissions: permissions.iter().copied().collect(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn character_slots_from_the_tables() {
        let game = game();
        assert_eq!(account(vec![], &[]).character_slots(&game), 2);
        assert_eq!(account(vec![(12, 10)], &[]).character_slots(&game), 12);
        let signature = account(vec![(12, 1)], &[permission::SIGNATURE]);
        assert_eq!(signature.tier(), AccountTier::Signature);
        assert_eq!(signature.character_slots(&game), 3, "tier 0 rows fall through to Signature");
        assert_eq!(account(vec![], &[]).character_slots(&GameData::default()), DEFAULT_CHARACTER_SLOTS);
    }

    #[test]
    fn disabled_entitlements_count_for_nothing() {
        let mut game = game();
        game.entitlement_flags.insert(12, ENTITLEMENT_FLAG_DISABLED);
        assert_eq!(account(vec![(12, 10)], &[]).character_slots(&game), 2);
    }
}
