//! The bit stream every game message is written in (NexusForever's `GamePacketWriter` / `GamePacketReader`).
//!
//! Values are written least significant bit first, and bits fill each byte from its least significant bit. Fields of
//! any width follow each other without realignment (byte arrays and strings included); only the end of a message is
//! padded to a whole byte ([`BitWriter::finish`]). Because the stream is little-endian at the bit level, a 32-bit value
//! written at a byte boundary is simply its little-endian bytes.

/// Errors raised while reading a message.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ReadError {
    #[error("unexpected end of message")]
    UnexpectedEnd,
    #[error("invalid value: {0}")]
    InvalidValue(&'static str),
}

/// Writes a bit stream into a byte vector.
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    bit_position: u8,
    bit_value: u8,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes one bit.
    pub fn write_bool(&mut self, value: bool) {
        if value {
            self.bit_value |= 1 << self.bit_position;
        }
        self.bit_position += 1;
        if self.bit_position == 8 {
            self.flush_bits();
        }
    }

    /// Writes the `bits` least significant bits of `value`, least significant first. Higher bits are ignored, as in
    /// NexusForever (where a value too large for its field is silently truncated).
    pub fn write_bits(&mut self, value: u64, bits: u32) {
        assert!(bits <= 64, "a field is at most 64 bits wide");
        for i in 0..bits {
            self.write_bool((value >> i) & 1 != 0);
        }
    }

    pub fn write_u8(&mut self, value: u8) {
        self.write_bits(value.into(), 8);
    }

    pub fn write_u16(&mut self, value: u16) {
        self.write_bits(value.into(), 16);
    }

    pub fn write_u32(&mut self, value: u32) {
        self.write_bits(value.into(), 32);
    }

    pub fn write_u64(&mut self, value: u64) {
        self.write_bits(value, 64);
    }

    pub fn write_i32(&mut self, value: i32) {
        self.write_bits(u64::from(value as u32), 32);
    }

    pub fn write_f32(&mut self, value: f32) {
        self.write_bits(value.to_bits().into(), 32);
    }

    pub fn write_f64(&mut self, value: f64) {
        self.write_bits(value.to_bits(), 64);
    }

    /// Writes raw bytes, continuing the bit stream (no realignment).
    pub fn write_bytes(&mut self, data: &[u8]) {
        if self.bit_position == 0 {
            self.bytes.extend_from_slice(data);
        } else {
            for &byte in data {
                self.write_bits(byte.into(), 8);
            }
        }
    }

    /// `WriteString`: 1 bit "extended", the length in 7 or 15 bits, then ASCII bytes (non-ASCII characters become
    /// `?`, like .NET's `Encoding.ASCII`).
    pub fn write_string(&mut self, value: &str) {
        let data: Vec<u8> = value.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect();
        self.write_length(data.len());
        self.write_bytes(&data);
    }

    /// `WriteStringWide`: like [`BitWriter::write_string`] with the length counted in UTF-16 units, then UTF-16LE.
    pub fn write_wide_string(&mut self, value: &str) {
        let units: Vec<u16> = value.encode_utf16().collect();
        self.write_length(units.len());
        for unit in units {
            self.write_u16(unit);
        }
    }

    /// `WriteStringFixed`: u16 length in UTF-16 units including a terminating NUL, then UTF-16LE with the NUL.
    pub fn write_fixed_wide_string(&mut self, value: &str) {
        let units: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        self.write_bits(units.len() as u64, 16);
        for unit in units {
            self.write_u16(unit);
        }
    }

    fn write_length(&mut self, length: usize) {
        debug_assert!(length <= 0x7FFF, "string too long for its 15-bit length");
        let extended = length > 0x7F;
        self.write_bool(extended);
        self.write_bits(length as u64, if extended { 15 } else { 7 });
    }

    /// `WritePackedFloat`: a 16-bit half-precision encoding (NexusForever's conversion, rounding included).
    pub fn write_packed_f32(&mut self, value: f32) {
        self.write_u16(pack_f32(value));
    }

    /// Writes the pending bits, padded with zeros to a whole byte.
    pub fn flush_bits(&mut self) {
        if self.bit_position == 0 {
            return;
        }
        self.bytes.push(self.bit_value);
        self.bit_position = 0;
        self.bit_value = 0;
    }

    /// Number of whole bytes written so far (pending bits excluded).
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty() && self.bit_position == 0
    }

    /// Pads the last byte and returns the stream.
    pub fn finish(mut self) -> Vec<u8> {
        self.flush_bits();
        self.bytes
    }
}

