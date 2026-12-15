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

/// Checks a server message's bytes, then reads them back with the test client's reader.
fn check<M>(vectors: &Value, key: &str, message: M)
where
    M: ServerMessage + message::ServerMessageRead + PartialEq + std::fmt::Debug,
{
    check_written(vectors, key, &message);
    assert_eq!(read_back::<M>(&payload(&message)), message, "{key}: read back");
}

/// Checks a server message's bytes only (for messages NexusForever reads differently from how it writes them).
fn check_written<M: ServerMessage>(vectors: &Value, key: &str, message: &M) {
    assert_eq!(payload(message), bytes(&vectors[key]), "{key}");
}

#[test]
fn world_entry_messages() {
    use starcore_protocol::messages::entity::*;
    use starcore_protocol::messages::player::*;
    use starcore_protocol::messages::world::{AccountCurrency, Identity};
    use starcore_protocol::messages::{guild, mail};
    let v = vectors();
    let e = &v["world_entry"];

    check(
        e,
        "change_world",
        ServerChangeWorld { world_id: 870, position: [1.5, -2.25, 300.125], yaw: 0.5, pitch: -0.25 },
    );
    check(e, "character_flags", ServerCharacterFlagsUpdated { flags: 0x0001_0002 });
    check(e, "time_of_day", ServerTimeOfDay { time_of_day: 3600, season: 2, length_of_day: 12600 });
    check(
        e,
        "path_initialise",
        ServerPathInitialise {
            active_path: 2,
            path_progress: [1, 2, 3, 4],
            unlocked_mask: 5,
            time_since_last_activate_in_days: -1.5,
        },
    );
    check(
        e,
        "housing_basics",
        ServerHousingBasics { residence_id: 0x0102_0304_0506_0708, neighbourhood_id: 9, privacy_level: 2 },
    );
    check(e, "housing_neighbours", ServerHousingNeighbours::default());
    check(
        e,
        "instance_settings",
        ServerInstanceSettings { difficulty: 1, prime_level: 3, flags: 5, client_entity_send_update_interval: 125 },
    );
    check(e, "movement_control", ServerMovementControl { ticket: 1, immediate: true, unit_id: 0x1234 });
    check(e, "costume_list", ServerCostumeList::default());
    check(e, "costume_item_list", ServerCostumeItemList { item2_ids: vec![5, 0x20000] });

    let item = InventoryItem {
        item: Item {
            guid: 0x0807_0605_0403_0201,
            maker_character_id: 17,
            item2_id: 23456,
            location: ItemLocation { location: 1, bag_index: 3 },
            stack_count: 2,
            charges: 1,
            glyph_data: 1 | 2 << 3,
            threshold_data: 3 | 4 << 4,
            durability: 0.75,
            dye_data: 0x11,
            flags: 3,
            return_time_remaining: 4,
            expire_time_remaining: 5,
            update_time_offset: 6,
            sell_price_primary: PriceInfo { cost_type: 1, amount: 50, value: 2 },
            microchips: vec![7],
            glyphs: vec![8, 9],
            trading_partners: vec![Identity { realm_id: 1, id: 2 }],
            world_requirements: 10 | 3 << 16,
            ..Default::default()
        },
        reason: 0x31,
    };
    let mut money = [0; 16];
    (money[0], money[15]) = (100, 7);
    let mut materials = vec![0; 512];
    (materials[0], materials[511]) = (3, 4);
    check(
        e,
        "player_create",
        ServerPlayerCreate {
            inventory: vec![item.clone()],
            money,
            xp: 1234,
            rest_bonus_xp: 55,
            item_proficiencies: 0x401,
            spec_index: 1,
            bonus_power: 2,
            unknown_a0: 3,
            faction: PlayerFaction {
                faction_id: 166,
                reputations: vec![FactionReputation { faction_id: 167, value: 1.5 }],
            },
            pets: vec![Pet { guid: 4, summoning_spell: 5, valid_stances: 6, stance: 7 }],
            input_key_set: 1,
            unknown_bc: 8,
            active_costume_index: -1,
            unknown_c4: 9,
            unknown_c8: 10,
            known_dyes: vec![11, 12],
            tradeskill_materials: Fixed(materials),
            gear_score: 1.25,
            is_pvp_server: true,
            matching_eligibility_flag_mask: 13,
            character_entitlements: vec![CharacterEntitlement { entitlement: 14, count: 15 }],
            ..Default::default()
        },
    );
    check(
        e,
        "titles",
        ServerTitles { titles: vec![Title { title_id: 77, revoked: false, in_schedule: true, time_remaining: 99 }] },
    );
    check(e, "item_add", ServerItemAdd { item });
    check(
        e,
        "abilities",
        ServerAbilityBook {
            spells: vec![
                AbilitySpell { spell4_base_id: 23148, tier_index_achieved: 1, spec_index: 0 },
                AbilitySpell { spell4_base_id: 1234, tier_index_achieved: 2, spec_index: 3 },
            ],
        },
    );
    check(e, "ability_points", ServerAbilityPoints { ability_points: 42, total_ability_points: 42 });
    check(
        e,
        "action_set",
        ServerActionSet {
            spec_index: 0,
            unlocked: 1,
            result: 1,
            actions: vec![
                ActionSetAction {
                    shortcut_type: 4,
                    location: ItemLocation { location: 300, bag_index: 0 },
                    object_id: 23148,
                },
                ActionSetAction {
                    shortcut_type: 0,
                    location: ItemLocation { location: 300, bag_index: 1 },
                    object_id: 0,
                },
            ],
        },
    );
    check(e, "amp_list", ServerAmpList { spec_index: 2, amps: vec![3, 4] });
    check(e, "cooldown_list", ServerCooldownList::default());
    let mut flair = vec![0; 64];
    (flair[0], flair[1]) = (0x80, 0x40);
    check(
        e,
        "pet_customisation_list",
        ServerPetCustomisationList { unlocked_flair: Fixed(flair), ..Default::default() },
    );
    check(e, "datacube_update_list", ServerDatacubeUpdateList::default());
    check(e, "mail_available", mail::ServerMailAvailable { new_mail: true, ..Default::default() });
    // One byte more than announced (NexusForever's sizing).
    check_written(
        e,
        "zone_map",
        &ServerZoneMap { zone_map_id: 5, bits: ZoneMapBits { size: 18, bytes: vec![2, 0, 0] } },
    );
    check(
        e,
        "account_currency_grant",
        ServerAccountCurrencyGrant {
            currency: AccountCurrency { currency_type: 6, amount: 7 },
            new_amount: 8,
            signature_bonus_amount: 9,
            essence_bonus_amount: 10,
        },
    );
    check(e, "quest_init", ServerQuestInit { daily_random_seed: 0x1122_3344_5566_7788, ..Default::default() });
    check(e, "achievement_init", ServerAchievementInit::default());
    check(
        e,
        "premium_rewards",
        ServerPremiumRewards {
            properties: vec![
                RewardProperty {
                    id: 3,
                    data: 4,
                    modifier: RewardModifier::Discrete(5),
                    owner_multipliers: vec![RewardOwnerMultiplier {
                        owner_type: 1,
                        owner_id: 2,
                        modifier: RewardModifier::MultiplicativeScalar(1.5),
                    }],
                },
                RewardProperty {
                    id: 6,
                    data: 0,
                    modifier: RewardModifier::AdditiveScalar(0.25),
                    owner_multipliers: vec![],
                },
            ],
        },
    );
    check(e, "resurrection_state", ServerResurrectionState { forbidden: true, rez_type: 1 });
    check(e, "stance_changed", ServerStanceChanged { innate_index: 2 });
    check(
        e,
        "phase_visibility",
        ServerPhaseVisibilityWorldLocation { phases_that_perceive_me: 1, phases_i_perceive: 1 },
    );
    let list = guild::GuildList { show_nameplate_index: 3, ..Default::default() };
    check(e, "guild_init", guild::ServerGuildInit { list });
    check(
        e,
        "matching_queue_status",
        ServerMatchingQueueStatus { status: 1, joined_match_type: 3, ready_match_type: 4, queues_joined: [4, 0] },
    );
    check(e, "player_entered_world", ServerPlayerEnteredWorld);
    let entered: ClientEnteredWorld = client_payload(&bytes(&e["client_entered_world"]));
    assert_eq!(entered, ClientEnteredWorld { world_zone_id: 1234 });
    let mut currencies = [0; 15];
    currencies[0] = 3;
    let mut account_currencies = [0; 19];
    account_currencies[18] = 4;
    check(
        e,
        "logout_update",
        ServerLogoutUpdate {
            time_till_logout: 30000,
            cancel_camp: false,
            signature_bonus_xp: 1,
            signature_bonus_elder_points: 2,
            signature_bonus_currencies: currencies,
            signature_bonus_account_currencies: account_currencies,
        },
    );
    check(e, "logout", ServerLogout { requested: true, reason: 19 });
    let logout: ClientLogoutRequest = client_payload(&bytes(&e["client_logout_request"]));
    assert!(logout.initiated);
    check(e, "entity_destroy", ServerEntityDestroy { guid: 77, unknown0: true });
    check(e, "player_changed", ServerPlayerChanged { guid: 77, unknown1: 1 });
    check(e, "set_unit_path_type", ServerSetUnitPathType { unit_id: 77, path: 3 });
}

