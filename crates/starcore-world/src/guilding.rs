//! What a client in the game sends about guilds, handed to [`crate::guilds`]; what the guilds learn of the character
//! (entering and leaving the game); and what the guilds change elsewhere: the character's entity (the guild under
//! its name, its guilds, its holomark) and the guilds' chat channels.

use crate::equipment::Outcome;
use crate::game::{self, InGame};
use crate::guilds::{CREDITS, GuildHooks, GuildLook, HOLOMARK_SLOTS, Login, REGISTER_COST_FORMULA};
use crate::player::{PlayerState, packet};
use crate::session::{Connection, Session, SessionError, World};
use crate::social::Social;
use starcore_database::{AuthStore, CharacterStore};
use starcore_protocol::Opcode;
use starcore_protocol::message::Packet;
use starcore_protocol::messages::entity::ServerEntityVisualUpdate;
use starcore_protocol::messages::guild::{
    ClientGuildHolomarkUpdate, ClientGuildInviteResponse, ClientGuildOperation, ClientGuildRegister, ServerGuildResult,
    ServerUnitGuildNameplateChanged, ServerUnitMemberOfGuildChange, guild_result, guild_type,
};
use starcore_protocol::messages::player::ServerCharacterFlagsUpdated;
use tokio::io::{AsyncRead, AsyncWrite};

/// The opcodes [`handle`] answers.
pub const OPCODES: [Opcode; 4] = [
    Opcode::ClientGuildRegister,
    Opcode::ClientGuildOperation,
    Opcode::ClientGuildInviteResponse,
    Opcode::ClientGuildHolomarkUpdate,
];

/// The world the guilds change: the chat channels.
#[derive(Debug)]
pub struct Hooks<'a> {
    social: &'a Social,
}

impl<'a> Hooks<'a> {
    pub fn of<A, C>(world: &'a World<A, C>) -> Self {
        Self { social: &world.social }
    }
}

impl GuildHooks for Hooks<'_> {
    fn join_channel(&self, channel_type: u16, guild_id: u64, character_id: u64, name: &str, faction: u32) {
        self.social.guild_join(channel_type, guild_id, character_id, name, faction);
    }

    fn leave_channel(&self, channel_type: u16, guild_id: u64, character_id: u64) {
        self.social.guild_leave(channel_type, guild_id, character_id);
    }

    fn disband_channels(&self, guild_id: u64) {
        self.social.guild_disband(guild_id);
    }
}

/// The character enters the game, before its entity is made: its entity shows its guilds, and the guilds' members
/// are told it came. Returns what its own client gets after the realm's message of the day.
pub(crate) fn enter<A, C>(
    world: &World<A, C>,
    player: &mut PlayerState,
    outbox: crate::players::Outbox,
) -> Vec<Vec<u8>> {
    let details = &player.details;
    let character = &details.character;
    let login = Login {
        character_id: character.id,
        name: character.name.clone(),
        sex: character.sex,
        class: character.class,
        path: character.active_path,
        faction: character.faction_id,
        level: player.level,
        flags: details.flags,
        outbox,
    };
    let (look, own) = world.guilds.login(login);
    // Nobody sees the entity yet: what changes needs no message.
    drop(apply(player, 0, look));
    own
}

/// The character leaves the game.
pub(crate) fn leave<A, C>(world: &World<A, C>, in_game: &InGame) {
    world.guilds.logout(in_game.player.details.character.id, in_game.player.level);
}

/// What the character's entity shows of its guilds changes: its client and those who see it are told.
pub(crate) async fn look<S, A, C>(
    connection: &mut Connection<S>,
    session: &mut Session,
    world: &World<A, C>,
    look: GuildLook,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let Some(in_game) = session.game.as_mut() else { return Ok(()) };
    let outcome = apply(&mut in_game.player, in_game.guid, look);
    game::deliver(connection, world, in_game, outcome).await
}

