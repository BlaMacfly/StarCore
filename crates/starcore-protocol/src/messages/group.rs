//! Groups, from NexusForever's `NexusForever.Network.World` (`Message/Model/*Group*`, `Message/Model/Shared/Group*`).
//!
//! Many values NexusForever writes are never set by it (always 0, or the defaults it gives them): they are kept
//! as fields so that StarCore writes the same bits, and named after NexusForever's.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::messages::entity::PackedF32;
use crate::messages::world::Identity;
use crate::{Field, Message};

/// `GroupFlags` (32 bits).
pub mod group_flags {
    /// A group formed in the open world (NexusForever's only kind so far): it disbands when it falls to one member.
    pub const OPEN_WORLD: u32 = 1 << 0;
    pub const RAID: u32 = 1 << 1;
    pub const JOIN_REQUEST_OPEN: u32 = 1 << 4;
    pub const JOIN_REQUEST_CLOSED: u32 = 1 << 5;
    pub const REFERRALS_OPEN: u32 = 1 << 6;
    pub const REFERRALS_CLOSED: u32 = 1 << 7;
}

/// `GroupMemberInfoFlags` (32 bits).
pub mod member_flags {
    pub const CAN_INVITE: u32 = 1 << 1;
    pub const CAN_KICK: u32 = 1 << 2;
    pub const DISCONNECTED: u32 = 1 << 3;
    pub const PENDING: u32 = 1 << 4;
    pub const TANK: u32 = 1 << 5;
    pub const HEALER: u32 = 1 << 6;
    pub const DPS: u32 = 1 << 7;
    pub const MAIN_TANK: u32 = 1 << 8;
    pub const MAIN_ASSIST: u32 = 1 << 9;
    pub const RAID_ASSISTANT: u32 = 1 << 10;
    pub const READY: u32 = 1 << 11;
    pub const ROLE_LOCKED: u32 = 1 << 12;
    pub const CAN_MARK: u32 = 1 << 13;
    pub const HAS_SET_READY: u32 = 1 << 14;
    /// What every member has.
    pub const MEMBER: u32 = CAN_MARK;
    /// What the leader has.
    pub const ADMIN: u32 = CAN_INVITE | CAN_KICK | CAN_MARK;
    /// Who may start a ready check in a raid, besides the leader.
    pub const CAN_READY_CHECK: u32 = RAID_ASSISTANT | MAIN_ASSIST | MAIN_TANK;
    pub const ROLES: u32 = TANK | HEALER | DPS;
}

/// `GroupInviteResult` (5 bits).
pub mod invite_result {
    pub const SENT: u8 = 0;
    pub const DECLINED: u8 = 1;
    pub const ACCEPTED: u8 = 2;
    pub const NO_PERMISSIONS: u8 = 3;
    pub const PLAYER_NOT_FOUND: u8 = 5;
    pub const GROUPED: u8 = 6;
    pub const PENDING: u8 = 7;
    pub const EXPIRED_INVITER: u8 = 8;
    pub const IS_INVITED: u8 = 9;
    pub const EXPIRED_INVITEE: u8 = 10;
    pub const INVITED_YOU: u8 = 11;
    pub const REALM_NOT_FOUND: u8 = 12;
    pub const FULL: u8 = 13;
    pub const ROLE_FULL: u8 = 14;
    pub const NOT_INVITING_SELF: u8 = 15;
    pub const SERVER_CONTROLLED: u8 = 16;
    pub const GROUP_NOT_FOUND: u8 = 17;
    pub const NOT_ACCEPTING_REQUESTS: u8 = 18;
    pub const BUSY: u8 = 19;
    pub const SENT_TO_LEADER: u8 = 20;
    pub const LEADER_OFFLINE: u8 = 21;
    pub const WRONG_FACTION: u8 = 22;
    pub const PRIVILEGE_RESTRICTED: u8 = 23;
    pub const PVP_FLAG_RESTRICTION: u8 = 24;
}

