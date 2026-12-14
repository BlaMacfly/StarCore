//! Groups: NexusForever's group server (`NexusForever.Server.GroupServer`) and the world server's handlers around it,
//! in one place.
//!
//! Groups live in memory, loaded at startup from the group database (`nexus_forever_group`) and written back behind the
//! world, in order, like the friendships ([`crate::friends`]). Without a group database, groups last until the server
//! stops. Invites and requests to join last 30 seconds and stay in memory, as do the members' last vitals.
//!
//! Every message goes through the outboxes of the characters in the game, the one acting included. What changes
//! elsewhere (a character's entity naming its group, the group's chat channel, the vitals of a character in the game)
//! goes through [`GroupHooks`].
//!
//! Deliberate differences from NexusForever:
//! - only characters in the game can be invited or asked to join (NexusForever finds any character of the realm);
//! - a character whose account ignores strangers' invites, invited by a stranger (neither a friend nor of an account
//!   friend), declines at once (NexusForever ignores the setting);
//! - a character may not ask to join a group of the other faction (NexusForever only checks invites);
//! - a group of one whose last invite or request ends without a new member is disbanded, and so are those the server
//!   starts with (NexusForever keeps them);
//! - the leader disbanding the group is told it did (NexusForever never sends that result);
//! - a raid assistant may change the flags of the other members (NexusForever checks the flag on the member changed,
//!   so that anyone may change a raid assistant's);
//! - the client may not take the open world flag off a group (NexusForever takes the flags as sent);
//! - every member is marked disconnected when the server starts;
//! - groups of matches (instances) are left in the database, untouched;
//! - the members of a group that see a creature die share the rewards of those who fought it ([`crate::combat`]).

use crate::player::packet;
use crate::players::{Mail, MemberSnapshot, Outbox, shared};
use crate::social::GroupChannel;
use starcore_database::{
    GroupCharacter, GroupCharacterRow, GroupMemberRow, GroupRows, GroupSettings, GroupStore, GroupWrite,
};
use starcore_protocol::messages::entity::PackedF32;
use starcore_protocol::messages::group::{
    ClientGroupLootRulesChange, ClientGroupSetRole, Group as NetGroup, GroupCharacter as NetCharacter, GroupMember,
    GroupPosition, GroupPositions, MarkerInfo, ServerGroupActionResult, ServerGroupFlagsChanged,
    ServerGroupInviteReceived, ServerGroupInviteResult, ServerGroupJoin, ServerGroupLeave, ServerGroupLootRulesChange,
    ServerGroupMarkUnit, ServerGroupMaxSizeChange, ServerGroupMemberAdd, ServerGroupMemberFlagsChanged,
    ServerGroupMemberStatUpdate, ServerGroupPositionUpdate, ServerGroupPromote, ServerGroupReferral, ServerGroupRemove,
    ServerGroupRequestJoinResponse, ServerGroupRequestJoinResult, ServerGroupSendReadyCheck,
    ServerGroupUpdatePlayerRealm, action_result, group_flags, harvest_rule, invite_result, loot_rule, loot_threshold,
    marker, member_flags, remove_reason,
};
use starcore_protocol::messages::world::Identity;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// `Group.GetMaxGroupSize`.
const MAX_OPEN_WORLD: u32 = 5;
const MAX_RAID: u32 = 20;
/// Invites and requests to join last 30 seconds (`InviteMemberAsync`, `RequestMemberAsync`).
const ANSWER_TIME: Duration = Duration::from_secs(30);
/// NexusForever's group server sends the members' changed vitals every 2 seconds, their positions every 5.
const STATS_INTERVAL: Duration = Duration::from_secs(2);
const POSITIONS_INTERVAL: Duration = Duration::from_secs(5);

/// `Stat` and `Property` values the group database keeps for a character.
const STAT_HEALTH: u8 = 0;
const STAT_FOCUS: u8 = 1;
const STAT_LEVEL: u8 = 10;
const STAT_SHIELD: u8 = 20;
const STAT_INTERRUPT_ARMOUR: u8 = 21;
const PROPERTY_BASE_FOCUS_POOL: u8 = 5;
const PROPERTY_BASE_HEALTH: u8 = 7;
const PROPERTY_SHIELD_CAPACITY_MAX: u8 = 41;
const PROPERTY_INTERRUPT_ARMOR_THRESHOLD: u8 = 44;

/// What changes elsewhere because of the groups.
pub trait GroupHooks {
    /// A character's group (0: none): its entity names it, and those who see it are told.
    fn associate(&self, character_id: u64, group_id: u64);
    /// A character joins its group's chat channel.
    fn join_channel(&self, group_id: u64, open_world: bool, character_id: u64);
    /// A character leaves its group's chat channel.
    fn leave_channel(&self, group_id: u64, open_world: bool, character_id: u64);
    /// A group's chat channel is disbanded.
    fn disband_channel(&self, group_id: u64, open_world: bool);
    /// Where a character in the game is and how it fares.
    fn snapshot(&self, character_id: u64) -> Option<MemberSnapshot>;
    /// Whether a character ignores the invites of another.
    fn refuses_invites_from(&self, invitee: u64, inviter: u64) -> bool;
}

/// A character entering the game, as the groups know it.
#[derive(Debug)]
pub struct Login {
    pub character_id: u64,
    pub name: String,
    pub sex: u8,
    pub race: u8,
    pub class: u8,
    pub path: u8,
    pub faction: u16,
    pub world_zone_id: u16,
    pub outbox: Outbox,
}

/// What the writer task receives.
#[derive(Debug)]
enum Op {
    Write(GroupWrite),
    Flush(oneshot::Sender<()>),
}

#[derive(Debug, Clone, Copy)]
struct Member {
    character_id: u64,
    /// From 1.
    index: u32,
    /// [`member_flags`].
    flags: u32,
}

#[derive(Debug, Clone)]
struct Group {
    settings: GroupSettings,
    leader: u64,
    /// In the order they joined.
    members: Vec<Member>,
    /// Unit by [`marker`].
    markers: BTreeMap<u32, u32>,
}

impl Group {
    fn open_world(&self) -> bool {
        self.settings.flags & group_flags::OPEN_WORLD != 0
    }

    fn is_raid(&self) -> bool {
        self.settings.flags & group_flags::RAID != 0
    }

    /// `Group.GetMaxGroupSize`.
    fn max_size(&self) -> u32 {
        if self.is_raid() { MAX_RAID } else { MAX_OPEN_WORLD }
    }

    fn is_full(&self) -> bool {
        self.members.len() as u32 >= self.max_size()
    }

    fn member(&self, character_id: u64) -> Option<&Member> {
        self.members.iter().find(|m| m.character_id == character_id)
    }

    fn member_mut(&mut self, character_id: u64) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.character_id == character_id)
    }

    fn character_ids(&self) -> Vec<u64> {
        self.members.iter().map(|m| m.character_id).collect()
    }
}

/// An invite to join a group, from one of its members.
#[derive(Debug, Clone, Copy)]
struct Invite {
    group_id: u64,
    inviter: u64,
    invitee: u64,
    expires: Instant,
}

/// `GroupRequestType`: a character asking to join (`Request`), or a member who may not invite asking the leader to
/// (`Referral`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Request,
    Referral,
}

/// A group has one request at a time (`Group.Request`).
#[derive(Debug, Clone, Copy)]
struct Request {
    group_id: u64,
    kind: Kind,
    requester: u64,
    /// The character who would join.
    requestee: u64,
    expires: Instant,
}

#[derive(Debug)]
struct Online {
    outbox: Outbox,
    /// The vitals the other members last got.
    sent: Option<MemberSnapshot>,
    /// The position they last got.
    position: Option<[f32; 3]>,
}

#[derive(Debug)]
struct State {
    realm_id: u16,
    realm_name: String,
    characters: HashMap<u64, GroupCharacterRow>,
    online: HashMap<u64, Online>,
    groups: BTreeMap<u64, Group>,
    invites: Vec<Invite>,
    requests: Vec<Request>,
    last_group_id: u64,
    next_stats: Option<Instant>,
    next_positions: Option<Instant>,
    writes: Option<mpsc::UnboundedSender<Op>>,
}

fn stat(row: &GroupCharacterRow, id: u8) -> f32 {
    row.stats.iter().find(|&&(stat, _)| stat == id).map_or(0.0, |&(_, value)| value)
}

fn property(row: &GroupCharacterRow, id: u8) -> f32 {
    row.properties.iter().find(|&&(property, _)| property == id).map_or(0.0, |&(_, value)| value)
}

/// The vitals the other members see change: level, health, shield and focus, with their maximums.
fn vitals(snapshot: &MemberSnapshot) -> [f32; 7] {
    [
        snapshot.level,
        snapshot.health,
        snapshot.health_max,
        snapshot.shield,
        snapshot.shield_max,
        snapshot.focus,
        snapshot.focus_max,
    ]
}

impl State {
    fn write(&self, write: GroupWrite) {
        if let Some(writes) = &self.writes {
            drop(writes.send(Op::Write(write)));
        }
    }

    fn key(&self, character_id: u64) -> GroupCharacter {
        GroupCharacter { character_id, realm_id: self.realm_id }
    }

    fn identity(&self, character_id: u64) -> Identity {
        Identity { realm_id: self.realm_id, id: character_id }
    }

    fn send(&self, character_id: u64, message: &[u8]) {
        if let Some(online) = self.online.get(&character_id) {
            drop(online.outbox.send(Mail::Packet(shared(message.to_vec()))));
        }
    }

    /// Sends a message to the members of a group in the game, but `except`.
    fn to_members(&self, group_id: u64, message: &[u8], except: Option<u64>) {
        let Some(group) = self.groups.get(&group_id) else { return };
        for member in group.members.iter().filter(|m| Some(m.character_id) != except) {
            self.send(member.character_id, message);
        }
    }