#[test]
fn entity_messages() {
    use EntityCommand::*;
    use starcore_protocol::messages::entity::*;
    use starcore_protocol::messages::world::ItemVisual;
    let v = vectors();
    let e = &v["world_entry"];

    check(
        e,
        "entity_create",
        ServerEntityCreate {
            guid: 77,
            model: EntityModel::Player(PlayerEntityModel {
                id: 0x0102_0304_0506_0708,
                realm_id: 1,
                name: "Étoile".into(),
                race: 1,
                class: 2,
                sex: 1,
                bones: vec![0.5, -1.0],
                title: 5,
                ..Default::default()
            }),
            create_flags: 0,
            stats: vec![
                StatValue { stat: 0, value: StatData::Integer(800) },
                StatValue { stat: 12, value: StatData::Data(5, 6) },
                StatValue { stat: 20, value: StatData::Float(1.5) },
            ],
            time: 0x1000,
            commands: vec![
                SetPlatform { unit_id: 0 },
                SetPosition { position: [1.0, 2.0, 3.0], blend: false },
                SetVelocityDefaults { blend: false },
                SetMoveDefaults { blend: false },
                SetRotation { rotation: [0.5, 0.0, 0.0], blend: false },
                SetScale { scale: PackedF32(1.0), blend: false },
                SetStateDefault { strafe: false },
                SetModeDefault { unused: false },
            ],
            properties: vec![PropertyValue { property: 0, base_value: 1.5, value: 2.5 }],
            visible_items: vec![ItemVisual { slot: 1, display_id: 2, colour_set_id: 3, dye_data: 4 }],
            faction1: 166,
            faction2: 167,
            unit_tag_owner: 5,
            group_tag_owner: 6,
            unknown_a8: Tagged::Value(UnknownA8 { value: 0x1FFFF }),
            world_placement: Tagged::Flag(true),
            unknown_c8: Tagged::Empty(3),
            mini_map_marker: 7,
            display_info: 8,
            outfit_info: 9,
            ..Default::default()
        },
    );

    // What a client sends, read as NexusForever reads it…
    let data = bytes(&e["client_entity_command"]);
    let mut r = BitReader::new(&data);
    let client = <ClientEntityCommand as message::ClientMessage>::read(&mut r).unwrap();
    assert!(r.bytes_remaining() <= 1, "payload not fully read");
    let expected = vec![
        SetTime { time: 1234 },
        SetPosition { position: [10.5, 20.25, -30.0], blend: true },
        SetVelocity { velocity: PackedVector3([1.0, 0.5, -2.0]), blend: false },
        SetMove { movement: PackedVector3([0.0, 0.0, 1.0]), blend: false },
        SetRotation { rotation: [0.5, 0.0, 0.0], blend: true },
        SetState { state: 0x41 },
        SetMode { mode: 2 },
        SetPlatform { unit_id: 0 },
        SetPositionMultiSpline(PositionMultiSpline {
            spline_ids: vec![77],
            speed: 2.0,
            position: 7.0,
            takeoff_height: 8.0,
            landing_height: 9.0,
            formation: PackedVector3([1.0; 3]),
            spline_mode: 3,
            offset: 10,
            flags: 11,
            blend: true,
            is_continuing: false,
        }),
        SetPositionProjectile(PositionProjectile {
            position: [1.0, 2.0, 3.0],
            rotation: [4.0, 5.0, 6.0],
            flight_time: 12,
            gravity: 13.0,
            offset: 14,
            blend: true,
        }),
        SetRotationSpline(RotationSpline {
            spline_id: 15,
            speed: 16,
            position: 17.0,
            spline_mode: 5,
            offset: 18,
            blend: false,
            adjust_speed_to_length: true,
        }),
        SetRotationMultiSpline(RotationMultiSpline {
            spline_ids: vec![19, 20],
            speed: 0.5,
            position: 21.0,
            takeoff_height: 22.0,
            landing_height: 23.0,
            spline_mode: 6,
            offset: 24,
            flags: 25,
            blend: true,
        }),
        SetPositionKeys(PositionKeys {
            keys: Keys { times: vec![26], values: vec![[7.0, 8.0, 9.0]] },
            spline_type: 1,
            offset: 27,
            blend: false,
        }),
        SetScaleKeys(ScaleKeys {
            keys: Keys { times: vec![28, 29], values: vec![PackedF32(1.0), PackedF32(2.0)] },
            spline_type: 2,
            offset: 30,
            blend: true,
        }),
        SetModeKeys(FlagKeys { keys: Keys { times: vec![31], values: vec![1] }, offset: 32 }),
    ];
    assert_eq!(client, ClientEntityCommand { time: 99, commands: ClientCommands(expected) });
    // …and relayed as NexusForever writes it.
    let relayed = ServerEntityCommand {
        guid: 77,
        time: 99,
        time_reset: true,
        server_controlled: false,
        commands: client.commands.0,
    };
    check_written(e, "entity_command_relayed", &relayed);

    check(
        e,
        "entity_command_server",
        ServerEntityCommand {
            guid: 78,
            time: 100,
            time_reset: false,
            server_controlled: true,
            commands: vec![
                SetPositionPath(PositionPath {
                    positions: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
                    speed: 2.0,
                    spline_type: 1,
                    spline_mode: 2,
                    offset: 3,
                    blend: true,
                }),
                SetPositionSpline(PositionSpline {
                    spline_id: 4,
                    speed: 5.5,
                    position: 6.25,
                    formation: PackedVector3([1.0, 0.0, -1.0]),
                    spline_mode: 3,
                    offset: 7,
                    blend: true,
                    is_continuing: false,
                    adjust_speed_to_length: true,
                }),
                SetVelocityKeys(VectorKeys {
                    keys: Keys { times: vec![1, 2], values: vec![PackedVector3([1.0; 3]), PackedVector3([2.0; 3])] },
                    spline_type: 1,
                    offset: 8,
                    blend: false,
                }),
                SetVelocityDefaults { blend: true },
                SetMoveKeys(VectorKeys {
                    keys: Keys { times: vec![3], values: vec![PackedVector3([0.0, 0.0, 1.0])] },
                    spline_type: 2,
                    offset: 9,
                    blend: true,
                }),
                SetMoveDefaults { blend: false },
                SetRotationKeys(PositionKeys {
                    keys: Keys { times: vec![4], values: vec![[0.5, 0.0, 0.0]] },
                    spline_type: 3,
                    offset: 10,
                    blend: false,
                }),
                SetRotationFaceUnit { unit_id: 11, blend: true },
                SetRotationFacePosition { position: [12.0, 13.0, 14.0], blend: false },
                SetRotationSpin(RotationSpin {
                    rotation: [0.0, 1.0, 0.0],
                    flight_time: 15,
                    spin: 0.5,
                    offset: 16,
                    blend: true,
                }),
                SetRotationDefaults { blend: true },
                SetScale { scale: PackedF32(1.5), blend: false },
                SetStateKeys(FlagKeys { keys: Keys { times: vec![17, 18], values: vec![1, 0x40] }, offset: 19 }),
                SetStateDefault { strafe: true },
                SetModeDefault { unused: false },
            ],
        },
    );
}

#[test]
fn chat_messages() {
    use ChatFormatModel::*;
    use starcore_protocol::messages::chat::*;
    let v = vectors();
    let e = &v["world_entry"];
    let say = Channel { channel_type: 4, chat_id: 0 };

    // Read as NexusForever reads it (the seeds are 14 bits there, 32 when written).
    let data = bytes(&e["client_chat"]);
    let mut r = BitReader::new(&data);
    let chat = <ClientChat as message::ClientMessage>::read(&mut r).unwrap();
    assert!(r.bytes_remaining() <= 1, "payload not fully read");
    let format = |start_index, stop_index, model| ChatFormat { start_index, stop_index, model };
    assert_eq!(
        chat,
        ClientChat {
            channel: say,
            message: "Bonjour à tous".into(),
            formats: vec![
                format(0, 3, Alien { random_text_seed: 0x1234 }),
                format(4, 7, NavPoint { map_zone_id: 7, x: 1.5, y: -2.0 }),
                format(
                    8,
                    9,
                    ItemFull(starcore_protocol::messages::chat::ItemFull {
                        item_guid: 9,
                        item2_id: 100,
                        maker_character_id: 10,
                        circuit_data: 11,
                        rune_data: 12,
                        threshold_data: 13,
                        unknown1: 14,
                        world_requirements: 15,
                        unknown2: 16,
                        world_requirement_item2_id: 17,
                        charge_amounts: vec![0.5],
                        rune_slot_item2_ids: vec![18, 19],
                    }),
                ),
            ],
            chat_message_id: 12,
        }
    );

    let item = |item_guid, item2_id, charge_amounts, rune_slot_item2_ids| starcore_protocol::messages::chat::ItemFull {
        item_guid,
        item2_id,
        charge_amounts,
        rune_slot_item2_ids,
        ..Default::default()
    };
    check_written(
        e,
        "chat",
        &ServerChat {
            channel: say,
            gm: true,
            from_name: "Étoile".into(),
            text: "Salut".into(),
            formats: vec![
                format(0, 1, Format0 { unknown: true }),
                format(1, 2, Alien { random_text_seed: 0x12345 }),
                format(2, 3, Roleplay { unknown: false }),
                format(3, 4, Format3 { unknown: true }),
                format(4, 5, ItemId { item2_id: 12345 }),
                format(5, 6, QuestId { quest2_id: 6789 }),
                format(6, 7, ArchiveArticle { archive_article_id: 321 }),
                format(7, 8, Profanity { random_text_seed: 0xABCDE }),
                format(8, 9, ItemFull(item(1, 2, vec![0.5], vec![3, 4]))),
                format(9, 10, ItemGuid { item_guid: 0x1122_3344_5566_7788 }),
                format(10, 11, NavPoint { map_zone_id: 7, x: 1.5, y: -2.0 }),
                format(11, 12, Loot { loot_unit_id: 99 }),
            ],
            unit_id: 77,
            premium_tier: 1,
            ..Default::default()
        },
    );
    check(
        e,
        "chat_accept",
        ServerChatAccept {
            chat_message_id: 12,
            gm: false,
            formats: vec![item(5, 6, vec![], vec![])],
            sender_name: "Étoile".into(),
            realm_name: "StarCore".into(),
            unit_id: 77,
            premium_tier: 1,
        },
    );
    check(e, "chat_result", ServerChatResult { channel: say, chat_result: 17, chat_message_id: 12 });
}

