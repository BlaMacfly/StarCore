//! Reads every table extracted from a real client. Needs the data folder (the one holding `tbl/`): set
//! `STARCORE_TEST_DATA` (e.g. `..\Server\Data`; a relative path starts at the repository root) and run
//! `cargo test -p starcore-data --test client_data -- --include-ignored`.

use starcore_data::{GameTable, MapFile, TextTable};
use std::path::PathBuf;

fn data_dir() -> PathBuf {
    let path = PathBuf::from(std::env::var_os("STARCORE_TEST_DATA").expect("set STARCORE_TEST_DATA"));
    if path.is_relative() { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(path) } else { path }
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_table_of_the_client_loads() {
    let tbl = data_dir().join("tbl");
    let mut count = 0;
    for entry in std::fs::read_dir(&tbl).unwrap() {
        let path = entry.unwrap().path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("tbl") => {
                let table = GameTable::open(&path).unwrap_or_else(|e| panic!("{e}"));
                // Every string must resolve, and every id must find its record.
                for row in table.rows() {
                    assert_eq!(table.get(row.id()).map(|r| r.id()), Some(row.id()), "{}", table.name());
                    for field in table.fields() {
                        if field.field_type == starcore_data::FieldType::String {
                            row.get(table.column::<String>(&field.name).unwrap());
                        }
                    }
                }
                count += 1;
            }
            Some("bin") => {
                let text = TextTable::open(&path).unwrap();
                assert!(!text.is_empty());
            }
            _ => {}
        }
    }
    assert!(count > 300, "only {count} tables found in {}", tbl.display());

    // Spot checks on well-known rows (values of the 16042 client).
    let entitlement = GameTable::open(&tbl.join("Entitlement.tbl")).unwrap();
    assert_eq!(entitlement.name(), "Entitlement");
    let creation = GameTable::open(&tbl.join("CharacterCreation.tbl")).unwrap();
    let enabled = creation.column::<bool>("enabled").unwrap();
    assert!(creation.rows().any(|row| row.get(enabled)));
}

#[test]
#[ignore = "needs client data: set STARCORE_TEST_DATA and run with --include-ignored"]
fn every_map_of_the_client_loads() {
    let zones = GameTable::open(&data_dir().join("tbl/WorldZone.tbl")).unwrap();
    let (mut maps, mut cells, mut missing) = (0, 0, 0);
    for entry in std::fs::read_dir(data_dir().join("map")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("nfmap") {
            continue;
        }
        let map = MapFile::load(&path).unwrap_or_else(|e| panic!("{e}"));
        let stem = path.file_stem().unwrap().to_string_lossy().to_lowercase();
        assert!(map.asset.to_lowercase().ends_with(&stem), "{}: asset {}", path.display(), map.asset);
        // Every cell is found again from its centre, with a sensible height.
        for [x, z] in map.cell_centres() {
            if let Some(zone) = map.world_zone_id([x, 0.0, z]) {
                if zone != 0 && zones.get(zone).is_none() {
                    missing += 1;
                }
                cells += 1;
            }
            if let Some(height) = map.terrain_height([x, 0.0, z]) {
                assert!(height.is_finite() && height.abs() < 10_000.0, "{}: height {height}", path.display());
            }
        }
        maps += 1;
    }
    assert!(maps > 100 && cells > 10_000, "only {maps} maps and {cells} cells with zones");
    // Some cells of the client's areas name zones its WorldZone table no longer has (about 4% with client 16042).
    assert!(missing * 10 < cells, "{missing} of {cells} cells have unknown zones");
}
