//! Character creation (NexusForever's `ClientCharacterCreateHandler`).
//!
//! The checks run in NexusForever's order: the name (word filter, "First Last" form), its uniqueness, the
//! `CharacterCreation` entry, the promotion token of level 50 characters, the customisation. The character then gets
//! the entry's class, race, sex, faction and starting items, the start location of `character_create`, the level
//! its experience gives, the class's level 1 spells on the action bar, five base stats, and its four paths (the
//! chosen one unlocked). Everything is written in one transaction.
//!
//! Deliberate differences from NexusForever, none of which changes what a regular client sees:
//! - a full account is refused (NexusForever relies on the client);
//! - a path outside 0 to 3 is refused (NexusForever stores it: "TODO: validate path");
//! - when two customisation choices give a look for the same item slot, the first is kept (NexusForever's save
//!   fails on the duplicate key); this does not happen with the 16042 client's tables;
//! - a database error is answered with `CreateFailed` (NexusForever sends nothing).

use crate::account::{CURRENCY_PROMOTION_TOKEN, WorldAccount};
use crate::game_data::{CreationEntry, GameData};
use crate::session::World;
use starcore_database::{ActionShortcut, AuthStore, CharacterStore, DbError, NewCharacter, NewItem, StartLocation};
use starcore_protocol::messages::world::{CharacterModifyResult, ClientCharacterCreate, ServerCharacterCreate};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// `CharacterCreationStart.Level50`.
const START_LEVEL_50: u32 = 5;
/// `Path.Explorer`, the last of the four paths.
const LAST_PATH: u8 = 3;

/// `Stat` ids of the base stats.
const STAT_HEALTH: u8 = 0;
const STAT_DASH: u8 = 9;
const STAT_LEVEL: u8 = 10;
const STAT_STAND_STATE: u8 = 12;
const STAT_SHEATHED: u8 = 15;

/// `ShortcutType.SpellbookItem`.
const SHORTCUT_SPELLBOOK_ITEM: u8 = 4;

/// `InventoryLocation` and the default capacity of each bag.
const LOCATION_EQUIPPED: u16 = 0;
const LOCATION_INVENTORY: u16 = 1;
const EQUIPPED_CAPACITY: usize = 30;
const INVENTORY_CAPACITY: usize = 16;
/// Equipped bag indexes of the four bags (`EquippedItem.Bag0` to `Bag3`): a bag there enlarges the inventory by
/// its size.
const BAG_INDEXES: std::ops::RangeInclusive<u32> = 17..=20;

/// Allocates character and item ids. Like NexusForever, ids follow the highest ones in the database at startup;
/// StarCore must be the only server creating characters in that database.
#[derive(Debug, Default)]
pub struct Ids {
    character: AtomicU64,
    item: AtomicU64,
}

impl Ids {
    pub fn after(max_character_id: u64, max_item_id: u64) -> Self {
        Self { character: AtomicU64::new(max_character_id + 1), item: AtomicU64::new(max_item_id + 1) }
    }

    pub fn next_character(&self) -> u64 {
        self.character.fetch_add(1, Ordering::Relaxed)
    }

    pub fn next_item(&self) -> u64 {
        self.item.fetch_add(1, Ordering::Relaxed)
    }
}

/// `character_create` rows by (race, faction, creation start).
pub type StartLocations = HashMap<(u32, u32, u32), StartLocation>;

pub fn start_locations(rows: Vec<StartLocation>) -> StartLocations {
    rows.into_iter().map(|l| ((l.race.into(), l.faction.into(), l.creation_start.into()), l)).collect()
}

fn refused(result: CharacterModifyResult) -> ServerCharacterCreate {
    ServerCharacterCreate { result, ..Default::default() }
}

/// Handles a `ClientCharacterCreate`; the answer is always a `ServerCharacterCreate`.
pub async fn create<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    account: &mut WorldAccount,
    request: &ClientCharacterCreate,
) -> ServerCharacterCreate {
    match try_create(world, account, request).await {
        Ok(answer) => answer,
        Err(error) => {
            tracing::error!(%error, name = %request.name, "character creation failed");
            refused(CharacterModifyResult::CreateFailed)
        }
    }
}

