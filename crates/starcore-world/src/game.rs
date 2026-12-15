//! A character in the game: entering it (`ClientCharacterSelect`), what its client sends while there (movement,
//! chat, commands, inventory, loot and vendors, logout), and leaving it, which saves where it is.
//!
//! StarCore saves a character when it leaves the game (logout, disconnection, server stop): position, rotation,
//! world and zone, play time, level, experience and rested experience, items, currencies, quests, `isOnline` and
//! `lastOnline`.
//! NexusForever also saves every few minutes; StarCore also saves when items or credits go through the mail
//! ([`crate::mailing`]). Health is not saved: a character comes back alive.

use crate::chatting;
use crate::equipment::Outcome;
use crate::friending;
use crate::game_data::GameData;
use crate::grouping;
use crate::guilding;
use crate::inventory::{Creation, location};
use crate::mail::{self, Mailbox};
use crate::mailing;
use crate::player::{Found, PlayerState, entry_messages, packet};
use crate::players::{Arrival, LOCAL_CHAT_RANGE, Movement};
use crate::questing::{self, QuestCommand};
use crate::session::{Connection, Session, SessionError, World};
use crate::spell::{charge_messages, player_unit};
use crate::trade;
use crate::vendor::OpenVendor;
use crate::xp::{Gain, MAX_LEVEL, Progress, rest_xp_at_login};
use chrono::Utc;
use starcore_command::{Action, Context as CommandContext, Output};
use starcore_database::rbac::permission;
use starcore_database::{AuthStore, CharacterPosition, CharacterStore, DbError, LogoutSave};
use starcore_locale::tr;
use starcore_protocol::Opcode;
use starcore_protocol::message::Packet;
use starcore_protocol::messages::chat::{
    Channel, ChatFormat, ChatFormatModel, ClientChat, ServerChat, ServerChatAccept, ServerChatResult,
};
use starcore_protocol::messages::combat::ClientEntitySelect;
use starcore_protocol::messages::entity::ClientEntityCommand;
use starcore_protocol::messages::item::{ClientItemDelete, ClientItemMove, ClientItemSplit, reason};
use starcore_protocol::messages::loot::ClientLootItem;
use starcore_protocol::messages::player::{
    ClientEnteredWorld, ClientLogoutRequest, ClientResurrectAccept, ServerLogout, ServerLogoutUpdate,
    ServerPlayerEnteredWorld, exp_reason,
};
use starcore_protocol::messages::quest::{
    ClientActivateUnit, ClientActivateUnitCast, ClientCommunicatorAction, ClientQuestAbandon, ClientQuestAccept,
    ClientQuestComplete, ClientQuestRetry, ClientQuestSetIgnore, ClientQuestSetTracked,
};
use starcore_protocol::messages::spell::{ClientCastSpell, ClientCastSpellContinuous, ClientSpellStopCast};
use starcore_protocol::messages::vendor::{
    ClientBuybackItemFromVendor, ClientEntityInteract, ClientVendorPurchase, ClientVendorSell,
};
use starcore_protocol::messages::world::{CharacterSelectResult, ServerCharacterSelectFail};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};

/// `ChatChannelType` values.
pub mod channel {
    pub const SYSTEM: u16 = 2;
    pub const DEBUG: u16 = 3;
    pub const SAY: u16 = 4;
    pub const YELL: u16 = 5;
    pub const WHISPER: u16 = 6;
    pub const PARTY: u16 = 7;
    pub const EMOTE: u16 = 8;
    pub const ZONE: u16 = 9;
    pub const TRADE: u16 = 11;
    pub const GUILD: u16 = 15;
    pub const GUILD_OFFICER: u16 = 16;
    pub const SOCIETY: u16 = 17;
    pub const CUSTOM: u16 = 18;
    pub const REALM: u16 = 25;
    pub const WAR_PARTY: u16 = 29;
    pub const WAR_PARTY_OFFICER: u16 = 30;
    pub const INSTANCE: u16 = 32;
    pub const NEXUS: u16 = 33;
    pub const ACCOUNT_WHISPER: u16 = 34;
    pub const COMMUNITY: u16 = 47;
}