/// `GroupActionResult` (32 bits).
pub mod action_result {
    pub const LEAVE_SUCCESS: u32 = 1;
    pub const LEAVE_FAILED: u32 = 2;
    pub const DISBAND_SUCCESS: u32 = 3;
    pub const DISBAND_FAILED: u32 = 4;
    pub const KICK_SUCCESS: u32 = 5;
    pub const KICK_FAILED: u32 = 6;
    pub const PROMOTE_SUCCESS: u32 = 7;
    pub const PROMOTE_FAILED: u32 = 8;
    pub const FLAGS_SUCCESS: u32 = 9;
    pub const FLAGS_FAILED: u32 = 10;
    pub const MEMBER_FLAGS_SUCCESS: u32 = 11;
    pub const MEMBER_FLAGS_FAILED: u32 = 12;
    pub const NOT_IN_GROUP: u32 = 13;
    pub const CHANGE_SETTINGS_SUCCESS: u32 = 14;
    pub const CHANGE_SETTINGS_FAILED: u32 = 15;
    pub const INVALID_GROUP: u32 = 18;
    pub const READY_CHECK_FAILED: u32 = 20;
    pub const MARKING_NOT_PERMITTED: u32 = 21;
    pub const INVALID_MARK_INDEX: u32 = 22;
    pub const INVALID_MARK_TARGET: u32 = 24;
}

/// `RemoveReason` (4 bits).
pub mod remove_reason {
    pub const KICKED: u8 = 1;
    pub const DISCONNECTED: u8 = 2;
    pub const LEFT: u8 = 3;
    pub const DISBAND: u8 = 4;
    pub const REMOVED_BY_SERVER: u8 = 5;
}

/// `GroupMarker` (32 bits): the eight target markers.
pub mod marker {
    pub const NONE: u32 = 0;
    pub const BOMB: u32 = 1;
    pub const UFO: u32 = 8;
}

/// `LootRule` (3 bits).
pub mod loot_rule {
    pub const FREE_FOR_ALL: u8 = 0;
    pub const ROUND_ROBIN: u8 = 1;
    pub const NEED_BEFORE_GREED: u8 = 2;
    pub const MASTER: u8 = 3;
}

/// `LootThreshold` (4 bits): an item quality.
pub mod loot_threshold {
    pub const GOOD: u8 = 3;
}

/// `HarvestLootRule` (2 bits).
pub mod harvest_rule {
    pub const ROUND_ROBIN: u8 = 0;
    pub const FIRST_TAGGER: u8 = 1;
}

// ---------------------------------------------------------------- shared structures

/// `GroupCharacter.UnknownStruct0`: NexusForever writes five of them, always its defaults (0 and 48).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Field)]
pub struct GroupStat {
    pub unknown6: u16,
    pub unknown7: u8,
}

impl Default for GroupStat {
    fn default() -> Self {
        Self { unknown6: 0, unknown7: 48 }
    }
}

/// `GroupCharacter.UnknownStruct1`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct GroupUnknown {
    #[field(bits = 15)]
    pub unknown30: u16,
    pub unknown31: u16,
}

/// `GroupCharacter`: a member, or someone invited or asking to join, as the client shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct GroupCharacter {
    pub name: String,
    #[field(bits = 14)]
    pub faction: u16,
    #[field(bits = 14)]
    pub race: u16,
    #[field(bits = 14)]
    pub class: u16,
    #[field(bits = 2)]
    pub sex: u8,
    #[field(bits = 7)]
    pub level: u8,
    #[field(bits = 7)]
    pub effective_level: u8,
    #[field(bits = 3)]
    pub path: u8,
    #[field(bits = 17)]
    pub unknown4: u32,
    pub group_member_id: u16,
    pub stats: [GroupStat; 5],
    /// Nobody: NexusForever has no mentoring.
    pub mentoring_target: Identity,
    pub unknown10: u32,
    /// NexusForever's `Unknown11` to `Unknown22`.
    pub unknowns: [u16; 12],
    #[field(bits = 14)]
    pub realm: u16,
    #[field(bits = 15)]
    pub world_zone_id: u16,
    pub map_id: u32,
    pub phase_id: u32,
    pub synced_to_group: bool,
    pub unknown28: u32,
    pub unknown29: u32,
    pub unknown_list: Vec<GroupUnknown>,
}

/// `GroupMember`: a member's identity, flags ([`member_flags`]), character and place in the group (from 1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct GroupMember {
    pub identity: Identity,
    pub flags: u32,
    pub member: GroupCharacter,
    pub group_index: u32,
}

/// `MarkerInfo`: a target marker ([`marker`]) and the unit it is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct MarkerInfo {
    pub marker: u32,
    pub unit_id: u32,
}

