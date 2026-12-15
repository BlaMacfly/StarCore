//! Guilds and the like (circles, war parties, arena teams, communities), from NexusForever's
//! `NexusForever.Network.World` (`Message/Model/Guild`).
//!
//! Many values NexusForever writes are never set by it (bank, perks, influence, PvP ratings: always 0): they are kept
//! as fields so that StarCore writes the same bits, and named after NexusForever's.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::messages::world::Identity;
use crate::{Field, Message};

/// `GuildType` (4 bits).
pub mod guild_type {
    pub const NONE: u8 = 0;
    pub const GUILD: u8 = 1;
    pub const CIRCLE: u8 = 2;
    pub const WAR_PARTY: u8 = 3;
    pub const ARENA_TEAM_2V2: u8 = 4;
    pub const ARENA_TEAM_3V3: u8 = 5;
    pub const ARENA_TEAM_5V5: u8 = 6;
    pub const COMMUNITY: u8 = 7;
}

/// `GuildFlag` (32 bits).
pub mod guild_flags {
    pub const TAXES: u32 = 0x01;
    pub const RECRUITING: u32 = 0x02;
    pub const MERCENARY: u32 = 0x04;
    pub const RENAME: u32 = 0x08;
    pub const COMMUNITY_PRIVATE: u32 = 0x10;
}

/// `GuildRankPermission` (32 bits).
pub mod rank_permission {
    pub const DISABLED: u32 = 0x0000_0001;
    pub const RESERVE_COMMUNITY_PLOT: u32 = 0x0000_0002;
    pub const CREATE_AND_REMOVE_RANK: u32 = 0x0000_0004;
    pub const EDIT_LOWER_RANK_PERMISSIONS: u32 = 0x0000_0008;
    pub const SPEND_INFLUENCE: u32 = 0x0000_0010;
    pub const RENAME_RANK: u32 = 0x0000_0020;
    pub const VOTE: u32 = 0x0000_0040;
    pub const CHANGE_MEMBER_RANK: u32 = 0x0000_0080;
    pub const INVITE: u32 = 0x0000_0100;
    pub const KICK: u32 = 0x0000_0200;
    pub const EDIT_GUILD_HOLOMARK: u32 = 0x0000_0400;
    pub const MEMBER_CHAT: u32 = 0x0000_0800;
    pub const OFFICER_CHAT: u32 = 0x0000_1000;
    pub const BANK_TAB_RENAME: u32 = 0x0000_2000;
    pub const REMOVE_COMMUNITY_PLOT_RESERVATION: u32 = 0x0000_4000;
    pub const MESSAGE_OF_THE_DAY: u32 = 0x0800_0000;
    /// The leader's rank: everything but `DISABLED`.
    pub const LEADER: u32 = 0xFFFF_FFFF - DISABLED;
    /// The council's rank.
    pub const COUNCIL: u32 = OFFICER_CHAT | MEMBER_CHAT | KICK | INVITE | CHANGE_MEMBER_RANK | VOTE;
}

/// `GuildOperation` (6 bits): what `ClientGuildOperation` asks.
pub mod operation {
    pub const DISBAND: u8 = 1;
    pub const RANK_ADD: u8 = 2;
    pub const RANK_DELETE: u8 = 3;
    pub const RANK_PERMISSIONS: u8 = 4;
    pub const NOMINATE_OR_VOTE: u8 = 5;
    pub const MEMBER_PROMOTE: u8 = 6;
    pub const MEMBER_DEMOTE: u8 = 7;
    pub const MEMBER_INVITE: u8 = 8;
    pub const MEMBER_REMOVE: u8 = 9;
    pub const MEMBER_QUIT: u8 = 10;
    pub const ROSTER_REQUEST: u8 = 11;
    pub const RANK_RENAME: u8 = 15;
    pub const SET_NAMEPLATE_AFFILIATION: u8 = 16;
    pub const MAKE_LEADER: u8 = 21;
    pub const BANK_TAB_RENAME: u8 = 22;
    pub const BANK_TAB_PERMISSIONS: u8 = 23;
    pub const WITHDRAWAL_LIMIT_CHANGE: u8 = 24;
    pub const PURCHASE_PERK: u8 = 25;
    pub const ACTIVATE_PERK: u8 = 26;
    pub const MESSAGE_OF_THE_DAY: u8 = 27;
    pub const EDIT_PLAYER_NOTE: u8 = 28;
    pub const TAX_UPDATE: u8 = 29;
    pub const REPAIR_LIMIT_CHANGE: u8 = 30;
    pub const REQUEST_BANK_LOG: u8 = 31;
    pub const REQUEST_EVENT_LOG: u8 = 32;
    pub const ADDITIONAL_INFO: u8 = 33;
    pub const GUILD_RENAME: u8 = 34;
    pub const RECRUITMENT_DESCRIPTION: u8 = 35;
    pub const RECRUITMENT_DEMAND: u8 = 36;
    pub const GUILD_CLASSIFICATION: u8 = 37;
    pub const RECRUITMENT_MIN_LEVEL: u8 = 38;
    pub const SET_MY_RECRUITMENT_AVAILABILITY: u8 = 39;
    pub const PLOT_RESERVATION: u8 = 41;
    pub const PLOT_RESERVATION_REMOVAL: u8 = 42;
}

