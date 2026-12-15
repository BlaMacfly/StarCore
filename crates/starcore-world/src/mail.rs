//! Mail: the letters of a character (NexusForever's `MailManager` and `MailItem`), what they cost, when they arrive
//! and when their time is over. [`crate::mailing`] is what a connection does with them.
//!
//! The database holds every letter; a character in the game keeps its own in a [`Mailbox`]. Letters whose delivery
//! takes an hour or a day are in there too, hidden from the client until they are due.
//!
//! Every operation that moves items or credits writes the letter and the character together, at once
//! (`CharacterStore::save_mail`), and changes nothing in the game if the database does not take it. [`Post`] is what
//! the connections share: the next letter id, where to tell a character of a new letter, and a lock held while
//! letters go from one character to another, so that nobody acts on a letter that is leaving.
//!
//! Deliberate differences, where NexusForever loses or duplicates things, or leaves something to do:
//! - a letter arrives as soon as it is sent (NexusForever keeps it until the sender's next save, up to a minute);
//! - the items of a letter that asks for payment cannot be taken before it is paid, nor can what it asks for be
//!   taken as a gift (NexusForever allows both), and only such a letter can be paid;
//! - a returned letter no longer asks for payment: its sender gets the items back freely;
//! - the cost of a letter and the credits in it are paid together or not at all (NexusForever checks each alone); an
//!   item cannot be listed twice, nor be sent from the bank;
//! - only letters of players return, to a character that still exists; a letter with items or credits left cannot be
//!   deleted (NexusForever destroys them);
//! - credits that would not fit under the cap are left in the letter;
//! - a letter from somebody the recipient ignores is refused, as are a subject or a text longer than the database
//!   keeps (NexusForever fails to save them);
//! - taking everything from several letters at once works (NexusForever has no handler for it);
//! - thirty days after its delivery, the time the client shows (NexusForever never acts on it), a letter with items
//!   or credits left returns to its sender, and a letter that is read and empty is deleted. A letter that cannot
//!   return keeps what it has, and a letter never read stays.

use crate::game_data::GameData;
use crate::inventory::{Inventory, location};
use crate::player::packet;
use crate::players::{Mail, Outbox, Players};
use crate::prices;
use chrono::{Duration, NaiveDateTime};
use starcore_command::Posting;
use starcore_database::{Letter, NewItem};
use starcore_protocol::messages::entity::entity_type;
use starcore_protocol::messages::item::LOCATION_NONE;
use starcore_protocol::messages::mail::{
    MAX_ATTACHMENTS, MailAttachment, MailEntry, ServerMailAvailable, delivery_speed, mail_flags, sender_type,
};
use starcore_protocol::messages::vendor::currency;
use starcore_protocol::messages::world::Identity;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::mpsc;

/// How long a letter is kept for, from its delivery.
pub const DAYS_KEPT: i64 = 30;
/// The longest subject and text the database keeps, in characters.
pub const MAX_SUBJECT: usize = 200;
pub const MAX_MESSAGE: usize = 2000;

/// How close a mailbox must be (`GameFormula`; the client's `MailSystemLib.AtMailbox` uses it too).
const FORMULA_RANGE: u32 = 237;
/// What a letter costs without items, and with items by delivery speed.
const FORMULA_COST: u32 = 860;
const FORMULA_COST_WITH_ITEMS: u32 = 861;

/// The time letters are dated with: NexusForever writes local times.
pub fn now() -> NaiveDateTime {
    chrono::Local::now().naive_local()
}

/// When a letter reaches its recipient (`MailItem.IsReadyToDeliver`).
pub fn delivery(letter: &Letter) -> NaiveDateTime {
    let hours = match letter.delivery_speed {
        delivery_speed::HOUR => 1,
        delivery_speed::DAY => 24,
        _ => 0,
    };
    letter.create_time + Duration::hours(hours)
}

/// The credits a letter gives.
pub fn gift(letter: &Letter) -> u64 {
    if letter.cash_on_delivery || letter.settled { 0 } else { letter.currency_amount }
}

