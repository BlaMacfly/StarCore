//! Tables built in memory with the client's layout (no game data needed).

use starcore_data::{DataError, GameTable, TextTable};

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// Builds a `.tbl` file. `fields`: (name, data type code); `records`: raw record bytes, `record_size` each;
/// `strings`: the string block, whose offsets count from the start of the records.
fn table(
    name: &str,
    fields: &[(&str, u16)],
    record_size: usize,
    records: &[Vec<u8>],
    strings: &[u8],
    max_id: u64,
) -> Vec<u8> {
    let name_bytes = wide(name);
    let field_offset = name_bytes.len().next_multiple_of(16);
    let mut names = Vec::new();
    let mut descriptors = Vec::new();
    for (field, code) in fields {
        let field_name = wide(field);
        descriptors.extend_from_slice(&((field_name.len() / 2) as u64).to_le_bytes());
        descriptors.extend_from_slice(&(names.len() as u64).to_le_bytes());
        descriptors.extend_from_slice(&code.to_le_bytes());
        descriptors.extend_from_slice(&[0; 6]);
        names.extend_from_slice(&field_name);
    }
    let names_offset = (field_offset + descriptors.len()).next_multiple_of(16);
    let record_offset = (names_offset + names.len()).next_multiple_of(16);
    let records_size = record_size * records.len();

    let mut out = Vec::new();
    out.extend_from_slice(b"LBTD");
    out.extend_from_slice(&0u32.to_le_bytes());
    for value in [
        (name_bytes.len() / 2) as u64,
        0,
        record_size as u64,
        fields.len() as u64,
        field_offset as u64,
        records.len() as u64,
        (records_size + strings.len()) as u64,
        record_offset as u64,
        max_id,
        0,
        0,
    ] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    let mut body = vec![0u8; record_offset];
    body[..name_bytes.len()].copy_from_slice(&name_bytes);
    body[field_offset..field_offset + descriptors.len()].copy_from_slice(&descriptors);
    body[names_offset..names_offset + names.len()].copy_from_slice(&names);
    for record in records {
        assert_eq!(record.len(), record_size);
        body.extend_from_slice(record);
    }
    body.extend_from_slice(strings);
    out.extend_from_slice(&body);
    out
}

#[test]
fn reads_columns_with_alignment() {
    // id u32 @0, (padding), label string @8, count u32 @16, scale f32 @20, flag bool @24, (padding), big u64 @32.
    let fields = [("ID", 3), ("label", 130), ("count", 3), ("scale", 4), ("flag", 11), ("big", 20)];
    let record_size = 40;
    let strings = [wide("first"), wide("second")].concat();
    let records_size = record_size * 2;
    let record = |id: u32, string: usize, count: u32, flag: u32| {
        let mut r = vec![0u8; record_size];
        r[0..4].copy_from_slice(&id.to_le_bytes());
        r[8..16].copy_from_slice(&((records_size + string) as u64).to_le_bytes());
        r[16..20].copy_from_slice(&count.to_le_bytes());
        r[20..24].copy_from_slice(&1.5f32.to_le_bytes());
        r[24..28].copy_from_slice(&flag.to_le_bytes());
        r[32..40].copy_from_slice(&(u64::from(id) << 40).to_le_bytes());
        r
    };
    let records = [record(7, 0, 70, 1), record(3, wide("first").len(), 30, 0)];
    let data = table("Sample", &fields, record_size, &records, &strings, 8);
    let table = GameTable::parse("Sample.tbl", data).unwrap();

    assert_eq!((table.name(), table.len()), ("Sample", 2));
    let label = table.column::<String>("label").unwrap();
    let count = table.column::<u32>("count").unwrap();
    let scale = table.column::<f32>("scale").unwrap();
    let flag = table.column::<bool>("flag").unwrap();
    let big = table.column::<u64>("big").unwrap();
    let row = table.get(7).unwrap();
    assert_eq!((row.get(label), row.get(count), row.get(scale), row.get(flag)), ("first".into(), 70, 1.5, true));
    assert_eq!(row.get(big), 7 << 40);
    let row = table.get(3).unwrap();
    assert_eq!((row.get(label).as_str(), row.get(count), row.get(flag)), ("second", 30, false));
    assert!(table.get(5).is_none() && table.get(1000).is_none());
    assert_eq!(table.rows().map(|r| r.id()).collect::<Vec<_>>(), [7, 3]);

    assert!(matches!(table.column::<u32>("label"), Err(DataError::ColumnType { .. })));
    assert!(matches!(table.column::<u32>("missing"), Err(DataError::MissingColumn { .. })));
}

#[test]
fn padded_string_before_the_last_field() {
    // The case NexusForever misreads: id u32 @0, (padding), name string @8, value u32 @16 (last field).
    let fields = [("ID", 3), ("name", 130), ("value", 3)];
    let mut record = vec![0u8; 24];
    record[0..4].copy_from_slice(&1u32.to_le_bytes());
    record[8..16].copy_from_slice(&24u64.to_le_bytes());
    record[16..20].copy_from_slice(&42u32.to_le_bytes());
    let data = table("Quirk", &fields, 24, &[record], &wide("x"), 2);
    let table = GameTable::parse("Quirk.tbl", data).unwrap();
    let value = table.column::<u32>("value").unwrap();
    assert_eq!(table.get(1).unwrap().get(value), 42);
}

#[test]
fn rejects_bad_files() {
    assert!(GameTable::parse("x.tbl", b"nope".to_vec()).is_err());
    let fields = [("ID", 3), ("value", 3)];
    // Record size inconsistent with the fields.
    let data = table("Bad", &fields, 12, &[vec![0; 12]], &[], 1);
    assert!(GameTable::parse("Bad.tbl", data).is_err());
    // Truncated records.
    let mut data = table("Short", &fields, 8, &[vec![0; 8], vec![0; 8]], &[], 1);
    data.truncate(data.len() - 4);
    assert!(GameTable::parse("Short.tbl", data).is_err());
}

#[test]
fn reads_a_text_table() {
    let strings = [wide("Bonjour"), wide("Monde")].concat();
    let mut data = Vec::new();
    data.extend_from_slice(b"XETL");
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(&3u32.to_le_bytes()); // language
    data.extend_from_slice(&0u32.to_le_bytes());
    for value in [0u64, 0, 0, 0, 0, 0, 2, 0, (strings.len() / 2) as u64, 16] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    for (id, offset) in [(5u32, 0u32), (9, 8)] {
        data.extend_from_slice(&id.to_le_bytes());
        data.extend_from_slice(&offset.to_le_bytes());
    }
    data.extend_from_slice(&strings);
    let text = TextTable::parse("fr-FR.bin", &data).unwrap();
    assert_eq!((text.language(), text.len()), (3, 2));
    assert_eq!(text.get(5), Some("Bonjour"));
    assert_eq!(text.get(9), Some("Monde"));
    assert_eq!(text.get(6), None);
}
