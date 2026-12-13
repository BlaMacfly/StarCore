//! Game tables (`.tbl`, signature `DTBL`): the client's static game data, one file per table.
//!
//! Layout, little-endian:
//!
//! - a 96-byte header: signature, version, name length, record size, field count and offset, record count, total
//!   record size (records plus strings), record offset, max id, lookup offset;
//! - the table name (UTF-16), then, at `96 + field offset`, one 24-byte descriptor per field (name length and offset,
//!   data type), followed by the field names (UTF-16, starting at the next 16-byte boundary);
//! - at `96 + record offset`, fixed-size records, then the strings (NUL-terminated UTF-16) they point to.
//!
//! Inside a record, 32-bit fields (u32, f32, bool) are 4-byte aligned and 64-bit fields (u64, and strings, stored as a
//! 64-bit offset from the start of the records) are 8-byte aligned. This rule gives the record size of every one of
//! the client's 384 tables.
//!
//! NexusForever does not compute this layout: after a string it skips 4 bytes when the string's first half is zero
//! and the next field is not a string, except before a table's last field. In the 13 tables where a padded string is
//! followed by one last field (`BinkMovie`, `CharacterCustomizationSelection`, `ComponentRegion`, `Creature2ActionSet`,
//! `CurrencyType`, `ItemQuality`, `Language`, `LocalizedEnum`, `SoundUIContext`, `TradeskillTier`, `TutorialLayout`,
//! `WorldSky`, `WorldWaterType`) it therefore reads that last field 4 bytes early, usually as 0. StarCore reads the
//! actual value.
//!
//! The first column is the record id. Like NexusForever, StarCore builds its own id lookup and ignores the file's.

use crate::{DataError, read_u32, read_u64, read_wide_string};
use std::marker::PhantomData;
use std::path::Path;

const SIGNATURE: u32 = 0x4454_424C; // "DTBL"
const HEADER_SIZE: usize = 96;
const FIELD_SIZE: usize = 24;

/// Data type of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    U32,
    F32,
    /// Stored as a u32, true when not zero.
    Bool,
    U64,
    String,
}

impl FieldType {
    fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            3 => Self::U32,
            4 => Self::F32,
            11 => Self::Bool,
            20 => Self::U64,
            130 => Self::String,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Self::U32 | Self::F32 | Self::Bool => 4,
            Self::U64 | Self::String => 8,
        }
    }
}

/// A column of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub field_type: FieldType,
    /// Position inside a record.
    pub offset: usize,
}

/// A game table, held in memory.
#[derive(Debug, Clone)]
pub struct GameTable {
    name: String,
    fields: Vec<Field>,
    data: Vec<u8>,
    records_start: usize,
    record_size: usize,
    record_count: usize,
    /// `lookup[id]` is the index of the record with this id, plus one (0: none).
    lookup: Vec<u32>,
}

impl GameTable {
    /// Reads a table file.
    pub fn open(path: &Path) -> Result<Self, DataError> {
        let data = std::fs::read(path).map_err(|source| DataError::Io { path: path.into(), source })?;
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self::parse(&file, data)
    }

    /// Parses a table from its bytes; `file` names it in errors.
    pub fn parse(file: &str, data: Vec<u8>) -> Result<Self, DataError> {
        let error = |problem: &str| DataError::format(file, problem);
        let header = |index: usize| read_u64(&data, 8 + index * 8).ok_or_else(|| error("truncated header"));
        if read_u32(&data, 0) != Some(SIGNATURE) {
            return Err(error("not a game table (DTBL signature missing)"));
        }
        let to_usize = |value: u64| usize::try_from(value).map_err(|_| error("header value out of range"));
        let name_length = to_usize(header(0)?)?;
        let record_size = to_usize(header(2)?)?;
        let field_count = to_usize(header(3)?)?;
        let field_offset = to_usize(header(4)?)?;
        let record_count = to_usize(header(5)?)?;
        let total_record_size = to_usize(header(6)?)?;
        let record_offset = to_usize(header(7)?)?;
        let max_id = to_usize(header(8)?)?;

        let name = read_wide_string(&data, HEADER_SIZE)
            .map(|n| n.chars().take(name_length).collect::<String>().trim_end_matches('\0').to_string())
            .ok_or_else(|| error("truncated name"))?;

        let fields_start = HEADER_SIZE + field_offset;
        let names_start = HEADER_SIZE + (field_offset + field_count * FIELD_SIZE).next_multiple_of(16);
        let mut fields = Vec::with_capacity(field_count);
        let mut position = 0usize;
        let mut alignment = 4usize;
        for index in 0..field_count {
            let descriptor = fields_start + index * FIELD_SIZE;
            let name_offset = to_usize(read_u64(&data, descriptor + 8).ok_or_else(|| error("truncated fields"))?)?;
            let code = data.get(descriptor + 16..descriptor + 18).ok_or_else(|| error("truncated fields"))?;
            let field_type = FieldType::from_code(u16::from_le_bytes([code[0], code[1]]))
                .ok_or_else(|| error(&format!("unknown data type in field {index}")))?;
            let name = read_wide_string(&data, names_start + name_offset).ok_or_else(|| error("truncated names"))?;
            let size = field_type.size();
            position = position.next_multiple_of(size);
            alignment = alignment.max(size);
            fields.push(Field { name, field_type, offset: position });
            position += size;
        }
        if position.next_multiple_of(alignment) != record_size {
            return Err(error(&format!("record size {record_size} does not match its fields ({position})")));
        }
        if fields.first().map(|f| f.field_type) != Some(FieldType::U32) {
            return Err(error("the first column (id) is not a u32"));
        }
        let records_start = HEADER_SIZE + record_offset;
        let records_end = records_start + record_size * record_count;
        if data.len() < records_end || total_record_size < record_size * record_count {
            return Err(error("truncated records"));
        }

        let mut table = Self { name, fields, data, records_start, record_size, record_count, lookup: vec![0; max_id] };
        for index in 0..record_count {
            let id = table.row(index).id() as usize;
            if id >= table.lookup.len() {
                table.lookup.resize(id + 1, 0);
            }
            table.lookup[id] = u32::try_from(index + 1).map_err(|_| error("too many records"))?;
        }
        Ok(table)
    }