#[test]
fn world_entity_messages() {
    use EntityCommand::*;
    use starcore_protocol::Field;
    use starcore_protocol::messages::entity::*;
    let v = vectors();
    let e = &v["world_entry"];

    check(
        e,
        "creature_create",
        ServerEntityCreate {
            guid: 4242,
            model: EntityModel::Creature {
                entity_type: entity_type::NON_PLAYER,
                creature_id: 0x3FFFF,
                quest_checklist_idx: 6,
            },
            create_flags: 4,
            stats: vec![
                StatValue { stat: 0, value: StatData::Integer(2372) },
                StatValue { stat: 10, value: StatData::Integer(8) },
                StatValue { stat: 12, value: StatData::Data(3, 0) },
            ],
            time: 12,
            commands: vec![
                SetPlatform { unit_id: 0 },
                SetPosition { position: [4174.411, -1044.904, -3997.365], blend: false },
                SetVelocityDefaults { blend: false },
                SetMoveDefaults { blend: false },
                SetRotation { rotation: [-1.416983, 0.0, 0.0], blend: false },
                SetScale { scale: PackedF32(1.0), blend: false },
                SetStateDefault { strafe: false },
                SetModeDefault { unused: false },
            ],
            properties: vec![PropertyValue { property: 7, base_value: 2372.0, value: 2372.0 }],
            faction1: 171,
            faction2: 171,
            world_placement: Tagged::Value(WorldPlacement { active_prop_id: 0x0102_0304_0506_0708, socket_id: 0x3FFF }),
            display_info: 22283,
            outfit_info: 9032,
            ..Default::default()
        },
    );

    let models = &e["entity_models"];
    let creature = |entity_type, creature_id, quest_checklist_idx| EntityModel::Creature {
        entity_type,
        creature_id,
        quest_checklist_idx,
    };
    let object = |entity_type, creature_id| EntityModel::Object { entity_type, creature_id };
    for (key, model) in [
        ("non_player", creature(entity_type::NON_PLAYER, 312, 1)),
        ("collectable_unit", creature(entity_type::COLLECTABLE_UNIT, 2, 3)),
        ("simple", creature(entity_type::SIMPLE, 4, 5)),
        ("platform", creature(entity_type::PLATFORM, 6, 7)),
        ("ai_turret", creature(entity_type::AI_TURRET, 8, 9)),
        ("simple_collidable", creature(entity_type::SIMPLE_COLLIDABLE, 10, 11)),
        ("destructible", object(entity_type::DESTRUCTIBLE, 12)),
        ("door", object(entity_type::DOOR, 13)),
        ("harvest_unit", object(entity_type::HARVEST_UNIT, 14)),
        ("mail_box", object(entity_type::MAIL_BOX, 15)),
        ("bind_point", object(entity_type::BIND_POINT, 0x3FFFF)),
        ("instance_portal", EntityModel::InstancePortal { creature_id: 17, remaining_time_ms: 60000 }),
    ] {
        let bytes = bytes(&models[key]);
        assert_eq!(written(|w| model.write_field(w, None)), bytes, "{key}");
        assert_eq!(EntityModel::read_field(&mut BitReader::new(&bytes), None).unwrap(), model, "{key}: read back");
        let built = EntityModel::world(model.entity_type(), 312, 1).map(|m| m.entity_type());
        assert_eq!(built, Some(model.entity_type()), "{key}: built from the world database's type");
    }
    assert_eq!(EntityModel::world(entity_type::TAXI, 1, 0), None, "NexusForever cannot build a taxi's model");
}

#[test]
fn world_item_messages() {
    use starcore_protocol::messages::entity::*;
    use starcore_protocol::messages::item::*;
    use starcore_protocol::messages::player::ItemLocation;
    use starcore_protocol::messages::world::ItemVisual;
    let v = vectors();
    let e = &v["world_items"];

    fn read_client<M: message::ClientMessage>(data: &[u8]) -> M {
        let mut r = BitReader::new(data);
        let message = M::read(&mut r).unwrap();
        assert!(r.bytes_remaining() <= 1, "payload not fully read");
        message
    }
    let at = |location, bag_index| ItemLocation { location, bag_index };
    assert_eq!(
        read_client::<ClientItemMove>(&bytes(&e["client_item_move"])),
        ClientItemMove { from: at(0, 16), to: at(1, 300) }
    );
    assert_eq!(
        read_client::<ClientItemSplit>(&bytes(&e["client_item_split"])),
        ClientItemSplit { item_guid: 0x0102_0304_0506_0708, location: at(1, 7), count: 5 }
    );
    assert_eq!(read_client::<ClientItemDelete>(&bytes(&e["client_item_delete"])), ClientItemDelete { from: at(2, 31) });

    check(e, "item_move", ServerItemMove { to: ItemDragDrop::new(0x1122_3344_5566_7788, 1, 15) });
    check(e, "item_swap", ServerItemSwap { to: ItemDragDrop::new(41, 0, 16), from: ItemDragDrop::new(42, 1, 3) });
    // An item that is in no bag any more: `None` overflows into the count, so it does not read back the same.
    let deleted = ServerItemSwap { to: ItemDragDrop::new(41, LOCATION_NONE, 0), from: ItemDragDrop::new(42, 1, 3) };
    check_written(e, "item_swap_deleted", &deleted);
    assert_eq!(
        read_back::<ServerItemSwap>(&payload(&deleted)).to.drag_drop,
        InventoryId { bag_slot: 0, location: 0xFF, count: 0xFF }
    );
    assert_eq!(InventoryId::of(1, 300), InventoryId { bag_slot: 0xFF, location: LOCATION_NONE, count: 0 });
    check(e, "item_delete", ServerItemDelete { item_guid: 43, reason: reason::LOOT });
    check(
        e,
        "item_stack_count_update",
        ServerItemStackCountUpdate { item_guid: 44, stack_count: 17, reason: reason::NO_REASON },
    );
    check(e, "item_error", ServerItemError { item_guid: 45, error_code: error::ITEM_NOT_VALID_FOR_SLOT });

    check(
        e,
        "entity_visual_update",
        ServerEntityVisualUpdate {
            unit_id: 77,
            race: 4,
            sex: 1,
            item_visuals: vec![
                ItemVisual { slot: 1, display_id: 0x7FFF, colour_set_id: 3, dye_data: 4 },
                ItemVisual { slot: 20, display_id: 1234, ..Default::default() },
            ],
            ..Default::default()
        },
    );
    check(
        e,
        "entity_properties_update",
        ServerEntityPropertiesUpdate {
            unit_id: 77,
            properties: vec![
                PropertyValue { property: 7, base_value: 200.0, value: 263.5 },
                PropertyValue { property: 42, base_value: 0.0, value: 12.25 },
            ],
        },
    );
    check(e, "entity_health_update", ServerEntityHealthUpdate { unit_id: 77, health: 263, unknown0: false });
    check(e, "entity_stat_update_integer", ServerEntityStatUpdateInteger { unit_id: 77, stat: 20, value: 450 });
}

