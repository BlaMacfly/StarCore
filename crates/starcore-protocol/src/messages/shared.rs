//! Messages common to the auth and world connections.

use crate::Field;
use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::message::{ServerMessage, ServerMessageRead};
use crate::opcode::Opcode;

/// First message of every game connection, sent unencrypted by the auth server (NexusForever's `ServerHello`).
/// Only `auth_version` and `auth_message` are used by the client.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerHello {
    pub auth_version: u32,
    pub realm_id: u32,
    pub realm_group_id: u32,
    pub realm_group_enum: u32,
    pub startup_time: u64,
    pub listen_port: u16,
    /// 5 bits. 3 on the auth server, 11 on the world server.
    pub connection_type: u8,
    pub auth_message: u32,
    pub process_id: u32,
    pub process_creation_time: u64,
    pub unused: u32,
}

impl ServerMessage for ServerHello {
    const OPCODE: Opcode = Opcode::ServerHello;

    fn write(&self, w: &mut BitWriter) {
        w.write_u32(self.auth_version);
        w.write_u32(self.realm_id);
        w.write_u32(self.realm_group_id);
        w.write_u32(self.realm_group_enum);
        w.write_u64(self.startup_time);
        w.write_u16(self.listen_port);
        w.write_bits(self.connection_type.into(), 5);
        w.write_u32(self.auth_message);
        w.write_u32(self.process_id);
        w.write_u64(self.process_creation_time);
        w.write_u32(self.unused);
    }
}

impl ServerMessageRead for ServerHello {
    const OPCODE: Opcode = Opcode::ServerHello;

    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(Self {
            auth_version: r.read_u32()?,
            realm_id: r.read_u32()?,
            realm_group_id: r.read_u32()?,
            realm_group_enum: r.read_u32()?,
            startup_time: r.read_u64()?,
            listen_port: r.read_u16()?,
            connection_type: r.read_bits(5)? as u8,
            auth_message: r.read_u32()?,
            process_id: r.read_u32()?,
            process_creation_time: r.read_u64()?,
            unused: r.read_u32()?,
        })
    }
}

/// A message shown by the client (realm messages, message of the day; NexusForever's `Network.Message.Model.Shared.Message`):
/// its texts, indexed by the client's language index (0 English, 1 German… as stored in `server_message.language`); the
/// client picks its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Field)]
pub struct RealmMessage {
    pub index: u32,
    #[field(count = 8)]
    pub messages: Vec<String>,
}

/// Reads NexusForever's `NetworkGuid` (Data1, Data2, Data3, Data4 in their Windows layout).
pub(crate) fn read_guid(r: &mut BitReader<'_>) -> Result<crate::Guid, ReadError> {
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(&r.read_u32()?.to_le_bytes());
    bytes[4..6].copy_from_slice(&r.read_u16()?.to_le_bytes());
    bytes[6..8].copy_from_slice(&r.read_u16()?.to_le_bytes());
    bytes[8..16].copy_from_slice(&r.read_bytes(8)?);
    Ok(crate::Guid(bytes))
}

pub(crate) fn write_guid(w: &mut BitWriter, guid: &crate::Guid) {
    w.write_bytes(&guid.0);
}