/// The credits a letter asks for.
pub fn price(letter: &Letter) -> u64 {
    if letter.cash_on_delivery && !letter.settled { letter.currency_amount } else { 0 }
}

/// Whether there is something left in a letter.
pub fn is_full(letter: &Letter) -> bool {
    !letter.items.is_empty() || gift(letter) > 0
}

/// Whether a letter can go back to the character who sent it (if it still exists).
pub fn is_returnable(letter: &Letter) -> bool {
    u32::from(letter.flags) & mail_flags::NOT_RETURNABLE == 0
        && u32::from(letter.sender_type) == sender_type::PLAYER
        && letter.sender_id != 0
}

/// Whether a letter returns to its sender when its time is over.
fn returns(letter: &Letter) -> bool {
    u32::from(letter.flags) & mail_flags::NO_EXPIRY == 0 && is_full(letter) && is_returnable(letter)
}

/// Whether the time a letter is kept for means anything to it: it returns to its sender, or is deleted.
fn expires(letter: &Letter) -> bool {
    let read_and_empty = !is_full(letter) && u32::from(letter.flags) & mail_flags::IS_READ != 0;
    returns(letter) || (read_and_empty && u32::from(letter.flags) & mail_flags::NO_EXPIRY == 0)
}

/// The letter given back to its sender, under a new subject (`MailItem.ReturnMail`).
pub fn returned(letter: &Letter, subject: &str, now: NaiveDateTime) -> Letter {
    Letter {
        recipient_id: letter.sender_id,
        subject: shortened(subject),
        flags: (letter.flags & !(mail_flags::IS_READ as u8)) | mail_flags::NOT_RETURNABLE as u8,
        currency_amount: gift(letter),
        cash_on_delivery: false,
        delivery_speed: delivery_speed::INSTANT,
        create_time: now,
        ..letter.clone()
    }
}

/// A subject cut to what the database keeps: what the server adds in front may make it too long.
pub fn shortened(subject: &str) -> String {
    subject.chars().take(MAX_SUBJECT).collect()
}