#[test]
fn world_spell_messages() {
    use starcore_protocol::messages::combat::*;
    use starcore_protocol::messages::spell::*;
    let v = vectors();
    let e = &v["world_spells"];

    fn read_client<M: message::ClientMessage>(data: &[u8]) -> M {
        let mut r = BitReader::new(data);
        let message = M::read(&mut r).unwrap();
        assert!(r.bytes_remaining() <= 1, "payload not fully read");
        message
    }
    assert_eq!(
        read_client::<ClientCastSpell>(&bytes(&e["client_cast_spell"])),
        ClientCastSpell {
            client_spell_cast_unique_id: 0x0102_0304,
            bag_index: 7,
            target_unit_id: 0x0A0B_0C0D,
            button_pressed: true
        }
    );
    assert_eq!(
        read_client::<ClientCastSpellContinuous>(&bytes(&e["client_cast_spell_continuous"])),
        ClientCastSpellContinuous { bag_index: 3, target_unit_id: 99, button_pressed: false }
    );
    assert_eq!(
        read_client::<ClientSpellStopCast>(&bytes(&e["client_spell_stop_cast"])),
        ClientSpellStopCast { server_unique_id: 77, cast_result: cast_result::SPELL_CANCELLED, cancelled: true }
    );
    assert_eq!(
        read_client::<ClientEntitySelect>(&bytes(&e["client_entity_select"])),
        ClientEntitySelect { guid: 0x00C0_FFEE }
    );

    let caster =
        InitialPosition { unit_id: 4001, target_flags: 3, position: [1.5, -2.25, 3000.125], yaw: 0.75, pitch: 0.0 };
    check(
        e,
        "spell_start",
        ServerSpellStart {
            server_unique_id: 12,
            spell4_id: 0x2ABCD,
            root_spell4_id: 3,
            parent_spell4_id: 0x3FFFF,
            caster_id: 4001,
            unused: 0,
            primary_target_id: 4001,
            field_position: [1.5, -2.25, 3000.125],
            yaw: 0.75,
            initial_position_data: vec![caster],
            telegraph_position_data: vec![
                TelegraphPosition {
                    telegraph_id: 0xBEEF,
                    attached_unit_id: 4001,
                    target_flags: 3,
                    position: [4.0, 5.0, 6.0],
                    yaw: -1.5,
                    pitch: 0.0,
                },
                TelegraphPosition {
                    telegraph_id: 2,
                    attached_unit_id: 4001,
                    target_flags: 3,
                    position: [7.0, 8.0, 9.0],
                    yaw: 3.0,
                    pitch: 0.5,
                },
            ],
            user_initiated_spell_cast: true,
            use_creature_overrides: false,
        },
    );
    check(
        e,
        "spell_go",
        ServerSpellGo {
            server_unique_id: 12,
            ignore_cooldown: false,
            primary_destination: [1.5, -2.25, 3000.125],
            target_info_data: vec![
                TargetInfo {
                    unit_id: 4001,
                    ndx: 0,
                    target_flags: 1,
                    instance_count: 1,
                    combat_result: combat_result::HIT,
                    effect_info_data: vec![EffectInfo {
                        spell4_effect_id: 0x7FFFF,
                        effect_unique_id: 5,
                        time_remaining: -1,
                        ..Default::default()
                    }],
                },
                TargetInfo {
                    unit_id: 5002,
                    ndx: 0,
                    target_flags: 1,
                    instance_count: 1,
                    combat_result: combat_result::HIT,
                    effect_info_data: vec![EffectInfo {
                        spell4_effect_id: 1234,
                        effect_unique_id: 6,
                        delay_time: 0,
                        time_remaining: -1,
                        info_type: 1,
                        effect_result_data: SpellEffectResult {
                            raw_damage: 100,
                            raw_scaled_damage: 100,
                            shield_absorb_amount: 20,
                            adjusted_damage: 77,
                            combat_result: combat_result::CRITICAL,
                            damage_type: 2,
                            ..Default::default()
                        },
                    }],
                },
            ],
            initial_position_data: vec![caster],
            telegraph_position_data: vec![TelegraphPosition {
                telegraph_id: 9,
                attached_unit_id: 4001,
                target_flags: 3,
                position: [4.0, 5.0, 6.0],
                yaw: -1.5,
                pitch: 0.0,
            }],
            missile_info_data: Vec::new(),
            phase: -1,
        },
    );
    check(
        e,
        "spell_cast_result",
        ServerSpellCastResult {
            client_spell_cast_unique_id: 0,
            spell4_id: 0x3FFFF,
            cast_result: cast_result::SPELL_NO_CHARGES,
        },
    );
    check(
        e,
        "spell_interrupted",
        ServerSpellInterrupted {
            server_unique_id: 13,
            cast_result: cast_result::SPELL_CANCELLED,
            caster_unit_id: 0,
            cancel_cast: true,
        },
    );
    check(
        e,
        "spell_cooldown_start",
        ServerSpellCooldownStart {
            cooldown: Cooldown { cooldown_type: 1, spell_id: 0x2ABCD, type_id: 0x2ABCD, time_remaining: 8000 },
        },
    );
    check(e, "spell_ability_charges", ServerSpellAbilityCharges { spell_id: 0x1F00F, ability_charge_count: 2 });
    check(e, "entity_target_unit", ServerEntityTargetUnit { unit_id: 4001, new_target_id: 5002, threat_level: 0 });
    check(e, "entity_death_state", ServerEntityDeathState { unit_id: 5002, dead: true, reason: 0, rez_health: 0 });
    check(e, "unit_entered_combat", ServerUnitEnteredCombat { unit_id: 5002, in_combat: true });
    check(
        e,
        "entity_threat_list_update",
        ServerEntityThreatListUpdate {
            src_unit_id: 5002,
            threat_unit_ids: [4001, 4002, 0, 0, 0],
            threat_levels: [300, 1, 0, 0, 0],
        },
    );
    check(e, "entity_threat_update", ServerEntityThreatUpdate { unit_id: 5002, target_id: 4001, threat_level: 0 });
    check(
        e,
        "entity_stand_state",
        ServerEntityStandState { guid: 5002, stand_state: stand_state::STATE0, emote_id: 0x3ABC },
    );
    check(
        e,
        "combat_log_deflect",
        ServerCombatLog {
            combat_log: CombatLog::Deflect {
                multi_hit: false,
                cast_data: CombatLogCastData {
                    caster_id: 4001,
                    target_id: 5002,
                    spell_id: 0x2ABCD,
                    combat_result: combat_result::HIT,
                },
            },
        },
    );
}

#[test]
fn world_creature_messages() {
    use starcore_protocol::Field;
    use starcore_protocol::messages::combat::*;
    use starcore_protocol::messages::entity::*;
    use starcore_protocol::messages::player::*;
    use starcore_protocol::messages::spell::*;
    let v = vectors();
    let e = &v["world_creatures"];

    let data = bytes(&e["client_resurrect_accept"]);
    let mut r = BitReader::new(&data);
    let accept = <ClientResurrectAccept as message::ClientMessage>::read(&mut r).unwrap();
    assert!(r.bytes_remaining() <= 1, "payload not fully read");
    assert_eq!(
        accept,
        ClientResurrectAccept { unit_id: 4001, unknown1: 0x55, rez_type: u32::from(resurrection_type::WAKE_HERE) }
    );

    check(
        e,
        "experience_gained",
        ServerExperienceGained {
            total_xp_gained: 150,
            rest_xp_amount: 50,
            signature_xp_amount: 0,
            reason: exp_reason::KILL_CREATURE,
            unit_target: 5002,
        },
    );
    check(
        e,
        "spell_update",
        ServerSpellUpdate { spell4_base_id: 0x2ABCD, tier_index: 1, spec_index: 0, activated: true },
    );
    check(
        e,
        "player_health_update",
        ServerPlayerHealthUpdate { unit_id: 4001, health: 367, mask: update_health_mask::FALL_DAMAGE },
    );
    check(e, "entity_aggro_switch", ServerEntityAggroSwitch { unit_id: 5002, target_id: 4001 });
    check(
        e,
        "resurrection_show",
        ServerResurrectionShow {
            ghost_id: 4003,
            rez_cost: 0,
            time_until_rez_ms: 0,
            dead: true,
            show_rez_flags: resurrection_type::WAKE_HERE | resurrection_type::WAKE_HERE_SERVICE_TOKEN,
            has_caster_rez_request: false,
            time_until_wake_here_ms: 1_800_000,
            time_until_force_rez_ms: 7,
        },
    );
    check(
        e,
        "resurrection_update",
        ServerResurrectionUpdate { show_rez_flags: resurrection_type::NONE, has_caster_rez_request: true },
    );

    let ghost = EntityModel::Ghost(GhostEntityModel {
        name: "Étoile".into(),
        race: 4,
        class: 5,
        sex: 1,
        guild_name: "Nexus".into(),
        guild_type: 1,
        guild_ids: vec![0x0102_0304_0506_0708],
        title: 0x3ABC,
        ..Default::default()
    });
    let data = bytes(&e["ghost_model"]);
    assert_eq!(written(|w| ghost.write_field(w, None)), data, "ghost_model");
    assert_eq!(EntityModel::read_field(&mut BitReader::new(&data), None).unwrap(), ghost);
}

#[test]
fn world_loot_and_vendor_messages() {
    use starcore_protocol::messages::loot::*;
    use starcore_protocol::messages::player::ItemLocation;
    use starcore_protocol::messages::vendor::*;
    use starcore_protocol::messages::world::Identity;
    let v = vectors();
    let e = &v["world_loot"];

    fn client<M: message::ClientMessage + std::fmt::Debug>(e: &Value, key: &str) -> M {
        let data = bytes(&e[key]);
        let mut r = BitReader::new(&data);
        let read = M::read(&mut r).unwrap();
        assert!(r.bytes_remaining() <= 1, "{key}: payload not fully read");
        read
    }
    assert_eq!(
        client::<ClientLootItem>(e, "client_loot_item"),
        ClientLootItem { owner_unit_id: 5002, loot_unit_id: 17, request: true }
    );
    assert_eq!(
        client::<ClientEntityInteract>(e, "client_entity_interact"),
        ClientEntityInteract { unit_id: 5002, interaction: interaction::VENDOR }
    );
    assert_eq!(
        client::<ClientVendorPurchase>(e, "client_vendor_purchase"),
        ClientVendorPurchase { stock_unique_id: 3, purchase_quantity: 20 }
    );
    assert_eq!(
        client::<ClientVendorSell>(e, "client_vendor_sell"),
        ClientVendorSell { item_location: ItemLocation { location: 0, bag_index: 12 }, quantity: 4 }
    );
    assert_eq!(
        client::<ClientBuybackItemFromVendor>(e, "client_buyback_item"),
        ClientBuybackItemFromVendor { unique_id: 7 }
    );

    let loot = |loot_unit_id, loot_type, static_id, amount| LootItem {
        loot_unit_id,
        loot_type,
        static_id,
        amount,
        can_loot: true,
        roll_time: 0x0102_0304,
        random_circuit_data: 0x0102_0304_0506_0708,
        random_glyph_data: 0x0A0B_0C0D,
        item_quality2_id: 3,
        ..Default::default()
    };
    let master = LootItem {
        only_master_lootable: true,
        requires_roll: true,
        master_list: vec![Identity { realm_id: 1, id: 0x0000_0001_0000_0002 }],
        ..loot(18, loot_type::STATIC_ITEM, 0x2ABCD, 1)
    };
    check(
        e,
        "loot_notify",
        ServerLootNotify {
            owner_unit_id: 5002,
            parent_unit_id: 0,
            explosion: false,
            loot_items: vec![loot(17, loot_type::CASH, 1, 245), master],
        },
    );
    check(
        e,
        "loot_grant",
        ServerLootGrant { owner_unit_id: 5002, looter_unit_id: 4001, loot_item: loot(17, loot_type::CASH, 1, 245) },
    );
    check(e, "loot_remove", ServerLootRemove { owner_unit_id: 5002 });
    check(e, "loot_can_loot", ServerLootCanLoot { loot_unit_id: 17 });

    check(
        e,
        "vendor_items_updated",
        ServerVendorItemsUpdated {
            vendor_unit_id: 5002,
            vendor_groups: vec![VendorGroup { group_index: 1, localised_text_id: 0x12_3456 }],
            vendor_items: vec![
                VendorItem {
                    stock_unique_id: 3,
                    static_db_id: 0x2ABCD,
                    vendor_group_id: 1,
                    extra_cost1: ItemExtraCost {
                        extra_cost_type: extra_cost::CURRENCY,
                        quantity: 250,
                        item_or_currency_id: 15,
                    },
                    extra_cost2: ItemExtraCost {
                        extra_cost_type: extra_cost::ITEM,
                        quantity: 2,
                        item_or_currency_id: 0x2ABCE,
                    },
                    ..Default::default()
                },
                VendorItem { stock_unique_id: 4, static_db_id: 12, ..Default::default() },
            ],
            buy_price_multiplier: 1.5,
            sell_price_multiplier: 0.75,
            initial_list: true,
            failed: true,
            clear_list: false,
        },
    );
    let mut buyback = BuybackItem {
        unique_id: 7,
        item2_id: 0x2ABCD,
        quantity: 4,
        maker_character_id: 0x0102_0304_0506_0708,
        world_requirement_item2_id: 0x3FFFF,
        currency_amount: [1234, 0x0102_0304_0506_0708],
        currency_type_id: [currency::CREDITS, currency::WAR_COIN],
        ..Default::default()
    };
    buyback.charge_amounts[0] = 5;
    buyback.charge_amounts[4] = 9;
    buyback.glyph_item2_ids[7] = 11;
    check(e, "buyback_item_updated", ServerBuybackItemUpdated { buyback_item: buyback });
    check(e, "buyback_item_removed", ServerBuybackItemRemoved { unique_id: 7 });
    check(
        e,
        "buyback_items",
        ServerBuybackItems {
            buyback_items: vec![buyback, BuybackItem { unique_id: 8, item2_id: 12, quantity: 1, ..Default::default() }],
        },
    );
    check(
        e,
        "combat_reward",
        ServerCombatReward { stat: 0, new_value: 0x0102_0304_0506_0708, combat_reward_id: 3, target_unit_id: 5002 },
    );
    check(
        e,
        "channel_update_loot",
        ServerChannelUpdateLoot { currency_id: currency::CREDITS, amount: 245, signature_bonus: 12 },
    );
    check(e, "generic_error", ServerGenericError { error: generic_error::VENDOR_NOT_ENOUGH_CASH });
}

