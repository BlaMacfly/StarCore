//! The world server's game tables, loaded from a real client's extracted data. Set `STARCORE_TEST_DATA` (the folder
//! holding `tbl/`, e.g. `..\Server\Data`; a relative path starts at the repository root) and run
//! `cargo test -p starcore-world --test client_data -- --include-ignored`.

use starcore_database::rbac::permission;
use starcore_database::{AccountData, WorldEntity};
use starcore_protocol::message::{Packet, inner_packet};
use starcore_protocol::messages::entity::{ServerEntityCreate, entity_type};
use starcore_world::GameData;
use starcore_world::account::WorldAccount;
use starcore_world::entities::{NotSpawned, Spawner};
use std::path::PathBuf;

fn tbl_dir() -> PathBuf {
    let path = PathBuf::from(std::env::var_os("STARCORE_TEST_DATA").expect("set STARCORE_TEST_DATA"));
    let path =
        if path.is_relative() { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(path) } else { path };
    path.join("tbl")
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn game_data_of_the_client() {
    let game = GameData::load(&tbl_dir()).unwrap();
    assert!(game.items.len() > 50_000);

    // Every item with a known type resolves to a slot; level-scaled items mostly resolve to a look.
    let resolved = game.items.keys().filter(|&&id| game.item_display_id(id).is_some()).count();
    assert!(resolved * 100 / game.items.len() > 95, "{resolved} of {} items have a look", game.items.len());

    // Character slots of the 16042 client: 2, plus the BaseCharacterSlots entitlement.
    let account = |entitlements, permissions: &[u32]| WorldAccount {
        id: 1,
        email: "a@b.c".into(),
        data: AccountData { entitlements, permissions: permissions.iter().copied().collect(), ..Default::default() },
    };
    assert_eq!(account(vec![], &[]).character_slots(&game), 2);
    assert_eq!(account(vec![(12, 4)], &[]).character_slots(&game), 6);
    assert_eq!(account(vec![(12, 4)], &[permission::SIGNATURE]).character_slots(&game), 6);
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_creation_choice_of_the_client_builds() {
    use starcore_database::StartLocation;
    use starcore_protocol::messages::world::ClientCharacterCreate;
    use starcore_world::character_create::{Ids, build, start_locations};

    let game = GameData::load(&tbl_dir()).unwrap();
    for name in ["Étoile Filante", "Jean Dupont"] {
        assert!(game.names.is_valid(name), "{name} is refused");
    }

    // NexusForever's character_create rows cover starts 3, 4 and 5 for each race and faction with a race entry;
    // any location will do here.
    let mut rows = Vec::new();
    for entry in game.creation.values() {
        for creation_start in [3, 4, 5] {
            rows.push(StartLocation {
                race: entry.race_id as u8,
                faction: entry.faction_id as u16,
                creation_start,
                ..Default::default()
            });
        }
    }
    let starts = start_locations(rows);
    let ids = Ids::default();
    let (mut built, mut failures) = (0, Vec::new());
    for (&id, entry) in &game.creation {
        if ![3, 4, 5].contains(&entry.start) {
            continue;
        }
        if !game.customisation.validate(entry.race_id, entry.sex, entry.faction_id, &[]) {
            failures.push((id, "customisation"));
            continue;
        }
        let request = ClientCharacterCreate {
            character_creation_id: id,
            name: "Jean Dupont".into(),
            path: 1,
            ..Default::default()
        };
        match build(&game, &starts, &ids, 1, &request, entry) {
            Ok(character) => {
                assert!(!character.items.is_empty(), "creation {id} has no starting item");
                assert!(!character.spells.is_empty(), "class {} has no level 1 spell", entry.class_id);
                built += 1;
            }
            Err(reason) => failures.push((id, reason)),
        }
    }
    assert!(failures.is_empty(), "creation entries that do not build: {failures:?}");
    assert!(built > 200, "{built} creation entries built");
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn letters_have_a_price() {
    use starcore_database::NewItem;
    use starcore_world::mail::cost;

    let game = GameData::load(&tbl_dir()).unwrap();
    let item = NewItem { item_id: *game.items.keys().min().unwrap(), stack_count: 1, ..Default::default() };
    let plain = cost(&game, 0, &[]).unwrap();
    assert!(plain > 0);
    let with_items: Vec<u64> = (0..3).map(|speed| cost(&game, speed, &[item]).unwrap()).collect();
    assert!(with_items.iter().all(|&cost| cost > plain), "every delivery speed has its price");
    assert!(with_items.is_sorted_by(|fast, slow| fast > slow), "the faster the dearer");
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_class_enters_the_world() {
    use starcore_database::{CharacterDetails, StartLocation};
    use starcore_protocol::messages::world::ClientCharacterCreate;
    use starcore_world::character_create::{Ids, build, start_locations};
    use starcore_world::maps::Maps;
    use starcore_world::player::{Found, PlayerState, all_properties, entry_messages};

    let game = GameData::load(&tbl_dir()).unwrap();
    let rows = game
        .creation
        .values()
        .map(|e| StartLocation {
            race: e.race_id as u8,
            faction: e.faction_id as u16,
            creation_start: e.start as u8,
            ..Default::default()
        })
        .collect();
    let starts = start_locations(rows);
    let ids = Ids::default();
    let account = WorldAccount { id: 1, email: "a@b.c".into(), data: AccountData::default() };
    let mut classes = std::collections::BTreeSet::new();
    for (&id, entry) in game.creation.iter().filter(|(_, e)| e.start == 4) {
        let request = ClientCharacterCreate {
            character_creation_id: id,
            name: "Jean Dupont".into(),
            path: 1,
            ..Default::default()
        };
        let Ok(character) = build(&game, &starts, &ids, 1, &request, entry) else { continue };
        let items = character.items.len();
        let details = CharacterDetails { character, active_costume_index: -1, ..Default::default() };
        let player = PlayerState::new(&game, &[], details, &ids);
        assert_eq!(player.inventory.items().count(), items, "creation {id}: every starting item in its bag");
        assert_eq!(player.level, 1);
        assert_eq!(player.properties.len(), all_properties().count());
        // Level 1 has health and move speed from CreatureLevel and UnitProperty2.
        let property = |id: u8| player.properties.iter().find(|p| p.property == id).map_or(0.0, |p| p.value);
        assert!(property(7) > 0.0 && property(100) > 0.0, "class {}: base health and move speed", entry.class_id);
        assert!(player.spells.len() > 3, "class {}: {} spells", entry.class_id, player.spells.len());
        assert!(
            player.spells.iter().all(|(spell, _)| game.spell_types.contains_key(spell)),
            "class {}",
            entry.class_id
        );
        let messages = entry_messages(&player, &account, &game, 1, chrono::Utc::now(), 0, Found::default());
        assert!(messages.after_entities.len() > 30);
        classes.insert(entry.class_id);
    }
    assert_eq!(classes.len(), game.classes.len(), "a level 1 character of every class");

    // Base maps: NexusForever's file name for each world, most of which the extraction produced.
    let map_dir = tbl_dir().with_file_name("map");
    let found = game.world_assets.values().filter(|asset| map_dir.join(Maps::file_name(asset)).is_file()).count();
    assert!(found >= 100, "{found} worlds have a base map");
}

/// A level 1 character of each class casts each of its abilities, one world each, at a level 1 creature standing in
/// front of it, as the world updates: every ability resolves, and each class has some that hit.
#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_class_fights_with_its_level_one_abilities() {
    use starcore_database::{CharacterDetails, StartLocation};
    use starcore_protocol::messages::world::ClientCharacterCreate;
    use starcore_world::character_create::{Ids, build, start_locations};
    use starcore_world::entities::spawns;
    use starcore_world::player::PlayerState;
    use starcore_world::players::{Arrival, Movement, Players};
    use starcore_world::spell::player_unit;
    use std::time::{Duration, Instant};

    let game = GameData::load(&tbl_dir()).unwrap();
    let rows = game
        .creation
        .values()
        .map(|e| StartLocation {
            race: e.race_id as u8,
            faction: e.faction_id as u16,
            creation_start: e.start as u8,
            ..Default::default()
        })
        .collect();
    let starts = start_locations(rows);
    let ids = Ids::default();
    // A creature of no faction (neutral to everyone), 3 in front of the player.
    let mut creatures: Vec<u32> = game.creatures.keys().copied().collect();
    creatures.sort_unstable();
    let creature = WorldEntity {
        id: 1,
        entity_type: entity_type::NON_PLAYER,
        creature: creatures[creatures.len() / 2],
        world: 870,
        position: [0.0, 0.0, -3.0],
        stats: vec![(10, 1.0)],
        ..Default::default()
    };
    let mut classes = std::collections::BTreeMap::new();
    for (&id, entry) in game.creation.iter().filter(|(_, e)| e.start == 4) {
        if classes.contains_key(&entry.class_id) {
            continue;
        }
        let request = ClientCharacterCreate {
            character_creation_id: id,
            name: "Jean Dupont".into(),
            path: 1,
            ..Default::default()
        };
        let Ok(character) = build(&game, &starts, &ids, 1, &request, entry) else { continue };
        let details = CharacterDetails { character, active_costume_index: -1, ..Default::default() };
        let player = PlayerState::new(&game, &[], details, &ids);
        let mut hits = 0;
        for &(base, tier) in &player.spells {
            assert!(game.spells.spell(base, tier).is_some(), "class {}: spell {base} tier {tier}", entry.class_id);
            // A hit can be deflected: an ability has a few tries, each in a world of its own.
            for _ in 0..5 {
                let players = Players::new();
                let (spawned, left_out) = spawns(&game, std::slice::from_ref(&creature));
                assert!(left_out.is_empty());
                players.add_world(870, spawned);
                let (outbox, _inbox) = tokio::sync::mpsc::unbounded_channel();
                let arrival = Arrival {
                    account_id: 1,
                    character_id: 1,
                    world_id: 870,
                    path: 1,
                    entity: player.entity(0, 1),
                    movement: Movement::new([0.0; 3], [0.0; 3]),
                    outbox,
                    unit: player_unit(&game, &player.spells),
                };
                let (guid, _) = players.enter(arrival);
                let target = players.seen_entities(guid)[0];
                let full = players.unit_status(target).unwrap().0;
                assert!(full > 0);
                let mut now = Instant::now();
                players.cast_ability_at(&game, guid, base, now);
                // Cast times, then proxies, run over a few updates.
                for _ in 0..20 {
                    now += Duration::from_millis(500);
                    players.tick(&game, now);
                }
                if players.unit_status(target).unwrap().0 < full {
                    hits += 1;
                    break;
                }
            }
        }
        classes.insert(entry.class_id, (player.spells.len(), hits));
    }
    assert_eq!(classes.len(), game.classes.len(), "a level 1 character of every class");
    assert!(classes.values().all(|&(_, hits)| hits > 0), "abilities that hit, by class: {classes:?}");
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn hostile_creatures_hit_players_and_kills_give_experience() {
    use starcore_database::{CharacterDetails, StartLocation};
    use starcore_protocol::messages::world::ClientCharacterCreate;
    use starcore_world::ai::AUTO_ATTACK;
    use starcore_world::character_create::{Ids, build, start_locations};
    use starcore_world::entities::spawns;
    use starcore_world::game_data::CreatureRank;
    use starcore_world::player::PlayerState;
    use starcore_world::players::{Arrival, Movement, Players};
    use starcore_world::spell::player_unit;
    use starcore_world::spell_data::{Disposition, effect_type};
    use starcore_world::xp::{MAX_LEVEL, kill_xp};
    use std::time::{Duration, Instant};

    let game = GameData::load(&tbl_dir()).unwrap();
    let attack = game.spells.spells.get(&AUTO_ATTACK).expect("the creatures' auto attack");
    let effects = game.spells.effects.get(&attack.id).expect("its effects");
    assert!(effects.iter().any(|e| e.effect_type == effect_type::DAMAGE && e.target_flags & 2 != 0), "{effects:?}");

    // A level 1 character, and a level 1 creature of a faction hostile to it, 10 in front.
    let rows = game
        .creation
        .values()
        .map(|e| StartLocation {
            race: e.race_id as u8,
            faction: e.faction_id as u16,
            creation_start: e.start as u8,
            ..Default::default()
        })
        .collect();
    let starts = start_locations(rows);
    let ids = Ids::default();
    let mut entries: Vec<_> = game.creation.iter().filter(|(_, e)| e.start == 4).collect();
    entries.sort_unstable_by_key(|&(&id, _)| id);
    let (&creation_id, entry) = entries[0];
    let request = ClientCharacterCreate {
        character_creation_id: creation_id,
        name: "Jean Dupont".into(),
        path: 1,
        ..Default::default()
    };
    let character = build(&game, &starts, &ids, 1, &request, entry).unwrap();
    let details = CharacterDetails { character, active_costume_index: -1, ..Default::default() };
    let player = PlayerState::new(&game, &[], details, &ids);
    let entity = player.entity(0, 1);
    let faction = u32::from(entity.faction1);
    let hostile = (1..10_000)
        .find(|&f| game.spells.factions.disposition(f, faction) == Disposition::Hostile)
        .expect("a faction hostile to players");
    let mut creatures: Vec<u32> = game.creatures.keys().copied().collect();
    creatures.sort_unstable();
    let creature = WorldEntity {
        id: 1,
        entity_type: entity_type::NON_PLAYER,
        creature: creatures[creatures.len() / 2],
        world: 870,
        position: [0.0, 0.0, -10.0],
        faction1: hostile as u16,
        stats: vec![(10, 1.0)],
        ..Default::default()
    };
    let players = Players::new();
    let (spawned, left_out) = spawns(&game, std::slice::from_ref(&creature));
    assert!(left_out.is_empty());
    players.add_world(870, spawned);
    let (outbox, mut inbox) = tokio::sync::mpsc::unbounded_channel();
    let arrival = Arrival {
        account_id: 1,
        character_id: 1,
        world_id: 870,
        path: 1,
        entity,
        movement: Movement::new([0.0; 3], [0.0; 3]),
        outbox,
        unit: player_unit(&game, &player.spells),
    };
    let (guid, _) = players.enter(arrival);
    let target = players.seen_entities(guid)[0];
    let mut now = Instant::now();
    players.tick(&game, now);
    for _ in 0..40 {
        now += Duration::from_millis(250);
        players.tick(&game, now);
    }
    assert!(players.unit_status(target).unwrap().2, "the creature attacked");
    // Each damage effect that reaches a player tells it its health, even when armour and shield leave nothing.
    let mut hits = 0;
    while let Ok(mail) = inbox.try_recv() {
        if let starcore_world::players::Mail::Packet(packet) = mail
            && u16::from_le_bytes([packet[0], packet[1]]) == starcore_protocol::Opcode::ServerPlayerHealthUpdate as u16
        {
            hits += 1;
        }
    }
    assert!(hits >= 2, "the creature hit: {hits}");

    // A creature of standard rank at the player's level: a share of a level, at every level.
    let standard = CreatureRank { rank: 0, group: 0 };
    for level in 1..MAX_LEVEL {
        let span = game.min_xp(level + 1).unwrap() - game.min_xp(level).unwrap();
        let xp = kill_xp(&game, level, level, standard, 1);
        assert!(xp > 0 && (5..=100).contains(&(span / xp)), "level {level}: {} kills", span / xp.max(1));
    }
    assert!(game.creature_ranks.len() > 10 && game.level_differentials.len() == 9);
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_zone_of_the_client_has_a_main_zone_for_its_channel() {
    let game = GameData::load(&tbl_dir()).unwrap();
    let mut main_zones = std::collections::HashSet::new();
    for &zone in &game.world_zones {
        let main = game.main_zone(zone);
        let parent = game.zone_parents[&main];
        assert!(!game.world_zones.contains(&parent), "zone {zone}: its main zone {main} has a parent zone");
        assert!(u16::try_from(main).is_ok_and(|id| id < 1 << 15), "zone {main} fits ServerChatZoneChange");
        main_zones.insert(main);
    }
    // Algoroc, Thayd, Celestion and the other main zones: a hundred or so of the 3,000 zones.
    assert!((50..500).contains(&main_zones.len()), "{} main zones", main_zones.len());
    assert!(game.world_zones.len() > 10 * main_zones.len());
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn the_server_keeps_the_realm_and_custom_channels_and_party_lines_show_bubbles() {
    let game = GameData::load(&tbl_dir()).unwrap();
    let flags = |channel_type: u32| game.chat_channel_flags.get(&channel_type).copied().unwrap_or_default();
    // `ChatChannelEntryFlags.ServerSide`: trade (11), custom (18), nexus (33); not party (7) nor say (4).
    for (channel_type, server_side) in [(11, true), (18, true), (33, true), (7, false), (4, false)] {
        assert_eq!(flags(channel_type) & 0x80 != 0, server_side, "channel type {channel_type}");
    }
    assert!(flags(7) & 0x10 != 0, "party lines show over the speaker's head");
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_standard_part_of_the_client_makes_a_guild() {
    use starcore_protocol::messages::guild::{
        ClientGuildRegister, GuildStandard, StandardPart, guild_type, standard_part_type,
    };
    use starcore_world::guilds::{GuildHooks, Guilds, Login, REGISTER_COST_FORMULA};
    use starcore_world::players::Mail;

    struct NoChannels;
    impl GuildHooks for NoChannels {
        fn join_channel(&self, _: u16, _: u64, _: u64, _: &str, _: u32) {}
        fn leave_channel(&self, _: u16, _: u64, _: u64) {}
        fn disband_channels(&self, _: u64) {}
    }

    let game = GameData::load(&tbl_dir()).unwrap();
    assert!(game.game_formulas[&REGISTER_COST_FORMULA].dataint0 > 0, "creating a guild has a price");
    let parts = |kind: u32| -> Vec<u16> {
        let of_kind = game.guild_standard_parts.iter().filter(|(_, (part_type, _))| *part_type == kind);
        of_kind.map(|(&id, _)| u16::try_from(id).expect("a part id fits the message")).collect()
    };
    let backgrounds = parts(standard_part_type::BACKGROUND);
    let foregrounds = parts(standard_part_type::FOREGROUND);
    let scan_lines = parts(standard_part_type::SCAN_LINES);
    assert!(!backgrounds.is_empty() && !foregrounds.is_empty() && !scan_lines.is_empty());
    let dyes: Vec<u16> = game.dye_color_ramps.iter().map(|&id| u16::try_from(id).expect("a dye fits")).collect();
    assert!(!dyes.is_empty());

    // Each part and each dye at least once, every guild with its own founder.
    let guilds = Guilds::new(1);
    let count = backgrounds.len().max(foregrounds.len()).max(scan_lines.len()).max(dyes.len());
    for i in 0..count {
        let character_id = i as u64 + 1;
        let (outbox, mut inbox) = tokio::sync::mpsc::unbounded_channel();
        guilds.login(Login {
            character_id,
            name: format!("Founder {i}"),
            sex: 0,
            class: 1,
            path: 0,
            faction: 166,
            level: 50,
            flags: 0,
            outbox,
        });
        let part = |ids: &[u16]| StandardPart {
            part_id: ids[i % ids.len()],
            dye_color_ramp_ids: [dyes[i % dyes.len()], 0, 0],
        };
        let request = ClientGuildRegister {
            guild_type: guild_type::GUILD,
            name: format!("Les Etoiles {i}"),
            master_title: "Chef".into(),
            council_title: "Conseil".into(),
            member_title: "Membre".into(),
            standard: GuildStandard {
                background: part(&backgrounds),
                foreground: part(&foregrounds),
                scan_lines: part(&scan_lines),
            },
            ..Default::default()
        };
        assert!(guilds.register(character_id, &request, &game, &NoChannels), "guild {i} is refused");
        let Some(Mail::Guild(look)) = inbox.try_recv().ok() else { panic!("the founder shows its guild") };
        assert_eq!(look.holomark.len(), 7);
    }
}

/// The packet a client would read: written, then read back as the client's test double does.
fn sent_and_read(create: &ServerEntityCreate) -> ServerEntityCreate {
    let inner = inner_packet(create);
    let packet =
        Packet { opcode: u16::from_le_bytes([inner[0], inner[1]]), payload: inner[2..].to_vec(), encrypted: true };
    packet.decode_server().unwrap()
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_creature_of_the_client_spawns() {
    let game = GameData::load(&tbl_dir()).unwrap();
    assert!(game.creatures.len() > 50_000);
    assert!(game.emote_stand_states.values().any(Option::is_some));
    let mut spawner = Spawner::new(&game);
    let mut creatures: Vec<u32> = game.creatures.keys().copied().collect();
    creatures.sort_unstable();
    // The stats NexusForever's world database gives creatures.
    let row = |id: u32, entity_type: u8, creature: u32, level: f32| WorldEntity {
        id,
        entity_type,
        creature,
        world: 51,
        stats: vec![(0, 1.0), (10, level), (13, 0.0), (14, 0.0), (15, 0.0), (20, 0.0), (21, 0.0), (22, 0.0)],
        emote: Some(418),
        ..Default::default()
    };
    for (i, &creature) in creatures.iter().enumerate() {
        let spawn = spawner.spawn(&row(i as u32, entity_type::NON_PLAYER, creature, (i % 50) as f32 + 1.0)).unwrap();
        let create = spawn.create(1, 0);
        assert!(create.properties.iter().all(|p| p.value.is_finite()), "creature {creature}");
        if i % 50 == 0 {
            assert_eq!(sent_and_read(&create), create, "creature {creature}");
        }
    }
    let creature = creatures[creatures.len() / 2];
    for kind in [0, 2, 4, 5, 8, 10, 11, 12, 13, 14, 19, 32] {
        let create = spawner.spawn(&row(1, kind, creature, 10.0)).unwrap().create(1, 0);
        assert_eq!(sent_and_read(&create), create, "entity type {kind}");
    }
    assert_eq!(spawner.spawn(&row(1, entity_type::TAXI, creature, 1.0)), Err(NotSpawned::Taxi));
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_item_of_the_client_has_its_properties() {
    use starcore_world::items::item_properties;

    let game = GameData::load(&tbl_dir()).unwrap();
    let (mut with, mut not_finite, mut equippable, mut no_slot, mut bags, mut armor) = (0, 0, 0, 0, 0, 0);
    for &id in game.items.keys() {
        let properties = item_properties(&game, id);
        if !properties.is_empty() {
            with += 1;
        }
        if properties.iter().any(|(_, value)| !value.is_finite()) {
            not_finite += 1;
        }
        if properties.iter().any(|&(property, value)| property == 42 && value > 0.0) {
            armor += 1;
        }
        if game.is_equippable(id) {
            equippable += 1;
            if game.equipped_bag_indexes(id).is_empty() {
                no_slot += 1;
            }
        }
        if game.is_bag(id) {
            bags += 1;
        }
    }
    assert_eq!((not_finite, no_slot), (0, 0), "every value is a number, every equippable item has a slot");
    assert!(with > 50_000 && armor > 25_000 && equippable > 50_000, "{with} with properties, {armor} with armor");
    assert!(bags > 100, "{bags} bags");
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_item_of_the_client_has_a_price_and_creatures_drop_equipment() {
    use starcore_world::damage::Rng;
    use starcore_world::game_data::CreatureRank;
    use starcore_world::prices::{buy_price, sell_price};

    let game = GameData::load(&tbl_dir()).unwrap();
    let (mut sold, mut calculated) = (0, 0);
    for &id in game.items.keys() {
        let (Some(buy), Some(sell)) = (buy_price(&game, id), sell_price(&game, id)) else { panic!("item {id}") };
        if sell[0].1 > 0 {
            sold += 1;
        }
        if game.items[&id].sell_price == [(0, 0); 2] && sell[0].1 > 0 {
            calculated += 1;
        }
        assert!(buy[0].0 != 0 || buy[0].1 == 0, "item {id}: a price needs a currency");
    }
    assert!(sold > 40_000 && calculated > 30_000, "{sold} items vendors buy, {calculated} at a calculated price");
    assert!(game.currencies.contains_key(&1) && game.currencies.len() > 10, "{} currencies", game.currencies.len());

    // Equipment to drop at every level from 3, worth more and more.
    let drops = &game.drops;
    for level in 3..=50 {
        assert!(drops.count(level) > 0, "level {level}");
    }
    assert!(drops.value(1) > 0 && drops.value(3) < drops.value(20) && drops.value(20) < drops.value(50));
    let mut rng = Rng::seeded(11);
    let standard = CreatureRank { rank: 0, group: 1 };
    for level in 1..=50 {
        for _ in 0..20 {
            for loot in drops.draw(level, standard, &mut rng) {
                assert!(loot.count > 0, "level {level}");
                if loot.kind == 0 {
                    let item = &game.items[&loot.static_id];
                    assert!(item.required_level <= level && (2..=3).contains(&item.quality), "item {}", loot.static_id);
                    assert!(game.is_equippable(loot.static_id), "item {}", loot.static_id);
                }
            }
        }
    }
}

/// The quest tables: every quest a level 1 character is given (the `quest add` command) and achieves (`quest
/// achieve`); those offered (by a creature, a call or an item) are handed in, to a creature that receives them or
/// through the communicator, with their rewards. Target groups lead to creatures, the creatures of collecting
/// objectives leave their items, calls offer quests.
#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_quest_of_the_client_is_taken_achieved_and_handed_in() {
    use starcore_database::{CharacterDetails, StartLocation};
    use starcore_protocol::messages::quest::quest_state;
    use starcore_protocol::messages::world::ClientCharacterCreate;
    use starcore_world::character_create::{Ids, build, start_locations};
    use starcore_world::player::PlayerState;
    use starcore_world::quest_data::objective_type;
    use std::collections::HashSet;

    let game = GameData::load(&tbl_dir()).unwrap();
    let quests = &game.quests;

    // Target groups lead to creatures.
    let groups: HashSet<u32> = quests.creature_groups.values().flatten().copied().collect();
    let group_kinds = [
        objective_type::KILL_TARGET_GROUPS,
        objective_type::ACTIVATE_TARGET_GROUP_CHECKLIST,
        objective_type::KILL_TARGET_GROUP,
        objective_type::TALK_TO_TARGET_GROUP,
        objective_type::ACTIVATE_TARGET_GROUP,
    ];
    let group_objectives: Vec<u32> = quests
        .entries
        .values()
        .flat_map(|q| &q.objectives)
        .filter(|o| group_kinds.contains(&o.kind))
        .map(|o| o.data)
        .collect();
    let resolved = group_objectives.iter().filter(|g| groups.contains(g)).count();
    let virtual_items: usize = quests.virtual_drops.values().map(Vec::len).sum();
    let calls = quests.communicator.iter().filter(|c| quests.entries.contains_key(&c.quest)).count();
    eprintln!(
        "{} quests, {} givers, {} receivers, {resolved} of {} target group objectives resolved, {} creatures leave \
         {virtual_items} quest items, {calls} calls offer a quest",
        quests.entries.len(),
        quests.givers.len(),
        quests.receivers.len(),
        group_objectives.len(),
        quests.virtual_drops.len(),
    );
    assert!(resolved * 100 / group_objectives.len() >= 90, "{resolved} of {} groups", group_objectives.len());
    assert!(virtual_items > 100, "{virtual_items} quest items left by creatures");
    assert!(calls > 1_000, "{calls} calls");

    // A level 1 character.
    let rows = game
        .creation
        .values()
        .map(|e| StartLocation {
            race: e.race_id as u8,
            faction: e.faction_id as u16,
            creation_start: e.start as u8,
            ..Default::default()
        })
        .collect();
    let starts = start_locations(rows);
    let ids = Ids::default();
    let mut entries: Vec<_> = game.creation.iter().filter(|(_, e)| e.start == 4).collect();
    entries.sort_unstable_by_key(|&(&id, _)| id);
    let (&creation_id, entry) = entries[0];
    let request = ClientCharacterCreate {
        character_creation_id: creation_id,
        name: "Jean Dupont".into(),
        path: 1,
        ..Default::default()
    };
    let character = build(&game, &starts, &ids, 1, &request, entry).unwrap();
    let details = CharacterDetails { character, active_costume_index: -1, ..Default::default() };
    let player = PlayerState::new(&game, &[], details, &ids);

    let now = chrono::Utc::now().naive_utc();
    let mut quest_ids: Vec<u16> = quests.entries.keys().copied().collect();
    quest_ids.sort_unstable();
    // The quests the game offers: from a creature, a call or an item.
    let offered: HashSet<u16> = quests
        .givers
        .keys()
        .copied()
        .chain(quests.communicator.iter().map(|c| c.quest))
        .chain(quests.item_quests.values().copied())
        .filter(|id| quests.entries.contains_key(id))
        .collect();
    let (mut handed_in, mut offered_handed_in, mut no_receiver, mut no_room) = (0, 0, 0, 0);
    for id in quest_ids {
        let quest = &quests.entries[&id];
        let mut player = player.clone();
        let taken = player.add_quest_by_command(&game, &ids, 1, id).unwrap();
        if player.quests.state(id).is_none() {
            // The items it gives do not fit.
            assert!(!taken.outcome.to_self.is_empty(), "quest {id}: an error");
            no_room += 1;
            continue;
        }
        if player.quests.state(id) == Some(quest_state::ACCEPTED) {
            player.achieve_quest(&game, id, None).unwrap();
        }
        assert_eq!(
            player.quests.state(id),
            Some(quest_state::ACHIEVED),
            "quest {id}: {:?} {:?}",
            quest.objectives.iter().map(|o| (o.kind, o.flags, o.count, o.data)).collect::<Vec<_>>(),
            player.quests.quest(id).map(|q| q.progress.clone())
        );
        let receivers: HashSet<u32> = quests.receivers.get(&id).into_iter().flatten().copied().collect();
        let communicator = receivers.is_empty();
        if communicator && !quest.is_communicator_received() {
            no_receiver += 1;
            continue;
        }
        // The first reward to choose, if there is one.
        let choice = quests.rewards.get(&id).into_iter().flatten().find(|r| r.flags != 0).map_or(0, |r| r.id as u16);
        let request = (id, choice, communicator);
        player.complete_quest(&game, &ids, 1, request, &receivers, false, now).unwrap();
        match player.quests.state(id) {
            Some(quest_state::COMPLETED) => {
                handed_in += 1;
                offered_handed_in += usize::from(offered.contains(&id));
            }
            state => {
                assert_eq!(state, Some(quest_state::ACHIEVED), "quest {id}: no room for its rewards");
                no_room += 1;
            }
        }
    }
    eprintln!(
        "{handed_in} handed in ({offered_handed_in} of the {} offered), {no_receiver} with nobody to hand in to, \
         {no_room} without room",
        offered.len()
    );
    // Most quests nobody receives are offered by nobody either.
    assert!(offered_handed_in * 100 / offered.len() >= 99, "{offered_handed_in} of {} offered", offered.len());
    assert_eq!(no_room, 0, "a level 1 character has room for every quest's items and rewards");
}
