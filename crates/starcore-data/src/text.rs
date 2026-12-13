//! Text tables (`.bin`, signature `XETL`): the client's localised strings, one file per language (`en-US.bin`,
//! `de-DE.bin`, `fr-FR.bin`). Game tables refer to them by id (`localizedTextId…` columns).
//!
//! Layout, little-endian: a 96-byte header (signature, version, language, names, record count and offset, string table
//! length in UTF-16 units and offset), records `{u32 id, u32 offset}` sorted by id, the offset counting UTF-16 units
//! into the string table of NUL-terminated strings.

use crate::{DataError, read_u32, read_u64, read_wide_string};
use std::path::Path;

const SIGNATURE: u32 = 0x4C54_4558; // "XETL"
const HEADER_SIZE: usize = 96;

#[derive(Debug, Clone)]
pub struct TextTable {
    language: u32,
    /// Sorted by id.
    entries: Vec<(u32, String)>,
}

impl TextTable {
    pub fn open(path: &Path) -> Result<Self, DataError> {
        let data = std::fs::read(path).map_err(|source| DataError::Io { path: path.into(), source })?;
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self::parse(&file, &data)
    }

    pub fn parse(file: &str, data: &[u8]) -> Result<Self, DataError> {
        let error = |problem: &str| DataError::format(file, problem);
        if read_u32(data, 0) != Some(SIGNATURE) {
            return Err(error("not a text table (XETL signature missing)"));
        }
        let language = read_u32(data, 8).ok_or_else(|| error("truncated header"))?;
        let header = |offset: usize| {
            read_u64(data, offset)
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| error("truncated header"))
        };
        let record_count = header(64)?;
        let record_offset = header(72)?;
        let string_offset = header(88)?;
        let strings = HEADER_SIZE + string_offset;

        let mut entries = Vec::with_capacity(record_count);
        for index in 0..record_count {
            let record = HEADER_SIZE + record_offset + index * 8;
            let id = read_u32(data, record).ok_or_else(|| error("truncated records"))?;
            let offset = read_u32(data, record + 4).ok_or_else(|| error("truncated records"))? as usize;
            let text = read_wide_string(data, strings + offset * 2).ok_or_else(|| error("string out of range"))?;
            entries.push((id, text));
        }
        entries.sort_by_key(|(id, _)| *id);
        Ok(Self { language, entries })
    }

    /// The language code in the header (the client's own numbering).
    pub fn language(&self) -> u32 {
        self.language
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: u32) -> Option<&str> {
        self.entries.binary_search_by_key(&id, |(entry, _)| *entry).ok().map(|index| self.entries[index].1.as_str())
    }
}