/// `ChatResult.InvalidMessageText`.
const CHAT_RESULT_INVALID_MESSAGE_TEXT: u8 = 17;
/// The client's logout countdown (`ClientRequestLogoutHandler`), unless the account may log out at once.
const LOGOUT_DELAY: Duration = Duration::from_secs(30);
/// The client confirms when its own countdown ends, which starts after the server's: this only absorbs rounding.
const LOGOUT_GRACE: Duration = Duration::from_millis(250);
/// What starts a chat line that is a command (`ClientChatHandler.CommandPrefix`).
const COMMAND_PREFIX: char = '!';

/// A character in the game, as its connection knows it.
#[derive(Debug)]
pub struct InGame {
    pub guid: u32,
    pub player: PlayerState,
    since: Instant,
    /// When the logout countdown started, and how long it lasts.
    logout: Option<(Instant, Duration)>,
    /// The vendor it talked to last (`Player.SelectedVendorInfo`).
    pub vendor: Option<OpenVendor>,
    /// The zone it last stood in while a quest wanted it to go somewhere.
    pub quest_zone: Option<u32>,
    /// The zone it last stood in, for `/who` and the zone channel.
    pub social_zone: Option<u16>,
    /// Its letters.
    pub mailbox: Mailbox,
}

/// A chat line of the system channel (`GlobalChatManager.SendMessage`, the command context's `SendText`).
pub fn chat_line(channel_type: u16, from_name: &str, text: &str, unit_id: u32) -> ServerChat {
    ServerChat {
        channel: Channel { channel_type, chat_id: 0 },
        from_name: from_name.into(),
        text: text.into(),
        unit_id: unit_id.into(),
        ..Default::default()
    }
}

/// `CharacterSelectHandler` and `Player.OnAddToMap`: the character enters the world it was saved in.
pub async fn enter<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
    character_id: u64,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let Some(account) = session.account.as_ref() else { return Ok(()) };
    let refuse = |result| ServerCharacterSelectFail { result };
    // NexusForever: the account is locked while one of its characters is still in the world.
    if world.players.account_in_game(account.id) {
        return connection.send(&refuse(CharacterSelectResult::FailedCharacterInWorld)).await;
    }
    let Some(details) = world.characters.character_details(account.id, character_id).await? else {
        return connection.send(&refuse(CharacterSelectResult::Failed)).await;
    };
    let world_id = details.character.world_id;
    if !world.game.world_assets.contains_key(&world_id.into()) {
        // NexusForever throws here.
        tracing::warn!(character = character_id, world = world_id, "character in an unknown world");
        return connection.send(&refuse(CharacterSelectResult::Failed)).await;
    }
    world.load_world(world_id).await?;
    world.characters.set_online(character_id).await?;
    let (saved_rest, last_online) = (details.rest_bonus_xp, details.last_online);
    let mut player = PlayerState::new(&world.game, &world.base_properties, details, &world.ids);
    player.rest_bonus_xp = rest_xp_at_login(&world.game, player.level, world_id, saved_rest, last_online, Utc::now());
    // Nothing below fails: from here the character is in the game until `leave`.
    let mut mailbox = mailing::enter(world, character_id, session.outbox.clone()).await?;
    // `GuildManager.OnLogin`: the entity shows the character's guilds from the start.
    let guilds = guilding::enter(world, &mut player, session.outbox.clone());
    let character = &player.details.character;
    let unit = player_unit(&world.game, &player.spells);
    // `CharacterSpell.InitialiseAbilityCharges`, as the spells load: before anything else.
    let charges = charge_messages(&unit);
    let (guid, own_entity) = world.players.enter(Arrival {
        account_id: account.id,
        character_id,
        world_id,
        path: character.active_path,
        entity: player.entity(0, world.config.realm_id),
        movement: Movement::new(character.location, player.details.rotation),
        outbox: session.outbox.clone(),
        unit,
    });
    tracing::info!(character = character_id, name = %character.name, guid, world = world_id, "entering the world");
    let found = Found {
        buybacks: world.players.buybacks(character_id),
        mail: mailbox.available(world.config.realm_id, mail::now()),
    };
    let mut messages = entry_messages(&player, account, &world.game, guid, Utc::now(), world.config.day_length, found);
    messages.before_entities.splice(0..0, charges);
    // `Player.OnLogin`: the message of the day, the guilds, then the matching queue's status, already there.
    let mut at = messages.after_entities.len().saturating_sub(1);
    if !world.config.motd.is_empty() {
        let motd = packet(&chat_line(channel::REALM, "MOTD", &world.config.motd, 0));
        messages.after_entities.insert(at, motd);
        at += 1;
    }
    messages.after_entities.splice(at..at, guilds);
    world.players.set_virtual_wanted(guid, player.quests.virtual_items_wanted(&world.game.quests));
    let mut in_game = InGame {
        guid,
        player,
        since: Instant::now(),
        logout: None,
        vendor: None,
        quest_zone: None,
        social_zone: None,
        mailbox,
    };
    // NexusForever's chat server answers the login once the character is in the world.
    let channels = chatting::enter(world, &mut in_game, session.outbox.clone()).await;
    let friends = friending::enter(world, account, &in_game, session.outbox.clone());
    session.game = Some(in_game);
    connection.send_packets(&messages.before_entities).await?;
    connection.send_packets(&own_entity).await?;
    connection.send_packets(&messages.after_entities).await?;
    connection.send_packets(&friends).await?;
    connection.send_packets(&channels).await?;
    if let Some(in_game) = &session.game {
        grouping::enter(world, in_game, session.outbox.clone());
    }
    // `Player.OnAddToMap`: a character saved dead (by NexusForever) dies again, and leaves its ghost.
    world.players.die_if_dead(&world.game, guid);
    Ok(())
}

