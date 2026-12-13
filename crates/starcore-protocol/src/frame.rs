//! Framing of the game connections (auth 23115, world 24000): `u32 size`, `u16 opcode`, payload.
//!
//! `size` is little-endian and counts the whole frame, its own 4 bytes included. NexusForever truncates the size of the
//! frames it sends to 16 bits (`ServerGamePacket`), which only matters above 64 KiB; StarCore writes the real size.

use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

/// Bytes before the payload: size and opcode.
pub const HEADER_SIZE: usize = 6;
/// Largest frame accepted from a client by default. The client's messages are small; this bounds memory use.
pub const DEFAULT_MAX_FRAME_SIZE: usize = 256 * 1024;

/// One frame: its raw opcode (possibly unknown to StarCore) and payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub opcode: u16,
    pub payload: Bytes,
}

impl Frame {
    pub fn new(opcode: u16, payload: impl Into<Bytes>) -> Self {
        Self { opcode, payload: payload.into() }
    }

    /// The frame as sent on the wire.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = BytesMut::with_capacity(HEADER_SIZE + self.payload.len());
        write_frame(self, &mut out);
        out.to_vec()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame size {0} is out of range")]
    InvalidSize(usize),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Tokio codec for game frames.
#[derive(Debug, Clone)]
pub struct FrameCodec {
    max_frame_size: usize,
}

impl FrameCodec {
    pub fn new(max_frame_size: usize) -> Self {
        Self { max_frame_size }
    }
}

impl Default for FrameCodec {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_FRAME_SIZE)
    }
}

impl Decoder for FrameCodec {
    type Item = Frame;
    type Error = FrameError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Frame>, FrameError> {
        if src.len() < 4 {
            return Ok(None);
        }
        let size = u32::from_le_bytes([src[0], src[1], src[2], src[3]]) as usize;
        if size < HEADER_SIZE || size > self.max_frame_size {
            return Err(FrameError::InvalidSize(size));
        }
        if src.len() < size {
            src.reserve(size - src.len());
            return Ok(None);
        }
        let mut frame = src.split_to(size);
        frame.advance(4);
        let opcode = frame.get_u16_le();
        Ok(Some(Frame { opcode, payload: frame.freeze() }))
    }
}

impl Encoder<Frame> for FrameCodec {
    type Error = FrameError;

    fn encode(&mut self, frame: Frame, dst: &mut BytesMut) -> Result<(), FrameError> {
        write_frame(&frame, dst);
        Ok(())
    }
}

fn write_frame(frame: &Frame, dst: &mut BytesMut) {
    dst.reserve(HEADER_SIZE + frame.payload.len());
    dst.put_u32_le((HEADER_SIZE + frame.payload.len()) as u32);
    dst.put_u16_le(frame.opcode);
    dst.put_slice(&frame.payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_fragmented_and_coalesced_frames() {
        let a = Frame::new(0x0003, vec![1, 2, 3]).to_bytes();
        let b = Frame::new(0x0244, vec![]).to_bytes();
        let mut stream: Vec<u8> = a.clone();
        stream.extend_from_slice(&b);

        let mut codec = FrameCodec::default();
        let mut buffer = BytesMut::new();
        let mut frames = Vec::new();
        for byte in stream {
            buffer.put_u8(byte);
            while let Some(frame) = codec.decode(&mut buffer).unwrap() {
                frames.push(frame);
            }
        }
        assert_eq!(frames, [Frame::new(0x0003, vec![1, 2, 3]), Frame::new(0x0244, vec![])]);
    }

    #[test]
    fn rejects_bad_sizes() {
        let mut codec = FrameCodec::new(64);
        assert!(codec.decode(&mut BytesMut::from(&[5u8, 0, 0, 0, 0, 0][..])).is_err());
        assert!(codec.decode(&mut BytesMut::from(&[65u8, 0, 0, 0][..])).is_err());
    }
}
