//! What a client in the game does with the mail ([`crate::mail`]): sending, reading, taking, paying, returning and
//! deleting letters; the letters that arrive or whose time is over while it plays; and the world's own task, which
//! posts the letters of the `send` commands and returns those of absent characters.

use crate::equipment::Outcome;
use crate::game::{self, InGame};
use crate::mail::{self, DAYS_KEPT, MAX_MESSAGE, MAX_SUBJECT, Mailbox};
use crate::player::{PlayerState, packet};
use crate::session::{Connection, Session, SessionError, World};
use chrono::{Duration, NaiveDateTime};
use starcore_command::{LetterOrder, LetterRefusal, Posting};
use starcore_database::{AuthStore, CharacterStore, DbError, Letter, MailWrite, NewItem};
use starcore_locale::tr;
use starcore_protocol::Opcode;
use starcore_protocol::message::Packet;
use starcore_protocol::messages::mail::{
    ClientMailDelete, ClientMailOpen, ClientMailPayCod, ClientMailReturn, ClientMailSend,
    ClientMailTakeAllFromSelection, ClientMailTakeAttachment, ClientMailTakeCash, MAX_ATTACHMENTS, ServerMailResult,
    ServerMailTakeAttachment, ServerMailUnavailable, action, delivery_speed, mail_error, mail_flags, sender_type,
};
use starcore_protocol::messages::vendor::currency;
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

/// The opcodes [`handle`] answers.
pub const OPCODES: [Opcode; 8] = [
    Opcode::ClientMailSend,
    Opcode::ClientMailOpen,
    Opcode::ClientMailTakeAttachment,
    Opcode::ClientMailTakeCash,
    Opcode::ClientMailTakeAllFromSelection,
    Opcode::ClientMailPayCod,
    Opcode::ClientMailReturn,
    Opcode::ClientMailDelete,
];

/// How often the letters of the characters who are not in the game are looked at.
const SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3600);

/// How long what is due waits after the database failed.
const PAUSE_SECONDS: i64 = 60;

/// The character is about to enter the game: its letters. From then on those sent to it reach its connection.
pub(crate) async fn enter<A, C: CharacterStore>(
    world: &World<A, C>,
    character_id: u64,
    outbox: crate::players::Outbox,
) -> Result<Mailbox, DbError> {
    // No letter changes hands meanwhile: each is either read here or sent to the outbox.
    let _gate = world.post.gate().await;
    let letters = world.characters.letters(character_id).await?;
    world.post.enter(character_id, outbox);
    Ok(Mailbox::new(letters))
}

/// The character leaves the game.
pub(crate) fn leave<A, C>(world: &World<A, C>, in_game: &InGame) {
    world.post.leave(in_game.player.details.character.id);
}

/// A letter was sent to the character.
pub(crate) async fn arrived<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
    letter: Letter,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Some(in_game) = session.game.as_mut() else { return Ok(()) };
    // For the character this connection played before: it is in the database.
    if letter.recipient_id == in_game.player.details.character.id {
        in_game.mailbox.put(letter);
        news(connection, world, in_game).await?;
    }
    Ok(())
}

/// Tells the client of the letters delivered since it last heard of them.
async fn news<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let now = mail::now();
    if in_game.mailbox.has_news(now) {
        let letters = in_game.mailbox.available(world.config.realm_id, now);
        connection.send_packet(&letters).await?;
    }
    Ok(())
}

/// Letters are due: those on their way arrive, those whose time is over return to their sender.
pub(crate) async fn timers<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    C: CharacterStore,
{
    let Some(in_game) = session.game.as_mut() else { return Ok(()) };
    news(connection, world, in_game).await?;
    for letter in in_game.mailbox.over(mail::now()) {
        match give_back(world, &letter).await {
            Ok(true) => {
                tracing::info!(letter = letter.id, to = letter.sender_id, "letter returned: its time is over");
                in_game.mailbox.remove(letter.id);
                connection.send(&ServerMailUnavailable { mail_id: letter.id }).await?;
            }
            // Its sender is gone: it stays.
            Ok(false) => {
                let kept = Letter { flags: letter.flags | mail_flags::NOT_RETURNABLE as u8, ..letter };
                match world.characters.save_mail(None, &[update(&kept)]).await {
                    Ok(()) => in_game.mailbox.put(kept),
                    Err(error) => pause(in_game, &error),
                }
            }
            Err(error) => pause(in_game, &error),
        }
    }
    Ok(())
}