#[test]
fn world_quest_messages() {
    use starcore_protocol::messages::player::{ItemLocation, ServerQuestInit};
    use starcore_protocol::messages::quest::*;
    let v = vectors();
    let e = &v["world_quest"];

    fn client<M: message::ClientMessage + std::fmt::Debug>(e: &Value, key: &str) -> M {
        let data = bytes(&e[key]);
        let mut r = BitReader::new(&data);
        let read = M::read(&mut r).unwrap();
        assert!(r.bytes_remaining() <= 1, "{key}: payload not fully read");
        read
    }
    assert_eq!(
        client::<ClientQuestAccept>(e, "client_quest_accept"),
        ClientQuestAccept { item_location: ItemLocation { location: NO_ITEM_LOCATION, bag_index: 0 }, quest_id: 5123 }
    );
    assert_eq!(
        client::<ClientQuestComplete>(e, "client_quest_complete"),
        ClientQuestComplete { quest_id: 5123, reward_selection: 4321, is_communicator_msg: true }
    );
    assert_eq!(client::<ClientQuestAbandon>(e, "client_quest_abandon"), ClientQuestAbandon { quest_id: 5123 });
    assert_eq!(
        client::<ClientQuestSetTracked>(e, "client_quest_set_tracked"),
        ClientQuestSetTracked { quest_id: 5123, tracked: true }
    );
    assert_eq!(
        client::<ClientQuestSetIgnore>(e, "client_quest_set_ignore"),
        ClientQuestSetIgnore { quest_id: 5123, ignore: true }
    );
    assert_eq!(client::<ClientQuestRetry>(e, "client_quest_retry"), ClientQuestRetry { quest_id: 5123 });
    assert_eq!(
        client::<ClientCommunicatorAction>(e, "client_communicator_action"),
        ClientCommunicatorAction { quest_id: 5123, engaged: true }
    );
    assert_eq!(
        client::<ClientActivateUnitCast>(e, "client_activate_unit_cast"),
        ClientActivateUnitCast { client_spell_cast_unique_id: 77, unit_id: 5002 }
    );
    assert_eq!(client::<ClientActivateUnit>(e, "client_activate_unit"), ClientActivateUnit { unit_id: 5002 });

    check(
        e,
        "quest_init",
        ServerQuestInit {
            completed: vec![
                QuestComplete { quest_id: 5123, completed_today: true },
                QuestComplete { quest_id: 12, completed_today: false },
            ],
            inactive: vec![QuestInactive { quest_id: 0x7FFF, state: quest_state::MENTIONED }],
            active: vec![
                QuestActive {
                    quest_id: 4000,
                    state: quest_state::ACCEPTED,
                    quest_objective_id: 0x0102_0304,
                    flags: quest_state_flags::TRACKED,
                    objectives: vec![
                        QuestObjectiveProgress { progress: 3, time_elapsed: 5 },
                        QuestObjectiveProgress { progress: 1000, time_elapsed: 0x0A0B_0C0D },
                    ],
                    quest_time_elapsed: 90000,
                },
                QuestActive { quest_id: 4001, state: quest_state::ACHIEVED, ..Default::default() },
            ],
            daily_random_seed: 0x1122_3344_5566_7788,
        },
    );
    check(
        e,
        "quest_state_change",
        ServerQuestStateChange {
            quest_id: 5123,
            quest_state: u32::from(quest_state::BOTCHED),
            quest_objective_id: 0x0102_0304,
        },
    );
    check(
        e,
        "quest_objective_update",
        ServerQuestObjectiveUpdate { quest_id: 5123, quest_objective_index: 2, completed: 750 },
    );
    check(e, "dialog_start", ServerDialogStart { dialog_unit_id: 5002, unused: true });
    check(
        e,
        "communicator_message",
        ServerCommunicatorMessage { communicator_messages_id: 0x4ABC, check_conditions: true },
    );
}

#[test]
fn world_chat_channel_messages() {
    use starcore_protocol::messages::chat::*;
    let v = vectors();
    let e = &v["world_chat"];

    fn client<M: message::ClientMessage + std::fmt::Debug>(e: &Value, key: &str) -> M {
        let data = bytes(&e[key]);
        let mut r = BitReader::new(&data);
        let read = M::read(&mut r).unwrap();
        assert!(r.bytes_remaining() <= 1, "{key}: payload not fully read");
        read
    }
    let custom = Channel { channel_type: 18, chat_id: 77 };
    assert_eq!(
        client::<ClientChatWhisper>(e, "client_whisper"),
        ClientChatWhisper {
            to_name: "Étoile Filante".into(),
            to_realm_name: String::new(),
            message: "Psst !".into(),
            formats: vec![],
            chat_message_id: 42,
            is_account_whisper: true,
        }
    );
    assert_eq!(
        client::<ClientChatJoin>(e, "client_join"),
        ClientChatJoin { channel_type: 18, name: "Rôlistes".into(), password: "secret".into(), order: 3 }
    );
    assert_eq!(
        client::<ClientChatLeave>(e, "client_leave"),
        ClientChatLeave { channel: Channel { channel_type: 18, chat_id: 0x0102_0304_0506_0708 } }
    );
    assert_eq!(client::<ClientChatList>(e, "client_list"), ClientChatList { channel: custom });
    assert_eq!(
        client::<ClientChatKick>(e, "client_kick"),
        ClientChatKick { channel: custom, character_name: "Gêneur".into() }
    );
    assert_eq!(
        client::<ClientChatModerator>(e, "client_moderator"),
        ClientChatModerator { channel: custom, character_name: "Aide".into(), make_moderator: true }
    );
    assert_eq!(
        client::<ClientChatMute>(e, "client_mute"),
        ClientChatMute { channel: custom, character_name: "Bavard".into(), muted: true }
    );
    assert_eq!(
        client::<ClientChatOwner>(e, "client_owner"),
        ClientChatOwner { channel: custom, character_name: "Héritier".into() }
    );
    assert_eq!(
        client::<ClientChatPassword>(e, "client_password"),
        ClientChatPassword { channel: custom, password: "nouveau".into() }
    );

    check(
        e,
        "whisper_fail",
        ServerChatWhisperFail { character_to: "Absent".into(), is_account_whisper: true, chat_message_id: 42 },
    );
    check(
        e,
        "join_result",
        ServerChatJoinResult {
            channel_type: 18,
            name: "Rôlistes".into(),
            result: chat_result::TOO_MANY_CUSTOM_CHANNELS,
        },
    );
    check(
        e,
        "join",
        ServerChatJoin {
            channel: custom,
            name: "Rôlistes".into(),
            member_count: 3,
            flags: member_flags::OWNER | member_flags::MODERATOR,
            order: 2,
        },
    );
    check(e, "leave", ServerChatLeave { channel: custom, leave: leave_reason::KICKED });
    check(
        e,
        "list",
        ServerChatList {
            channel_type: 18,
            chat_id: 77,
            members: ChatMembers(vec![("Étoile".into(), member_flags::OWNER), ("Aide".into(), member_flags::MUTED)]),
        },
    );
    check(
        e,
        "action",
        ServerChatAction {
            channel: custom,
            name_actor: "Étoile".into(),
            name_acted_on: "Aide".into(),
            action: chat_action::ADD_MODERATOR,
        },
    );
    check(e, "zone_change", ServerChatZoneChange { world_zone_id: 0x4ABC });
}

#[test]
fn world_who_messages() {
    use starcore_protocol::messages::who::*;
    let v = vectors();
    let e = &v["world_who"];

    let data = bytes(&e["client_who_request"]);
    let mut r = BitReader::new(&data);
    let request = <ClientWhoRequest as message::ClientMessage>::read(&mut r).unwrap();
    assert!(r.bytes_remaining() <= 1, "client_who_request: payload not fully read");
    assert_eq!(
        request,
        ClientWhoRequest {
            parameters: vec![
                WhoParameter::Level { bottom: 10, top: 21 },
                WhoParameter::Race(3),
                WhoParameter::Path(2),
                WhoParameter::Class(5),
                WhoParameter::Zone(0x1234),
                WhoParameter::Guild("Guilde".into()),
                WhoParameter::Player("Joueur".into()),
                WhoParameter::Combo {
                    search: "rech".into(),
                    race: 0,
                    path: NO_PATH,
                    class: 7,
                    world_zone_id: 0,
                    world_zone_id2: 0,
                },
                WhoParameter::Faction(166),
            ],
            parameter_group_counts: vec![2, 5],
        }
    );
    check(
        e,
        "who_response",
        ServerWhoResponse {
            players: vec![
                WhoPlayer {
                    name: "Étoile".into(),
                    realm: "StarCore".into(),
                    level: 50,
                    race: 16,
                    class: 4,
                    sex: 1,
                    faction: 167,
                    path: 3,
                    zone: 0x4ABC,
                },
                WhoPlayer { name: "B".into(), level: 1, zone: 1, ..Default::default() },
            ],
            result: who_result::PARTIAL,
        },
    );
}

