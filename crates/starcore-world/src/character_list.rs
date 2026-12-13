//! The character screen's packets, sent in answer to `ClientCharacterList` (NexusForever's `CharacterListManager`):
//! account currencies, account unlocks, entitlements, account tier, highest character level, then the list itself.

use crate::account::{CURRENCY_PROMOTION_TOKEN, WorldAccount};
use crate::game_data::GameData;
use chrono::{DateTime, NaiveDateTime, Utc};
use starcore_crypto::PacketCrypt;
use starcore_database::CharacterSummary;
use starcore_protocol::frame::Frame;
use starcore_protocol::message::encrypted_frame;
use starcore_protocol::messages::world::{
    AccountCurrency, AccountEntitlement, CharacterListEntry, ItemVisual, ServerAccountCurrencies,
    ServerAccountEntitlements, ServerAccountTier, ServerCharacterList, ServerGenericUnlockAccountList,
    ServerMaxCharacterLevelAchieved,
};
use starcore_protocol::{Opcode, ServerMessage};

/// `EquippedItem` slots shown on a character (NexusForever's `Inventory.IsVisualItemSlot`): chest, legs, head,
/// shoulder, feet, hands and primary weapon.
const VISUAL_EQUIPPED_SLOTS: [u32; 7] = [0, 1, 2, 3, 4, 5, 16];

/// Seconds between 1601-01-01 (FILETIME epoch) and 1970-01-01.
const FILETIME_UNIX_OFFSET_SECONDS: i64 = 11_644_473_600;

/// A time as a Windows FILETIME (100 ns intervals since 1601).
pub fn filetime(time: NaiveDateTime) -> u64 {
    let utc = time.and_utc();
    let ticks = (utc.timestamp() + FILETIME_UNIX_OFFSET_SECONDS) as i128 * 10_000_000
        + i128::from(utc.timestamp_subsec_nanos() / 100);
    ticks.max(0) as u64
}

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterScreen {
    pub currencies: ServerAccountCurrencies,
    pub generic_unlocks: ServerGenericUnlockAccountList,
    pub entitlements: ServerAccountEntitlements,
    pub tier: ServerAccountTier,
    pub max_level: ServerMaxCharacterLevelAchieved,
    pub list: ServerCharacterList,
}

impl CharacterScreen {
    /// The packets, in NexusForever's order, encrypted for the client.
    pub fn frames(&self, crypt: &PacketCrypt) -> Vec<Frame> {
        fn frame<M: ServerMessage>(message: &M, crypt: &PacketCrypt) -> Frame {
            encrypted_frame(message, crypt, Opcode::ServerRealmEncrypted)
        }
        vec![
            frame(&self.currencies, crypt),
            frame(&self.generic_unlocks, crypt),
            frame(&self.entitlements, crypt),
            frame(&self.tier, crypt),
            frame(&self.max_level, crypt),
            frame(&self.list, crypt),
        ]
    }
}

/// Builds the character screen. `now` is the current UTC time and `server_time` the time the client is told (NexusForever:
/// UTC shifted by the server's time zone offset).
pub fn character_screen(
    realm_id: u16,
    account: &WorldAccount,
    characters: &[CharacterSummary],
    game: &GameData,
    now: DateTime<Utc>,
    server_time: NaiveDateTime,
) -> CharacterScreen {
    let entries: Vec<CharacterListEntry> =
        characters.iter().map(|character| entry(realm_id, character, game, now)).collect();
    let slots = account.character_slots(game);
    let count = entries.len() as u32;
    let max_level = entries.iter().map(|e| e.level).chain([1]).max().unwrap_or(1);
    CharacterScreen {
        currencies: ServerAccountCurrencies {
            currencies: account
                .data
                .currencies
                .iter()
                .filter(|(currency, _)| *currency != CURRENCY_PROMOTION_TOKEN)
                .map(|&(currency_type, amount)| AccountCurrency { currency_type, amount })
                .collect(),
        },
        generic_unlocks: ServerGenericUnlockAccountList { entry_ids: account.data.generic_unlocks.clone() },
        entitlements: ServerAccountEntitlements {
            entitlements: account
                .data
                .entitlements
                .iter()
                .map(|&(id, count)| AccountEntitlement { entitlement_id: id.into(), count })
                .collect(),
        },
        tier: ServerAccountTier { tier: account.tier() },
        max_level: ServerMaxCharacterLevelAchieved { level: max_level },
        list: ServerCharacterList {
            server_time: filetime(server_time),
            characters: entries,
            realm_id,
            // No longer used by the client (replaced by entitlements); the retail server still sent it.
            additional_count: count,
            max_number_characters: slots.saturating_sub(count),
            ..Default::default()
        },
    }
}

