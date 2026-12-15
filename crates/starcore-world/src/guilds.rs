//! Guilds: NexusForever's `GlobalGuildManager`, its guilds (`GuildBase` and the types built on it) and each
//! character's `GuildManager`, in one place.
//!
//! Every type is handled the same way: guilds, circles (up to five per character), war parties and arena teams.
//! Communities need a house, which StarCore lacks: registering one is refused, and those of the database are kept as
//! they are. Guilds live in memory, loaded at startup from the character database (its `guild` tables) and written
//! back behind the world, in order ([`Guilds::attach`]). Without the character database, guilds last until the
//! server stops.
//!
//! Every message goes through the outboxes of the characters in the game, the one acting included. What a character's
//! entity shows of its guilds (the guild under its name, its guilds, its holomark) goes to its connection as a
//! [`Mail::Guild`]; the guilds' chat channels change through [`GuildHooks`].
//!
//! Deliberate differences from NexusForever:
//! - creating a guild costs its price (NexusForever only checks that the character can afford it);
//! - the leader can hand the guild over (`MakeLeader`): the new leader takes the first rank, the old one the next
//!   rank down. NexusForever does not handle it, so that a leader could never leave its guild; promoting a member
//!   now stops below the leader's rank (NexusForever made a second leader);
//! - the rank names given at creation are checked like those renamed (NexusForever skips it), and the guild info like
//!   a 400 character text (NexusForever checks it as a guild name, 3 to 30 characters);
//! - only characters of the inviter's faction can be invited (NexusForever invites anyone), and members are refused
//!   at once;
//! - an invite that can no longer be accepted (the guild full or gone) is dropped (NexusForever keeps it forever),
//!   and so is that of a character leaving the game; declining always works;
//! - a member that is not in the game can be kicked (NexusForever fails on it);
//! - `ServerGuildMemberRemove` carries the guild's member counts (NexusForever leaves them 0);
//! - changing a rank's permissions moves its members in or out of the guild's chat channels (NexusForever only does
//!   it when a member changes rank), and a disbanded guild's channels go with it;
//! - a deleted character leaves its guilds, and characters that are gone leave them at startup;
//! - the holomark shows while the guild is the one under the character's name (NexusForever also shows it at login
//!   when another guild is), and those who see the character are told when its guilds change
//!   (`ServerUnitMemberOfGuildChange`, which NexusForever never sends);
//! - the operations NexusForever does not handle (the bank, perks, renaming, votes...) are answered
//!   `UnableToProcess` (NexusForever sends a debug chat line); the guild-only ones get `NotAGuild` from other types.
//!
//! The dyes of a standard last until the server stops: NexusForever's schema has no column for them.

use crate::game::channel;
use crate::game_data::GameData;
use crate::names::NameFilter;
use crate::player::packet;
use crate::players::{Mail, Outbox, shared};
use crate::social::GuildChannel;
use chrono::{NaiveDateTime, Utc};
use starcore_database::{
    GuildCharacterRow, GuildDataRow, GuildMemberRow, GuildRankRow, GuildRow, GuildRows, GuildStore, GuildWrite,
};
use starcore_protocol::messages::guild::{
    ClientGuildOperation, ClientGuildRegister, GuildData, GuildInfo, GuildList, GuildMember, GuildRank, GuildStandard,
    GuildWithdrawalInfo, ServerGuildFlagsUpdate, ServerGuildInfoMessageUpdate, ServerGuildInit, ServerGuildInvite,
    ServerGuildJoin, ServerGuildMemberChange, ServerGuildMemberRemove, ServerGuildMotdUpdate, ServerGuildRankChange,
    ServerGuildRemove, ServerGuildResult, ServerGuildRoster, StandardPart, guild_flags, guild_result, guild_type,
    operation, rank_permission, standard_part_type,
};
use starcore_protocol::messages::world::{Identity, ItemVisual};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::{mpsc, oneshot};

/// The ranks every guild has (`GuildBase.InitialiseRanks`): the leader's, the council's and the members'.
const LEADER_RANK: u8 = 0;
const COUNCIL_RANK: u8 = 1;
const MEMBER_RANK: u8 = 9;
/// Ranks 2 to 8 are the ones a guild may add and delete.
const RANK_COUNT: usize = 10;

/// `CharacterFlag`s of the holomark.
pub const HOLOMARK_HIDE_LEFT: u32 = 0x20;
pub const HOLOMARK_HIDE_RIGHT: u32 = 0x40;
pub const HOLOMARK_HIDE_BACK: u32 = 0x80;
pub const HOLOMARK_NEAR: u32 = 0x200;

/// `ItemSlot`s of the holomark, in the order `GuildManager.UpdateHolomark` adds them.
const SLOT_SCAN_LINES: u8 = 52;
const SLOT_BACKGROUND: u8 = 54;
const SLOT_FOREGROUND: u8 = 55;
const SLOT_CHEST: u8 = 56;
const SLOT_BACK: u8 = 61;
const SLOT_SHOULDER_LEFT: u8 = 62;
const SLOT_SHOULDER_RIGHT: u8 = 63;
pub const HOLOMARK_SLOTS: [u8; 7] =
    [SLOT_SCAN_LINES, SLOT_BACKGROUND, SLOT_FOREGROUND, SLOT_CHEST, SLOT_BACK, SLOT_SHOULDER_LEFT, SLOT_SHOULDER_RIGHT];
/// The item displays of the holomark's frame: the chest's, then the back's and the shoulders' (far, near).
const DISPLAY_CHEST: u16 = 5411;
const DISPLAY_BACK: (u16, u16) = (5580, 7163);
const DISPLAY_SHOULDER_LEFT: (u16, u16) = (5581, 7164);
const DISPLAY_SHOULDER_RIGHT: (u16, u16) = (5582, 7165);

/// `UserText` limits, in UTF-16 units: `GuildName`, `GuildRankName`, `GuildMessageOfTheDay`, `GuildMemberNote` and
/// `GuildInfoMessage`.
const NAME_LENGTH: (usize, usize) = (3, 30);
const RANK_NAME_LENGTH: (usize, usize) = (1, 16);
const MESSAGE_OF_THE_DAY_MAX: usize = 200;
const NOTE_MAX: usize = 32;
const INFO_MAX: usize = 400;

/// `GameFormula` 764: what creating a guild costs (`dataint0`, in credits), as the client's `GuildLib.GetCreateCost`
/// shows it.
pub const REGISTER_COST_FORMULA: u32 = 764;
/// `CurrencyType.Credits`.
pub const CREDITS: u8 = 1;

/// `GuildBase.MaxMembers` of each type.
fn max_members(kind: u8) -> usize {
    match kind {
        guild_type::GUILD => 40,
        guild_type::CIRCLE | guild_type::COMMUNITY => 20,
        guild_type::WAR_PARTY => 30,
        guild_type::ARENA_TEAM_2V2 => 2,
        guild_type::ARENA_TEAM_3V3 => 3,
        guild_type::ARENA_TEAM_5V5 => 5,
        _ => 0,
    }
}

/// `GuildManager.GetMaximumGuildTypeCount`: how many of a type a character may be in.
fn max_per_character(kind: u8) -> usize {
    if kind == guild_type::CIRCLE { 5 } else { 1 }
}

/// `GuildManager.GetMaximumGuildTypeError`.
fn too_many(kind: u8) -> u8 {
    match kind {
        guild_type::GUILD => guild_result::AT_MAX_GUILD_COUNT,
        guild_type::WAR_PARTY => guild_result::MAX_WAR_PARTY_COUNT,
        guild_type::CIRCLE => guild_result::AT_MAX_CIRCLE_COUNT,
        guild_type::COMMUNITY => guild_result::AT_MAX_COMMUNITY_COUNT,
        _ => guild_result::MAX_ARENA_TEAM_COUNT,
    }
}

/// The chat channels of a type (`GuildChannelDataManager`): its members' and its officers'.
fn chat_channels(kind: u8) -> (Option<u16>, Option<u16>) {
    match kind {
        guild_type::GUILD => (Some(channel::GUILD), Some(channel::GUILD_OFFICER)),
        guild_type::CIRCLE => (Some(channel::SOCIETY), None),
        guild_type::WAR_PARTY => (Some(channel::WAR_PARTY), Some(channel::WAR_PARTY_OFFICER)),
        guild_type::COMMUNITY => (Some(channel::COMMUNITY), None),
        _ => (None, None),
    }
}

/// The channels a rank's permissions open, of those of a type.
fn rank_channels(kind: u8, permissions: u32) -> Vec<u16> {
    let (main, officer) = chat_channels(kind);
    let main = main.filter(|_| permissions & rank_permission::MEMBER_CHAT != 0);
    let officer = officer.filter(|_| permissions & rank_permission::OFFICER_CHAT != 0);
    main.into_iter().chain(officer).collect()
}

/// `TextFilterManager.IsTextValid(text)` and `IsTextValid(text, userText)` for a length range.
fn text_valid(names: &NameFilter, text: &str, (min, max): (usize, usize)) -> bool {
    let length = text.encode_utf16().count();
    names.has_no_filter_word(text) && length >= min && length <= max
}

/// Days from now back to `then`, as NexusForever sends them: negative (`-(now - then).TotalDays`).
fn days_ago(then: NaiveDateTime) -> f32 {
    let elapsed = Utc::now().naive_utc() - then;
    -(elapsed.num_milliseconds() as f64 / 86_400_000.0) as f32
}

/// What a character's entity shows of its guilds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuildLook {
    /// The guild under its name (`PlayerEntityModel.GuildName` and `GuildType`): empty and 0 for none.
    pub name: String,
    pub guild_type: u8,
    /// Its guilds (`PlayerEntityModel.GuildIds`), by id.
    pub guild_ids: Vec<u64>,
    /// The holomark's item visuals, in [`HOLOMARK_SLOTS`] order: none unless the guild under its name is a guild.
    pub holomark: Vec<ItemVisual>,
    /// Its `CharacterFlag`s, the holomark's settings among them.
    pub flags: u32,
}

/// What changes elsewhere because of the guilds: their chat channels.
pub trait GuildHooks {
    /// A member joins a channel of its guild, made if the guild lacks it.
    fn join_channel(&self, channel_type: u16, guild_id: u64, character_id: u64, name: &str, faction: u32);
    /// A member leaves a channel of its guild.
    fn leave_channel(&self, channel_type: u16, guild_id: u64, character_id: u64);
    /// A guild is disbanded: its channels go.
    fn disband_channels(&self, guild_id: u64);
}

/// A character entering the game, as the guilds know it.
#[derive(Debug)]
pub struct Login {
    pub character_id: u64,
    pub name: String,
    pub sex: u8,
    pub class: u8,
    pub path: u8,
    pub faction: u16,
    pub level: u32,
    /// Its saved `CharacterFlag`s: those the guilds changed since win.
    pub flags: u32,
    pub outbox: Outbox,
}

