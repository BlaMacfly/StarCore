//! Message traits, and the encryption and wrapping of game packets.
//!
//! On the wire a message is a frame whose payload is the message's bit stream. Most messages travel encrypted:
//!
//! - client → server: frame `ClientEncrypted` whose payload is `u32 length + 4` then the ciphertext; the plaintext is
//!   the inner packet, `u16 opcode` followed by the message. `ClientPacked` is the same without encryption.
//! - server → client: the inner packet (`opcode` + message, padded) is encrypted and sent in a `ServerAuthEncrypted`
//!   (auth server) or `ServerRealmEncrypted` (world server) frame, with the same `u32 length + 4` prefix.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::frame::Frame;
use crate::opcode::Opcode;
use starcore_crypto::PacketCrypt;

/// A message the client sends.
pub trait ClientMessage: Sized {
    const OPCODE: Opcode;
    fn read(reader: &mut BitReader<'_>) -> Result<Self, ReadError>;
}

/// A message the server sends.
pub trait ServerMessage {
    const OPCODE: Opcode;
    fn write(&self, writer: &mut BitWriter);
}

/// A message's payload: its bit stream, padded to a whole byte.
pub fn encode_payload<M: ServerMessage>(message: &M) -> Vec<u8> {
    let mut writer = BitWriter::new();
    message.write(&mut writer);
    writer.finish()
}

/// A message in its own unencrypted frame (e.g. `ServerHello` on the auth server).
pub fn plain_frame<M: ServerMessage>(message: &M) -> Frame {
    Frame::new(M::OPCODE as u16, encode_payload(message))
}

/// The inner packet of an encrypted message: `u16 opcode` then the message, padded.
pub fn inner_packet<M: ServerMessage>(message: &M) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_u16(M::OPCODE as u16);
    message.write(&mut writer);
    writer.finish()
}

/// A message encrypted with `crypt` inside a `wrapper` frame (`ServerAuthEncrypted` or `ServerRealmEncrypted`).
pub fn encrypted_frame<M: ServerMessage>(message: &M, crypt: &PacketCrypt, wrapper: Opcode) -> Frame {
    wrap(wrapper, &crypt.encrypt(&inner_packet(message)))
}

/// A wrapper frame (`u32 length + 4`, then the data).
pub fn wrap(wrapper: Opcode, data: &[u8]) -> Frame {
    let mut payload = Vec::with_capacity(data.len() + 4);
    payload.extend_from_slice(&(data.len() as u32 + 4).to_le_bytes());
    payload.extend_from_slice(data);
    Frame::new(wrapper as u16, payload)
}

/// A client packet once unwrapped: the inner opcode (possibly unknown) and its payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub opcode: u16,
    pub payload: Vec<u8>,
    /// Whether the packet arrived encrypted.
    pub encrypted: bool,
}

impl Packet {
    /// The opcode, if StarCore knows it.
    pub fn known_opcode(&self) -> Option<Opcode> {
        Opcode::from_u16(self.opcode)
    }

    /// Reads the payload as message `M`. Returns the message and the number of payload bytes it left unread
    /// (NexusForever tolerates and logs those).
    pub fn decode<M: ClientMessage>(&self) -> Result<(M, usize), ReadError> {
        if self.opcode != M::OPCODE as u16 {
            return Err(ReadError::InvalidValue("opcode does not match the message type"));
        }
        let mut reader = BitReader::new(&self.payload);
        let message = M::read(&mut reader)?;
        Ok((message, reader.bytes_remaining()))
    }
}

/// How deeply wrappers may nest (`ClientPacked` around `ClientEncrypted`…) before the packet is rejected.
const MAX_WRAPPING_DEPTH: usize = 4;

/// Unwraps `ClientEncrypted` and `ClientPacked` frames down to the actual message, decrypting with `crypt`.
pub fn unwrap_client_frame(frame: &Frame, crypt: &PacketCrypt) -> Result<Packet, ReadError> {
    let mut packet = Packet { opcode: frame.opcode, payload: frame.payload.to_vec(), encrypted: false };
    for _ in 0..MAX_WRAPPING_DEPTH {
        let encrypted = packet.opcode == Opcode::ClientEncrypted as u16;
        if !encrypted && packet.opcode != Opcode::ClientPacked as u16 {
            return Ok(packet);
        }
        let mut reader = BitReader::new(&packet.payload);
        let length = reader.read_u32()? as usize;
        let length = length.checked_sub(4).ok_or(ReadError::InvalidValue("wrapper length below 4"))?;
        let data = reader.read_bytes(length)?;
        let inner = if encrypted { crypt.decrypt(&data) } else { data };
        if inner.len() < 2 {
            return Err(ReadError::UnexpectedEnd);
        }
        packet = Packet {
            opcode: u16::from_le_bytes([inner[0], inner[1]]),
            payload: inner[2..].to_vec(),
            encrypted: packet.encrypted || encrypted,
        };
    }
    Err(ReadError::InvalidValue("too many nested wrappers"))
}

/// Client side of [`unwrap_client_frame`]: encrypts a client message into a `ClientEncrypted` frame
/// (used by StarCore's test client).
pub fn encrypt_client_message<M: ClientMessageWrite>(message: &M, crypt: &PacketCrypt) -> Frame {
    let mut writer = BitWriter::new();
    writer.write_u16(M::OPCODE as u16);
    message.write(&mut writer);
    wrap(Opcode::ClientEncrypted, &crypt.encrypt(&writer.finish()))
}

/// Unwraps a server frame encrypted in a `ServerAuthEncrypted`/`ServerRealmEncrypted` wrapper, or returns a plain
/// frame as is (used by StarCore's test client).
pub fn unwrap_server_frame(frame: &Frame, crypt: &PacketCrypt) -> Result<Packet, ReadError> {
    let wrapped =
        frame.opcode == Opcode::ServerAuthEncrypted as u16 || frame.opcode == Opcode::ServerRealmEncrypted as u16;
    if !wrapped {
        return Ok(Packet { opcode: frame.opcode, payload: frame.payload.to_vec(), encrypted: false });
    }
    let mut reader = BitReader::new(&frame.payload);
    let length = (reader.read_u32()? as usize).checked_sub(4).ok_or(ReadError::InvalidValue("wrapper length"))?;
    let inner = crypt.decrypt(&reader.read_bytes(length)?);
    if inner.len() < 2 {
        return Err(ReadError::UnexpectedEnd);
    }
    Ok(Packet { opcode: u16::from_le_bytes([inner[0], inner[1]]), payload: inner[2..].to_vec(), encrypted: true })
}

/// Writing side of a client message (only the test client needs it).
pub trait ClientMessageWrite {
    const OPCODE: Opcode;
    fn write(&self, writer: &mut BitWriter);
}

/// Reading side of a server message (only the test client needs it).
pub trait ServerMessageRead: Sized {
    const OPCODE: Opcode;
    fn read(reader: &mut BitReader<'_>) -> Result<Self, ReadError>;
}

impl Packet {
    /// Reads the payload as server message `M` (test client side).
    pub fn decode_server<M: ServerMessageRead>(&self) -> Result<M, ReadError> {
        if self.opcode != M::OPCODE as u16 {
            return Err(ReadError::InvalidValue("opcode does not match the message type"));
        }
        M::read(&mut BitReader::new(&self.payload))
    }
}
