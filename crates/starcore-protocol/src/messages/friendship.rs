//! Friends, rivals, ignored characters and account friends, from NexusForever's `NexusForever.Network.World`
//! (`Message/Model/Friendship`, `Message/Model/Shared`).

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::messages::world::Identity;
use crate::{Field, Message};

/// `FriendshipType` values (4 bits).
pub mod friendship_type {
    pub const FRIEND: u8 = 0;
    pub const IGNORE: u8 = 1;
    pub const RIVAL: u8 = 3;
    pub const FRIEND_AND_RIVAL: u8 = 4;
    pub const ACCOUNT: u8 = 8;
}

/// `FriendshipResponse` values: how an invited character answers.
pub mod friendship_response {
    /// Accept, and befriend the inviter in return.
    pub const MUTUAL: u8 = 0;
    pub const ACCEPT: u8 = 1;
    pub const DECLINE: u8 = 2;
    /// Decline, and ignore the inviter.
    pub const IGNORE: u8 = 3;
}

/// `FriendshipResult` values (6 bits). NexusForever's `Ok` (-1) is never sent: success has no answer.
pub mod friendship_result {
    pub const PLAYER_NOT_FOUND: u8 = 0;
    pub const REALM_NOT_FOUND: u8 = 1;
    pub const REQUEST_DENIED: u8 = 2;
    pub const PLAYER_ALREADY_FRIEND: u8 = 3;
    pub const PLAYER_OFFLINE: u8 = 4;
    pub const FRIENDSHIP_NOT_FOUND: u8 = 5;
    pub const INVALID_TYPE: u8 = 6;
    pub const REQUEST_NOT_FOUND: u8 = 7;
    pub const REQUEST_TIMED_OUT: u8 = 8;
    pub const BUSY: u8 = 9;
    pub const INVALID_NOTE: u8 = 10;
    pub const MAX_FRIENDS: u8 = 11;
    pub const MAX_RIVALS: u8 = 12;
    pub const MAX_IGNORED: u8 = 13;
    pub const UNABLE_TO_PROCESS: u8 = 14;
    pub const PLAYER_NOT_FRIEND: u8 = 15;
    pub const PLAYER_QUEUED_REQUESTS: u8 = 16;
    pub const REQUEST_SENT: u8 = 17;
    pub const PLAYER_ALREADY_RIVAL: u8 = 18;
    pub const PLAYER_ALREADY_NEIGHBOR: u8 = 19;
    pub const PLAYER_ALREADY_IGNORED: u8 = 20;
    pub const PLAYER_ON_IGNORED: u8 = 21;
    pub const PLAYER_NOT_RIVAL: u8 = 22;
    pub const PLAYER_NOT_IGNORED: u8 = 23;
    pub const PLAYER_NOT_NEIGHBOR: u8 = 24;
    pub const PLAYER_NOT_OF_THIS_REALM: u8 = 25;
    pub const FRIENDS_BLOCKED: u8 = 26;
    pub const LOCATIONS_BUSY: u8 = 28;
    pub const CANNOT_INVITE_SELF: u8 = 29;
    pub const THROTTLED_REQUEST: u8 = 30;
    pub const CONTAINS_PROFANITY: u8 = 31;
    pub const INVALID_PUBLIC_NOTE: u8 = 32;
    pub const INVALID_DISPLAY_NAME: u8 = 33;
    pub const INVALID_EMAIL: u8 = 34;
    pub const INVALID_INVITE_NOTE: u8 = 35;
    pub const BLOCKED_FOR_STRANGERS: u8 = 36;
    pub const INVALID_AUTO_RESPONSE: u8 = 37;
    pub const TRIAL_ACCOUNT_DENIED: u8 = 38;
    pub const NAME_UNAVAILABLE: u8 = 39;
    pub const PRIVILEGES_SUSPENDED: u8 = 40;
}