/// `GuildResult` (8 bits).
pub mod guild_result {
    pub const SUCCESS: u8 = 0;
    pub const AT_MAX_GUILD_COUNT: u8 = 1;
    pub const INVALID_EMBLEM_SELECTED: u8 = 2;
    pub const INVALID_GUILD_NAME: u8 = 3;
    pub const NOT_IN_A_GUILD: u8 = 4;
    pub const RANK_LACKS_SUFFICIENT_PERMISSIONS: u8 = 5;
    pub const UNKNOWN_CHARACTER: u8 = 6;
    pub const CHARACTER_CANNOT_JOIN_MORE_GUILDS: u8 = 7;
    pub const CHARACTER_ALREADY_HAS_A_GUILD_INVITE: u8 = 8;
    pub const CHARACTER_INVITED: u8 = 9;
    pub const GUILDMASTER_CANNOT_LEAVE_GUILD: u8 = 10;
    pub const CHARACTER_NOT_IN_YOUR_GUILD: u8 = 11;
    pub const CANNOT_KICK_HIGHER_OR_EQUAL_RANKED_MEMBER: u8 = 12;
    pub const KICKED_MEMBER: u8 = 13;
    pub const NO_PENDING_INVITES: u8 = 14;
    pub const PENDING_INVITE_EXPIRED: u8 = 15;
    pub const CANNOT_PROMOTE: u8 = 16;
    pub const PROMOTED_TO_GUILD_MASTER: u8 = 17;
    pub const PROMOTED_MEMBER: u8 = 18;
    pub const CANNOT_DEMOTE: u8 = 19;
    pub const CANNOT_DEMOTE_LOWEST_RANK: u8 = 20;
    pub const DEMOTED_MEMBER: u8 = 21;
    pub const INVALID_RANK: u8 = 22;
    pub const INVALID_RANK_NAME: u8 = 23;
    pub const CAN_ONLY_DELETE_EMPTY_RANKS: u8 = 24;
    pub const VOTE_ALREADY_IN_PROGRESS: u8 = 25;
    pub const ALREADY_CAST_A_VOTE: u8 = 26;
    pub const INVALID_ELECTION: u8 = 27;
    pub const VOTE_FAILED_TO_PASS: u8 = 28;
    pub const NO_VOTE_IN_PROGRESS: u8 = 29;
    pub const MEMBER_ALREADY_GUILD_MASTER: u8 = 30;
    pub const VOTE_STARTED: u8 = 31;
    pub const INVITE_ACCEPTED: u8 = 32;
    pub const INVITE_DECLINED: u8 = 33;
    pub const GUILD_NAME_UNAVAILABLE: u8 = 34;
    pub const GUILD_DISBANDED: u8 = 35;
    pub const RANK_MODIFIED: u8 = 36;
    pub const RANK_CREATED: u8 = 37;
    pub const RANK_DELETED: u8 = 38;
    pub const UNABLE_TO_PROCESS: u8 = 39;
    pub const MEMBER_QUIT: u8 = 40;
    pub const VOTED: u8 = 41;
    pub const VOTE_PASSED: u8 = 42;
    pub const GUILD_LOADING: u8 = 43;
    pub const KICKED_YOU: u8 = 44;
    pub const CAN_ONLY_MODIFY_LOWER_RANKS: u8 = 45;
    pub const YOU_QUIT: u8 = 46;
    pub const YOU_JOINED: u8 = 47;
    pub const RANK_RENAMED: u8 = 48;
    pub const MEMBER_ONLINE: u8 = 49;
    pub const MEMBER_OFFLINE: u8 = 50;
    pub const CANNOT_INVITE_GUILD_FULL: u8 = 51;
    pub const VOTE_TOO_RECENT_TO_HAVE_ANOTHER: u8 = 52;
    pub const NOT_IN_THAT_GUILD: u8 = 53;
    pub const INVALID_FLAGS: u8 = 54;
    pub const AT_MAX_CIRCLE_COUNT: u8 = 55;
    pub const EMBLEM_CHANGED: u8 = 56;
    pub const EMBLEM_COLOR_CHANGED: u8 = 57;
    pub const STANDARD_CHANGED: u8 = 58;
    pub const NOT_A_GUILD: u8 = 59;
    pub const INVALID_STANDARD: u8 = 60;
    pub const YOU_CREATED: u8 = 61;
    pub const MAX_WAR_PARTY_COUNT: u8 = 62;
    pub const VENDOR_OUT_OF_RANGE: u8 = 63;
    pub const NOT_A_BANK_TAB: u8 = 64;
    pub const BANKER_OUT_OF_RANGE: u8 = 65;
    pub const NO_BANK: u8 = 66;
    pub const BANK_TAB_ALREADY_LOADED: u8 = 67;
    pub const NO_BANK_ITEM_SELECTED: u8 = 68;
    pub const BANK_ITEM_MOVED: u8 = 69;
    pub const RANK_LACKS_RANK_RENAME_PERMISSION: u8 = 70;
    pub const INVALID_BANK_TAB_NAME: u8 = 71;
    pub const CANNOT_WITHDRAW_BANK_ITEM: u8 = 72;
    pub const BANK_TAB_NOT_LOADED: u8 = 73;
    pub const CANNOT_DEPOSIT_BANK_ITEM: u8 = 74;
    pub const MAX_ARENA_TEAM_COUNT: u8 = 75;
    pub const ALREADY_A_MEMBER: u8 = 76;
    pub const BANK_TAB_WITHDRAWS_EXCEEDED: u8 = 77;
    pub const BANK_TAB_NOT_VISIBLE: u8 = 78;
    pub const BANK_TAB_DOES_NOT_ACCEPT_DEPOSITS: u8 = 79;
    pub const BANK_TAB_REQUIRES_AUTHENTICATOR: u8 = 80;
    pub const BANK_TAB_CANNOT_WITHDRAW: u8 = 81;
    pub const INSUFFICIENT_INFLUENCE: u8 = 82;
    pub const REQUIRES_PREREQ: u8 = 83;
    pub const BANK_TAB_BOUGHT: u8 = 84;
    pub const EXCEEDED_MONEY_WITHDRAW_LIMIT_TODAY: u8 = 85;
    pub const INSUFFICIENT_MONEY_IN_GUILD: u8 = 86;
    pub const INSUFFICIENT_MONEY_ON_CHARACTER: u8 = 87;
    pub const NOT_ENOUGH_RENOWN: u8 = 88;
    pub const INVALID_EMBLEM_COLOR_SELECTED: u8 = 89;
    pub const CANNOT_DISBAND_TEAM_WITH_ACTIVE_GAME: u8 = 90;
    pub const CANNOT_LEAVE_TEAM_WITH_ACTIVE_GAME: u8 = 91;
    pub const CANNOT_REMOVE_FROM_TEAM_WITH_ACTIVE_GAME: u8 = 92;
    pub const INSUFFICIENT_WAR_COINS: u8 = 93;
    pub const PERK_DOES_NOT_EXIST: u8 = 94;
    pub const PERK_IS_ALREADY_UNLOCKED: u8 = 95;
    pub const REQUIRES_PERK_PURCHASE: u8 = 96;
    pub const PERK_NOT_ACTIVATEABLE: u8 = 97;
    pub const CANNOT_MODIFY_RESIDENCE_WITH_ACTIVE_GAME: u8 = 98;
    pub const NOT_HIGH_ENOUGH_LEVEL: u8 = 99;
    pub const GENERIC_ACTIVE_GAME_FAILURE: u8 = 100;
    pub const CANNOT_CHANGE_RANKS_WITH_ACTIVE_GAME: u8 = 101;
    pub const CANNOT_CHANGE_PERMISSIONS_WITH_ACTIVE_GAME: u8 = 102;
    pub const CANNOT_EDIT_BANK_WITH_ACTIVE_GAME: u8 = 103;
    pub const INVALID_MESSAGE_OF_THE_DAY: u8 = 104;
    pub const INVALID_MEMBER_NOTE: u8 = 105;
    pub const INSUFFICENT_MEMBERS: u8 = 106;
    pub const NOT_A_WAR_PARTY: u8 = 107;
    pub const REQUIRES_ACHIEVEMENT: u8 = 108;
    pub const NOT_A_VALID_WAR_PARTY_ITEM: u8 = 109;
    pub const INVALID_GUILD_RECRUIT_DESCRIPTION: u8 = 110;
    pub const UNUSABLE_GUILD_RECRUIT_DESCRIPTION: u8 = 111;
    pub const INVALID_GUILD_INFO: u8 = 112;
    pub const NOT_ENOUGH_CREDITS: u8 = 113;
    pub const CANNOT_DELETE_DEFAULT_RANKS: u8 = 115;
    pub const DUPLICATE_RANK_NAME: u8 = 116;
    pub const INVITE_SENT: u8 = 117;
    pub const BANK_TAB_INVALID_PERMISSIONS: u8 = 118;
    pub const BUSY: u8 = 119;
    pub const PERK_IS_ALREADY_ACTIVE: u8 = 120;
    pub const CANNOT_CREATE_WHILE_IN_QUEUE: u8 = 121;
    pub const PRIVILEGE_RESTRICTED: u8 = 122;
    pub const AT_MAX_COMMUNITY_COUNT: u8 = 123;
    pub const MUST_BE_HOMEOWNER: u8 = 124;
    pub const CHARACTER_NOT_A_HOMEOWNER: u8 = 125;
    pub const RENAME_NOT_AVAILABLE: u8 = 126;
    pub const INVITE_RESTRICTED_NO_ENTITLEMENT: u8 = 127;
    pub const EXCEEDS_MONEY_TRADE_LIMIT: u8 = 128;
}

