//! The social side of the world, NexusForever's chat server folded in: whispers, chat channels and the `/who` list.
//!
//! The channels:
//! - custom channels, which a player creates by joining one that does not exist (`/join name [password]`), with an
//!   owner, moderators and muted members. NexusForever keeps them in its chat database (`nexus_forever_chat`), and
//!   so does StarCore, through [`ChatStore`]: either server finds the channels the other left;
//! - the realm's trade and nexus channels, which every character joins as it enters the world and leaves as it
//!   leaves. NexusForever writes these memberships to its chat database at login and erases them at logout; StarCore
//!   keeps them in memory only, but creates the two channels' rows like NexusForever when they are missing;
//! - the zone channel, StarCore's own: the characters in the same main zone (Algoroc, Thayd...), told which one by
//!   `ServerChatZoneChange`. NexusForever answers "not implemented" to it;
//! - the channels of groups and guilds, which follow their members ([`crate::groups`], [`crate::guilds`]) and which
//!   the chat database keeps with their members, as NexusForever does.
//!
//! As with NexusForever, the client's `ChatChannel` table decides two things per type of channel: whether the server
//! keeps it (`ServerSide`: trade, nexus and custom channels), in which case a member is told it joined
//! (`ServerChatJoin`) and lines carry the channel's chat id; and whether lines show over the speaker's head
//! (`ShowChatBubble`: the party channel), in which case they carry its unit when the listener sees it.
//!
//! The state lives in memory; the chat database is written behind it, in order, by one task ([`Social::attach`]).
//!
//! Deliberate differences with NexusForever:
//! - a member who leaves a channel or is kicked from it is told (`ServerChatLeave`): NexusForever never tells it,
//!   and its client keeps showing the channel;
//! - text for a custom channel goes to the channel the client names: NexusForever sends it to the first custom
//!   channel of the character, whichever the client named;
//! - `ServerChatJoin` carries the member's flags (owner, moderator, muted): NexusForever leaves them out;
//! - names are compared ignoring case wherever a player types one (NexusForever compares the names of channel
//!   members exactly);
//! - the zone channel;
//! - a `/who` criterion group that is empty matches nothing (NexusForever fails on it), and the request rate is
//!   limited per fixed minute;
//! - the channels of a disbanded guild are deleted (NexusForever keeps them).

use crate::friends::Ignores;
use crate::game::channel;
use crate::names::NameFilter;
use crate::player::packet;
use crate::players::{Mail, Outbox, shared};
use starcore_database::{ChatChannelRow, ChatCharacter, ChatStore, ChatWrite};
use starcore_protocol::messages::chat::{
    Channel as NetChannel, ChatFormat, ChatMembers, ClientChat, ClientChatJoin, ClientChatWhisper, ServerChat,
    ServerChatAccept, ServerChatAction, ServerChatJoin, ServerChatJoinResult, ServerChatLeave, ServerChatList,
    ServerChatResult, ServerChatWhisperFail, ServerChatZoneChange, chat_action, chat_result, leave_reason,
    member_flags,
};
use starcore_protocol::messages::who::{
    ClientWhoRequest, NO_PATH, ServerWhoResponse, WhoParameter, WhoPlayer, who_result,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// `ChatChannelJoinHandler`: a character is in 20 channels at most, the realm's included.
pub const MAX_CHANNELS: usize = 20;
/// `ChatChannelReferenceType.Realm`, `Group` and `Guild`.
const REFERENCE_REALM: u8 = 0;
const REFERENCE_GROUP: u8 = 1;
const REFERENCE_GUILD: u8 = 2;

/// A group as its chat channel needs it: its id, whether it is an open world group, and its members (character id,
/// name, faction).
pub type GroupChannel = (u64, bool, Vec<(u64, String, u32)>);
/// A channel of a guild: the guild's id, the channel's type, and its members (character id, name, faction).
pub type GuildChannel = (u64, u16, Vec<(u64, String, u32)>);
/// A channel of a group or guild as wanted: its type, the group or guild's id and its members.
type Wanted<'a> = (u16, u64, &'a [(u64, String, u32)]);

/// The channel types a guild may have (`GuildChannelDataManager`).
fn is_guild_channel(channel_type: u16) -> bool {
    matches!(
        channel_type,
        channel::GUILD
            | channel::GUILD_OFFICER
            | channel::SOCIETY
            | channel::WAR_PARTY
            | channel::WAR_PARTY_OFFICER
            | channel::COMMUNITY
    )
}
/// `ChatChannelEntryFlags`.
const SHOW_CHAT_BUBBLE: u32 = 0x10;
const SERVER_SIDE: u32 = 0x80;
/// NexusForever's `Who` options: 50 characters at most, 10 requests a minute.
pub const WHO_MAX_RESULTS: usize = 50;
const WHO_PERMITS: u32 = 10;
const WHO_WINDOW: Duration = Duration::from_secs(60);

/// A character entering the world, as the social side knows it.
#[derive(Debug, Clone)]
pub struct Online {
    pub guid: u32,
    pub name: String,
    pub faction: u16,
    pub race: u8,
    pub class: u8,
    pub sex: u8,
    pub path: u8,
    pub level: u32,
    /// The `WorldZone` it stands in.
    pub zone: u16,
    pub outbox: Outbox,
}

#[derive(Debug)]
struct Present {
    online: Online,
    /// The main zone of its zone channel.
    zone_channel: Option<u32>,
    /// `/who` requests in the current minute.
    who: (Instant, u32),
}

impl Present {
    fn send(&self, message: &[u8]) {
        drop(self.online.outbox.send(Mail::Packet(shared(message.to_vec()))));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Member {
    character: ChatCharacter,
    /// [`member_flags`].
    flags: u32,
}

#[derive(Debug, Clone)]
struct Channel {
    channel_type: u16,
    name: Option<String>,
    password: Option<String>,
    reference: Option<(u8, u64)>,
    owner: Option<ChatCharacter>,
    /// In the order they joined.
    members: Vec<Member>,
}

impl Channel {
    fn member(&self, character: ChatCharacter) -> Option<&Member> {
        self.members.iter().find(|m| m.character == character)
    }

    fn member_mut(&mut self, character: ChatCharacter) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.character == character)
    }

    /// Custom channels keep their members in the chat database; the realm's are for the characters in the game.
    fn is_custom(&self) -> bool {
        self.channel_type == channel::CUSTOM
    }

    /// The channels whose members the chat database keeps: custom channels and those of groups and guilds.
    fn keeps_members(&self) -> bool {
        self.is_custom() || self.reference.is_some_and(|(kind, _)| kind == REFERENCE_GROUP || kind == REFERENCE_GUILD)
    }
}

/// The channel of a group (`GroupMemberAddedHandler`): party in the open world, instance otherwise.
fn group_channel(open_world: bool) -> u16 {
    if open_world { channel::PARTY } else { channel::INSTANCE }
}

/// What the writer task receives.
#[derive(Debug)]
enum Op {
    Write(ChatWrite),
    Flush(oneshot::Sender<()>),
}

#[derive(Debug)]
struct State {
    realm_id: u16,
    realm_name: String,
    /// The characters in the game, by id.
    present: HashMap<u64, Present>,
    /// By chat id.
    channels: BTreeMap<u64, Channel>,
    /// The names of channel members, from the chat database, for those not in the game.
    names: HashMap<ChatCharacter, String>,
    last_chat_id: u64,
    writes: Option<mpsc::UnboundedSender<Op>>,
    /// `ChatChannel.flags` by channel type.
    channel_flags: HashMap<u32, u32>,
}

/// Why a channel request failed, with the channel to name in the answer.
type Refusal = u8;

impl State {
    fn has_flag(&self, channel_type: u16, flag: u32) -> bool {
        self.channel_flags.get(&u32::from(channel_type)).is_some_and(|flags| flags & flag != 0)
    }

    /// The server keeps channels of this type (`ChatChannelEntryFlags.ServerSide`).
    fn server_side(&self, channel_type: u16) -> bool {
        self.has_flag(channel_type, SERVER_SIDE)
    }

    /// `ChatChannelMemberAddedHandler`: a member of a channel the server keeps is told it is in it.
    fn joined(&self, chat_id: u64, character: ChatCharacter) -> Option<Vec<u8>> {
        let channel = self.channels.get(&chat_id)?;
        let member = channel.member(character)?;
        self.server_side(channel.channel_type).then(|| {
            packet(&ServerChatJoin {
                channel: NetChannel { channel_type: channel.channel_type, chat_id },
                name: channel.name.clone().unwrap_or_default(),
                member_count: channel.members.len() as u32,
                flags: member.flags,
                order: 0,
            })
        })
    }

    fn write(&self, write: ChatWrite) {
        if let Some(writes) = &self.writes {
            drop(writes.send(Op::Write(write)));
        }
    }

    fn character(&self, character_id: u64) -> ChatCharacter {
        ChatCharacter { character_id, realm_id: self.realm_id }
    }

    fn present(&self, character: ChatCharacter) -> Option<&Present> {
        (character.realm_id == self.realm_id).then(|| self.present.get(&character.character_id)).flatten()
    }

    fn name(&self, character: ChatCharacter) -> String {
        match self.present(character) {
            Some(present) => present.online.name.clone(),
            None => self.names.get(&character).cloned().unwrap_or_default(),
        }
    }

    /// The member of a channel with this name (`ChatChannel.GetMemberAsync`).
    fn member_named(&self, channel: &Channel, name: &str) -> Option<Member> {
        let name = name.to_lowercase();
        channel.members.iter().copied().find(|m| self.name(m.character).to_lowercase() == name)
    }

