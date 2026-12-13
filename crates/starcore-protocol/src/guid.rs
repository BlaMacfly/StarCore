//! Windows GUIDs as the client sends them (NexusForever's `NetworkGuid`) and as .NET formats them.

use std::fmt;
use std::str::FromStr;

/// A GUID in its Windows memory layout: `Data1` (u32), `Data2` (u16), `Data3` (u16) little-endian, then 8 bytes.
/// These 16 bytes are both what the client writes in packets and what .NET's `Guid.ToByteArray()` returns.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Guid(pub [u8; 16]);

impl Guid {
    /// Upper-case hex of the 16 bytes: the format of `account.gameToken` (`Convert.ToHexString(guid.ToByteArray())`).
    pub fn to_hex(&self) -> String {
        hex::encode_upper(self.0)
    }

    fn data1(&self) -> u32 {
        u32::from_le_bytes([self.0[0], self.0[1], self.0[2], self.0[3]])
    }

    fn data2(&self) -> u16 {
        u16::from_le_bytes([self.0[4], self.0[5]])
    }

    fn data3(&self) -> u16 {
        u16::from_le_bytes([self.0[6], self.0[7]])
    }
}

/// .NET's `Guid.ToString()`: `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`, lower case. This is what the STS server sends to
/// the client as game token.
impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.data1(),
            self.data2(),
            self.data3(),
            b[8],
            b[9],
            b[10],
            b[11],
            b[12],
            b[13],
            b[14],
            b[15]
        )
    }
}

impl fmt::Debug for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Guid({self})")
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid GUID string")]
pub struct GuidParseError;

impl FromStr for Guid {
    type Err = GuidParseError;

    /// Parses the `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` form (either case).
    fn from_str(s: &str) -> Result<Self, GuidParseError> {
        let parts: Vec<&str> = s.split('-').collect();
        let lengths = [8, 4, 4, 4, 12];
        if parts.len() != 5 || parts.iter().zip(lengths).any(|(p, l)| p.len() != l) {
            return Err(GuidParseError);
        }
        let data1 = u32::from_str_radix(parts[0], 16).map_err(|_| GuidParseError)?;
        let data2 = u16::from_str_radix(parts[1], 16).map_err(|_| GuidParseError)?;
        let data3 = u16::from_str_radix(parts[2], 16).map_err(|_| GuidParseError)?;
        let tail = hex::decode(format!("{}{}", parts[3], parts[4])).map_err(|_| GuidParseError)?;
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&data1.to_le_bytes());
        bytes[4..6].copy_from_slice(&data2.to_le_bytes());
        bytes[6..8].copy_from_slice(&data3.to_le_bytes());
        bytes[8..16].copy_from_slice(&tail);
        Ok(Self(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotnet_string_and_hex() {
        // new Guid(bytes) with bytes = 0x00, 0x01, … 0x0F
        let guid = Guid(std::array::from_fn(|i| i as u8));
        assert_eq!(guid.to_string(), "03020100-0504-0706-0809-0a0b0c0d0e0f");
        assert_eq!(guid.to_hex(), "000102030405060708090A0B0C0D0E0F");
        assert_eq!("03020100-0504-0706-0809-0A0B0C0D0E0F".parse::<Guid>().unwrap(), guid);
        assert!("not-a-guid".parse::<Guid>().is_err());
    }
}