/// A packet from a client whose character is in the game.
pub async fn handle<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
    packet: &Packet,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let (Some(account), Some(in_game)) = (session.account.as_ref(), session.game.as_mut()) else { return Ok(()) };
    let guid = in_game.guid;
    // Combat changes health and shields in the world.
    if let Some(vitals) = world.players.vitals(guid) {
        in_game.player.set_vitals(vitals);
    }
    match packet.known_opcode() {
        Some(Opcode::ClientEnteredWorld) => {
            let (entered, _) = packet.decode::<ClientEnteredWorld>()?;
            // NexusForever then sends the commands of the entities that need synchronising: none so far.
            tracing::debug!(zone = entered.world_zone_id, "entered the world");
            connection.send(&ServerPlayerEnteredWorld).await?;
            // StarCore: the communicator calls now due ring once the world is loaded.
            let calls = in_game.player.communicator_calls(&world.game);
            questing::send(connection, world, in_game, calls).await?;
        }
        Some(Opcode::ClientEntityCommand) => {
            let (command, _) = packet.decode::<ClientEntityCommand>()?;
            world.players.moved(guid, &command.commands.0);
            questing::moved(connection, world, in_game).await?;
            chatting::moved(connection, world, in_game).await?;
        }
        Some(Opcode::ClientQuestAccept) => {
            let (request, _) = packet.decode::<ClientQuestAccept>()?;
            questing::accept(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientQuestComplete) => {
            let (request, _) = packet.decode::<ClientQuestComplete>()?;
            let signature = account.data.permissions.contains(&permission::SIGNATURE);
            questing::complete(connection, world, in_game, signature, request).await?;
        }
        Some(Opcode::ClientQuestAbandon) => {
            let (request, _) = packet.decode::<ClientQuestAbandon>()?;
            questing::abandon(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientQuestRetry) => {
            let (request, _) = packet.decode::<ClientQuestRetry>()?;
            questing::retry(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientQuestSetIgnore) => {
            let (request, _) = packet.decode::<ClientQuestSetIgnore>()?;
            questing::ignore(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientQuestSetTracked) => {
            let (request, _) = packet.decode::<ClientQuestSetTracked>()?;
            questing::track(in_game, request);
        }
        Some(Opcode::ClientCommunicatorAction) => {
            let (action, _) = packet.decode::<ClientCommunicatorAction>()?;
            // NexusForever has no handler for it.
            tracing::debug!(quest = action.quest_id, engaged = action.engaged, "communicator action");
        }
        Some(Opcode::ClientActivateUnitCast) => {
            let (request, _) = packet.decode::<ClientActivateUnitCast>()?;
            questing::activate(connection, world, in_game, request.unit_id).await?;
        }
        Some(Opcode::ClientActivateUnit) => {
            let (request, _) = packet.decode::<ClientActivateUnit>()?;
            questing::activate(connection, world, in_game, request.unit_id).await?;
        }
        Some(Opcode::ClientChat) => {
            let (chat, _) = packet.decode::<ClientChat>()?;
            let name = in_game.player.name().to_owned();
            if let Some(line) = chat.message.strip_prefix(COMMAND_PREFIX) {
                connection
                    .send(&ServerChatAccept {
                        sender_name: name,
                        chat_message_id: chat.chat_message_id,
                        ..Default::default()
                    })
                    .await?;
                if let Some(commands) = &world.commands {
                    let context = CommandContext {
                        permissions: &account.data.permissions,
                        language: world.config.language,
                        player: true,
                    };
                    let mut output = commands.execute(context, line).await;
                    tracing::info!(account = account.id, command = %output.path, "command typed in the game");
                    let signature = account.data.permissions.contains(&permission::SIGNATURE);
                    for action in std::mem::take(&mut output.actions) {
                        command_action(connection, world, in_game, signature, action, &mut output).await?;
                    }
                    for line in &output.lines {
                        let from = if line.error { "Error" } else { "" };
                        for text in line.text.trim().lines() {
                            connection.send(&chat_line(channel::SYSTEM, from, text, guid)).await?;
                        }
                    }
                }
                return Ok(());
            }
            if !chatting::text(connection, world, in_game, chat.clone()).await? {
                local_chat(connection, world, account.is_game_master(), in_game, chat).await?;
            }
        }
        Some(opcode) if chatting::OPCODES.contains(&opcode) => {
            chatting::handle(connection, world, in_game, packet).await?
        }
        Some(opcode) if grouping::OPCODES.contains(&opcode) => grouping::handle(world, in_game, packet)?,
        Some(opcode) if guilding::OPCODES.contains(&opcode) => {
            guilding::handle(connection, world, in_game, packet).await?
        }
        Some(opcode) if mailing::OPCODES.contains(&opcode) => {
            mailing::handle(connection, world, in_game, packet).await?
        }
        Some(opcode) if friending::OPCODES.contains(&opcode) => {
            friending::handle(connection, world, in_game, packet).await?
        }
        Some(Opcode::ClientCastSpell) => {
            let (cast, _) = packet.decode::<ClientCastSpell>()?;
            cast_ability(world, in_game, cast.bag_index);
        }
        Some(Opcode::ClientCastSpellContinuous) => {
            let (cast, _) = packet.decode::<ClientCastSpellContinuous>()?;
            // `CharacterSpell.Cast(buttonPressed)`: holding the button does not cast again yet.
            if cast.button_pressed {
                cast_ability(world, in_game, cast.bag_index);
            }
        }
        Some(Opcode::ClientSpellStopCast) => {
            let (stop, _) = packet.decode::<ClientSpellStopCast>()?;
            // The client only sends cancelled and interrupted; NexusForever cancels either way.
            world.players.cancel_cast(guid, stop.server_unique_id);
        }
        Some(Opcode::ClientResurrectAccept) => {
            let (accept, _) = packet.decode::<ClientResurrectAccept>()?;
            world.players.resurrect(&world.game, guid, accept.rez_type);
        }
        Some(Opcode::ClientEntitySelect) => {
            let (select, _) = packet.decode::<ClientEntitySelect>()?;
            world.players.select(guid, (select.guid > 0).then_some(select.guid));
        }
        Some(Opcode::ClientItemMove) => {
            let (request, _) = packet.decode::<ClientItemMove>()?;
            let outcome = in_game.player.move_item(&world.game, guid, request.from, request.to);
            deliver(connection, world, in_game, outcome).await?;
        }
        Some(Opcode::ClientItemSplit) => {
            let (request, _) = packet.decode::<ClientItemSplit>()?;
            let outcome = in_game.player.split_item(
                &world.game,
                &world.ids,
                guid,
                request.item_guid,
                request.location,
                request.count,
            );
            deliver(connection, world, in_game, outcome).await?;
        }
        Some(Opcode::ClientItemDelete) => {
            let (request, _) = packet.decode::<ClientItemDelete>()?;
            let outcome = in_game.player.delete_item(&world.game, guid, request.from);
            deliver(connection, world, in_game, outcome).await?;
        }
        Some(Opcode::ClientLootItem) => {
            let (request, _) = packet.decode::<ClientLootItem>()?;
            trade::loot_item(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientLootVacuum) => trade::loot_vacuum(connection, world, in_game).await?,
        Some(Opcode::ClientEntityInteract) => {
            let (request, _) = packet.decode::<ClientEntityInteract>()?;
            trade::interact(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientVendorPurchase) => {
            let (request, _) = packet.decode::<ClientVendorPurchase>()?;
            trade::purchase(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientSellItemToVendor) => {
            let (request, _) = packet.decode::<ClientVendorSell>()?;
            trade::sell(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientBuybackItemFromVendor) => {
            let (request, _) = packet.decode::<ClientBuybackItemFromVendor>()?;
            trade::buy_back(connection, world, in_game, request).await?;
        }
        Some(Opcode::ClientLogoutRequest) => {
            let (request, _) = packet.decode::<ClientLogoutRequest>()?;
            if !request.initiated {
                in_game.logout = None;
            } else if in_game.logout.is_none() {
                let delay = if account.data.permissions.contains(&permission::INSTANT_LOGOUT) {
                    Duration::ZERO
                } else {
                    LOGOUT_DELAY
                };
                in_game.logout = Some((Instant::now(), delay));
                connection
                    .send(&ServerLogoutUpdate {
                        time_till_logout: u32::try_from(delay.as_millis()).unwrap_or(u32::MAX),
                        ..Default::default()
                    })
                    .await?;
            }
        }
        Some(Opcode::ClientLogoutConfirm) => {
            let ready = in_game.logout.is_some_and(|(start, delay)| start.elapsed() + LOGOUT_GRACE >= delay);
            if !ready {
                // NexusForever throws: the countdown has not ended.
                tracing::debug!("logout confirmed before the end of the countdown");
                return Ok(());
            }
            connection.send(&ServerLogout { requested: true, reason: 0 }).await?;
            if let Some(in_game) = session.game.take() {
                leave(world, in_game).await?;
            }
        }
        _ => tracing::debug!(opcode = format_args!("0x{:04X}", packet.opcode), "ignoring packet in game"),
    }
    Ok(())
}

/// A cast from the action bar: the ability item in that slot of the ability book (`ClientCastSpellHandler`). The
/// target the client names is ignored, as NexusForever does.
fn cast_ability<A, C>(world: &World<A, C>, in_game: &InGame, bag_index: u16)
where
    A: AuthStore,
    C: CharacterStore,
{
    let item = in_game.player.ability_items.iter().find(|item| item.location.bag_index == u32::from(bag_index));
    let Some(item) = item else {
        // NexusForever logs an invalid packet.
        tracing::debug!(bag_index, "cast from an empty ability slot");
        return;
    };
    world.players.cast_ability(&world.game, in_game.guid, item.item2_id);
}

/// Carries out what a command asked for the player who typed it.
async fn command_action<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    signature: bool,
    action: Action,
    output: &mut Output,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    match action {
        Action::ItemAdd { item_id, quantity, charges } => {
            // NexusForever throws for an unknown item: the command fails.
            if !world.game.items.contains_key(&item_id) {
                output.error(tr!(output.language, "item-unknown"));
                return Ok(());
            }
            let creation =
                Creation { bag: location::INVENTORY, item_id, count: quantity, charges, reason: reason::CHEAT };
            let outcome = in_game.player.create_item(&world.game, &world.ids, in_game.guid, creation);
            tracing::info!(character = in_game.player.details.character.id, item_id, quantity, "item added by command");
            deliver(connection, world, in_game, outcome).await
        }
        Action::CharacterXp { amount } => {
            if in_game.player.level >= MAX_LEVEL {
                output.info(tr!(output.language, "character-max-level"));
                return Ok(());
            }
            let gain = Gain { earned: amount, reason: exp_reason::CHEAT, signature, target: 0 };
            let progress = in_game.player.grant_xp(&world.game, &world.ids, in_game.guid, gain);
            tracing::info!(character = in_game.player.details.character.id, amount, "experience added by command");
            advance(connection, world, in_game, progress).await
        }
        Action::CharacterLevel { level } => {
            if level <= in_game.player.level || level > MAX_LEVEL {
                output.info(tr!(output.language, "character-level-invalid"));
                return Ok(());
            }
            let progress = in_game.player.set_level(&world.game, &world.ids, in_game.guid, level);
            tracing::info!(character = in_game.player.details.character.id, level, "level set by command");
            advance(connection, world, in_game, progress).await
        }
        Action::CurrencyAdd { currency, amount } => {
            let known = u8::try_from(currency).ok().filter(|_| world.game.currencies.contains_key(&currency));
            let Some(currency) = known else {
                output.info(tr!(output.language, "currency-unknown"));
                return Ok(());
            };
            let outcome = in_game.player.add_currency(&world.game, currency, u64::from(amount), true);
            tracing::info!(
                character = in_game.player.details.character.id,
                currency,
                amount,
                "currency added by command"
            );
            deliver(connection, world, in_game, outcome).await
        }
        Action::QuestList => questing::command(connection, world, in_game, QuestCommand::List, output).await,
        Action::QuestAdd { quest_id } => {
            questing::command(connection, world, in_game, QuestCommand::Add { quest_id }, output).await
        }
        Action::QuestAchieve { quest_id } => {
            let command = QuestCommand::Achieve { quest_id, index: None };
            questing::command(connection, world, in_game, command, output).await
        }
        Action::QuestAchieveObjective { quest_id, index } => {
            let command = QuestCommand::Achieve { quest_id, index: Some(index) };
            questing::command(connection, world, in_game, command, output).await
        }
        Action::QuestObjective { kind, data, progress } => {
            let command = QuestCommand::Objective { kind, data, progress };
            questing::command(connection, world, in_game, command, output).await
        }
        Action::QuestKill { creature_id, quantity } => {
            let command = QuestCommand::Kill { creature_id, quantity };
            questing::command(connection, world, in_game, command, output).await
        }
    }
}

/// A creature the character helped kill: experience (StarCore's own reward, see [`crate::xp::kill_xp`]), then its
/// quests' kill objectives.
pub async fn killed<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
    xp: u32,
    creature: u32,
    creature_id: u32,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let (Some(account), Some(in_game)) = (session.account.as_ref(), session.game.as_mut()) else { return Ok(()) };
    if xp > 0 {
        let signature = account.data.permissions.contains(&permission::SIGNATURE);
        let gain = Gain { earned: xp, reason: exp_reason::KILL_CREATURE, signature, target: creature };
        let progress = in_game.player.grant_xp(&world.game, &world.ids, in_game.guid, gain);
        advance(connection, world, in_game, progress).await?;
    }
    if creature_id != 0 {
        questing::killed(connection, world, in_game, creature_id, 1).await?;
    }
    Ok(())
}

/// Quests under way whose time is up fail.
pub async fn quest_timers<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let Some(in_game) = session.game.as_mut() else { return Ok(()) };
    questing::timers(connection, world, in_game).await
}

/// Sends what gaining experience sends: to the client, then to those who see the player, who also get its new entity;
/// the world learns the new spells. A new level may bring communicator calls.
pub(crate) async fn advance<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    progress: Progress,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    connection.send_packets(&progress.to_self).await?;
    if !progress.spells.is_empty() {
        world.players.learn_spells(&world.game, in_game.guid, &progress.spells);
    }
    if progress.levelled {
        world.social.level(in_game.player.details.character.id, in_game.player.level);
        let level = u8::try_from(in_game.player.level).unwrap_or(u8::MAX);
        world.friends.level(in_game.player.details.character.id, level);
        world.guilds.level(in_game.player.details.character.id, in_game.player.level);
        let entity = in_game.player.entity(0, world.config.realm_id);
        world.players.update(in_game.guid, entity, progress.to_others);
        let calls = in_game.player.communicator_calls(&world.game);
        questing::send(connection, world, in_game, calls).await?;
    }
    Ok(())
}

/// Sends what an inventory operation sends: to the client, then to those who see the player, who also get its new
/// entity when they see it next.
pub(crate) async fn deliver<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &InGame,
    outcome: Outcome,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    connection.send_packets(&outcome.to_self).await?;
    if outcome.entity_changed || !outcome.to_others.is_empty() {
        let entity = in_game.player.entity(0, world.config.realm_id);
        world.players.update(in_game.guid, entity, outcome.to_others);
    }
    Ok(())
}

/// `GlobalChatManager.HandleClientChat`: say, yell and emote reach the players around.
async fn local_chat<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    gm: bool,
    in_game: &InGame,
    chat: ClientChat,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let guid = in_game.guid;
    if !matches!(chat.channel.channel_type, channel::SAY | channel::YELL | channel::EMOTE) {
        // The shared channels went to the social side; to the rest NexusForever answers this.
        tracing::debug!(channel = chat.channel.channel_type, "chat channel not handled");
        return connection.send(&chat_line(channel::DEBUG, "GlobalChatManager", "Currently not implemented", 0)).await;
    }
    if !world.game.names.is_chat_valid(&chat.message) {
        let result = ServerChatResult {
            channel: chat.channel,
            chat_result: CHAT_RESULT_INVALID_MESSAGE_TEXT,
            ..Default::default()
        };
        return connection.send(&result).await;
    }
    let name = in_game.player.name().to_owned();
    let message = ServerChat {
        channel: chat.channel,
        gm,
        from_name: name.clone(),
        text: chat.message,
        formats: local_formats(&in_game.player, chat.formats),
        unit_id: guid.into(),
        ..Default::default()
    };
    // StarCore: those who ignore the character do not hear it.
    let speaker = in_game.player.details.character.id;
    world.players.talk(guid, LOCAL_CHAT_RANGE, packet(&message), |listener| world.social.ignored(listener, speaker));
    connection
        .send(&ServerChatAccept {
            sender_name: name,
            unit_id: guid,
            gm,
            chat_message_id: chat.chat_message_id,
            ..Default::default()
        })
        .await
}

/// `ChatFormatManager.ToLocal`: a linked item of the player's becomes its item id; a link to an item it does not
/// have is dropped (NexusForever fails on it).
pub(crate) fn local_formats(player: &PlayerState, formats: Vec<ChatFormat>) -> Vec<ChatFormat> {
    formats
        .into_iter()
        .filter_map(|ChatFormat { start_index, stop_index, model }| {
            let model = match model {
                ChatFormatModel::ItemGuid { item_guid } => {
                    let item = player.inventory.find(item_guid)?;
                    ChatFormatModel::ItemId { item2_id: item.item_id }
                }
                model => model,
            };
            Some(ChatFormat { start_index, stop_index, model })
        })
        .collect()
}

/// Takes the character out of the game and saves where it is.
pub async fn leave<A, C>(world: &World<A, C>, in_game: InGame) -> Result<(), DbError>
where
    A: AuthStore,
    C: CharacterStore,
{
    chatting::leave(world, &in_game);
    friending::leave(world, &in_game);
    grouping::leave(world, &in_game);
    guilding::leave(world, &in_game);
    mailing::leave(world, &in_game);
    let Some((world_id, movement)) = world.players.leave(in_game.guid) else { return Ok(()) };
    let details = &in_game.player.details;
    let save = save(&world.game, &world.maps, &in_game.player, world_id, &movement, in_game.since.elapsed()).await;
    world.characters.save_logout(details.character.id, &save).await?;
    tracing::info!(
        character = details.character.id,
        world = world_id,
        zone = save.position.world_zone_id,
        items_created = save.items.created.len(),
        items_changed = save.items.changed.len(),
        items_deleted = save.items.deleted.len(),
        quests_saved = save.quests.saved.len(),
        quests_deleted = save.quests.deleted.len(),
        "left the world"
    );
    Ok(())
}

/// What the database would hold of a character in the game, saved now with the state of `player`.
pub(crate) async fn current_save<A, C>(world: &World<A, C>, in_game: &InGame, player: &PlayerState) -> LogoutSave {
    let (world_id, movement) = world.players.position(in_game.guid).unwrap_or_else(|| {
        let character = &player.details.character;
        (character.world_id, Movement::new(character.location, player.details.rotation))
    });
    save(&world.game, &world.maps, player, world_id, &movement, in_game.since.elapsed()).await
}

async fn save(
    game: &GameData,
    maps: &crate::maps::Maps,
    player: &PlayerState,
    world_id: u16,
    movement: &Movement,
    played: Duration,
) -> LogoutSave {
    let details = &player.details;
    // The zone under the character; where the map has none, the zone it had.
    let zone = maps
        .zone(game, world_id, movement.position)
        .await
        .and_then(|zone| u16::try_from(zone).ok())
        .unwrap_or(details.world_zone_id);
    let played = u32::try_from(played.as_secs()).unwrap_or(u32::MAX);
    LogoutSave {
        position: CharacterPosition {
            world_id,
            world_zone_id: zone,
            location: movement.position,
            rotation: movement.rotation,
        },
        time_played_total: details.time_played_total.saturating_add(played),
        time_played_level: details.time_played_level.saturating_add(played),
        last_online: Utc::now().naive_utc(),
        items: player.inventory.changes(),
        level: player.level,
        total_xp: player.total_xp,
        rest_bonus_xp: player.rest_bonus_xp,
        currencies: player.wallet.saved(),
        quests: player.quests.changes(Instant::now()),
    }
}
