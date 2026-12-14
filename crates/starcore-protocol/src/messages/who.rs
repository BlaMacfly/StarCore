//! The `/who` list, from NexusForever's `NexusForever.Network.World` (`Message/Model/Who`).

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::{Field, Message};

/// `WhoResult` values.
pub mod who_result {
    pub const OK: u8 = 0;
    pub const PARTIAL: u8 = 1;
    pub const UNDER_COOLDOWN: u8 = 2;
}

/// `Path.None`: what the client sends for "any path".
pub const NO_PATH: u8 = 4;

/// One search criterion (`WhoParameter`: a 4-bit `WhoParameterType`, then its data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhoParameter {
    /// From `bottom` included to `top` excluded (as NexusForever compares them).
    Level {
        bottom: u32,
        top: u32,
    },
    Race(u16),
    Path(u8),
    Class(u16),
    Zone(u16),
    Guild(String),
    Player(String),
    /// The search box: the first of race, path, class and zone that is set, else the text as a name.
    Combo {
        search: String,
        race: u16,
        path: u8,
        class: u16,
        world_zone_id: u16,
        world_zone_id2: u16,
    },
    Faction(u16),
}

impl Field for WhoParameter {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        match self {
            Self::Level { bottom, top } => {
                w.write_bits(0, 4);
                w.write_bits(u64::from(*bottom), 32);
                w.write_bits(u64::from(*top), 32);
            }
            Self::Race(race) => {
                w.write_bits(1, 4);
                w.write_bits(u64::from(*race), 14);
            }
            Self::Path(path) => {
                w.write_bits(2, 4);
                w.write_bits(u64::from(*path), 3);
            }
            Self::Class(class) => {
                w.write_bits(3, 4);
                w.write_bits(u64::from(*class), 14);
            }
            Self::Zone(zone) => {
                w.write_bits(4, 4);
                w.write_bits(u64::from(*zone), 15);
            }
            Self::Guild(name) => {
                w.write_bits(5, 4);
                w.write_wide_string(name);
            }
            Self::Player(name) => {
                w.write_bits(6, 4);
                w.write_wide_string(name);
            }
            Self::Combo { search, race, path, class, world_zone_id, world_zone_id2 } => {
                w.write_bits(7, 4);
                w.write_wide_string(search);
                w.write_bits(u64::from(*race), 14);
                w.write_bits(u64::from(*path), 3);
                w.write_bits(u64::from(*class), 14);
                w.write_bits(u64::from(*world_zone_id), 15);
                w.write_bits(u64::from(*world_zone_id2), 14);
            }
            Self::Faction(faction) => {
                w.write_bits(8, 4);
                w.write_bits(u64::from(*faction), 14);
            }
        }
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(match r.read_bits(4)? {
            0 => Self::Level { bottom: r.read_bits(32)? as u32, top: r.read_bits(32)? as u32 },
            1 => Self::Race(r.read_bits(14)? as u16),
            2 => Self::Path(r.read_bits(3)? as u8),
            3 => Self::Class(r.read_bits(14)? as u16),
            4 => Self::Zone(r.read_bits(15)? as u16),
            5 => Self::Guild(r.read_wide_string()?),
            6 => Self::Player(r.read_wide_string()?),
            7 => Self::Combo {
                search: r.read_wide_string()?,
                race: r.read_bits(14)? as u16,
                path: r.read_bits(3)? as u8,
                class: r.read_bits(14)? as u16,
                world_zone_id: r.read_bits(15)? as u16,
                world_zone_id2: r.read_bits(14)? as u16,
            },
            8 => Self::Faction(r.read_bits(14)? as u16),
            _ => return Err(ReadError::InvalidValue("who parameter type")),
        })
    }
}

/// A `/who` search: criteria in groups, the criteria of a group all apply, a character matching any group is listed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientWhoRequest)]
pub struct ClientWhoRequest {
    pub parameters: Vec<WhoParameter>,
    /// Where each group but the last ends, counted from the first criterion (NexusForever's reading).
    pub parameter_group_counts: Vec<u32>,
}

/// A character in a `/who` list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct WhoPlayer {
    pub name: String,
    pub realm: String,
    pub level: u32,
    #[field(bits = 5)]
    pub race: u8,
    #[field(bits = 5)]
    pub class: u8,
    #[field(bits = 2)]
    pub sex: u8,
    #[field(bits = 14)]
    pub faction: u16,
    #[field(bits = 3)]
    pub path: u8,
    #[field(bits = 15)]
    pub zone: u16,
}

/// The answer to a `/who` search.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerWhoResponse)]
pub struct ServerWhoResponse {
    pub players: Vec<WhoPlayer>,
    /// [`who_result`].
    #[field(bits = 2)]
    pub result: u8,
}
