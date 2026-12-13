//! Checks encodings against bytes recorded from NexusForever's compiled assemblies.

use serde_json::Value;
use starcore_crypto::PacketCrypt;
use starcore_crypto::packet_crypt::{AUTH_MESSAGE, CLIENT_BUILD};
use starcore_protocol::message::{self, ServerMessage};
use starcore_protocol::messages::auth::*;
use starcore_protocol::messages::shared::ServerHello;
use starcore_protocol::{BitReader, BitWriter, FrameCodec, Opcode};
use tokio_util::bytes::BytesMut;
use tokio_util::codec::Decoder;

fn vectors() -> Value {
    let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../vectors/nexusforever-16042.json"));
    serde_json::from_str(text).expect("vector file is valid JSON")
}

fn bytes(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().expect("hex string")).expect("valid hex")
}

fn written(f: impl FnOnce(&mut BitWriter)) -> Vec<u8> {
    let mut w = BitWriter::new();
    f(&mut w);
    w.finish()
}

fn auth_crypt() -> PacketCrypt {
    PacketCrypt::for_build(CLIENT_BUILD, AUTH_MESSAGE)
}

fn pattern(length: usize, mul: usize, add: usize) -> Vec<u8> {
    (0..length).map(|i| ((i * mul + add) & 0xFF) as u8).collect()
}

#[test]
fn bit_stream_primitives() {
    let v = vectors();
    let bits = &v["bits"];
    let mixed = written(|w| {
        w.write_bool(true);
        w.write_bits(5, 3);
        w.write_bits(0x1234, 13);
        w.write_u8(0xAB);
        w.write_bool(false);
        w.write_u64(0x0123_4567_89AB_CDEF);
        w.write_i32(-2);
        w.write_f32(1.5);
        w.write_f64(-0.25);
        w.write_u16(0xBEEF);
    });
    assert_eq!(mixed, bytes(&bits["mixed"]));
    assert_eq!(written(|w| w.write_string("Hello")), bytes(&bits["string_short"]));
    assert_eq!(written(|w| w.write_string(&"x".repeat(200))), bytes(&bits["string_long"]));
    assert_eq!(written(|w| w.write_wide_string("Étoile ✦")), bytes(&bits["wide_short"]));
    assert_eq!(written(|w| w.write_wide_string(&"é".repeat(130))), bytes(&bits["wide_long"]));
    let unaligned = written(|w| {
        w.write_bool(true);
        w.write_wide_string("abc");
        w.write_bits(7, 3);
    });
    assert_eq!(unaligned, bytes(&bits["wide_unaligned"]));
    assert_eq!(written(|w| w.write_fixed_wide_string("joueur@starhome.local")), bytes(&bits["fixed"]));

    // and back
    let data = bytes(&bits["mixed"]);
    let mut r = BitReader::new(&data);
    assert!(r.read_bool().unwrap());
    assert_eq!(r.read_bits(3).unwrap(), 5);
    assert_eq!(r.read_bits(13).unwrap(), 0x1234);
    assert_eq!(r.read_u8().unwrap(), 0xAB);
    assert!(!r.read_bool().unwrap());
    assert_eq!(r.read_u64().unwrap(), 0x0123_4567_89AB_CDEF);
    assert_eq!(r.read_i32().unwrap(), -2);
    assert_eq!(r.read_f32().unwrap(), 1.5);
    assert_eq!(r.read_f64().unwrap(), -0.25);
    assert_eq!(r.read_u16().unwrap(), 0xBEEF);
    let wide = bytes(&bits["wide_long"]);
    assert_eq!(BitReader::new(&wide).read_wide_string().unwrap(), "é".repeat(130));
    let fixed = bytes(&bits["fixed"]);
    assert_eq!(BitReader::new(&fixed).read_fixed_wide_string().unwrap(), "joueur@starhome.local");
}

#[test]
fn packed_floats() {
    for sample in vectors()["bits"]["packed_float"].as_array().unwrap() {
        let value = f32::from_bits(u32::from_str_radix(sample["value_bits"].as_str().unwrap(), 16).unwrap());
        let packed = bytes(&sample["packed"]);
        assert_eq!(written(|w| w.write_packed_f32(value)), packed, "packing {value}");
        let unpacked = BitReader::new(&packed).read_packed_f32().unwrap();
        assert_eq!(format!("{:08X}", unpacked.to_bits()), sample["unpacked_bits"].as_str().unwrap());
    }
}

