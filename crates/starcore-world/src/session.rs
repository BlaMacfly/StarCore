//! One world connection (NexusForever's `WorldSession`).
//!
//! On connect the server sends `ServerHello` (connection type 11), encrypted with the build key like everything the
//! client and server exchange until `ClientHelloRealm`. That message carries the session key the auth server stored
//! in `account.sessionKey`; once the account is found, both directions switch to a key derived from it. Then the
//! client asks for the character list, the realm list, creates and deletes characters, and so on.
//!
//! Entering the world (`ClientCharacterSelect`) is refused until StarCore runs the game world (roadmap phase 3).

use crate::account::WorldAccount;
use crate::character_create::{self, Ids, StartLocations, start_locations};
use crate::character_delete;
use crate::character_list::character_screen;
use crate::game_data::GameData;
use crate::realm_list::realm_list;
use chrono::{Local, Utc};
use futures::{SinkExt, StreamExt};
use starcore_crypto::PacketCrypt;
use starcore_crypto::packet_crypt::AUTH_MESSAGE;
use starcore_database::rbac::role;
use starcore_database::{AuthStore, CharacterStore, DbError};
use starcore_protocol::frame::{Frame, FrameCodec, FrameError};
use starcore_protocol::message::{encrypted_frame, unwrap_client_frame};
use starcore_protocol::messages::shared::ServerHello;
use starcore_protocol::messages::world::{
    CharacterSelectResult, ClientCharacterCreate, ClientCharacterDelete, ClientCharacterSelect, ClientHelloRealm,
    ServerCharacterSelectFail,
};
use starcore_protocol::{CLIENT_BUILD, Opcode, ReadError, ServerMessage};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::Framed;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct WorldConfig {
    /// This realm's id in the `server` table.
    pub realm_id: u16,
    /// A connection that sends nothing for this long is closed (NexusForever: 300 seconds).
    pub idle_timeout: Duration,
    /// Role of accounts that have none (NexusForever's `RealmConfig.DefaultRole`).
    pub default_role: u32,
    /// How long another realm may take to accept the online check of the realm list.
    pub realm_check_timeout: Duration,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            realm_id: 1,
            idle_timeout: Duration::from_secs(300),
            default_role: role::PLAYER,
            realm_check_timeout: Duration::from_secs(2),
        }
    }
}

/// What every connection shares.
#[derive(Debug)]
pub struct World<A, C> {
    pub auth: A,
    pub characters: C,
    pub game: Arc<GameData>,
    pub config: WorldConfig,
    /// Ids of new characters and items.
    pub ids: Ids,
    /// `character_create`, read at startup like NexusForever.
    pub start_locations: StartLocations,
}