    /// Creates the realm channels NexusForever's chat server creates when the world comes online
    /// (`ServerWorldOnlineHandler`), unless they exist.
    fn ensure_realm_channels(&mut self) {
        for channel_type in [channel::TRADE, channel::NEXUS] {
            let reference = Some((REFERENCE_REALM, u64::from(self.realm_id)));
            if self.channels.values().any(|c| c.channel_type == channel_type && c.reference == reference) {
                continue;
            }
            self.last_chat_id += 1;
            let chat_id = self.last_chat_id;
            let channel =
                Channel { channel_type, name: None, password: None, reference, owner: None, members: Vec::new() };
            self.channels.insert(chat_id, channel);
            self.write(ChatWrite::CreateChannel { chat_id, channel_type, name: None, password: None, reference });
        }
    }

    /// The channel of a type a group or guild has, if it has one (`ChatChannelManager.GetChatChannelAsync(type,
    /// referenceType, referenceValue)`).
    fn referenced_channel(&self, channel_type: u16, reference: (u8, u64)) -> Option<u64> {
        self.channels
            .iter()
            .find(|(_, c)| c.channel_type == channel_type && c.reference == Some(reference))
            .map(|(&id, _)| id)
    }

    /// The channel of a type a group or guild has, made if it has none (`GroupMemberAddedHandler`,
    /// `GuildCreatedHandler`).
    fn ensure_referenced_channel(&mut self, channel_type: u16, reference: (u8, u64)) -> u64 {
        if let Some(chat_id) = self.referenced_channel(channel_type, reference) {
            return chat_id;
        }
        self.last_chat_id += 1;
        let chat_id = self.last_chat_id;
        let reference = Some(reference);
        let channel = Channel { channel_type, name: None, password: None, reference, owner: None, members: Vec::new() };
        self.channels.insert(chat_id, channel);
        self.write(ChatWrite::CreateChannel { chat_id, channel_type, name: None, password: None, reference });
        chat_id
    }

    /// The channel of a group, if it has one.
    fn group_channel(&self, group_id: u64, open_world: bool) -> Option<u64> {
        self.referenced_channel(group_channel(open_world), (REFERENCE_GROUP, group_id))
    }

    /// The channel of a group, made if it has none.
    fn ensure_group_channel(&mut self, group_id: u64, open_world: bool) -> u64 {
        self.ensure_referenced_channel(group_channel(open_world), (REFERENCE_GROUP, group_id))
    }

    /// `ChatChannel.DisbandAsync` for a group's channel.
    fn disband_group_channel(&mut self, group_id: u64, open_world: bool) {
        if let Some(chat_id) = self.group_channel(group_id, open_world) {
            self.channels.remove(&chat_id);
            self.write(ChatWrite::DeleteChannel { chat_id });
        }
    }

    /// The chat database learns of a character it may not know (as `CharacterManager.GetCharacterRemoteAsync` does),
    /// for a channel to name it while it is not in the game.
    fn learn(&mut self, character: ChatCharacter, name: &str, faction: u32) {
        if self.names.contains_key(&character) {
            return;
        }
        let realm_name = self.realm_name.clone();
        self.write(ChatWrite::Character { character, name: name.into(), realm_name, faction, online: false });
        self.names.insert(character, name.into());
    }

    /// Matches the channels of groups or guilds (`kind`) to those wanted, as (channel type, group or guild id,
    /// members): a channel wanted is made if missing, gets the members it lacks (the chat database learning of those
    /// it does not know) and loses those not wanted; the channels of that kind not wanted are disbanded.
    fn sync_references(&mut self, kind: u8, wanted: &[Wanted<'_>]) {
        let keys: HashSet<(u16, u64)> = wanted.iter().map(|&(channel_type, id, _)| (channel_type, id)).collect();
        let stale: Vec<u64> = self
            .channels
            .iter()
            .filter(|(_, c)| match c.reference {
                Some((k, id)) if k == kind => !keys.contains(&(c.channel_type, id)),
                _ => false,
            })
            .map(|(&id, _)| id)
            .collect();
        for chat_id in stale {
            self.channels.remove(&chat_id);
            self.write(ChatWrite::DeleteChannel { chat_id });
        }
        for &(channel_type, id, members) in wanted {
            let chat_id = self.ensure_referenced_channel(channel_type, (kind, id));
            let characters: Vec<ChatCharacter> = members.iter().map(|&(id, _, _)| self.character(id)).collect();
            let gone: Vec<ChatCharacter> = self.channels[&chat_id]
                .members
                .iter()
                .map(|m| m.character)
                .filter(|c| !characters.contains(c))
                .collect();
            for character in gone {
                self.remove_member(chat_id, character, None, character);
            }
            for (character, (_, name, faction)) in characters.into_iter().zip(members) {
                if self.channels[&chat_id].member(character).is_some() {
                    continue;
                }
                self.learn(character, name, *faction);
                self.add_member(chat_id, character);
            }
        }
    }

    fn realm_channels(&self) -> Vec<u64> {
        let reference = Some((REFERENCE_REALM, u64::from(self.realm_id)));
        self.channels.iter().filter(|(_, c)| !c.is_custom() && c.reference == reference).map(|(&id, _)| id).collect()
    }

    /// Sends a message to the members of a channel in the game; `own` gets the copy of the character acting, if it
    /// is a member.
    fn to_members(&self, chat_id: u64, message: &[u8], actor: ChatCharacter, own: &mut Vec<Vec<u8>>) {
        let Some(channel) = self.channels.get(&chat_id) else { return };
        for member in &channel.members {
            if member.character == actor {
                own.push(message.to_vec());
            } else if let Some(present) = self.present(member.character) {
                present.send(message);
            }
        }
    }

    /// `ChatChannel.PublishAction`: every member is told.
    fn action(&self, chat_id: u64, actor: ChatCharacter, target: Option<ChatCharacter>, action: u8) -> Vec<Vec<u8>> {
        let channel_type = self.channels.get(&chat_id).map_or(channel::CUSTOM, |c| c.channel_type);
        let message = packet(&ServerChatAction {
            channel: NetChannel { channel_type, chat_id },
            name_actor: self.name(actor),
            name_acted_on: target.map(|t| self.name(t)).unwrap_or_default(),
            action,
        });
        let mut own = Vec::new();
        self.to_members(chat_id, &message, actor, &mut own);
        own
    }

    /// `ChatChannel.AddMemberAsync`: the first member of a custom channel owns it. Returns the member's flags.
    fn add_member(&mut self, chat_id: u64, character: ChatCharacter) -> Option<u32> {
        let channel = self.channels.get_mut(&chat_id)?;
        if channel.member(character).is_some() {
            return None;
        }
        let owns = channel.is_custom() && channel.owner.is_none();
        let flags = if owns { member_flags::OWNER } else { 0 };
        channel.members.push(Member { character, flags });
        if owns {
            channel.owner = Some(character);
        }
        if channel.keeps_members() {
            self.write(ChatWrite::AddMember { chat_id, character, flags });
            if owns {
                self.write(ChatWrite::SetOwner { chat_id, owner: Some(character) });
            }
        }
        Some(flags)
    }

    /// `ChatChannel.RemoveMemberAsync`: when the owner of a custom channel goes, its first moderator takes over,
    /// else its first member; with nobody left, the channel is disbanded. The leaving member is told why, if it is
    /// in the game (StarCore). Returns what the acting character gets.
    fn remove_member(
        &mut self,
        chat_id: u64,
        character: ChatCharacter,
        reason: Option<u8>,
        actor: ChatCharacter,
    ) -> Vec<Vec<u8>> {
        let mut own = Vec::new();
        let Some(channel) = self.channels.get_mut(&chat_id) else { return own };
        let Some(at) = channel.members.iter().position(|m| m.character == character) else { return own };
        channel.members.remove(at);
        let custom = channel.is_custom();
        let channel_type = channel.channel_type;
        let was_owner = custom && channel.owner == Some(character);
        if channel.keeps_members() {
            self.write(ChatWrite::RemoveMember { chat_id, character });
        }
        if let Some(leave) = reason {
            let message = packet(&ServerChatLeave { channel: NetChannel { channel_type, chat_id }, leave });
            if character == actor {
                own.push(message);
            } else if let Some(present) = self.present(character) {
                present.send(&message);
            }
        }
        if !was_owner {
            return own;
        }
        let channel = self.channels.get_mut(&chat_id).expect("the channel is still there");
        let heir = channel
            .members
            .iter()
            .find(|m| m.flags & member_flags::MODERATOR != 0)
            .or_else(|| channel.members.first())
            .map(|m| m.character);
        match heir {
            None => {
                // `ChatChannel.DisbandAsync`.
                self.channels.remove(&chat_id);
                self.write(ChatWrite::DeleteChannel { chat_id });
            }
            Some(heir) => {
                let flags = self.set_owner(chat_id, character, heir);
                if let Some(flags) = flags {
                    self.write(ChatWrite::SetFlags { chat_id, character: heir, flags });
                    self.write(ChatWrite::SetOwner { chat_id, owner: Some(heir) });
                }
                own.extend(self.action(chat_id, character, Some(heir), chat_action::PASS_OWNER));
            }
        }
        own
    }

    /// `ChatChannel.SetOwnerMember`: the old owner loses the flag, the new one gets it. Returns the new owner's
    /// flags.
    fn set_owner(&mut self, chat_id: u64, from: ChatCharacter, to: ChatCharacter) -> Option<u32> {
        let channel = self.channels.get_mut(&chat_id)?;
        if let Some(old) = channel.member_mut(from) {
            old.flags &= !member_flags::OWNER;
        }
        channel.owner = Some(to);
        let new = channel.member_mut(to)?;
        new.flags |= member_flags::OWNER;
        Some(new.flags)
    }

    /// The channel a request names, if it is one (`ChatChannelManager.GetChatChannelAsync(chatId)`).
    fn named_channel(&self, chat_id: u64) -> Result<u64, Refusal> {
        if chat_id == 0 || !self.channels.contains_key(&chat_id) {
            return Err(chat_result::DOESNT_EXIST);
        }
        Ok(chat_id)
    }

    /// The custom channel a request names, with the member acting and the member it names: the checks of
    /// `ChatChannel.KickMemberAsync` and the like, `rights` being the flags the actor needs.
    fn custom_target(
        &self,
        chat_id: u64,
        actor: ChatCharacter,
        rights: u32,
        target: &str,
    ) -> Result<(Member, Member), Refusal> {
        let channel = &self.channels[&self.named_channel(chat_id)?];
        if !channel.is_custom() {
            return Err(chat_result::DOESNT_EXIST);
        }
        let source = *channel.member(actor).ok_or(chat_result::NOT_MEMBER)?;
        if source.flags & rights == 0 {
            return Err(chat_result::NO_PERMISSIONS);
        }
        let target = self.member_named(channel, target).ok_or(chat_result::NOT_MEMBER)?;
        if source.character == target.character {
            return Err(chat_result::INVALID_CHARACTER_NAME);
        }
        Ok((source, target))
    }

    /// Sets or clears a flag of a member, and writes it.
    fn flag(&mut self, chat_id: u64, character: ChatCharacter, flag: u32, set: bool) {
        let Some(member) = self.channels.get_mut(&chat_id).and_then(|c| c.member_mut(character)) else { return };
        if set {
            member.flags |= flag;
        } else {
            member.flags &= !flag;
        }
        let flags = member.flags;
        self.write(ChatWrite::SetFlags { chat_id, character, flags });
    }
}

/// `ChatChannelTextRequestHandler.ChatResultNotIn`: why a character cannot speak in a channel it is not in.
pub fn not_in(channel_type: u16) -> u8 {
    match channel_type {
        channel::PARTY | channel::INSTANCE => chat_result::NOT_IN_GROUP,
        channel::GUILD => chat_result::NOT_IN_GUILD,
        channel::GUILD_OFFICER => chat_result::NOT_GUILD_OFFICER,
        channel::SOCIETY => chat_result::NOT_IN_SOCIETY,
        channel::WAR_PARTY => chat_result::NOT_IN_WAR_PARTY,
        channel::WAR_PARTY_OFFICER => chat_result::NOT_WAR_PARTY_OFFICER,
        _ => chat_result::DOESNT_EXIST,
    }
}

/// Whether a chat line of this channel is for the social side (NexusForever's `GlobalChatManager.IsInternalChat`,
/// with the zone channel).
pub fn is_shared(channel_type: u16) -> bool {
    matches!(
        channel_type,
        channel::PARTY
            | channel::INSTANCE
            | channel::NEXUS
            | channel::TRADE
            | channel::CUSTOM
            | channel::GUILD
            | channel::SOCIETY
            | channel::WAR_PARTY
            | channel::COMMUNITY
            | channel::GUILD_OFFICER
            | channel::WAR_PARTY_OFFICER
            | channel::ZONE
    )
}

/// The characters in the game and their channels, shared by every connection.
#[derive(Debug)]
pub struct Social {
    state: Mutex<State>,
    /// Who ignores whom, kept by [`crate::friends`].
    ignores: Arc<Ignores>,
}

impl Social {
    /// No channel but the realm's, which are made in memory: without a chat database, custom channels last until the
    /// server stops.
    pub fn new(realm_id: u16, realm_name: String, channel_flags: HashMap<u32, u32>) -> Self {
        let mut state = State {
            realm_id,
            realm_name,
            present: HashMap::new(),
            channels: BTreeMap::new(),
            names: HashMap::new(),
            last_chat_id: 0,
            writes: None,
            channel_flags,
        };
        state.ensure_realm_channels();
        Self { state: Mutex::new(state), ignores: Arc::default() }
    }