    /// The table's name, as stored in the file.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    /// Number of records.
    pub fn len(&self) -> usize {
        self.record_count
    }

    pub fn is_empty(&self) -> bool {
        self.record_count == 0
    }

    /// A typed handle on the column with this name, checked against `T`.
    pub fn column<T: Value>(&self, name: &str) -> Result<Column<T>, DataError> {
        let index = self
            .fields
            .iter()
            .position(|f| f.name == name)
            .ok_or_else(|| DataError::MissingColumn { table: self.name.clone(), column: name.into() })?;
        let field = &self.fields[index];
        if field.field_type != T::TYPE {
            return Err(DataError::ColumnType {
                table: self.name.clone(),
                column: name.into(),
                expected: T::TYPE,
                actual: field.field_type,
            });
        }
        Ok(Column { offset: field.offset, _value: PhantomData })
    }

    /// The record at `index` (file order). Panics if out of range.
    pub fn row(&self, index: usize) -> Row<'_> {
        assert!(index < self.record_count, "record {index} out of range");
        let start = self.records_start + index * self.record_size;
        Row { table: self, record: &self.data[start..start + self.record_size] }
    }

    /// The record with this id.
    pub fn get(&self, id: u32) -> Option<Row<'_>> {
        match self.lookup.get(id as usize).copied() {
            Some(index) if index > 0 => Some(self.row(index as usize - 1)),
            _ => None,
        }
    }

    /// All records, in file order.
    pub fn rows(&self) -> impl Iterator<Item = Row<'_>> {
        (0..self.record_count).map(|index| self.row(index))
    }

    fn string_at(&self, offset: u64) -> String {
        // String offsets count from the start of the records.
        usize::try_from(offset)
            .ok()
            .and_then(|offset| read_wide_string(&self.data, self.records_start.checked_add(offset)?))
            .unwrap_or_default()
    }
}

/// A column handle, obtained once with [`GameTable::column`] and used on every row.
#[derive(Debug)]
pub struct Column<T> {
    offset: usize,
    _value: PhantomData<fn() -> T>,
}

impl<T> Clone for Column<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Column<T> {}

/// One record of a table.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    table: &'a GameTable,
    record: &'a [u8],
}

impl Row<'_> {
    /// The record id (first column).
    pub fn id(&self) -> u32 {
        read_u32(self.record, 0).unwrap_or_default()
    }

    pub fn get<T: Value>(&self, column: Column<T>) -> T {
        T::read(self, column.offset)
    }
}

/// A value type a column can hold.
pub trait Value: Sized {
    const TYPE: FieldType;
    fn read(row: &Row<'_>, offset: usize) -> Self;
}

impl Value for u32 {
    const TYPE: FieldType = FieldType::U32;
    fn read(row: &Row<'_>, offset: usize) -> Self {
        read_u32(row.record, offset).unwrap_or_default()
    }
}

impl Value for f32 {
    const TYPE: FieldType = FieldType::F32;
    fn read(row: &Row<'_>, offset: usize) -> Self {
        f32::from_bits(read_u32(row.record, offset).unwrap_or_default())
    }
}

impl Value for bool {
    const TYPE: FieldType = FieldType::Bool;
    fn read(row: &Row<'_>, offset: usize) -> Self {
        read_u32(row.record, offset).unwrap_or_default() != 0
    }
}

impl Value for u64 {
    const TYPE: FieldType = FieldType::U64;
    fn read(row: &Row<'_>, offset: usize) -> Self {
        read_u64(row.record, offset).unwrap_or_default()
    }
}

impl Value for String {
    const TYPE: FieldType = FieldType::String;
    fn read(row: &Row<'_>, offset: usize) -> Self {
        row.table.string_at(read_u64(row.record, offset).unwrap_or_default())
    }
}