fn encrypted<M: ServerMessage>(message: &M) -> Vec<u8> {
    message::encrypted_frame(message, &auth_crypt(), Opcode::ServerAuthEncrypted).to_bytes()
}

#[test]
fn auth_server_frames() {
    let v = vectors();
    let frames = &v["auth_frames"];

    let hello =
        ServerHello { auth_version: 16042, auth_message: 0x0979_98A0, connection_type: 3, ..Default::default() };
    assert_eq!(message::plain_frame(&hello).to_bytes(), bytes(&frames["server_hello"]));

    let denied = ServerAuthDenied { result: LoginResult::ErrorInvalidToken, ..Default::default() };
    assert_eq!(message::inner_packet(&denied), bytes(&frames["auth_denied_plain"]));
    assert_eq!(encrypted(&denied), bytes(&frames["auth_denied"]));

    let suspended =
        ServerAuthDenied { result: LoginResult::AccountSuspended, suspended_days: 2.5, ..Default::default() };
    assert_eq!(encrypted(&suspended), bytes(&frames["auth_suspended"]));
    assert_eq!(encrypted(&ServerAuthAccepted::default()), bytes(&frames["auth_accepted"]));

    let messages = ServerRealmMessages {
        messages: vec![
            RealmMessage { index: 0, messages: vec!["Welcome".into(), "Bienvenue".into()] },
            RealmMessage { index: 1, messages: vec!["Ünïcödé ✦".into()] },
        ],
    };
    assert_eq!(encrypted(&messages), bytes(&frames["realm_messages"]));
    assert_eq!(encrypted(&ServerRealmMessages::default()), bytes(&frames["realm_messages_empty"]));

    let realm = ServerRealmInfo {
        address: 0x7F00_0001,
        port: 24000,
        session_key: pattern(16, 7, 1).try_into().unwrap(),
        account_id: 42,
        realm_name: "StarCore".into(),
        ..Default::default()
    };
    assert_eq!(encrypted(&realm), bytes(&frames["realm_info"]));

    // the test client's view of the same frames
    let mut codec = FrameCodec::default();
    let frame = codec.decode(&mut BytesMut::from(&bytes(&frames["realm_info"])[..])).unwrap().unwrap();
    let packet = message::unwrap_server_frame(&frame, &auth_crypt()).unwrap();
    assert_eq!(packet.decode_server::<ServerRealmInfo>().unwrap(), realm);
}

#[test]
fn client_hello_auth_from_the_client() {
    let v = vectors();
    let hello = &v["client_hello_auth"];
    let wire = bytes(&hello["frame"]);

    let mut codec = FrameCodec::default();
    let frame = codec.decode(&mut BytesMut::from(&wire[..])).unwrap().unwrap();
    assert_eq!(frame.opcode, Opcode::ClientEncrypted as u16);

    let packet = message::unwrap_client_frame(&frame, &auth_crypt()).unwrap();
    assert!(packet.encrypted);
    assert_eq!(packet.known_opcode(), Some(Opcode::ClientHelloAuth));
    let (message, unread) = packet.decode::<ClientHelloAuth>().unwrap();
    assert_eq!(unread, 0);
    assert_eq!(message.build, hello["build"].as_u64().unwrap() as u32);
    assert_eq!(message.account, hello["account"].as_str().unwrap());
    assert_eq!(message.game_token.to_hex(), hello["game_token_hex"].as_str().unwrap());
    assert_eq!(message.game_token.to_string(), hello["game_token_string"].as_str().unwrap());
    assert_eq!(message.language, hello["language"].as_u64().unwrap() as u32);
    assert_eq!(message.realm_data_center_id, hello["realm_data_center"].as_u64().unwrap() as u32);
    assert_eq!(message.hardware.cpu.name, hello["cpu"].as_str().unwrap());
    assert_eq!(message.hardware.gpu.name, hello["gpu"].as_str().unwrap());

    // re-encoding gives the client's bytes back
    assert_eq!(message::encrypt_client_message(&message, &auth_crypt()).to_bytes(), wire);
}

fn payload<M: ServerMessage>(message: &M) -> Vec<u8> {
    message::encode_payload(message)
}

/// Decodes a payload back with the test client's reader: every field must survive the round trip.
fn read_back<M: message::ServerMessageRead>(data: &[u8]) -> M {
    let mut r = BitReader::new(data);
    let message = M::read(&mut r).unwrap();
    assert!(r.bytes_remaining() <= 1, "payload not fully read");
    message
}

