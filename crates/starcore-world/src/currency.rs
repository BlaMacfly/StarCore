//! A character's currencies: credits, renown, elder gems… (NexusForever's `CurrencyManager`).
//!
//! Every change tells the client the new amount (`ServerCombatReward`, the currency id less one as its stat); loot
//! first tells the chat's loot channel what was gained (`ServerChannelUpdateLoot`). A currency never goes over the
//! cap of its `CurrencyType` row. Currencies are saved when the character leaves the game.

use crate::game_data::GameData;
use crate::player::packet;
use starcore_protocol::messages::vendor::{ServerChannelUpdateLoot, ServerCombatReward};
use std::collections::BTreeMap;

/// The currency ids a character can have (`ServerPlayerCreate.Money` has one slot per id from 1).
const SLOTS: usize = 16;

/// The currencies of a character, by id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wallet {
    amounts: BTreeMap<u8, u64>,
}

impl Wallet {
    /// The currencies as saved (`character_currency`).
    pub fn new(saved: &[(u8, u64)]) -> Self {
        Self { amounts: saved.iter().copied().collect() }
    }

    pub fn amount(&self, currency: u8) -> u64 {
        self.amounts.get(&currency).copied().unwrap_or(0)
    }

    /// `CurrencyManager.CanAfford`: nothing is always affordable, even without the currency.
    pub fn can_afford(&self, currency: u8, amount: u64) -> bool {
        amount == 0 || self.amount(currency) >= amount
    }

    /// Whether every price can be paid.
    pub fn can_afford_all(&self, costs: &[(u8, u64)]) -> bool {
        costs.iter().all(|&(currency, amount)| self.can_afford(currency, amount))
    }

    /// Whether the currency can take this much without going over its cap.
    pub fn has_room_for(&self, game: &GameData, currency: u8, amount: u64) -> bool {
        game.currencies.get(&u32::from(currency)).is_some_and(|entry| {
            let total = self.amount(currency).checked_add(amount);
            total.is_some_and(|total| entry.cap == 0 || total <= entry.cap)
        })
    }

    /// `CurrencyAddAmount`: the new amount, capped, and the messages that tell it. Nothing for a currency the game
    /// does not have (NexusForever throws).
    pub fn add(&mut self, game: &GameData, currency: u8, amount: u64, loot: bool) -> Vec<Vec<u8>> {
        let Some(entry) = game.currencies.get(&u32::from(currency)) else {
            tracing::debug!(currency, "unknown currency not added");
            return Vec::new();
        };
        let mut total = self.amount(currency).saturating_add(amount);
        if entry.cap > 0 {
            total = total.min(entry.cap);
        }
        self.update(currency, total, loot)
    }

    /// `CurrencySubtractAmount`: nothing for nothing; otherwise the currency must be there (see [`Self::can_afford`]).
    pub fn subtract(&mut self, currency: u8, amount: u64) -> Vec<Vec<u8>> {
        if amount == 0 || !self.amounts.contains_key(&currency) {
            return Vec::new();
        }
        let total = self.amount(currency).saturating_sub(amount);
        self.update(currency, total, false)
    }

    /// `CurrencyAmountUpdate`.
    fn update(&mut self, currency: u8, total: u64, loot: bool) -> Vec<Vec<u8>> {
        let mut messages = Vec::new();
        if loot {
            let gained = total.saturating_sub(self.amount(currency));
            messages.push(packet(&ServerChannelUpdateLoot {
                currency_id: currency,
                amount: gained,
                signature_bonus: 0,
            }));
        }
        self.amounts.insert(currency, total);
        messages.push(packet(&ServerCombatReward {
            stat: currency.wrapping_sub(1),
            new_value: total,
            combat_reward_id: 0,
            target_unit_id: 0,
        }));
        messages
    }

    /// `ServerPlayerCreate.Money`: the amount of each currency, by id less one.
    pub fn money(&self) -> [u64; SLOTS] {
        let mut money = [0u64; SLOTS];
        for (&currency, &amount) in &self.amounts {
            if let Some(slot) = usize::from(currency).checked_sub(1).and_then(|i| money.get_mut(i)) {
                *slot = amount;
            }
        }
        money
    }

    /// What to save: every currency the character has, by id.
    pub fn saved(&self) -> Vec<(u8, u64)> {
        self.amounts.iter().map(|(&c, &a)| (c, a)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::CurrencyEntry;
    use starcore_protocol::ServerMessage;

    fn game() -> GameData {
        let mut game = GameData::default();
        game.currencies.insert(1, CurrencyEntry::default());
        game.currencies.insert(3, CurrencyEntry { cap: 100, ..Default::default() });
        game
    }

    fn reward(currency: u8, total: u64) -> Vec<u8> {
        packet(&ServerCombatReward { stat: currency - 1, new_value: total, ..Default::default() })
    }

    #[test]
    fn adding_and_spending() {
        let game = game();
        let mut wallet = Wallet::new(&[(1, 50)]);
        assert_eq!(wallet.add(&game, 1, 25, false), [reward(1, 75)]);
        assert_eq!(
            wallet.add(&game, 3, 250, true),
            [packet(&ServerChannelUpdateLoot { currency_id: 3, amount: 100, signature_bonus: 0 }), reward(3, 100)],
            "capped; the loot channel tells what was gained"
        );
        assert!(wallet.add(&game, 9, 1, false).is_empty(), "no such currency");
        assert!(wallet.can_afford(1, 75) && !wallet.can_afford(1, 76) && wallet.can_afford(7, 0));
        assert!(!wallet.can_afford_all(&[(1, 10), (3, 101)]));
        assert_eq!(wallet.subtract(1, 70), [reward(1, 5)]);
        assert!(wallet.subtract(7, 0).is_empty());
        assert_eq!(wallet.saved(), [(1, 5), (3, 100)]);
        let mut money = [0; SLOTS];
        (money[0], money[2]) = (5, 100);
        assert_eq!(wallet.money(), money);
        assert_eq!(ServerCombatReward::OPCODE, starcore_protocol::Opcode::ServerCombatReward);
    }
}