    fn name(&self, character_id: u64) -> String {
        self.characters.get(&character_id).map(|c| c.name.clone()).unwrap_or_default()
    }

    /// The character in the game with this name, any case, of this realm (an empty realm name: of this realm).
    fn online_named(&self, name: &str, realm_name: &str) -> Option<u64> {
        if !realm_name.is_empty() && realm_name.to_lowercase() != self.realm_name.to_lowercase() {
            return None;
        }
        let wanted = name.to_lowercase();
        let named = |id: &&u64| self.characters.get(id).is_some_and(|c| c.name.to_lowercase() == wanted);
        self.online.keys().find(named).copied()
    }

    /// The group a character is in (`Character.GetPrimaryGroup`).
    fn group_of(&self, character_id: u64) -> Option<u64> {
        self.groups.iter().find(|(_, g)| g.member(character_id).is_some()).map(|(&id, _)| id)
    }

    /// Keeps what a character in the game shows in its row.
    fn refresh(&mut self, character_id: u64, snapshot: &MemberSnapshot) {
        let Some(row) = self.characters.get_mut(&character_id) else { return };
        row.map_id = u32::from(snapshot.world_id);
        row.position = snapshot.position;
        row.stats = vec![
            (STAT_HEALTH, snapshot.health),
            (STAT_FOCUS, snapshot.focus),
            (STAT_LEVEL, snapshot.level),
            (STAT_SHIELD, snapshot.shield),
            (STAT_INTERRUPT_ARMOUR, snapshot.interrupt_armour),
        ];
        row.properties = vec![
            (PROPERTY_BASE_FOCUS_POOL, snapshot.focus_max),
            (PROPERTY_BASE_HEALTH, snapshot.health_max),
            (PROPERTY_SHIELD_CAPACITY_MAX, snapshot.shield_max),
            (PROPERTY_INTERRUPT_ARMOR_THRESHOLD, snapshot.interrupt_armour_max),
        ];
    }

    /// `Character.ToNetworkGroupCharacter`.
    fn net_character(&self, character_id: u64) -> NetCharacter {
        let Some(row) = self.characters.get(&character_id) else { return NetCharacter::default() };
        NetCharacter {
            name: row.name.clone(),
            faction: u16::try_from(row.faction).unwrap_or_default(),
            race: row.race.into(),
            class: row.class.into(),
            sex: row.sex,
            level: stat(row, STAT_LEVEL) as u8,
            // `Stat.MentorLevel`: StarCore has no mentoring.
            effective_level: 0,
            path: row.path,
            realm: row.current_realm,
            world_zone_id: row.world_zone_id,
            map_id: row.map_id,
            phase_id: 1,
            synced_to_group: true,
            ..Default::default()
        }
    }

    fn net_member(&self, member: &Member) -> GroupMember {
        GroupMember {
            identity: self.identity(member.character_id),
            flags: member.flags,
            member: self.net_character(member.character_id),
            group_index: member.index,
        }
    }

    /// `Group.ToNetworkGroup`: NexusForever leaves the realm 0.
    fn net_group(&self, group: &Group) -> NetGroup {
        let settings = &group.settings;
        NetGroup {
            group_id: settings.group_id,
            flags: settings.flags,
            max_group_size: group.max_size(),
            loot_rule: settings.loot_rule,
            loot_rule_threshold: settings.loot_rule_threshold,
            loot_threshold: settings.loot_threshold,
            loot_rule_harvest: settings.loot_rule_harvest,
            members: group.members.iter().map(|m| self.net_member(m)).collect(),
            leader: self.identity(group.leader),
            realm_id: 0,
            markers: group.markers.iter().map(|(&marker, &unit_id)| MarkerInfo { marker, unit_id }).collect(),
        }
    }

    /// `GroupMember.ToNetworkGroupMemberStatUpdate`: the interrupt armour is not sent.
    fn stat_update(&self, group_id: u64, character_id: u64) -> Vec<u8> {
        let row = self.characters.get(&character_id).cloned().unwrap_or_default();
        let value = |v: f32| PackedF32(v);
        packet(&ServerGroupMemberStatUpdate {
            group_id,
            target: self.identity(character_id),
            level: stat(&row, STAT_LEVEL) as u8,
            effective_level: 0,
            health: value(stat(&row, STAT_HEALTH)),
            health_max: value(property(&row, PROPERTY_BASE_HEALTH)),
            shield: value(stat(&row, STAT_SHIELD)),
            shield_max: value(property(&row, PROPERTY_SHIELD_CAPACITY_MAX)),
            mana: value(stat(&row, STAT_FOCUS)),
            mana_max: value(property(&row, PROPERTY_BASE_FOCUS_POOL)),
            phase_flags1: 1,
            phase_flags2: 1,
            path: row.path,
            ..Default::default()
        })
    }

    fn realm_update(&self, group_id: u64, character_id: u64) -> Vec<u8> {
        let row = self.characters.get(&character_id).cloned().unwrap_or_default();
        packet(&ServerGroupUpdatePlayerRealm {
            group_id,
            target: self.identity(character_id),
            realm_id: row.current_realm,
            zone_id: row.world_zone_id,
            map_id: row.map_id,
            phase_id: 1,
            synced_to_group: true,
        })
    }

    /// `GroupMemberFlagsUpdatedHandler`: every member is told (NexusForever leaves the index 0).
    fn flags_changed(&self, group_id: u64, character_id: u64, flags: u32, from_promotion: bool) {
        let message = packet(&ServerGroupMemberFlagsChanged {
            group_id,
            member_index: 0,
            target: self.identity(character_id),
            flags,
            from_promotion,
        });
        self.to_members(group_id, &message, None);
    }

    /// Sets a member's flags, written and told to every member.
    fn set_flags(&mut self, group_id: u64, character_id: u64, flags: u32, from_promotion: bool) {
        let Some(member) = self.groups.get_mut(&group_id).and_then(|g| g.member_mut(character_id)) else { return };
        member.flags = flags;
        let character = self.key(character_id);
        self.write(GroupWrite::SetMemberFlags { group_id, character, flags });
        self.flags_changed(group_id, character_id, flags, from_promotion);
    }

    fn action_result(&self, recipient: u64, group_id: u64, target: u64, result: u32) {
        let target = self.identity(target);
        self.send(recipient, &packet(&ServerGroupActionResult { group_id, target, result }));
    }

    fn invite_result(&self, recipient: u64, name: String, result: u8) {
        self.send(recipient, &packet(&ServerGroupInviteResult { group_id: 0, name, result }));
    }

    fn request_result(&self, recipient: u64, name: String, result: u8, kind: Kind) {
        let message = ServerGroupRequestJoinResult { group_id: 0, name, result, is_join: kind == Kind::Request };
        self.send(recipient, &packet(&message));
    }

    /// `GroupManager.CreateGroup(OpenWorld)` with its leader as first member.
    fn create_group(&mut self, leader: u64, hooks: &dyn GroupHooks) -> u64 {
        self.last_group_id += 1;
        let group_id = self.last_group_id;
        let settings = GroupSettings {
            group_id,
            flags: group_flags::OPEN_WORLD,
            loot_rule: loot_rule::NEED_BEFORE_GREED,
            loot_rule_threshold: loot_rule::NEED_BEFORE_GREED,
            loot_threshold: loot_threshold::GOOD,
            loot_rule_harvest: harvest_rule::FIRST_TAGGER,
        };
        self.write(GroupWrite::AddGroup(settings));
        self.groups.insert(group_id, Group { settings, leader, members: Vec::new(), markers: BTreeMap::new() });
        self.add_member(group_id, leader, hooks);
        self.write(GroupWrite::SetLeader { group_id, leader: self.key(leader) });
        group_id
    }

    /// `Group.AddMemberAsync`: the lowest free index; the new member gets the group and the others' vitals, then its
    /// entity names the group, then the others get the new member and its vitals; it joins the group's channel.
    fn add_member(&mut self, group_id: u64, character_id: u64, hooks: &dyn GroupHooks) {
        let Some(group) = self.groups.get_mut(&group_id) else { return };
        let index = (1..).find(|i| group.members.iter().all(|m| m.index != *i)).unwrap_or(1);
        let flags = if group.leader == character_id { member_flags::ADMIN } else { member_flags::MEMBER };
        let member = Member { character_id, index, flags };
        group.members.push(member);
        let open_world = group.open_world();
        let row = GroupMemberRow { character: self.key(character_id), index, flags };
        self.write(GroupWrite::AddMember { group_id, member: row });
        self.invites.retain(|i| i.invitee != character_id);
        self.requests.retain(|r| r.requestee != character_id);

        let group = &self.groups[&group_id];
        let join = packet(&ServerGroupJoin { target: self.identity(character_id), group: self.net_group(group) });
        self.send(character_id, &join);
        for other in group.members.iter().filter(|m| m.character_id != character_id) {
            self.send(character_id, &self.stat_update(group_id, other.character_id));
        }
        hooks.associate(character_id, group_id);
        let added = packet(&ServerGroupMemberAdd { group_id, unknown0: 0, added: self.net_member(&member) });
        self.to_members(group_id, &added, Some(character_id));
        self.to_members(group_id, &self.stat_update(group_id, character_id), Some(character_id));
        hooks.join_channel(group_id, open_world, character_id);
    }