/// `Group`: the whole group. The count of members comes before the size and loot rules, the members after them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Group {
    pub group_id: u64,
    /// [`group_flags`].
    pub flags: u32,
    pub max_group_size: u32,
    /// [`loot_rule`], for items under the threshold.
    pub loot_rule: u8,
    /// [`loot_rule`], for items of the threshold and over.
    pub loot_rule_threshold: u8,
    /// [`loot_threshold`].
    pub loot_threshold: u8,
    /// [`harvest_rule`].
    pub loot_rule_harvest: u8,
    pub members: Vec<GroupMember>,
    pub leader: Identity,
    /// NexusForever never sets it: 0.
    pub realm_id: u16,
    pub markers: Vec<MarkerInfo>,
}

impl Field for Group {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.group_id, 64);
        w.write_bits(u64::from(self.flags), 32);
        w.write_bits(self.members.len() as u64, 32);
        w.write_bits(u64::from(self.max_group_size), 32);
        w.write_bits(u64::from(self.loot_rule), 3);
        w.write_bits(u64::from(self.loot_rule_threshold), 3);
        w.write_bits(u64::from(self.loot_threshold), 4);
        w.write_bits(u64::from(self.loot_rule_harvest), 2);
        self.members.iter().for_each(|member| member.write_field(w, None));
        self.leader.write_field(w, None);
        w.write_bits(u64::from(self.realm_id), 14);
        w.write_bits(self.markers.len() as u64, 32);
        self.markers.iter().for_each(|marker| marker.write_field(w, None));
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let group_id = r.read_bits(64)?;
        let flags = r.read_bits(32)? as u32;
        let count = r.read_bits(32)? as usize;
        if count > 40 {
            return Err(ReadError::InvalidValue("group member count"));
        }
        let max_group_size = r.read_bits(32)? as u32;
        let loot_rule = r.read_bits(3)? as u8;
        let loot_rule_threshold = r.read_bits(3)? as u8;
        let loot_threshold = r.read_bits(4)? as u8;
        let loot_rule_harvest = r.read_bits(2)? as u8;
        let members = (0..count).map(|_| GroupMember::read_field(r, None)).collect::<Result<Vec<_>, _>>()?;
        let leader = Identity::read_field(r, None)?;
        let realm_id = r.read_bits(14)? as u16;
        let markers = r.read_bits(32)? as usize;
        if markers > 8 {
            return Err(ReadError::InvalidValue("group marker count"));
        }
        let markers = (0..markers).map(|_| MarkerInfo::read_field(r, None)).collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            group_id,
            flags,
            max_group_size,
            loot_rule,
            loot_rule_threshold,
            loot_threshold,
            loot_rule_harvest,
            members,
            leader,
            realm_id,
            markers,
        })
    }
}

/// Where a member stands, in `ServerGroupPositionUpdate`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GroupPosition {
    pub identity: Identity,
    pub position: [f32; 3],
    pub world_zone_id: u32,
    /// NexusForever always sends 0 (in PvP combat 1, in PvE combat 2).
    pub flags: u32,
}

/// The positions of `ServerGroupPositionUpdate`: their count, then each identity, each position, each zone and
/// each flags in turn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupPositions(pub Vec<GroupPosition>);

impl Field for GroupPositions {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.0.len() as u64, 32);
        self.0.iter().for_each(|p| p.identity.write_field(w, None));
        self.0.iter().for_each(|p| p.position.write_field(w, None));
        self.0.iter().for_each(|p| w.write_bits(u64::from(p.world_zone_id), 32));
        self.0.iter().for_each(|p| w.write_bits(u64::from(p.flags), 32));
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(32)? as usize;
        if count > 40 {
            return Err(ReadError::InvalidValue("group position count"));
        }
        let identities = (0..count).map(|_| Identity::read_field(r, None)).collect::<Result<Vec<_>, _>>()?;
        let positions = (0..count).map(|_| <[f32; 3]>::read_field(r, None)).collect::<Result<Vec<_>, _>>()?;
        let zones = (0..count).map(|_| r.read_bits(32).map(|z| z as u32)).collect::<Result<Vec<_>, _>>()?;
        let flags = (0..count).map(|_| r.read_bits(32).map(|f| f as u32)).collect::<Result<Vec<_>, _>>()?;
        Ok(Self(
            (0..count)
                .map(|i| GroupPosition {
                    identity: identities[i],
                    position: positions[i],
                    world_zone_id: zones[i],
                    flags: flags[i],
                })
                .collect(),
        ))
    }
}