#[test]
fn world_friendship_messages() {
    use starcore_protocol::messages::friendship::*;
    use starcore_protocol::messages::info::*;
    use starcore_protocol::messages::world::Identity;
    let v = vectors();
    let e = &v["world_friendship"];
    let id = |id| Identity { realm_id: 1, id };

    let add: ClientFriendshipAddByName = client_payload(&bytes(&e["client_add_by_name"]));
    assert_eq!(
        add,
        ClientFriendshipAddByName {
            name: "Étoile Filante".into(),
            realm_name: String::new(),
            friendship_type: friendship_type::RIVAL,
            note: "rivale".into(),
        }
    );
    let add: ClientFriendshipAddByIdentity = client_payload(&bytes(&e["client_add_by_identity"]));
    assert_eq!(add.target, id(0x0102030405060708));
    assert_eq!(add.friendship_type, friendship_type::IGNORE);
    let response: ClientFriendshipInviteResponse = client_payload(&bytes(&e["client_invite_response"]));
    assert_eq!(response, ClientFriendshipInviteResponse { invite_id: 77, response: friendship_response::IGNORE });
    let seen: ClientFriendshipInviteMarkSeen = client_payload(&bytes(&e["client_invite_mark_seen"]));
    assert_eq!(seen.invite_ids, [5, 6]);
    let locations: ClientFriendshipGetLocations = client_payload(&bytes(&e["client_get_locations"]));
    assert_eq!(locations, ClientFriendshipGetLocations { friends: vec![id(9)], account_friend_ids: vec![3, 4] });
    let remove: ClientFriendshipRemoveByIdentity = client_payload(&bytes(&e["client_remove_by_identity"]));
    assert_eq!(
        remove,
        ClientFriendshipRemoveByIdentity { identity: id(12), friendship_type: friendship_type::FRIEND_AND_RIVAL }
    );
    let note: ClientFriendshipAccountSetPrivateData = client_payload(&bytes(&e["client_account_set_private_data"]));
    assert_eq!(
        note,
        ClientFriendshipAccountSetPrivateData { account_friend_id: 31, unused: 2, private_note: "note privée".into() }
    );
    let info: ClientPlayerInfoRequest = client_payload(&bytes(&e["client_player_info_request"]));
    assert_eq!(info, ClientPlayerInfoRequest { request_type: request_type::FRIEND, identity: id(40) });

    let friend = FriendData {
        friendship_id: 3,
        identity: id(40),
        note: "amie".into(),
        friendship_type: friendship_type::FRIEND_AND_RIVAL,
    };
    let character = CharacterData {
        name: "Étoile".into(),
        identity: id(40),
        class: 4,
        race: 16,
        path: 3,
        level: 50,
        world_zone_id: 0x4ABC,
        faction: 167,
    };
    let other = FriendData { friendship_id: 4, identity: id(41), ..Default::default() };
    check(e, "list", ServerFriendshipList { friends: vec![friend.clone(), other] });
    check(e, "add", ServerFriendshipAdd { friend });
    check(e, "remove", ServerFriendshipRemove { friendship_id: 3 });
    check(e, "type_update", ServerFriendshipTypeUpdate { friendship_id: 3, friendship_type: friendship_type::RIVAL });
    check(e, "set_note", ServerFriendshipSetNote { friendship_id: 3, note: "note".into() });
    check(
        e,
        "invite_list",
        ServerFriendshipInviteList {
            invites: vec![FriendInvite {
                invite_id: 11,
                identity: id(40),
                seen: 1,
                expiry_in_days: 6.75,
                note: "salut".into(),
                name: "Étoile".into(),
                class: 3,
                path: 1,
                level: 12,
            }],
        },
    );
    check(e, "invite_remove", ServerFriendshipInviteRemove { invite_id: 11 });
    check(e, "level_update", ServerFriendshipLevelUpdate { identity: id(40), level: 13 });
    check(e, "last_online_update", ServerFriendshipLastOnlineUpdate { identity: id(40), last_online_in_days: -0.25 });
    check(
        e,
        "location_update",
        ServerFriendshipLocationUpdate { locations: FriendLocations(vec![(3, 0x1234), (4, 0)]) },
    );
    check(e, "result", ServerFriendshipResult { message: String::new(), result: friendship_result::PLAYER_ON_IGNORED });
    check(e, "ignore_strangers_state", ServerFriendshipIgnoreStrangersState { flags: IGNORE_STRANGERS });
    check(
        e,
        "account_list",
        ServerFriendshipAccountList {
            friends: vec![
                AccountFriend {
                    account_id: 7,
                    account_friend_id: 8,
                    public_note: "en ligne".into(),
                    days_since_last_login: -1.5,
                    private_note: "copine".into(),
                    display_name: "joueur@starhome.local".into(),
                    presence: presence::BUSY,
                    characters: vec![character.clone()],
                },
                AccountFriend { account_id: 9, account_friend_id: 10, ..Default::default() },
            ],
        },
    );
    check(
        e,
        "account_invite_list",
        ServerFriendshipAccountInviteList {
            account_id: 7,
            invites: vec![AccountInvite {
                account_friend_invite_id: 12,
                friendship_type: 0,
                display_name: "Pseudo".into(),
                note: "coucou".into(),
                days_until_expired: 7.0,
                seen: 1,
            }],
        },
    );
    check(
        e,
        "account_invite_remove",
        ServerFriendshipAccountInviteRemove { account_id: 7, account_friend_invite_id: 12 },
    );
    check(
        e,
        "account_update",
        ServerFriendshipAccountUpdate { account_id: 7, presence: presence::AWAY, characters: vec![character] },
    );
    check(
        e,
        "account_presence_update",
        ServerFriendshipAccountPresenceUpdate { account_id: 7, presence: presence::INVISIBLE },
    );
    check(
        e,
        "account_last_online_update",
        ServerFriendshipAccountLastOnlineUpdate { account_id: 7, days_since_last_online: 2.5 },
    );
    check(
        e,
        "account_character_level_update",
        ServerFriendshipAccountCharacterLevelUpdate { account_id: 7, character: id(40), level: 14 },
    );
    check(
        e,
        "account_character_zone_changed",
        ServerFriendshipAccountCharacterZoneChanged {
            zones: vec![AccountCharacterZone { account_friend_id: 8, character: id(40), world_zone_id: 0x1234 }],
        },
    );
    check(
        e,
        "account_display_name_update",
        ServerFriendshipAccountDisplayNameUpdate { account_id: 7, display_name: "Pseudo".into() },
    );
    check(
        e,
        "account_personal_status",
        ServerFriendshipAccountPersonalStatus {
            public_status: "statut".into(),
            nickname: "Pseudo".into(),
            presence: presence::AWAY,
            block_stranger_requests: true,
        },
    );
    check(
        e,
        "account_private_note",
        ServerFriendshipAccountPrivateNote { account_id: 7, private_note: "privée".into() },
    );
    check(
        e,
        "account_public_note",
        ServerFriendshipAccountPublicNote { account_id: 7, public_note: "publique".into() },
    );
    check(e, "account_removed", ServerFriendshipAccountRemoved { account_friend_id: 8 });
    let base = |name: &str, faction| PlayerInfoBase { result: 0, identity: id(40), name: name.into(), faction };
    check(e, "player_info_basic", ServerPlayerInfoBasicResponse { base: base("Étoile", 166) });
    check(
        e,
        "player_info_full",
        ServerPlayerInfoFullResponse {
            base: base("Étoile", 167),
            is_class_path_set: true,
            path: 2,
            class: 1,
            level: 20,
            is_last_logged_on_in_days_set: true,
            last_logged_in_days: -3.5,
        },
    );
    check(
        e,
        "player_info_missing",
        ServerPlayerInfoBasicResponse { base: PlayerInfoBase { result: 1, identity: id(41), ..Default::default() } },
    );
}

