//! One world connection (NexusForever's `WorldSession`).
//!
//! On connect the server sends `ServerHello` (connection type 11), encrypted with the build key like everything the
//! client and server exchange until `ClientHelloRealm`. That message carries the session key the auth server stored
//! in `account.sessionKey`; once the account is found, both directions switch to a key derived from it. Then the
//! client asks for the character list, the realm list, creates and deletes characters, and enters the game with one
//! (see [`crate::game`]). While a character is in the game, what other connections send it arrives through the
//! connection's outbox (see [`crate::players`]).

use crate::account::WorldAccount;
use crate::character_create::{self, Ids, StartLocations, start_locations};
use crate::character_delete;
use crate::character_list::character_screen;
use crate::entities;
use crate::friends::Friends;
use crate::game::{self, InGame};
use crate::game_data::GameData;
use crate::groups::Groups;
use crate::guilding;
use crate::guilds::Guilds;
use crate::mail::{self, Post};
use crate::mailing;
use crate::maps::Maps;
use crate::player::DEFAULT_DAY_LENGTH;
use crate::players::{Mail, Players};
use crate::realm_list::realm_list;
use crate::social::Social;
use chrono::{Local, Utc};
use futures::future::BoxFuture;
use futures::{SinkExt, StreamExt};
use starcore_command::{Commands, Posting};
use starcore_crypto::PacketCrypt;
use starcore_crypto::packet_crypt::AUTH_MESSAGE;
use starcore_database::rbac::role;
use starcore_database::{
    AuthStore, BaseProperty, CharacterStore, ChatStore, DbError, FriendStore, GroupStore, GuildStore, WorldEntity,
    WorldStore,
};
use starcore_locale::Language;
use starcore_protocol::frame::{Frame, FrameCodec, FrameError};
use starcore_protocol::message::{Packet as ClientPacket, encrypted_frame, unwrap_client_frame, wrap};
use starcore_protocol::messages::shared::ServerHello;
use starcore_protocol::messages::world::{
    ClientCharacterCreate, ClientCharacterDelete, ClientCharacterSelect, ClientHelloRealm,
};
use starcore_protocol::{CLIENT_BUILD, Opcode, ReadError, ServerMessage};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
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
    /// Shown in the chat on entering the game, when not empty (`RealmConfig.MessageOfTheDay`).
    pub motd: String,
    /// Length of an in-game day in seconds (`RealmConfig.LengthOfInGameDay`; 0: 3.5 hours).
    pub day_length: u32,
    /// Language of what commands typed in the game answer (NexusForever: English).
    pub language: Language,
    /// The base maps (`map/*.nfmap`), for the zone a character is saved in. None: the zone is not updated.
    pub map_directory: Option<PathBuf>,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            realm_id: 1,
            idle_timeout: Duration::from_secs(300),
            default_role: role::PLAYER,
            realm_check_timeout: Duration::from_secs(2),
            motd: String::new(),
            day_length: DEFAULT_DAY_LENGTH,
            language: Language::English,
            map_directory: None,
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
    /// `property_base`, read at startup like NexusForever.
    pub base_properties: Vec<BaseProperty>,
    /// The characters in the game.
    pub players: Players,
    pub maps: Maps,
    /// The commands players type in the chat after `!` (none: such lines are only acknowledged).
    pub commands: Option<Commands<A>>,
    /// Whispers, chat channels and `/who`.
    pub social: Social,
    /// The task writing the chat channels to the chat database, until [`crate::server::serve`] starts it.
    chat_writer: std::sync::Mutex<Option<Writer>>,
    /// Friends, rivals, ignored characters and account friends.
    pub friends: Friends,
    /// The task writing the friendships to the friendship database, until [`crate::server::serve`] starts it.
    friend_writer: std::sync::Mutex<Option<Writer>>,
    /// The groups of the realm.
    pub groups: Groups,
    /// The task writing the groups to the group database, until [`crate::server::serve`] starts it.
    group_writer: std::sync::Mutex<Option<Writer>>,
    /// The guilds of the realm.
    pub guilds: Guilds,
    /// The task writing the guilds to the character database, until [`crate::server::serve`] starts it.
    guild_writer: std::sync::Mutex<Option<Writer>>,
    /// The mail on its way from one character to another.
    pub post: Post,
    /// Where the entities of the worlds come from (none: the worlds are empty).
    world_entities: Option<EntitySource>,
    /// Held while a world's entities load, so that they load once.
    world_loading: tokio::sync::Mutex<()>,
}

/// What reading a world's entities returns.
type EntityRows = BoxFuture<'static, Result<Vec<WorldEntity>, DbError>>;