/// `GuildStandardPartType`: what part of a standard a `GuildStandardPart` table entry is.
pub mod standard_part_type {
    pub const BACKGROUND: u32 = 3;
    pub const FOREGROUND: u32 = 4;
    pub const SCAN_LINES: u32 = 5;
}

// ---------------------------------------------------------------- shared structures

/// `GuildRank`: a rank's name and permissions ([`rank_permission`]). An unused rank is nameless and `DISABLED`.
#[derive(Debug, Clone, PartialEq, Eq, Field)]
pub struct GuildRank {
    pub name: String,
    pub permissions: u32,
    pub bank_withdrawal_permissions: u64,
    pub money_withdrawal_limit: u64,
    pub repair_limit: u64,
}

impl Default for GuildRank {
    fn default() -> Self {
        Self {
            name: String::new(),
            permissions: rank_permission::DISABLED,
            bank_withdrawal_permissions: 0,
            money_withdrawal_limit: 0,
            repair_limit: 0,
        }
    }
}

/// `GuildStandard.GuildStandardPart`: a `GuildStandardPart` table entry and its three dyes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct StandardPart {
    #[field(bits = 14)]
    pub part_id: u16,
    #[field(bits = 14)]
    pub dye_color_ramp_ids: [u16; 3],
}

/// `GuildStandard`: a guild's holomark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct GuildStandard {
    pub background: StandardPart,
    pub foreground: StandardPart,
    pub scan_lines: StandardPart,
}