    /// `Group.RemoveMemberAsync`: an open world group of two is disbanded; a leaving leader hands over to the next
    /// member first. The member is told it left and its entity names no group, then every member, itself included,
    /// that it is gone; it leaves the group's channel.
    fn remove_member(&mut self, group_id: u64, character_id: u64, reason: u8, hooks: &dyn GroupHooks) {
        let Some(group) = self.groups.get(&group_id) else { return };
        if group.open_world() && group.members.len() <= 2 {
            self.disband(group_id, hooks);
            return;
        }
        let open_world = group.open_world();
        if group.leader == character_id
            && let Some(heir) = group.members.iter().find(|m| m.character_id != character_id)
        {
            let heir = heir.character_id;
            self.promote(group_id, heir);
        }
        self.send(character_id, &packet(&ServerGroupLeave { group_id, reason }));
        hooks.associate(character_id, 0);
        let removed = ServerGroupRemove { group_id, unk0: 0, target: self.identity(character_id), reason };
        self.to_members(group_id, &packet(&removed), None);
        if let Some(group) = self.groups.get_mut(&group_id) {
            group.members.retain(|m| m.character_id != character_id);
        }
        self.write(GroupWrite::RemoveMember { group_id, character: self.key(character_id) });
        hooks.leave_channel(group_id, open_world, character_id);
    }

    /// `Group.DisbandAsync`: every member is told and its entity names no group; the channel goes too.
    fn disband(&mut self, group_id: u64, hooks: &dyn GroupHooks) {
        let Some(group) = self.groups.get(&group_id) else { return };
        let message = packet(&ServerGroupLeave { group_id, reason: remove_reason::DISBAND });
        let (members, open_world) = (group.character_ids(), group.open_world());
        for &member in &members {
            self.send(member, &message);
            hooks.associate(member, 0);
        }
        self.groups.remove(&group_id);
        self.invites.retain(|i| i.group_id != group_id);
        self.requests.retain(|r| r.group_id != group_id);
        self.write(GroupWrite::RemoveGroup { group_id });
        hooks.disband_channel(group_id, open_world);
    }

    /// StarCore: a group of one with nobody left to answer is disbanded.
    fn disband_if_alone(&mut self, group_id: u64, hooks: &dyn GroupHooks) {
        let alone = self.groups.get(&group_id).is_some_and(|g| g.members.len() <= 1);
        let waiting =
            self.invites.iter().any(|i| i.group_id == group_id) || self.requests.iter().any(|r| r.group_id == group_id);
        if alone && !waiting {
            self.disband(group_id, hooks);
        }
    }

    /// `Group.PromoteMemberAsync`: the old leader loses the admin flags (all of them: NexusForever's leader can no
    /// longer mark), the new one gets them, then every member is told who leads.
    fn promote(&mut self, group_id: u64, new_leader: u64) {
        let Some(group) = self.groups.get(&group_id) else { return };
        let (old, Some(new)) = (group.member(group.leader).copied(), group.member(new_leader).copied()) else { return };
        if let Some(old) = old {
            self.set_flags(group_id, old.character_id, old.flags & !member_flags::ADMIN, true);
        }
        self.set_flags(group_id, new_leader, new.flags | member_flags::ADMIN, true);
        if let Some(group) = self.groups.get_mut(&group_id) {
            group.leader = new_leader;
        }
        self.write(GroupWrite::SetLeader { group_id, leader: self.key(new_leader) });
        let message = ServerGroupPromote { group_id, leader_index: new.index, new_leader: self.identity(new_leader) };
        self.to_members(group_id, &packet(&message), None);
    }

    /// `InviteMemberAsync`, or `ReferMemberAsync` for a member who may not invite.
    fn invite_member(&mut self, group_id: u64, inviter: u64, invitee: u64, now: Instant) -> u8 {
        let Some(group) = self.groups.get(&group_id) else { return invite_result::GROUP_NOT_FOUND };
        let Some(member) = group.member(inviter) else { return invite_result::GROUP_NOT_FOUND };
        if group.leader != inviter && member.flags & member_flags::CAN_INVITE == 0 {
            // `GroupPlayerInviteHandler`: a member who may not invite asks the leader.
            if group.settings.flags & group_flags::REFERRALS_CLOSED != 0 {
                return invite_result::NOT_ACCEPTING_REQUESTS;
            }
            return self.request_member(group_id, inviter, invitee, Kind::Referral, now);
        }
        if group.member(invitee).is_some() {
            return invite_result::GROUPED;
        }
        if self.invites.iter().any(|i| i.group_id == group_id && i.invitee == invitee) {
            return invite_result::PENDING;
        }
        if group.is_full() {
            return invite_result::FULL;
        }
        self.invites.push(Invite { group_id, inviter, invitee, expires: now + ANSWER_TIME });
        let index = |id: u64| group.member(id).map_or(0, |m| m.index.saturating_sub(1));
        let message = ServerGroupInviteReceived {
            group_id,
            leader_index: index(group.leader),
            inviter_index: index(inviter),
            members: group.members.iter().map(|m| self.net_character(m.character_id)).collect(),
        };
        self.send(invitee, &packet(&message));
        invite_result::SENT
    }

    /// `Group.RequestMemberAsync`: one request at a time, to the leader in the game.
    fn request_member(&mut self, group_id: u64, requester: u64, requestee: u64, kind: Kind, now: Instant) -> u8 {
        let Some(group) = self.groups.get(&group_id) else { return invite_result::GROUP_NOT_FOUND };
        if group.member(requestee).is_some() {
            return invite_result::GROUPED;
        }
        if let Some(request) = self.requests.iter().find(|r| r.group_id == group_id) {
            return if request.requester == requestee { invite_result::INVITED_YOU } else { invite_result::BUSY };
        }
        if group.is_full() {
            return invite_result::FULL;
        }
        let leader = group.member(group.leader);
        if leader.is_none_or(|l| l.flags & member_flags::DISCONNECTED != 0) {
            return invite_result::LEADER_OFFLINE;
        }
        let leader = group.leader;
        self.requests.push(Request { group_id, kind, requester, requestee, expires: now + ANSWER_TIME });
        let message = match kind {
            Kind::Request => packet(&ServerGroupRequestJoinResponse {
                group_id,
                member: GroupMember {
                    identity: self.identity(requestee),
                    member: self.net_character(requestee),
                    ..Default::default()
                },
            }),
            Kind::Referral => packet(&ServerGroupReferral {
                group_id,
                invitee: self.identity(requestee),
                invitee_name: self.name(requestee),
            }),
        };
        self.send(leader, &message);
        match kind {
            Kind::Request => invite_result::SENT,
            Kind::Referral => invite_result::SENT_TO_LEADER,
        }
    }

    /// The checks of `GroupPlayerInviteHandler` before the invite: whom it is for, or the result.
    fn invitee(&self, inviter: u64, name: &str, realm: &str, hooks: &dyn GroupHooks) -> Result<u64, (String, u8)> {
        let invitee = self.online_named(name, realm).ok_or((name.to_string(), invite_result::PLAYER_NOT_FOUND))?;
        let refuse = |result| Err((self.name(invitee), result));
        if self.group_of(invitee).is_some() {
            return refuse(invite_result::GROUPED);
        }
        if self.invites.iter().any(|i| i.invitee == invitee) {
            return refuse(invite_result::PENDING);
        }
        let faction = |id| self.characters.get(&id).map(|c| c.faction);
        if faction(invitee) != faction(inviter) {
            return refuse(invite_result::WRONG_FACTION);
        }
        if invitee == inviter {
            return refuse(invite_result::NOT_INVITING_SELF);
        }
        if hooks.refuses_invites_from(invitee, inviter) {
            return refuse(invite_result::DECLINED);
        }
        Ok(invitee)
    }

    /// `GroupPlayerInviteHandler`: a character without a group makes one. The inviter is told what came of it.
    fn invite(&mut self, inviter: u64, name: &str, realm: &str, hooks: &dyn GroupHooks, now: Instant) {
        let (name, result) = match self.invitee(inviter, name, realm, hooks) {
            Err(refused) => refused,
            Ok(invitee) => {
                let group_id = match self.group_of(inviter) {
                    Some(group_id) => group_id,
                    None => self.create_group(inviter, hooks),
                };
                let result = self.invite_member(group_id, inviter, invitee, now);
                self.disband_if_alone(group_id, hooks);
                (self.name(invitee), result)
            }
        };
        self.invite_result(inviter, name, result);
    }
}

/// The groups of the realm.
#[derive(Debug)]
pub struct Groups {
    state: Mutex<State>,
}

