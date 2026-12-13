//! Readers for the game data StarCore takes from the WildStar client, as extracted by NexusForever's tools (StarHome
//! keeps them in `Server/Data`): game tables (`tbl/*.tbl`), text tables (`tbl/<language>.bin`) and base maps
//! (`map/*.nfmap`).
//!
//! These files come from the user's own client and are never distributed with StarCore.

mod error;
pub mod map;
pub mod table;
pub mod text;

pub use error::DataError;
pub use map::MapFile;
pub use table::{Column, FieldType, GameTable, Row};
pub use text::TextTable;

/// A little-endian reader over a byte slice, with bounds checks.
pub(crate) fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}

pub(crate) fn read_u64(data: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(offset..offset.checked_add(8)?)?.try_into().ok()?))
}

/// A NUL-terminated UTF-16LE string starting at `offset` (the end of `data` also ends it).
pub(crate) fn read_wide_string(data: &[u8], offset: usize) -> Option<String> {
    let units: Vec<u16> = data
        .get(offset..)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&unit| unit != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}