fn pause(in_game: &mut InGame, error: &DbError) {
    tracing::error!(%error, "letter whose time is over not returned");
    in_game.mailbox.pause(mail::now() + Duration::seconds(PAUSE_SECONDS));
}

/// The flags and payment of a letter, as they are now.
fn update(letter: &Letter) -> MailWrite {
    MailWrite::Update { id: letter.id, recipient_id: letter.recipient_id, flags: letter.flags, settled: letter.settled }
}

/// Returns a letter to its sender; `false` if it no longer exists.
async fn give_back<A, C: CharacterStore>(world: &World<A, C>, letter: &Letter) -> Result<bool, DbError> {
    let _gate = world.post.gate().await;
    if world.characters.character_card(letter.sender_id).await?.is_none() {
        return Ok(false);
    }
    let returned = returned(world, letter);
    let write = MailWrite::Return { from: letter.recipient_id, letter: returned.clone() };
    world.characters.save_mail(None, &[write]).await?;
    world.post.deliver(returned);
    Ok(true)
}

fn returned<A, C>(world: &World<A, C>, letter: &Letter) -> Letter {
    let subject = tr!(world.config.language, "mail-returned", subject = letter.subject.as_str());
    mail::returned(letter, &subject, mail::now())
}

/// A packet of the mail.
pub(crate) async fn handle<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    packet: &Packet,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    // Letters due by now count, whether their timer ran or not.
    news(connection, world, in_game).await?;
    match packet.known_opcode() {
        Some(Opcode::ClientMailSend) => {
            let (request, _) = packet.decode::<ClientMailSend>()?;
            let (outcome, result) = split(send(world, in_game, &request).await);
            game::deliver(connection, world, in_game, outcome).await?;
            connection.send(&ServerMailResult { action: action::SEND, mail_id: 0, result }).await
        }
        Some(Opcode::ClientMailOpen) => {
            let (request, _) = packet.decode::<ClientMailOpen>()?;
            open(world, in_game, &request.mail_ids).await;
            Ok(())
        }
        Some(Opcode::ClientMailTakeAttachment) => {
            let (request, _) = packet.decode::<ClientMailTakeAttachment>()?;
            let ClientMailTakeAttachment { mail_id, index, mailbox_unit_id } = request;
            let (outcome, result) = split(take_item(world, in_game, mail_id, index, mailbox_unit_id).await);
            game::deliver(connection, world, in_game, outcome).await?;
            connection.send(&ServerMailTakeAttachment { mail_id, result, index }).await
        }
        Some(Opcode::ClientMailTakeCash) => {
            let (request, _) = packet.decode::<ClientMailTakeCash>()?;
            let (outcome, result) = split(take_cash(world, in_game, request).await);
            game::deliver(connection, world, in_game, outcome).await?;
            connection.send(&ServerMailResult { action: action::TAKE_CASH, mail_id: request.mail_id, result }).await
        }
        Some(Opcode::ClientMailTakeAllFromSelection) => {
            let (request, _) = packet.decode::<ClientMailTakeAllFromSelection>()?;
            match take_all(world, in_game, &request).await {
                Ok(outcome) => game::deliver(connection, world, in_game, outcome).await,
                Err(result) => {
                    let mail_id = request.mail_ids.first().copied().unwrap_or(0);
                    connection.send(&ServerMailResult { action: action::TAKE_CASH, mail_id, result }).await
                }
            }
        }
        Some(Opcode::ClientMailPayCod) => {
            let (request, _) = packet.decode::<ClientMailPayCod>()?;
            let (outcome, result) = split(pay(world, in_game, request.mail_id).await);
            game::deliver(connection, world, in_game, outcome).await?;
            connection.send(&ServerMailResult { action: action::PAY_COD, mail_id: request.mail_id, result }).await
        }
        Some(Opcode::ClientMailReturn) => {
            let (request, _) = packet.decode::<ClientMailReturn>()?;
            let result = give_up(world, in_game, request.mail_id).await.err().unwrap_or(mail_error::OK);
            if result == mail_error::OK {
                connection.send(&ServerMailUnavailable { mail_id: request.mail_id }).await?;
            }
            // NexusForever answers with the same action as for a letter sent.
            connection.send(&ServerMailResult { action: action::SEND, mail_id: request.mail_id, result }).await
        }
        Some(Opcode::ClientMailDelete) => {
            let (request, _) = packet.decode::<ClientMailDelete>()?;
            for (mail_id, result) in delete(world, in_game, &request.mail_ids).await {
                if result == mail_error::OK {
                    connection.send(&ServerMailUnavailable { mail_id }).await?;
                }
                connection.send(&ServerMailResult { action: action::DELETE, mail_id, result }).await?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// What to send, and the result code to send after it.
fn split(result: Result<Outcome, u8>) -> (Outcome, u8) {
    match result {
        Ok(outcome) => (outcome, mail_error::OK),
        Err(code) => (Outcome::default(), code),
    }
}

/// Writes changes of the mail with the character as `player` would leave it, and makes it so once they are written.
async fn commit<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    in_game: &mut InGame,
    mut player: PlayerState,
    writes: &[MailWrite],
) -> Result<(), DbError> {
    let save = game::current_save(world, in_game, &player).await;
    world.characters.save_mail(Some((player.details.character.id, &save)), writes).await?;
    player.inventory.saved();
    in_game.player = player;
    Ok(())
}

/// `MailManager.SendMail`.
async fn send<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    in_game: &mut InGame,
    request: &ClientMailSend,
) -> Result<Outcome, u8> {
    let failed = |error: DbError| {
        tracing::error!(%error, "letter not sent");
        mail_error::FAILED_TO_CREATE
    };
    let sender_id = in_game.player.details.character.id;
    let recipient = world.characters.character_card_by_name(&request.name).await.map_err(failed)?;
    let recipient_id = recipient.ok_or(mail_error::CANNOT_FIND_PLAYER)?.id;
    if recipient_id == sender_id {
        return Err(mail_error::CANNOT_MAIL_SELF);
    }
    if world.social.ignored(recipient_id, sender_id) {
        return Err(mail_error::SQUELCHED);
    }
    if request.subject.chars().count() > MAX_SUBJECT || request.message.chars().count() > MAX_MESSAGE {
        return Err(mail_error::INVALID_TEXT);
    }
    let cash_on_delivery = request.cash_on_delivery > 0;
    if cash_on_delivery && request.credits_sent > 0 {
        return Err(mail_error::CANNOT_HAVE_COD_AND_GIFT);
    }
    let with_items = request.items.iter().any(|&id| id != 0);
    if cash_on_delivery && !with_items {
        return Err(mail_error::FAILED_TO_CREATE);
    }
    if with_items && !world.players.is_at_mailbox(&world.game, in_game.guid, request.mailbox_unit_id) {
        return Err(mail_error::MAIL_BOX_OUT_OF_RANGE);
    }
    let items = mail::attached(&in_game.player.inventory, &request.items).ok_or(mail_error::INVALID_INVENTORY_SLOT)?;
    let cost = mail::cost(&world.game, request.delivery_speed, &items).ok_or(mail_error::INVALID_DELIVERY_SPEED)?;
    let total = cost.checked_add(request.credits_sent).ok_or(mail_error::INSUFFICIENT_FUNDS)?;
    if !in_game.player.wallet.can_afford(currency::CREDITS, total) {
        return Err(mail_error::INSUFFICIENT_FUNDS);
    }

    let mut player = in_game.player.clone();
    let mut outcome = Outcome::default();
    let mut letter = Letter {
        id: world.post.next_id(),
        recipient_id,
        sender_type: sender_type::PLAYER as u8,
        sender_id,
        subject: request.subject.clone(),
        message: request.message.clone(),
        currency_type: currency::CREDITS,
        currency_amount: if cash_on_delivery { request.cash_on_delivery } else { request.credits_sent },
        cash_on_delivery,
        delivery_speed: request.delivery_speed,
        create_time: mail::now(),
        ..Default::default()
    };
    for item in &items {
        let (event, item) = player.inventory.take_out(item.id).ok_or(mail_error::INVALID_INVENTORY_SLOT)?;
        outcome.to_self.append(&mut player.apply(&world.game, in_game.guid, vec![event]).to_self);
        letter.items.push(mail::enclosed(item));
    }
    outcome.to_self.append(&mut player.wallet.subtract(currency::CREDITS, cost));
    outcome.to_self.append(&mut player.wallet.subtract(currency::CREDITS, request.credits_sent));

    let _gate = world.post.gate().await;
    commit(world, in_game, player, &[MailWrite::Create(letter.clone())]).await.map_err(failed)?;
    tracing::info!(
        letter = letter.id,
        from = sender_id,
        to = recipient_id,
        items = items.len(),
        credits = letter.currency_amount,
        cash_on_delivery,
        "letter sent"
    );
    world.post.deliver(letter);
    Ok(outcome)
}

/// `MailManager.MailMarkAsRead`: nothing is answered.
async fn open<A, C: CharacterStore>(world: &World<A, C>, in_game: &mut InGame, ids: &[u64]) {
    let ids: BTreeSet<u64> = ids.iter().copied().collect();
    let read: Vec<Letter> = ids
        .into_iter()
        .filter_map(|id| in_game.mailbox.get(id))
        .filter(|letter| u32::from(letter.flags) & mail_flags::IS_READ == 0)
        .map(|letter| Letter { flags: letter.flags | mail_flags::IS_READ as u8, ..letter.clone() })
        .collect();
    if read.is_empty() {
        return;
    }
    let writes: Vec<MailWrite> = read.iter().map(update).collect();
    match world.characters.save_mail(None, &writes).await {
        Ok(()) => read.into_iter().for_each(|letter| in_game.mailbox.put(letter)),
        Err(error) => tracing::error!(%error, "letters not marked as read"),
    }
}

/// Moves an item out of a letter, into the inventory bag.
fn unpack<A, C>(
    world: &World<A, C>,
    guid: u32,
    player: &mut PlayerState,
    letter: &mut Letter,
    index: usize,
    writes: &mut Vec<MailWrite>,
) -> Result<Vec<Vec<u8>>, u8> {
    let item = *letter.items.get(index).ok_or(mail_error::NO_ATTACHMENT)?;
    let events = player.inventory.put_in(item).ok_or(mail_error::ITEM_INVENTORY_FULL)?;
    letter.items.remove(index);
    letter.flags |= mail_flags::NOT_RETURNABLE as u8;
    writes.push(MailWrite::TakeItem { id: letter.id, recipient_id: letter.recipient_id, item_id: item.id });
    Ok(player.apply(&world.game, guid, events).to_self)
}

/// Takes the credits of a letter.
fn collect<A, C>(world: &World<A, C>, player: &mut PlayerState, letter: &mut Letter) -> Result<Vec<Vec<u8>>, u8> {
    let amount = mail::gift(letter);
    if amount == 0 {
        return Err(mail_error::NO_ATTACHMENT);
    }
    if !player.wallet.has_room_for(&world.game, letter.currency_type, amount) {
        return Err(mail_error::BUSY);
    }
    letter.settled = true;
    letter.flags |= mail_flags::NOT_RETURNABLE as u8;
    Ok(player.wallet.add(&world.game, letter.currency_type, amount, false))
}

/// `MailManager.MailTakeAttachment`.
async fn take_item<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    in_game: &mut InGame,
    id: u64,
    index: u32,
    mailbox: u32,
) -> Result<Outcome, u8> {
    let mut letter = in_game.mailbox.get(id).ok_or(mail_error::DOES_NOT_EXIST)?.clone();
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    if index >= letter.items.len() {
        return Err(mail_error::NO_ATTACHMENT);
    }
    if !world.players.is_at_mailbox(&world.game, in_game.guid, mailbox) {
        return Err(mail_error::MAIL_BOX_OUT_OF_RANGE);
    }
    if mail::price(&letter) > 0 {
        return Err(mail_error::INSUFFICIENT_FUNDS);
    }
    let mut player = in_game.player.clone();
    let mut writes = Vec::new();
    let to_self = unpack(world, in_game.guid, &mut player, &mut letter, index, &mut writes)?;
    writes.push(update(&letter));
    take(world, in_game, player, vec![letter], &writes).await?;
    Ok(Outcome { to_self, ..Default::default() })
}