/// Applies what the character's entity shows of its guilds (`GuildManager.UpdateGuildAffiliation`, `UpdateHolomark`,
/// `RemoveHolomark`): the holomark's visuals, the guild under its name, its guilds and its flags.
fn apply(player: &mut PlayerState, guid: u32, look: GuildLook) -> Outcome {
    let mut outcome = Outcome::default();
    if look.flags != player.details.flags {
        player.details.flags = look.flags;
        outcome.to_self.push(packet(&ServerCharacterFlagsUpdated { flags: look.flags }));
    }
    let worn: Vec<_> = HOLOMARK_SLOTS.iter().filter_map(|slot| player.visuals.get(slot).cloned()).collect();
    if worn != look.holomark {
        for slot in HOLOMARK_SLOTS {
            player.visuals.remove(&slot);
        }
        for visual in &look.holomark {
            player.visuals.insert(visual.slot, visual.clone());
        }
        let character = &player.details.character;
        outcome.everyone(packet(&ServerEntityVisualUpdate {
            unit_id: guid,
            race: character.race,
            sex: character.sex,
            item_visuals: player.visuals.values().cloned().collect(),
            ..Default::default()
        }));
        outcome.entity_changed = true;
    }
    let old = &player.guild;
    if (&old.name, old.guild_type) != (&look.name, look.guild_type) {
        outcome.everyone(packet(&ServerUnitGuildNameplateChanged {
            unit_id: guid,
            guild_name: look.name.clone(),
            guild_type: look.guild_type,
        }));
        outcome.entity_changed = true;
    }
    if old.guild_ids != look.guild_ids {
        // StarCore: NexusForever never tells those who see the character.
        outcome.everyone(packet(&ServerUnitMemberOfGuildChange { unit_id: guid, guild_ids: look.guild_ids.clone() }));
        outcome.entity_changed = true;
    }
    player.guild = look;
    outcome
}

/// One of [`OPCODES`]. Every answer goes through the outboxes but a refused price, which the connection checks.
pub(crate) async fn handle<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    packet: &Packet,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let guilds = &world.guilds;
    let hooks = Hooks::of(world);
    let me = in_game.player.details.character.id;
    match packet.known_opcode() {
        Some(Opcode::ClientGuildRegister) => {
            let (request, _) = packet.decode::<ClientGuildRegister>()?;
            // `ClientGuildRegisterHandler`: the price of a guild (`GuildLib.GetCreateCost`); the other types are
            // free, and communities are refused.
            let cost = if request.guild_type == guild_type::GUILD {
                world.game.game_formulas.get(&REGISTER_COST_FORMULA).map_or(0, |f| u64::from(f.dataint0))
            } else {
                0
            };
            if !in_game.player.wallet.can_afford(CREDITS, cost) {
                let refusal = ServerGuildResult { result: guild_result::NOT_ENOUGH_CREDITS, ..Default::default() };
                return connection.send(&refusal).await;
            }
            if guilds.register(me, &request, &world.game, &hooks) {
                // StarCore: the price is paid (NexusForever only checks it).
                let paid = in_game.player.wallet.subtract(CREDITS, cost);
                connection.send_packets(&paid).await?;
            }
        }
        Some(Opcode::ClientGuildOperation) => {
            let (request, _) = packet.decode::<ClientGuildOperation>()?;
            guilds.operation(me, &request, &world.game.names, &hooks);
        }
        Some(Opcode::ClientGuildInviteResponse) => {
            let (response, _) = packet.decode::<ClientGuildInviteResponse>()?;
            guilds.respond_invite(me, response.accepted, &hooks);
        }
        Some(Opcode::ClientGuildHolomarkUpdate) => {
            let (update, _) = packet.decode::<ClientGuildHolomarkUpdate>()?;
            guilds.holomark(me, [update.left_hidden, update.right_hidden, update.back_hidden, update.distance_near]);
        }
        _ => {}
    }
    Ok(())
}
