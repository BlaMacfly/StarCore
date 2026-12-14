//! What the client asks about a character it only knows by identity, from NexusForever's
//! `NexusForever.Network.World` (`Message/Model/Info`).

use crate::Field;
use crate::Message;
use crate::messages::world::Identity;

/// `PlayerInfoRequestType` values (4 bits): the friend, rival and neighbour requests get the full answer.
pub mod request_type {
    pub const DEFAULT: u8 = 0;
    pub const SOCIAL: u8 = 1;
    pub const FRIEND: u8 = 2;
    pub const RIVAL: u8 = 3;
    pub const NEIGHBOUR: u8 = 4;
    pub const LOOT: u8 = 5;
    pub const BANK_LOG: u8 = 8;
    pub const MAKER: u8 = 9;
    pub const PVP: u8 = 10;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientPlayerInfoRequest)]
pub struct ClientPlayerInfoRequest {
    /// [`request_type`].
    #[field(bits = 4)]
    pub request_type: u8,
    pub identity: Identity,
}

/// The part of both answers (`PlayerInfoBase`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct PlayerInfoBase {
    /// 0: found; NexusForever sends 1 otherwise (5 would be "deleted").
    #[field(bits = 3)]
    pub result: u8,
    pub identity: Identity,
    #[field(fixed)]
    pub name: String,
    #[field(bits = 14)]
    pub faction: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerPlayerInfoBasicResponse)]
pub struct ServerPlayerInfoBasicResponse {
    pub base: PlayerInfoBase,
}

#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerPlayerInfoFullResponse)]
pub struct ServerPlayerInfoFullResponse {
    pub base: PlayerInfoBase,
    pub is_class_path_set: bool,
    #[field(bits = 3)]
    pub path: u8,
    #[field(bits = 14)]
    pub class: u16,
    pub level: u32,
    pub is_last_logged_on_in_days_set: bool,
    /// Negative: NexusForever subtracts now from the last login.
    pub last_logged_in_days: f32,
}