#[test]
fn world_group_messages() {
    use starcore_protocol::messages::entity::PackedF32;
    use starcore_protocol::messages::group::*;
    use starcore_protocol::messages::world::Identity;
    let v = vectors();
    let e = &v["world_group"];
    let id = |id| Identity { realm_id: 1, id };

    let invite: ClientGroupInvite = client_payload(&bytes(&e["client_invite"]));
    assert_eq!(invite, ClientGroupInvite { name: "Étoile".into(), realm_name: String::new() });
    let response: ClientGroupInviteResponse = client_payload(&bytes(&e["client_invite_response"]));
    assert_eq!(response, ClientGroupInviteResponse { group_id: 0x1122334455667788, accept: true, unk1: 7 });
    let request: ClientGroupRequestJoin = client_payload(&bytes(&e["client_request_join"]));
    assert_eq!(request, ClientGroupRequestJoin { name: "Chef".into(), realm_name: "StarCore".into() });
    let answer: ClientGroupRequestJoinResponse = client_payload(&bytes(&e["client_request_join_response"]));
    assert_eq!(answer, ClientGroupRequestJoinResponse { group_id: 9, accept: true, invitee_name: "Étoile".into() });
    let kick: ClientGroupKick = client_payload(&bytes(&e["client_kick"]));
    assert_eq!(kick, ClientGroupKick { group_id: 9, target: id(41) });
    let leave: ClientGroupLeave = client_payload(&bytes(&e["client_leave"]));
    assert_eq!(leave, ClientGroupLeave { group_id: 9, disband: true });
    let promote: ClientGroupPromote = client_payload(&bytes(&e["client_promote"]));
    assert_eq!(promote, ClientGroupPromote { group_id: 9, target: id(42) });
    let flags: ClientGroupFlagsChanged = client_payload(&bytes(&e["client_flags_changed"]));
    assert_eq!(
        flags,
        ClientGroupFlagsChanged {
            group_id: 9,
            flags: group_flags::OPEN_WORLD | group_flags::RAID | group_flags::JOIN_REQUEST_CLOSED
        }
    );
    let role: ClientGroupSetRole = client_payload(&bytes(&e["client_set_role"]));
    assert_eq!(
        role,
        ClientGroupSetRole {
            group_id: 9,
            target: id(41),
            current_flags: member_flags::CAN_MARK,
            changed_flag: member_flags::HEALER
        }
    );
    let rules: ClientGroupLootRulesChange = client_payload(&bytes(&e["client_loot_rules_change"]));
    assert_eq!(
        rules,
        ClientGroupLootRulesChange {
            group_id: 9,
            under_threshold: loot_rule::FREE_FOR_ALL,
            threshold_and_over: loot_rule::MASTER,
            threshold: 4,
            harvest: harvest_rule::ROUND_ROBIN
        }
    );
    let mark: ClientGroupMark = client_payload(&bytes(&e["client_mark"]));
    assert_eq!(mark, ClientGroupMark { marker: 5, unit_id: 0x1234 });
    let ready: ClientGroupSendReadyCheck = client_payload(&bytes(&e["client_send_ready_check"]));
    assert_eq!(ready, ClientGroupSendReadyCheck { group_id: 9, message: "Prêts ?".into() });

    let character = GroupCharacter {
        name: "Étoile".into(),
        faction: 167,
        race: 16,
        class: 4,
        sex: 1,
        level: 50,
        effective_level: 42,
        path: 3,
        unknown4: 0x1ABCD,
        group_member_id: 0x1234,
        stats: Default::default(),
        mentoring_target: id(43),
        unknown10: 10,
        unknowns: [11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22],
        realm: 1,
        world_zone_id: 0x4ABC,
        map_id: 870,
        phase_id: 1,
        synced_to_group: true,
        unknown28: 28,
        unknown29: 29,
        unknown_list: vec![GroupUnknown { unknown30: 0x7ABC, unknown31: 0xBEEF }],
    };
    let plain = |name: &str| GroupCharacter {
        name: name.into(),
        faction: 166,
        race: 1,
        class: 1,
        sex: 0,
        level: 3,
        path: 0,
        realm: 1,
        world_zone_id: 2,
        map_id: 426,
        phase_id: 1,
        synced_to_group: true,
        ..Default::default()
    };
    let leader =
        GroupMember { identity: id(40), flags: member_flags::ADMIN, member: character.clone(), group_index: 1 };
    let member = GroupMember {
        identity: id(41),
        flags: member_flags::CAN_MARK | member_flags::DISCONNECTED | member_flags::TANK,
        member: plain("B"),
        group_index: 2,
    };
    let group = Group {
        group_id: 0x1122334455667788,
        flags: group_flags::OPEN_WORLD | group_flags::JOIN_REQUEST_OPEN,
        max_group_size: 5,
        loot_rule: loot_rule::NEED_BEFORE_GREED,
        loot_rule_threshold: loot_rule::ROUND_ROBIN,
        loot_threshold: loot_threshold::GOOD,
        loot_rule_harvest: harvest_rule::FIRST_TAGGER,
        members: vec![leader, member.clone()],
        leader: id(40),
        realm_id: 1,
        markers: vec![
            MarkerInfo { marker: marker::BOMB, unit_id: 0x1234 },
            MarkerInfo { marker: marker::UFO, unit_id: 7 },
        ],
    };
    check(
        e,
        "invite_result",
        ServerGroupInviteResult { group_id: 9, name: "Étoile".into(), result: invite_result::PVP_FLAG_RESTRICTION },
    );
    check(
        e,
        "invite_received",
        ServerGroupInviteReceived {
            group_id: 9,
            leader_index: 0,
            inviter_index: 1,
            members: vec![character, plain("B")],
        },
    );
    check(e, "join", ServerGroupJoin { target: id(41), group });
    check(
        e,
        "join_empty",
        ServerGroupJoin { target: id(40), group: Group { group_id: 9, leader: id(40), ..Default::default() } },
    );
    check(e, "leave", ServerGroupLeave { group_id: 9, reason: remove_reason::DISBAND });
    check(e, "member_add", ServerGroupMemberAdd { group_id: 9, unknown0: 3, added: member });
    check(e, "remove", ServerGroupRemove { group_id: 9, unk0: 4, target: id(41), reason: remove_reason::KICKED });
    check(e, "promote", ServerGroupPromote { group_id: 9, leader_index: 2, new_leader: id(41) });
    check(
        e,
        "member_flags_changed",
        ServerGroupMemberFlagsChanged {
            group_id: 9,
            member_index: 5,
            target: id(41),
            flags: member_flags::ADMIN | member_flags::READY,
            from_promotion: true,
        },
    );
    check(
        e,
        "flags_changed",
        ServerGroupFlagsChanged { group_id: 9, unk0: 6, flags: group_flags::RAID | group_flags::REFERRALS_CLOSED },
    );
    check(
        e,
        "max_size_change",
        ServerGroupMaxSizeChange { group_id: 9, flags: group_flags::OPEN_WORLD | group_flags::RAID, max_size: 20 },
    );
    check(
        e,
        "loot_rules_change",
        ServerGroupLootRulesChange {
            group_id: 9,
            unknown_dword: 8,
            under_threshold: loot_rule::ROUND_ROBIN,
            threshold_and_over: loot_rule::MASTER,
            threshold: 7,
            harvest: harvest_rule::FIRST_TAGGER,
        },
    );
    check(
        e,
        "action_result",
        ServerGroupActionResult { group_id: 9, target: id(41), result: action_result::MARKING_NOT_PERMITTED },
    );
    check(
        e,
        "request_join_response",
        ServerGroupRequestJoinResponse {
            group_id: 9,
            member: GroupMember { identity: id(42), member: plain("C"), ..Default::default() },
        },
    );
    check(
        e,
        "request_join_result",
        ServerGroupRequestJoinResult {
            group_id: 9,
            name: "Chef".into(),
            result: invite_result::LEADER_OFFLINE,
            is_join: true,
        },
    );
    check(e, "referral", ServerGroupReferral { group_id: 9, invitee: id(42), invitee_name: "C".into() });
    check(e, "send_ready_check", ServerGroupSendReadyCheck { group_id: 9, invoker: id(40), message: "Prêts ?".into() });
    check(e, "mark_unit", ServerGroupMarkUnit { group_id: 9, marker: 7, unit_id: 0x1234 });
    check(
        e,
        "member_stat_update",
        ServerGroupMemberStatUpdate {
            group_id: 9,
            target: id(41),
            level: 50,
            effective_level: 49,
            unk1: 0x1FFFF,
            group_member_id: 7,
            stats: Default::default(),
            health: PackedF32(1234.0),
            health_max: PackedF32(2000.0),
            shield: PackedF32(0.5),
            shield_max: PackedF32(300.0),
            interrupt_armor: PackedF32(1.0),
            interrupt_armor_max: PackedF32(2.0),
            absorption: PackedF32(3.0),
            absorption_max: PackedF32(4.0),
            mana: PackedF32(100.0),
            mana_max: PackedF32(1000.0),
            healing_absorb: PackedF32(5.0),
            healing_absorb_max: PackedF32(6.0),
            phase_flags1: 1,
            phase_flags2: 3,
            path: 2,
        },
    );
    check(
        e,
        "position_update",
        ServerGroupPositionUpdate {
            group_id: 9,
            world_id: 870,
            updates: GroupPositions(vec![
                GroupPosition { identity: id(40), position: [1.5, -2.25, 3.0], world_zone_id: 0x4ABC, flags: 2 },
                GroupPosition { identity: id(41), position: [-100.0, 0.0, 4096.5], world_zone_id: 2, flags: 0 },
            ]),
        },
    );
    check(
        e,
        "update_player_realm",
        ServerGroupUpdatePlayerRealm {
            group_id: 9,
            target: id(41),
            realm_id: 1,
            zone_id: 0x4ABC,
            map_id: 870,
            phase_id: 1,
            synced_to_group: true,
        },
    );
    check(e, "entity_group_association", ServerEntityGroupAssociation { unit_id: 0x1234, group_id: 9 });
}