/// Reads the entities of a world from a [`WorldStore`].
#[derive(Clone)]
struct EntitySource(Arc<dyn Fn(u16) -> EntityRows + Send + Sync>);

/// Writes to the chat, friendship, group or character database ([`crate::social::Social::attach`],
/// [`Friends::attach`], [`Groups::attach`], [`Guilds::attach`]).
struct Writer(BoxFuture<'static, ()>);

impl std::fmt::Debug for Writer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Writer")
    }
}

impl std::fmt::Debug for EntitySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EntitySource")
    }
}

impl<A: AuthStore, C: CharacterStore> World<A, C> {
    /// Reads from the character database what the world keeps in memory: the next ids, the start locations and the
    /// base properties.
    pub async fn new(auth: A, characters: C, game: Arc<GameData>, config: WorldConfig) -> Result<Self, DbError> {
        let (max_character, max_item) = characters.max_ids().await?;
        let post = Post::new(characters.max_mail_id().await?);
        let starts = start_locations(characters.start_locations().await?);
        let base_properties = characters.base_properties().await?;
        let maps = Maps::new(config.map_directory.clone());
        // `RealmContext.RealmName`: the realm's name in the `server` table.
        let realm_name = auth
            .realms()
            .await?
            .into_iter()
            .find(|realm| u16::from(realm.id) == config.realm_id)
            .map(|realm| realm.name)
            .unwrap_or_default();
        let social = Social::new(config.realm_id, realm_name.clone(), game.chat_channel_flags.clone());
        let friends = Friends::new(config.realm_id, realm_name.clone(), social.ignores());
        let groups = Groups::new(config.realm_id, realm_name);
        let guilds = Guilds::new(config.realm_id);
        Ok(Self {
            auth,
            characters,
            game,
            config,
            ids: Ids::after(max_character, max_item),
            start_locations: starts,
            base_properties,
            players: Players::new(),
            maps,
            commands: None,
            social,
            chat_writer: std::sync::Mutex::new(None),
            friends,
            friend_writer: std::sync::Mutex::new(None),
            groups,
            group_writer: std::sync::Mutex::new(None),
            guilds,
            guild_writer: std::sync::Mutex::new(None),
            post,
            world_entities: None,
            world_loading: tokio::sync::Mutex::new(()),
        })
    }

    /// Lets players run commands from the chat.
    pub fn with_commands(mut self, commands: Commands<A>) -> Self {
        self.commands = Some(commands);
        self
    }

    /// Takes the letters the `send` commands post (the other end goes to [`Commands::with_letters`]).
    pub fn with_letter_orders(self, orders: mpsc::Receiver<Posting>) -> Self {
        self.post.set_orders(orders);
        self
    }