/// `MailManager.MailTakeCash`.
async fn take_cash<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientMailTakeCash,
) -> Result<Outcome, u8> {
    let mut letter = in_game.mailbox.get(request.mail_id).ok_or(mail_error::DOES_NOT_EXIST)?.clone();
    if mail::gift(&letter) == 0 {
        return Err(mail_error::NO_ATTACHMENT);
    }
    if !world.players.is_at_mailbox(&world.game, in_game.guid, request.mailbox_unit_id) {
        return Err(mail_error::MAIL_BOX_OUT_OF_RANGE);
    }
    let mut player = in_game.player.clone();
    let to_self = collect(world, &mut player, &mut letter)?;
    let writes = [update(&letter)];
    take(world, in_game, player, vec![letter], &writes).await?;
    Ok(Outcome { to_self, ..Default::default() })
}

/// Everything that can be taken from the letters selected, until the inventory is full: each thing taken is answered
/// as if it had been asked for alone. Letters that ask for payment are left as they are.
async fn take_all<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    in_game: &mut InGame,
    request: &ClientMailTakeAllFromSelection,
) -> Result<Outcome, u8> {
    if !world.players.is_at_mailbox(&world.game, in_game.guid, request.mailbox_unit_id) {
        return Err(mail_error::MAIL_BOX_OUT_OF_RANGE);
    }
    let mut player = in_game.player.clone();
    let (mut to_self, mut writes, mut changed) = (Vec::new(), Vec::new(), Vec::new());
    let mut full = false;
    let mut seen = BTreeSet::new();
    for &id in request.mail_ids.iter().filter(|&&id| seen.insert(id)) {
        let Some(letter) = in_game.mailbox.get(id).filter(|letter| mail::price(letter) == 0) else { continue };
        let mut emptied = letter.clone();
        if let Ok(mut messages) = collect(world, &mut player, &mut emptied) {
            to_self.append(&mut messages);
            let result = ServerMailResult { action: action::TAKE_CASH, mail_id: id, result: mail_error::OK };
            to_self.push(packet(&result));
        }
        while !full && !emptied.items.is_empty() {
            // The first of those left, each time.
            let result = match unpack(world, in_game.guid, &mut player, &mut emptied, 0, &mut writes) {
                Ok(mut messages) => {
                    to_self.append(&mut messages);
                    mail_error::OK
                }
                Err(code) => {
                    full = true;
                    code
                }
            };
            to_self.push(packet(&ServerMailTakeAttachment { mail_id: id, result, index: 0 }));
        }
        if emptied != *letter {
            writes.push(update(&emptied));
            changed.push(emptied);
        }
    }
    if !changed.is_empty() {
        take(world, in_game, player, changed, &writes).await?;
    }
    Ok(Outcome { to_self, ..Default::default() })
}