/// `GuildMember`: a member as the roster shows it.
#[derive(Debug, Clone, PartialEq, Field)]
pub struct GuildMember {
    pub identity: Identity,
    /// The index of its rank, 0 the leader's.
    pub rank: u32,
    pub name: String,
    #[field(bits = 2)]
    pub sex: u8,
    pub class: u32,
    pub path: u32,
    pub level: u32,
    /// Days since it left the game, as a negative number; 0 while it plays.
    pub last_logout_days: f32,
    pub pvp_wins: u32,
    pub pvp_losses: u32,
    pub pvp_draws: u32,
    pub note: String,
    pub recruitment_availability: u32,
    /// The plot it reserved in a community, -1 if none.
    pub community_plot: i32,
}

impl Default for GuildMember {
    fn default() -> Self {
        Self {
            identity: Identity::default(),
            rank: 0,
            name: String::new(),
            sex: 0,
            class: 0,
            path: 0,
            level: 0,
            last_logout_days: 0.0,
            pvp_wins: 0,
            pvp_losses: 0,
            pvp_draws: 0,
            note: String::new(),
            recruitment_availability: 0,
            community_plot: -1,
        }
    }
}

/// `GuildData.Info.PvPRating`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct PvpRating {
    pub wins: u32,
    pub losses: u32,
    pub draws: u32,
    pub rating: u32,
    pub season: u32,
    pub k_factor: u32,
}

