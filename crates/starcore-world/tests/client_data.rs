//! The world server's game tables, loaded from a real client's extracted data. Set `STARCORE_TEST_DATA` (the folder
//! holding `tbl/`, e.g. `..\Server\Data`; a relative path starts at the repository root) and run
//! `cargo test -p starcore-world --test client_data -- --include-ignored`.

use starcore_database::AccountData;
use starcore_database::rbac::permission;
use starcore_world::GameData;
use starcore_world::account::WorldAccount;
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
fn every_class_enters_the_world() {
    use starcore_database::{CharacterDetails, StartLocation};
    use starcore_protocol::messages::world::ClientCharacterCreate;
    use starcore_world::character_create::{Ids, build, start_locations};
    use starcore_world::maps::Maps;
    use starcore_world::player::{PlayerState, all_properties, entry_messages};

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
        let details = CharacterDetails { character, active_costume_index: -1, ..Default::default() };
        let player = PlayerState::new(&game, &[], details, &ids);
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
        let messages = entry_messages(&player, &account, &game, 1, chrono::Utc::now(), 0);
        assert!(messages.after_entities.len() > 30);
        classes.insert(entry.class_id);
    }
    assert_eq!(classes.len(), game.classes.len(), "a level 1 character of every class");

    // Base maps: NexusForever's file name for each world, most of which the extraction produced.
    let map_dir = tbl_dir().with_file_name("map");
    let found = game.world_assets.values().filter(|asset| map_dir.join(Maps::file_name(asset)).is_file()).count();
    assert!(found >= 100, "{found} worlds have a base map");
}
