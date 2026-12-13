//! Messages of the world server (port 24000), from NexusForever's `NexusForever.Network.World`.
//! Only the handshake exists so far; the rest arrives with phase 2.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::message::{ClientMessage, ClientMessageWrite};
use crate::opcode::Opcode;

/// First message of the client on the world server: the session key issued by the auth server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientHelloRealm {
    pub account_id: u32,
    pub session_key: [u8; 16],
    pub unused: u64,
    /// The account email.
    pub account: String,
    /// Always 3.
    pub always_3: u32,
}

impl ClientMessage for ClientHelloRealm {
    const OPCODE: Opcode = Opcode::ClientHelloRealm;

    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(Self {
            account_id: r.read_u32()?,
            session_key: r.read_bytes(16)?.try_into().map_err(|_| ReadError::UnexpectedEnd)?,
            unused: r.read_u64()?,
            account: r.read_wide_string()?,
            always_3: r.read_u32()?,
        })
    }
}

impl ClientMessageWrite for ClientHelloRealm {
    const OPCODE: Opcode = Opcode::ClientHelloRealm;

    fn write(&self, w: &mut BitWriter) {
        w.write_u32(self.account_id);
        w.write_bytes(&self.session_key);
        w.write_u64(self.unused);
        w.write_wide_string(&self.account);
        w.write_u32(self.always_3);
    }
}