/// `GuildData.Info`.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct GuildInfo {
    pub message_of_the_day: String,
    pub info: String,
    #[field(bits = 3)]
    pub queue_state: u8,
    pub pvp_rating: PvpRating,
    /// Days since the guild was created, as a negative number.
    pub creation_days: f32,
}

/// `GuildData.ActivePerk`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct ActivePerk {
    #[field(bits = 14)]
    pub perk: u16,
    pub end_time: f32,
}

/// `GuildData`: a guild as its members see it.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct GuildData {
    pub guild_id: u64,
    pub name: String,
    /// [`guild_flags`].
    pub flags: u32,
    /// [`guild_type`].
    #[field(bits = 4)]
    pub guild_type: u8,
    pub ranks: [GuildRank; 10],
    pub standard: GuildStandard,
    pub member_count: u32,
    pub online_member_count: u32,
    pub influence: u32,
    pub bonus_influence_remaining: u32,
    pub money: u64,
    pub war_coins: u32,
    pub bank_tab_count: u32,
    pub bank_tab_names: [String; 10],
    /// A bit per perk, bit `n % 8` of byte `n / 8` for position `n`: NexusForever never sets one.
    pub unlocked_perks: [u8; 16],
    pub active_perks: Vec<ActivePerk>,
    pub info: GuildInfo,
}

/// `GuildWithdrawlInfo`: what a member took from the guild bank today.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct GuildWithdrawalInfo {
    pub money_withdrawn_today: u64,
    pub tab_withdraw_counts: [u32; 10],
    pub repair_money_today: u64,
}

/// What `ServerGuildInit` carries: the guilds, then the character as a member of each, then its withdrawals from
/// each (one list of the three each, as NexusForever writes them), the count first and the guild whose name the
/// character shows second.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuildList {
    /// An index into `guilds`.
    pub show_nameplate_index: u32,
    pub guilds: Vec<(GuildData, GuildMember, GuildWithdrawalInfo)>,
}

impl Field for GuildList {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.guilds.len() as u64, 32);
        w.write_bits(u64::from(self.show_nameplate_index), 32);
        self.guilds.iter().for_each(|(data, _, _)| data.write_field(w, None));
        self.guilds.iter().for_each(|(_, member, _)| member.write_field(w, None));
        self.guilds.iter().for_each(|(_, _, withdrawals)| withdrawals.write_field(w, None));
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(32)? as usize;
        // A character is in a guild, five circles, a war party, three arena teams and a community at most.
        if count > 16 {
            return Err(ReadError::InvalidValue("guild count"));
        }
        let show_nameplate_index = r.read_bits(32)? as u32;
        let data = (0..count).map(|_| GuildData::read_field(r, None)).collect::<Result<Vec<_>, _>>()?;
        let members = (0..count).map(|_| GuildMember::read_field(r, None)).collect::<Result<Vec<_>, _>>()?;
        let withdrawals =
            (0..count).map(|_| GuildWithdrawalInfo::read_field(r, None)).collect::<Result<Vec<_>, _>>()?;
        let guilds = data.into_iter().zip(members).zip(withdrawals).map(|((d, m), w)| (d, m, w)).collect();
        Ok(Self { show_nameplate_index, guilds })
    }
}

// ---------------------------------------------------------------- client messages