/// Reads a bit stream written by [`BitWriter`] (or by the client).
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    position: usize,
    bit_position: u8,
    bit_value: u8,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0, bit_position: 8, bit_value: 0 }
    }

    pub fn read_bool(&mut self) -> Result<bool, ReadError> {
        if self.bit_position >= 7 {
            let byte = *self.data.get(self.position).ok_or(ReadError::UnexpectedEnd)?;
            self.position += 1;
            self.bit_value = byte;
            self.bit_position = 0;
        } else {
            self.bit_position += 1;
        }
        Ok((self.bit_value >> self.bit_position) & 1 != 0)
    }

    /// Reads a `bits`-wide value, least significant bit first.
    pub fn read_bits(&mut self, bits: u32) -> Result<u64, ReadError> {
        assert!(bits <= 64, "a field is at most 64 bits wide");
        let mut value = 0u64;
        for i in 0..bits {
            if self.read_bool()? {
                value |= 1 << i;
            }
        }
        Ok(value)
    }

    pub fn read_u8(&mut self) -> Result<u8, ReadError> {
        Ok(self.read_bits(8)? as u8)
    }

    pub fn read_u16(&mut self) -> Result<u16, ReadError> {
        Ok(self.read_bits(16)? as u16)
    }

    pub fn read_u32(&mut self) -> Result<u32, ReadError> {
        Ok(self.read_bits(32)? as u32)
    }

    pub fn read_u64(&mut self) -> Result<u64, ReadError> {
        self.read_bits(64)
    }

    pub fn read_i32(&mut self) -> Result<i32, ReadError> {
        Ok(self.read_bits(32)? as u32 as i32)
    }

    pub fn read_f32(&mut self) -> Result<f32, ReadError> {
        Ok(f32::from_bits(self.read_bits(32)? as u32))
    }

    pub fn read_f64(&mut self) -> Result<f64, ReadError> {
        Ok(f64::from_bits(self.read_bits(64)?))
    }

    /// Reads `length` bytes, continuing the bit stream.
    pub fn read_bytes(&mut self, length: usize) -> Result<Vec<u8>, ReadError> {
        if length > self.bytes_remaining() + 1 {
            return Err(ReadError::UnexpectedEnd);
        }
        (0..length).map(|_| self.read_u8()).collect()
    }

    /// `ReadString` (ASCII; bytes above 0x7F become `?`, like .NET's `Encoding.ASCII`).
    pub fn read_string(&mut self) -> Result<String, ReadError> {
        let length = self.read_length()?;
        let data = self.read_bytes(length)?;
        Ok(data.into_iter().map(|b| if b.is_ascii() { b as char } else { '?' }).collect())
    }

    /// `ReadWideString` (UTF-16LE; invalid sequences are replaced, like .NET's `Encoding.Unicode`).
    pub fn read_wide_string(&mut self) -> Result<String, ReadError> {
        let length = self.read_length()?;
        let units = (0..length).map(|_| self.read_u16()).collect::<Result<Vec<u16>, _>>()?;
        Ok(String::from_utf16_lossy(&units))
    }

    /// `ReadWideStringFixed`: u16 length in UTF-16 units including the terminating NUL, which is dropped.
    pub fn read_fixed_wide_string(&mut self) -> Result<String, ReadError> {
        let length = self.read_u16()? as usize;
        if length == 0 {
            return Err(ReadError::InvalidValue("fixed string without its terminating NUL"));
        }
        let units = (0..length).map(|_| self.read_u16()).collect::<Result<Vec<u16>, _>>()?;
        Ok(String::from_utf16_lossy(&units[..length - 1]))
    }

    fn read_length(&mut self) -> Result<usize, ReadError> {
        let extended = self.read_bool()?;
        Ok(self.read_bits(if extended { 15 } else { 7 })? as usize)
    }

    pub fn read_packed_f32(&mut self) -> Result<f32, ReadError> {
        Ok(unpack_f32(self.read_u16()?))
    }

    /// `ResetBits`: discards the rest of the current byte, so that the next read starts on a byte boundary.
    pub fn reset_bits(&mut self) {
        if self.bit_position <= 7 {
            self.bit_position = 8;
            self.bit_value = 0;
        }
    }

    /// Bytes not yet loaded into the bit buffer (NexusForever's `BytesRemaining`).
    pub fn bytes_remaining(&self) -> usize {
        self.data.len() - self.position
    }
}