    /// Who ignores whom, for [`crate::friends`] to keep.
    pub fn ignores(&self) -> Arc<Ignores> {
        self.ignores.clone()
    }

    /// Whether `listener` ignores `speaker` (StarCore: their lines do not reach it).
    pub fn ignored(&self, listener: u64, speaker: u64) -> bool {
        self.ignores.ignores(listener, speaker)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Takes the channels of the chat database, then writes the changes there in order. Returns the number of
    /// custom channels, and the task writing the changes, which ends once [`Social::close`] is called and every
    /// change is written. The realm channels that are missing are created (their rows are the first writes).
    ///
    /// The members of realm channels are dropped: they are the characters that were in the game. Group and guild
    /// channels are kept with their members, to be matched with the groups and guilds ([`Social::sync_groups`],
    /// [`Social::sync_guilds`]). Channels of other realms are left in the database, untouched.
    pub fn attach<S: ChatStore>(
        &self,
        rows: Vec<ChatChannelRow>,
        store: S,
    ) -> (usize, impl Future<Output = ()> + Send + 'static) {
        let (writes, ops) = mpsc::unbounded_channel();
        let mut state = self.state();
        state.channels.clear();
        state.names.clear();
        state.last_chat_id = rows.iter().map(|r| r.chat_id).max().unwrap_or(0);
        let realm = Some((REFERENCE_REALM, u64::from(state.realm_id)));
        for row in rows {
            let custom = row.channel_type == channel::CUSTOM && row.reference.is_none();
            let realm_channel = matches!(row.channel_type, channel::TRADE | channel::NEXUS) && row.reference == realm;
            let group = matches!(row.channel_type, channel::PARTY | channel::INSTANCE)
                && row.reference.is_some_and(|(kind, _)| kind == REFERENCE_GROUP);
            let guild =
                is_guild_channel(row.channel_type) && row.reference.is_some_and(|(kind, _)| kind == REFERENCE_GUILD);
            if !custom && !realm_channel && !group && !guild {
                continue;
            }
            let mut members = Vec::new();
            if custom || group || guild {
                for member in row.members {
                    state.names.insert(member.character, member.name);
                    members.push(Member { character: member.character, flags: member.flags });
                }
            }
            let channel = Channel {
                channel_type: row.channel_type,
                name: row.name,
                password: row.password,
                reference: row.reference,
                owner: if custom { row.owner } else { None },
                members,
            };
            state.channels.insert(row.chat_id, channel);
        }
        state.writes = Some(writes);
        state.ensure_realm_channels();
        (state.channels.values().filter(|c| c.is_custom()).count(), write_behind(store, ops))
    }

    /// No more changes: the task writing them ends once it has written those made so far.
    pub fn close(&self) {
        self.state().writes = None;
    }

    /// A character joins its group's channel (`GroupMemberAddedHandler`), made if the group has none. Not being a
    /// server side channel, the character is not told.
    pub fn group_join(&self, group_id: u64, open_world: bool, character_id: u64) {
        let mut state = self.state();
        let character = state.character(character_id);
        let chat_id = state.ensure_group_channel(group_id, open_world);
        state.add_member(chat_id, character);
    }

    /// A character leaves its group's channel (`GroupMemberRemovedHandler`), unannounced.
    pub fn group_leave(&self, group_id: u64, open_world: bool, character_id: u64) {
        let mut state = self.state();
        let character = state.character(character_id);
        if let Some(chat_id) = state.group_channel(group_id, open_world) {
            state.remove_member(chat_id, character, None, character);
        }
    }

    /// A group is disbanded: so is its channel (`GroupDisbandedHandler`).
    pub fn group_disband(&self, group_id: u64, open_world: bool) {
        self.state().disband_group_channel(group_id, open_world);
    }

    /// Matches the group channels to the groups: a group gets the channel it lacks, a channel the members it lacks (the chat
    /// database learning of those it does not know, as `GroupMemberAddedHandler` does) and loses those that left; the
    /// channels of groups that are gone are disbanded. For the groups the server starts with.
    pub fn sync_groups(&self, groups: &[GroupChannel]) {
        let wanted: Vec<Wanted<'_>> = groups
            .iter()
            .map(|(id, open_world, members)| (group_channel(*open_world), *id, members.as_slice()))
            .collect();
        self.state().sync_references(REFERENCE_GROUP, &wanted);
    }

    /// Matches the guild channels to the guilds, as [`Social::sync_groups`] does for groups. For the guilds the
    /// server starts with.
    pub fn sync_guilds(&self, channels: &[GuildChannel]) {
        let wanted: Vec<Wanted<'_>> =
            channels.iter().map(|(id, channel_type, members)| (*channel_type, *id, members.as_slice())).collect();
        self.state().sync_references(REFERENCE_GUILD, &wanted);
    }

    /// A member of a guild joins one of its channels, made if the guild lacks it (`GuildMemberAddedHandler`,
    /// `GuildMemberRankUpdatedHandler`); in the game, it is told if the server keeps the channel.
    pub fn guild_join(&self, channel_type: u16, guild_id: u64, character_id: u64, name: &str, faction: u32) {
        let mut state = self.state();
        let character = state.character(character_id);
        let chat_id = state.ensure_referenced_channel(channel_type, (REFERENCE_GUILD, guild_id));
        state.learn(character, name, faction);
        if state.add_member(chat_id, character).is_none() {
            return;
        }
        if let (Some(message), Some(present)) = (state.joined(chat_id, character), state.present(character)) {
            present.send(&message);
        }
    }

    /// A member of a guild leaves one of its channels (`GuildMemberRemovedHandler`, `GuildMemberRankUpdatedHandler`):
    /// in the game, it is told.
    pub fn guild_leave(&self, channel_type: u16, guild_id: u64, character_id: u64) {
        let mut state = self.state();
        let character = state.character(character_id);
        let Some(chat_id) = state.referenced_channel(channel_type, (REFERENCE_GUILD, guild_id)) else { return };
        let own = state.remove_member(chat_id, character, Some(leave_reason::LEAVE), character);
        if let Some(present) = state.present(character) {
            for message in own {
                present.send(&message);
            }
        }
    }

    /// A guild is disbanded: so are its channels (StarCore).
    pub fn guild_disband(&self, guild_id: u64) {
        let mut state = self.state();
        let gone: Vec<u64> = state
            .channels
            .iter()
            .filter(|(_, c)| c.reference == Some((REFERENCE_GUILD, guild_id)))
            .map(|(&id, _)| id)
            .collect();
        for chat_id in gone {
            state.channels.remove(&chat_id);
            state.write(ChatWrite::DeleteChannel { chat_id });
        }
    }

    /// Waits until the chat database has every change made so far.
    pub async fn flush(&self) {
        let (done, wait) = oneshot::channel();
        let sent = self.state().writes.as_ref().is_some_and(|writes| writes.send(Op::Flush(done)).is_ok());
        if sent {
            drop(wait.await);
        }
    }

    /// A character enters the world (NexusForever's `PlayerLoggedInHandler`): it is marked online, told of the
    /// channels it is in that the server keeps, joins the realm's channels (told of those the server keeps) and its
    /// zone's. Returns what its client must receive.
    pub fn login(&self, character_id: u64, online: Online, main_zone: Option<u32>) -> Vec<Vec<u8>> {
        let mut state = self.state();
        let character = state.character(character_id);
        state.write(ChatWrite::Character {
            character,
            name: online.name.clone(),
            realm_name: state.realm_name.clone(),
            faction: u32::from(online.faction),
            online: true,
        });
        state.names.insert(character, online.name.clone());
        state.present.insert(character_id, Present { online, zone_channel: None, who: (Instant::now(), 0) });
        let mut own: Vec<Vec<u8>> = state.channels.keys().filter_map(|&id| state.joined(id, character)).collect();
        for chat_id in state.realm_channels() {
            if state.add_member(chat_id, character).is_some() {
                own.extend(state.joined(chat_id, character));
            }
        }
        if let Some(main_zone) = main_zone {
            own.extend(Self::change_zone(&mut state, character_id, main_zone));
        }
        own
    }

    /// The character left the world (`PlayerLoggedOutHandler`): it leaves the realm's channels and is marked
    /// offline. Its custom channels keep it.
    pub fn logout(&self, character_id: u64) {
        let mut state = self.state();
        let character = state.character(character_id);
        if state.present.remove(&character_id).is_none() {
            return;
        }
        for chat_id in state.realm_channels() {
            if let Some(channel) = state.channels.get_mut(&chat_id) {
                channel.members.retain(|m| m.character != character);
            }
        }
        state.write(ChatWrite::Offline { character });
    }

    fn change_zone(state: &mut State, character_id: u64, main_zone: u32) -> Option<Vec<u8>> {
        let present = state.present.get_mut(&character_id)?;
        if present.zone_channel.replace(main_zone) == Some(main_zone) {
            return None;
        }
        let world_zone_id = u16::try_from(main_zone).ok()?;
        Some(packet(&ServerChatZoneChange { world_zone_id }))
    }

    /// The character stands in another zone: `/who` finds it there, and its zone channel follows its main zone.
    pub fn zone(&self, character_id: u64, zone: u16, main_zone: u32) -> Option<Vec<u8>> {
        let mut state = self.state();
        state.present.get_mut(&character_id)?.online.zone = zone;
        Self::change_zone(&mut state, character_id, main_zone)
    }

    pub fn level(&self, character_id: u64, level: u32) {
        if let Some(present) = self.state().present.get_mut(&character_id) {
            present.online.level = level;
        }
    }

    /// `ChatWhisperRequestHandler`: the recipient must be in the game, not the sender, and of the same faction.
    /// The sender gets `ServerChatAccept` naming the recipient, or `ServerChatWhisperFail`.
    pub fn whisper(&self, character_id: u64, whisper: ClientChatWhisper, formats: Vec<ChatFormat>) -> Vec<u8> {
        let state = self.state();
        let fail = || {
            packet(&ServerChatWhisperFail {
                character_to: whisper.to_name.clone(),
                is_account_whisper: whisper.is_account_whisper,
                chat_message_id: whisper.chat_message_id,
            })
        };
        let Some(sender) = state.present.get(&character_id) else { return fail() };
        let realm = whisper.to_realm_name.trim();
        if !realm.is_empty() && !realm.eq_ignore_ascii_case(&state.realm_name) {
            return fail();
        }
        let wanted = whisper.to_name.to_lowercase();
        let found = state.present.iter().find(|(_, p)| p.online.name.to_lowercase() == wanted);
        let Some((&recipient_id, recipient)) = found else { return fail() };
        // StarCore: a character that ignores the sender is as if absent.
        if recipient_id == character_id
            || recipient.online.faction != sender.online.faction
            || self.ignored(recipient_id, character_id)
        {
            return fail();
        }
        let channel_type = if whisper.is_account_whisper { channel::ACCOUNT_WHISPER } else { channel::WHISPER };
        recipient.send(&packet(&ServerChat {
            channel: NetChannel { channel_type, chat_id: 0 },
            from_name: sender.online.name.clone(),
            text: whisper.message,
            formats,
            ..Default::default()
        }));
        packet(&ServerChatAccept {
            chat_message_id: whisper.chat_message_id,
            sender_name: recipient.online.name.clone(),
            unit_id: sender.online.guid,
            ..Default::default()
        })
    }

    /// A chat line for a shared channel (`ChatChannelTextRequestHandler`, `ChatChannel.SendTextAsync`): the sender
    /// gets `ServerChatAccept` or `ServerChatResult`, the other members in the game the line (`ChatChannelTextHandler`),
    /// with the sender's unit if the channel shows chat bubbles and `sees(listener, sender)`, by guid.
    pub fn text(
        &self,
        character_id: u64,
        chat: ClientChat,
        formats: Vec<ChatFormat>,
        filter: &NameFilter,
        sees: &dyn Fn(u32, u32) -> bool,
    ) -> Vec<u8> {
        let state = self.state();
        let refuse = |result| {
            packet(&ServerChatResult {
                channel: chat.channel,
                chat_result: result,
                chat_message_id: chat.chat_message_id,
            })
        };
        let Some(sender) = state.present.get(&character_id) else { return refuse(not_in(chat.channel.channel_type)) };
        let character = state.character(character_id);
        let channel_type = chat.channel.channel_type;
        let line = |chat_id| ServerChat {
            channel: NetChannel { channel_type, chat_id },
            from_name: sender.online.name.clone(),
            text: chat.message.clone(),
            formats: formats.clone(),
            ..Default::default()
        };
        if channel_type == channel::ZONE {
            let Some(zone) = sender.zone_channel else { return refuse(chat_result::DOESNT_EXIST) };
            if !filter.is_chat_valid(&chat.message) {
                return refuse(chat_result::INVALID_MESSAGE_TEXT);
            }
            let message = packet(&line(0));
            let hears = |&(&id, p): &(&u64, &Present)| {
                id != character_id && p.zone_channel == Some(zone) && !self.ignored(id, character_id)
            };
            let same_zone = state.present.iter().filter(hears);
            for (_, present) in same_zone {
                present.send(&message);
            }
        } else {
            // The channel the client names if the character is in it, else its first of the type.
            let mine = |(_, c): &(&u64, &Channel)| c.channel_type == channel_type && c.member(character).is_some();
            let named = state.channels.get_key_value(&chat.channel.chat_id).filter(mine);
            let Some((&chat_id, channel)) = named.or_else(|| state.channels.iter().find(mine)) else {
                return refuse(not_in(channel_type));
            };
            if channel.member(character).is_some_and(|m| m.flags & member_flags::MUTED != 0) {
                return refuse(chat_result::NO_SPEAKING);
            }
            if !filter.is_chat_valid(&chat.message) {
                return refuse(chat_result::INVALID_MESSAGE_TEXT);
            }
            // `ChatChannelTextHandler`: the chat id only for the channels the server keeps.
            let line = line(if state.server_side(channel_type) { chat_id } else { 0 });
            let bubble = state.has_flag(channel_type, SHOW_CHAT_BUBBLE);
            let (message, with_unit) =
                (packet(&line), packet(&ServerChat { unit_id: sender.online.guid.into(), ..line }));
            let hears = |m: &&Member| m.character != character && !self.ignored(m.character.character_id, character_id);
            for member in channel.members.iter().filter(hears) {
                if let Some(present) = state.present(member.character) {
                    let shown = bubble && sees(present.online.guid, sender.online.guid);
                    present.send(if shown { &with_unit } else { &message });
                }
            }
        }
        packet(&ServerChatAccept {
            chat_message_id: chat.chat_message_id,
            sender_name: sender.online.name.clone(),
            unit_id: sender.online.guid,
            ..Default::default()
        })
    }

    /// `ChatChannelJoinHandler`: joins a custom channel, created if it does not exist. The character gets
    /// `ServerChatJoin`, or `ServerChatJoinResult` saying why not.
    pub fn join(&self, character_id: u64, join: ClientChatJoin, filter: &NameFilter) -> Vec<u8> {
        let mut state = self.state();
        let character = state.character(character_id);
        let result =
            |result| packet(&ServerChatJoinResult { channel_type: join.channel_type, name: join.name.clone(), result });
        if join.channel_type != channel::CUSTOM {
            // NexusForever's answer to the other types.
            return result(chat_result::THROTTLED);
        }
        if !state.present.contains_key(&character_id) {
            return result(chat_result::INVALID_CHARACTER_NAME);
        }
        if state.channels.values().filter(|c| c.member(character).is_some()).count() >= MAX_CHANNELS {
            return result(chat_result::TOO_MANY_CUSTOM_CHANNELS);
        }
        let wanted = join.name.to_lowercase();
        let existing = state.channels.iter().find(|(_, c)| {
            c.channel_type == join.channel_type && c.name.as_ref().is_some_and(|n| n.to_lowercase() == wanted)
        });
        let chat_id = match existing.map(|(&id, _)| id) {
            Some(chat_id) => chat_id,
            None => {
                if !filter.is_channel_name_valid(&join.name) {
                    return result(chat_result::BAD_NAME);
                }
                if !join.password.is_empty() && !filter.is_channel_password_valid(&join.password) {
                    return result(chat_result::BAD_PASSWORD);
                }
                state.last_chat_id += 1;
                let chat_id = state.last_chat_id;
                let password = (!join.password.is_empty()).then(|| join.password.clone());
                let channel = Channel {
                    channel_type: join.channel_type,
                    name: Some(join.name.clone()),
                    password: password.clone(),
                    reference: None,
                    owner: None,
                    members: Vec::new(),
                };
                state.channels.insert(chat_id, channel);
                state.write(ChatWrite::CreateChannel {
                    chat_id,
                    channel_type: join.channel_type,
                    name: Some(join.name.clone()),
                    password,
                    reference: None,
                });
                chat_id
            }
        };
        let channel = &state.channels[&chat_id];
        if channel.member(character).is_some() {
            return result(chat_result::ALREADY_MEMBER);
        }
        if channel.password.as_ref().is_some_and(|p| *p != join.password) {
            return result(chat_result::BAD_PASSWORD);
        }
        let flags = state.add_member(chat_id, character).unwrap_or_default();
        let channel = &state.channels[&chat_id];
        packet(&ServerChatJoin {
            channel: NetChannel { channel_type: channel.channel_type, chat_id },
            name: channel.name.clone().unwrap_or_default(),
            member_count: channel.members.len() as u32,
            flags,
            order: join.order,
        })
    }

    fn refusal(channel: NetChannel, result: Refusal) -> Vec<Vec<u8>> {
        vec![packet(&ServerChatResult { channel, chat_result: result, chat_message_id: 0 })]
    }

    /// `ChatChannel.LeaveAsync`: leaves a custom channel.
    pub fn leave(&self, character_id: u64, channel: NetChannel) -> Vec<Vec<u8>> {
        let mut state = self.state();
        let character = state.character(character_id);
        let checked = state.named_channel(channel.chat_id).and_then(|chat_id| {
            let found = &state.channels[&chat_id];
            if !found.is_custom() {
                return Err(chat_result::DOESNT_EXIST);
            }
            // NexusForever's answer when the character is not a member.
            found.member(character).map(|_| chat_id).ok_or(chat_result::ALREADY_MEMBER)
        });
        match checked {
            Ok(chat_id) => state.remove_member(chat_id, character, Some(leave_reason::LEAVE), character),
            Err(result) => Self::refusal(channel, result),
        }
    }

    /// `ChatChannel.KickMemberAsync`: an owner or moderator removes a member.
    pub fn kick(&self, character_id: u64, channel: NetChannel, name: &str) -> Vec<Vec<u8>> {
        let mut state = self.state();
        let character = state.character(character_id);
        let rights = member_flags::OWNER | member_flags::MODERATOR;
        match state.custom_target(channel.chat_id, character, rights, name) {
            Ok((source, target)) => {
                let chat_id = channel.chat_id;
                let mut own = state.remove_member(chat_id, target.character, Some(leave_reason::KICKED), character);
                own.extend(state.action(chat_id, source.character, Some(target.character), chat_action::KICKED));
                own
            }
            Err(result) => Self::refusal(channel, result),
        }
    }

    /// `ChatChannel.SetModeratorMemberAsync`: the owner makes a member a moderator, or no longer.
    pub fn moderator(&self, character_id: u64, channel: NetChannel, name: &str, set: bool) -> Vec<Vec<u8>> {
        let mut state = self.state();
        let character = state.character(character_id);
        match state.custom_target(channel.chat_id, character, member_flags::OWNER, name) {
            Ok((source, target)) => {
                state.flag(channel.chat_id, target.character, member_flags::MODERATOR, set);
                let action = if set { chat_action::ADD_MODERATOR } else { chat_action::REMOVE_MODERATOR };
                state.action(channel.chat_id, source.character, Some(target.character), action)
            }
            Err(result) => Self::refusal(channel, result),
        }
    }

    /// `ChatChannel.SetMuteMemberAsync`: an owner or moderator mutes a member, or no longer.
    pub fn mute(&self, character_id: u64, channel: NetChannel, name: &str, set: bool) -> Vec<Vec<u8>> {
        let mut state = self.state();
        let character = state.character(character_id);
        let rights = member_flags::OWNER | member_flags::MODERATOR;
        match state.custom_target(channel.chat_id, character, rights, name) {
            Ok((source, target)) => {
                state.flag(channel.chat_id, target.character, member_flags::MUTED, set);
                let action = if set { chat_action::MUTED } else { chat_action::UNMUTED };
                state.action(channel.chat_id, source.character, Some(target.character), action)
            }
            Err(result) => Self::refusal(channel, result),
        }
    }

    /// `ChatChannel.SetOwnerMemberAsync`: the owner hands the channel over.
    pub fn owner(&self, character_id: u64, channel: NetChannel, name: &str) -> Vec<Vec<u8>> {
        let mut state = self.state();
        let character = state.character(character_id);
        match state.custom_target(channel.chat_id, character, member_flags::OWNER, name) {
            Ok((source, target)) => {
                let chat_id = channel.chat_id;
                let flags = state.set_owner(chat_id, source.character, target.character).unwrap_or_default();
                let source_flags = source.flags & !member_flags::OWNER;
                state.write(ChatWrite::SetFlags { chat_id, character: source.character, flags: source_flags });
                state.write(ChatWrite::SetFlags { chat_id, character: target.character, flags });
                state.write(ChatWrite::SetOwner { chat_id, owner: Some(target.character) });
                state.action(chat_id, source.character, Some(target.character), chat_action::PASS_OWNER)
            }
            Err(result) => Self::refusal(channel, result),
        }
    }

    /// `ChatChannel.SetPasswordAsync`: the owner sets the password, or clears it with an empty one.
    pub fn password(
        &self,
        character_id: u64,
        channel: NetChannel,
        password: &str,
        filter: &NameFilter,
    ) -> Vec<Vec<u8>> {
        let mut state = self.state();
        let character = state.character(character_id);
        let checked = state.named_channel(channel.chat_id).and_then(|chat_id| {
            let found = &state.channels[&chat_id];
            if !found.is_custom() {
                return Err(chat_result::DOESNT_EXIST);
            }
            let member = found.member(character).ok_or(chat_result::NOT_MEMBER)?;
            if member.flags & member_flags::OWNER == 0 {
                return Err(chat_result::NO_PERMISSIONS);
            }
            if !filter.is_channel_password_valid(password) {
                return Err(chat_result::INVALID_PASSWORD_TEXT);
            }
            Ok(chat_id)
        });
        let chat_id = match checked {
            Ok(chat_id) => chat_id,
            Err(result) => return Self::refusal(channel, result),
        };
        let password = (!password.is_empty()).then(|| password.to_owned());
        let action = if password.is_some() { chat_action::ADD_PASSWORD } else { chat_action::REMOVE_PASSWORD };
        if let Some(found) = state.channels.get_mut(&chat_id) {
            found.password = password.clone();
        }
        state.write(ChatWrite::SetPassword { chat_id, password });
        state.action(chat_id, character, None, action)
    }

    /// `ChatChannel.ListMembersAsync`: the members of a channel the character is in, names and flags.
    pub fn list(&self, character_id: u64, channel: NetChannel) -> Vec<Vec<u8>> {
        let state = self.state();
        let character = state.character(character_id);
        let checked = state.named_channel(channel.chat_id).and_then(|chat_id| {
            let found = &state.channels[&chat_id];
            found.member(character).map(|_| found).ok_or(chat_result::NOT_MEMBER)
        });
        match checked {
            Ok(found) => vec![packet(&ServerChatList {
                channel_type: found.channel_type,
                chat_id: channel.chat_id,
                members: ChatMembers(found.members.iter().map(|m| (state.name(m.character), m.flags)).collect()),
            })],
            Err(result) => Self::refusal(channel, result),
        }
    }

    /// `/who` (NexusForever's character server, `WhoRequestHandler`): the characters in the game on this realm
    /// that match one of the criteria groups, by id, 50 at most.
    pub fn who(&self, character_id: u64, request: &ClientWhoRequest, now: Instant) -> Vec<u8> {
        let mut state = self.state();
        let Some(asker) = state.present.get_mut(&character_id) else {
            return packet(&ServerWhoResponse { players: Vec::new(), result: who_result::UNDER_COOLDOWN });
        };
        if now.duration_since(asker.who.0) >= WHO_WINDOW {
            asker.who = (now, 0);
        }
        if asker.who.1 >= WHO_PERMITS {
            return packet(&ServerWhoResponse { players: Vec::new(), result: who_result::UNDER_COOLDOWN });
        }
        asker.who.1 += 1;
        let groups = who_groups(request);
        let mut found: Vec<(&u64, &Present)> =
            state.present.iter().filter(|(_, p)| groups.iter().any(|g| who_matches(g, &p.online))).collect();
        found.sort_by_key(|&(&id, _)| id);
        let players = found
            .into_iter()
            .take(WHO_MAX_RESULTS)
            .map(|(_, p)| WhoPlayer {
                name: p.online.name.clone(),
                realm: state.realm_name.clone(),
                level: p.online.level,
                race: p.online.race,
                class: p.online.class,
                sex: p.online.sex,
                faction: p.online.faction,
                path: p.online.path,
                zone: p.online.zone,
            })
            .collect();
        packet(&ServerWhoResponse { players, result: who_result::OK })
    }

    /// The character ids of the channels' members, by chat id, for tests.
    #[cfg(test)]
    fn members(&self, chat_id: u64) -> Vec<(u64, u32)> {
        let state = self.state();
        state
            .channels
            .get(&chat_id)
            .map_or_else(Vec::new, |c| c.members.iter().map(|m| (m.character.character_id, m.flags)).collect())
    }
}

/// `QueryBuilder.Build`: each group count ends a group (counted from the first criterion); the criteria after the
/// last form the last group. Criteria of a group must all match. Without any criterion, everyone matches.
fn who_groups(request: &ClientWhoRequest) -> Vec<Vec<&WhoParameter>> {
    let parameters = &request.parameters;
    if parameters.is_empty() {
        return vec![Vec::new()];
    }
    let mut groups = Vec::new();
    let mut start = 0;
    for &end in &request.parameter_group_counts {
        let end = (end as usize).clamp(start, parameters.len());
        groups.push(parameters[start..end].iter().collect::<Vec<_>>());
        start = end;
    }
    groups.push(parameters[start..].iter().collect());
    // StarCore: an empty group matches nothing (NexusForever's query builder fails on it).
    groups.retain(|g: &Vec<&WhoParameter>| !g.is_empty());
    groups
}

fn who_matches(group: &[&WhoParameter], online: &Online) -> bool {
    group.iter().all(|parameter| who_parameter(parameter, online))
}

/// The `QueryParameter*` expressions.
fn who_parameter(parameter: &WhoParameter, online: &Online) -> bool {
    let name_contains = |text: &str| online.name.to_lowercase().contains(&text.to_lowercase());
    match parameter {
        WhoParameter::Level { bottom, top } => online.level >= *bottom && online.level < *top,
        WhoParameter::Race(race) => u16::from(online.race) == *race,
        WhoParameter::Path(path) => online.path == *path,
        WhoParameter::Class(class) => u16::from(online.class) == *class,
        WhoParameter::Zone(zone) => online.zone == *zone,
        // Nobody is in a guild yet.
        WhoParameter::Guild(_) => false,
        WhoParameter::Player(name) => name_contains(name),
        // `WhoParameterMappingExtensions`: the first of race, path, class and zone that is set, else the text as a
        // name.
        WhoParameter::Combo { search, race, path, class, world_zone_id, .. } => {
            if *race != 0 {
                u16::from(online.race) == *race
            } else if *path != NO_PATH {
                online.path == *path
            } else if *class != 0 {
                u16::from(online.class) == *class
            } else if *world_zone_id != 0 {
                online.zone == *world_zone_id
            } else {
                name_contains(search)
            }
        }
        WhoParameter::Faction(faction) => online.faction == *faction,
    }
}

/// Writes the chat database's changes in the order the world made them, until the world closes.
async fn write_behind<S: ChatStore>(store: S, mut ops: mpsc::UnboundedReceiver<Op>) {
    while let Some(op) = ops.recv().await {
        match op {
            Op::Write(write) => {
                if let Err(error) = store.write(&write).await {
                    tracing::warn!(%error, change = write_kind(&write), "chat database not updated");
                }
            }
            Op::Flush(done) => drop(done.send(())),
        }
    }
}

/// A write, for the log: without the passwords it may carry.
fn write_kind(write: &ChatWrite) -> &'static str {
    match write {
        ChatWrite::Character { .. } => "character",
        ChatWrite::Offline { .. } => "offline",
        ChatWrite::CreateChannel { .. } => "create channel",
        ChatWrite::DeleteChannel { .. } => "delete channel",
        ChatWrite::AddMember { .. } => "add member",
        ChatWrite::RemoveMember { .. } => "remove member",
        ChatWrite::SetFlags { .. } => "member flags",
        ChatWrite::SetOwner { .. } => "owner",
        ChatWrite::SetPassword { .. } => "password",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_database::{ChatMemberRow, MemoryChatStore};
    use starcore_protocol::Opcode;
    use starcore_protocol::Packet as ClientPacket;
    use starcore_protocol::message::ServerMessageRead;

    const REALM: u16 = 1;

    fn filter() -> NameFilter {
        NameFilter::new(&[("heck".into(), 0)])
    }

    fn online(guid: u32, name: &str, faction: u16) -> (Online, mpsc::UnboundedReceiver<Mail>) {
        let (outbox, inbox) = mpsc::unbounded_channel();
        let online = Online {
            guid,
            name: name.into(),
            faction,
            race: 1,
            class: 2,
            sex: 0,
            path: 3,
            level: 10,
            zone: 100,
            outbox,
        };
        (online, inbox)
    }

    fn parse(packet: &[u8]) -> ClientPacket {
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        ClientPacket { opcode, payload: packet[2..].to_vec(), encrypted: false }
    }

    fn decode<M: ServerMessageRead>(packet: &[u8]) -> M {
        parse(packet).decode_server::<M>().unwrap()
    }

    fn inbox(rx: &mut mpsc::UnboundedReceiver<Mail>) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        while let Ok(Mail::Packet(packet)) = rx.try_recv() {
            packets.push(packet.to_vec());
        }
        packets
    }