    /// Keeps the custom chat channels in NexusForever's chat database (`nexus_forever_chat`), where the realm's
    /// characters are first marked offline. Without it, the channels last until the server stops.
    pub async fn with_chat_store<S: ChatStore>(self, store: S) -> Result<Self, DbError> {
        store.realm_offline(self.config.realm_id).await?;
        let rows = store.chat_channels().await?;
        let (custom, writer) = self.social.attach(rows, store);
        tracing::info!(custom_channels = custom, "chat database read");
        // The groups' and guilds' channels follow them, whichever database is read first.
        self.social.sync_groups(&self.groups.channels());
        self.social.sync_guilds(&self.guilds.channels());
        *self.chat_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Writer(Box::pin(writer)));
        Ok(self)
    }

    /// The task writing to the chat database, once.
    pub(crate) fn take_chat_writer(&self) -> Option<BoxFuture<'static, ()>> {
        self.chat_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take().map(|writer| writer.0)
    }

    /// Keeps the friendships in NexusForever's friendship database (`nexus_forever_friendship`). Without it, they last
    /// until the server stops.
    pub async fn with_friend_store<S: FriendStore>(self, store: S) -> Result<Self, DbError> {
        let rows = store.friend_rows().await?;
        let ((friendships, account_friendships), writer) = self.friends.attach(rows, store);
        tracing::info!(friendships, account_friendships, "friendship database read");
        *self.friend_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Writer(Box::pin(writer)));
        Ok(self)
    }

    /// The task writing to the friendship database, once.
    pub(crate) fn take_friend_writer(&self) -> Option<BoxFuture<'static, ()>> {
        self.friend_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take().map(|writer| writer.0)
    }

    /// Keeps the groups in NexusForever's group database (`nexus_forever_group`). Without it, they last until the
    /// server stops.
    pub async fn with_group_store<S: GroupStore>(self, store: S) -> Result<Self, DbError> {
        let rows = store.group_rows().await?;
        let ((groups, members), writer) = self.groups.attach(rows, store);
        tracing::info!(groups, members, "group database read");
        self.social.sync_groups(&self.groups.channels());
        *self.group_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Writer(Box::pin(writer)));
        Ok(self)
    }

    /// The task writing to the group database, once.
    pub(crate) fn take_group_writer(&self) -> Option<BoxFuture<'static, ()>> {
        self.group_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take().map(|writer| writer.0)
    }

    /// Keeps the guilds in NexusForever's character database (its `guild` tables). Without it, they last until the
    /// server stops.
    pub async fn with_guild_store<S: GuildStore>(self, store: S) -> Result<Self, DbError> {
        let rows = store.guild_rows().await?;
        let ((guilds, members), writer) = self.guilds.attach(rows, store, &self.game);
        tracing::info!(guilds, members, "guilds read");
        self.social.sync_guilds(&self.guilds.channels());
        *self.guild_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Writer(Box::pin(writer)));
        Ok(self)
    }

    /// The task writing the guilds to the character database, once.
    pub(crate) fn take_guild_writer(&self) -> Option<BoxFuture<'static, ()>> {
        self.guild_writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take().map(|writer| writer.0)
    }

    /// Spawns the entities of NexusForever's world database in the worlds players enter, and reads its loot.
    pub async fn with_world_store<W: WorldStore>(mut self, store: W) -> Result<Self, DbError> {
        let loot = store.loot().await?;
        tracing::info!(
            groups = loot.groups.len(),
            items = loot.items.len(),
            creatures = loot.creatures.len(),
            "world database loot read"
        );
        self.players.set_loot_tables(crate::loot::LootTables::new(loot));
        self.world_entities = Some(EntitySource(Arc::new(move |world_id| {
            let store = store.clone();
            Box::pin(async move { store.entities(world_id).await })
        })));
        Ok(self)
    }

    /// Spawns the entities of a world the first time a player enters it (see [`crate::entities`]).
    pub async fn load_world(&self, world_id: u16) -> Result<(), DbError> {
        let Some(source) = &self.world_entities else { return Ok(()) };
        if self.players.has_world(world_id) {
            return Ok(());
        }
        let _loading = self.world_loading.lock().await;
        if self.players.has_world(world_id) {
            return Ok(());
        }
        let started = Instant::now();
        let rows = (source.0)(world_id).await?;
        let (spawns, left_out) = entities::spawns(&self.game, &rows);
        for (id, reason) in &left_out {
            tracing::debug!(world = world_id, entity = id, ?reason, "world entity not spawned");
        }
        let count = self.players.add_world(world_id, spawns);
        // The ground creatures run on.
        self.players.set_terrain(world_id, self.maps.map(&self.game, world_id).await);
        tracing::info!(
            world = world_id,
            entities = count,
            left_out = left_out.len(),
            elapsed_ms = started.elapsed().as_millis(),
            "world entities spawned"
        );
        Ok(())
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

/// A connection's stream and keys.
pub struct Connection<S> {
    framed: Framed<S, FrameCodec>,
    crypt: PacketCrypt,
}

impl<S> std::fmt::Debug for Connection<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").finish_non_exhaustive()
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Connection<S> {
    pub async fn send<M: ServerMessage>(&mut self, message: &M) -> Result<(), SessionError> {
        let frame: Frame = encrypted_frame(message, &self.crypt, Opcode::ServerRealmEncrypted);
        Ok(self.framed.send(frame).await?)
    }

    /// Sends an inner packet (opcode then message), encrypted.
    pub async fn send_packet(&mut self, packet: &[u8]) -> Result<(), SessionError> {
        Ok(self.framed.send(wrap(Opcode::ServerRealmEncrypted, &self.crypt.encrypt(packet))).await?)
    }

    pub async fn send_packets<P: AsRef<[u8]>>(&mut self, packets: &[P]) -> Result<(), SessionError> {
        for packet in packets {
            self.send_packet(packet.as_ref()).await?;
        }
        Ok(())
    }
}

/// What a connection knows of its client.
#[derive(Debug)]
pub struct Session {
    pub account: Option<WorldAccount>,
    /// The character in the game, if any.
    pub game: Option<InGame>,
    /// Given to the players' registry, for the world to reach this connection.
    pub outbox: mpsc::UnboundedSender<Mail>,
}

/// Runs a connection until the client leaves, stays idle too long or `shutdown` is cancelled. A character still in
/// the game is then taken out of it and saved.
pub async fn run<S, A, C>(stream: S, world: &World<A, C>, shutdown: &CancellationToken) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let mut connection = Connection {
        framed: Framed::new(stream, FrameCodec::default()),
        crypt: PacketCrypt::for_build(CLIENT_BUILD, AUTH_MESSAGE),
    };
    let (outbox, mut inbox) = mpsc::unbounded_channel();
    let mut session = Session { account: None, game: None, outbox };
    let result = async {
        connection.send(&server_hello(world.config.realm_id)).await?;
        serve(&mut connection, &mut session, &mut inbox, world, shutdown).await
    }
    .await;
    if let Some(in_game) = session.game.take()
        && let Err(error) = game::leave(world, in_game).await
    {
        tracing::error!(%error, "character not saved on leaving");
    }
    result
}