/// One character, like NexusForever's `CharacterListManager.MapServerCharacters`.
///
/// Differences: an equipped item whose look cannot be resolved is left out and logged, where NexusForever drops the
/// whole character from the list; costumes are not shown yet (the equipped gear is, with every slot visible).
fn entry(realm_id: u16, character: &CharacterSummary, game: &GameData, now: DateTime<Utc>) -> CharacterListEntry {
    let mut gear = Vec::new();
    for item in character.equipped.iter().filter(|item| VISUAL_EQUIPPED_SLOTS.contains(&item.bag_index)) {
        match (game.item_slot(item.item_id), game.item_display_id(item.item_id)) {
            (Some(slot), Some(display_id)) => {
                gear.push(ItemVisual { slot: slot as u8, display_id, ..Default::default() });
            }
            _ => tracing::warn!(character = character.id, item = item.item_id, "item look unknown, not shown"),
        }
    }
    let last_online = character.last_online.map_or(now, |time| time.and_utc());
    let days_since = (now - last_online).num_milliseconds() as f64 / 86_400_000.0;
    CharacterListEntry {
        id: character.id,
        name: character.name.clone(),
        sex: character.sex,
        race: character.race,
        class: character.class,
        faction: character.faction_id.into(),
        // The `Level` stat wins over the column, like in NexusForever.
        level: character.level_stat.map_or(character.level.into(), |level| level as u32),
        appearance: character
            .appearance
            .iter()
            .map(|&(slot, display_id)| ItemVisual { slot, display_id, ..Default::default() })
            .collect(),
        gear,
        world_id: character.world_id,
        world_zone_id: character.world_zone_id,
        realm_id,
        path: character.active_path as u8,
        gear_mask: 0xFFFF_FFFF,
        bones: character.bones.clone(),
        last_logged_out_days: -(days_since as f32),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::ItemEntry;
    use starcore_database::{AccountData, EquippedItem};

    #[test]
    fn filetime_epoch() {
        let unix_epoch = DateTime::from_timestamp(0, 0).unwrap().naive_utc();
        assert_eq!(filetime(unix_epoch), 116_444_736_000_000_000);
        let later = DateTime::from_timestamp(1, 500).unwrap().naive_utc();
        assert_eq!(filetime(later), 116_444_736_010_000_005);
    }

    #[test]
    fn screen_from_account_and_characters() {
        let mut game = GameData::default();
        game.items.insert(100, ItemEntry { item2_type_id: 7, item_display_id: 321, ..Default::default() });
        game.item_slots.insert(7, 1);
        let account = WorldAccount {
            id: 1,
            email: "a@b.c".into(),
            data: AccountData {
                currencies: vec![(6, 10), (CURRENCY_PROMOTION_TOKEN, 1)],
                entitlements: vec![(12, 1)],
                generic_unlocks: vec![4, 9],
                ..Default::default()
            },
        };
        let now = DateTime::from_timestamp(2_000_000_000, 0).unwrap();
        let character = CharacterSummary {
            id: 5,
            account_id: 1,
            name: "Étoile".into(),
            level: 3,
            level_stat: Some(12.0),
            last_online: Some((now - chrono::Duration::hours(36)).naive_utc()),
            appearance: vec![(100, 40)],
            bones: vec![0.5],
            equipped: vec![
                EquippedItem { bag_index: 0, item_id: 100 },
                EquippedItem { bag_index: 7, item_id: 100 },
                EquippedItem { bag_index: 1, item_id: 999 },
            ],
            ..Default::default()
        };
        let screen = character_screen(3, &account, &[character], &game, now, now.naive_utc());
        assert_eq!(screen.currencies.currencies, vec![AccountCurrency { currency_type: 6, amount: 10 }]);
        assert_eq!(screen.generic_unlocks.entry_ids, vec![4, 9]);
        assert_eq!(screen.entitlements.entitlements, vec![AccountEntitlement { entitlement_id: 12, count: 1 }]);
        assert_eq!(screen.max_level.level, 12);
        let list = &screen.list;
        assert_eq!((list.realm_id, list.additional_count, list.max_number_characters), (3, 1, 1));
        let entry = &list.characters[0];
        assert_eq!(entry.level, 12);
        assert_eq!(entry.realm_id, 3);
        assert_eq!(entry.gear, vec![ItemVisual { slot: 1, display_id: 321, ..Default::default() }]);
        assert_eq!(entry.appearance, vec![ItemVisual { slot: 100, display_id: 40, ..Default::default() }]);
        assert_eq!(entry.last_logged_out_days, -1.5);
        assert_eq!(screen.frames(&PacketCrypt::for_session_key(&[1; 16])).len(), 6);
    }

    #[test]
    fn empty_account() {
        let account = WorldAccount { id: 1, email: "a@b.c".into(), data: AccountData::default() };
        let now = Utc::now();
        let screen = character_screen(1, &account, &[], &GameData::default(), now, now.naive_utc());
        assert_eq!(screen.max_level.level, 1);
        assert_eq!(screen.list.max_number_characters, 2);
        assert!(screen.list.characters.is_empty());
    }
}