// ---------------------------------------------------------------- client messages

/// Invite a character by name (an empty realm: the inviter's).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupInvite)]
pub struct ClientGroupInvite {
    pub name: String,
    pub realm_name: String,
}

/// The answer to a group invite.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupInviteResponse)]
pub struct ClientGroupInviteResponse {
    pub group_id: u64,
    pub accept: bool,
    pub unk1: u32,
}

/// Ask to join the group of a character, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupRequestJoin)]
pub struct ClientGroupRequestJoin {
    pub name: String,
    pub realm_name: String,
}

/// The leader's answer to a request to join or a referral.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupRequestJoinResponse)]
pub struct ClientGroupRequestJoinResponse {
    pub group_id: u64,
    pub accept: bool,
    pub invitee_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupKick)]
pub struct ClientGroupKick {
    pub group_id: u64,
    pub target: Identity,
}

/// Leave the group, or disband it (the leader).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupLeave)]
pub struct ClientGroupLeave {
    pub group_id: u64,
    pub disband: bool,
}

/// Make another member the leader.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupPromote)]
pub struct ClientGroupPromote {
    pub group_id: u64,
    pub target: Identity,
}

/// The leader changes the group's flags ([`group_flags`]): a raid, join requests and referrals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupFlagsChanged)]
pub struct ClientGroupFlagsChanged {
    pub group_id: u64,
    pub flags: u32,
}

/// Turn a member flag ([`member_flags`]) on or off: a role, ready, an assistant...
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupSetRole)]
pub struct ClientGroupSetRole {
    pub group_id: u64,
    pub target: Identity,
    pub current_flags: u32,
    pub changed_flag: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupLootRulesChange)]
pub struct ClientGroupLootRulesChange {
    pub group_id: u64,
    /// [`loot_rule`].
    #[field(bits = 3)]
    pub under_threshold: u8,
    /// [`loot_rule`].
    #[field(bits = 3)]
    pub threshold_and_over: u8,
    /// [`loot_threshold`].
    #[field(bits = 4)]
    pub threshold: u8,
    /// [`harvest_rule`].
    #[field(bits = 2)]
    pub harvest: u8,
}

/// Put a target marker ([`marker`]) on a unit, or take it off (unit 0).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupMarkUnit)]
pub struct ClientGroupMark {
    pub marker: u32,
    pub unit_id: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientGroupSendReadyCheck)]
pub struct ClientGroupSendReadyCheck {
    pub group_id: u64,
    pub message: String,
}

// ---------------------------------------------------------------- server messages

/// What came of an invite ([`invite_result`]), to the inviter or the invited. NexusForever leaves the group 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupInviteResult)]
pub struct ServerGroupInviteResult {
    pub group_id: u64,
    pub name: String,
    #[field(bits = 5)]
    pub result: u8,
}

/// An invite to a group, with its members; the leader's and inviter's places counted from 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupInviteReceived)]
pub struct ServerGroupInviteReceived {
    pub group_id: u64,
    pub leader_index: u32,
    pub inviter_index: u32,
    pub members: Vec<GroupCharacter>,
}

/// Joining a group, or finding it again at login.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupJoin)]
pub struct ServerGroupJoin {
    pub target: Identity,
    pub group: Group,
}

/// Leaving a group, to the one who leaves it ([`remove_reason`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupLeave)]
pub struct ServerGroupLeave {
    pub group_id: u64,
    #[field(bits = 4)]
    pub reason: u8,
}

/// A new member, to the others.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupMemberAdd)]
pub struct ServerGroupMemberAdd {
    pub group_id: u64,
    pub unknown0: u32,
    pub added: GroupMember,
}

/// A member leaves ([`remove_reason`]), to every member.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupRemove)]
pub struct ServerGroupRemove {
    pub group_id: u64,
    pub unk0: u32,
    pub target: Identity,
    #[field(bits = 4)]
    pub reason: u8,
}

/// A new leader.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupPromote)]
pub struct ServerGroupPromote {
    pub group_id: u64,
    pub leader_index: u32,
    pub new_leader: Identity,
}

