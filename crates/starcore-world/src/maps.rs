//! The base maps (`map/*.nfmap`), each loaded when first needed, for the zone under a position (NexusForever's
//! `MapIOManager` and `MapFile.GetWorldAreaId`).

use crate::game_data::GameData;
use starcore_data::MapFile;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
pub struct Maps {
    /// The folder of the `.nfmap` files (StarHome: `Server/Data/map`); none: no zones.
    directory: Option<PathBuf>,
    /// By world id; `None` for a world whose map cannot be read.
    loaded: Mutex<HashMap<u16, Option<Arc<MapFile>>>>,
}

impl Maps {
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self { directory, loaded: Mutex::default() }
    }

    /// NexusForever's map file for a world's asset path (`Map\Eastern` → `Eastern.nfmap`).
    pub fn file_name(asset: &str) -> PathBuf {
        let name = asset.rsplit(['\\', '/']).next().unwrap_or(asset);
        Path::new(name).with_extension("nfmap")
    }

    /// A world's map, loaded on first use.
    pub async fn map(&self, game: &GameData, world_id: u16) -> Option<Arc<MapFile>> {
        if let Some(map) = self.loaded.lock().unwrap_or_else(|p| p.into_inner()).get(&world_id) {
            return map.clone();
        }
        let path = self.directory.as_ref()?.join(Self::file_name(game.world_assets.get(&world_id.into())?));
        let loaded = tokio::task::spawn_blocking(move || match MapFile::load(&path) {
            Ok(map) => Some(Arc::new(map)),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "base map not loaded");
                None
            }
        })
        .await
        .ok()
        .flatten();
        self.loaded.lock().unwrap_or_else(|p| p.into_inner()).insert(world_id, loaded.clone());
        loaded
    }

    /// The `WorldZone` at a position, if the map has one there and the zone exists (`WorldEntity.UpdateZone`).
    pub async fn zone(&self, game: &GameData, world_id: u16, position: [f32; 3]) -> Option<u32> {
        let zone = self.map(game, world_id).await?.world_zone_id(position)?;
        game.world_zones.contains(&zone).then_some(zone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_follow_nexusforever() {
        assert_eq!(Maps::file_name("Map\\Eastern"), PathBuf::from("Eastern.nfmap"));
        assert_eq!(Maps::file_name("Map/Western"), PathBuf::from("Western.nfmap"));
        assert_eq!(Maps::file_name("NewPlayerExperience"), PathBuf::from("NewPlayerExperience.nfmap"));
    }

    #[tokio::test]
    async fn no_directory_no_zone() {
        let mut game = GameData::default();
        game.world_assets.insert(870, "Map\\Eastern".into());
        assert_eq!(Maps::new(None).zone(&game, 870, [0.0; 3]).await, None);
    }
}