/// NexusForever's `PackFloat` (float → 16-bit half).
pub fn pack_f32(value: f32) -> u16 {
    let v1 = value.to_bits();
    let v2 = v1 & 0x7FFF_FFFF;
    let v3 = (v1 >> 16) & 0x8000;
    if v2 < 0x3380_0000 {
        return v3 as u16;
    }
    if v2 <= 0x387F_EFFF {
        let shift = 113 - (v2 >> 23);
        return (v3 | ((((v1 & 0x7F_FFFF) | 0x80_0000) >> shift) + 4096) >> 13) as u16;
    }
    if v2 > 0x47FF_EFFF {
        return (v3 | 0x43FF) as u16;
    }
    (v3 | ((v2 - 0x37FF_F000) >> 13)) as u16
}

/// NexusForever's `UnpackFloat` (16-bit half → float).
pub fn unpack_f32(packed: u16) -> f32 {
    let packed = u32::from(packed);
    let v3 = packed & 0x7FFF;
    let v4 = (packed & 0x8000) << 16;
    if v3 & 0x7C00 != 0 {
        return f32::from_bits(v4 | ((v3 + 0x1C000) << 13));
    }
    if v3 & 0x3FF == 0 {
        return f32::from_bits(v4 | v3);
    }
    let mut v6 = (v3 & 0x3FF) << 13;
    let mut exponent = 113u32;
    while v6 <= 0x7F_FFFF {
        v6 *= 2;
        exponent -= 1;
    }
    f32::from_bits(v4 | (exponent << 23) | (v6 & 0x7F_FFFF))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_of_odd_widths() {
        let mut w = BitWriter::new();
        w.write_bool(true);
        w.write_bits(5, 3);
        w.write_bits(0x1234, 13);
        w.write_u8(0xAB);
        w.write_wide_string("héllo");
        w.write_bits(0x1F_FFFF, 21);
        w.write_string("abc");
        w.write_fixed_wide_string("x@y.z");
        let bytes = w.finish();

        let mut r = BitReader::new(&bytes);
        assert!(r.read_bool().unwrap());
        assert_eq!(r.read_bits(3).unwrap(), 5);
        assert_eq!(r.read_bits(13).unwrap(), 0x1234);
        assert_eq!(r.read_u8().unwrap(), 0xAB);
        assert_eq!(r.read_wide_string().unwrap(), "héllo");
        assert_eq!(r.read_bits(21).unwrap(), 0x1F_FFFF);
        assert_eq!(r.read_string().unwrap(), "abc");
        assert_eq!(r.read_fixed_wide_string().unwrap(), "x@y.z");
        assert_eq!(r.bytes_remaining(), 0);
    }

    #[test]
    fn reading_past_the_end_fails() {
        let mut r = BitReader::new(&[0xFF]);
        assert_eq!(r.read_bits(8).unwrap(), 0xFF);
        assert_eq!(r.read_bool(), Err(ReadError::UnexpectedEnd));
        assert_eq!(BitReader::new(&[1, 2]).read_bytes(5), Err(ReadError::UnexpectedEnd));
    }

    #[test]
    fn reset_bits_realigns() {
        let mut r = BitReader::new(&[0b0000_0001, 0x42]);
        assert!(r.read_bool().unwrap());
        r.reset_bits();
        assert_eq!(r.read_u8().unwrap(), 0x42);
    }

    #[test]
    fn aligned_bytes_fast_path_matches_bitwise_path() {
        let mut aligned = BitWriter::new();
        aligned.write_bytes(&[1, 2, 3]);
        let mut unaligned = BitWriter::new();
        unaligned.write_bool(false);
        unaligned.write_bytes(&[1, 2, 3]);
        assert_eq!(aligned.finish(), [1, 2, 3]);
        assert_eq!(unaligned.finish(), [2, 4, 6, 0]);
    }
}