    fn opcodes(packets: &[Vec<u8>]) -> Vec<Opcode> {
        packets.iter().map(|p| parse(p).known_opcode().unwrap()).collect()
    }

    fn join(name: &str, password: &str) -> ClientChatJoin {
        ClientChatJoin { channel_type: channel::CUSTOM, name: name.into(), password: password.into(), order: 0 }
    }

    fn custom(chat_id: u64) -> NetChannel {
        NetChannel { channel_type: channel::CUSTOM, chat_id }
    }

    /// The flags of the client's `ChatChannel` table for the channels these tests use.
    fn flags() -> HashMap<u32, u32> {
        [(channel::SAY, 0x1d), (channel::PARTY, 0x1c), (channel::ZONE, 0x68c), (channel::TRADE, 0x68c)]
            .into_iter()
            .chain([(channel::CUSTOM, 0x84), (channel::NEXUS, 0x8ac)])
            .map(|(channel_type, flags)| (u32::from(channel_type), flags))
            .collect()
    }

    #[test]
    fn realm_channels_are_joined_at_login_and_left_at_logout() {
        let social = Social::new(REALM, "StarCore".into(), flags());
        let (alice, _inbox) = online(1, "Alice", 166);
        let joined: Vec<ServerChatJoin> = social.login(10, alice, None).iter().map(|p| decode(p)).collect();
        let channels: Vec<(NetChannel, u32)> = joined.iter().map(|j| (j.channel, j.member_count)).collect();
        let trade = NetChannel { channel_type: channel::TRADE, chat_id: 1 };
        let nexus = NetChannel { channel_type: channel::NEXUS, chat_id: 2 };
        assert_eq!(channels, [(trade, 1), (nexus, 1)], "the server keeps both");
        let (bob, _inbox) = online(2, "Bob", 166);
        assert_eq!(decode::<ServerChatJoin>(&social.login(20, bob, None)[0]).member_count, 2);
        social.logout(20);
        assert_eq!(social.members(1), [(10, 0)], "trade");
        assert_eq!(social.members(2), [(10, 0)], "nexus");
        social.logout(10);
        assert!(social.members(1).is_empty());
    }

