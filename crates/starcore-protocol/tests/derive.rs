//! The message derive macros (`starcore-macros`) against hand-written encodings.

use starcore_protocol::message::{self, ClientMessage, ClientMessageWrite, ServerMessage, ServerMessageRead};
use starcore_protocol::{BitReader, BitWriter, Field, Message, Opcode, ReadError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Field)]
#[field(bits = 3)]
enum Colour {
    #[default]
    Red = 1,
    Blue = 5,
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
struct Everything {
    flag: bool,
    #[field(bits = 9)]
    narrow: u16,
    wide: u64,
    signed: i32,
    #[field(ascii)]
    ascii: String,
    #[field(fixed)]
    fixed: String,
    wide_text: String,
    #[field(packed)]
    half: f32,
    single: f32,
    double: f64,
    colour: Colour,
    #[field(bits = 7)]
    colour_wide: Colour,
    #[field(count = 3, bits = 4)]
    small_list: Vec<u8>,
    bytes: [u8; 3],
    maybe: Option<u32>,
    nothing: Option<u32>,
}

fn by_hand(value: &Everything, w: &mut BitWriter) {
    w.write_bool(value.flag);
    w.write_bits(value.narrow.into(), 9);
    w.write_u64(value.wide);
    w.write_i32(value.signed);
    w.write_string(&value.ascii);
    w.write_fixed_wide_string(&value.fixed);
    w.write_wide_string(&value.wide_text);
    w.write_packed_f32(value.half);
    w.write_f32(value.single);
    w.write_f64(value.double);
    w.write_bits(5, 3);
    w.write_bits(1, 7);
    w.write_bits(value.small_list.len() as u64, 3);
    for item in &value.small_list {
        w.write_bits((*item).into(), 4);
    }
    for item in value.bytes {
        w.write_u8(item);
    }
    w.write_bool(true);
    w.write_u32(value.maybe.unwrap());
    w.write_bool(false);
}

fn sample() -> Everything {
    Everything {
        flag: true,
        narrow: 300,
        wide: 0x0123_4567_89AB_CDEF,
        signed: -5,
        ascii: "Hello".into(),
        fixed: "joueur@starcore".into(),
        wide_text: "Étoile ✦".into(),
        half: 2.5,
        single: -1.75,
        double: 1e100,
        colour: Colour::Blue,
        colour_wide: Colour::Red,
        small_list: vec![1, 15, 7],
        bytes: [9, 8, 7],
        maybe: Some(42),
        nothing: None,
    }
}

#[test]
fn derived_encoding_matches_the_hand_written_one() {
    let value = sample();
    let mut derived = BitWriter::new();
    value.write_field(&mut derived, None);
    let mut manual = BitWriter::new();
    by_hand(&value, &mut manual);
    let bytes = derived.finish();
    assert_eq!(bytes, manual.finish());

    let mut r = BitReader::new(&bytes);
    assert_eq!(Everything::read_field(&mut r, None).unwrap(), value);
}

#[test]
fn unknown_enum_values_are_rejected() {
    let mut w = BitWriter::new();
    w.write_bits(2, 3);
    let bytes = w.finish();
    assert_eq!(Colour::read_field(&mut BitReader::new(&bytes), None), Err(ReadError::InvalidValue("Colour")));
}

#[test]
fn a_field_wider_than_its_type_is_rejected() {
    let bytes = [0xFF; 8];
    assert!(u8::read_field(&mut BitReader::new(&bytes), Some(9)).is_err());
}

#[test]
fn huge_counts_fail_without_allocating() {
    // A count of 2^32 - 1 with no elements behind it: the reader must fail on the missing data.
    #[derive(Debug, Field)]
    struct List {
        _items: Vec<u64>,
    }
    let bytes = [0xFF, 0xFF, 0xFF, 0xFF];
    assert!(List::read_field(&mut BitReader::new(&bytes), None).is_err());
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMaxCharacterLevelAchieved)]
struct ServerSample {
    level: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientCharacterList)]
struct ClientSample;

#[test]
fn message_traits() {
    assert_eq!(<ServerSample as ServerMessage>::OPCODE, Opcode::ServerMaxCharacterLevelAchieved);
    assert_eq!(<ServerSample as ServerMessageRead>::OPCODE, Opcode::ServerMaxCharacterLevelAchieved);
    assert_eq!(message::encode_payload(&ServerSample { level: 7 }), [7, 0, 0, 0]);
    assert_eq!(<ClientSample as ClientMessage>::OPCODE, Opcode::ClientCharacterList);
    assert_eq!(<ClientSample as ClientMessageWrite>::OPCODE, Opcode::ClientCharacterList);
    let mut w = BitWriter::new();
    ClientMessageWrite::write(&ClientSample, &mut w);
    assert!(w.finish().is_empty());
}