/// `MailItem.Build`: a letter as its recipient's client sees it.
fn entry(letter: &Letter, realm_id: u16, now: NaiveDateTime) -> MailEntry {
    let kind = u32::from(letter.sender_type);
    let from_character = kind == sender_type::PLAYER || kind == sender_type::GM;
    let left = (delivery(letter) + Duration::days(DAYS_KEPT) - now).num_seconds() as f32 / 86_400.0;
    // What stays whatever happens is not shown as over.
    let least = if expires(letter) { 0.0 } else { 1.0 };
    MailEntry {
        mail_id: letter.id,
        sender_type: kind,
        subject: letter.subject.clone(),
        message: letter.message.clone(),
        subject_text_id: letter.subject_text_id,
        body_text_id: letter.message_text_id,
        from_creature_id: if from_character { 0 } else { letter.creature_id },
        currency_amount: gift(letter),
        cash_on_delivery: price(letter),
        expiry_days: left.clamp(least, DAYS_KEPT as f32),
        flags: letter.flags.into(),
        sender: if from_character { Identity { realm_id, id: letter.sender_id } } else { Identity::default() },
        attachments: letter
            .items
            .iter()
            .map(|item| MailAttachment {
                item2_id: item.item_id,
                stack_count: item.stack_count,
                charges: item.charges,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

/// `MailManager.CalculateMailCost`: what sending these items costs, in credits. None for an unknown delivery speed.
/// Only letters delivered at once count what the items are worth.
pub fn cost(game: &GameData, speed: u8, items: &[NewItem]) -> Option<u64> {
    if speed > delivery_speed::DAY {
        return None;
    }
    let id = if items.is_empty() { FORMULA_COST } else { FORMULA_COST_WITH_ITEMS + u32::from(speed) };
    let formula = game.game_formulas.get(&id).copied().unwrap_or_default();
    let mut cost = u64::from(formula.dataint0);
    for item in items {
        cost += u64::from(formula.dataint01);
        if formula.datafloat01 > 0.0 {
            let worth = prices::sell_price(game, item.item_id).unwrap_or_default();
            for (_, amount) in worth.into_iter().filter(|&(c, _)| c == currency::CREDITS) {
                cost += (amount as f32 * formula.datafloat01) as u64;
            }
        }
    }
    Some(cost)
}

/// The stacks of a command's letter: `count` of each item, as many as a stack takes. The first id that is no item is
/// the error.
pub fn stacks(game: &GameData, items: &[(u32, u32)]) -> Result<Vec<(u32, u32)>, u32> {
    let mut stacks = Vec::new();
    for &(id, count) in items {
        let entry = game.items.get(&id).ok_or(id)?;
        let most = if game.is_stackable(id) { entry.max_stack_count.max(1) } else { 1 };
        let mut left = count;
        // One more than a letter takes is enough to refuse it.
        while left > 0 && stacks.len() <= MAX_ATTACHMENTS {
            stacks.push((id, left.min(most)));
            left = left.saturating_sub(most);
        }
    }
    Ok(stacks)
}

/// The letters of a character in the game.
#[derive(Debug, Clone, Default)]
pub struct Mailbox {
    letters: BTreeMap<u64, Letter>,
    /// The letters its client knows of.
    shown: BTreeSet<u64>,
    /// After a failure, when to try again what is due.
    pause: Option<NaiveDateTime>,
}

impl Mailbox {
    pub fn new(letters: Vec<Letter>) -> Self {
        Self { letters: letters.into_iter().map(|l| (l.id, l)).collect(), ..Default::default() }
    }

    /// Takes a letter just sent, or changed.
    pub fn put(&mut self, letter: Letter) {
        self.letters.insert(letter.id, letter);
    }

    pub fn remove(&mut self, id: u64) {
        self.letters.remove(&id);
        self.shown.remove(&id);
    }

    /// A letter that was delivered.
    pub fn get(&self, id: u64) -> Option<&Letter> {
        self.letters.get(&id).filter(|letter| self.shown.contains(&letter.id))
    }

    /// Every letter delivered by now (`MailManager.SendAvailableMail`, which sends them all each time one comes).
    pub fn available(&mut self, realm_id: u16, now: NaiveDateTime) -> Vec<u8> {
        let delivered: Vec<&Letter> = self.letters.values().filter(|letter| delivery(letter) <= now).collect();
        self.shown = delivered.iter().map(|letter| letter.id).collect();
        packet(&ServerMailAvailable {
            new_mail: true,
            mails: delivered.into_iter().map(|letter| entry(letter, realm_id, now)).collect(),
        })
    }

    /// Whether a letter was delivered that the client does not know of.
    pub fn has_news(&self, now: NaiveDateTime) -> bool {
        self.letters.values().any(|letter| delivery(letter) <= now && !self.shown.contains(&letter.id))
    }

    /// The letters whose time is over and which return to their sender.
    pub fn over(&self, now: NaiveDateTime) -> Vec<Letter> {
        let over = |letter: &&Letter| returns(letter) && delivery(letter) + Duration::days(DAYS_KEPT) <= now;
        self.letters.values().filter(over).cloned().collect()
    }

    /// What is due is put off until `until`.
    pub fn pause(&mut self, until: NaiveDateTime) {
        self.pause = Some(until);
    }

    /// When a letter arrives or goes next.
    pub fn next_event(&self) -> Option<NaiveDateTime> {
        let event = |letter: &Letter| {
            if !self.shown.contains(&letter.id) {
                Some(delivery(letter))
            } else {
                returns(letter).then(|| delivery(letter) + Duration::days(DAYS_KEPT))
            }
        };
        let next = self.letters.values().filter_map(event).min()?;
        Some(self.pause.map_or(next, |pause| next.max(pause)))
    }
}

/// What the connections share of the mail.
#[derive(Debug)]
pub struct Post {
    next_id: AtomicU64,
    /// The connections of the characters in the game, by character id.
    outboxes: Mutex<HashMap<u64, Outbox>>,
    gate: tokio::sync::Mutex<()>,
    /// The letters the `send` commands post, until [`crate::server::serve`] takes them.
    orders: Mutex<Option<mpsc::Receiver<Posting>>>,
}

impl Post {
    /// New letters follow the highest id in the database, as in NexusForever.
    pub fn new(max_mail_id: u64) -> Self {
        Self {
            next_id: AtomicU64::new(max_mail_id + 1),
            outboxes: Mutex::default(),
            gate: tokio::sync::Mutex::new(()),
            orders: Mutex::default(),
        }
    }

    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Held while letters change hands, from before their change is written until their new recipient is told, and
    /// while those of a character entering the game are read.
    pub async fn gate(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.gate.lock().await
    }

    fn outboxes(&self) -> MutexGuard<'_, HashMap<u64, Outbox>> {
        self.outboxes.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn enter(&self, character_id: u64, outbox: Outbox) {
        self.outboxes().insert(character_id, outbox);
    }

    pub fn leave(&self, character_id: u64) {
        self.outboxes().remove(&character_id);
    }

    pub fn is_in_game(&self, character_id: u64) -> bool {
        self.outboxes().contains_key(&character_id)
    }

    /// Hands a letter already in the database to its recipient, if it is in the game.
    pub fn deliver(&self, letter: Letter) {
        if let Some(outbox) = self.outboxes().get(&letter.recipient_id) {
            // A closed connection: the letter is in the database.
            drop(outbox.send(Mail::Letter(Box::new(letter))));
        }
    }

    pub(crate) fn set_orders(&self, orders: mpsc::Receiver<Posting>) {
        *self.orders.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(orders);
    }

    pub(crate) fn take_orders(&self) -> Option<mpsc::Receiver<Posting>> {
        self.orders.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take()
    }
}

impl Players {
    /// `MailManager.IsTargetMailBoxInRange`: whether a player sees this mailbox and is close enough to use it.
    pub fn is_at_mailbox(&self, game: &GameData, guid: u32, unit: u32) -> bool {
        let range = game.game_formulas.get(&FORMULA_RANGE).map_or(0.0, |f| f.datafloat0);
        self.is_near(guid, unit, entity_type::MAIL_BOX, range)
    }
}

/// An item as it is in a letter: nowhere.
pub fn enclosed(item: NewItem) -> NewItem {
    NewItem { location: LOCATION_NONE, bag_index: 0, ..item }
}

/// The items of the inventory bag a letter asks for: none if one is not there, or is listed twice.
pub fn attached(inventory: &Inventory, ids: &[u64]) -> Option<Vec<NewItem>> {
    let mut seen = BTreeSet::new();
    ids.iter()
        .filter(|&&id| id != 0)
        .map(|&id| {
            let item = inventory.find(id).filter(|item| item.location == location::INVENTORY)?;
            seen.insert(id).then_some(*item)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::{CurrencyEntry, GameFormula, ItemEntry};
    use chrono::NaiveDate;
    use starcore_protocol::message::Packet;

    fn at(day: u32, hour: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap().and_hms_opt(hour, 0, 0).unwrap()
    }

    fn letter(id: u64) -> Letter {
        Letter {
            id,
            recipient_id: 2,
            sender_id: 1,
            subject: "Hello".into(),
            create_time: at(1, 12),
            ..Default::default()
        }
    }

    fn credits(id: u64, amount: u64) -> Letter {
        Letter { currency_type: 1, currency_amount: amount, ..letter(id) }
    }

    fn item(id: u64) -> NewItem {
        NewItem { id, item_id: 200, stack_count: 3, charges: 1, ..Default::default() }
    }

    #[test]
    fn what_a_letter_holds_and_where_it_can_go() {
        let gift_letter = credits(1, 50);
        assert_eq!((gift(&gift_letter), price(&gift_letter), is_full(&gift_letter)), (50, 0, true));
        let taken = Letter { settled: true, ..gift_letter.clone() };
        assert_eq!((gift(&taken), is_full(&taken)), (0, false));
        let sale = Letter { cash_on_delivery: true, items: vec![item(9)], ..gift_letter.clone() };
        assert_eq!((gift(&sale), price(&sale), is_full(&sale)), (0, 50, true));
        assert_eq!(price(&Letter { settled: true, ..sale.clone() }), 0, "paid");
        assert!(!is_full(&Letter { items: vec![], ..sale.clone() }), "what it asks for is not in it");

        assert!(is_returnable(&gift_letter));
        assert!(!is_returnable(&Letter { flags: mail_flags::NOT_RETURNABLE as u8, ..letter(1) }));
        assert!(!is_returnable(&Letter { sender_type: sender_type::GM as u8, ..letter(1) }));
        assert!(!is_returnable(&Letter { sender_id: 0, ..letter(1) }));

        let sale = Letter { flags: mail_flags::IS_READ as u8, delivery_speed: delivery_speed::DAY, ..sale };
        let back = returned(&sale, &format!("Returned: {}", "é".repeat(MAX_SUBJECT)), at(5, 0));
        assert_eq!((back.id, back.recipient_id, back.sender_id), (1, 1, 1), "the sender stays, as in NexusForever");
        assert_eq!(back.subject.chars().count(), MAX_SUBJECT);
        assert_eq!((u32::from(back.flags), delivery(&back)), (mail_flags::NOT_RETURNABLE, at(5, 0)));
        assert_eq!((gift(&back), price(&back), back.items.len()), (0, 0, 1), "its items come back freely");
        assert_eq!(gift(&returned(&gift_letter, "", at(5, 0))), 50);
    }

    #[test]
    fn letters_cost_their_delivery_and_items() {
        let mut game = GameData::default();
        let formula =
            |dataint0, dataint01, datafloat01| GameFormula { dataint0, dataint01, datafloat01, ..Default::default() };
        game.game_formulas = HashMap::from([
            (860, formula(50, 0, 0.0)),
            (861, formula(1000, 0, 0.0625)),
            (862, formula(100, 200, 0.0)),
            (863, formula(50, 50, 0.0)),
        ]);
        let worth = ItemEntry { sell_price: [(1, 1000), (0, 0)], ..Default::default() };
        game.items = HashMap::from([(200, worth), (201, ItemEntry { sell_price: [(15, 1000), (0, 0)], ..worth })]);
        let items = [item(1), NewItem { item_id: 201, ..item(2) }];
        for speed in 0..3 {
            assert_eq!(cost(&game, speed, &[]), Some(50), "without items the speed costs nothing more");
        }
        assert_eq!(cost(&game, 0, &items), Some(1062), "a share of what they sell for in credits");
        assert_eq!(cost(&game, 1, &items), Some(500));
        assert_eq!(cost(&game, 2, &items), Some(150));
        assert_eq!(cost(&game, 3, &items), None);
        assert_eq!(cost(&game, 3, &[]), None);
    }

    #[test]
    fn items_of_a_command_make_stacks() {
        let mut game = GameData::default();
        let potion = ItemEntry { max_stack_count: 20, ..Default::default() };
        game.items = HashMap::from([(200, potion), (100, ItemEntry { max_stack_count: 1, ..potion })]);
        assert_eq!(stacks(&game, &[(200, 45), (100, 2)]), Ok(vec![(200, 20), (200, 20), (200, 5), (100, 1), (100, 1)]));
        assert_eq!(stacks(&game, &[(200, 1), (7, 1)]), Err(7));
        assert_eq!(stacks(&game, &[(100, u32::MAX)]).unwrap().len(), MAX_ATTACHMENTS + 1, "enough to refuse it");
    }

    #[test]
    fn letters_come_and_go_in_time() {
        let hour = Letter { delivery_speed: delivery_speed::HOUR, ..credits(2, 5) };
        let mut mailbox = Mailbox::new(vec![letter(1), hour]);
        let now = at(1, 12);
        let sent = decode(&mailbox.available(1, now));
        assert!(sent.new_mail);
        assert_eq!(sent.mails.iter().map(|m| m.mail_id).collect::<Vec<_>>(), [1]);
        assert!(mailbox.get(1).is_some() && mailbox.get(2).is_none(), "not there yet");
        assert!(!mailbox.has_news(now));
        assert_eq!(mailbox.next_event(), Some(at(1, 13)));
        assert!(mailbox.has_news(at(1, 13)));
        let sent = decode(&mailbox.available(1, at(1, 13)));
        assert_eq!(sent.mails.len(), 2, "the whole list");

        // The first is empty, and stays; the credits of the other return.
        let end = at(1, 13) + Duration::days(DAYS_KEPT);
        assert_eq!(mailbox.next_event(), Some(end));
        assert!(mailbox.over(end - Duration::seconds(1)).is_empty());
        assert_eq!(mailbox.over(end).iter().map(|l| l.id).collect::<Vec<_>>(), [2]);
        mailbox.pause(end + Duration::seconds(60));
        assert_eq!(mailbox.next_event(), Some(end + Duration::seconds(60)));
        mailbox.remove(2);
        assert_eq!((mailbox.next_event(), mailbox.get(2)), (None, None));
    }

    fn decode(packet: &[u8]) -> ServerMailAvailable {
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        Packet { opcode, payload: packet[2..].to_vec(), encrypted: false }.decode_server().unwrap()
    }

    #[test]
    fn the_client_sees_what_it_can_take_and_how_long_it_has() {
        let sale = Letter { cash_on_delivery: true, items: vec![item(9)], ..credits(1, 50) };
        let seen = entry(&sale, 7, at(2, 0));
        assert_eq!((seen.currency_type, seen.currency_amount, seen.cash_on_delivery), (0, 0, 50));
        assert_eq!(seen.expiry_days, 29.5);
        assert_eq!(seen.sender, Identity { realm_id: 7, id: 1 });
        assert_eq!(
            seen.attachments,
            [MailAttachment { item2_id: 200, stack_count: 3, charges: 1, ..Default::default() }]
        );
        let creature = Letter { sender_type: sender_type::CREATURE as u8, creature_id: 900, ..letter(1) };
        let seen = entry(&creature, 7, at(1, 12));
        assert_eq!((seen.sender, seen.from_creature_id, seen.expiry_days), (Identity::default(), 900, 30.0));

        let later = at(1, 12) + Duration::days(100);
        let read = mail_flags::IS_READ as u8;
        let left = |letter: &Letter| entry(letter, 7, later).expiry_days;
        assert_eq!(left(&sale), 0.0, "returns");
        assert_eq!(left(&Letter { flags: read, ..letter(1) }), 0.0, "deleted");
        assert_eq!(left(&letter(1)), 1.0, "never read: stays");
        assert_eq!(left(&Letter { flags: mail_flags::NOT_RETURNABLE as u8, ..sale }), 1.0, "cannot return: stays");
        assert_eq!(left(&Letter { flags: read | mail_flags::NO_EXPIRY as u8, ..letter(1) }), 1.0);
    }

    #[test]
    fn credits_fit_under_the_cap() {
        let credits = CurrencyEntry { cap: 100, ..Default::default() };
        let game = GameData { currencies: HashMap::from([(1, credits)]), ..Default::default() };
        let wallet = crate::currency::Wallet::default();
        assert!(wallet.has_room_for(&game, 1, 100));
        assert!(!wallet.has_room_for(&game, 1, 101));
        assert!(!wallet.has_room_for(&game, 2, 1), "no such currency");
    }

    #[test]
    fn only_the_inventory_bag_gives_items() {
        let game = crate::inventory::tests::game();
        let bagged = |id, bag_index| NewItem { location: location::INVENTORY, bag_index, ..item(id) };
        let worn = NewItem { location: location::EQUIPPED, ..item(3) };
        let inventory = Inventory::load(&game, &[bagged(1, 0), bagged(2, 4), worn]);
        assert_eq!(attached(&inventory, &[2, 0, 1, 0]), Some(vec![bagged(2, 4), bagged(1, 0)]));
        assert_eq!(attached(&inventory, &[0; 10]), Some(vec![]));
        assert_eq!(attached(&inventory, &[1, 1]), None, "twice");
        assert_eq!(attached(&inventory, &[3]), None, "worn");
        assert_eq!(attached(&inventory, &[8]), None, "somebody else's");
    }
}
