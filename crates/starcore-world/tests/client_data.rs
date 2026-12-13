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