/// `AccountPresenceState` values (3 bits).
pub mod presence {
    pub const AVAILABLE: u8 = 0;
    pub const AWAY: u8 = 1;
    pub const BUSY: u8 = 2;
    pub const INVISIBLE: u8 = 3;
}

/// `ServerFriendshipIgnoreStrangersState.Flags`: the one value the client reads, "ignore invites from strangers".
pub const IGNORE_STRANGERS: u32 = 2;

// ---------------------------------------------------------------- client messages: characters

/// Befriend, ignore or make a rival of a character by name (an empty realm: the inviter's).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAddByName)]
pub struct ClientFriendshipAddByName {
    pub name: String,
    pub realm_name: String,
    /// [`friendship_type`].
    #[field(bits = 4)]
    pub friendship_type: u8,
    pub note: String,
}

/// The same by identity (NexusForever's `ClientFriendshipAddByIdentity`, under the opcode it names
/// `ClientFriendshipAccountAddByIdentity`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountAddByIdentity)]
pub struct ClientFriendshipAddByIdentity {
    pub target: Identity,
    /// [`friendship_type`].
    #[field(bits = 4)]
    pub friendship_type: u8,
    pub note: String,
}

/// The answer to a friend invite.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipInviteResponse)]
pub struct ClientFriendshipInviteResponse {
    pub invite_id: u64,
    /// [`friendship_response`].
    #[field(bits = 3)]
    pub response: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipInviteMarkSeen)]
pub struct ClientFriendshipInviteMarkSeen {
    #[field(count = 16)]
    pub invite_ids: Vec<u64>,
}

/// Remove a friendship of the type (a friend-and-rival keeps the other half).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipRemoveByIdentity)]
pub struct ClientFriendshipRemoveByIdentity {
    pub identity: Identity,
    /// [`friendship_type`].
    #[field(bits = 4)]
    pub friendship_type: u8,
}

/// The same by name (NexusForever reads it but has no handler).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipRemoveByName)]
pub struct ClientFriendshipRemoveByName {
    pub name: String,
    pub realm_name: String,
    /// [`friendship_type`].
    #[field(bits = 4)]
    pub friendship_type: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipSetNoteByIdentity)]
pub struct ClientFriendshipSetNoteByIdentity {
    pub identity: Identity,
    pub note: String,
}

/// The same by name (NexusForever reads it but has no handler).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipSetNoteByName)]
pub struct ClientFriendshipSetNoteByName {
    pub name: String,
    pub realm_name: String,
    pub note: String,
}

/// Where are these friends and account friends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipGetLocations)]
pub struct ClientFriendshipGetLocations {
    #[field(count = 8)]
    pub friends: Vec<Identity>,
    #[field(count = 8)]
    pub account_friend_ids: Vec<u64>,
}

/// Refuse every account friend request (NexusForever reads it but has no handler).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipBlock)]
pub struct ClientFriendshipBlock {
    pub block_friend_requests: bool,
}

/// Ignore invites from strangers (NexusForever reads it but has no handler).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipIgnoreStrangersState)]
pub struct ClientFriendshipIgnoreStrangersState {
    pub ignore_stranger_invites: bool,
}

// ---------------------------------------------------------------- client messages: account friends

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountAddByEmail)]
pub struct ClientFriendshipAccountAddByEmail {
    pub email: String,
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountInviteMarkSeen)]
pub struct ClientFriendshipAccountInviteMarkSeen {
    pub account_friend_invite_id: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountInviteResponse)]
pub struct ClientFriendshipAccountInviteResponse {
    pub account_friend_invite_id: u64,
    pub accept: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountPersonalPresenceChange)]
pub struct ClientFriendshipAccountPersonalPresenceChange {
    /// [`presence`].
    #[field(bits = 3)]
    pub presence: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountRemove)]
pub struct ClientFriendshipAccountRemove {
    pub account_friend_id: u64,
}

