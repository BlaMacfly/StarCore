//! What a client in the game sends about groups, handed to [`crate::groups`]; what the groups learn of the character
//! (entering and leaving the game, its zone); and what the groups change elsewhere: the entities naming their group,
//! the groups' chat channels.

use crate::friends::Friends;
use crate::game::InGame;
use crate::groups::{GroupHooks, Login};
use crate::players::{MemberSnapshot, Outbox, Players};
use crate::session::{SessionError, World};
use crate::social::Social;
use starcore_database::{AuthStore, CharacterStore};
use starcore_protocol::Opcode;
use starcore_protocol::message::Packet;
use starcore_protocol::messages::group::{
    ClientGroupFlagsChanged, ClientGroupInvite, ClientGroupInviteResponse, ClientGroupKick, ClientGroupLeave,
    ClientGroupLootRulesChange, ClientGroupMark, ClientGroupPromote, ClientGroupRequestJoin,
    ClientGroupRequestJoinResponse, ClientGroupSendReadyCheck, ClientGroupSetRole,
};
use std::time::Instant;

/// The opcodes [`handle`] answers.
pub const OPCODES: [Opcode; 12] = [
    Opcode::ClientGroupInvite,
    Opcode::ClientGroupInviteResponse,
    Opcode::ClientGroupRequestJoin,
    Opcode::ClientGroupRequestJoinResponse,
    Opcode::ClientGroupKick,
    Opcode::ClientGroupLeave,
    Opcode::ClientGroupPromote,
    Opcode::ClientGroupFlagsChanged,
    Opcode::ClientGroupSetRole,
    Opcode::ClientGroupLootRulesChange,
    Opcode::ClientGroupMarkUnit,
    Opcode::ClientGroupSendReadyCheck,
];

/// The world the groups change: the players' entities, the chat channels, the friends' settings.
#[derive(Debug)]
pub struct Hooks<'a> {
    players: &'a Players,
    social: &'a Social,
    friends: &'a Friends,
}

impl<'a> Hooks<'a> {
    pub fn of<A, C>(world: &'a World<A, C>) -> Self {
        Self { players: &world.players, social: &world.social, friends: &world.friends }
    }
}

impl GroupHooks for Hooks<'_> {
    fn associate(&self, character_id: u64, group_id: u64) {
        self.players.set_group(character_id, group_id);
    }

    fn join_channel(&self, group_id: u64, open_world: bool, character_id: u64) {
        self.social.group_join(group_id, open_world, character_id);
    }

    fn leave_channel(&self, group_id: u64, open_world: bool, character_id: u64) {
        self.social.group_leave(group_id, open_world, character_id);
    }

    fn disband_channel(&self, group_id: u64, open_world: bool) {
        self.social.group_disband(group_id, open_world);
    }

    fn snapshot(&self, character_id: u64) -> Option<MemberSnapshot> {
        self.players.member_snapshot(character_id)
    }

    fn refuses_invites_from(&self, invitee: u64, inviter: u64) -> bool {
        self.friends.refuses_invites_from(invitee, inviter)
    }
}

/// The character enters the game, after its entity: in a group, its client gets the group through its outbox.
pub(crate) fn enter<A, C>(world: &World<A, C>, in_game: &InGame, outbox: Outbox) {
    let character = &in_game.player.details.character;
    let login = Login {
        character_id: character.id,
        name: character.name.clone(),
        sex: character.sex,
        race: character.race,
        class: character.class,
        path: character.active_path,
        faction: character.faction_id,
        world_zone_id: in_game.social_zone.unwrap_or(in_game.player.details.world_zone_id),
        outbox,
    };
    world.groups.login(login, &Hooks::of(world));
}

/// The character leaves the game, before its entity does (the groups keep its last vitals).
pub(crate) fn leave<A, C>(world: &World<A, C>, in_game: &InGame) {
    world.groups.logout(in_game.player.details.character.id, &Hooks::of(world));
}

/// The character is in another zone.
pub(crate) fn zone<A, C>(world: &World<A, C>, character_id: u64, zone: u16) {
    world.groups.zone(character_id, zone, &Hooks::of(world));
}

/// Invites and requests run out; members' vitals and positions go to their groups.
pub fn tick<A, C>(world: &World<A, C>, now: Instant) {
    world.groups.tick(now, &Hooks::of(world));
}

/// One of [`OPCODES`]: every answer goes through the outboxes.
pub(crate) fn handle<A, C>(world: &World<A, C>, in_game: &InGame, packet: &Packet) -> Result<(), SessionError>
where
    A: AuthStore,
    C: CharacterStore,
{
    let groups = &world.groups;
    let hooks = Hooks::of(world);
    let me = in_game.player.details.character.id;
    let now = Instant::now();
    match packet.known_opcode() {
        Some(Opcode::ClientGroupInvite) => {
            let (invite, _) = packet.decode::<ClientGroupInvite>()?;
            groups.invite(me, &invite.name, &invite.realm_name, &hooks, now);
        }
        Some(Opcode::ClientGroupInviteResponse) => {
            let (response, _) = packet.decode::<ClientGroupInviteResponse>()?;
            groups.respond_invite(me, response.group_id, response.accept, &hooks);
        }
        Some(Opcode::ClientGroupRequestJoin) => {
            let (request, _) = packet.decode::<ClientGroupRequestJoin>()?;
            groups.request_join(me, &request.name, &request.realm_name, &hooks, now);
        }
        Some(Opcode::ClientGroupRequestJoinResponse) => {
            let (response, _) = packet.decode::<ClientGroupRequestJoinResponse>()?;
            groups.respond_request(me, response.group_id, response.accept, &response.invitee_name, &hooks);
        }
        Some(Opcode::ClientGroupKick) => {
            let (kick, _) = packet.decode::<ClientGroupKick>()?;
            groups.kick(me, kick.group_id, kick.target, &hooks);
        }
        Some(Opcode::ClientGroupLeave) => {
            let (leave, _) = packet.decode::<ClientGroupLeave>()?;
            groups.leave(me, leave.group_id, leave.disband, &hooks);
        }
        Some(Opcode::ClientGroupPromote) => {
            let (promote, _) = packet.decode::<ClientGroupPromote>()?;
            groups.promote(me, promote.group_id, promote.target);
        }
        Some(Opcode::ClientGroupFlagsChanged) => {
            let (flags, _) = packet.decode::<ClientGroupFlagsChanged>()?;
            groups.set_flags(me, flags.group_id, flags.flags);
        }
        Some(Opcode::ClientGroupSetRole) => {
            let (role, _) = packet.decode::<ClientGroupSetRole>()?;
            groups.set_role(me, role);
        }
        Some(Opcode::ClientGroupLootRulesChange) => {
            let (rules, _) = packet.decode::<ClientGroupLootRulesChange>()?;
            groups.set_loot_rules(me, rules);
        }
        Some(Opcode::ClientGroupMarkUnit) => {
            let (mark, _) = packet.decode::<ClientGroupMark>()?;
            groups.mark(me, mark.marker, mark.unit_id);
        }
        Some(Opcode::ClientGroupSendReadyCheck) => {
            let (check, _) = packet.decode::<ClientGroupSendReadyCheck>()?;
            groups.ready_check(me, check.group_id, check.message);
        }
        _ => {}
    }
    Ok(())
}
