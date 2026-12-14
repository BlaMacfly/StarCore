//! What a client in the game sends about friends, rivals, ignored characters, account friends and other players'
//! details, handed to [`crate::friends`]; and what the friendship side learns of the character: entering and leaving
//! the game, its zone and level.

use crate::account::WorldAccount;
use crate::friends::{AccountTarget, Login, Target};
use crate::game::InGame;
use crate::players::Outbox;
use crate::session::{Connection, SessionError, World};
use chrono::{NaiveDateTime, Utc};
use starcore_database::{AuthStore, CharacterStore};
use starcore_protocol::Opcode;
use starcore_protocol::message::Packet;
use starcore_protocol::messages::friendship::{
    ClientFriendshipAccountAddByEmail, ClientFriendshipAccountInviteMarkSeen, ClientFriendshipAccountInviteResponse,
    ClientFriendshipAccountPersonalPresenceChange, ClientFriendshipAccountRemove,
    ClientFriendshipAccountSetPrivateData, ClientFriendshipAccountSetPublicDisplayName,
    ClientFriendshipAccountSetPublicNote, ClientFriendshipAccountUpgradeFromFriend, ClientFriendshipAddByIdentity,
    ClientFriendshipAddByName, ClientFriendshipBlock, ClientFriendshipGetLocations,
    ClientFriendshipIgnoreStrangersState, ClientFriendshipInviteMarkSeen, ClientFriendshipInviteResponse,
    ClientFriendshipRemoveByIdentity, ClientFriendshipRemoveByName, ClientFriendshipSetNoteByIdentity,
    ClientFriendshipSetNoteByName,
};
use starcore_protocol::messages::info::ClientPlayerInfoRequest;
use tokio::io::{AsyncRead, AsyncWrite};

/// The opcodes [`handle`] answers.
pub const OPCODES: [Opcode; 21] = [
    Opcode::ClientFriendshipAddByName,
    Opcode::ClientFriendshipAccountAddByIdentity,
    Opcode::ClientFriendshipInviteResponse,
    Opcode::ClientFriendshipInviteMarkSeen,
    Opcode::ClientFriendshipRemoveByIdentity,
    Opcode::ClientFriendshipRemoveByName,
    Opcode::ClientFriendshipSetNoteByIdentity,
    Opcode::ClientFriendshipSetNoteByName,
    Opcode::ClientFriendshipGetLocations,
    Opcode::ClientFriendshipBlock,
    Opcode::ClientFriendshipIgnoreStrangersState,
    Opcode::ClientFriendshipAccountAddByEmail,
    Opcode::ClientFriendshipAccountInviteMarkSeen,
    Opcode::ClientFriendshipAccountInviteResponse,
    Opcode::ClientFriendshipAccountPersonalPresenceChange,
    Opcode::ClientFriendshipAccountRemove,
    Opcode::ClientFriendshipAccountSetPrivateData,
    Opcode::ClientFriendshipAccountSetPublicDisplayName,
    Opcode::ClientFriendshipAccountSetPublicNote,
    Opcode::ClientFriendshipAccountUpgradeFromFriend,
    Opcode::ClientPlayerInfoRequest,
];

fn now() -> NaiveDateTime {
    Utc::now().naive_utc()
}

/// The character enters the game: what its client must receive about its friends, after the entry messages.
pub(crate) fn enter<A, C>(world: &World<A, C>, account: &WorldAccount, in_game: &InGame, outbox: Outbox) -> Vec<Vec<u8>>
where
    A: AuthStore,
    C: CharacterStore,
{
    let player = &in_game.player;
    let character = &player.details.character;
    let login = Login {
        character_id: character.id,
        account_id: account.id,
        email: account.email.clone(),
        name: character.name.clone(),
        race: character.race,
        class: character.class,
        path: character.active_path,
        faction: character.faction_id,
        level: u8::try_from(player.level).unwrap_or(u8::MAX),
        world_id: character.world_id,
        world_zone_id: in_game.social_zone.unwrap_or(player.details.world_zone_id),
        outbox,
    };
    world.friends.login(login, now())
}

/// The character left the game.
pub(crate) fn leave<A, C>(world: &World<A, C>, in_game: &InGame) {
    world.friends.logout(in_game.player.details.character.id, now());
}

