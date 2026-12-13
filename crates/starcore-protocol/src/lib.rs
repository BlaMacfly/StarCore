//! The WildStar 1.7.8.16042 game protocol, as spoken by NexusForever's auth and world servers.
//!
//! - [`bitstream`]: the LSB-first bit stream every message is written in;
//! - [`frame`]: `u32 size, u16 opcode, payload` frames and their Tokio codec;
//! - [`opcode`]: the opcodes of build 16042, with NexusForever's names;
//! - [`message`]: message traits, encryption wrappers;
//! - [`messages`]: the message definitions.
//!
//! Encodings are checked against bytes recorded from NexusForever's assemblies (`vectors/nexusforever-16042.json`).

pub mod bitstream;
pub mod frame;
pub mod guid;
pub mod message;
pub mod messages;
pub mod opcode;

pub use bitstream::{BitReader, BitWriter, ReadError};
pub use frame::{Frame, FrameCodec};
pub use guid::Guid;
pub use message::{ClientMessage, Packet, ServerMessage};
pub use opcode::Opcode;

/// Client build StarCore speaks with.
pub const CLIENT_BUILD: u32 = starcore_crypto::packet_crypt::CLIENT_BUILD;