#[test]
fn world_server_messages() {
    use starcore_protocol::messages::world::*;
    let v = vectors();
    let world = &v["world"];

    // The world ServerHello travels encrypted with the build key, inside ServerRealmEncrypted.
    let hello = ServerHello {
        auth_version: 16042,
        realm_id: 1,
        realm_group_id: 21,
        auth_message: 0x0979_98A0,
        connection_type: 11,
        ..Default::default()
    };
    assert_eq!(message::inner_packet(&hello), bytes(&world["server_hello_inner"]));
    assert_eq!(
        message::encrypted_frame(&hello, &auth_crypt(), Opcode::ServerRealmEncrypted).to_bytes(),
        bytes(&world["server_hello_frame"])
    );

    let currencies = ServerAccountCurrencies {
        currencies: vec![
            AccountCurrency { currency_type: 6, amount: 1500 },
            AccountCurrency { currency_type: 11, amount: 0x01_2345_6789 },
        ],
    };
    assert_eq!(payload(&currencies), bytes(&world["account_currencies"]));
    assert_eq!(read_back::<ServerAccountCurrencies>(&payload(&currencies)), currencies);
    assert_eq!(payload(&ServerAccountCurrencies::default()), bytes(&world["account_currencies_empty"]));

    let unlocks = ServerGenericUnlockAccountList { entry_ids: vec![1, 500, 70000] };
    assert_eq!(payload(&unlocks), bytes(&world["generic_unlocks"]));

    let entitlements = ServerAccountEntitlements {
        entitlements: vec![
            AccountEntitlement { entitlement_id: 12, count: 3 },
            AccountEntitlement { entitlement_id: 50, count: 1 },
        ],
    };
    assert_eq!(payload(&entitlements), bytes(&world["entitlements"]));

    let tier = ServerAccountTier { tier: AccountTier::Signature };
    assert_eq!(payload(&tier), bytes(&world["account_tier"]));
    assert_eq!(read_back::<ServerAccountTier>(&payload(&tier)), tier);
    assert_eq!(payload(&ServerMaxCharacterLevelAchieved { level: 50 }), bytes(&world["max_character_level"]));

    let visual = |slot, display_id, colour_set_id, dye_data| ItemVisual { slot, display_id, colour_set_id, dye_data };
    let first = CharacterListEntry {
        id: 0x0102_0304_0506_0708,
        name: "Étoile".into(),
        sex: 1,
        race: 4,
        class: 3,
        faction: 167,
        level: 50,
        appearance: vec![visual(100, 1234, 0, 0), visual(101, 32767, 16383, 0xDEAD_BEEF)],
        gear: vec![visual(1, 4321, 7, 0x1234_5678)],
        world_id: 870,
        world_zone_id: 1234,
        realm_id: 1,
        location: WorldLocation { position: [0.0; 3], yaw: 1.5, pitch: -0.25 },
        path: 3,
        is_locked: false,
        requires_rename: true,
        gear_mask: 0xFFFF_FFFF,
        labels: Labels(vec![(1, 2), (30, 40)]),
        bones: vec![0.5, -1.0, 0.0],
        last_logged_out_days: -1.25,
    };
    let second =
        CharacterListEntry { id: 2, name: "B".into(), race: 1, class: 1, faction: 166, level: 1, ..Default::default() };
    let list = ServerCharacterList {
        server_time: 0x01DB_4C2A_1234_5678,
        characters: vec![first, second],
        enabled_character_creation_ids: vec![1, 2],
        disabled_character_creation_ids: vec![3],
        realm_id: 1,
        character_remove_identity: Identity { realm_id: 1, id: 99 },
        character_remove_time: 5,
        character_reservation_count: 6,
        max_number_characters: 10,
        additional_count: 2,
        faction_restriction: 166,
        free_level_50: true,
    };
    assert_eq!(payload(&list), bytes(&world["character_list"]));
    assert_eq!(read_back::<ServerCharacterList>(&payload(&list)), list);
    let empty = ServerCharacterList { server_time: 1, realm_id: 1, max_number_characters: 12, ..Default::default() };
    assert_eq!(payload(&empty), bytes(&world["character_list_empty"]));

    let realms = ServerRealmList {
        unused: 7,
        realms: vec![
            RealmInfo {
                realm_id: 1,
                realm_name: "StarCore".into(),
                realm_type: RealmType::Pvp,
                status: RealmStatus::Up,
                account_realm_data: AccountRealmData { realm_id: 1, ..Default::default() },
                ..Default::default()
            },
            RealmInfo {
                realm_id: 2,
                realm_name: "Down".into(),
                realm_note_string_id: 12,
                flags: 3,
                realm_type: RealmType::Pve,
                status: RealmStatus::Down,
                unused1: 9,
                unused2: pattern(16, 3, 1).try_into().unwrap(),
                account_realm_data: AccountRealmData {
                    realm_id: 2,
                    character_count: 3,
                    last_played_character: "Étoile".into(),
                    last_played_time: 123_456_789,
                },
                unused3: 1,
                unused4: 2,
                unused5: 3,
                unused6: 4,
                ..Default::default()
            },
        ],
        messages: vec![RealmMessage { index: 0, messages: vec!["Welcome".into(), "Willkommen".into()] }],
    };
    assert_eq!(payload(&realms), bytes(&world["realm_list"]));
    assert_eq!(read_back::<ServerRealmList>(&payload(&realms)), realms);
}