async fn try_create<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    account: &mut WorldAccount,
    request: &ClientCharacterCreate,
) -> Result<ServerCharacterCreate, DbError> {
    let game = &world.game;
    let count = world.characters.character_count(account.id).await?;
    if count >= account.character_slots(game) {
        tracing::info!(count, "character creation refused: no free character slot");
        return Ok(refused(CharacterModifyResult::CreateFailed));
    }
    // NexusForever quirk kept: the results below 0x08 travel intact; the others are cut to 3 bits (see
    // `ServerCharacterCreate`).
    if !game.names.is_valid(&request.name) {
        tracing::info!(name = %request.name, "character creation refused: invalid name");
        return Ok(refused(CharacterModifyResult::CreateFailedInvalidName));
    }
    if world.characters.name_exists(&request.name).await? {
        tracing::info!(name = %request.name, "character creation refused: name taken");
        return Ok(refused(CharacterModifyResult::CreateFailedUniqueName));
    }
    let Some(entry) = game.creation.get(&request.character_creation_id) else {
        tracing::info!(id = request.character_creation_id, "character creation refused: unknown creation entry");
        return Ok(refused(CharacterModifyResult::CreateFailedInternal));
    };
    let tokens = account.data.currencies.iter().find(|(c, _)| *c == CURRENCY_PROMOTION_TOKEN).map_or(0, |c| c.1);
    if entry.start == START_LEVEL_50 && tokens < 1 {
        tracing::info!("character creation refused: no promotion token");
        return Ok(refused(CharacterModifyResult::CreateFailedInsufficientFunds));
    }
    let customisations = &request.customisations.0;
    let labels: HashSet<u32> = customisations.iter().map(|&(label, _)| label).collect();
    if labels.len() != customisations.len()
        || request.path > LAST_PATH
        || !game.customisation.validate(entry.race_id, entry.sex, entry.faction_id, customisations)
    {
        tracing::info!("character creation refused: invalid path or customisation");
        return Ok(refused(CharacterModifyResult::CreateFailed));
    }

    let character = match build(game, &world.start_locations, &world.ids, account.id, request, entry) {
        Ok(character) => character,
        Err(reason) => {
            tracing::warn!(reason, id = request.character_creation_id, "character creation failed");
            return Ok(refused(CharacterModifyResult::CreateFailed));
        }
    };
    world.characters.create_character(&character).await?;
    if entry.start == START_LEVEL_50 {
        if world.auth.spend_currency(account.id, CURRENCY_PROMOTION_TOKEN, 1).await? {
            if let Some(held) = account.data.currencies.iter_mut().find(|(c, _)| *c == CURRENCY_PROMOTION_TOKEN) {
                held.1 -= 1;
            }
        } else {
            tracing::warn!(character = character.id, "the promotion token of a level 50 character was already spent");
        }
    }
    tracing::info!(character = character.id, name = %character.name, "character created");
    Ok(ServerCharacterCreate {
        character_id: character.id,
        world_id: character.world_id.into(),
        result: CharacterModifyResult::CreateOk,
    })
}

/// Builds the new character's rows. An error is what NexusForever answers with `CreateFailed` after an exception.
pub fn build(
    game: &GameData,
    starts: &StartLocations,
    ids: &Ids,
    account_id: u32,
    request: &ClientCharacterCreate,
    entry: &CreationEntry,
) -> Result<NewCharacter, &'static str> {
    let start = starts
        .get(&(entry.race_id, entry.faction_id, entry.start))
        .ok_or("no start location for this race, faction and start")?;
    let level = game.level_for_xp(entry.xp).ok_or("no level for the starting experience")?;
    let customisations = request.customisations.0.clone();
    let visuals = game
        .customisation
        .item_visuals(entry.race_id, entry.sex, &customisations)
        .ok_or("no customisation for this race and sex")?;
    if request.bones.len() > 256 {
        return Err("more than 256 bones");
    }
    // NexusForever casts these to the column types.
    let id = ids.next_character();
    let mut character = NewCharacter {
        id,
        account_id,
        name: request.name.clone(),
        race: entry.race_id as u8,
        sex: entry.sex as u8,
        class: entry.class_id as u8,
        faction_id: entry.faction_id as u16,
        active_path: request.path,
        total_xp: entry.xp,
        world_id: start.world_id as u16,
        location: start.position,
        paths: (0..=LAST_PATH).map(|path| (path, path == request.path)).collect(),
        customisations,
        bones: request.bones.clone(),
        stats: vec![
            (STAT_HEALTH, 800.0),
            (STAT_DASH, 200.0),
            (STAT_LEVEL, level as f32),
            (STAT_STAND_STATE, 3.0),
            (STAT_SHEATHED, 1.0),
        ],
        ..Default::default()
    };

    let mut slots = HashSet::new();
    for (slot, display_id) in visuals {
        if slots.insert(slot) {
            character.appearance.push((slot as u8, display_id as u16));
        } else {
            tracing::warn!(slot, "two customisation looks for one item slot: the first is kept");
        }
    }

    // The class's level 1 spells, on the action bar in order.
    for (location, &spell) in game.level_one_spells.get(&entry.class_id).into_iter().flatten().enumerate() {
        if character.spells.iter().any(|&(s, _)| s == spell) {
            return Err("a starting spell is listed twice");
        }
        character.spells.push((spell, 1));
        character.shortcuts.push(ActionShortcut {
            spec_index: 0,
            location: location as u16,
            shortcut_type: SHORTCUT_SPELLBOOK_ITEM,
            object_id: spell,
            tier: 1,
        });
    }

    character.items = starting_items(game, ids, entry)?;
    Ok(character)
}