impl Groups {
    /// Nothing yet: without a group database, groups last until the server stops.
    pub fn new(realm_id: u16, realm_name: String) -> Self {
        let state = State {
            realm_id,
            realm_name,
            characters: HashMap::new(),
            online: HashMap::new(),
            groups: BTreeMap::new(),
            invites: Vec::new(),
            requests: Vec::new(),
            last_group_id: 0,
            next_stats: None,
            next_positions: None,
            writes: None,
        };
        Self { state: Mutex::new(state) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Takes what the group database holds, then writes the changes there in order. Every member is marked
    /// disconnected, and groups of one are disbanded. Returns the numbers of groups and members, and the task writing
    /// the changes, which ends once [`Groups::close`] is called and every change is written. Groups of matches and
    /// characters of other realms stay in the database, untouched.
    pub fn attach<S: GroupStore>(
        &self,
        rows: GroupRows,
        store: S,
    ) -> ((usize, usize), impl Future<Output = ()> + Send + 'static) {
        let (writes, ops) = mpsc::unbounded_channel();
        let mut state = self.state();
        let realm = state.realm_id;
        state.writes = Some(writes);
        state.last_group_id = rows.groups.iter().map(|g| g.settings.group_id).max().unwrap_or(0);
        let here = rows.characters.into_iter().filter(|c| c.character.realm_id == realm);
        state.characters = here.map(|c| (c.character.character_id, c)).collect();
        state.groups.clear();
        for row in rows.groups.into_iter().filter(|g| !g.in_match) {
            let group_id = row.settings.group_id;
            let members: Vec<Member> = row
                .members
                .iter()
                .filter(|m| m.character.realm_id == realm && state.characters.contains_key(&m.character.character_id))
                .map(|m| Member { character_id: m.character.character_id, index: m.index, flags: m.flags })
                .collect();
            let leader = row.leader.filter(|l| members.iter().any(|m| m.character_id == l.character_id));
            let Some(leader) = leader.map(|l| l.character_id).or(members.first().map(|m| m.character_id)) else {
                state.write(GroupWrite::RemoveGroup { group_id });
                continue;
            };
            if members.len() <= 1 {
                state.write(GroupWrite::RemoveGroup { group_id });
                continue;
            }
            let markers = row.markers.iter().filter_map(|&(m, unit)| Some((u32::try_from(m).ok()?, unit))).collect();
            let mut group = Group { settings: row.settings, leader, members, markers };
            for member in &mut group.members {
                if member.flags & member_flags::DISCONNECTED == 0 {
                    member.flags |= member_flags::DISCONNECTED;
                    let character = GroupCharacter { character_id: member.character_id, realm_id: realm };
                    state.write(GroupWrite::SetMemberFlags { group_id, character, flags: member.flags });
                }
            }
            state.groups.insert(group_id, group);
        }
        let counts = (state.groups.len(), state.groups.values().map(|g| g.members.len()).sum());
        (counts, write_behind(store, ops))
    }

    /// No more changes: the task writing them ends once it has written those made so far.
    pub fn close(&self) {
        self.state().writes = None;
    }

    /// Waits until the group database has every change made so far.
    pub async fn flush(&self) {
        let (done, wait) = oneshot::channel();
        let sent = self.state().writes.as_ref().is_some_and(|writes| writes.send(Op::Flush(done)).is_ok());
        if sent {
            drop(wait.await);
        }
    }

    /// The groups and their members (character id, name, faction), for their chat channels.
    pub fn channels(&self) -> Vec<GroupChannel> {
        let state = self.state();
        let member = |id: u64| {
            let row = state.characters.get(&id);
            (id, row.map(|r| r.name.clone()).unwrap_or_default(), row.map_or(0, |r| r.faction))
        };
        let groups = state.groups.iter();
        groups
            .map(|(&id, g)| (id, g.open_world(), g.members.iter().map(|m| member(m.character_id)).collect()))
            .collect()
    }

    /// The group a character is in, 0 for none.
    pub fn group_of(&self, character_id: u64) -> u64 {
        self.state().group_of(character_id).unwrap_or(0)
    }

    /// A character enters the game (`PlayerLoggedInHandler`): its row is refreshed; in a group, it is no longer
    /// disconnected (every member told), gets its group and the others' vitals, and its entity names the group.
    pub fn login(&self, login: Login, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        let character_id = login.character_id;
        let mut row = state.characters.get(&character_id).cloned().unwrap_or_default();
        row.character = state.key(character_id);
        row.realm_name = state.realm_name.clone();
        row.name = login.name;
        (row.sex, row.race, row.class, row.path) = (login.sex, login.race, login.class, login.path);
        row.faction = login.faction.into();
        row.current_realm = state.realm_id;
        row.world_zone_id = login.world_zone_id;
        state.characters.insert(character_id, row);
        let snapshot = hooks.snapshot(character_id);
        if let Some(snapshot) = &snapshot {
            state.refresh(character_id, snapshot);
        }
        state.write(GroupWrite::Character(state.characters[&character_id].clone()));
        // Nothing sent yet: the next updates carry its vitals and position.
        state.online.insert(character_id, Online { outbox: login.outbox, sent: None, position: None });
        let Some(group_id) = state.group_of(character_id) else { return };
        let group = &state.groups[&group_id];
        if let Some(member) = group.member(character_id).copied() {
            state.set_flags(group_id, character_id, member.flags & !member_flags::DISCONNECTED, false);
        }
        let group = &state.groups[&group_id];
        let join = packet(&ServerGroupJoin { target: state.identity(character_id), group: state.net_group(group) });
        state.send(character_id, &join);
        for other in group.members.iter().filter(|m| m.character_id != character_id) {
            state.send(character_id, &state.stat_update(group_id, other.character_id));
        }
        hooks.associate(character_id, group_id);
    }

    /// The character left the game (`PlayerLoggedOutHandler`): its row keeps its last vitals; in a group, it is
    /// disconnected (every member told). Call it before the character leaves the world, for its vitals.
    pub fn logout(&self, character_id: u64, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        if let Some(snapshot) = hooks.snapshot(character_id) {
            state.refresh(character_id, &snapshot);
        }
        if let Some(row) = state.characters.get(&character_id) {
            state.write(GroupWrite::Character(row.clone()));
        }
        if state.online.remove(&character_id).is_none() {
            return;
        }
        let Some(group_id) = state.group_of(character_id) else { return };
        if let Some(member) = state.groups[&group_id].member(character_id).copied() {
            state.set_flags(group_id, character_id, member.flags | member_flags::DISCONNECTED, false);
        }
    }

    /// A character in the game changed zone: in a group, every member is told (`GroupMemberRealmUpdatedHandler`).
    pub fn zone(&self, character_id: u64, world_zone_id: u16, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        let Some(row) = state.characters.get_mut(&character_id) else { return };
        row.world_zone_id = world_zone_id;
        if let Some(snapshot) = hooks.snapshot(character_id) {
            state.refresh(character_id, &snapshot);
        }
        if let Some(group_id) = state.group_of(character_id) {
            state.to_members(group_id, &state.realm_update(group_id, character_id), None);
        }
    }

    /// `ClientGroupInvite`: invites a character in the game by name and realm name.
    pub fn invite(&self, inviter: u64, name: &str, realm: &str, hooks: &dyn GroupHooks, now: Instant) {
        self.state().invite(inviter, name, realm, hooks, now);
    }

    /// `ClientGroupInviteResponse` (`GroupPlayerInviteRespondedHandler`): the inviter is told what came of it.
    pub fn respond_invite(&self, invitee: u64, group_id: u64, accept: bool, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        let at = state.invites.iter().position(|i| i.invitee == invitee && i.group_id == group_id);
        let Some(invite) = at.map(|at| state.invites.remove(at)) else { return };
        let result = match state.groups.get(&group_id) {
            None => invite_result::GROUP_NOT_FOUND,
            Some(_) if !accept => invite_result::DECLINED,
            Some(_) if state.group_of(invitee).is_some() => invite_result::GROUPED,
            Some(group) if group.is_full() => invite_result::FULL,
            Some(_) => {
                state.add_member(group_id, invitee, hooks);
                invite_result::ACCEPTED
            }
        };
        state.invite_result(invite.inviter, state.name(invitee), result);
        state.disband_if_alone(group_id, hooks);
    }

    /// `ClientGroupRequestJoin` (`GroupMemberRequestHandler`): a character without a group asks to join that of a
    /// character in the game; if it has none, the character makes one and invites it instead.
    pub fn request_join(&self, requester: u64, name: &str, realm: &str, hooks: &dyn GroupHooks, now: Instant) {
        let mut state = self.state();
        let refuse = |state: &State, name: String, result| state.request_result(requester, name, result, Kind::Request);
        if state.group_of(requester).is_some() {
            return refuse(&state, name.to_string(), invite_result::GROUPED);
        }
        let Some(target) = state.online_named(name, realm) else {
            return refuse(&state, name.to_string(), invite_result::PLAYER_NOT_FOUND);
        };
        let target_name = state.name(target);
        if target == requester {
            return refuse(&state, target_name, invite_result::NOT_INVITING_SELF);
        }
        let Some(group_id) = state.group_of(target) else {
            return state.invite(requester, &target_name, "", hooks, now);
        };
        let faction = |id| state.characters.get(&id).map(|c| c.faction);
        let result = if faction(target) != faction(requester) {
            invite_result::WRONG_FACTION
        } else if state.groups[&group_id].settings.flags & group_flags::JOIN_REQUEST_CLOSED != 0 {
            invite_result::NOT_ACCEPTING_REQUESTS
        } else {
            state.request_member(group_id, requester, requester, Kind::Request, now)
        };
        refuse(&state, target_name, result);
    }

    /// `ClientGroupRequestJoinResponse` (`GroupMemberRequestReponseHandler`): the leader answers the request naming
    /// `name`; the one who asked is told, after the one answering (a request) or the one who would join (a
    /// referral).
    pub fn respond_request(&self, leader: u64, group_id: u64, accept: bool, name: &str, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        if state.groups.get(&group_id).is_none_or(|g| g.leader != leader) {
            return;
        }
        let wanted = name.to_lowercase();
        let at = state
            .requests
            .iter()
            .position(|r| r.group_id == group_id && state.name(r.requestee).to_lowercase() == wanted);
        let Some(request) = at.map(|at| state.requests.remove(at)) else { return };
        let requestee = request.requestee;
        let result = if !accept {
            invite_result::DECLINED
        } else if !state.online.contains_key(&requestee) {
            invite_result::PLAYER_NOT_FOUND
        } else if state.group_of(requestee).is_some() {
            invite_result::GROUPED
        } else if state.groups[&group_id].is_full() {
            invite_result::FULL
        } else {
            state.add_member(group_id, requestee, hooks);
            invite_result::ACCEPTED
        };
        let named = match request.kind {
            Kind::Request => state.name(leader),
            Kind::Referral => state.name(requestee),
        };
        state.request_result(request.requester, named, result, request.kind);
        state.disband_if_alone(group_id, hooks);
    }

    /// `ClientGroupLeave`: a member leaves, or the leader disbands the group. It is told what came of it.
    pub fn leave(&self, character_id: u64, group_id: u64, disband: bool, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        let group = state.groups.get(&group_id).filter(|g| g.member(character_id).is_some());
        let result = match group {
            None if disband => action_result::DISBAND_FAILED,
            None => action_result::LEAVE_FAILED,
            Some(group) if disband && group.leader != character_id => action_result::DISBAND_FAILED,
            Some(_) if disband => {
                state.disband(group_id, hooks);
                action_result::DISBAND_SUCCESS
            }
            Some(_) => {
                state.remove_member(group_id, character_id, remove_reason::LEFT, hooks);
                action_result::LEAVE_SUCCESS
            }
        };
        state.action_result(character_id, group_id, character_id, result);
    }

    /// `ClientGroupKick`: a member who may kick removes another.
    pub fn kick(&self, kicker: u64, group_id: u64, target: Identity, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        let kicked = target.id;
        let allowed = state.groups.get(&group_id).is_some_and(|g| {
            let may = g.member(kicker).is_some_and(|m| g.leader == kicker || m.flags & member_flags::CAN_KICK != 0);
            may && kicked != kicker && target.realm_id == state.realm_id && g.member(kicked).is_some()
        });
        let result = if allowed {
            state.remove_member(group_id, kicked, remove_reason::KICKED, hooks);
            action_result::KICK_SUCCESS
        } else {
            action_result::KICK_FAILED
        };
        state.action_result(kicker, group_id, kicked, result);
    }

    /// `ClientGroupPromote`: the leader hands over.
    pub fn promote(&self, leader: u64, group_id: u64, target: Identity) {
        let mut state = self.state();
        let new_leader = target.id;
        let allowed = state.groups.get(&group_id).is_some_and(|g| {
            g.leader == leader
                && new_leader != leader
                && target.realm_id == state.realm_id
                && g.member(new_leader).is_some()
        });
        let result = if allowed {
            state.promote(group_id, new_leader);
            action_result::PROMOTE_SUCCESS
        } else {
            action_result::PROMOTE_FAILED
        };
        state.action_result(leader, group_id, new_leader, result);
    }

    /// `ClientGroupSetRole` (`Group.SetMemberFlagsAsync`): toggles a member's flag. The leader may change any;
    /// a raid assistant those of members whose role is not locked; the others their own role and readiness.
    pub fn set_role(&self, updater: u64, request: ClientGroupSetRole) {
        let mut state = self.state();
        let (group_id, target) = (request.group_id, request.target.id);
        let Some(group) = state.groups.get(&group_id) else {
            return state.action_result(updater, group_id, target, action_result::INVALID_GROUP);
        };
        let (Some(member), Some(changer)) = (group.member(target).copied(), group.member(updater).copied()) else {
            return state.action_result(updater, group_id, target, action_result::INVALID_GROUP);
        };
        let flag = request.changed_flag;
        let allowed = group.leader == updater
            || (member.flags & member_flags::ROLE_LOCKED == 0
                && (changer.flags & member_flags::RAID_ASSISTANT != 0
                    || (target == updater
                        && flag & !(member_flags::ROLES | member_flags::HAS_SET_READY | member_flags::READY) == 0)));
        let result = if allowed {
            state.set_flags(group_id, target, member.flags ^ flag, false);
            action_result::MEMBER_FLAGS_SUCCESS
        } else {
            action_result::MEMBER_FLAGS_FAILED
        };
        state.action_result(updater, group_id, target, result);
    }

    /// `ClientGroupFlagsChanged` (`Group.SetGroupFlagsAsync`): the leader sets the group's flags; a group becoming a
    /// raid gets its new size.
    pub fn set_flags(&self, leader: u64, group_id: u64, flags: u32) {
        let mut state = self.state();
        let Some(group) = state.groups.get_mut(&group_id).filter(|g| g.leader == leader) else {
            return state.action_result(leader, group_id, leader, action_result::FLAGS_FAILED);
        };
        let to_raid = !group.is_raid() && flags & group_flags::RAID != 0;
        let open_world = group.settings.flags & group_flags::OPEN_WORLD;
        group.settings.flags = (flags & !group_flags::OPEN_WORLD) | open_world;
        let (settings, max_size) = (group.settings, group.max_size());
        state.write(GroupWrite::SetGroup(settings));
        let changed = ServerGroupFlagsChanged { group_id, unk0: 0, flags: settings.flags };
        state.to_members(group_id, &packet(&changed), None);
        if to_raid {
            let size = ServerGroupMaxSizeChange { group_id, flags: settings.flags, max_size };
            state.to_members(group_id, &packet(&size), None);
        }
        state.action_result(leader, group_id, leader, action_result::FLAGS_SUCCESS);
    }

    /// `ClientGroupLootRulesChange`: the leader sets the loot rules, which StarCore keeps and shows but does not
    /// apply (each member gets its own loot).
    pub fn set_loot_rules(&self, leader: u64, request: ClientGroupLootRulesChange) {
        let mut state = self.state();
        let group_id = request.group_id;
        let Some(group) = state.groups.get_mut(&group_id).filter(|g| g.leader == leader) else {
            return state.action_result(leader, group_id, leader, action_result::CHANGE_SETTINGS_FAILED);
        };
        group.settings.loot_rule = request.under_threshold;
        group.settings.loot_rule_threshold = request.threshold_and_over;
        group.settings.loot_threshold = request.threshold;
        group.settings.loot_rule_harvest = request.harvest;
        let settings = group.settings;
        state.write(GroupWrite::SetGroup(settings));
        let message = ServerGroupLootRulesChange {
            group_id,
            unknown_dword: 0,
            under_threshold: request.under_threshold,
            threshold_and_over: request.threshold_and_over,
            threshold: request.threshold,
            harvest: request.harvest,
        };
        state.to_members(group_id, &packet(&message), None);
        state.action_result(leader, group_id, leader, action_result::CHANGE_SETTINGS_SUCCESS);
    }

    /// `ClientGroupSendReadyCheck`: the leader, or in a raid a member who may, asks who is ready. Every member is
    /// pending, then told.
    pub fn ready_check(&self, invoker: u64, group_id: u64, message: String) {
        let mut state = self.state();
        let allowed = state.groups.get(&group_id).is_some_and(|g| {
            g.leader == invoker
                || (g.is_raid() && g.member(invoker).is_some_and(|m| m.flags & member_flags::CAN_READY_CHECK != 0))
        });
        if !allowed {
            return state.action_result(invoker, group_id, invoker, action_result::READY_CHECK_FAILED);
        }
        let members: Vec<Member> = state.groups[&group_id].members.clone();
        for member in members {
            let ready = member_flags::READY | member_flags::HAS_SET_READY;
            state.set_flags(group_id, member.character_id, (member.flags & !ready) | member_flags::PENDING, false);
        }
        let check = ServerGroupSendReadyCheck { group_id, invoker: state.identity(invoker), message };
        state.to_members(group_id, &packet(&check), None);
    }

    /// `ClientGroupMarkUnit`: a member who may marks a unit (unit 0 takes the marker off); a unit has one marker.
    pub fn mark(&self, character_id: u64, marker: u32, unit_id: u32) {
        let mut state = self.state();
        let Some(group_id) = state.group_of(character_id) else {
            return state.action_result(character_id, 0, character_id, action_result::NOT_IN_GROUP);
        };
        let group = &state.groups[&group_id];
        let may = group.member(character_id).is_some_and(|m| m.flags & member_flags::CAN_MARK != 0);
        let result = if !may {
            Some(action_result::MARKING_NOT_PERMITTED)
        } else if marker == marker::NONE
            || marker > marker::UFO
            || (unit_id == 0 && !group.markers.contains_key(&marker))
        {
            // No such marker, or none to clear.
            Some(action_result::INVALID_MARK_TARGET)
        } else {
            None
        };
        if let Some(result) = result {
            return state.action_result(character_id, group_id, character_id, result);
        }
        let mark = |state: &State, marker: u32, unit_id: u32| {
            state.to_members(group_id, &packet(&ServerGroupMarkUnit { group_id, marker, unit_id }), None);
        };
        let Some(group) = state.groups.get_mut(&group_id) else { return };
        if unit_id == 0 {
            group.markers.remove(&marker);
            state.write(GroupWrite::RemoveMarker { group_id, marker: marker as i32 });
            return mark(&state, marker, 0);
        }
        let old = group.markers.iter().find(|&(&m, &unit)| unit == unit_id && m != marker).map(|(&m, _)| m);
        if let Some(old) = old {
            group.markers.remove(&old);
        }
        group.markers.insert(marker, unit_id);
        if let Some(old) = old {
            state.write(GroupWrite::RemoveMarker { group_id, marker: old as i32 });
            mark(&state, old, 0);
        }
        state.write(GroupWrite::SetMarker { group_id, marker: marker as i32, unit_id });
        mark(&state, marker, unit_id);
    }

    /// Invites and requests run out (`GroupInvite`, `GroupRequest` expiry); every 2 seconds, the other members get
    /// the vitals that changed; every 5, every member gets the positions that changed, by world.
    pub fn tick(&self, now: Instant, hooks: &dyn GroupHooks) {
        let mut state = self.state();
        let mut ended = BTreeSet::new();
        let (expired, kept): (Vec<Invite>, Vec<Invite>) = state.invites.iter().partition(|i| i.expires <= now);
        state.invites = kept;
        for invite in expired {
            state.invite_result(invite.inviter, state.name(invite.invitee), invite_result::EXPIRED_INVITER);
            state.invite_result(invite.invitee, state.name(invite.inviter), invite_result::EXPIRED_INVITEE);
            ended.insert(invite.group_id);
        }
        let (expired, kept): (Vec<Request>, Vec<Request>) = state.requests.iter().partition(|r| r.expires <= now);
        state.requests = kept;
        for request in expired {
            let name = state.name(request.requestee);
            state.request_result(request.requester, name.clone(), invite_result::EXPIRED_INVITER, request.kind);
            if let Some(leader) = state.groups.get(&request.group_id).map(|g| g.leader) {
                state.request_result(leader, name, invite_result::EXPIRED_INVITEE, request.kind);
            }
            ended.insert(request.group_id);
        }
        for group_id in ended {
            state.disband_if_alone(group_id, hooks);
        }

        let stats_due = state.next_stats.is_none_or(|at| at <= now);
        let positions_due = state.next_positions.is_none_or(|at| at <= now);
        if stats_due {
            state.next_stats = Some(now + STATS_INTERVAL);
        }
        if positions_due {
            state.next_positions = Some(now + POSITIONS_INTERVAL);
        }
        if !stats_due && !positions_due {
            return;
        }
        let grouped: Vec<(u64, u64)> = state
            .groups
            .iter()
            .flat_map(|(&group_id, g)| g.members.iter().map(move |m| (group_id, m.character_id)))
            .filter(|(_, id)| state.online.contains_key(id))
            .collect();
        let mut moved: BTreeMap<(u64, u16), Vec<u64>> = BTreeMap::new();
        for (group_id, character_id) in grouped {
            let Some(snapshot) = hooks.snapshot(character_id) else { continue };
            let world_changed =
                state.characters.get(&character_id).is_some_and(|r| r.map_id != u32::from(snapshot.world_id));
            state.refresh(character_id, &snapshot);
            if world_changed {
                state.to_members(group_id, &state.realm_update(group_id, character_id), None);
            }
            let Some(online) = state.online.get_mut(&character_id) else { continue };
            let stats = stats_due && online.sent.is_none_or(|sent| vitals(&sent) != vitals(&snapshot));
            if stats {
                online.sent = Some(snapshot);
            }
            if positions_due && online.position != Some(snapshot.position) {
                online.position = Some(snapshot.position);
                moved.entry((group_id, snapshot.world_id)).or_default().push(character_id);
            }
            if stats {
                state.to_members(group_id, &state.stat_update(group_id, character_id), Some(character_id));
            }
        }
        for ((group_id, world_id), members) in moved {
            let updates = members
                .iter()
                .filter_map(|id| {
                    let row = state.characters.get(id)?;
                    Some(GroupPosition {
                        identity: state.identity(*id),
                        position: row.position,
                        world_zone_id: row.world_zone_id.into(),
                        flags: 0,
                    })
                })
                .collect();
            let message =
                ServerGroupPositionUpdate { group_id, world_id: world_id.into(), updates: GroupPositions(updates) };
            state.to_members(group_id, &packet(&message), None);
        }
    }
}

async fn write_behind<S: GroupStore>(store: S, mut ops: mpsc::UnboundedReceiver<Op>) {
    while let Some(op) = ops.recv().await {
        match op {
            Op::Write(write) => {
                if let Err(error) = store.write(&write).await {
                    tracing::warn!(%error, change = write_kind(&write), "group database not updated");
                }
            }
            Op::Flush(done) => drop(done.send(())),
        }
    }
}

/// A write, for the log.
fn write_kind(write: &GroupWrite) -> &'static str {
    match write {
        GroupWrite::Character(_) => "character",
        GroupWrite::AddGroup(_) => "add group",
        GroupWrite::SetGroup(_) => "group",
        GroupWrite::RemoveGroup { .. } => "remove group",
        GroupWrite::AddMember { .. } => "add member",
        GroupWrite::SetMemberFlags { .. } => "member flags",
        GroupWrite::RemoveMember { .. } => "remove member",
        GroupWrite::SetLeader { .. } => "leader",
        GroupWrite::SetMarker { .. } => "marker",
        GroupWrite::RemoveMarker { .. } => "remove marker",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_database::{GroupRow, MemoryGroupStore};
    use starcore_protocol::Opcode;
    use starcore_protocol::Packet as ClientPacket;
    use starcore_protocol::message::ServerMessageRead;
    use std::cell::RefCell;
    use std::collections::HashSet;

    const REALM: u16 = 1;
    const EXILE: u16 = 166;
    const DOMINION: u16 = 167;

    /// The world the groups change, recorded.
    #[derive(Default)]
    struct Fake {
        events: RefCell<Vec<String>>,
        snapshots: RefCell<HashMap<u64, MemberSnapshot>>,
        refusing: RefCell<HashSet<(u64, u64)>>,
    }

    impl Fake {
        fn events(&self) -> Vec<String> {
            std::mem::take(&mut *self.events.borrow_mut())
        }
    }

    impl GroupHooks for Fake {
        fn associate(&self, character_id: u64, group_id: u64) {
            self.events.borrow_mut().push(format!("{character_id} in {group_id}"));
        }

        fn join_channel(&self, group_id: u64, _: bool, character_id: u64) {
            self.events.borrow_mut().push(format!("{character_id} joins channel {group_id}"));
        }

        fn leave_channel(&self, group_id: u64, _: bool, character_id: u64) {
            self.events.borrow_mut().push(format!("{character_id} leaves channel {group_id}"));
        }

        fn disband_channel(&self, group_id: u64, _: bool) {
            self.events.borrow_mut().push(format!("channel {group_id} disbanded"));
        }

        fn snapshot(&self, character_id: u64) -> Option<MemberSnapshot> {
            self.snapshots.borrow().get(&character_id).copied()
        }

        fn refuses_invites_from(&self, invitee: u64, inviter: u64) -> bool {
            self.refusing.borrow().contains(&(invitee, inviter))
        }
    }

    type Inbox = mpsc::UnboundedReceiver<Mail>;

    fn enter(groups: &Groups, fake: &Fake, id: u64, name: &str, faction: u16) -> Inbox {
        let (outbox, inbox) = mpsc::unbounded_channel();
        let snapshot = MemberSnapshot {
            world_id: 870,
            position: [id as f32, 0.0, 0.0],
            level: 10.0,
            health: 500.0,
            health_max: 500.0,
            shield: 100.0,
            shield_max: 100.0,
            focus: 50.0,
            focus_max: 50.0,
            ..Default::default()
        };
        fake.snapshots.borrow_mut().insert(id, snapshot);
        let login = Login {
            character_id: id,
            name: name.into(),
            sex: 0,
            race: 1,
            class: 2,
            path: 3,
            faction,
            world_zone_id: 100,
            outbox,
        };
        groups.login(login, fake);
        inbox
    }

    fn inbox(rx: &mut Inbox) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        while let Ok(Mail::Packet(packet)) = rx.try_recv() {
            packets.push(packet.to_vec());
        }
        packets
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

    fn me(id: u64) -> Identity {
        Identity { realm_id: REALM, id }
    }

    /// Alice (10) invites Bob (20), who accepts: the group is 1.
    fn pair(groups: &Groups, fake: &Fake) -> (Inbox, Inbox) {
        let mut alice = enter(groups, fake, 10, "Alice", EXILE);
        let mut bob = enter(groups, fake, 20, "Bob", EXILE);
        let now = Instant::now();
        groups.invite(10, "bob", "", fake, now);
        groups.respond_invite(20, 1, true, fake);
        inbox(&mut alice);
        inbox(&mut bob);
        fake.events();
        (alice, bob)
    }

    #[test]
    fn an_accepted_invite_makes_a_group_which_a_member_leaving_disbands() {
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let mut alice = enter(&groups, &fake, 10, "Alice", EXILE);
        let mut bob = enter(&groups, &fake, 20, "Bob", EXILE);

        groups.invite(10, "BOB", "starcore", &fake, Instant::now());
        let packets = inbox(&mut alice);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupJoin, Opcode::ServerGroupInviteResult]);
        let join: ServerGroupJoin = decode(&packets[0]);
        assert_eq!((join.group.group_id, join.group.leader, join.group.max_group_size), (1, me(10), 5));
        assert_eq!(join.group.members[0].flags, member_flags::ADMIN);
        let sent: ServerGroupInviteResult = decode(&packets[1]);
        assert_eq!((sent.name.as_str(), sent.result), ("Bob", invite_result::SENT));
        let invited: ServerGroupInviteReceived = decode(&inbox(&mut bob)[0]);
        assert_eq!((invited.group_id, invited.leader_index, invited.members[0].name.as_str()), (1, 0, "Alice"));
        assert_eq!(fake.events(), ["10 in 1", "10 joins channel 1"]);

        groups.respond_invite(20, 1, true, &fake);
        let packets = inbox(&mut bob);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupJoin, Opcode::ServerGroupMemberStatUpdate]);
        let stats: ServerGroupMemberStatUpdate = decode(&packets[1]);
        assert_eq!((stats.target, stats.level, stats.health_max), (me(10), 10, PackedF32(500.0)));
        let packets = inbox(&mut alice);
        let order =
            [Opcode::ServerGroupMemberAdd, Opcode::ServerGroupMemberStatUpdate, Opcode::ServerGroupInviteResult];
        assert_eq!(opcodes(&packets), order);
        let added: ServerGroupMemberAdd = decode(&packets[0]);
        assert_eq!(
            (added.added.identity, added.added.group_index, added.added.flags),
            (me(20), 2, member_flags::MEMBER)
        );
        assert_eq!(decode::<ServerGroupInviteResult>(&packets[2]).result, invite_result::ACCEPTED);
        assert_eq!(fake.events(), ["20 in 1", "20 joins channel 1"]);
        assert_eq!(groups.group_of(20), 1);

        // A group of two in the open world: Bob leaving disbands it.
        groups.leave(20, 1, false, &fake);
        let packets = inbox(&mut bob);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupLeave, Opcode::ServerGroupActionResult]);
        assert_eq!(decode::<ServerGroupLeave>(&packets[0]).reason, remove_reason::DISBAND);
        assert_eq!(decode::<ServerGroupActionResult>(&packets[1]).result, action_result::LEAVE_SUCCESS);
        assert_eq!(opcodes(&inbox(&mut alice)), [Opcode::ServerGroupLeave]);
        assert_eq!(fake.events(), ["10 in 0", "20 in 0", "channel 1 disbanded"]);
        assert_eq!(groups.group_of(10), 0);
    }

    #[test]
    fn invites_are_refused_declined_or_run_out() {
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let mut alice = enter(&groups, &fake, 10, "Alice", EXILE);
        let mut bob = enter(&groups, &fake, 20, "Bob", EXILE);
        let _dora = enter(&groups, &fake, 40, "Dora", DOMINION);
        let now = Instant::now();
        let refused = |alice: &mut Inbox| decode::<ServerGroupInviteResult>(&inbox(alice)[0]).result;

        groups.invite(10, "Nobody", "", &fake, now);
        assert_eq!(refused(&mut alice), invite_result::PLAYER_NOT_FOUND);
        groups.invite(10, "Bob", "Elsewhere", &fake, now);
        assert_eq!(refused(&mut alice), invite_result::PLAYER_NOT_FOUND, "another realm");
        groups.invite(10, "Alice", "", &fake, now);
        assert_eq!(refused(&mut alice), invite_result::NOT_INVITING_SELF);
        groups.invite(10, "Dora", "", &fake, now);
        assert_eq!(refused(&mut alice), invite_result::WRONG_FACTION);
        fake.refusing.borrow_mut().insert((20, 10));
        groups.invite(10, "Bob", "", &fake, now);
        assert_eq!(refused(&mut alice), invite_result::DECLINED, "Bob ignores strangers");
        assert!(inbox(&mut bob).is_empty() && fake.events().is_empty(), "no group made");
        fake.refusing.borrow_mut().clear();

        // Bob declines: Alice's group of one goes.
        groups.invite(10, "Bob", "", &fake, now);
        groups.respond_invite(20, 1, false, &fake);
        let packets = inbox(&mut alice);
        let order = [Opcode::ServerGroupJoin, Opcode::ServerGroupInviteResult, Opcode::ServerGroupInviteResult];
        assert_eq!(opcodes(&packets)[..3], order[..]);
        assert_eq!(decode::<ServerGroupInviteResult>(&packets[2]).result, invite_result::DECLINED);
        assert_eq!(decode::<ServerGroupLeave>(&packets[3]).reason, remove_reason::DISBAND);
        assert_eq!(groups.group_of(10), 0);

        // An invite left unanswered runs out after 30 seconds, for both.
        groups.invite(10, "Bob", "", &fake, now);
        inbox(&mut alice);
        inbox(&mut bob);
        groups.tick(now + Duration::from_secs(29), &fake);
        assert!(inbox(&mut bob).is_empty());
        inbox(&mut alice);
        groups.tick(now + ANSWER_TIME, &fake);
        let expired: ServerGroupInviteResult = decode(&inbox(&mut bob)[0]);
        assert_eq!((expired.name.as_str(), expired.result), ("Alice", invite_result::EXPIRED_INVITEE));
        let packets = inbox(&mut alice);
        let expired: ServerGroupInviteResult = decode(&packets[0]);
        assert_eq!((expired.name.as_str(), expired.result), ("Bob", invite_result::EXPIRED_INVITER));
        assert_eq!(opcodes(&packets)[1], Opcode::ServerGroupLeave, "and her group goes");
    }

    #[test]
    fn the_leader_promotes_kicks_sets_flags_rules_ready_checks_and_marks() {
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let (mut alice, mut bob) = pair(&groups, &fake);
        let mut carol = enter(&groups, &fake, 30, "Carol", EXILE);
        groups.invite(10, "Carol", "", &fake, Instant::now());
        groups.respond_invite(30, 1, true, &fake);
        for inbox_ in [&mut alice, &mut bob, &mut carol] {
            inbox(inbox_);
        }
        fake.events();

        // Bob may not kick, nor promote; Alice may.
        groups.kick(20, 1, me(30), &fake);
        assert_eq!(decode::<ServerGroupActionResult>(&inbox(&mut bob)[0]).result, action_result::KICK_FAILED);
        groups.promote(20, 1, me(20));
        assert_eq!(decode::<ServerGroupActionResult>(&inbox(&mut bob)[0]).result, action_result::PROMOTE_FAILED);
        groups.promote(10, 1, me(20));
        let packets = inbox(&mut carol);
        let flags = [Opcode::ServerGroupMemberFlagsChanged, Opcode::ServerGroupMemberFlagsChanged];
        assert_eq!(opcodes(&packets), [&flags[..], &[Opcode::ServerGroupPromote]].concat());
        let old: ServerGroupMemberFlagsChanged = decode(&packets[0]);
        assert_eq!((old.target, old.flags, old.from_promotion), (me(10), 0, true));
        let promote: ServerGroupPromote = decode(&packets[2]);
        assert_eq!((promote.leader_index, promote.new_leader), (2, me(20)));
        let result = inbox(&mut alice).pop().unwrap();
        assert_eq!(decode::<ServerGroupActionResult>(&result).result, action_result::PROMOTE_SUCCESS);

        // Bob leads: the group becomes a raid, gets loot rules, a ready check.
        groups.set_flags(10, 1, group_flags::RAID);
        assert_eq!(
            decode::<ServerGroupActionResult>(&inbox(&mut alice).pop().unwrap()).result,
            action_result::FLAGS_FAILED
        );
        groups.set_flags(20, 1, group_flags::RAID);
        let packets = inbox(&mut carol);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupFlagsChanged, Opcode::ServerGroupMaxSizeChange]);
        let size: ServerGroupMaxSizeChange = decode(&packets[1]);
        assert_eq!((size.flags, size.max_size), (group_flags::OPEN_WORLD | group_flags::RAID, 20), "still open world");
        let rules = ClientGroupLootRulesChange {
            group_id: 1,
            under_threshold: loot_rule::FREE_FOR_ALL,
            threshold_and_over: loot_rule::MASTER,
            threshold: loot_threshold::GOOD,
            harvest: harvest_rule::ROUND_ROBIN,
        };
        groups.set_loot_rules(20, rules);
        let changed: ServerGroupLootRulesChange = decode(&inbox(&mut carol)[0]);
        assert_eq!((changed.under_threshold, changed.threshold_and_over), (loot_rule::FREE_FOR_ALL, loot_rule::MASTER));
        groups.ready_check(20, 1, "Prêts ?".into());
        let packets = inbox(&mut carol);
        assert_eq!(opcodes(&packets).len(), 4, "three members pending, then the check");
        assert!(decode::<ServerGroupMemberFlagsChanged>(&packets[0]).flags & member_flags::PENDING != 0);
        let check: ServerGroupSendReadyCheck = decode(&packets[3]);
        assert_eq!((check.invoker, check.message.as_str()), (me(20), "Prêts ?"));

        // Carol sets her role, not Alice's; nor may she change what is not a role.
        let role = |target, changed_flag| ClientGroupSetRole {
            group_id: 1,
            target: me(target),
            current_flags: 0,
            changed_flag,
        };
        inbox(&mut alice);
        groups.set_role(30, role(30, member_flags::HEALER));
        let packets = inbox(&mut carol);
        assert!(decode::<ServerGroupMemberFlagsChanged>(&packets[0]).flags & member_flags::HEALER != 0);
        assert_eq!(decode::<ServerGroupActionResult>(&packets[1]).result, action_result::MEMBER_FLAGS_SUCCESS);
        groups.set_role(30, role(10, member_flags::TANK));
        assert_eq!(decode::<ServerGroupActionResult>(&inbox(&mut carol)[0]).result, action_result::MEMBER_FLAGS_FAILED);
        groups.set_role(30, role(30, member_flags::CAN_KICK));
        assert_eq!(decode::<ServerGroupActionResult>(&inbox(&mut carol)[0]).result, action_result::MEMBER_FLAGS_FAILED);

        // Markers: a unit has one; Alice, no longer leader, lost the right to mark.
        inbox(&mut bob);
        groups.mark(30, marker::BOMB, 5000);
        groups.mark(30, marker::UFO, 5000);
        let marks: Vec<ServerGroupMarkUnit> = inbox(&mut bob).iter().map(|p| decode(p)).collect();
        let marks: Vec<(u32, u32)> = marks.iter().map(|m| (m.marker, m.unit_id)).collect();
        assert_eq!(marks, [(marker::BOMB, 5000), (marker::BOMB, 0), (marker::UFO, 5000)]);
        groups.mark(30, marker::BOMB, 0);
        let result = decode::<ServerGroupActionResult>(&inbox(&mut carol).pop().unwrap()).result;
        assert_eq!(result, action_result::INVALID_MARK_TARGET, "no bomb left");
        groups.mark(10, marker::BOMB, 6000);
        assert_eq!(
            decode::<ServerGroupActionResult>(&inbox(&mut alice).pop().unwrap()).result,
            action_result::MARKING_NOT_PERMITTED
        );

        // Bob kicks Carol, then leaves: Alice is left alone, the group of two disbanded.
        inbox(&mut bob);
        groups.kick(20, 1, me(30), &fake);
        let packets = inbox(&mut carol);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupLeave, Opcode::ServerGroupRemove]);
        assert_eq!(decode::<ServerGroupLeave>(&packets[0]).reason, remove_reason::KICKED);
        let packets = inbox(&mut bob);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupRemove, Opcode::ServerGroupActionResult]);
        assert_eq!(fake.events(), ["30 in 0", "30 leaves channel 1"]);
        groups.leave(20, 1, false, &fake);
        assert_eq!(fake.events(), ["10 in 0", "20 in 0", "channel 1 disbanded"]);
    }

    #[test]
    fn a_leader_leaving_hands_over_and_the_leader_may_disband() {
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let (mut alice, mut bob) = pair(&groups, &fake);
        let mut carol = enter(&groups, &fake, 30, "Carol", EXILE);
        groups.invite(10, "Carol", "", &fake, Instant::now());
        groups.respond_invite(30, 1, true, &fake);
        inbox(&mut carol);
        inbox(&mut bob);
        fake.events();

        groups.leave(10, 1, false, &fake);
        let packets = inbox(&mut carol);
        let order = [
            Opcode::ServerGroupMemberFlagsChanged,
            Opcode::ServerGroupMemberFlagsChanged,
            Opcode::ServerGroupPromote,
            Opcode::ServerGroupRemove,
        ];
        assert_eq!(opcodes(&packets), order);
        assert_eq!(decode::<ServerGroupPromote>(&packets[2]).new_leader, me(20));
        assert_eq!(decode::<ServerGroupRemove>(&packets[3]).reason, remove_reason::LEFT);
        assert_eq!(opcodes(&inbox(&mut alice)).last(), Some(&Opcode::ServerGroupActionResult));

        groups.leave(30, 1, true, &fake);
        assert_eq!(decode::<ServerGroupActionResult>(&inbox(&mut carol)[0]).result, action_result::DISBAND_FAILED);
        inbox(&mut bob);
        groups.leave(20, 1, true, &fake);
        let packets = inbox(&mut bob);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupLeave, Opcode::ServerGroupActionResult]);
        assert_eq!(decode::<ServerGroupActionResult>(&packets[1]).result, action_result::DISBAND_SUCCESS);
        assert_eq!(groups.group_of(30), 0);
    }

    #[test]
    fn requests_to_join_and_referrals_go_to_the_leader() {
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let (mut alice, mut bob) = pair(&groups, &fake);
        let mut carol = enter(&groups, &fake, 30, "Carol", EXILE);
        let mut dave = enter(&groups, &fake, 50, "Dave", EXILE);
        let now = Instant::now();

        // Carol asks Bob to join his group: Alice leads it.
        groups.request_join(30, "bob", "", &fake, now);
        assert_eq!(decode::<ServerGroupRequestJoinResult>(&inbox(&mut carol)[0]).result, invite_result::SENT);
        let asked: ServerGroupRequestJoinResponse = decode(&inbox(&mut alice)[0]);
        assert_eq!((asked.group_id, asked.member.identity, asked.member.member.name.as_str()), (1, me(30), "Carol"));
        groups.request_join(50, "Alice", "", &fake, now);
        assert_eq!(decode::<ServerGroupRequestJoinResult>(&inbox(&mut dave)[0]).result, invite_result::BUSY);
        groups.respond_request(10, 1, true, "CAROL", &fake);
        let packets = inbox(&mut carol);
        assert_eq!(opcodes(&packets)[0], Opcode::ServerGroupJoin);
        let accepted: ServerGroupRequestJoinResult = decode(packets.last().unwrap());
        let accepted = (accepted.name.as_str(), accepted.result, accepted.is_join);
        assert_eq!(accepted, ("Alice", invite_result::ACCEPTED, true), "named after the one answering");
        assert_eq!(groups.group_of(30), 1);

        // Bob may not invite: inviting Dave asks Alice.
        inbox(&mut bob);
        groups.invite(20, "Dave", "", &fake, now);
        assert_eq!(decode::<ServerGroupInviteResult>(&inbox(&mut bob)[0]).result, invite_result::SENT_TO_LEADER);
        let referral: ServerGroupReferral = decode(inbox(&mut alice).last().unwrap());
        assert_eq!((referral.invitee, referral.invitee_name.as_str()), (me(50), "Dave"));
        groups.respond_request(10, 1, false, "Dave", &fake);
        let declined: ServerGroupRequestJoinResult = decode(&inbox(&mut bob)[0]);
        assert_eq!(
            (declined.name.as_str(), declined.result, declined.is_join),
            ("Dave", invite_result::DECLINED, false)
        );

        // A request left unanswered runs out for the one asking and the leader.
        groups.request_join(50, "Alice", "", &fake, now);
        inbox(&mut dave);
        inbox(&mut alice);
        groups.tick(now + ANSWER_TIME, &fake);
        assert_eq!(decode::<ServerGroupRequestJoinResult>(&inbox(&mut dave)[0]).result, invite_result::EXPIRED_INVITER);
        let expired = inbox(&mut alice)
            .into_iter()
            .find(|p| parse(p).known_opcode() == Some(Opcode::ServerGroupRequestJoinResult));
        assert_eq!(decode::<ServerGroupRequestJoinResult>(&expired.unwrap()).result, invite_result::EXPIRED_INVITEE);
    }

    #[test]
    fn members_leaving_the_game_stay_disconnected_and_get_their_group_back() {
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let (mut alice, _bob) = pair(&groups, &fake);
        fake.snapshots.borrow_mut().get_mut(&20).unwrap().health = 120.0;
        groups.logout(20, &fake);
        fake.snapshots.borrow_mut().remove(&20);
        let gone: ServerGroupMemberFlagsChanged = decode(&inbox(&mut alice)[0]);
        assert_eq!((gone.target, gone.flags), (me(20), member_flags::MEMBER | member_flags::DISCONNECTED));

        let mut bob = enter(&groups, &fake, 20, "Bob", EXILE);
        let back: ServerGroupMemberFlagsChanged = decode(&inbox(&mut alice)[0]);
        assert_eq!(back.flags, member_flags::MEMBER);
        let packets = inbox(&mut bob);
        let order =
            [Opcode::ServerGroupMemberFlagsChanged, Opcode::ServerGroupJoin, Opcode::ServerGroupMemberStatUpdate];
        assert_eq!(opcodes(&packets), order);
        assert_eq!(decode::<ServerGroupJoin>(&packets[1]).group.members.len(), 2);
        assert_eq!(fake.events(), ["20 in 1"]);
    }

    #[test]
    fn vitals_and_positions_reach_the_group_as_they_change() {
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let (mut alice, mut bob) = pair(&groups, &fake);
        let now = Instant::now();
        groups.tick(now, &fake);
        let packets = inbox(&mut alice);
        assert_eq!(opcodes(&packets), [Opcode::ServerGroupMemberStatUpdate, Opcode::ServerGroupPositionUpdate]);
        let positions: ServerGroupPositionUpdate = decode(&packets[1]);
        assert_eq!((positions.world_id, positions.updates.0.len()), (870, 2), "every member, to every member");
        inbox(&mut bob);

        // Bob is hurt: Alice learns it at the next 2 seconds; nothing moved.
        fake.snapshots.borrow_mut().get_mut(&20).unwrap().health = 250.0;
        groups.tick(now + Duration::from_secs(1), &fake);
        assert!(inbox(&mut alice).is_empty());
        groups.tick(now + STATS_INTERVAL, &fake);
        let hurt: ServerGroupMemberStatUpdate = decode(&inbox(&mut alice)[0]);
        assert_eq!((hurt.target, hurt.health), (me(20), PackedF32(250.0)));
        assert!(inbox(&mut bob).is_empty(), "not to Bob himself");

        // Bob moves to another world: every member is told, and where he stands at the next 5 seconds.
        let moved = MemberSnapshot { world_id: 51, position: [1.0, 2.0, 3.0], ..fake.snapshot(20).unwrap() };
        fake.snapshots.borrow_mut().insert(20, moved);
        groups.zone(20, 4321, &fake);
        let realm: ServerGroupUpdatePlayerRealm = decode(&inbox(&mut alice)[0]);
        assert_eq!((realm.target, realm.zone_id, realm.map_id), (me(20), 4321, 51));
        groups.tick(now + POSITIONS_INTERVAL, &fake);
        let positions: ServerGroupPositionUpdate = decode(inbox(&mut bob).last().unwrap());
        assert_eq!((positions.world_id, positions.updates.0[0].position), (51, [1.0, 2.0, 3.0]));
    }

    #[tokio::test]
    async fn the_group_database_gets_the_groups_and_gives_them_back() {
        let store = MemoryGroupStore::new();
        let (groups, fake) = (Groups::new(REALM, "StarCore".into()), Fake::default());
        let (_, writer) = groups.attach(GroupRows::default(), store.clone());
        let writer = tokio::spawn(writer);
        let (_alice, _bob) = pair(&groups, &fake);
        groups.mark(10, marker::BOMB, 77);
        groups.logout(20, &fake);
        groups.flush().await;
        let rows = store.snapshot();
        let group: &GroupRow = &rows.groups[0];
        assert_eq!((group.settings.group_id, group.leader.map(|l| l.character_id)), (1, Some(10)));
        let members: Vec<(u64, u32, u32)> =
            group.members.iter().map(|m| (m.character.character_id, m.index, m.flags)).collect();
        assert_eq!(members, [(10, 1, member_flags::ADMIN), (20, 2, member_flags::MEMBER | member_flags::DISCONNECTED)]);
        assert_eq!(group.markers, [(marker::BOMB as i32, 77)]);
        let bob = rows.characters.iter().find(|c| c.character.character_id == 20).unwrap();
        assert_eq!((bob.name.as_str(), stat(bob, STAT_HEALTH), bob.map_id), ("Bob", 500.0, 870));
        groups.close();
        writer.await.unwrap();

        // A server starting again: every member disconnected, a group of one disbanded.
        let mut rows = store.snapshot();
        let mut alone = rows.groups[0].clone();
        alone.settings.group_id = 7;
        alone.members.truncate(1);
        rows.groups.push(alone);
        let again = Groups::new(REALM, "StarCore".into());
        let ((count, members), writer) = again.attach(rows, store.clone());
        assert_eq!((count, members), (1, 2));
        let writer = tokio::spawn(writer);
        assert_eq!(again.group_of(20), 1);
        assert_eq!(again.channels(), [(1, true, vec![(10, "Alice".into(), 166), (20, "Bob".into(), 166)])]);
        again.flush().await;
        let flags: Vec<u32> = store.snapshot().groups.iter().flat_map(|g| g.members.iter().map(|m| m.flags)).collect();
        assert!(flags.iter().all(|f| f & member_flags::DISCONNECTED != 0));
        again.close();
        writer.await.unwrap();
        // Alice's new group is numbered after those of the database.
        let mut alice = enter(&again, &fake, 10, "Alice", EXILE);
        let _carol = enter(&again, &fake, 30, "Carol", EXILE);
        again.leave(10, 1, true, &fake);
        inbox(&mut alice);
        again.invite(10, "Carol", "", &fake, Instant::now());
        let join = inbox(&mut alice).into_iter().find(|p| parse(p).known_opcode() == Some(Opcode::ServerGroupJoin));
        assert_eq!(decode::<ServerGroupJoin>(&join.unwrap()).group.group_id, 8);
    }
}