/// Reads a client message payload with StarCore's reader; it must also write back to the same bytes.
fn client_payload<M: message::ClientMessage + message::ClientMessageWrite>(data: &[u8]) -> M {
    let mut r = BitReader::new(data);
    let message = M::read(&mut r).unwrap();
    assert!(r.bytes_remaining() <= 1, "payload not fully read");
    let mut w = BitWriter::new();
    message.write(&mut w);
    assert_eq!(w.finish(), data, "client message does not write back identically");
    message
}

#[test]
fn world_character_messages() {
    use starcore_protocol::messages::world::*;
    let v = vectors();
    let world = &v["world_characters"];

    let hello: ClientHelloRealm = client_payload(&bytes(&world["client_hello_realm"]));
    let expected = ClientHelloRealm {
        account_id: 0x1588,
        session_key: pattern(16, 11, 3).try_into().unwrap(),
        unused: 0x0102_0304_0506_0708,
        account: "Joueur@StarHome.local".into(),
        always_3: 3,
    };
    assert_eq!(hello, expected);

    let create: ClientCharacterCreate = client_payload(&bytes(&world["client_character_create"]));
    let expected = ClientCharacterCreate {
        character_creation_id: 37,
        name: "Étoile Filante".into(),
        path: 2,
        customisations: Customisations(vec![(1, 5), (3, 0), (21, 12)]),
        bones: vec![0.25, -1.5],
    };
    assert_eq!(create, expected);
    let delete: ClientCharacterDelete = client_payload(&bytes(&world["client_character_delete"]));
    assert_eq!(delete.character_id, 0x0000_0001_0000_0002);
    let select: ClientCharacterSelect = client_payload(&bytes(&world["client_character_select"]));
    assert_eq!(select.character_id, 42);

    let ok = ServerCharacterCreate {
        character_id: 0x0102_0304_0506_0708,
        world_id: 3460,
        result: CharacterModifyResult::CreateOk,
    };
    assert_eq!(payload(&ok), bytes(&world["character_create_ok"]));
    assert_eq!(read_back::<ServerCharacterCreate>(&payload(&ok)), ok);
    // Results above 7 are cut to 3 bits, as NexusForever does.
    let invalid =
        ServerCharacterCreate { result: CharacterModifyResult::CreateFailedInvalidName, ..Default::default() };
    assert_eq!(payload(&invalid), bytes(&world["character_create_invalid_name"]));
    assert_eq!(
        read_back::<ServerCharacterCreate>(&payload(&invalid)).result,
        CharacterModifyResult::DeleteFailedGuildMaster
    );
    let funds =
        ServerCharacterCreate { result: CharacterModifyResult::CreateFailedInsufficientFunds, ..Default::default() };
    assert_eq!(payload(&funds), bytes(&world["character_create_insufficient_funds"]));

    let deleted = ServerCharacterDeleteResult { result: CharacterModifyResult::DeleteOk, data: 0 };
    assert_eq!(payload(&deleted), bytes(&world["character_delete_ok"]));
    let refused = ServerCharacterDeleteResult { result: CharacterModifyResult::DeleteFailed, data: 2 };
    assert_eq!(payload(&refused), bytes(&world["character_delete_failed"]));
    assert_eq!(read_back::<ServerCharacterDeleteResult>(&payload(&refused)), refused);

    let select_fail = ServerCharacterSelectFail { result: CharacterSelectResult::Failed };
    assert_eq!(payload(&select_fail), bytes(&world["character_select_fail"]));
    assert_eq!(read_back::<ServerCharacterSelectFail>(&payload(&select_fail)), select_fail);
}