async fn serve<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    inbox: &mut mpsc::UnboundedReceiver<Mail>,
    world: &World<A, C>,
    shutdown: &CancellationToken,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    loop {
        // The next time a quest under way runs out of time, or a letter arrives or returns to its sender.
        let in_game = session.game.as_ref();
        let quest = in_game.and_then(|g| g.player.quests.next_deadline());
        let letter = in_game.and_then(|g| g.mailbox.next_event());
        let letter = letter.map(|at| Instant::now() + (at - mail::now()).to_std().unwrap_or_default());
        let deadline = quest.into_iter().chain(letter).min();
        let timer = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline.unwrap_or_else(Instant::now)));
        let next = tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            () = timer, if deadline.is_some() => {
                game::quest_timers(connection, session, world).await?;
                mailing::timers(connection, session, world).await?;
                continue;
            }
            Some(mail) = inbox.recv() => {
                match mail {
                    Mail::Packet(packet) => connection.send_packet(&packet).await?,
                    Mail::Kill { xp, creature, creature_id } => {
                        game::killed(connection, session, world, xp, creature, creature_id).await?
                    }
                    Mail::Guild(look) => guilding::look(connection, session, world, look).await?,
                    Mail::Letter(letter) => mailing::arrived(connection, session, world, *letter).await?,
                }
                continue;
            }
            next = tokio::time::timeout(world.config.idle_timeout, connection.framed.next()) => next,
        };
        let Ok(next) = next else {
            tracing::debug!("idle timeout");
            return Ok(());
        };
        let Some(incoming) = next.transpose()? else {
            return Ok(());
        };
        let packet = unwrap_client_frame(&incoming, &connection.crypt)?;
        if session.game.is_some() {
            game::handle(connection, session, world, &packet).await?;
            continue;
        }
        handle_pregame(connection, session, world, &packet).await?;
    }
}

/// The character screen.
async fn handle_pregame<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
    packet: &ClientPacket,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    match (packet.known_opcode(), session.account.as_mut()) {
        (Some(Opcode::ClientHelloRealm), None) => {
            let (hello, _) = packet.decode::<ClientHelloRealm>()?;
            let session_key = hex::encode_upper(hello.session_key);
            let Some(found) = world.auth.account_by_session_key(&hello.account, &session_key).await? else {
                return Err(SessionError::UnknownSession(hello.account));
            };
            let data = world.auth.account_data(found.id, world.config.default_role).await?;
            tracing::info!(account = found.id, email = %found.email, "realm login");
            connection.crypt = PacketCrypt::for_session_key(&hello.session_key);
            session.account = Some(WorldAccount::new(&found, data));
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
            for outgoing in screen.frames(&connection.crypt) {
                connection.framed.send(outgoing).await?;
            }
        }
        (Some(Opcode::ClientRealmList), Some(_)) => {
            let list = realm_list(&world.auth, world.config.realm_id, world.config.realm_check_timeout).await?;
            connection.send(&list).await?;
        }
        (Some(Opcode::ClientCharacterCreate), Some(account)) => {
            let (request, _) = packet.decode::<ClientCharacterCreate>()?;
            let answer = character_create::create(world, account, &request).await;
            connection.send(&answer).await?;
        }
        (Some(Opcode::ClientCharacterDelete), Some(account)) => {
            let (request, _) = packet.decode::<ClientCharacterDelete>()?;
            let answer = character_delete::delete(world, account.id, request.character_id).await;
            connection.send(&answer).await?;
        }
        (Some(Opcode::ClientCharacterSelect), Some(_)) => {
            let (request, _) = packet.decode::<ClientCharacterSelect>()?;
            game::enter(connection, session, world, request.character_id).await?;
        }
        (Some(Opcode::ClientPregameKeepAlive), _) => {}
        (_, None) => {
            tracing::debug!(opcode = format_args!("0x{:04X}", packet.opcode), "ignoring packet before login")
        }
        // NexusForever logs and ignores packets it has no handler for.
        _ => tracing::debug!(opcode = format_args!("0x{:04X}", packet.opcode), "ignoring packet"),
    }
    Ok(())
}