/// Writes what was taken from letters with the character who took it.
async fn take<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    in_game: &mut InGame,
    player: PlayerState,
    letters: Vec<Letter>,
    writes: &[MailWrite],
) -> Result<(), u8> {
    commit(world, in_game, player, writes).await.map_err(|error| {
        tracing::error!(%error, "nothing taken from the letters");
        mail_error::BUSY
    })?;
    for letter in letters {
        tracing::info!(letter = letter.id, by = letter.recipient_id, items_left = letter.items.len(), "letter emptied");
        in_game.mailbox.put(letter);
    }
    Ok(())
}

/// `MailManager.MailPayCod`: what the letter asks for goes to its sender in a letter of its own, and the items can be
/// taken.
async fn pay<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    in_game: &mut InGame,
    id: u64,
) -> Result<Outcome, u8> {
    let failed = |error: DbError| {
        tracing::error!(%error, "letter not paid");
        mail_error::BUSY
    };
    let mut letter = in_game.mailbox.get(id).ok_or(mail_error::DOES_NOT_EXIST)?.clone();
    let price = mail::price(&letter);
    if price == 0 {
        // Already paid, or it asks for nothing.
        return Err(if letter.cash_on_delivery { mail_error::BUSY } else { mail_error::NO_ATTACHMENT });
    }
    if !in_game.player.wallet.can_afford(currency::CREDITS, price) {
        return Err(mail_error::INSUFFICIENT_FUNDS);
    }
    let _gate = world.post.gate().await;
    if world.characters.character_card(letter.sender_id).await.map_err(failed)?.is_none() {
        return Err(mail_error::CANNOT_FIND_PLAYER);
    }
    letter.settled = true;
    letter.flags |= mail_flags::NOT_RETURNABLE as u8;
    let subject = tr!(world.config.language, "mail-cash-from", subject = letter.subject.as_str());
    let payment = Letter {
        id: world.post.next_id(),
        recipient_id: letter.sender_id,
        sender_type: sender_type::PLAYER as u8,
        sender_id: letter.recipient_id,
        subject: mail::shortened(&subject),
        currency_type: currency::CREDITS,
        currency_amount: price,
        // What was bought stays bought.
        flags: mail_flags::NOT_RETURNABLE as u8,
        delivery_speed: delivery_speed::INSTANT,
        create_time: mail::now(),
        ..Default::default()
    };
    let mut player = in_game.player.clone();
    let to_self = player.wallet.subtract(currency::CREDITS, price);
    commit(world, in_game, player, &[update(&letter), MailWrite::Create(payment.clone())]).await.map_err(failed)?;
    tracing::info!(letter = id, by = letter.recipient_id, to = letter.sender_id, credits = price, "letter paid");
    world.post.deliver(payment);
    in_game.mailbox.put(letter);
    Ok(Outcome { to_self, ..Default::default() })
}