/// The private note on an account friend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountSetPrivateData)]
pub struct ClientFriendshipAccountSetPrivateData {
    pub account_friend_id: u64,
    /// Always 2.
    pub unused: u32,
    pub private_note: String,
}

/// The account's nickname, shown to its account friends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountSetPublicDisplayName)]
pub struct ClientFriendshipAccountSetPublicDisplayName {
    pub display_name: String,
}

/// The account's status line, shown to its account friends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountSetPublicNote)]
pub struct ClientFriendshipAccountSetPublicNote {
    pub public_note: String,
}

/// Invite the account of a character friend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientFriendshipAccountUpgradeFromFriend)]
pub struct ClientFriendshipAccountUpgradeFromFriend {
    pub existing_friend: Identity,
    pub note: String,
}

// ---------------------------------------------------------------- server messages: characters

/// A friendship as its owner sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct FriendData {
    pub friendship_id: u64,
    pub identity: Identity,
    pub note: String,
    /// [`friendship_type`].
    #[field(bits = 4)]
    pub friendship_type: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipList)]
pub struct ServerFriendshipList {
    #[field(count = 16)]
    pub friends: Vec<FriendData>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAdd)]
pub struct ServerFriendshipAdd {
    pub friend: FriendData,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipRemove)]
pub struct ServerFriendshipRemove {
    pub friendship_id: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipTypeUpdate)]
pub struct ServerFriendshipTypeUpdate {
    pub friendship_id: u64,
    /// [`friendship_type`].
    #[field(bits = 4)]
    pub friendship_type: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipSetNote)]
pub struct ServerFriendshipSetNote {
    pub friendship_id: u64,
    pub note: String,
}

/// A friend invite a character received.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct FriendInvite {
    pub invite_id: u64,
    /// The inviter.
    pub identity: Identity,
    /// 1: seen.
    #[field(bits = 3)]
    pub seen: u8,
    pub expiry_in_days: f32,
    pub note: String,
    pub name: String,
    #[field(bits = 14)]
    pub class: u16,
    #[field(bits = 3)]
    pub path: u8,
    pub level: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerFriendshipInviteList)]
pub struct ServerFriendshipInviteList {
    #[field(count = 16)]
    pub invites: Vec<FriendInvite>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipInviteRemove)]
pub struct ServerFriendshipInviteRemove {
    pub invite_id: u64,
}

/// The level of a character, to those who have it as a friend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipLevelUpdate)]
pub struct ServerFriendshipLevelUpdate {
    pub identity: Identity,
    pub level: u32,
}

/// When a character was last online (0: it is), to those who have it as a friend.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerFriendshipLastOnlineUpdate)]
pub struct ServerFriendshipLastOnlineUpdate {
    pub identity: Identity,
    pub last_online_in_days: f32,
}

/// Where friends are: the count, then every friendship id, then every zone as 32 bits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipLocationUpdate)]
pub struct ServerFriendshipLocationUpdate {
    pub locations: FriendLocations,
}

/// (friendship id, world zone) pairs, laid out as NexusForever writes them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FriendLocations(pub Vec<(u64, u16)>);

impl Field for FriendLocations {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.0.len() as u64, 8);
        self.0.iter().for_each(|(id, _)| w.write_bits(*id, 64));
        self.0.iter().for_each(|(_, zone)| w.write_bits(u64::from(*zone), 32));
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(8)? as usize;
        let ids = (0..count).map(|_| r.read_bits(64)).collect::<Result<Vec<_>, _>>()?;
        let mut locations = Vec::with_capacity(count);
        for id in ids {
            locations.push((id, r.read_bits(32)? as u16));
        }
        Ok(Self(locations))
    }
}

/// Why a friendship request failed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipResult)]
pub struct ServerFriendshipResult {
    /// NexusForever leaves it empty.
    pub message: String,
    /// [`friendship_result`].
    #[field(bits = 6)]
    pub result: u8,
}