/// Create a guild, a circle, a war party, an arena team or a community, from the registrar's window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGuildRegister)]
pub struct ClientGuildRegister {
    pub interaction_unit_id: u32,
    /// [`guild_type`].
    #[field(bits = 4)]
    pub guild_type: u8,
    pub name: String,
    pub master_title: String,
    pub council_title: String,
    pub member_title: String,
    pub standard: GuildStandard,
    pub alternate_cost: bool,
}

/// What a member does in its guild ([`operation`]): `rank`, `data` and `text` (a name, a rank name, a note...)
/// depend on the operation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGuildOperation)]
pub struct ClientGuildOperation {
    pub guild: Identity,
    pub rank: u32,
    pub data: u64,
    pub text: String,
    #[field(bits = 6)]
    pub operation: u8,
}

/// The answer to a guild invite.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGuildInviteResponse)]
pub struct ClientGuildInviteResponse {
    pub accepted: bool,
}

/// Where the guild's holomark shows on the character.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGuildHolomarkUpdate)]
pub struct ClientGuildHolomarkUpdate {
    pub left_hidden: bool,
    pub right_hidden: bool,
    pub back_hidden: bool,
    pub distance_near: bool,
}

// ---------------------------------------------------------------- server messages

/// The character's guilds, as it enters the world.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerGuildInit)]
pub struct ServerGuildInit {
    pub list: GuildList,
}

/// The character joined a guild (or created it).
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerGuildJoin)]
pub struct ServerGuildJoin {
    pub guild: GuildData,
    pub member: GuildMember,
    pub withdrawals: GuildWithdrawalInfo,
    pub show_nameplate: bool,
}

/// The guild's members.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerGuildRoster)]
pub struct ServerGuildRoster {
    pub guild: Identity,
    pub members: Vec<GuildMember>,
    /// The roster is complete: NexusForever always sends it whole.
    pub done: bool,
}

/// The result of a guild operation ([`guild_result`]), or news of the guild, about a character or a rank.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildResult)]
pub struct ServerGuildResult {
    pub guild: Identity,
    pub reference_id: u32,
    pub target_name: String,
    #[field(bits = 8)]
    pub result: u8,
}

/// The character is no longer in the guild.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildRemove)]
pub struct ServerGuildRemove {
    pub guild: Identity,
}

/// A member left the guild.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildMemberRemove)]
pub struct ServerGuildMemberRemove {
    pub guild: Identity,
    pub member: Identity,
    pub member_count: u16,
    pub online_member_count: u16,
}

/// A member joined, changed rank or note, came or left the game.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerGuildMemberChange)]
pub struct ServerGuildMemberChange {
    pub guild: Identity,
    pub member: GuildMember,
    pub member_count: u16,
    pub online_member_count: u16,
}

/// The guild's ranks changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildRankChange)]
pub struct ServerGuildRankChange {
    pub guild: Identity,
    pub ranks: [GuildRank; 10],
}

/// The guild's flags changed ([`guild_flags`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildFlagsUpdate)]
pub struct ServerGuildFlagsUpdate {
    pub guild: Identity,
    pub flags: u32,
}

/// An invite to a guild, by a member of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildInvite)]
pub struct ServerGuildInvite {
    pub inviter_name: String,
    pub guild_name: String,
    /// [`guild_flags`].
    pub flags: u32,
    /// [`guild_type`].
    #[field(bits = 4)]
    pub guild_type: u8,
    pub unused: u64,
}

/// The guild's message of the day changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildMotdUpdate)]
pub struct ServerGuildMotdUpdate {
    pub guild: Identity,
    pub message_of_the_day: String,
}

/// The guild's information text changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGuildInfoMessageUpdate)]
pub struct ServerGuildInfoMessageUpdate {
    pub guild: Identity,
    pub info: String,
}

/// The guild a unit shows under its name (none: an empty name and [`guild_type::NONE`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerUnitGuildNameplateChanged)]
pub struct ServerUnitGuildNameplateChanged {
    pub unit_id: u32,
    pub guild_name: String,
    #[field(bits = 4)]
    pub guild_type: u8,
}

/// The guilds a unit is in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerUnitMemberOfGuildChange)]
pub struct ServerUnitMemberOfGuildChange {
    pub unit_id: u32,
    pub guild_ids: Vec<u64>,
}