/// `MailManager.ReturnMail`.
async fn give_up<A, C: CharacterStore>(world: &World<A, C>, in_game: &mut InGame, id: u64) -> Result<(), u8> {
    let letter = in_game.mailbox.get(id).ok_or(mail_error::DOES_NOT_EXIST)?;
    if !mail::is_returnable(letter) {
        return Err(mail_error::CANNOT_RETURN);
    }
    match give_back(world, letter).await {
        Ok(true) => {
            tracing::info!(letter = id, by = letter.recipient_id, to = letter.sender_id, "letter returned");
            in_game.mailbox.remove(id);
            Ok(())
        }
        Ok(false) => Err(mail_error::CANNOT_RETURN),
        Err(error) => {
            tracing::error!(%error, "letter not returned");
            Err(mail_error::BUSY)
        }
    }
}

/// `MailManager.MailDelete`, for each letter: the result codes by letter id.
async fn delete<A, C: CharacterStore>(world: &World<A, C>, in_game: &mut InGame, ids: &[u64]) -> Vec<(u64, u8)> {
    let recipient_id = in_game.player.details.character.id;
    let mut seen = BTreeSet::new();
    let mut results: Vec<(u64, u8)> = ids
        .iter()
        .filter(|&&id| seen.insert(id))
        .map(|&id| match in_game.mailbox.get(id) {
            None => (id, mail_error::DOES_NOT_EXIST),
            Some(letter) if mail::is_full(letter) => (id, mail_error::CANNOT_DELETE),
            Some(_) => (id, mail_error::OK),
        })
        .collect();
    let gone: Vec<u64> = results.iter().filter(|(_, result)| *result == mail_error::OK).map(|(id, _)| *id).collect();
    if gone.is_empty() {
        return results;
    }
    let writes: Vec<MailWrite> = gone.iter().map(|&id| MailWrite::Delete { id, recipient_id }).collect();
    match world.characters.save_mail(None, &writes).await {
        Ok(()) => gone.iter().for_each(|&id| in_game.mailbox.remove(id)),
        Err(error) => {
            tracing::error!(%error, "letters not deleted");
            results
                .iter_mut()
                .filter(|(_, result)| *result == mail_error::OK)
                .for_each(|(_, result)| *result = mail_error::CANNOT_DELETE);
        }
    }
    results
}