/// Places the starting items like NexusForever's `Inventory(owner, CharacterCreationEntry)`: equippable items in the
/// first free equipped index of their slot, others in the first free inventory index, stackable copies merged.
fn starting_items(game: &GameData, ids: &Ids, entry: &CreationEntry) -> Result<Vec<NewItem>, &'static str> {
    let mut items: Vec<NewItem> = Vec::new();
    let mut equipped = [false; EQUIPPED_CAPACITY];
    let mut inventory = vec![false; INVENTORY_CAPACITY];
    for &item_id in &entry.item_ids {
        let info = game.items.get(&item_id).ok_or("unknown starting item")?;
        let location = if game.is_equippable(item_id) { LOCATION_EQUIPPED } else { LOCATION_INVENTORY };
        let stackable = game.is_stackable(item_id);
        let mut count = 1u32;
        if stackable {
            for item in items.iter_mut().filter(|i| i.location == location && i.item_id == item_id) {
                if count == 0 {
                    break;
                }
                let stack = (item.stack_count + count).min(info.max_stack_count);
                count -= stack.saturating_sub(item.stack_count);
                item.stack_count = item.stack_count.max(stack);
            }
        }
        while count > 0 {
            let bag_index = if location == LOCATION_EQUIPPED {
                game.equipped_bag_indexes(item_id).into_iter().find(|&i| !equipped[i as usize])
            } else {
                inventory.iter().position(|used| !used).map(|i| i as u32)
            };
            // NexusForever throws here (it reports a full inventory to a player that does not exist yet).
            let bag_index = bag_index.ok_or("no room for a starting item")?;
            if location == LOCATION_EQUIPPED {
                equipped[bag_index as usize] = true;
                if BAG_INDEXES.contains(&bag_index) {
                    inventory.resize(inventory.len() + info.max_stack_count as usize, false);
                }
            } else {
                inventory[bag_index as usize] = true;
            }
            let stack_count = count.min(if stackable { info.max_stack_count } else { 1 });
            items.push(NewItem {
                id: ids.next_item(),
                item_id,
                location,
                bag_index,
                stack_count,
                charges: 0,
                durability: 1.0,
                expiration_time_left: 0,
            });
            count -= stack_count;
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::customisation::{Customisation, CustomisationEntry};
    use crate::game_data::ItemEntry;
    use crate::names::NameFilter;
    use starcore_protocol::messages::world::Customisations;

    const CHEST: u32 = 1;
    const BAG_SLOT: u32 = 2;
    const NOT_EQUIPPABLE: u32 = 3;

    fn game() -> GameData {
        let item = |item2_type_id, item2_family_id, max_stack_count| ItemEntry {
            item2_type_id,
            item2_family_id,
            max_stack_count,
            ..Default::default()
        };
        let entry = CustomisationEntry {
            race: 1,
            sex: 0,
            item_slot: 0,
            item_display_id: 0,
            flags: 6,
            labels: [30, 0],
            values: [1, 0],
        };
        let look = CustomisationEntry {
            race: 1,
            sex: 0,
            item_slot: 20,
            item_display_id: 77,
            flags: 2,
            labels: [1, 0],
            values: [1, 0],
        };
        GameData {
            // Item types → slots; slot 1 equips in index 0, slot 2 (bags) in 17..=20, slot 3 nowhere.
            item_slots: HashMap::from([(10, CHEST), (11, BAG_SLOT), (12, NOT_EQUIPPABLE)]),
            equipped_slot_flags: HashMap::from([(CHEST, 1), (BAG_SLOT, 0b1111 << 17), (NOT_EQUIPPABLE, 0)]),
            item_family_flags: HashMap::from([(1, 0), (2, 0x100)]),
            items: HashMap::from([
                (100, item(10, 1, 1)),
                (200, item(11, 2, 8)),
                (300, item(12, 1, 1)),
                (400, item(12, 1, 20)),
            ]),
            xp_per_level: vec![(1, 0), (2, 100), (3, 300)],
            level_one_spells: HashMap::from([(1, vec![5000, 5001])]),
            customisation: Customisation::new(&[(1, 0), (30, 167)], &[(2, 1, 1)], &[entry, look]),
            names: NameFilter::new(&[("darn".into(), 0)]),
            ..Default::default()
        }
    }

    fn entry(item_ids: Vec<u32>, xp: u32) -> CreationEntry {
        CreationEntry {
            class_id: 1,
            race_id: 1,
            sex: 0,
            faction_id: 167,
            item_ids,
            start: 4,
            xp,
            entitlement_id_required: 0,
        }
    }

    fn starts() -> StartLocations {
        start_locations(vec![StartLocation {
            race: 1,
            faction: 167,
            creation_start: 4,
            world_id: 3460,
            position: [29.1, -853.8, -560.1],
            rotation: [-2.75, 0.0, 0.0],
        }])
    }

    fn request() -> ClientCharacterCreate {
        ClientCharacterCreate {
            character_creation_id: 1,
            name: "Étoile Filante".into(),
            path: 2,
            customisations: Customisations(vec![(1, 1)]),
            bones: vec![0.5, -0.25],
        }
    }

    #[test]
    fn a_new_character_gets_nexusforever_rows() {
        let ids = Ids::after(41, 9);
        let character = build(&game(), &starts(), &ids, 7, &request(), &entry(vec![100, 300], 150)).unwrap();
        assert_eq!((character.id, character.account_id, character.name.as_str()), (42, 7, "Étoile Filante"));
        assert_eq!((character.race, character.sex, character.class, character.faction_id), (1, 0, 1, 167));
        assert_eq!((character.world_id, character.location), (3460, [29.1, -853.8, -560.1]));
        assert_eq!((character.active_path, character.total_xp), (2, 150));
        assert_eq!(character.paths, [(0, false), (1, false), (2, true), (3, false)]);
        assert_eq!(character.appearance, [(20, 77)]);
        assert_eq!(character.bones, [0.5, -0.25]);
        assert_eq!(character.spells, [(5000, 1), (5001, 1)]);
        assert_eq!(
            character.shortcuts.iter().map(|s| (s.location, s.object_id)).collect::<Vec<_>>(),
            [(0, 5000), (1, 5001)]
        );
        // 150 experience is between levels 2 and 3: the first level whose minimum is at least 150, so 3.
        assert_eq!(character.stats, [(0, 800.0), (9, 200.0), (10, 3.0), (12, 3.0), (15, 1.0)]);
        let items: Vec<_> =
            character.items.iter().map(|i| (i.id, i.item_id, i.location, i.bag_index, i.stack_count)).collect();
        assert_eq!(items, [(10, 100, 0, 0, 1), (11, 300, 1, 0, 1)]);
    }

    #[test]
    fn starting_items_are_placed_like_nexusforever() {
        let ids = Ids::after(0, 0);
        // Two bags take bag indexes 17 and 18; stackable copies merge; a second chest piece has no room.
        let items = starting_items(&game(), &ids, &entry(vec![200, 200, 400, 400, 300], 0)).unwrap();
        let placed: Vec<_> = items.iter().map(|i| (i.item_id, i.location, i.bag_index, i.stack_count)).collect();
        assert_eq!(placed, [(200, 0, 17, 1), (200, 0, 18, 1), (400, 1, 0, 2), (300, 1, 1, 1)]);
        assert!(starting_items(&game(), &ids, &entry(vec![100, 100], 0)).is_err());
        assert!(starting_items(&game(), &ids, &entry(vec![999], 0)).is_err());
    }

    #[test]
    fn missing_data_fails_the_creation() {
        let ids = Ids::default();
        let game = game();
        let mut no_start = entry(vec![], 0);
        no_start.start = 3;
        assert!(build(&game, &starts(), &ids, 1, &request(), &no_start).is_err());
        assert!(
            build(&game, &starts(), &ids, 1, &request(), &entry(vec![], 1000)).is_err(),
            "experience beyond the table"
        );
    }
}