/// Whether the account ignores invites from strangers ([`IGNORE_STRANGERS`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipIgnoreStrangersState)]
pub struct ServerFriendshipIgnoreStrangersState {
    pub flags: u32,
}

// ---------------------------------------------------------------- server messages: account friends

/// The character an account plays (`CharacterData`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct CharacterData {
    pub name: String,
    pub identity: Identity,
    #[field(bits = 14)]
    pub class: u16,
    #[field(bits = 14)]
    pub race: u16,
    pub path: u32,
    pub level: u32,
    #[field(bits = 15)]
    pub world_zone_id: u16,
    #[field(bits = 14)]
    pub faction: u16,
}

/// An account friend.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct AccountFriend {
    pub account_id: u32,
    pub account_friend_id: u64,
    pub public_note: String,
    pub days_since_last_login: f32,
    pub private_note: String,
    pub display_name: String,
    /// [`presence`].
    #[field(bits = 3)]
    pub presence: u8,
    pub characters: Vec<CharacterData>,
}

#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerFriendshipAccountList)]
pub struct ServerFriendshipAccountList {
    pub friends: Vec<AccountFriend>,
}

/// An account friend invite an account received.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct AccountInvite {
    pub account_friend_invite_id: u64,
    /// [`friendship_type`], 2 bits: NexusForever writes `Account` (8), which leaves 0.
    #[field(bits = 2)]
    pub friendship_type: u8,
    pub display_name: String,
    pub note: String,
    pub days_until_expired: f32,
    /// 1: seen.
    pub seen: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerFriendshipAccountInviteList)]
pub struct ServerFriendshipAccountInviteList {
    pub account_id: u32,
    pub invites: Vec<AccountInvite>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountInviteRemove)]
pub struct ServerFriendshipAccountInviteRemove {
    pub account_id: u32,
    pub account_friend_invite_id: u64,
}

/// An account friend's presence and the character it plays (none: offline).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountUpdate)]
pub struct ServerFriendshipAccountUpdate {
    pub account_id: u32,
    /// [`presence`].
    #[field(bits = 3)]
    pub presence: u8,
    pub characters: Vec<CharacterData>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountPresenceUpdate)]
pub struct ServerFriendshipAccountPresenceUpdate {
    pub account_id: u32,
    /// [`presence`].
    #[field(bits = 3)]
    pub presence: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerFriendshipAccountLastOnlineUpdate)]
pub struct ServerFriendshipAccountLastOnlineUpdate {
    pub account_id: u32,
    pub days_since_last_online: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountCharacterLevelUpdate)]
pub struct ServerFriendshipAccountCharacterLevelUpdate {
    pub account_id: u32,
    pub character: Identity,
    pub level: u8,
}

/// The zone of the character an account friend plays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct AccountCharacterZone {
    pub account_friend_id: u64,
    pub character: Identity,
    #[field(bits = 15)]
    pub world_zone_id: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountCharacterZoneChanged)]
pub struct ServerFriendshipAccountCharacterZoneChanged {
    pub zones: Vec<AccountCharacterZone>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountDisplayNameUpdate)]
pub struct ServerFriendshipAccountDisplayNameUpdate {
    pub account_id: u32,
    pub display_name: String,
}

/// The account's own settings, at login.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountPersonalStatus)]
pub struct ServerFriendshipAccountPersonalStatus {
    pub public_status: String,
    pub nickname: String,
    /// [`presence`].
    #[field(bits = 3)]
    pub presence: u8,
    pub block_stranger_requests: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountPrivateNote)]
pub struct ServerFriendshipAccountPrivateNote {
    pub account_id: u32,
    pub private_note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountPublicNote)]
pub struct ServerFriendshipAccountPublicNote {
    pub account_id: u32,
    pub public_note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerFriendshipAccountRemoved)]
pub struct ServerFriendshipAccountRemoved {
    pub account_friend_id: u64,
}
