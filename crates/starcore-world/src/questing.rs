//! What a character in the game does with quests, as its connection handles it: taking, handing in, abandoning,
//! retrying, ignoring and tracking them (`ClientQuest*`), activating objects (`ClientActivateUnit*`), the zone it walks
//! into, the time limits, and the `quest` commands. The quest log is the character's ([`crate::quest`]); the world
//! only knows which virtual items its quests want, for the loot of the creatures it kills.

use crate::game::{InGame, advance, channel, chat_line, deliver};
use crate::quest::{QuestOutcome, Refused};
use crate::quest_data::objective_type;
use crate::session::{Connection, SessionError, World};
use chrono::Utc;
use starcore_command::Output;
use starcore_database::{AuthStore, CharacterStore};
use starcore_locale::tr;
use starcore_protocol::messages::chat::{ChatFormat, ChatFormatModel};
use starcore_protocol::messages::quest::{
    ClientQuestAbandon, ClientQuestAccept, ClientQuestComplete, ClientQuestRetry, ClientQuestSetIgnore,
    ClientQuestSetTracked,
};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite};

/// Sends what the quests sent, then tells the world which virtual items they now want.
pub(crate) async fn send<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &InGame,
    messages: Vec<Vec<u8>>,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    connection.send_packets(&messages).await?;
    world.players.set_virtual_wanted(in_game.guid, in_game.player.quests.virtual_items_wanted(&world.game.quests));
    Ok(())
}

/// Sends what a quest operation did: its items and currencies (and the player's entity to those who see it), then
/// what its experience changed. A refusal is where NexusForever throws: nothing is answered.
async fn conclude<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    quest_id: u16,
    result: Result<QuestOutcome, Refused>,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    match result {
        Ok(QuestOutcome { outcome, progress }) => {
            // A quest taken counts the zone the character stands in at its next move.
            in_game.quest_zone = None;
            deliver(connection, world, in_game, outcome).await?;
            advance(connection, world, in_game, progress).await?;
            send(connection, world, in_game, Vec::new()).await
        }
        Err(reason) => {
            tracing::debug!(quest = quest_id, reason, "quest request refused");
            Ok(())
        }
    }
}

/// Messages of an operation that changes only the log, or a refusal.
async fn conclude_log<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &InGame,
    quest_id: u16,
    result: Result<Vec<Vec<u8>>, Refused>,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    match result {
        Ok(messages) => send(connection, world, in_game, messages).await,
        Err(reason) => {
            tracing::debug!(quest = quest_id, reason, "quest request refused");
            Ok(())
        }
    }
}

/// `ClientQuestAccept`: from a quest giver in sight, a call or an item.
pub(crate) async fn accept<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientQuestAccept,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let seen = world.players.seen_creatures(in_game.guid);
    let now = Utc::now().naive_utc();
    let (game, ids, guid) = (&world.game, &world.ids, in_game.guid);
    let result =
        in_game.player.accept_quest(game, ids, guid, request.quest_id, Some(request.item_location), &seen, now);
    conclude(connection, world, in_game, request.quest_id, result).await
}

/// `ClientQuestRetry`.
pub(crate) async fn retry<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientQuestRetry,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let seen = world.players.seen_creatures(in_game.guid);
    let now = Utc::now().naive_utc();
    let result = in_game.player.retry_quest(&world.game, &world.ids, in_game.guid, request.quest_id, &seen, now);
    conclude(connection, world, in_game, request.quest_id, result).await
}

/// `ClientQuestComplete`: to a quest receiver in sight, or through the communicator.
pub(crate) async fn complete<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    signature: bool,
    request: ClientQuestComplete,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let seen = world.players.seen_creatures(in_game.guid);
    let now = Utc::now().naive_utc();
    let asked = (request.quest_id, request.reward_selection, request.is_communicator_msg);
    let result = in_game.player.complete_quest(&world.game, &world.ids, in_game.guid, asked, &seen, signature, now);
    conclude(connection, world, in_game, request.quest_id, result).await
}

/// `ClientQuestAbandon`.
pub(crate) async fn abandon<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientQuestAbandon,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let result = in_game.player.abandon_quest(&world.game, request.quest_id);
    conclude_log(connection, world, in_game, request.quest_id, result).await
}

/// `ClientQuestSetIgnore`.
pub(crate) async fn ignore<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientQuestSetIgnore,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let result = in_game.player.ignore_quest(&world.game, request.quest_id, request.ignore);
    conclude_log(connection, world, in_game, request.quest_id, result).await
}

/// `ClientQuestSetTracked`.
pub(crate) fn track(in_game: &mut InGame, request: ClientQuestSetTracked) {
    if let Err(reason) = in_game.player.track_quest(request.quest_id, request.tracked) {
        tracing::debug!(quest = request.quest_id, reason, "quest request refused");
    }
}

/// `ClientActivateUnitCast` and `ClientActivateUnit`: an object in sight activated.
pub(crate) async fn activate<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    unit_id: u32,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let Some((creature_id, checklist)) = world.players.creature_in_sight(in_game.guid, unit_id) else {
        // NexusForever throws.
        tracing::debug!(unit = unit_id, "activation of an entity out of sight");
        return Ok(());
    };
    let messages = in_game.player.quest_activate(&world.game, creature_id, checklist);
    send(connection, world, in_game, messages).await
}