// ---------------------------------------------------------------- the world's own task

/// Posts the letters of the `send` commands, and looks at those of absent characters at startup, then every hour,
/// until `shutdown` is cancelled.
pub(crate) async fn run<A: AuthStore, C: CharacterStore>(world: Arc<World<A, C>>, shutdown: CancellationToken) {
    let mut orders = world.post.take_orders();
    let mut interval = tokio::time::interval(SWEEP_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            _ = interval.tick() => match sweep(&world, mail::now()).await {
                Ok((0, 0)) => {}
                Ok((returned, deleted)) => tracing::info!(returned, deleted, "letters whose time is over"),
                Err(error) => tracing::error!(%error, "letters whose time is over not looked at"),
            },
            Posting { order, answer } = next(&mut orders) => {
                let result = post(&world, order).await;
                // The command gave up waiting: its letter is posted all the same.
                drop(answer.send(result));
            }
        }
    }
}

/// The next order; never, without a counter or once it is closed.
async fn next(orders: &mut Option<mpsc::Receiver<Posting>>) -> Posting {
    if let Some(open) = orders {
        if let Some(posting) = open.recv().await {
            return posting;
        }
        *orders = None;
    }
    std::future::pending().await
}

/// Returns or deletes the letters of absent characters whose time is over at `now`: how many of each. Those of the
/// characters in the game are their connections' business ([`timers`]).
async fn sweep<A, C: CharacterStore>(world: &World<A, C>, now: NaiveDateTime) -> Result<(usize, usize), DbError> {
    let before = now - Duration::days(DAYS_KEPT);
    let (mut last, mut returns, mut deletions) = (0, 0, 0);
    loop {
        // Held from reading to writing: nobody enters the game and touches these letters meanwhile.
        let _gate = world.post.gate().await;
        let letters = world.characters.expired_letters(before, last).await?;
        let Some(letter) = letters.last() else { return Ok((returns, deletions)) };
        last = letter.id;
        let (mut writes, mut back) = (Vec::new(), Vec::new());
        for letter in letters.iter().filter(|letter| !world.post.is_in_game(letter.recipient_id)) {
            if mail::is_full(letter) {
                let returned = returned(world, letter);
                writes.push(MailWrite::Return { from: letter.recipient_id, letter: returned.clone() });
                back.push(returned);
            } else {
                writes.push(MailWrite::Delete { id: letter.id, recipient_id: letter.recipient_id });
            }
        }
        if writes.is_empty() {
            continue;
        }
        world.characters.save_mail(None, &writes).await?;
        returns += back.len();
        deletions += writes.len() - back.len();
        back.into_iter().for_each(|letter| world.post.deliver(letter));
    }
}