    #[test]
    fn custom_channels_are_created_joined_listed_and_handed_over() {
        let social = Social::new(REALM, "StarCore".into(), flags());
        let (alice, mut alice_inbox) = online(1, "Alice", 166);
        let (bob, mut bob_inbox) = online(2, "Bob", 166);
        social.login(10, alice, None);
        social.login(20, bob, None);
        let filter = filter();

        let joined: ServerChatJoin = decode(&social.join(10, join("Rôlistes", "secret"), &filter));
        assert_eq!((joined.channel, joined.flags, joined.member_count), (custom(3), member_flags::OWNER, 1));
        let refused: ServerChatJoinResult = decode(&social.join(20, join("RÔLISTES", "faux"), &filter));
        assert_eq!(refused.result, chat_result::BAD_PASSWORD, "the same channel, any case");
        let joined: ServerChatJoin = decode(&social.join(20, join("rôlistes", "secret"), &filter));
        assert_eq!((joined.channel.chat_id, joined.flags, joined.member_count), (3, 0, 2));
        let again: ServerChatJoinResult = decode(&social.join(20, join("Rôlistes", "secret"), &filter));
        assert_eq!(again.result, chat_result::ALREADY_MEMBER);
        let bad: ServerChatJoinResult = decode(&social.join(20, join("Heck", ""), &filter));
        assert_eq!(bad.result, chat_result::BAD_NAME);
        let other: ServerChatJoinResult =
            decode(&social.join(20, ClientChatJoin { channel_type: channel::TRADE, ..join("x", "") }, &filter));
        assert_eq!(other.result, chat_result::THROTTLED);

        let list: ServerChatList = decode(&social.list(20, custom(3))[0]);
        assert_eq!(list.members.0, [("Alice".into(), member_flags::OWNER), ("Bob".into(), 0)]);

        // Bob may not kick; Alice makes him a moderator, then leaves: he owns the channel.
        let refused: ServerChatResult = decode(&social.kick(20, custom(3), "alice")[0]);
        assert_eq!(refused.chat_result, chat_result::NO_PERMISSIONS);
        let own = social.moderator(10, custom(3), "BOB", true);
        let action: ServerChatAction = decode(&own[0]);
        assert_eq!((action.name_actor.as_str(), action.name_acted_on.as_str()), ("Alice", "Bob"));
        assert_eq!(opcodes(&inbox(&mut bob_inbox)), [Opcode::ServerChatAction]);
        let own = social.leave(10, custom(3));
        let left: ServerChatLeave = decode(&own[0]);
        assert_eq!(left.leave, leave_reason::LEAVE);
        assert_eq!(social.members(3), [(20, member_flags::OWNER | member_flags::MODERATOR)]);
        let passed: ServerChatAction = decode(&inbox(&mut bob_inbox)[0]);
        assert_eq!(passed.action, chat_action::PASS_OWNER);
        assert!(inbox(&mut alice_inbox).is_empty(), "she left before the handover");

        // The last member leaves: the channel is gone.
        social.leave(20, custom(3));
        let gone: ServerChatResult = decode(&social.list(20, custom(3))[0]);
        assert_eq!(gone.chat_result, chat_result::DOESNT_EXIST);
    }