#[test]
fn world_guild_messages() {
    use starcore_protocol::messages::guild::*;
    use starcore_protocol::messages::world::Identity;
    let v = vectors();
    let e = &v["world_guild"];
    let id = |id| Identity { realm_id: 1, id };
    let part = |part_id, a, b, c| StandardPart { part_id, dye_color_ramp_ids: [a, b, c] };

    let register: ClientGuildRegister = client_payload(&bytes(&e["client_register"]));
    let standard = GuildStandard {
        background: part(4, 1, 2, 3),
        foreground: part(105, 16383, 0, 0),
        scan_lines: part(200, 9, 8, 7),
    };
    let registered = GuildStandard { foreground: part(105, 16383, 0, 7), ..standard };
    assert_eq!(
        register,
        ClientGuildRegister {
            interaction_unit_id: 0x1234,
            guild_type: guild_type::GUILD,
            name: "Les Étoiles".into(),
            master_title: "Maître".into(),
            council_title: "Conseil".into(),
            member_title: "Membre".into(),
            standard: registered,
            alternate_cost: true,
        }
    );
    let operation: ClientGuildOperation = client_payload(&bytes(&e["client_operation"]));
    assert_eq!(
        operation,
        ClientGuildOperation {
            guild: id(0x1122334455667788),
            rank: 9,
            data: 0x8877665544332211,
            text: "Étoile".into(),
            operation: operation::MAKE_LEADER,
        }
    );
    let response: ClientGuildInviteResponse = client_payload(&bytes(&e["client_invite_response"]));
    assert_eq!(response, ClientGuildInviteResponse { accepted: true });
    let holomark: ClientGuildHolomarkUpdate = client_payload(&bytes(&e["client_holomark_update"]));
    assert_eq!(
        holomark,
        ClientGuildHolomarkUpdate { left_hidden: true, right_hidden: false, back_hidden: true, distance_near: true }
    );

    let rank = |name: &str, permissions, bank, money, repair| GuildRank {
        name: name.into(),
        permissions,
        bank_withdrawal_permissions: bank,
        money_withdrawal_limit: money,
        repair_limit: repair,
    };
    let mut ranks: [GuildRank; 10] = Default::default();
    ranks[0] = rank("Maître", rank_permission::LEADER, u64::MAX, u64::MAX, u64::MAX);
    ranks[1] = rank("Conseil", rank_permission::COUNCIL, 1, 2, 3);
    ranks[9] = rank("Membre", rank_permission::MEMBER_CHAT, 0, 0, 0);
    let mut unlocked_perks = [0u8; 16];
    unlocked_perks[0] = 0x01;
    unlocked_perks[1] = 0x02;
    unlocked_perks[15] = 0x80;
    let mut bank_tab_names: [String; 10] = Default::default();
    bank_tab_names[0] = "Un".into();
    bank_tab_names[9] = "Dix".into();
    let data = GuildData {
        guild_id: 0x1122334455667788,
        name: "Les Étoiles".into(),
        flags: guild_flags::TAXES | guild_flags::RECRUITING,
        guild_type: guild_type::GUILD,
        ranks,
        standard,
        member_count: 2,
        online_member_count: 1,
        influence: 3,
        bonus_influence_remaining: 4,
        money: 0x0102030405060708,
        war_coins: 5,
        bank_tab_count: 6,
        bank_tab_names,
        unlocked_perks,
        active_perks: vec![ActivePerk { perk: 0x3ABC, end_time: 1.5 }],
        info: GuildInfo {
            message_of_the_day: "Bienvenue !".into(),
            info: "Une guilde.".into(),
            queue_state: 6,
            pvp_rating: PvpRating { wins: 1, losses: 2, draws: 3, rating: 4, season: 5, k_factor: 6 },
            creation_days: -12.25,
        },
    };
    let member = |identity, name: &str, rank| GuildMember {
        identity,
        rank,
        name: name.into(),
        sex: 1,
        class: 4,
        path: 3,
        level: 50,
        last_logout_days: -2.5,
        pvp_wins: 1,
        pvp_losses: 2,
        pvp_draws: 3,
        note: "Note".into(),
        recruitment_availability: 2,
        community_plot: 4,
    };
    let withdrawals = GuildWithdrawalInfo {
        money_withdrawn_today: 7,
        tab_withdraw_counts: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        repair_money_today: 8,
    };
    let circle = GuildData { guild_id: 9, name: "Cercle".into(), guild_type: guild_type::CIRCLE, ..Default::default() };
    let plain = GuildMember { identity: id(40), rank: 9, name: "Étoile".into(), ..Default::default() };
    check(
        e,
        "init",
        ServerGuildInit {
            list: GuildList {
                show_nameplate_index: 1,
                guilds: vec![
                    (data.clone(), member(id(40), "Étoile", 0), withdrawals),
                    (circle, plain, GuildWithdrawalInfo::default()),
                ],
            },
        },
    );
    check(e, "init_empty", ServerGuildInit::default());
    check(
        e,
        "join",
        ServerGuildJoin { guild: data, member: member(id(40), "Étoile", 0), withdrawals, show_nameplate: false },
    );
    check(
        e,
        "roster",
        ServerGuildRoster {
            guild: id(0x1122334455667788),
            members: vec![member(id(40), "Étoile", 0), member(id(41), "B", 9)],
            done: true,
        },
    );
    check(
        e,
        "result",
        ServerGuildResult {
            guild: id(9),
            reference_id: 3,
            target_name: "Étoile".into(),
            result: guild_result::INVITE_SENT,
        },
    );
    check(e, "remove", ServerGuildRemove { guild: id(9) });
    check(
        e,
        "member_remove",
        ServerGuildMemberRemove { guild: id(9), member: id(41), member_count: 2, online_member_count: 1 },
    );
    check(
        e,
        "member_change",
        ServerGuildMemberChange {
            guild: id(9),
            member: member(id(41), "B", 9),
            member_count: 3,
            online_member_count: 2,
        },
    );
    let mut ranks: [GuildRank; 10] = Default::default();
    ranks[0] = rank("Maître", rank_permission::LEADER, 0, 0, 0);
    check(e, "rank_change", ServerGuildRankChange { guild: id(9), ranks });
    check(
        e,
        "flags_update",
        ServerGuildFlagsUpdate { guild: id(9), flags: guild_flags::TAXES | guild_flags::COMMUNITY_PRIVATE },
    );
    check(
        e,
        "invite",
        ServerGuildInvite {
            inviter_name: "Étoile".into(),
            guild_name: "Les Étoiles".into(),
            flags: guild_flags::RECRUITING,
            guild_type: guild_type::WAR_PARTY,
            unused: 0x0102030405060708,
        },
    );
    check(e, "motd_update", ServerGuildMotdUpdate { guild: id(9), message_of_the_day: "Bienvenue !".into() });
    check(e, "info_message_update", ServerGuildInfoMessageUpdate { guild: id(9), info: "Une guilde.".into() });
    check(
        e,
        "unit_nameplate_changed",
        ServerUnitGuildNameplateChanged {
            unit_id: 0x1234,
            guild_name: "Les Étoiles".into(),
            guild_type: guild_type::ARENA_TEAM_5V5,
        },
    );
    check(e, "unit_nameplate_none", ServerUnitGuildNameplateChanged { unit_id: 0x1234, ..Default::default() });
    check(
        e,
        "unit_member_of_guild_change",
        ServerUnitMemberOfGuildChange { unit_id: 0x1234, guild_ids: vec![9, 0x1122334455667788] },
    );
}

#[test]
fn world_mail_messages() {
    use starcore_protocol::messages::mail::*;
    use starcore_protocol::messages::world::Identity;
    let v = vectors();
    let e = &v["world_mail"];
    let mail_id = 0x1122334455667788;

    let sent: ClientMailSend = client_payload(&bytes(&e["client_send"]));
    let mut items: [u64; MAX_ATTACHMENTS] = std::array::from_fn(|i| 0x1000000000000000 + i as u64);
    items[4] = 0;
    assert_eq!(
        sent,
        ClientMailSend {
            name: "Étoile".into(),
            realm: "StarCore".into(),
            subject: "Un colis".into(),
            message: "Pour toi.\nÀ bientôt !".into(),
            credits_sent: 0x0102030405060708,
            cash_on_delivery: 0x1112131415161718,
            delivery_speed: delivery_speed::DAY,
            mailbox_unit_id: 0x1234,
            items,
        }
    );
    let list = bytes(&e["client_mail_list"]);
    assert_eq!(client_payload::<ClientMailDelete>(&list), ClientMailDelete { mail_ids: vec![9, mail_id] });
    assert_eq!(client_payload::<ClientMailOpen>(&list), ClientMailOpen { mail_ids: vec![9, mail_id] });
    let mail_and_box = bytes(&e["client_mail_and_box"]);
    assert_eq!(
        client_payload::<ClientMailPayCod>(&mail_and_box),
        ClientMailPayCod { mail_id, mailbox_unit_id: 0x1234 }
    );
    assert_eq!(
        client_payload::<ClientMailTakeCash>(&mail_and_box),
        ClientMailTakeCash { mail_id, mailbox_unit_id: 0x1234 }
    );
    assert_eq!(client_payload::<ClientMailReturn>(&bytes(&e["client_return"])), ClientMailReturn { mail_id });
    assert_eq!(
        client_payload::<ClientMailTakeAllFromSelection>(&bytes(&e["client_take_all"])),
        ClientMailTakeAllFromSelection { mail_ids: vec![9, mail_id], mailbox_unit_id: 0x1234 }
    );
    assert_eq!(
        client_payload::<ClientMailTakeAttachment>(&bytes(&e["client_take_attachment"])),
        ClientMailTakeAttachment { mail_id, index: 3, mailbox_unit_id: 0x1234 }
    );

    check(
        e,
        "available",
        ServerMailAvailable {
            new_mail: true,
            mails: vec![
                MailEntry {
                    mail_id,
                    sender_type: sender_type::PLAYER,
                    content_type: content_type::PLAYER_MESSAGE,
                    subject: "Un colis".into(),
                    message: "Pour toi.".into(),
                    currency_type: 1,
                    currency_amount: 0x0102030405060708,
                    cash_on_delivery: 9,
                    expiry_days: 29.5,
                    flags: mail_flags::IS_READ | mail_flags::NOT_RETURNABLE,
                    sender: Identity { realm_id: 1, id: 40 },
                    attachments: vec![
                        MailAttachment {
                            item2_id: 200001,
                            stack_count: 3,
                            charges: 2,
                            random_circuit_data: 0x2122232425262728,
                            random_glyph_data: 0x31323334,
                            threshold_data: 0x4142434445464748,
                            unknown7: 99999,
                            microchip_item2_ids: [1, 2, 3, 4, 5],
                            glyph_item2_ids: [6, 7, 8, 9, 10, 11, 12, 13],
                        },
                        MailAttachment { item2_id: 28, stack_count: 1, ..Default::default() },
                    ],
                    ..Default::default()
                },
                MailEntry {
                    mail_id: 10,
                    sender_type: sender_type::CREATURE,
                    content_type: content_type::ACCOUNT_ITEM,
                    subject_text_id: 1234567,
                    body_text_id: 7654,
                    from_creature_id: 65432,
                    expiry_days: 30.0,
                    ..Default::default()
                },
            ],
        },
    );
    check(e, "available_old", ServerMailAvailable::default());
    check(e, "result", ServerMailResult { action: action::PAY_COD, mail_id, result: mail_error::INSUFFICIENT_FUNDS });
    check(
        e,
        "take_attachment",
        ServerMailTakeAttachment { mail_id, result: mail_error::ITEM_INVENTORY_FULL, index: 3 },
    );
    check(e, "unavailable", ServerMailUnavailable { mail_id });
}