/// Makes a character someone names known to the friendship side, from the character database, the way NexusForever's
/// friendship server asks the character server (`CharacterManager.GetCharacterRemoteAsync`).
async fn learn<A, C>(world: &World<A, C>, target: &Target) -> Result<(), SessionError>
where
    A: AuthStore,
    C: CharacterStore,
{
    if world.friends.knows(target) {
        return Ok(());
    }
    let card = match target {
        Target::Name { name, .. } => world.characters.character_card_by_name(name).await?,
        Target::Identity(identity) if identity.realm_id == world.config.realm_id => {
            world.characters.character_card(identity.id).await?
        }
        Target::Identity(_) => None,
    };
    if let Some(card) = card {
        world.friends.learn(&card);
    }
    Ok(())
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
    let friends = &world.friends;
    let names = &world.game.names;
    let me = in_game.player.details.character.id;
    let by_name = |name: String, realm_name: String| Target::Name { name, realm_name };
    let answers = match packet.known_opcode() {
        Some(Opcode::ClientFriendshipAddByName) => {
            let (request, _) = packet.decode::<ClientFriendshipAddByName>()?;
            let target = by_name(request.name, request.realm_name);
            learn(world, &target).await?;
            friends.add(me, &target, request.friendship_type, request.note, names, now())
        }
        Some(Opcode::ClientFriendshipAccountAddByIdentity) => {
            // NexusForever's handler sends this as an invite by name with an identity; it means one by identity.
            let (request, _) = packet.decode::<ClientFriendshipAddByIdentity>()?;
            let target = Target::Identity(request.target);
            learn(world, &target).await?;
            friends.add(me, &target, request.friendship_type, request.note, names, now())
        }
        Some(Opcode::ClientFriendshipInviteResponse) => {
            let (request, _) = packet.decode::<ClientFriendshipInviteResponse>()?;
            friends.respond(me, request.invite_id, request.response, now())
        }
        Some(Opcode::ClientFriendshipInviteMarkSeen) => {
            let (request, _) = packet.decode::<ClientFriendshipInviteMarkSeen>()?;
            friends.mark_seen(me, &request.invite_ids, now())
        }
        Some(Opcode::ClientFriendshipRemoveByIdentity) => {
            let (request, _) = packet.decode::<ClientFriendshipRemoveByIdentity>()?;
            friends.remove(me, &Target::Identity(request.identity), request.friendship_type)
        }
        Some(Opcode::ClientFriendshipRemoveByName) => {
            let (request, _) = packet.decode::<ClientFriendshipRemoveByName>()?;
            friends.remove(me, &by_name(request.name, request.realm_name), request.friendship_type)
        }
        Some(Opcode::ClientFriendshipSetNoteByIdentity) => {
            let (request, _) = packet.decode::<ClientFriendshipSetNoteByIdentity>()?;
            friends.set_note(me, &Target::Identity(request.identity), request.note, names)
        }
        Some(Opcode::ClientFriendshipSetNoteByName) => {
            let (request, _) = packet.decode::<ClientFriendshipSetNoteByName>()?;
            friends.set_note(me, &by_name(request.name, request.realm_name), request.note, names)
        }
        Some(Opcode::ClientFriendshipGetLocations) => {
            let (request, _) = packet.decode::<ClientFriendshipGetLocations>()?;
            friends.locations(me, &request.friends, &request.account_friend_ids)
        }
        Some(Opcode::ClientFriendshipBlock) => {
            let (request, _) = packet.decode::<ClientFriendshipBlock>()?;
            friends.block(me, request.block_friend_requests);
            Vec::new()
        }
        Some(Opcode::ClientFriendshipIgnoreStrangersState) => {
            let (request, _) = packet.decode::<ClientFriendshipIgnoreStrangersState>()?;
            friends.ignore_strangers(me, request.ignore_stranger_invites);
            Vec::new()
        }
        Some(Opcode::ClientFriendshipAccountAddByEmail) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountAddByEmail>()?;
            friends.account_add(me, &AccountTarget::Email(request.email), request.note, names, now())
        }
        Some(Opcode::ClientFriendshipAccountUpgradeFromFriend) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountUpgradeFromFriend>()?;
            learn(world, &Target::Identity(request.existing_friend)).await?;
            friends.account_add(me, &AccountTarget::Character(request.existing_friend), request.note, names, now())
        }
        Some(Opcode::ClientFriendshipAccountInviteMarkSeen) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountInviteMarkSeen>()?;
            friends.account_mark_seen(me, request.account_friend_invite_id, now())
        }
        Some(Opcode::ClientFriendshipAccountInviteResponse) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountInviteResponse>()?;
            friends.account_respond(me, request.account_friend_invite_id, request.accept, now())
        }
        Some(Opcode::ClientFriendshipAccountPersonalPresenceChange) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountPersonalPresenceChange>()?;
            friends.presence(me, request.presence)
        }
        Some(Opcode::ClientFriendshipAccountRemove) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountRemove>()?;
            friends.account_remove(me, request.account_friend_id)
        }
        Some(Opcode::ClientFriendshipAccountSetPrivateData) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountSetPrivateData>()?;
            friends.account_note(me, request.account_friend_id, request.private_note, names)
        }
        Some(Opcode::ClientFriendshipAccountSetPublicDisplayName) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountSetPublicDisplayName>()?;
            friends.nickname(me, request.display_name, names)
        }
        Some(Opcode::ClientFriendshipAccountSetPublicNote) => {
            let (request, _) = packet.decode::<ClientFriendshipAccountSetPublicNote>()?;
            friends.status(me, request.public_note, names)
        }
        Some(Opcode::ClientPlayerInfoRequest) => {
            // `PlayerInfoRequestHandler`: any character of the realm, from the character database.
            let (request, _) = packet.decode::<ClientPlayerInfoRequest>()?;
            let identity = request.identity;
            let card = if identity.realm_id == world.config.realm_id {
                world.characters.character_card(identity.id).await?
            } else {
                None
            };
            vec![friends.player_info(request.request_type, identity, card, now())]
        }
        _ => Vec::new(),
    };
    connection.send_packets(&answers).await
}