    #[test]
    fn channel_text_reaches_the_other_members_unless_muted() {
        let social = Social::new(REALM, "StarCore".into(), flags());
        let (alice, mut alice_inbox) = online(1, "Alice", 166);
        let (bob, mut bob_inbox) = online(2, "Bob", 166);
        social.login(10, alice, Some(13));
        social.login(20, bob, Some(13));
        let filter = filter();
        social.join(10, join("Rôlistes", ""), &filter);
        social.join(20, join("Rôlistes", ""), &filter);
        social.join(10, join("Autre", ""), &filter);
        inbox(&mut bob_inbox);
        // Nobody sees anybody: no chat bubble.
        let unseen = |_: u32, _: u32| false;

        let chat =
            |channel, text: &str| ClientChat { channel, message: text.into(), formats: vec![], chat_message_id: 5 };
        // The channel named, not Alice's first custom one.
        let accepted: ServerChatAccept = decode(&social.text(10, chat(custom(3), "Salut"), vec![], &filter, &unseen));
        assert_eq!((accepted.sender_name.as_str(), accepted.unit_id, accepted.chat_message_id), ("Alice", 1, 5));
        let heard: ServerChat = decode(&inbox(&mut bob_inbox)[0]);
        assert_eq!((heard.channel, heard.from_name.as_str(), heard.text.as_str()), (custom(3), "Alice", "Salut"));
        social.text(10, chat(custom(4), "Seule"), vec![], &filter, &unseen);
        assert!(inbox(&mut bob_inbox).is_empty(), "Bob is not in the other channel");

        // The realm channels carry their chat id, as the server keeps them; the zone channel none.
        let trade = NetChannel { channel_type: channel::TRADE, chat_id: 0 };
        social.text(10, chat(trade, "À vendre"), vec![], &filter, &unseen);
        let heard: ServerChat = decode(&inbox(&mut bob_inbox)[0]);
        assert_eq!(heard.channel, NetChannel { channel_type: channel::TRADE, chat_id: 1 });
        social.text(
            10,
            chat(NetChannel { channel_type: channel::ZONE, chat_id: 0 }, "Algoroc"),
            vec![],
            &filter,
            &unseen,
        );
        assert_eq!(decode::<ServerChat>(&inbox(&mut bob_inbox)[0]).channel.channel_type, channel::ZONE);
        social.zone(20, 200, 16);
        social.text(
            10,
            chat(NetChannel { channel_type: channel::ZONE, chat_id: 0 }, "Encore"),
            vec![],
            &filter,
            &unseen,
        );
        assert!(inbox(&mut bob_inbox).is_empty(), "Bob went to another main zone");

        // Alice mutes Bob, who may no longer speak; filtered text is refused; no party yet.
        social.mute(10, custom(3), "Bob", true);
        assert_eq!(opcodes(&inbox(&mut bob_inbox)), [Opcode::ServerChatAction], "Bob is told");
        let muted: ServerChatResult = decode(&social.text(20, chat(custom(3), "Hé"), vec![], &filter, &unseen));
        assert_eq!(muted.chat_result, chat_result::NO_SPEAKING);
        let filtered: ServerChatResult = decode(&social.text(10, chat(custom(3), "heck"), vec![], &filter, &unseen));
        assert_eq!(filtered.chat_result, chat_result::INVALID_MESSAGE_TEXT);
        let party = NetChannel { channel_type: channel::PARTY, chat_id: 0 };
        let party: ServerChatResult = decode(&social.text(10, chat(party, "Groupe"), vec![], &filter, &unseen));
        assert_eq!(party.chat_result, chat_result::NOT_IN_GROUP);
        inbox(&mut alice_inbox);

        // Kicked, Bob is told he left.
        social.kick(10, custom(3), "bob");
        let packets = inbox(&mut bob_inbox);
        assert_eq!(decode::<ServerChatLeave>(&packets[0]).leave, leave_reason::KICKED);
        assert_eq!(packets.len(), 1, "the kick action goes to the members left");
    }