/// A letter from a game master, with what the command asked for. It cannot be returned.
async fn post<A, C: CharacterStore>(world: &World<A, C>, order: LetterOrder) -> Result<String, LetterRefusal> {
    let failed = |error: DbError| {
        tracing::error!(%error, "letter of a command not sent");
        LetterRefusal::Failed
    };
    if order.subject.chars().count() > MAX_SUBJECT || order.message.chars().count() > MAX_MESSAGE {
        return Err(LetterRefusal::TextTooLong);
    }
    let stacks = mail::stacks(&world.game, &order.items).map_err(LetterRefusal::UnknownItem)?;
    if stacks.len() > MAX_ATTACHMENTS {
        return Err(LetterRefusal::TooManyItems);
    }
    let recipient = world.characters.character_card_by_name(&order.recipient).await.map_err(failed)?;
    let recipient = recipient.ok_or(LetterRefusal::NoCharacter)?;
    let items = stacks.into_iter().map(|(item_id, stack_count)| {
        mail::enclosed(NewItem {
            id: world.ids.next_item(),
            item_id,
            stack_count,
            // As `item add` without charges.
            charges: 1,
            durability: 1.0,
            ..Default::default()
        })
    });
    let letter = Letter {
        id: world.post.next_id(),
        recipient_id: recipient.id,
        sender_type: sender_type::GM as u8,
        subject: order.subject,
        message: order.message,
        currency_type: currency::CREDITS,
        currency_amount: order.credits,
        flags: mail_flags::NOT_RETURNABLE as u8,
        delivery_speed: delivery_speed::INSTANT,
        create_time: mail::now(),
        items: items.collect(),
        ..Default::default()
    };
    let _gate = world.post.gate().await;
    world.characters.save_mail(None, &[MailWrite::Create(letter.clone())]).await.map_err(failed)?;
    world.post.deliver(letter);
    Ok(recipient.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GameData;
    use crate::game_data::ItemEntry;
    use crate::session::WorldConfig;
    use starcore_command::letter_counter;
    use starcore_database::{CharacterSummary, MemoryAuthStore, MemoryCharacterStore};
    use starcore_locale::Language;
    use std::collections::HashMap;

    /// Characters 1 to 4, of which 4 was deleted; potions in stacks of 20.
    async fn world() -> (World<MemoryAuthStore, MemoryCharacterStore>, MemoryCharacterStore) {
        let characters = MemoryCharacterStore::new();
        for (id, name) in [(1, "Nova"), (2, "Vega"), (3, "Lyra"), (4, "Atria")] {
            characters.add_character(CharacterSummary { id, name: name.into(), ..Default::default() });
        }
        characters.mark_deleted(4);
        let potion = ItemEntry { max_stack_count: 20, ..Default::default() };
        let game = GameData { items: HashMap::from([(200, potion)]), ..Default::default() };
        let config = WorldConfig { language: Language::French, ..Default::default() };
        let world = World::new(MemoryAuthStore::new(), characters.clone(), Arc::new(game), config).await.unwrap();
        (world, characters)
    }

    /// A letter from character 1 with 50 credits, whose time is over.
    fn old(id: u64, recipient_id: u64) -> Letter {
        Letter {
            id,
            recipient_id,
            sender_id: 1,
            subject: "Bonjour".into(),
            currency_type: currency::CREDITS,
            currency_amount: 50,
            create_time: mail::now() - Duration::days(DAYS_KEPT) - Duration::minutes(1),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn letters_of_absent_characters_return_or_go_when_their_time_is_over() {
        let (world, characters) = world().await;
        let read = mail_flags::IS_READ as u8;
        let letters = [
            old(1, 2),
            Letter { flags: read, currency_amount: 0, ..old(2, 2) },
            Letter { currency_amount: 0, ..old(3, 2) },
            // It took a day to arrive: it has almost one left.
            Letter { delivery_speed: delivery_speed::DAY, ..old(4, 2) },
            Letter { sender_id: 4, ..old(5, 2) },
            Letter { flags: mail_flags::NOT_RETURNABLE as u8, ..old(6, 2) },
            // Its character plays: its connection sees to it.
            old(7, 3),
        ];
        letters.iter().for_each(|letter| characters.add_letter(letter.clone()));
        let (outbox, _inbox) = mpsc::unbounded_channel();
        let mut mailbox = enter(&world, 3, outbox).await.unwrap();
        mailbox.available(1, mail::now());
        assert_eq!(mailbox.over(mail::now()), [letters[6].clone()]);
        // The sender plays too: it hears of what comes back.
        let (outbox, mut inbox) = mpsc::unbounded_channel();
        enter(&world, 1, outbox).await.unwrap();

        assert_eq!(sweep(&world, mail::now()).await.unwrap(), (1, 1));
        let left = characters.all_letters();
        assert_eq!(
            left.iter().map(|l| (l.id, l.recipient_id)).collect::<Vec<_>>(),
            [(1, 1), (3, 2), (4, 2), (5, 2), (6, 2), (7, 3)]
        );
        assert_eq!((left[0].subject.as_str(), left[0].currency_amount), ("Retour : Bonjour", 50));
        assert_eq!(
            left[1..],
            [letters[2].clone(), letters[3].clone(), letters[4].clone(), letters[5].clone(), letters[6].clone()]
        );
        assert_eq!(inbox.try_recv().unwrap(), crate::players::Mail::Letter(Box::new(left[0].clone())));
        assert!(inbox.try_recv().is_err());
        assert_eq!(sweep(&world, mail::now()).await.unwrap(), (0, 0), "nothing twice");

        // What came back stays with its sender.
        let much_later = mail::now() + Duration::days(40);
        world.post.leave(1);
        assert_eq!(sweep(&world, much_later).await.unwrap(), (1, 0), "only the fourth");
        assert_eq!(characters.all_letters()[0].recipient_id, 1);
    }

    #[tokio::test]
    async fn commands_post_letters() {
        let (world, characters) = world().await;
        let order = LetterOrder {
            recipient: "vega".into(),
            subject: "Cadeau".into(),
            message: "Pour toi".into(),
            credits: 500,
            items: vec![(200, 25)],
        };
        assert_eq!(post(&world, order.clone()).await, Ok("Vega".into()));
        let letters = characters.all_letters();
        let [letter] = letters.as_slice() else { panic!("{letters:?}") };
        assert_eq!((letter.id, letter.recipient_id, letter.sender_id, letter.currency_amount), (1, 2, 0, 500));
        assert_eq!(u32::from(letter.sender_type), sender_type::GM);
        assert!(!mail::is_returnable(letter));
        let items: Vec<_> = letter.items.iter().map(|i| (i.id, i.item_id, i.stack_count, i.location)).collect();
        assert_eq!(items, [(1, 200, 20, u16::MAX), (2, 200, 5, u16::MAX)]);

        let refused = |change: fn(&mut LetterOrder)| {
            let mut order = order.clone();
            change(&mut order);
            post(&world, order)
        };
        assert_eq!(refused(|o| o.recipient = "Atria".into()).await, Err(LetterRefusal::NoCharacter), "deleted");
        assert_eq!(refused(|o| o.items = vec![(200, 1), (7, 1)]).await, Err(LetterRefusal::UnknownItem(7)));
        assert_eq!(refused(|o| o.items = vec![(200, 201)]).await, Err(LetterRefusal::TooManyItems));
        assert_eq!(refused(|o| o.subject = "x".repeat(201)).await, Err(LetterRefusal::TextTooLong));
        assert_eq!(refused(|o| o.message = "x".repeat(2001)).await, Err(LetterRefusal::TextTooLong));
        characters.set_mail_fails(true);
        assert_eq!(refused(|_| {}).await, Err(LetterRefusal::Failed));
        assert_eq!(characters.all_letters().len(), 1);
    }

    #[tokio::test]
    async fn the_task_serves_orders_until_the_server_stops() {
        let (world, characters) = world().await;
        characters.add_letter(old(100, 2));
        let (letters, orders) = letter_counter();
        let world = Arc::new(world.with_letter_orders(orders));
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(run(world.clone(), shutdown.clone()));
        let (answer, answered) = tokio::sync::oneshot::channel();
        let order = LetterOrder { recipient: "Lyra".into(), ..Default::default() };
        letters.send(Posting { order, answer }).await.unwrap();
        assert_eq!(answered.await.unwrap(), Ok("Lyra".into()));
        // Without anybody left to order, the task goes on.
        drop(letters);
        let returned = || characters.all_letters().iter().any(|letter| (letter.id, letter.recipient_id) == (100, 1));
        for _ in 0..250 {
            if returned() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(returned(), "looked at as the server starts");
        assert!(!task.is_finished());
        shutdown.cancel();
        task.await.unwrap();
    }
}