impl<A: AuthStore, C: CharacterStore> World<A, C> {
    /// Reads from the character database what the world keeps in memory: the next ids and the start locations.
    pub async fn new(auth: A, characters: C, game: Arc<GameData>, config: WorldConfig) -> Result<Self, DbError> {
        let (max_character, max_item) = characters.max_ids().await?;
        let starts = start_locations(characters.start_locations().await?);
        Ok(Self { auth, characters, game, config, ids: Ids::after(max_character, max_item), start_locations: starts })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("invalid packet: {0}")]
    Packet(#[from] ReadError),
    #[error(transparent)]
    Database(#[from] DbError),
    /// No account has this email and session key (NexusForever disconnects too).
    #[error("no account {0} with this session key")]
    UnknownSession(String),
}

/// The first message, sent encrypted with the build key as soon as the client connects.
pub fn server_hello(realm_id: u16) -> ServerHello {
    ServerHello {
        auth_version: CLIENT_BUILD,
        realm_id: realm_id.into(),
        realm_group_id: 21,
        auth_message: AUTH_MESSAGE,
        connection_type: 11,
        ..Default::default()
    }
}

fn frame<M: ServerMessage>(message: &M, crypt: &PacketCrypt) -> Frame {
    encrypted_frame(message, crypt, Opcode::ServerRealmEncrypted)
}

/// Runs a connection until the client leaves, stays idle too long or `shutdown` is cancelled.
pub async fn run<S, A, C>(stream: S, world: &World<A, C>, shutdown: &CancellationToken) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let mut crypt = PacketCrypt::for_build(CLIENT_BUILD, AUTH_MESSAGE);
    let mut framed = Framed::new(stream, FrameCodec::default());
    framed.send(frame(&server_hello(world.config.realm_id), &crypt)).await?;
    let mut account: Option<WorldAccount> = None;
    loop {
        let next = tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            next = tokio::time::timeout(world.config.idle_timeout, framed.next()) => next,
        };
        let Ok(next) = next else {
            tracing::debug!("idle timeout");
            return Ok(());
        };
        let Some(incoming) = next.transpose()? else {
            return Ok(());
        };
        let packet = unwrap_client_frame(&incoming, &crypt)?;
        match (packet.known_opcode(), account.as_mut()) {
            (Some(Opcode::ClientHelloRealm), None) => {
                let (hello, _) = packet.decode::<ClientHelloRealm>()?;
                let session_key = hex::encode_upper(hello.session_key);
                let Some(found) = world.auth.account_by_session_key(&hello.account, &session_key).await? else {
                    return Err(SessionError::UnknownSession(hello.account));
                };
                let data = world.auth.account_data(found.id, world.config.default_role).await?;
                tracing::info!(account = found.id, email = %found.email, "realm login");
                crypt = PacketCrypt::for_session_key(&hello.session_key);
                account = Some(WorldAccount::new(&found, data));
            }
            (Some(Opcode::ClientHelloRealm), Some(_)) => tracing::warn!("second ClientHelloRealm ignored"),
            (Some(Opcode::ClientCharacterList), Some(account)) => {
                let characters = world.characters.characters(account.id).await?;
                let now = Utc::now();
                let offset = chrono::Duration::seconds(Local::now().offset().local_minus_utc().into());
                let screen = character_screen(
                    world.config.realm_id,
                    account,
                    &characters,
                    &world.game,
                    now,
                    now.naive_utc() + offset,
                );
                tracing::debug!(characters = characters.len(), "character list");
                for outgoing in screen.frames(&crypt) {
                    framed.send(outgoing).await?;
                }
            }
            (Some(Opcode::ClientRealmList), Some(_)) => {
                let list = realm_list(&world.auth, world.config.realm_id, world.config.realm_check_timeout).await?;
                framed.send(frame(&list, &crypt)).await?;
            }
            (Some(Opcode::ClientCharacterCreate), Some(account)) => {
                let (request, _) = packet.decode::<ClientCharacterCreate>()?;
                let answer = character_create::create(world, account, &request).await;
                framed.send(frame(&answer, &crypt)).await?;
            }
            (Some(Opcode::ClientCharacterDelete), Some(account)) => {
                let (request, _) = packet.decode::<ClientCharacterDelete>()?;
                let answer = character_delete::delete(world, account.id, request.character_id).await;
                framed.send(frame(&answer, &crypt)).await?;
            }
            (Some(Opcode::ClientCharacterSelect), Some(_)) => {
                let (request, _) = packet.decode::<ClientCharacterSelect>()?;
                tracing::info!(character = request.character_id, "entering the world is not available yet");
                let answer = ServerCharacterSelectFail { result: CharacterSelectResult::Failed };
                framed.send(frame(&answer, &crypt)).await?;
            }
            (Some(Opcode::ClientPregameKeepAlive), _) => {}
            (_, None) => {
                tracing::debug!(opcode = format_args!("0x{:04X}", packet.opcode), "ignoring packet before login")
            }
            // NexusForever logs and ignores packets it has no handler for.
            _ => tracing::debug!(opcode = format_args!("0x{:04X}", packet.opcode), "ignoring packet"),
        }
    }
}