    #[test]
    fn whispers_need_someone_of_the_same_faction_in_the_game() {
        let social = Social::new(REALM, "StarCore".into(), flags());
        let (alice, _alice_inbox) = online(1, "Alice", 166);
        let (bob, mut bob_inbox) = online(2, "Bob", 166);
        let (carl, _carl_inbox) = online(3, "Carl", 167);
        social.login(10, alice, None);
        social.login(20, bob, None);
        social.login(30, carl, None);
        let whisper = |to: &str, realm: &str| ClientChatWhisper {
            to_name: to.into(),
            to_realm_name: realm.into(),
            message: "Psst".into(),
            formats: vec![],
            chat_message_id: 9,
            is_account_whisper: false,
        };
        let accepted: ServerChatAccept = decode(&social.whisper(10, whisper("bob", ""), vec![]));
        assert_eq!((accepted.sender_name.as_str(), accepted.unit_id), ("Bob", 1), "named after the recipient");
        let heard: ServerChat = decode(&inbox(&mut bob_inbox)[0]);
        assert_eq!((heard.channel.channel_type, heard.from_name.as_str()), (channel::WHISPER, "Alice"));
        for (to, realm) in [("Carl", ""), ("Alice", ""), ("Nobody", ""), ("Bob", "Elsewhere")] {
            let failed: ServerChatWhisperFail = decode(&social.whisper(10, whisper(to, realm), vec![]));
            assert_eq!((failed.character_to.as_str(), failed.chat_message_id), (to, 9));
        }
        social.whisper(10, whisper("Bob", "starcore"), vec![]);
        assert_eq!(inbox(&mut bob_inbox).len(), 1, "this realm, named");
    }

    #[test]
    fn who_lists_by_groups_of_criteria_and_limits_the_rate() {
        let social = Social::new(REALM, "StarCore".into(), flags());
        let (alice, _a) = online(1, "Alice", 166);
        let (mut bob, _b) = online(2, "Bobby", 167);
        bob.level = 30;
        social.login(20, bob, None);
        social.login(10, alice, None);
        let names = |request: &ClientWhoRequest, now| {
            let response: ServerWhoResponse = decode(&social.who(10, request, now));
            (response.result, response.players.into_iter().map(|p| p.name).collect::<Vec<_>>())
        };
        let now = Instant::now();
        let everyone = ClientWhoRequest::default();
        assert_eq!(names(&everyone, now), (who_result::OK, vec!["Alice".into(), "Bobby".into()]));
        let level = ClientWhoRequest {
            parameters: vec![WhoParameter::Level { bottom: 10, top: 30 }, WhoParameter::Faction(166)],
            parameter_group_counts: vec![],
        };
        assert_eq!(names(&level, now).1, ["Alice"], "the top level excluded; both criteria");
        let either = ClientWhoRequest {
            parameters: vec![WhoParameter::Player("ali".into()), WhoParameter::Player("BOB".into())],
            parameter_group_counts: vec![1],
        };
        assert_eq!(names(&either, now).1, ["Alice", "Bobby"], "one group or the other");
        let combo = WhoParameter::Combo {
            search: "bob".into(),
            race: 0,
            path: NO_PATH,
            class: 0,
            world_zone_id: 0,
            world_zone_id2: 0,
        };
        let request = ClientWhoRequest { parameters: vec![combo], parameter_group_counts: vec![] };
        assert_eq!(names(&request, now).1, ["Bobby"], "the search box, as a name");
        for _ in 0..6 {
            names(&everyone, now);
        }
        assert_eq!(names(&everyone, now).0, who_result::UNDER_COOLDOWN, "11th request of the minute");
        assert_eq!(names(&everyone, now + WHO_WINDOW).0, who_result::OK, "the next minute");
    }

