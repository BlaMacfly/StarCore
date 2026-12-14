//! What items cost at vendors and what vendors pay for them: NexusForever's `ItemInfo.CalculateVendorBuyAmount`,
//! `CalculateVendorSellAmount` and `CalculateVendorAmount`.
//!
//! An item's row may give its prices in up to two currencies; otherwise the price is calculated from its power
//! level, its quality and the vendor multipliers of its category, family and type, and vendors pay a share of it
//! (`GameFormula` 1026).

use crate::game_data::{GameData, ItemEntry};
use starcore_protocol::messages::vendor::currency;

/// `ItemFlags.Unknown200`: the price of the row is in war coins.
const FLAG_WAR_COIN_PRICE: u32 = 0x200;
/// The `GameFormula` of calculated prices.
const FORMULA_VENDOR_AMOUNT: u32 = 1078;
/// The `GameFormula` of the share of the price vendors pay.
const FORMULA_SELL_SHARE: u32 = 1026;

/// A price in up to two currencies: (`CurrencyType`, amount), [`currency::NONE`] where there is none.
pub type Price = [(u8, u32); 2];

/// `ItemInfo.CalculateVendorAmount`.
pub fn vendor_amount(game: &GameData, item: &ItemEntry) -> f32 {
    let f = game.game_formulas.get(&FORMULA_VENDOR_AMOUNT).copied().unwrap_or_default();
    let v15 = item.power_level as f32 - f.datafloat0;
    let v14 = std::f32::consts::E.powf(v15 * f.datafloat01);
    let v16 = v14 * f.datafloat0 + v15.powf(f.datafloat03) * f.datafloat02;
    let category = game.item_categories.get(&item.item2_category_id).map_or(0.0, |c| c.vendor_multiplier);
    let family = game.item_family_vendor_multipliers.get(&item.item2_family_id).copied().unwrap_or(0.0);
    let item_type = game.item_type_vendor_multipliers.get(&item.item2_type_id).copied().unwrap_or(0.0);
    v16 * (item.quality as f32 * (category * family * item_type))
}

/// `ItemInfo.GetVendorBuyCurrency` and `GetVendorBuyAmount`: what one costs at a vendor.
pub fn buy_price(game: &GameData, item_id: u32) -> Option<Price> {
    let item = game.items.get(&item_id)?;
    if let Some(mut price) = explicit(item.buy_price) {
        if item.flags & FLAG_WAR_COIN_PRICE != 0 {
            price[0].0 = currency::WAR_COIN;
        }
        return Some(price);
    }
    // A negative power of a negative number (low power levels) is not a number, which becomes 0.
    Some([(currency::CREDITS, vendor_amount(game, item).floor() as u32), (currency::NONE, 0)])
}

/// `ItemInfo.GetVendorSellCurrency` and `GetVendorSellAmount`: what a vendor pays for one.
pub fn sell_price(game: &GameData, item_id: u32) -> Option<Price> {
    let item = game.items.get(&item_id)?;
    if let Some(price) = explicit(item.sell_price) {
        return Some(price);
    }
    let share = game.game_formulas.get(&FORMULA_SELL_SHARE).map_or(0.0, |f| f.datafloat0);
    Some([(currency::CREDITS, (vendor_amount(game, item) * share).floor() as u32), (currency::NONE, 0)])
}

/// The price of the row, if it gives one.
fn explicit(columns: [(u32, u32); 2]) -> Option<Price> {
    columns.iter().any(|&(c, _)| c != 0).then(|| columns.map(|(c, amount)| (c as u8, amount)))
}

/// What selling `quantity` of an item pays (`ClientVendorSellHandler`): its price, times the vendor's multiplier and
/// the quantity, by currency. NexusForever also pays an item that has its own sell price that price's first amount
/// again, in credits; StarCore pays its price once.
pub fn sale(price: Price, sell_multiplier: f32, quantity: u32) -> Vec<(u8, u64)> {
    let multiplier = sell_multiplier * quantity as f32;
    price
        .into_iter()
        .filter(|&(c, _)| c != currency::NONE)
        .map(|(c, amount)| (c, (amount as f32 * multiplier) as u64))
        .collect()
}