/// What the writer task receives.
#[derive(Debug)]
enum Op {
    Write(GuildWrite),
    Flush(oneshot::Sender<()>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rank {
    name: String,
    permissions: u32,
    bank: u64,
    money: u64,
    repair: u64,
}

impl Rank {
    fn new(name: &str, permissions: u32, limits: u64) -> Self {
        Self { name: name.into(), permissions, bank: limits, money: limits, repair: limits }
    }

    fn row(&self, index: u8) -> GuildRankRow {
        GuildRankRow {
            index,
            name: self.name.clone(),
            permission: self.permissions,
            bank_withdraw_permission: self.bank,
            money_withdrawal_limit: self.money,
            repair_limit: self.repair,
        }
    }

    fn build(&self) -> GuildRank {
        GuildRank {
            name: self.name.clone(),
            permissions: self.permissions,
            bank_withdrawal_permissions: self.bank,
            money_withdrawal_limit: self.money,
            repair_limit: self.repair,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Member {
    rank: u8,
    note: String,
    /// -1: none.
    plot: i32,
}

impl Member {
    fn row(&self, character_id: u64) -> GuildMemberRow {
        GuildMemberRow { character_id, rank: self.rank, note: self.note.clone(), community_plot_reservation: self.plot }
    }
}

#[derive(Debug, Clone)]
struct Guild {
    kind: u8,
    name: String,
    flags: u32,
    leader: Option<u64>,
    /// UTC.
    created: NaiveDateTime,
    ranks: BTreeMap<u8, Rank>,
    members: BTreeMap<u64, Member>,
    message_of_the_day: String,
    info: String,
    /// Guilds only: the others send an empty one.
    standard: GuildStandard,
    /// The item displays of the standard's scan lines, background and foreground (`itemDisplayIdStandard`).
    holomark: [u16; 3],
}

impl Guild {
    fn permissions(&self, character_id: u64) -> u32 {
        let rank = self.members.get(&character_id).map(|m| m.rank);
        rank.and_then(|rank| self.ranks.get(&rank)).map_or(0, |r| r.permissions)
    }

    fn has(&self, character_id: u64, permission: u32) -> bool {
        self.permissions(character_id) & permission != 0
    }

    /// `GuildBase.GetPromotedRank`: the next rank up.
    fn rank_above(&self, index: u8) -> Option<u8> {
        self.ranks.range(..index).next_back().map(|(&i, _)| i)
    }

    /// `GuildBase.GetDemotedRank`: the next rank down.
    fn rank_below(&self, index: u8) -> Option<u8> {
        self.ranks.range(index + 1..).next().map(|(&i, _)| i)
    }

    /// `GuildBase.RankExists`, ignoring case.
    fn rank_named(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.ranks.values().any(|r| r.name.to_lowercase() == name)
    }

    /// `GuildBase.GetGuildRanksPackets`: ten slots, empty where there is no rank.
    fn net_ranks(&self) -> [GuildRank; RANK_COUNT] {
        std::array::from_fn(|i| self.ranks.get(&(i as u8)).map(Rank::build).unwrap_or_default())
    }
}

/// A character's pending invite (`GuildManager.pendingInvite`): one at a time.
#[derive(Debug, Clone, Copy)]
struct Invite {
    guild_id: u64,
    inviter: u64,
}

#[derive(Debug)]
struct Online {
    outbox: Outbox,
}

#[derive(Debug)]
struct State {
    realm_id: u16,
    /// The characters the guilds know: their members, the characters in the game, by id.
    characters: HashMap<u64, GuildCharacterRow>,
    online: HashMap<u64, Online>,
    guilds: BTreeMap<u64, Guild>,
    /// By invitee.
    invites: HashMap<u64, Invite>,
    /// The `CharacterFlag`s of the characters, as last known.
    flags: HashMap<u64, u32>,
    last_guild_id: u64,
    writes: Option<mpsc::UnboundedSender<Op>>,
}

/// A refusal: the `GuildResult`, its reference id and its reference text.
type Refusal = (u8, u32, String);

fn refuse(result: u8) -> Refusal {
    (result, 0, String::new())
}

fn refuse_named(result: u8, name: &str) -> Refusal {
    (result, 0, name.into())
}

impl State {
    fn write(&self, write: GuildWrite) {
        if let Some(writes) = &self.writes {
            drop(writes.send(Op::Write(write)));
        }
    }

    fn identity(&self, id: u64) -> Identity {
        Identity { realm_id: self.realm_id, id }
    }

    fn send(&self, character_id: u64, message: &[u8]) {
        if let Some(online) = self.online.get(&character_id) {
            drop(online.outbox.send(Mail::Packet(shared(message.to_vec()))));
        }
    }

    /// `GuildBase.Broadcast`: to the members in the game, but `except`.
    fn broadcast(&self, guild_id: u64, message: &[u8], except: Option<u64>) {
        let Some(guild) = self.guilds.get(&guild_id) else { return };
        for &character_id in guild.members.keys().filter(|&&id| Some(id) != except) {
            self.send(character_id, message);
        }
    }

    fn result_packet(&self, guild_id: u64, (result, reference_id, target_name): Refusal) -> Vec<u8> {
        let guild = if guild_id == 0 { Identity::default() } else { self.identity(guild_id) };
        packet(&ServerGuildResult { guild, reference_id, target_name, result })
    }

    /// `GuildBase.SendGuildResult`.
    fn result(&self, character_id: u64, guild_id: u64, refusal: Refusal) {
        self.send(character_id, &self.result_packet(guild_id, refusal));
    }

    /// `GuildBase.AnnounceGuildResult`.
    fn announce(&self, guild_id: u64, refusal: Refusal) {
        self.broadcast(guild_id, &self.result_packet(guild_id, refusal), None);
    }

    fn name(&self, character_id: u64) -> String {
        self.characters.get(&character_id).map(|c| c.name.clone()).unwrap_or_default()
    }

    fn faction(&self, character_id: u64) -> u16 {
        self.characters.get(&character_id).map_or(0, |c| c.faction)
    }

    /// The character in the game with this name, any case.
    fn online_named(&self, name: &str) -> Option<u64> {
        let wanted = name.to_lowercase();
        let named = |id: &&u64| self.characters.get(id).is_some_and(|c| c.name.to_lowercase() == wanted);
        self.online.keys().find(named).copied()
    }

    /// The member of a guild with this name, any case (`GuildBase.GetMember(name)`).
    fn member_named(&self, guild_id: u64, name: &str) -> Option<u64> {
        let wanted = name.to_lowercase();
        let guild = self.guilds.get(&guild_id)?;
        let named = |id: &&u64| self.characters.get(id).is_some_and(|c| c.name.to_lowercase() == wanted);
        guild.members.keys().find(named).copied()
    }

    /// A character's guilds, by id.
    fn guilds_of(&self, character_id: u64) -> Vec<u64> {
        self.guilds.iter().filter(|(_, g)| g.members.contains_key(&character_id)).map(|(&id, _)| id).collect()
    }

    fn count_of(&self, character_id: u64, kind: u8) -> usize {
        self.guilds.values().filter(|g| g.kind == kind && g.members.contains_key(&character_id)).count()
    }

    fn online_count(&self, guild: &Guild) -> usize {
        guild.members.keys().filter(|id| self.online.contains_key(id)).count()
    }

    /// `GuildMember.Build`.
    fn net_member(&self, guild: &Guild, character_id: u64) -> GuildMember {
        let member = guild.members.get(&character_id);
        let row = self.characters.get(&character_id);
        // `Character.GetOnlineStatus`: 0 in the game or never logged out.
        let last_logout = if self.online.contains_key(&character_id) {
            0.0
        } else {
            row.and_then(|r| r.last_online).map_or(0.0, days_ago)
        };
        GuildMember {
            identity: self.identity(character_id),
            rank: member.map_or(0, |m| m.rank.into()),
            name: row.map(|r| r.name.clone()).unwrap_or_default(),
            sex: row.map_or(0, |r| r.sex),
            class: row.map_or(0, |r| r.class.into()),
            path: row.map_or(0, |r| r.path.into()),
            level: row.map_or(0, |r| r.level.into()),
            last_logout_days: last_logout,
            note: member.map(|m| m.note.clone()).unwrap_or_default(),
            community_plot: member.map_or(-1, |m| m.plot),
            ..Default::default()
        }
    }

    /// `GuildBase.Build` and `Guild.Build`.
    fn net_guild(&self, guild_id: u64) -> GuildData {
        let Some(guild) = self.guilds.get(&guild_id) else { return GuildData::default() };
        let is_guild = guild.kind == guild_type::GUILD;
        GuildData {
            guild_id,
            name: guild.name.clone(),
            flags: guild.flags,
            guild_type: guild.kind,
            ranks: guild.net_ranks(),
            standard: if is_guild { guild.standard } else { GuildStandard::default() },
            member_count: guild.members.len() as u32,
            online_member_count: self.online_count(guild) as u32,
            info: GuildInfo {
                message_of_the_day: if is_guild { guild.message_of_the_day.clone() } else { String::new() },
                info: if is_guild { guild.info.clone() } else { String::new() },
                creation_days: days_ago(guild.created),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn counts(&self, guild_id: u64) -> (u16, u16) {
        self.guilds.get(&guild_id).map_or((0, 0), |g| (g.members.len() as u16, self.online_count(g) as u16))
    }

    /// `GuildBase.AnnounceGuildMemberChange`.
    fn member_change_packet(&self, guild_id: u64, character_id: u64) -> Vec<u8> {
        let Some(guild) = self.guilds.get(&guild_id) else { return Vec::new() };
        let (member_count, online_member_count) = self.counts(guild_id);
        packet(&ServerGuildMemberChange {
            guild: self.identity(guild_id),
            member: self.net_member(guild, character_id),
            member_count,
            online_member_count,
        })
    }

    fn announce_member(&self, guild_id: u64, character_id: u64) {
        self.broadcast(guild_id, &self.member_change_packet(guild_id, character_id), None);
    }

    /// `GuildBase.AnnounceGuildRankChange`.
    fn announce_ranks(&self, guild_id: u64) {
        let Some(guild) = self.guilds.get(&guild_id) else { return };
        let message = packet(&ServerGuildRankChange { guild: self.identity(guild_id), ranks: guild.net_ranks() });
        self.broadcast(guild_id, &message, None);
    }

    /// `GuildBase.SendGuildRoster`.
    fn roster(&self, guild_id: u64) -> Vec<u8> {
        let Some(guild) = self.guilds.get(&guild_id) else { return Vec::new() };
        let members = guild.members.keys().map(|&id| self.net_member(guild, id)).collect();
        packet(&ServerGuildRoster { guild: self.identity(guild_id), members, done: true })
    }

    fn affiliation(&self, character_id: u64) -> Option<u64> {
        self.characters.get(&character_id).and_then(|c| c.guild_affiliation)
    }

    /// The guild under a character's name, written.
    fn set_affiliation(&mut self, character_id: u64, guild_id: Option<u64>) {
        let Some(row) = self.characters.get_mut(&character_id) else { return };
        if row.guild_affiliation == guild_id {
            return;
        }
        row.guild_affiliation = guild_id;
        self.write(GuildWrite::SetAffiliation { character_id, guild_id });
    }

    /// What a character's entity shows of its guilds.
    fn look(&self, character_id: u64) -> GuildLook {
        let flags = self.flags.get(&character_id).copied().unwrap_or_default();
        let shown = self.affiliation(character_id).and_then(|id| self.guilds.get(&id));
        GuildLook {
            name: shown.map(|g| g.name.clone()).unwrap_or_default(),
            guild_type: shown.map_or(guild_type::NONE, |g| g.kind),
            guild_ids: self.guilds_of(character_id),
            holomark: shown.filter(|g| g.kind == guild_type::GUILD).map(|g| holomark(g, flags)).unwrap_or_default(),
            flags,
        }
    }

    /// A character's entity follows its guilds: its connection is told.
    fn send_look(&self, character_id: u64) {
        if let Some(online) = self.online.get(&character_id) {
            drop(online.outbox.send(Mail::Guild(self.look(character_id))));
        }
    }

    /// A member's chat channels follow its rank's permissions (`GuildMemberAddedHandler`,
    /// `GuildMemberRankUpdatedHandler`, `GuildMemberRemovedHandler`).
    fn move_channels(&self, guild_id: u64, character_id: u64, old: u32, new: u32, hooks: &dyn GuildHooks) {
        let Some(kind) = self.guilds.get(&guild_id).map(|g| g.kind) else { return };
        let (before, after) = (rank_channels(kind, old), rank_channels(kind, new));
        for &channel_type in before.iter().filter(|c| !after.contains(c)) {
            hooks.leave_channel(channel_type, guild_id, character_id);
        }
        let (name, faction) = (self.name(character_id), u32::from(self.faction(character_id)));
        for &channel_type in after.iter().filter(|c| !before.contains(c)) {
            hooks.join_channel(channel_type, guild_id, character_id, &name, faction);
        }
    }

    /// A member takes another rank (`GuildBase.MemberChangeRank`), written, its channels following.
    fn change_rank(&mut self, guild_id: u64, character_id: u64, rank: u8, hooks: &dyn GuildHooks) {
        let Some(guild) = self.guilds.get_mut(&guild_id) else { return };
        let old = guild.permissions(character_id);
        let Some(member) = guild.members.get_mut(&character_id) else { return };
        member.rank = rank;
        let row = member.row(character_id);
        let new = guild.permissions(character_id);
        self.write(GuildWrite::SetMember { id: guild_id, member: row });
        self.move_channels(guild_id, character_id, old, new, hooks);
    }

    /// `GuildManager.JoinGuild` and `GuildBase.JoinGuild`: the first member of a guild leads it. The character's
    /// first guild goes under its name.
    fn join(&mut self, guild_id: u64, character_id: u64, hooks: &dyn GuildHooks) {
        let Some(guild) = self.guilds.get_mut(&guild_id) else { return };
        let creating = guild.members.is_empty();
        let rank = if creating { LEADER_RANK } else { MEMBER_RANK };
        if creating {
            guild.leader = Some(character_id);
        }
        let member = Member { rank, note: String::new(), plot: -1 };
        self.write(GuildWrite::SetMember { id: guild_id, member: member.row(character_id) });
        let guild = self.guilds.get_mut(&guild_id).expect("the guild is there");
        guild.members.insert(character_id, member);
        if self.affiliation(character_id).is_none() {
            self.set_affiliation(character_id, Some(guild_id));
        }
        self.send_look(character_id);
        let guild = &self.guilds[&guild_id];
        let result = if creating { guild_result::YOU_CREATED } else { guild_result::YOU_JOINED };
        self.result(character_id, guild_id, refuse_named(result, &guild.name.clone()));
        let join = ServerGuildJoin {
            guild: self.net_guild(guild_id),
            member: self.net_member(guild, character_id),
            withdrawals: GuildWithdrawalInfo::default(),
            show_nameplate: self.affiliation(character_id) == Some(guild_id),
        };
        self.send(character_id, &packet(&join));
        self.send(character_id, &self.roster(guild_id));
        self.announce_member(guild_id, character_id);
        let permissions = guild.permissions(character_id);
        self.move_channels(guild_id, character_id, 0, permissions, hooks);
    }

    /// `GuildManager.LeaveGuild` and `GuildBase.LeaveGuild`: the character, if in the game, is told why; the members
    /// that stay are told it left, unless the guild is disbanded (the member rows then stay, as in NexusForever).
    /// The next of its guilds goes under its name.
    fn leave(&mut self, guild_id: u64, character_id: u64, reason: u8, disband: bool, hooks: &dyn GuildHooks) {
        let Some(guild) = self.guilds.get_mut(&guild_id) else { return };
        let permissions = guild.permissions(character_id);
        if guild.members.remove(&character_id).is_none() {
            return;
        }
        let name = guild.name.clone();
        if !disband {
            self.write(GuildWrite::RemoveMember { id: guild_id, character_id });
        }
        self.move_channels(guild_id, character_id, permissions, 0, hooks);
        if !disband {
            let (member_count, online_member_count) = self.counts(guild_id);
            let message = packet(&ServerGuildMemberRemove {
                guild: self.identity(guild_id),
                member: self.identity(character_id),
                member_count,
                online_member_count,
            });
            self.broadcast(guild_id, &message, None);
        }
        self.result(character_id, guild_id, refuse_named(reason, &name));
        self.send(character_id, &packet(&ServerGuildRemove { guild: self.identity(guild_id) }));
        if self.affiliation(character_id) == Some(guild_id) {
            let next = self.guilds_of(character_id).first().copied();
            self.set_affiliation(character_id, next);
        }
        self.send_look(character_id);
    }

    /// `GuildBase.DisbandGuild`: every member leaves, then the guild is deleted with its channels.
    fn disband(&mut self, guild_id: u64, hooks: &dyn GuildHooks) {
        let members: Vec<u64> =
            self.guilds.get(&guild_id).map(|g| g.members.keys().copied().collect()).unwrap_or_default();
        for character_id in members {
            self.leave(guild_id, character_id, guild_result::GUILD_DISBANDED, true, hooks);
        }
        self.guilds.remove(&guild_id);
        self.invites.retain(|_, invite| invite.guild_id != guild_id);
        self.write(GuildWrite::DeleteGuild { id: guild_id, delete_time: Utc::now().naive_utc() });
        hooks.disband_channels(guild_id);
    }

    /// `ClientGuildRegister` (`GuildManager.CanRegisterGuild`, `RegisterGuild`), the price already checked.
    fn register(
        &mut self,
        character_id: u64,
        request: &ClientGuildRegister,
        game: &GameData,
        hooks: &dyn GuildHooks,
    ) -> Result<(), Refusal> {
        let kind = request.guild_type;
        if kind == guild_type::COMMUNITY {
            return Err(refuse(guild_result::MUST_BE_HOMEOWNER));
        }
        if max_members(kind) == 0 {
            return Err(refuse(guild_result::UNABLE_TO_PROCESS));
        }
        if self.count_of(character_id, kind) >= max_per_character(kind) {
            return Err(refuse(too_many(kind)));
        }
        let names = &game.names;
        if !text_valid(names, &request.name, NAME_LENGTH) {
            return Err(refuse_named(guild_result::INVALID_GUILD_NAME, &request.name));
        }
        let wanted = request.name.to_lowercase();
        if self.guilds.values().any(|g| g.kind == kind && g.name.to_lowercase() == wanted) {
            return Err(refuse_named(guild_result::GUILD_NAME_UNAVAILABLE, &request.name));
        }
        let titles = [&request.master_title, &request.council_title, &request.member_title];
        if let Some(title) = titles.into_iter().find(|t| !text_valid(names, t, RANK_NAME_LENGTH)) {
            return Err(refuse_named(guild_result::INVALID_RANK_NAME, title));
        }
        let mut holomark = [0; 3];
        if kind == guild_type::GUILD {
            holomark = standard_displays(game, &request.standard).ok_or(refuse(guild_result::INVALID_STANDARD))?;
        }
        self.last_guild_id += 1;
        let guild_id = self.last_guild_id;
        let all = u64::MAX;
        let ranks = BTreeMap::from([
            (LEADER_RANK, Rank::new(&request.master_title, rank_permission::LEADER, all)),
            (COUNCIL_RANK, Rank::new(&request.council_title, rank_permission::COUNCIL, all)),
            (MEMBER_RANK, Rank::new(&request.member_title, rank_permission::MEMBER_CHAT, 0)),
        ]);
        let guild = Guild {
            kind,
            name: request.name.clone(),
            flags: 0,
            leader: Some(character_id),
            created: Utc::now().naive_utc(),
            ranks,
            members: BTreeMap::new(),
            message_of_the_day: String::new(),
            info: String::new(),
            standard: if kind == guild_type::GUILD { request.standard } else { GuildStandard::default() },
            holomark,
        };
        self.write(GuildWrite::AddGuild(row(guild_id, &guild)));
        self.guilds.insert(guild_id, guild);
        self.join(guild_id, character_id, hooks);
        Ok(())
    }

    /// `GuildBase.GuildOperationMemberInvite` and `GuildManager.CanInviteToGuild`: the invite goes out and the
    /// inviter gets `InviteSent`.
    fn invite(&mut self, guild_id: u64, inviter: u64, name: &str) -> Result<Refusal, Refusal> {
        let guild = &self.guilds[&guild_id];
        if !guild.has(inviter, rank_permission::INVITE) {
            return Err(refuse(guild_result::RANK_LACKS_SUFFICIENT_PERMISSIONS));
        }
        let target = self.online_named(name).filter(|&t| self.faction(t) == self.faction(inviter));
        let Some(target) = target else { return Err(refuse_named(guild_result::UNKNOWN_CHARACTER, name)) };
        let target_name = self.name(target);
        if guild.members.contains_key(&target) {
            return Err(refuse_named(guild_result::ALREADY_A_MEMBER, &target_name));
        }
        if self.count_of(target, guild.kind) >= max_per_character(guild.kind) {
            return Err(refuse_named(guild_result::CHARACTER_CANNOT_JOIN_MORE_GUILDS, &target_name));
        }
        if self.invites.contains_key(&target) {
            return Err(refuse_named(guild_result::CHARACTER_ALREADY_HAS_A_GUILD_INVITE, &target_name));
        }
        self.invites.insert(target, Invite { guild_id, inviter });
        let message = ServerGuildInvite {
            inviter_name: self.name(inviter),
            guild_name: guild.name.clone(),
            flags: guild.flags,
            guild_type: guild.kind,
            unused: 0,
        };
        self.send(target, &packet(&message));
        Ok(refuse_named(guild_result::INVITE_SENT, &target_name))
    }

    /// `GuildBase.GuildOperationMemberPromote` or `Demote`.
    fn promote(&mut self, guild_id: u64, me: u64, name: &str, up: bool, hooks: &dyn GuildHooks) -> Result<(), Refusal> {
        let guild = &self.guilds[&guild_id];
        if !guild.has(me, rank_permission::CHANGE_MEMBER_RANK) {
            return Err(refuse(guild_result::RANK_LACKS_SUFFICIENT_PERMISSIONS));
        }
        let Some(target) = self.member_named(guild_id, name) else {
            return Err(refuse_named(guild_result::CHARACTER_NOT_IN_YOUR_GUILD, name));
        };
        let (mine, theirs) = (guild.members[&me].rank, guild.members[&target].rank);
        let rank = if up {
            // StarCore: never to the leader's rank, which `MakeLeader` hands over.
            let rank = guild.rank_above(theirs).filter(|&r| r != LEADER_RANK);
            match rank {
                Some(rank) if mine < theirs => rank,
                _ => return Err(refuse(guild_result::CANNOT_PROMOTE)),
            }
        } else {
            if mine >= theirs {
                return Err(refuse(guild_result::CANNOT_DEMOTE));
            }
            match guild.rank_below(theirs) {
                Some(rank) => rank,
                None => return Err(refuse(guild_result::CANNOT_DEMOTE_LOWEST_RANK)),
            }
        };
        self.change_rank(guild_id, target, rank, hooks);
        self.announce_member(guild_id, target);
        let result = if up { guild_result::PROMOTED_MEMBER } else { guild_result::DEMOTED_MEMBER };
        self.announce(guild_id, refuse_named(result, &self.name(target)));
        Ok(())
    }

    /// `GuildBase.GuildOperationMemberRemove`.
    fn kick(&mut self, guild_id: u64, me: u64, name: &str, hooks: &dyn GuildHooks) -> Result<(), Refusal> {
        let guild = &self.guilds[&guild_id];
        // NexusForever quirk kept: the refusal names the right to rename ranks.
        if !guild.has(me, rank_permission::KICK) {
            return Err(refuse(guild_result::RANK_LACKS_RANK_RENAME_PERMISSION));
        }
        let Some(target) = self.member_named(guild_id, name) else {
            return Err(refuse_named(guild_result::CHARACTER_NOT_IN_YOUR_GUILD, name));
        };
        if guild.members[&me].rank >= guild.members[&target].rank {
            return Err(refuse(guild_result::CANNOT_KICK_HIGHER_OR_EQUAL_RANKED_MEMBER));
        }
        let target_name = self.name(target);
        self.leave(guild_id, target, guild_result::KICKED_YOU, false, hooks);
        self.announce(guild_id, refuse_named(guild_result::KICKED_MEMBER, &target_name));
        Ok(())
    }

    /// `MakeLeader` (StarCore): the leader hands the guild over to a member.
    fn make_leader(&mut self, guild_id: u64, me: u64, name: &str, hooks: &dyn GuildHooks) -> Result<(), Refusal> {
        let guild = &self.guilds[&guild_id];
        if guild.members[&me].rank != LEADER_RANK {
            return Err(refuse(guild_result::RANK_LACKS_SUFFICIENT_PERMISSIONS));
        }
        let Some(target) = self.member_named(guild_id, name) else {
            return Err(refuse_named(guild_result::CHARACTER_NOT_IN_YOUR_GUILD, name));
        };
        if target == me {
            return Err(refuse_named(guild_result::MEMBER_ALREADY_GUILD_MASTER, name));
        }
        let below = guild.rank_below(LEADER_RANK).unwrap_or(MEMBER_RANK);
        let guild = self.guilds.get_mut(&guild_id).expect("the guild is there");
        guild.leader = Some(target);
        self.write(GuildWrite::SetLeader { id: guild_id, leader_id: target });
        self.change_rank(guild_id, target, LEADER_RANK, hooks);
        self.change_rank(guild_id, me, below, hooks);
        self.announce_member(guild_id, target);
        self.announce_member(guild_id, me);
        let target_name = self.name(target);
        self.announce(guild_id, refuse_named(guild_result::PROMOTED_TO_GUILD_MASTER, &target_name));
        Ok(())
    }

    /// `GuildBase.GuildOperationRankAdd`, `RankDelete`, `RankRename` and `RankPermissions`.
    fn rank(
        &mut self,
        guild_id: u64,
        me: u64,
        request: &ClientGuildOperation,
        names: &NameFilter,
        hooks: &dyn GuildHooks,
    ) -> Result<(), Refusal> {
        let guild = &self.guilds[&guild_id];
        let kind = request.operation;
        let needed = match kind {
            operation::RANK_ADD | operation::RANK_DELETE => rank_permission::CREATE_AND_REMOVE_RANK,
            operation::RANK_RENAME => rank_permission::RENAME_RANK,
            _ => rank_permission::EDIT_LOWER_RANK_PERMISSIONS,
        };
        // NexusForever quirk kept: whatever the right, the refusal names the right to rename ranks.
        if !guild.has(me, needed) {
            return Err(refuse(guild_result::RANK_LACKS_RANK_RENAME_PERMISSION));
        }
        let invalid = (guild_result::INVALID_RANK, request.rank, request.text.clone());
        let Ok(index) = u8::try_from(request.rank) else { return Err(invalid) };
        if usize::from(index) >= RANK_COUNT {
            return Err(invalid);
        }
        let exists = guild.ranks.contains_key(&index);
        let mine = guild.members[&me].rank;
        let text = &request.text;
        match kind {
            operation::RANK_ADD => {
                if exists {
                    return Err(invalid);
                }
                if guild.rank_named(text) {
                    return Err(refuse_named(guild_result::DUPLICATE_RANK_NAME, text));
                }
                if !text_valid(names, text, RANK_NAME_LENGTH) {
                    return Err(refuse_named(guild_result::INVALID_RANK_NAME, text));
                }
                let rank = Rank::new(text, request.data as u32, 0);
                self.write(GuildWrite::SetRank { id: guild_id, rank: rank.row(index) });
                self.guilds.get_mut(&guild_id).expect("the guild is there").ranks.insert(index, rank);
                self.announce_ranks(guild_id);
                self.announce(guild_id, (guild_result::RANK_CREATED, request.rank, text.clone()));
            }
            operation::RANK_DELETE => {
                if !exists {
                    return Err(invalid);
                }
                if mine >= index {
                    return Err(refuse(guild_result::CAN_ONLY_MODIFY_LOWER_RANKS));
                }
                if !(2..=8).contains(&index) {
                    return Err((guild_result::CANNOT_DELETE_DEFAULT_RANKS, request.rank, String::new()));
                }
                if guild.members.values().any(|m| m.rank == index) {
                    return Err(refuse(guild_result::CAN_ONLY_DELETE_EMPTY_RANKS));
                }
                self.guilds.get_mut(&guild_id).expect("the guild is there").ranks.remove(&index);
                self.write(GuildWrite::RemoveRank { id: guild_id, index });
                self.announce_ranks(guild_id);
                self.announce(guild_id, refuse_named(guild_result::RANK_DELETED, text));
            }
            operation::RANK_RENAME => {
                if !exists {
                    return Err(invalid);
                }
                if mine >= index {
                    return Err(refuse(guild_result::CAN_ONLY_MODIFY_LOWER_RANKS));
                }
                if guild.rank_named(text) {
                    return Err(refuse_named(guild_result::DUPLICATE_RANK_NAME, text));
                }
                if !text_valid(names, text, RANK_NAME_LENGTH) {
                    return Err(refuse_named(guild_result::INVALID_RANK_NAME, text));
                }
                let rank = self.guilds.get_mut(&guild_id).and_then(|g| g.ranks.get_mut(&index)).expect("the rank");
                rank.name = text.clone();
                let row = rank.row(index);
                self.write(GuildWrite::SetRank { id: guild_id, rank: row });
                self.announce_ranks(guild_id);
                self.announce(guild_id, (guild_result::RANK_RENAMED, request.rank, text.clone()));
            }
            _ => {
                if !exists {
                    return Err(invalid);
                }
                if mine >= index {
                    return Err(refuse(guild_result::CAN_ONLY_MODIFY_LOWER_RANKS));
                }
                let members: Vec<u64> =
                    guild.members.iter().filter(|(_, m)| m.rank == index).map(|(&id, _)| id).collect();
                let rank = self.guilds.get_mut(&guild_id).and_then(|g| g.ranks.get_mut(&index)).expect("the rank");
                let old = rank.permissions;
                // NexusForever: "TODO: research why disabled needs to be removed".
                rank.permissions = request.data as u32 & !rank_permission::DISABLED;
                let (new, row) = (rank.permissions, rank.row(index));
                self.write(GuildWrite::SetRank { id: guild_id, rank: row });
                for character_id in members {
                    self.move_channels(guild_id, character_id, old, new, hooks);
                }
                self.announce_ranks(guild_id);
                self.announce(guild_id, (guild_result::RANK_MODIFIED, request.rank, text.clone()));
            }
        }
        Ok(())
    }

    /// The operations of `Guild` (`GuildOperations`): message of the day, info and taxes.
    fn guild_only(
        &mut self,
        guild_id: u64,
        me: u64,
        request: &ClientGuildOperation,
        names: &NameFilter,
    ) -> Result<(), Refusal> {
        let guild = &self.guilds[&guild_id];
        if guild.kind != guild_type::GUILD {
            return Err(refuse(guild_result::NOT_A_GUILD));
        }
        let leads = guild.members[&me].rank == LEADER_RANK;
        let text = &request.text;
        let identity = self.identity(guild_id);
        match request.operation {
            operation::MESSAGE_OF_THE_DAY => {
                if !guild.has(me, rank_permission::MESSAGE_OF_THE_DAY) {
                    return Err(refuse(guild_result::RANK_LACKS_SUFFICIENT_PERMISSIONS));
                }
                if !text_valid(names, text, (0, MESSAGE_OF_THE_DAY_MAX)) {
                    return Err(refuse(guild_result::INVALID_MESSAGE_OF_THE_DAY));
                }
                self.guilds.get_mut(&guild_id).expect("the guild is there").message_of_the_day = text.clone();
                self.write(GuildWrite::SetMessageOfTheDay { id: guild_id, message: text.clone() });
                let message = ServerGuildMotdUpdate { guild: identity, message_of_the_day: text.clone() };
                self.broadcast(guild_id, &packet(&message), None);
            }
            operation::ADDITIONAL_INFO => {
                if !leads {
                    return Err(refuse(guild_result::RANK_LACKS_SUFFICIENT_PERMISSIONS));
                }
                if !text_valid(names, text, (0, INFO_MAX)) {
                    return Err(refuse(guild_result::INVALID_GUILD_INFO));
                }
                self.guilds.get_mut(&guild_id).expect("the guild is there").info = text.clone();
                self.write(GuildWrite::SetAdditionalInfo { id: guild_id, info: text.clone() });
                let message = ServerGuildInfoMessageUpdate { guild: identity, info: text.clone() };
                self.broadcast(guild_id, &packet(&message), None);
            }
            _ => {
                if !leads {
                    return Err(refuse(guild_result::RANK_LACKS_SUFFICIENT_PERMISSIONS));
                }
                // `Guild.SetTaxes`.
                let guild = self.guilds.get_mut(&guild_id).expect("the guild is there");
                if request.data != 0 {
                    guild.flags |= guild_flags::TAXES;
                } else {
                    guild.flags &= !guild_flags::TAXES;
                }
                let flags = guild.flags;
                self.write(GuildWrite::SetFlags { id: guild_id, flags });
                self.broadcast(guild_id, &packet(&ServerGuildFlagsUpdate { guild: identity, flags }), None);
            }
        }
        Ok(())
    }

    /// `ClientGuildOperation` for a member of the guild it names: a refusal or what it makes known to the actor.
    fn operate(
        &mut self,
        guild_id: u64,
        me: u64,
        request: &ClientGuildOperation,
        names: &NameFilter,
        hooks: &dyn GuildHooks,
    ) -> Result<Option<Refusal>, Refusal> {
        let text = &request.text;
        match request.operation {
            operation::DISBAND => {
                if self.guilds[&guild_id].members[&me].rank != LEADER_RANK {
                    return Err(refuse(guild_result::RANK_LACKS_SUFFICIENT_PERMISSIONS));
                }
                self.disband(guild_id, hooks);
            }
            operation::RANK_ADD | operation::RANK_DELETE | operation::RANK_RENAME | operation::RANK_PERMISSIONS => {
                self.rank(guild_id, me, request, names, hooks)?;
            }
            operation::MEMBER_PROMOTE => self.promote(guild_id, me, text, true, hooks)?,
            operation::MEMBER_DEMOTE => self.promote(guild_id, me, text, false, hooks)?,
            operation::MEMBER_INVITE => return self.invite(guild_id, me, text).map(Some),
            operation::MEMBER_REMOVE => self.kick(guild_id, me, text, hooks)?,
            operation::MEMBER_QUIT => {
                if self.guilds[&guild_id].members[&me].rank == LEADER_RANK {
                    return Err(refuse(guild_result::GUILDMASTER_CANNOT_LEAVE_GUILD));
                }
                let name = self.name(me);
                self.leave(guild_id, me, guild_result::YOU_QUIT, false, hooks);
                self.announce(guild_id, refuse_named(guild_result::MEMBER_QUIT, &name));
            }
            operation::ROSTER_REQUEST => self.send(me, &self.roster(guild_id)),
            operation::SET_NAMEPLATE_AFFILIATION => {
                self.set_affiliation(me, Some(guild_id));
                self.send_look(me);
            }
            operation::MAKE_LEADER => self.make_leader(guild_id, me, text, hooks)?,
            operation::EDIT_PLAYER_NOTE => {
                if !text_valid(names, text, (0, NOTE_MAX)) {
                    return Err(refuse(guild_result::INVALID_MEMBER_NOTE));
                }
                let member = self.guilds.get_mut(&guild_id).and_then(|g| g.members.get_mut(&me)).expect("a member");
                member.note = text.clone();
                let row = member.row(me);
                self.write(GuildWrite::SetMember { id: guild_id, member: row });
                self.announce_member(guild_id, me);
            }
            operation::MESSAGE_OF_THE_DAY | operation::ADDITIONAL_INFO | operation::TAX_UPDATE => {
                self.guild_only(guild_id, me, request, names)?;
            }
            // `GuildOperationInitGuildWindow`: nothing.
            operation::REQUEST_EVENT_LOG => {}
            _ => return Err(refuse(guild_result::UNABLE_TO_PROCESS)),
        }
        Ok(None)
    }
}

/// The item displays of a standard's scan lines, background and foreground, if every part is of its type and every
/// dye exists (`GuildStandard.Validate`).
fn standard_displays(game: &GameData, standard: &GuildStandard) -> Option<[u16; 3]> {
    let part = |part: &StandardPart, kind: u32| {
        let &(part_type, display) = game.guild_standard_parts.get(&u32::from(part.part_id))?;
        let dyes = part.dye_color_ramp_ids.iter().all(|&d| d == 0 || game.dye_color_ramps.contains(&u32::from(d)));
        (part_type == kind && dyes).then(|| u16::try_from(display).ok()).flatten()
    };
    Some([
        part(&standard.scan_lines, standard_part_type::SCAN_LINES)?,
        part(&standard.background, standard_part_type::BACKGROUND)?,
        part(&standard.foreground, standard_part_type::FOREGROUND)?,
    ])
}

/// The holomark of a guild as a character shows it (`GuildManager.UpdateHolomark`).
fn holomark(guild: &Guild, flags: u32) -> Vec<ItemVisual> {
    let visual = |slot, display_id| ItemVisual { slot, display_id, ..Default::default() };
    let near = flags & HOLOMARK_NEAR != 0;
    let pick = |(far, close): (u16, u16)| if near { close } else { far };
    let [scan_lines, background, foreground] = guild.holomark;
    let mut visuals = vec![
        visual(SLOT_SCAN_LINES, scan_lines),
        visual(SLOT_BACKGROUND, background),
        visual(SLOT_FOREGROUND, foreground),
        visual(SLOT_CHEST, DISPLAY_CHEST),
    ];
    let sides = [
        (HOLOMARK_HIDE_BACK, SLOT_BACK, DISPLAY_BACK),
        (HOLOMARK_HIDE_LEFT, SLOT_SHOULDER_LEFT, DISPLAY_SHOULDER_LEFT),
        (HOLOMARK_HIDE_RIGHT, SLOT_SHOULDER_RIGHT, DISPLAY_SHOULDER_RIGHT),
    ];
    for (hidden, slot, displays) in sides {
        if flags & hidden == 0 {
            visuals.push(visual(slot, pick(displays)));
        }
    }
    visuals
}

/// The database row of a guild.
fn row(id: u64, guild: &Guild) -> GuildRow {
    GuildRow {
        id,
        guild_type: guild.kind,
        name: guild.name.clone(),
        flags: guild.flags,
        leader_id: guild.leader,
        create_time: guild.created,
        ranks: guild.ranks.iter().map(|(&i, r)| r.row(i)).collect(),
        members: guild.members.iter().map(|(&id, m)| m.row(id)).collect(),
        data: (guild.kind == guild_type::GUILD).then(|| GuildDataRow {
            message_of_the_day: guild.message_of_the_day.clone(),
            additional_info: guild.info.clone(),
            background_icon_part_id: guild.standard.background.part_id,
            foreground_icon_part_id: guild.standard.foreground.part_id,
            scan_lines_part_id: guild.standard.scan_lines.part_id,
        }),
    }
}

/// The guilds of the realm.
#[derive(Debug)]
pub struct Guilds {
    state: Mutex<State>,
}

impl Guilds {
    /// Nothing yet: without the character database, guilds last until the server stops.
    pub fn new(realm_id: u16) -> Self {
        let state = State {
            realm_id,
            characters: HashMap::new(),
            online: HashMap::new(),
            guilds: BTreeMap::new(),
            invites: HashMap::new(),
            flags: HashMap::new(),
            last_guild_id: 0,
            writes: None,
        };
        Self { state: Mutex::new(state) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Takes the guilds of the character database, then writes the changes there in order. Members whose character
    /// is gone leave their guilds, members of a rank that is gone take the lowest, and every character shows a guild
    /// it is in (the one it names, else its first, as `GuildManager.Initialise` decides at login). Returns the numbers
    /// of guilds and members, and the task writing the changes, which ends once [`Guilds::close`] is called and every
    /// change is written. NexusForever keeps the parts of a guild's standard but not their dyes: they come back
    /// undyed.
    pub fn attach<S: GuildStore>(
        &self,
        rows: GuildRows,
        store: S,
        game: &GameData,
    ) -> ((usize, usize), impl Future<Output = ()> + Send + 'static) {
        let (writes, ops) = mpsc::unbounded_channel();
        let mut state = self.state();
        state.writes = Some(writes);
        state.last_guild_id = rows.max_guild_id;
        state.characters = rows.characters.into_iter().map(|c| (c.character_id, c)).collect();
        state.guilds.clear();
        for row in rows.guilds {
            let id = row.id;
            let ranks: BTreeMap<u8, Rank> = row
                .ranks
                .iter()
                .map(|r| {
                    let rank = Rank {
                        name: r.name.clone(),
                        permissions: r.permission,
                        bank: r.bank_withdraw_permission,
                        money: r.money_withdrawal_limit,
                        repair: r.repair_limit,
                    };
                    (r.index, rank)
                })
                .collect();
            let lowest = ranks.keys().next_back().copied().unwrap_or(MEMBER_RANK);
            let mut members = BTreeMap::new();
            for member in row.members {
                if !state.characters.contains_key(&member.character_id) {
                    state.write(GuildWrite::RemoveMember { id, character_id: member.character_id });
                    continue;
                }
                let mut kept = Member { rank: member.rank, note: member.note, plot: member.community_plot_reservation };
                if !ranks.contains_key(&kept.rank) {
                    kept.rank = lowest;
                    state.write(GuildWrite::SetMember { id, member: kept.row(member.character_id) });
                }
                members.insert(member.character_id, kept);
            }
            let data = row.data.unwrap_or_default();
            let part = |part_id| StandardPart { part_id, dye_color_ramp_ids: [0; 3] };
            let standard = GuildStandard {
                background: part(data.background_icon_part_id),
                foreground: part(data.foreground_icon_part_id),
                scan_lines: part(data.scan_lines_part_id),
            };
            let guild = Guild {
                kind: row.guild_type,
                name: row.name,
                flags: row.flags,
                leader: row.leader_id,
                created: row.create_time,
                ranks,
                members,
                message_of_the_day: data.message_of_the_day,
                info: data.additional_info,
                holomark: standard_displays(game, &standard).unwrap_or_default(),
                standard,
            };
            state.guilds.insert(id, guild);
        }
        let characters: Vec<u64> = state.characters.keys().copied().collect();
        for character_id in characters {
            let guilds = state.guilds_of(character_id);
            let named = state.affiliation(character_id).filter(|id| guilds.contains(id));
            state.set_affiliation(character_id, named.or(guilds.first().copied()));
        }
        let counts = (state.guilds.len(), state.guilds.values().map(|g| g.members.len()).sum());
        (counts, write_behind(store, ops))
    }

    /// No more changes: the task writing them ends once it has written those made so far.
    pub fn close(&self) {
        self.state().writes = None;
    }

    /// Waits until the character database has every change made so far.
    pub async fn flush(&self) {
        let (done, wait) = oneshot::channel();
        let sent = self.state().writes.as_ref().is_some_and(|writes| writes.send(Op::Flush(done)).is_ok());
        if sent {
            drop(wait.await);
        }
    }

    /// The channels the guilds have and their members (character id, name, faction), for the chat side to match.
    pub fn channels(&self) -> Vec<GuildChannel> {
        let state = self.state();
        let mut channels = Vec::new();
        for (&id, guild) in &state.guilds {
            let (main, officer) = chat_channels(guild.kind);
            for channel_type in main.into_iter().chain(officer) {
                let members = guild
                    .members
                    .keys()
                    .filter(|&&member| rank_channels(guild.kind, guild.permissions(member)).contains(&channel_type))
                    .map(|&member| (member, state.name(member), u32::from(state.faction(member))))
                    .collect();
                channels.push((id, channel_type, members));
            }
        }
        channels
    }

    /// A character enters the game (`GuildManager.OnLogin`): it gets its guilds (`ServerGuildInit`), and its guilds'
    /// members are told it came (`GuildBase.OnPlayerLogin`). Returns what its entity shows of its guilds and what its
    /// own client gets, in order; the others are sent theirs. From now on, changes to its entity come as
    /// [`Mail::Guild`].
    pub fn login(&self, login: Login) -> (GuildLook, Vec<Vec<u8>>) {
        let mut state = self.state();
        let character_id = login.character_id;
        state.flags.entry(character_id).or_insert(login.flags);
        let row = state
            .characters
            .entry(character_id)
            .or_insert_with(|| GuildCharacterRow { character_id, ..Default::default() });
        row.name = login.name.clone();
        (row.sex, row.class, row.path, row.faction) = (login.sex, login.class, login.path, login.faction);
        row.level = u8::try_from(login.level).unwrap_or(u8::MAX);
        state.online.insert(character_id, Online { outbox: login.outbox });
        let guilds = state.guilds_of(character_id);
        let affiliation = state.affiliation(character_id);
        let mut list = GuildList::default();
        for (index, &guild_id) in guilds.iter().enumerate() {
            let guild = &state.guilds[&guild_id];
            let mut member = state.net_member(guild, character_id);
            if affiliation == Some(guild_id) {
                list.show_nameplate_index = index as u32;
                // NexusForever: "TODO: research this".
                member.recruitment_availability = 1;
            }
            list.guilds.push((state.net_guild(guild_id), member, GuildWithdrawalInfo::default()));
        }
        let mut own = vec![packet(&ServerGuildInit { list })];
        for &guild_id in &guilds {
            let change = state.member_change_packet(guild_id, character_id);
            let online = state.result_packet(guild_id, refuse_named(guild_result::MEMBER_ONLINE, &login.name));
            for message in [change, online] {
                state.broadcast(guild_id, &message, Some(character_id));
                own.push(message);
            }
        }
        (state.look(character_id), own)
    }

    /// The character left the game (`GuildManager.OnLogout`): its guilds' members are told. Its invite goes.
    pub fn logout(&self, character_id: u64, level: u32) {
        let mut state = self.state();
        if state.online.remove(&character_id).is_none() {
            return;
        }
        state.invites.remove(&character_id);
        let name = state.name(character_id);
        if let Some(row) = state.characters.get_mut(&character_id) {
            row.last_online = Some(Utc::now().naive_utc());
            row.level = u8::try_from(level).unwrap_or(u8::MAX);
        }
        for guild_id in state.guilds_of(character_id) {
            state.announce_member(guild_id, character_id);
            state.announce(guild_id, refuse_named(guild_result::MEMBER_OFFLINE, &name));
        }
    }

    /// A character in the game reached a level: its guilds' rosters show it.
    pub fn level(&self, character_id: u64, level: u32) {
        if let Some(row) = self.state().characters.get_mut(&character_id) {
            row.level = u8::try_from(level).unwrap_or(u8::MAX);
        }
    }

    /// A character was deleted (StarCore): it leaves its guilds, whose members are told.
    pub fn deleted(&self, character_id: u64, hooks: &dyn GuildHooks) {
        let mut state = self.state();
        let name = state.name(character_id);
        for guild_id in state.guilds_of(character_id) {
            state.leave(guild_id, character_id, guild_result::MEMBER_QUIT, false, hooks);
            state.announce(guild_id, refuse_named(guild_result::MEMBER_QUIT, &name));
        }
        state.invites.retain(|&invitee, invite| invitee != character_id && invite.inviter != character_id);
        state.characters.remove(&character_id);
        state.flags.remove(&character_id);
    }

    /// The guilds a character leads.
    pub fn led_by(&self, character_id: u64) -> usize {
        self.state().guilds.values().filter(|g| g.leader == Some(character_id)).count()
    }

    /// `ClientGuildRegister`, the price already checked: the guild is created with the character as its leader, or
    /// the character told why not. Returns whether it was.
    pub fn register(
        &self,
        character_id: u64,
        request: &ClientGuildRegister,
        game: &GameData,
        hooks: &dyn GuildHooks,
    ) -> bool {
        let mut state = self.state();
        match state.register(character_id, request, game, hooks) {
            Ok(()) => true,
            Err(refusal) => {
                state.result(character_id, 0, refusal);
                false
            }
        }
    }

    /// `ClientGuildOperation` (`GlobalGuildManager.HandleGuildOperation`): the character is told when it fails.
    pub fn operation(
        &self,
        character_id: u64,
        request: &ClientGuildOperation,
        names: &NameFilter,
        hooks: &dyn GuildHooks,
    ) {
        let mut state = self.state();
        let guild_id = request.guild.id;
        let Some(guild) = state.guilds.get(&guild_id) else {
            state.result(character_id, 0, refuse(guild_result::NOT_A_GUILD));
            return;
        };
        if !guild.members.contains_key(&character_id) {
            state.result(character_id, 0, refuse(guild_result::NOT_IN_THAT_GUILD));
            return;
        }
        match state.operate(guild_id, character_id, request, names, hooks) {
            Ok(None) => {}
            Ok(Some(told)) | Err(told) => state.result(character_id, guild_id, told),
        }
    }

    /// `ClientGuildInviteResponse` (`GuildManager.CanAcceptInviteToGuild`, `AcceptInviteToGuild`): the inviter is
    /// told the answer, and the invitee joins if it accepted and may.
    pub fn respond_invite(&self, character_id: u64, accepted: bool, hooks: &dyn GuildHooks) {
        let mut state = self.state();
        let Some(invite) = state.invites.remove(&character_id) else {
            state.result(character_id, 0, refuse(guild_result::NO_PENDING_INVITES));
            return;
        };
        let guild_id = invite.guild_id;
        let Some(guild) = state.guilds.get(&guild_id) else {
            state.result(character_id, 0, refuse(guild_result::NOT_A_GUILD));
            return;
        };
        let name = state.name(character_id);
        if accepted {
            let refusal = if guild.members.len() >= max_members(guild.kind) {
                Some(guild_result::CANNOT_INVITE_GUILD_FULL)
            } else if guild.members.contains_key(&character_id) {
                Some(guild_result::ALREADY_A_MEMBER)
            } else if state.count_of(character_id, guild.kind) >= max_per_character(guild.kind) {
                Some(too_many(guild.kind))
            } else {
                None
            };
            if let Some(result) = refusal {
                state.result(character_id, guild_id, refuse(result));
                return;
            }
        }
        let answer = if accepted { guild_result::INVITE_ACCEPTED } else { guild_result::INVITE_DECLINED };
        state.result(invite.inviter, guild_id, refuse_named(answer, &name));
        if accepted {
            state.join(guild_id, character_id, hooks);
        }
    }

    /// `ClientGuildHolomarkUpdate` (`GuildManager.UpdateHolomark`): the character's flags change, written, and its
    /// holomark follows. Nothing for a character in no guild (NexusForever fails).
    pub fn holomark(&self, character_id: u64, request: [bool; 4]) {
        let mut state = self.state();
        if state.count_of(character_id, guild_type::GUILD) == 0 {
            return;
        }
        let [left_hidden, right_hidden, back_hidden, near] = request;
        let mut flags = state.flags.get(&character_id).copied().unwrap_or_default();
        for (flag, set) in [
            (HOLOMARK_HIDE_LEFT, left_hidden),
            (HOLOMARK_HIDE_RIGHT, right_hidden),
            (HOLOMARK_HIDE_BACK, back_hidden),
            (HOLOMARK_NEAR, near),
        ] {
            if set {
                flags |= flag;
            } else {
                flags &= !flag;
            }
        }
        state.flags.insert(character_id, flags);
        state.write(GuildWrite::SetCharacterFlags { character_id, flags });
        state.send_look(character_id);
    }
}

async fn write_behind<S: GuildStore>(store: S, mut ops: mpsc::UnboundedReceiver<Op>) {
    while let Some(op) = ops.recv().await {
        match op {
            Op::Write(write) => {
                if let Err(error) = store.write(&write).await {
                    tracing::warn!(%error, change = write_kind(&write), "guild not updated in the character database");
                }
            }
            Op::Flush(done) => drop(done.send(())),
        }
    }
}

/// A write, for the log.
fn write_kind(write: &GuildWrite) -> &'static str {
    match write {
        GuildWrite::AddGuild(_) => "add guild",
        GuildWrite::DeleteGuild { .. } => "delete guild",
        GuildWrite::SetLeader { .. } => "leader",
        GuildWrite::SetFlags { .. } => "flags",
        GuildWrite::SetMessageOfTheDay { .. } => "message of the day",
        GuildWrite::SetAdditionalInfo { .. } => "info",
        GuildWrite::SetRank { .. } => "rank",
        GuildWrite::RemoveRank { .. } => "remove rank",
        GuildWrite::SetMember { .. } => "member",
        GuildWrite::RemoveMember { .. } => "remove member",
        GuildWrite::SetAffiliation { .. } => "affiliation",
        GuildWrite::SetCharacterFlags { .. } => "character flags",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_database::MemoryGuildStore;
    use starcore_protocol::Opcode;
    use starcore_protocol::Packet as ClientPacket;
    use starcore_protocol::message::ServerMessageRead;
    use std::cell::RefCell;
    use std::collections::HashSet;

    const REALM: u16 = 1;
    const EXILE: u16 = 166;
    const DOMINION: u16 = 167;
    const GUILD: u8 = guild_type::GUILD;
    use guild_result::*;

    /// The chat channels the guilds change, recorded.
    #[derive(Default)]
    struct Fake {
        events: RefCell<Vec<String>>,
    }

    impl Fake {
        fn events(&self) -> Vec<String> {
            std::mem::take(&mut *self.events.borrow_mut())
        }
    }

    impl GuildHooks for Fake {
        fn join_channel(&self, channel_type: u16, guild_id: u64, character_id: u64, _: &str, _: u32) {
            self.events.borrow_mut().push(format!("{character_id} joins {channel_type} of {guild_id}"));
        }

        fn leave_channel(&self, channel_type: u16, guild_id: u64, character_id: u64) {
            self.events.borrow_mut().push(format!("{character_id} leaves {channel_type} of {guild_id}"));
        }

        fn disband_channels(&self, guild_id: u64) {
            self.events.borrow_mut().push(format!("channels of {guild_id} disbanded"));
        }
    }

    /// Standard parts 1 (background), 2 (foreground) and 3 (scan lines), and dye 7.
    fn game() -> GameData {
        let mut game = GameData { names: NameFilter::new(&[("darn".into(), 0)]), ..Default::default() };
        game.guild_standard_parts = HashMap::from([(1, (3, 1001)), (2, (4, 1002)), (3, (5, 1003))]);
        game.dye_color_ramps = HashSet::from([7]);
        game
    }

    fn standard() -> GuildStandard {
        let part = |part_id| StandardPart { part_id, dye_color_ramp_ids: [7, 0, 0] };
        GuildStandard { background: part(1), foreground: part(2), scan_lines: part(3) }
    }

    fn request(guild_type: u8, name: &str) -> ClientGuildRegister {
        ClientGuildRegister {
            guild_type,
            name: name.into(),
            master_title: "Chef".into(),
            council_title: "Conseil".into(),
            member_title: "Membre".into(),
            standard: standard(),
            ..Default::default()
        }
    }

    fn op(guild_id: u64, operation: u8, rank: u32, data: u64, text: &str) -> ClientGuildOperation {
        ClientGuildOperation {
            guild: Identity { realm_id: REALM, id: guild_id },
            rank,
            data,
            text: text.into(),
            operation,
        }
    }

    type Inbox = mpsc::UnboundedReceiver<Mail>;

    fn enter(guilds: &Guilds, id: u64, name: &str, faction: u16) -> (Inbox, GuildLook, Vec<Vec<u8>>) {
        let (outbox, inbox) = mpsc::unbounded_channel();
        let login = Login {
            character_id: id,
            name: name.into(),
            sex: 0,
            class: 1,
            path: 2,
            faction,
            level: 10,
            flags: 0,
            outbox,
        };
        let (look, own) = guilds.login(login);
        (inbox, look, own)
    }

    /// The packets and looks a character received.
    fn drain(inbox: &mut Inbox) -> (Vec<Vec<u8>>, Vec<GuildLook>) {
        let (mut packets, mut looks) = (Vec::new(), Vec::new());
        while let Ok(mail) = inbox.try_recv() {
            match mail {
                Mail::Packet(packet) => packets.push(packet.to_vec()),
                Mail::Guild(look) => looks.push(look),
                Mail::Kill { .. } | Mail::Letter(_) => {}
            }
        }
        (packets, looks)
    }

    fn parse(packet: &[u8]) -> ClientPacket {
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        ClientPacket { opcode, payload: packet[2..].to_vec(), encrypted: false }
    }

    fn decode<M: ServerMessageRead>(packet: &[u8]) -> M {
        parse(packet).decode_server::<M>().unwrap()
    }

    fn opcodes(packets: &[Vec<u8>]) -> Vec<Opcode> {
        packets.iter().map(|p| parse(p).known_opcode().unwrap()).collect()
    }

    /// The guild results among the packets: result, reference id, text.
    fn results(packets: &[Vec<u8>]) -> Vec<(u8, u32, String)> {
        packets
            .iter()
            .filter(|p| parse(p).known_opcode() == Some(Opcode::ServerGuildResult))
            .map(|p| decode::<ServerGuildResult>(p))
            .map(|r| (r.result, r.reference_id, r.target_name))
            .collect()
    }

    fn told(result: u8, text: &str) -> (u8, u32, String) {
        (result, 0, text.into())
    }

    fn holomark_displays(look: &GuildLook) -> Vec<(u8, u16)> {
        look.holomark.iter().map(|v| (v.slot, v.display_id)).collect()
    }

    /// Alice (10) creates guild 1, which Bob (20) joins.
    fn pair(guilds: &Guilds, fake: &Fake, game: &GameData) -> (Inbox, Inbox) {
        let (mut alice, _, _) = enter(guilds, 10, "Alice", EXILE);
        let (mut bob, _, _) = enter(guilds, 20, "Bob", EXILE);
        assert!(guilds.register(10, &request(GUILD, "Les Étoiles"), game, fake));
        guilds.operation(10, &op(1, operation::MEMBER_INVITE, 0, 0, "bob"), &game.names, fake);
        guilds.respond_invite(20, true, fake);
        drain(&mut alice);
        drain(&mut bob);
        fake.events();
        (alice, bob)
    }

    #[test]
    fn registering_a_guild_makes_its_founder_lead_it_under_its_name() {
        let (guilds, fake, game) = (Guilds::new(REALM), Fake::default(), game());
        let (mut alice, look, own) = enter(&guilds, 10, "Alice", EXILE);
        assert_eq!(look, GuildLook::default());
        assert_eq!(opcodes(&own), [Opcode::ServerGuildInit]);

        let mut bad_standard = request(GUILD, "Les Étoiles");
        bad_standard.standard.foreground.part_id = 1;
        let mut bad_dye = request(GUILD, "Les Étoiles");
        bad_dye.standard.scan_lines.dye_color_ramp_ids[2] = 8;
        let mut bad_title = request(GUILD, "Les Étoiles");
        bad_title.council_title = "Seize caractères+".into();
        for refused in [
            request(GUILD, "Darned"),
            request(GUILD, "Ab"),
            request(guild_type::COMMUNITY, "Maison"),
            bad_standard,
            bad_dye,
            bad_title,
        ] {
            assert!(!guilds.register(10, &refused, &game, &fake));
        }
        let (packets, looks) = drain(&mut alice);
        assert_eq!(
            results(&packets),
            [
                told(INVALID_GUILD_NAME, "Darned"),
                told(INVALID_GUILD_NAME, "Ab"),
                told(MUST_BE_HOMEOWNER, ""),
                told(INVALID_STANDARD, ""),
                told(INVALID_STANDARD, ""),
                told(INVALID_RANK_NAME, "Seize caractères+"),
            ]
        );
        assert!(looks.is_empty());

        assert!(guilds.register(10, &request(GUILD, "Les Étoiles"), &game, &fake));
        let (packets, looks) = drain(&mut alice);
        let expected = [
            Opcode::ServerGuildResult,
            Opcode::ServerGuildJoin,
            Opcode::ServerGuildRoster,
            Opcode::ServerGuildMemberChange,
        ];
        assert_eq!(opcodes(&packets), expected);
        let created: ServerGuildResult = decode(&packets[0]);
        assert_eq!((created.result, created.target_name.as_str(), created.guild.id), (YOU_CREATED, "Les Étoiles", 1));
        let join: ServerGuildJoin = decode(&packets[1]);
        assert_eq!(
            (join.guild.guild_id, join.guild.guild_type, join.member.rank, join.show_nameplate),
            (1, GUILD, 0, true)
        );
        assert_eq!(join.guild.name, "Les Étoiles");
        let names: Vec<&str> = join.guild.ranks.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Chef", "Conseil", "", "", "", "", "", "", "", "Membre"]);
        assert_eq!(join.guild.ranks[0].permissions, rank_permission::LEADER);
        assert_eq!((join.guild.standard, join.guild.member_count, join.guild.online_member_count), (standard(), 1, 1));
        let roster: ServerGuildRoster = decode(&packets[2]);
        assert_eq!((roster.members.len(), roster.members[0].name.as_str(), roster.done), (1, "Alice", true));
        let [look] = looks.as_slice() else { panic!("one look: {looks:?}") };
        assert_eq!(
            (look.name.as_str(), look.guild_type, look.guild_ids.as_slice()),
            ("Les Étoiles", GUILD, [1].as_slice())
        );
        let frame = [(56, 5411), (61, 5580), (62, 5581), (63, 5582)];
        assert_eq!(holomark_displays(look), [[(52, 1003), (54, 1001), (55, 1002)].as_slice(), &frame].concat());
        assert_eq!(fake.events(), ["10 joins 15 of 1", "10 joins 16 of 1"]);

        // A second guild is refused; the name is taken for guilds, whatever the case, but not for circles.
        assert!(!guilds.register(10, &request(GUILD, "Autre"), &game, &fake));
        let (_, _, _) = enter(&guilds, 20, "Bob", EXILE);
        assert!(!guilds.register(20, &request(GUILD, "LES ÉTOILES"), &game, &fake));
        assert!(guilds.register(20, &request(guild_type::CIRCLE, "Les Étoiles"), &game, &fake));
        assert_eq!(results(&drain(&mut alice).0), [told(AT_MAX_GUILD_COUNT, "")]);
        assert_eq!(fake.events(), ["20 joins 17 of 2"]);
        assert_eq!(guilds.led_by(10), 1);
    }

    #[test]
    fn members_are_invited_promoted_and_handed_the_guild() {
        let (guilds, fake, game) = (Guilds::new(REALM), Fake::default(), game());
        let names = &game.names;
        let (mut alice, _, _) = enter(&guilds, 10, "Alice", EXILE);
        let (mut bob, _, _) = enter(&guilds, 20, "Bob", EXILE);
        let (mut carl, _, _) = enter(&guilds, 30, "Carl", DOMINION);
        assert!(guilds.register(10, &request(GUILD, "Les Étoiles"), &game, &fake));
        drain(&mut alice);
        fake.events();

        guilds.operation(10, &op(1, operation::MEMBER_INVITE, 0, 0, "carl"), names, &fake);
        guilds.operation(10, &op(1, operation::MEMBER_INVITE, 0, 0, "BOB"), names, &fake);
        guilds.operation(10, &op(1, operation::MEMBER_INVITE, 0, 0, "bob"), names, &fake);
        let expected = [
            told(UNKNOWN_CHARACTER, "carl"),
            told(INVITE_SENT, "Bob"),
            told(CHARACTER_ALREADY_HAS_A_GUILD_INVITE, "Bob"),
        ];
        assert_eq!(results(&drain(&mut alice).0), expected);
        assert!(drain(&mut carl).0.is_empty());
        let invite: ServerGuildInvite = decode(&drain(&mut bob).0[0]);
        assert_eq!(
            (invite.inviter_name.as_str(), invite.guild_name.as_str(), invite.guild_type),
            ("Alice", "Les Étoiles", GUILD)
        );

        guilds.respond_invite(20, true, &fake);
        let (packets, _) = drain(&mut alice);
        assert_eq!(opcodes(&packets), [Opcode::ServerGuildResult, Opcode::ServerGuildMemberChange]);
        assert_eq!(results(&packets), [told(INVITE_ACCEPTED, "Bob")]);
        let (packets, looks) = drain(&mut bob);
        assert_eq!(results(&packets), [told(YOU_JOINED, "Les Étoiles")]);
        let join: ServerGuildJoin = decode(&packets[1]);
        assert_eq!((join.member.rank, join.guild.member_count, join.show_nameplate), (9, 2, true));
        assert_eq!(looks.len(), 1);
        assert_eq!(fake.events(), ["20 joins 15 of 1"]);
        guilds.respond_invite(20, true, &fake);
        assert_eq!(results(&drain(&mut bob).0), [told(NO_PENDING_INVITES, "")]);

        // A member may not invite; the leader promotes it to the council, not further.
        guilds.operation(20, &op(1, operation::MEMBER_INVITE, 0, 0, "carl"), names, &fake);
        assert_eq!(results(&drain(&mut bob).0), [told(RANK_LACKS_SUFFICIENT_PERMISSIONS, "")]);
        guilds.operation(10, &op(1, operation::MEMBER_PROMOTE, 0, 0, "bob"), names, &fake);
        let (packets, _) = drain(&mut bob);
        let change: ServerGuildMemberChange = decode(&packets[0]);
        assert_eq!((change.member.name.as_str(), change.member.rank), ("Bob", 1));
        assert_eq!(results(&packets), [told(PROMOTED_MEMBER, "Bob")]);
        assert_eq!(fake.events(), ["20 joins 16 of 1"]);
        drain(&mut alice);
        guilds.operation(10, &op(1, operation::MEMBER_PROMOTE, 0, 0, "Bob"), names, &fake);
        guilds.operation(10, &op(1, operation::MEMBER_QUIT, 0, 0, ""), names, &fake);
        guilds.operation(10, &op(1, operation::MAKE_LEADER, 0, 0, "Alice"), names, &fake);
        guilds.operation(10, &op(1, operation::MAKE_LEADER, 0, 0, "Nobody"), names, &fake);
        let expected = [
            told(CANNOT_PROMOTE, ""),
            told(GUILDMASTER_CANNOT_LEAVE_GUILD, ""),
            told(MEMBER_ALREADY_GUILD_MASTER, "Alice"),
            told(CHARACTER_NOT_IN_YOUR_GUILD, "Nobody"),
        ];
        assert_eq!(results(&drain(&mut alice).0), expected);

        // The leader hands the guild over, then leaves it.
        drain(&mut bob);
        guilds.operation(10, &op(1, operation::MAKE_LEADER, 0, 0, "bob"), names, &fake);
        let (packets, _) = drain(&mut bob);
        let ranks: Vec<(String, u32)> = packets
            .iter()
            .filter(|p| parse(p).known_opcode() == Some(Opcode::ServerGuildMemberChange))
            .map(|p| decode::<ServerGuildMemberChange>(p).member)
            .map(|m| (m.name, m.rank))
            .collect();
        assert_eq!(ranks, [("Bob".to_string(), 0), ("Alice".to_string(), 1)]);
        assert_eq!(results(&packets), [told(PROMOTED_TO_GUILD_MASTER, "Bob")]);
        assert_eq!(guilds.led_by(20), 1);
        guilds.operation(10, &op(1, operation::MAKE_LEADER, 0, 0, "Alice"), names, &fake);
        assert_eq!(
            results(&drain(&mut alice).0),
            [told(PROMOTED_TO_GUILD_MASTER, "Bob"), told(RANK_LACKS_SUFFICIENT_PERMISSIONS, "")]
        );
        guilds.operation(10, &op(1, operation::MEMBER_QUIT, 0, 0, ""), names, &fake);
        let (packets, looks) = drain(&mut alice);
        assert_eq!(opcodes(&packets), [Opcode::ServerGuildResult, Opcode::ServerGuildRemove]);
        assert_eq!(results(&packets), [told(YOU_QUIT, "Les Étoiles")]);
        assert_eq!(looks, [GuildLook::default()]);
        let (packets, _) = drain(&mut bob);
        let removed: ServerGuildMemberRemove = decode(&packets[0]);
        assert_eq!((removed.member.id, removed.member_count, removed.online_member_count), (10, 1, 1));
        assert_eq!(results(&packets), [told(MEMBER_QUIT, "Alice")]);
        assert_eq!(fake.events(), ["10 leaves 15 of 1", "10 leaves 16 of 1"]);
        guilds.operation(10, &op(1, operation::ROSTER_REQUEST, 0, 0, ""), names, &fake);
        assert_eq!(results(&drain(&mut alice).0), [told(NOT_IN_THAT_GUILD, "")]);
    }

    #[test]
    fn ranks_change_kicks_remove_and_disbanding_ends_the_guild() {
        let (guilds, fake, game) = (Guilds::new(REALM), Fake::default(), game());
        let names = &game.names;
        let (mut alice, mut bob) = pair(&guilds, &fake, &game);
        let officer = u64::from(rank_permission::MEMBER_CHAT | rank_permission::OFFICER_CHAT);

        guilds.operation(10, &op(1, operation::RANK_ADD, 2, officer, "Officier"), names, &fake);
        let (packets, _) = drain(&mut bob);
        assert_eq!(opcodes(&packets), [Opcode::ServerGuildRankChange, Opcode::ServerGuildResult]);
        let ranks: ServerGuildRankChange = decode(&packets[0]);
        assert_eq!((ranks.ranks[2].name.as_str(), ranks.ranks[2].permissions), ("Officier", officer as u32));
        assert_eq!(results(&packets), [(RANK_CREATED, 2, "Officier".into())]);
        drain(&mut alice);
        guilds.operation(10, &op(1, operation::RANK_ADD, 2, 0, "Autre"), names, &fake);
        guilds.operation(10, &op(1, operation::RANK_ADD, 3, 0, "OFFICIER"), names, &fake);
        guilds.operation(10, &op(1, operation::RANK_DELETE, 1, 0, ""), names, &fake);
        guilds.operation(10, &op(1, operation::RANK_RENAME, 2, 0, "Capitaine"), names, &fake);
        guilds.operation(20, &op(1, operation::MEMBER_REMOVE, 0, 0, "Alice"), names, &fake);
        guilds.operation(10, &op(1, operation::MEMBER_DEMOTE, 0, 0, "Bob"), names, &fake);
        guilds.operation(10, &op(1, operation::BANK_TAB_RENAME, 0, 0, ""), names, &fake);
        let expected = [
            (INVALID_RANK, 2, "Autre".into()),
            told(DUPLICATE_RANK_NAME, "OFFICIER"),
            (CANNOT_DELETE_DEFAULT_RANKS, 1, String::new()),
            (RANK_RENAMED, 2, "Capitaine".into()),
            told(CANNOT_DEMOTE_LOWEST_RANK, ""),
            told(UNABLE_TO_PROCESS, ""),
        ];
        assert_eq!(results(&drain(&mut alice).0), expected);
        assert_eq!(
            results(&drain(&mut bob).0),
            [(RANK_RENAMED, 2, "Capitaine".into()), told(RANK_LACKS_RANK_RENAME_PERMISSION, "")]
        );

        // The members' rank opens the officers' channel: the member joins it.
        let data = officer | u64::from(rank_permission::DISABLED);
        guilds.operation(10, &op(1, operation::RANK_PERMISSIONS, 9, data, "Membre"), names, &fake);
        assert_eq!(fake.events(), ["20 joins 16 of 1"]);
        let ranks: ServerGuildRankChange = decode(&drain(&mut bob).0[0]);
        assert_eq!(ranks.ranks[9].permissions, officer as u32);
        drain(&mut alice);

        guilds.operation(10, &op(1, operation::MEMBER_REMOVE, 0, 0, "bob"), names, &fake);
        let (packets, looks) = drain(&mut bob);
        assert_eq!(opcodes(&packets), [Opcode::ServerGuildResult, Opcode::ServerGuildRemove]);
        assert_eq!(results(&packets), [told(KICKED_YOU, "Les Étoiles")]);
        assert_eq!(looks, [GuildLook::default()]);
        let (packets, _) = drain(&mut alice);
        assert_eq!(opcodes(&packets), [Opcode::ServerGuildMemberRemove, Opcode::ServerGuildResult]);
        assert_eq!(results(&packets), [told(KICKED_MEMBER, "Bob")]);
        assert_eq!(fake.events(), ["20 leaves 15 of 1", "20 leaves 16 of 1"]);

        guilds.operation(10, &op(1, operation::RANK_DELETE, 2, 0, "Capitaine"), names, &fake);
        assert_eq!(results(&drain(&mut alice).0), [told(RANK_DELETED, "Capitaine")]);
        guilds.operation(10, &op(1, operation::DISBAND, 0, 0, ""), names, &fake);
        let (packets, looks) = drain(&mut alice);
        assert_eq!(opcodes(&packets), [Opcode::ServerGuildResult, Opcode::ServerGuildRemove]);
        assert_eq!(results(&packets), [told(GUILD_DISBANDED, "Les Étoiles")]);
        assert_eq!(looks, [GuildLook::default()]);
        assert_eq!(fake.events(), ["10 leaves 15 of 1", "10 leaves 16 of 1", "channels of 1 disbanded"]);
        guilds.operation(10, &op(1, operation::ROSTER_REQUEST, 0, 0, ""), names, &fake);
        assert_eq!(results(&drain(&mut alice).0), [told(NOT_A_GUILD, "")]);
        assert_eq!(guilds.led_by(10), 0);
    }

    #[test]
    fn guild_only_operations_motd_info_and_taxes() {
        let (guilds, fake, game) = (Guilds::new(REALM), Fake::default(), game());
        let names = &game.names;
        let (mut alice, mut bob) = pair(&guilds, &fake, &game);
        guilds.operation(10, &op(1, operation::MESSAGE_OF_THE_DAY, 0, 0, "Bienvenue"), names, &fake);
        guilds.operation(10, &op(1, operation::ADDITIONAL_INFO, 0, 0, &"i".repeat(400)), names, &fake);
        guilds.operation(10, &op(1, operation::TAX_UPDATE, 0, 1, ""), names, &fake);
        let (packets, _) = drain(&mut bob);
        let expected =
            [Opcode::ServerGuildMotdUpdate, Opcode::ServerGuildInfoMessageUpdate, Opcode::ServerGuildFlagsUpdate];
        assert_eq!(opcodes(&packets), expected);
        let flags: ServerGuildFlagsUpdate = decode(&packets[2]);
        assert_eq!(flags.flags, guild_flags::TAXES);
        drain(&mut alice);
        guilds.operation(20, &op(1, operation::MESSAGE_OF_THE_DAY, 0, 0, "Non"), names, &fake);
        guilds.operation(20, &op(1, operation::TAX_UPDATE, 0, 0, ""), names, &fake);
        guilds.operation(20, &op(1, operation::EDIT_PLAYER_NOTE, 0, 0, "Darn"), names, &fake);
        guilds.operation(20, &op(1, operation::EDIT_PLAYER_NOTE, 0, 0, "Soigneur"), names, &fake);
        let (packets, _) = drain(&mut bob);
        assert_eq!(
            results(&packets),
            [
                told(RANK_LACKS_SUFFICIENT_PERMISSIONS, ""),
                told(RANK_LACKS_SUFFICIENT_PERMISSIONS, ""),
                told(INVALID_MEMBER_NOTE, "")
            ]
        );
        let change: ServerGuildMemberChange = decode(packets.last().unwrap());
        assert_eq!(change.member.note, "Soigneur");

        // A circle has none of these.
        assert!(guilds.register(20, &request(guild_type::CIRCLE, "Cercle"), &game, &fake));
        drain(&mut bob);
        guilds.operation(20, &op(2, operation::MESSAGE_OF_THE_DAY, 0, 0, "Salut"), names, &fake);
        assert_eq!(results(&drain(&mut bob).0), [told(NOT_A_GUILD, "")]);
        // The guild sent at login has its message of the day.
        guilds.logout(20, 10);
        let (_, look, own) = enter(&guilds, 20, "Bob", EXILE);
        assert_eq!((look.name.as_str(), look.guild_ids.as_slice()), ("Les Étoiles", [1, 2].as_slice()));
        let init: ServerGuildInit = decode(&own[0]);
        let guilds_sent: Vec<(&str, &str)> =
            init.list.guilds.iter().map(|(g, _, _)| (g.name.as_str(), g.info.message_of_the_day.as_str())).collect();
        assert_eq!(guilds_sent, [("Les Étoiles", "Bienvenue"), ("Cercle", "")]);
    }

    #[test]
    fn members_entering_and_leaving_the_game_are_announced() {
        let (guilds, fake, game) = (Guilds::new(REALM), Fake::default(), game());
        let (mut alice, _bob) = pair(&guilds, &fake, &game);
        guilds.logout(20, 12);
        let (packets, _) = drain(&mut alice);
        assert_eq!(opcodes(&packets), [Opcode::ServerGuildMemberChange, Opcode::ServerGuildResult]);
        let change: ServerGuildMemberChange = decode(&packets[0]);
        assert_eq!((change.member.level, change.online_member_count), (12, 1));
        assert!(change.member.last_logout_days <= 0.0);
        assert_eq!(results(&packets), [told(MEMBER_OFFLINE, "Bob")]);

        let (_bob, look, own) = enter(&guilds, 20, "Bob", EXILE);
        assert_eq!(look.name, "Les Étoiles");
        let expected = [Opcode::ServerGuildInit, Opcode::ServerGuildMemberChange, Opcode::ServerGuildResult];
        assert_eq!(opcodes(&own), expected);
        let init: ServerGuildInit = decode(&own[0]);
        assert_eq!((init.list.show_nameplate_index, init.list.guilds.len()), (0, 1));
        assert_eq!(init.list.guilds[0].1.recruitment_availability, 1);
        assert_eq!(results(&drain(&mut alice).0), [told(MEMBER_ONLINE, "Bob")]);

        // The holomark follows the character's settings.
        guilds.holomark(20, [false, false, true, true]);
        let look = guilds.state().look(20);
        assert_eq!(look.flags, HOLOMARK_HIDE_BACK | HOLOMARK_NEAR);
        let shown: Vec<(u8, u16)> = holomark_displays(&look).into_iter().skip(3).collect();
        assert_eq!(shown, [(56, 5411), (62, 7164), (63, 7165)]);
        // Showing a circle hides it.
        assert!(guilds.register(20, &request(guild_type::CIRCLE, "Cercle"), &game, &fake));
        guilds.operation(20, &op(2, operation::SET_NAMEPLATE_AFFILIATION, 0, 0, ""), &game.names, &fake);
        let look = guilds.state().look(20);
        assert_eq!((look.name.as_str(), look.guild_type, look.holomark.len()), ("Cercle", guild_type::CIRCLE, 0));

        // A deleted character leaves its guilds.
        guilds.deleted(20, &fake);
        let (packets, _) = drain(&mut alice);
        assert_eq!(opcodes(&packets).last(), Some(&Opcode::ServerGuildResult));
        assert_eq!(results(&packets).last(), Some(&told(MEMBER_QUIT, "Bob")));
        assert_eq!(fake.events(), ["20 joins 17 of 2", "20 leaves 15 of 1", "20 leaves 17 of 2"]);
    }

    #[tokio::test]
    async fn guilds_are_written_and_read_back() {
        let (fake, game) = (Fake::default(), game());
        let at = |day| chrono::NaiveDate::from_ymd_opt(2026, 1, day).unwrap().and_hms_opt(0, 0, 0).unwrap();
        let character = |character_id, name: &str, guild_affiliation| GuildCharacterRow {
            character_id,
            name: name.into(),
            faction: EXILE,
            level: 20,
            guild_affiliation,
            ..Default::default()
        };
        let rank =
            |index, name: &str, permission| GuildRankRow { index, name: name.into(), permission, ..Default::default() };
        let member = |character_id, rank| GuildMemberRow {
            character_id,
            rank,
            note: String::new(),
            community_plot_reservation: -1,
        };
        let store = MemoryGuildStore::new();
        store.set(GuildRows {
            guilds: vec![GuildRow {
                id: 4,
                guild_type: GUILD,
                name: "Anciens".into(),
                leader_id: Some(10),
                create_time: at(2),
                ranks: vec![rank(0, "Chef", rank_permission::LEADER), rank(9, "Membre", rank_permission::MEMBER_CHAT)],
                // 30 is gone; 20 has a rank that is gone.
                members: vec![member(10, 0), member(20, 5), member(30, 9)],
                data: Some(GuildDataRow {
                    message_of_the_day: "Salut".into(),
                    scan_lines_part_id: 3,
                    background_icon_part_id: 1,
                    foreground_icon_part_id: 2,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            max_guild_id: 6,
            // 10 names a guild it is not in; 20 names none.
            characters: vec![character(10, "Alice", Some(5)), character(20, "Bob", None)],
        });

        let guilds = Guilds::new(REALM);
        let ((count, members), writer) = guilds.attach(store.snapshot(), store.clone(), &game);
        assert_eq!((count, members), (1, 2));
        let writer = tokio::spawn(writer);
        let channels = guilds.channels();
        let names: Vec<(u64, u16, Vec<u64>)> =
            channels.iter().map(|(id, kind, m)| (*id, *kind, m.iter().map(|(id, _, _)| *id).collect())).collect();
        assert_eq!(names, [(4, channel::GUILD, vec![10, 20]), (4, channel::GUILD_OFFICER, vec![10])]);

        let (mut alice, look, _) = enter(&guilds, 10, "Alice", EXILE);
        assert_eq!((look.name.as_str(), look.holomark.len()), ("Anciens", 7));
        guilds.holomark(10, [true, false, false, false]);
        guilds.operation(10, &op(4, operation::MAKE_LEADER, 0, 0, "Bob"), &game.names, &fake);
        assert_eq!(results(&drain(&mut alice).0), [told(PROMOTED_TO_GUILD_MASTER, "Bob")]);
        let (_carl, _, _) = enter(&guilds, 40, "Carl", EXILE);
        assert!(guilds.register(40, &request(guild_type::WAR_PARTY, "Guerre"), &game, &fake));
        guilds.flush().await;

        let rows = store.snapshot();
        assert_eq!(rows.max_guild_id, 7);
        let [old, new] = rows.guilds.as_slice() else { panic!("two guilds: {:?}", rows.guilds) };
        assert_eq!((old.leader_id, old.members.clone()), (Some(20), vec![member(10, 9), member(20, 0)]));
        assert_eq!(
            (new.id, new.guild_type, new.name.as_str(), new.leader_id),
            (7, guild_type::WAR_PARTY, "Guerre", Some(40))
        );
        assert_eq!(new.members, [member(40, 0)]);
        assert_eq!(new.data, None);
        let affiliations: Vec<(u64, Option<u64>)> =
            rows.characters.iter().map(|c| (c.character_id, c.guild_affiliation)).collect();
        assert_eq!(affiliations, [(10, Some(4)), (20, Some(4))]);
        assert_eq!(store.character_flags(10), Some(HOLOMARK_HIDE_LEFT));

        guilds.operation(20, &op(4, operation::DISBAND, 0, 0, ""), &game.names, &fake);
        guilds.close();
        writer.await.unwrap();
        let deleted: Vec<u64> = store.deleted().iter().map(|(g, _)| g.id).collect();
        assert_eq!(deleted, [4]);
        let rows = store.snapshot();
        assert_eq!(rows.characters.iter().map(|c| c.guild_affiliation).collect::<Vec<_>>(), [None, None]);
    }
}