    #[tokio::test]
    async fn a_group_has_a_channel_its_members_speak_in_kept_in_the_chat_database() {
        let store = MemoryChatStore::new();
        let social = Social::new(REALM, "StarCore".into(), flags());
        let (_, writer) = social.attach(Vec::new(), store.clone());
        let writer = tokio::spawn(writer);
        let (alice, _alice_inbox) = online(1, "Alice", 166);
        let (bob, mut bob_inbox) = online(2, "Bob", 166);
        let (carol, mut carol_inbox) = online(3, "Carol", 166);
        social.login(10, alice, None);
        social.login(20, bob, None);
        social.login(30, carol, None);
        let filter = filter();
        let party = NetChannel { channel_type: channel::PARTY, chat_id: 0 };
        let chat =
            |text: &str| ClientChat { channel: party, message: text.into(), formats: vec![], chat_message_id: 1 };

        social.group_join(5, true, 10);
        social.group_join(5, true, 20);
        // Bob sees Alice: her line shows over her head for him.
        let sees = |viewer: u32, speaker: u32| (viewer, speaker) == (2, 1);
        decode::<ServerChatAccept>(&social.text(10, chat("Groupe !"), vec![], &filter, &sees));
        let heard: ServerChat = decode(&inbox(&mut bob_inbox)[0]);
        assert_eq!((heard.channel, heard.unit_id, heard.text.as_str()), (party, 1, "Groupe !"), "no chat id");
        assert!(inbox(&mut carol_inbox).is_empty(), "Carol is not in the group");
        let refused: ServerChatResult = decode(&social.text(30, chat("Moi ?"), vec![], &filter, &sees));
        assert_eq!(refused.chat_result, chat_result::NOT_IN_GROUP);

        social.group_leave(5, true, 20);
        social.text(10, chat("Seule"), vec![], &filter, &sees);
        assert!(inbox(&mut bob_inbox).is_empty(), "Bob left the group");
        social.flush().await;
        let kept =
            || -> Vec<_> { store.channels().iter().map(|c| (c.channel_type, c.reference, c.members.len())).collect() };
        assert!(kept().contains(&(channel::PARTY, Some((REFERENCE_GROUP, 5)), 1)), "{:?}", kept());

        // At startup the channels follow the groups: group 5 is gone, group 6 has Alice and Carol.
        social.sync_groups(&[(6, true, vec![(10, "Alice".into(), 166), (30, "Carol".into(), 166)])]);
        social.text(30, chat("Nouveau"), vec![], &filter, &sees);
        social.flush().await;
        assert!(!kept().iter().any(|c| c.1 == Some((REFERENCE_GROUP, 5))), "{:?}", kept());
        assert!(kept().contains(&(channel::PARTY, Some((REFERENCE_GROUP, 6)), 2)), "{:?}", kept());
        social.group_disband(6, true);
        social.flush().await;
        assert!(!store.channels().iter().any(|c| c.reference.is_some_and(|(kind, _)| kind == REFERENCE_GROUP)));
        social.close();
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn a_guild_has_channels_its_members_speak_in_kept_in_the_chat_database() {
        let store = MemoryChatStore::new();
        // A guild channel of a previous run, with Carol in it.
        let carol = ChatCharacter { character_id: 30, realm_id: REALM };
        store.add_channel(ChatChannelRow {
            chat_id: 4,
            channel_type: channel::GUILD,
            name: None,
            password: None,
            reference: Some((REFERENCE_GUILD, 2)),
            owner: None,
            members: vec![ChatMemberRow { character: carol, flags: 0, name: String::new() }],
        });
        let mut flags = flags();
        flags.extend([(u32::from(channel::GUILD), 0x84), (u32::from(channel::GUILD_OFFICER), 0x84)]);
        let social = Social::new(REALM, "StarCore".into(), flags);
        let (_, writer) = social.attach(store.chat_channels().await.unwrap(), store.clone());
        let writer = tokio::spawn(writer);
        let (alice, mut alice_inbox) = online(1, "Alice", 166);
        let (bob, mut bob_inbox) = online(2, "Bob", 166);
        social.login(10, alice, None);
        social.login(20, bob, None);
        inbox(&mut alice_inbox);
        let filter = filter();
        let guild = NetChannel { channel_type: channel::GUILD, chat_id: 0 };
        let chat =
            |text: &str| ClientChat { channel: guild, message: text.into(), formats: vec![], chat_message_id: 1 };
        let sees = |_: u32, _: u32| false;

        // Guild 1 is new: its channel is made; its members are told they are in it.
        social.guild_join(channel::GUILD, 1, 10, "Alice", 166);
        social.guild_join(channel::GUILD_OFFICER, 1, 10, "Alice", 166);
        social.guild_join(channel::GUILD, 1, 20, "Bob", 166);
        let joined: Vec<ServerChatJoin> = inbox(&mut alice_inbox).iter().map(|p| decode(p)).collect();
        let joined: Vec<(u16, u32)> = joined.iter().map(|j| (j.channel.channel_type, j.member_count)).collect();
        assert_eq!(joined, [(channel::GUILD, 1), (channel::GUILD_OFFICER, 1)]);
        let joined: ServerChatJoin = decode(&inbox(&mut bob_inbox)[0]);
        let guild_chat = joined.channel.chat_id;
        decode::<ServerChatAccept>(&social.text(10, chat("Guilde !"), vec![], &filter, &sees));
        let heard: ServerChat = decode(&inbox(&mut bob_inbox)[0]);
        assert_eq!((heard.channel.chat_id, heard.text.as_str()), (guild_chat, "Guilde !"));
        social.guild_leave(channel::GUILD, 1, 20);
        let left: ServerChatLeave = decode(&inbox(&mut bob_inbox)[0]);
        assert_eq!((left.channel.chat_id, left.leave), (guild_chat, leave_reason::LEAVE));
        let refused: ServerChatResult = decode(&social.text(20, chat("Moi ?"), vec![], &filter, &sees));
        assert_eq!(refused.chat_result, chat_result::NOT_IN_GUILD);

        // At startup the channels follow the guilds: guild 2 is gone, guild 1 has Alice and Dave, unknown so far.
        let members = vec![(10, "Alice".into(), 166), (40, "Dave".into(), 166)];
        social
            .sync_guilds(&[(1, channel::GUILD, members), (1, channel::GUILD_OFFICER, vec![(10, "Alice".into(), 166)])]);
        social.flush().await;
        let kept = || -> Vec<_> {
            let channels = store.channels();
            channels
                .iter()
                .filter(|c| c.reference.is_some_and(|(kind, _)| kind == REFERENCE_GUILD))
                .map(|c| (c.channel_type, c.reference, c.members.len()))
                .collect()
        };
        let expected =
            [(channel::GUILD, Some((REFERENCE_GUILD, 1)), 2), (channel::GUILD_OFFICER, Some((REFERENCE_GUILD, 1)), 1)];
        assert_eq!(kept(), expected);
        let dave = ChatCharacter { character_id: 40, realm_id: REALM };
        assert_eq!(store.character(dave).map(|c| c.name), Some("Dave".into()));
        social.guild_disband(1);
        social.flush().await;
        assert!(kept().is_empty());
        social.close();
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn the_chat_database_gets_the_custom_channels() {
        let store = MemoryChatStore::new();
        let alice = ChatCharacter { character_id: 10, realm_id: REALM };
        let other_realm = ChatCharacter { character_id: 5, realm_id: 2 };
        store
            .write(&ChatWrite::Character {
                character: other_realm,
                name: "Far".into(),
                realm_name: "B".into(),
                faction: 166,
                online: true,
            })
            .await
            .unwrap();
        store.add_channel(ChatChannelRow {
            chat_id: 7,
            channel_type: channel::CUSTOM,
            name: Some("Ancien".into()),
            password: None,
            reference: None,
            owner: Some(other_realm),
            members: vec![ChatMemberRow { character: other_realm, flags: member_flags::OWNER, name: String::new() }],
        });
        let social = Social::new(REALM, "StarCore".into(), flags());
        let (custom, writer) = social.attach(store.chat_channels().await.unwrap(), store.clone());
        assert_eq!(custom, 1);
        let writer = tokio::spawn(writer);
        let (online, _inbox) = online(1, "Alice", 166);
        social.login(10, online, None);
        let joined: ServerChatJoin = decode(&social.join(10, join("Ancien", ""), &filter()));
        assert_eq!((joined.channel.chat_id, joined.member_count), (7, 2));
        social.join(10, join("Neuf", ""), &filter());
        social.logout(10);
        social.flush().await;
        social.close();
        writer.await.unwrap();

        let channels = store.channels();
        let summary: Vec<(u64, u16, Option<&str>, usize)> =
            channels.iter().map(|c| (c.chat_id, c.channel_type, c.name.as_deref(), c.members.len())).collect();
        assert_eq!(
            summary,
            [
                (7, channel::CUSTOM, Some("Ancien"), 2),
                (8, channel::TRADE, None, 0),
                (9, channel::NEXUS, None, 0),
                (10, channel::CUSTOM, Some("Neuf"), 1)
            ],
            "the realm channels created after the highest id; no realm membership written"
        );
        assert_eq!(channels[3].owner, Some(alice));
        assert!(!store.character(alice).unwrap().online, "offline after logout");
    }
}