/// A member's flags ([`member_flags`]), all of them. NexusForever leaves the member's index 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupMemberFlagsChanged)]
pub struct ServerGroupMemberFlagsChanged {
    pub group_id: u64,
    pub member_index: u32,
    pub target: Identity,
    pub flags: u32,
    pub from_promotion: bool,
}

/// The group's flags ([`group_flags`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupFlagsChanged)]
pub struct ServerGroupFlagsChanged {
    pub group_id: u64,
    pub unk0: u32,
    pub flags: u32,
}

/// The group became a raid.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupMaxSizeChange)]
pub struct ServerGroupMaxSizeChange {
    pub group_id: u64,
    pub flags: u32,
    pub max_size: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupLootRulesChange)]
pub struct ServerGroupLootRulesChange {
    pub group_id: u64,
    pub unknown_dword: u32,
    #[field(bits = 3)]
    pub under_threshold: u8,
    #[field(bits = 3)]
    pub threshold_and_over: u8,
    #[field(bits = 4)]
    pub threshold: u8,
    #[field(bits = 2)]
    pub harvest: u8,
}

/// What came of a group action ([`action_result`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupActionResult)]
pub struct ServerGroupActionResult {
    pub group_id: u64,
    pub target: Identity,
    pub result: u32,
}

/// Someone asks to join the group: to its leader.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupRequestJoinResponse)]
pub struct ServerGroupRequestJoinResponse {
    pub group_id: u64,
    pub member: GroupMember,
}

/// What came of a request to join or a referral ([`invite_result`]). NexusForever leaves the group 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupRequestJoinResult)]
pub struct ServerGroupRequestJoinResult {
    pub group_id: u64,
    pub name: String,
    #[field(bits = 5)]
    pub result: u8,
    /// A request to join, rather than a referral.
    pub is_join: bool,
}

/// A member who may not invite proposes someone: to the leader.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupReferral)]
pub struct ServerGroupReferral {
    pub group_id: u64,
    pub invitee: Identity,
    pub invitee_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupSendReadyCheck)]
pub struct ServerGroupSendReadyCheck {
    pub group_id: u64,
    pub invoker: Identity,
    pub message: String,
}

/// A target marker ([`marker`]) on a unit, or off (unit 0).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupMarkUnit)]
pub struct ServerGroupMarkUnit {
    pub group_id: u64,
    pub marker: u32,
    pub unit_id: u32,
}

/// A member's level and vitals, to the others.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerGroupMemberStatUpdate)]
pub struct ServerGroupMemberStatUpdate {
    pub group_id: u64,
    pub target: Identity,
    #[field(bits = 7)]
    pub level: u8,
    #[field(bits = 7)]
    pub effective_level: u8,
    #[field(bits = 17)]
    pub unk1: u32,
    pub group_member_id: u16,
    pub stats: [GroupStat; 5],
    pub health: PackedF32,
    pub health_max: PackedF32,
    pub shield: PackedF32,
    pub shield_max: PackedF32,
    pub interrupt_armor: PackedF32,
    pub interrupt_armor_max: PackedF32,
    pub absorption: PackedF32,
    pub absorption_max: PackedF32,
    /// Focus.
    pub mana: PackedF32,
    pub mana_max: PackedF32,
    pub healing_absorb: PackedF32,
    pub healing_absorb_max: PackedF32,
    pub phase_flags1: u32,
    pub phase_flags2: u32,
    #[field(bits = 3)]
    pub path: u8,
}

/// Where members of a world stand, to every member.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerGroupPositionUpdate)]
pub struct ServerGroupPositionUpdate {
    pub group_id: u64,
    #[field(bits = 15)]
    pub world_id: u32,
    pub updates: GroupPositions,
}

/// A member's realm, zone and world.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerGroupUpdatePlayerRealm)]
pub struct ServerGroupUpdatePlayerRealm {
    pub group_id: u64,
    pub target: Identity,
    #[field(bits = 14)]
    pub realm_id: u16,
    #[field(bits = 15)]
    pub zone_id: u16,
    pub map_id: u32,
    pub phase_id: u32,
    pub synced_to_group: bool,
}

/// A player's group, to those who see it (0: none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityGroupAssociation)]
pub struct ServerEntityGroupAssociation {
    pub unit_id: u32,
    pub group_id: u64,
}