/// What buying `quantity` of an item costs (`ClientVendorPurchaseHandler`): its price times the quantity, by
/// currency; credits are also multiplied by the vendor's multiplier rounded up, as NexusForever does.
pub fn purchase(price: Price, buy_multiplier: f32, quantity: u32) -> Vec<(u8, u64)> {
    price
        .into_iter()
        .filter(|&(c, _)| c != currency::NONE)
        .map(|(c, amount)| {
            let cost = u64::from(amount) * u64::from(quantity);
            if c == currency::CREDITS { (c, cost * buy_multiplier.ceil().max(0.0) as u64) } else { (c, cost) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::{GameFormula, ItemCategory};

    fn game() -> GameData {
        let mut game = GameData::default();
        game.game_formulas.insert(
            FORMULA_VENDOR_AMOUNT,
            GameFormula { datafloat0: 2.0, datafloat01: 0.5, datafloat02: 3.0, datafloat03: 2.0, ..Default::default() },
        );
        game.game_formulas.insert(FORMULA_SELL_SHARE, GameFormula { datafloat0: 0.25, ..Default::default() });
        game.item_categories.insert(5, ItemCategory { vendor_multiplier: 2.0, ..Default::default() });
        game.item_family_vendor_multipliers.insert(1, 1.5);
        game.item_type_vendor_multipliers.insert(10, 1.0);
        let item = ItemEntry {
            item2_category_id: 5,
            item2_family_id: 1,
            item2_type_id: 10,
            power_level: 4,
            quality: 3,
            ..Default::default()
        };
        game.items.insert(1, item);
        game.items.insert(2, ItemEntry { buy_price: [(1, 500), (15, 3)], sell_price: [(1, 125), (0, 0)], ..item });
        game.items.insert(3, ItemEntry { buy_price: [(1, 40), (0, 0)], flags: FLAG_WAR_COIN_PRICE, ..item });
        game
    }

    #[test]
    fn calculated_prices() {
        let game = game();
        // v15 = 4 - 2 = 2, v14 = e^(2 × 0.5) = e, v16 = 2e + 2² × 3 = 17.4366; times quality 3 and 2 × 1.5 × 1.
        let amount = vendor_amount(&game, &game.items[&1]);
        assert!((amount - 156.929).abs() < 0.01, "{amount}");
        assert_eq!(buy_price(&game, 1), Some([(currency::CREDITS, 156), (currency::NONE, 0)]));
        assert_eq!(sell_price(&game, 1), Some([(currency::CREDITS, 39), (currency::NONE, 0)]));
        assert_eq!(buy_price(&game, 99), None);
    }

    #[test]
    fn prices_of_the_row() {
        let game = game();
        assert_eq!(buy_price(&game, 2), Some([(1, 500), (15, 3)]));
        assert_eq!(sell_price(&game, 2), Some([(1, 125), (0, 0)]));
        assert_eq!(buy_price(&game, 3), Some([(currency::WAR_COIN, 40), (0, 0)]), "flag 0x200: war coins");
    }

    #[test]
    fn sales_and_purchases() {
        assert_eq!(sale([(1, 125), (0, 0)], 1.0, 4), [(1, 500)]);
        assert_eq!(sale([(1, 125), (15, 3)], 0.5, 3), [(1, 187), (15, 4)]);
        assert_eq!(purchase([(1, 500), (15, 3)], 1.0, 2), [(1, 1000), (15, 6)]);
        assert_eq!(purchase([(1, 500), (0, 0)], 1.25, 2), [(1, 2000)], "credits times the multiplier rounded up");
    }
}