/// The kill objectives of a creature the character helped kill.
pub(crate) async fn killed<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    creature_id: u32,
    quantity: u32,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let messages = in_game.player.quest_kill(&world.game, creature_id, quantity);
    send(connection, world, in_game, messages).await
}

/// `Player.OnZoneUpdate`'s objectives: while a quest asks to go somewhere, each zone the character walks into counts
/// (NexusForever counts a zone as it is entered; StarCore also counts, at the character's first move, the zone it
/// already stood in when it took the quest).
pub(crate) async fn moved<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    if !in_game.player.quests.wants(&world.game.quests, objective_type::ENTER_ZONE) {
        return Ok(());
    }
    let Some((world_id, movement)) = world.players.position(in_game.guid) else { return Ok(()) };
    let Some(zone) = world.maps.zone(&world.game, world_id, movement.position).await else { return Ok(()) };
    if in_game.quest_zone.replace(zone) == Some(zone) {
        return Ok(());
    }
    let messages = in_game.player.quest_event(&world.game, objective_type::ENTER_ZONE, zone, 1);
    send(connection, world, in_game, messages).await
}

/// Quests whose time is up fail.
pub(crate) async fn timers<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let messages = in_game.player.quest_timers(&world.game, Instant::now());
    send(connection, world, in_game, messages).await
}

/// The `quest` commands, for the player who typed them.
pub(crate) async fn command<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    action: QuestCommand,
    output: &mut Output,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let language = output.language;
    let game = &world.game;
    let known = |id: u32| u16::try_from(id).ok().filter(|id| game.quests.entries.contains_key(id));
    let character = in_game.player.details.character.id;
    match action {
        QuestCommand::List => {
            let guid = in_game.guid;
            let name = in_game.player.name().to_owned();
            let header = format!(
                "{}\n{}",
                tr!(language, "quest-list-header", name = name),
                tr!(language, "quest-list-separator")
            );
            for text in header.lines() {
                connection.send(&chat_line(channel::SYSTEM, "", text, guid)).await?;
            }
            let ids: Vec<u16> = in_game.player.quests.active().map(|q| q.id).collect();
            for id in ids {
                // `ChatMessageBuilder.AppendQuest`: the client shows the quest's name in place of `[Q]`.
                let text = format!("({id}) [Q]");
                let end = text.len() as u16;
                let mut line = chat_line(channel::SYSTEM, "", &text, guid);
                line.formats = vec![ChatFormat {
                    start_index: end - 3,
                    stop_index: end,
                    model: ChatFormatModel::QuestId { quest2_id: id },
                }];
                connection.send(&line).await?;
            }
        }
        QuestCommand::Add { quest_id } => {
            let Some(id) = known(quest_id) else {
                output.info(tr!(language, "quest-invalid", id = quest_id.to_string()));
                return Ok(());
            };
            let result = in_game.player.add_quest_by_command(game, &world.ids, in_game.guid, id);
            if result.is_err() {
                output.info(tr!(language, "quest-not-taken", id = quest_id.to_string()));
            }
            tracing::info!(character, quest = id, done = result.is_ok(), "quest added by command");
            conclude(connection, world, in_game, id, result).await?;
        }
        QuestCommand::Achieve { quest_id, index } => {
            let Some(id) = known(quest_id) else {
                output.info(tr!(language, "quest-invalid", id = quest_id.to_string()));
                return Ok(());
            };
            let index = index.map(|i| usize::try_from(i).unwrap_or(usize::MAX));
            match in_game.player.achieve_quest(game, id, index) {
                Ok(messages) => {
                    tracing::info!(character, quest = id, ?index, "quest objectives achieved by command");
                    send(connection, world, in_game, messages).await?;
                }
                Err("no such objective") => output.info(tr!(
                    language,
                    "quest-objective-invalid",
                    id = quest_id.to_string(),
                    index = index.unwrap_or_default().to_string()
                )),
                Err(_) => output.info(tr!(language, "quest-not-active", id = quest_id.to_string())),
            }
        }
        QuestCommand::Objective { kind, data, progress } => {
            let messages = in_game.player.quest_event(game, kind, data, progress);
            tracing::info!(character, kind, data, progress, "quest objectives moved on by command");
            send(connection, world, in_game, messages).await?;
        }
        QuestCommand::Kill { creature_id, quantity } => {
            killed(connection, world, in_game, creature_id, quantity).await?;
            tracing::info!(character, creature_id, quantity, "quest kills by command");
            output.info(tr!(
                language,
                "quest-killed",
                quantity = quantity.to_string(),
                creature = creature_id.to_string()
            ));
        }
    }
    Ok(())
}

/// The `quest` commands' actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuestCommand {
    List,
    Add {
        quest_id: u32,
    },
    /// Every objective, or the one at `index`.
    Achieve {
        quest_id: u32,
        index: Option<u32>,
    },
    Objective {
        kind: u32,
        data: u32,
        progress: u32,
    },
    Kill {
        creature_id: u32,
        quantity: u32,
    },
}
