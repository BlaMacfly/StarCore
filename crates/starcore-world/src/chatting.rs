//! What a client in the game sends about whispers, chat channels and `/who`, handed to [`crate::social`]; and what
//! the social side learns of the character: entering and leaving the game, its zone and level.

use crate::game::{InGame, local_formats};
use crate::players::Outbox;
use crate::session::{Connection, SessionError, World};
use crate::social::{Online, is_shared};
use starcore_database::{AuthStore, CharacterStore};
use starcore_protocol::Opcode;
use starcore_protocol::message::Packet;
use starcore_protocol::messages::chat::{
    ClientChat, ClientChatJoin, ClientChatKick, ClientChatLeave, ClientChatList, ClientChatModerator, ClientChatMute,
    ClientChatOwner, ClientChatPassword, ClientChatWhisper,
};
use starcore_protocol::messages::who::ClientWhoRequest;
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite};

/// The opcodes [`handle`] answers.
pub const OPCODES: [Opcode; 10] = [
    Opcode::ClientChatWhisper,
    Opcode::ClientChatJoin,
    Opcode::ClientChatLeave,
    Opcode::ClientChatList,
    Opcode::ClientChatKick,
    Opcode::ClientChatModerator,
    Opcode::ClientChatMute,
    Opcode::ClientChatOwner,
    Opcode::ClientChatPassword,
    Opcode::ClientWhoRequest,
];

/// The character enters the game: what its client must receive about its channels, after the entry messages.
pub(crate) async fn enter<A, C>(world: &World<A, C>, in_game: &mut InGame, outbox: Outbox) -> Vec<Vec<u8>>
where
    A: AuthStore,
    C: CharacterStore,
{
    let zone = zone(world, in_game).await;
    let player = &in_game.player;
    let character = &player.details.character;
    let online = Online {
        guid: in_game.guid,
        name: character.name.clone(),
        faction: character.faction_id,
        race: character.race,
        class: character.class,
        sex: character.sex,
        path: character.active_path,
        level: player.level,
        zone: zone.unwrap_or(player.details.world_zone_id),
        outbox,
    };
    in_game.social_zone = zone;
    let main_zone = zone.map(|zone| world.game.main_zone(zone.into()));
    world.social.login(character.id, online, main_zone)
}

/// The zone under the character, if its map has one there.
async fn zone<A, C>(world: &World<A, C>, in_game: &InGame) -> Option<u16>
where
    A: AuthStore,
    C: CharacterStore,
{
    let (world_id, movement) = world.players.position(in_game.guid)?;
    let zone = world.maps.zone(&world.game, world_id, movement.position).await?;
    u16::try_from(zone).ok()
}

/// The character moved: in another zone, `/who` finds it there and its zone channel follows (StarCore).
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
    let Some(zone) = zone(world, in_game).await else { return Ok(()) };
    if in_game.social_zone.replace(zone) == Some(zone) {
        return Ok(());
    }
    // The friendship side follows the zone too (`PlayerWorldZoneUpdatedHandler`).
    world.friends.zone(in_game.player.details.character.id, zone);
    crate::grouping::zone(world, in_game.player.details.character.id, zone);
    let main_zone = world.game.main_zone(zone.into());
    match world.social.zone(in_game.player.details.character.id, zone, main_zone) {
        Some(change) => connection.send_packets(&[change]).await,
        None => Ok(()),
    }
}

/// A chat line for a channel the social side keeps (party, guild, trade, custom, zone...). Returns false for the
/// other channels.
pub(crate) async fn text<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &InGame,
    chat: ClientChat,
) -> Result<bool, SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    if !is_shared(chat.channel.channel_type) {
        return Ok(false);
    }
    let formats = local_formats(&in_game.player, chat.formats.clone());
    let character_id = in_game.player.details.character.id;
    let sees = |viewer: u32, speaker: u32| world.players.sees(viewer, speaker);
    let answer = world.social.text(character_id, chat, formats, &world.game.names, &sees);
    connection.send_packets(&[answer]).await?;
    Ok(true)
}

/// One of [`OPCODES`].
pub(crate) async fn handle<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &InGame,
    packet: &Packet,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let social = &world.social;
    let names = &world.game.names;
    let character_id = in_game.player.details.character.id;
    let answers = match packet.known_opcode() {
        Some(Opcode::ClientChatWhisper) => {
            let (whisper, _) = packet.decode::<ClientChatWhisper>()?;
            let formats = local_formats(&in_game.player, whisper.formats.clone());
            vec![social.whisper(character_id, whisper, formats)]
        }
        Some(Opcode::ClientChatJoin) => {
            let (join, _) = packet.decode::<ClientChatJoin>()?;
            vec![social.join(character_id, join, names)]
        }
        Some(Opcode::ClientChatLeave) => {
            let (leave, _) = packet.decode::<ClientChatLeave>()?;
            social.leave(character_id, leave.channel)
        }
        Some(Opcode::ClientChatList) => {
            let (list, _) = packet.decode::<ClientChatList>()?;
            social.list(character_id, list.channel)
        }
        Some(Opcode::ClientChatKick) => {
            let (kick, _) = packet.decode::<ClientChatKick>()?;
            social.kick(character_id, kick.channel, &kick.character_name)
        }
        Some(Opcode::ClientChatModerator) => {
            let (request, _) = packet.decode::<ClientChatModerator>()?;
            social.moderator(character_id, request.channel, &request.character_name, request.make_moderator)
        }
        Some(Opcode::ClientChatMute) => {
            let (request, _) = packet.decode::<ClientChatMute>()?;
            social.mute(character_id, request.channel, &request.character_name, request.muted)
        }
        Some(Opcode::ClientChatOwner) => {
            let (request, _) = packet.decode::<ClientChatOwner>()?;
            social.owner(character_id, request.channel, &request.character_name)
        }
        Some(Opcode::ClientChatPassword) => {
            let (request, _) = packet.decode::<ClientChatPassword>()?;
            social.password(character_id, request.channel, &request.password, names)
        }
        Some(Opcode::ClientWhoRequest) => {
            let (request, _) = packet.decode::<ClientWhoRequest>()?;
            vec![social.who(character_id, &request, Instant::now())]
        }
        _ => Vec::new(),
    };
    connection.send_packets(&answers).await
}

/// The character left the game.
pub(crate) fn leave<A, C>(world: &World<A, C>, in_game: &InGame) {
    world.social.logout(in_game.player.details.character.id);
}
