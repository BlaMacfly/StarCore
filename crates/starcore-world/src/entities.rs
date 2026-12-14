//! The entities of NexusForever's world database: creatures, doors, mailboxes, harvest nodes, bind points... What
//! each looks like when a map spawns it, and where the spawned ones are.
//!
//! NexusForever spawns them by 512-unit grid as players come near (`BaseMap.ActivateGrid`) and unloads a grid ten
//! minutes after the last player left it. StarCore spawns all of a world's entities when its first player arrives and
//! keeps them: players see the same, since only the entities within the vision range are sent to them. They stand
//! still: NexusForever loads their splines but never starts them, and has no creature behaviour yet on this branch.

use crate::game_data::{CreatureEntry, GameData};
use crate::player::{
    PROPERTY_BASE_HEALTH, PROPERTY_SHIELD_CAPACITY_MAX, all_properties, default_property, stat, stat_type,
};
use crate::players::Movement;
use starcore_data::MapFile;
use starcore_database::{Vendor, WorldEntity};
use starcore_protocol::messages::entity::{
    EntityCommand, EntityModel, PropertyValue, ServerEntityCreate, StatData, StatValue, Tagged, WorldPlacement,
    entity_type,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

/// `EntityCreateFlag.HasInteractionPrereq`: set for the creatures that are vendors.
const CREATE_FLAG_HAS_INTERACTION_PREREQ: u8 = 0x04;
/// `Stat.StandState`.
const STAT_STAND_STATE: u8 = 12;
/// `StandState.State0`: a door is closed when it spawns.
const STAND_STATE_DOOR_CLOSED: u32 = 3;
/// `Property.BaseHealth` of a door: "sniffs showed all doors had 101hp" (NexusForever's `DoorEntity`).
const DOOR_BASE_HEALTH: f32 = 101.0;
/// Side of the cells spawned entities are filed by: the vision range, so that a search looks at 3 × 3 cells.
const CELL_SIZE: f32 = 128.0;

/// An entity as its map spawns it (`WorldEntity.Initialise` and its type's): its `ServerEntityCreate` but for the
/// guid, the time and the commands, which depend on when it is seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Spawn {
    /// `entity.id` in the world database.
    pub id: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    /// Without properties: those are shared between the entities that have the same.
    entity: ServerEntityCreate,
    properties: Arc<[PropertyValue]>,
    /// What it sells (`entity_vendor`), for a vendor of the world database.
    vendor: Option<Arc<Vendor>>,
}

impl Spawn {
    /// An entity the server makes (a dead player's ghost): its `ServerEntityCreate`, properties included.
    pub fn made(position: [f32; 3], rotation: [f32; 3], mut entity: ServerEntityCreate) -> Self {
        let properties = std::mem::take(&mut entity.properties).into();
        Self { id: 0, position, rotation, entity, properties, vendor: None }
    }

    /// `WorldEntity.BuildCreatePacket`: standing at its place, with the commands each movement group starts with
    /// (none of these entities needs synchronising, so a loading viewer gets them too).
    pub fn create(&self, guid: u32, time: u32) -> ServerEntityCreate {
        ServerEntityCreate {
            guid,
            time,
            commands: Movement::new(self.position, self.rotation).commands(),
            properties: self.properties.to_vec(),
            ..self.entity.clone()
        }
    }

    pub fn model(&self) -> &EntityModel {
        &self.entity.model
    }

    pub fn stats(&self) -> &[StatValue] {
        &self.entity.stats
    }

    pub fn property(&self, property: u8) -> Option<f32> {
        self.properties.iter().find(|p| p.property == property).map(|p| p.value)
    }

    pub fn properties(&self) -> &[PropertyValue] {
        &self.properties
    }

    /// What it sells, if the world database makes it a vendor.
    pub fn vendor(&self) -> Option<&Arc<Vendor>> {
        self.vendor.as_ref()
    }

    /// The quest checklist index a creature model sends (that of a `SimpleEntity`; 0 for the others).
    pub fn checklist_index(&self) -> u8 {
        match self.entity.model {
            EntityModel::Creature { quest_checklist_idx, .. } => quest_checklist_idx,
            _ => 0,
        }
    }

    /// The `Creature2` row of a creature or an object.
    pub fn creature_id(&self) -> Option<u32> {
        match self.entity.model {
            EntityModel::Creature { creature_id, .. } | EntityModel::Object { creature_id, .. } => Some(creature_id),
            _ => None,
        }
    }

    /// `Faction1`, which decides whom it may attack.
    pub fn faction1(&self) -> u16 {
        self.entity.faction1
    }
}

/// Why a world database entity was not spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSpawned {
    /// A taxi: NexusForever's `TaxiEntity` throws when asked for its model, so it cannot be sent to a client.
    Taxi,
    /// A type StarCore has no model for (none in NexusForever's world database).
    UnknownType,
    /// A non-player entity whose creature is not in `Creature2`: NexusForever throws when it computes its properties.
    UnknownCreature,
}

/// What decides an entity's properties besides its level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PropertyKind {
    /// `WorldEntity.CalculateDefaultProperty`.
    Plain,
    /// `NonPlayerEntity.CalculateDefaultProperty`: scaled by the creature's archetype, difficulty and tier.
    Creature(CreatureEntry),
    /// `DoorEntity`: base health 101.
    Door,
}

/// Builds spawns from the world database's rows, sharing the properties computed for each kind and level.
#[derive(Debug)]
pub struct Spawner<'a> {
    game: &'a GameData,
    properties: HashMap<(PropertyKind, u32), Arc<[PropertyValue]>>,
}

impl<'a> Spawner<'a> {
    pub fn new(game: &'a GameData) -> Self {
        Self { game, properties: HashMap::new() }
    }

    /// The entity NexusForever's map would spawn from this row (`EntityFactory.CreateWorldEntity`, then
    /// `Initialise`).
    pub fn spawn(&mut self, row: &WorldEntity) -> Result<Spawn, NotSpawned> {
        let kind = row.entity_type;
        // Only `SimpleEntity` sends the row's quest checklist index; the other models send 0.
        let checklist = if kind == entity_type::SIMPLE { row.quest_checklist_idx } else { 0 };
        let model = EntityModel::world(kind, row.creature, checklist).ok_or(if kind == entity_type::TAXI {
            NotSpawned::Taxi
        } else {
            NotSpawned::UnknownType
        })?;
        let property_kind = match kind {
            entity_type::NON_PLAYER => PropertyKind::Creature(
                self.game.creatures.get(&row.creature).copied().ok_or(NotSpawned::UnknownCreature)?,
            ),
            entity_type::DOOR => PropertyKind::Door,
            _ => PropertyKind::Plain,
        };

        // `WorldEntity.Initialise`: the stats of the row (their type from NexusForever's `Stat` attributes), ...
        let mut stats: Vec<StatValue> = row
            .stats
            .iter()
            .filter_map(|&(stat, value)| {
                let value = match stat_type(stat)? {
                    0 => StatData::Integer(value as u32),
                    1 => StatData::Float(value),
                    // `StatValue(EntityStatModel)` leaves the data at 0.
                    _ => StatData::Data(value as u32, 0),
                };
                Some(StatValue { stat, value })
            })
            .collect();
        // ... the properties of the level (`Level` defaults to 1), ...
        let level = stats
            .iter()
            .find(|s| s.stat == stat::LEVEL)
            .map_or(1, |s| if let StatData::Integer(level) = s.value { level } else { 1 });
        let properties = self.properties(property_kind, level);
        // ... full health and shield (a door's health from its level, before its own base health is set), ...
        let property = |id: u8| properties.iter().find(|p| p.property == id).map_or(0.0, |p| p.value);
        let max_health = if kind == entity_type::DOOR {
            default_property(self.game, u32::from(PROPERTY_BASE_HEALTH), level)
        } else {
            property(PROPERTY_BASE_HEALTH)
        };
        set_stat(&mut stats, stat::HEALTH, max_health as u32, 0);
        set_stat(&mut stats, stat::SHIELD, property(PROPERTY_SHIELD_CAPACITY_MAX) as u32, 0);
        // ... then the emote it plays (`WorldEntity.Emote`).
        if let Some(emote) = row.emote {
            if emote == 0 {
                set_stat(&mut stats, STAT_STAND_STATE, 0, 0);
            } else if let Some(Some(stand_state)) = self.game.emote_stand_states.get(&u32::from(emote)) {
                set_stat(&mut stats, STAT_STAND_STATE, *stand_state, u32::from(emote));
            }
        }
        if kind == entity_type::DOOR {
            // `DoorEntity.Initialise`: closed. Its base health is in the shared properties.
            set_stat(&mut stats, STAT_STAND_STATE, STAND_STATE_DOOR_CLOSED, 0);
        }

        // `NonPlayerEntity.Initialise`: vendors need an interaction prerequisite.
        let create_flags = if kind == entity_type::NON_PLAYER && row.vendor.is_some() {
            CREATE_FLAG_HAS_INTERACTION_PREREQ
        } else {
            0
        };
        let world_placement = if row.active_prop_id > 0 || row.world_socket_id > 0 {
            Tagged::Value(WorldPlacement { active_prop_id: row.active_prop_id, socket_id: row.world_socket_id })
        } else {
            Tagged::default()
        };
        Ok(Spawn {
            id: row.id,
            position: row.position,
            rotation: row.rotation,
            entity: ServerEntityCreate {
                model,
                create_flags,
                stats,
                faction1: row.faction1,
                faction2: row.faction2,
                world_placement,
                display_info: row.display_info,
                outfit_info: row.outfit_info,
                ..Default::default()
            },
            properties,
            vendor: row.vendor.clone().map(Arc::new),
        })
    }

    /// `WorldEntity.CalculateDefaultProperties`: every property, in `Property` order.
    fn properties(&mut self, kind: PropertyKind, level: u32) -> Arc<[PropertyValue]> {
        let game = self.game;
        self.properties
            .entry((kind, level))
            .or_insert_with(|| {
                let multipliers: Vec<&Vec<f32>> = match kind {
                    PropertyKind::Creature(creature) => [
                        game.creature_archetypes.get(&creature.archetype),
                        game.creature_difficulties.get(&creature.difficulty),
                        game.creature_tiers.get(&creature.tier),
                    ]
                    .into_iter()
                    .flatten()
                    .collect(),
                    _ => Vec::new(),
                };
                all_properties()
                    .map(|property| {
                        let mut value = default_property(game, property, level);
                        for row in &multipliers {
                            value *= row.get(property as usize).copied().unwrap_or(1.0);
                        }
                        if kind == PropertyKind::Door && property == u32::from(PROPERTY_BASE_HEALTH) {
                            value = DOOR_BASE_HEALTH;
                        }
                        PropertyValue { property: property as u8, base_value: value, value }
                    })
                    .collect()
            })
            .clone()
    }
}

/// `WorldEntity.SetStat`: an existing stat keeps its type and takes the data only if it is a data stat; a new one is
/// a data stat whose data the constructor drops (NexusForever's `StatValue(Stat, uint, uint)`), or an integer.
fn set_stat(stats: &mut Vec<StatValue>, stat: u8, value: u32, data: u32) {
    match stats.iter_mut().find(|s| s.stat == stat) {
        Some(existing) => {
            existing.value = match existing.value {
                StatData::Float(_) => StatData::Float(value as f32),
                StatData::Data(..) => StatData::Data(value, data),
                _ => StatData::Integer(value),
            }
        }
        None => {
            let value = if stat_type(stat) == Some(2) { StatData::Data(value, 0) } else { StatData::Integer(value) };
            stats.push(StatValue { stat, value });
        }
    }
}

/// A spawned entity.
#[derive(Debug)]
struct Spawned {
    spawn: Spawn,
    /// Its time counts from here, as for players.
    created: Instant,
    /// Where it stands now: its spawn place until it moves.
    position: [f32; 3],
    rotation: [f32; 3],
    /// The movement commands it follows while the server moves it; none: standing, with the commands each movement
    /// group starts with.
    commands: Option<Vec<EntityCommand>>,
}

/// The spawned entities of a world, filed by position, and the ground they stand on.
#[derive(Debug, Default)]
pub struct WorldEntities {
    entities: HashMap<u32, Spawned>,
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// The world's base map, for the height of the ground; none: entities move in straight lines.
    terrain: Option<Arc<MapFile>>,
}

fn cell(x: f32) -> i32 {
    (x / CELL_SIZE).floor() as i32
}

fn cell_of(position: [f32; 3]) -> (i32, i32) {
    (cell(position[0]), cell(position[2]))
}

impl WorldEntities {
    /// Spawns these entities, each with the next guid.
    pub fn new(spawns: Vec<Spawn>, mut next_guid: impl FnMut() -> u32) -> Self {
        let mut world = Self::default();
        for spawn in spawns {
            world.add(next_guid(), spawn);
        }
        world
    }

    /// Spawns an entity with this guid at its spawn place.
    pub fn add(&mut self, guid: u32, spawn: Spawn) {
        let (position, rotation) = (spawn.position, spawn.rotation);
        self.cells.entry(cell_of(position)).or_default().push(guid);
        self.entities.insert(guid, Spawned { spawn, created: Instant::now(), position, rotation, commands: None });
    }

    /// Takes an entity out of the world.
    pub fn remove(&mut self, guid: u32) -> Option<Spawn> {
        let spawned = self.entities.remove(&guid)?;
        self.unfile(guid, spawned.position);
        Some(spawned.spawn)
    }

    fn unfile(&mut self, guid: u32, position: [f32; 3]) {
        let key = cell_of(position);
        if let Some(guids) = self.cells.get_mut(&key) {
            guids.retain(|&g| g != guid);
            if guids.is_empty() {
                self.cells.remove(&key);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    pub fn contains(&self, guid: u32) -> bool {
        self.entities.contains_key(&guid)
    }

    pub fn spawn(&self, guid: u32) -> Option<&Spawn> {
        self.entities.get(&guid).map(|s| &s.spawn)
    }

    /// Where an entity stands now, and which way it faces.
    pub fn place(&self, guid: u32) -> Option<([f32; 3], [f32; 3])> {
        self.entities.get(&guid).map(|s| (s.position, s.rotation))
    }

    /// Moves an entity (`WorldEntity.Relocate`).
    pub fn relocate(&mut self, guid: u32, position: [f32; 3], rotation: [f32; 3]) {
        let Some(spawned) = self.entities.get_mut(&guid) else { return };
        let old = std::mem::replace(&mut spawned.position, position);
        spawned.rotation = rotation;
        if cell_of(old) != cell_of(position) {
            self.unfile(guid, old);
            self.cells.entry(cell_of(position)).or_default().push(guid);
        }
    }

    /// The movement commands an entity follows (none: it stands still).
    pub fn set_commands(&mut self, guid: u32, commands: Option<Vec<EntityCommand>>) {
        if let Some(spawned) = self.entities.get_mut(&guid) {
            spawned.commands = commands;
        }
    }

    /// Milliseconds since the entity spawned: the time of its movement commands.
    pub fn time(&self, guid: u32) -> u32 {
        self.entities.get(&guid).map_or(0, |s| u32::try_from(s.created.elapsed().as_millis()).unwrap_or(u32::MAX))
    }

    pub fn set_terrain(&mut self, terrain: Option<Arc<MapFile>>) {
        self.terrain = terrain;
    }

    /// The height of the ground under a point, where the map has one.
    pub fn ground(&self, position: [f32; 3]) -> Option<f32> {
        self.terrain.as_ref()?.terrain_height(position)
    }

    /// The guids of the entities closer than `range` to `position` (NexusForever's `SearchCheckRange`).
    pub fn in_range(&self, position: [f32; 3], range: f32) -> HashSet<u32> {
        let (x, z) = (position[0], position[2]);
        let mut found = HashSet::new();
        for cell_x in cell(x - range)..=cell(x + range) {
            for cell_z in cell(z - range)..=cell(z + range) {
                for guid in self.cells.get(&(cell_x, cell_z)).into_iter().flatten() {
                    let Some(spawned) = self.entities.get(guid) else { continue };
                    let squared: f32 = spawned.position.iter().zip(position).map(|(a, b)| (a - b) * (a - b)).sum();
                    if squared < range * range {
                        found.insert(*guid);
                    }
                }
            }
        }
        found
    }

    /// The entities standing on the ground between `low` (included) and `high` (excluded), as (x, z), with where
    /// they stand.
    pub fn within(&self, low: [f32; 2], high: [f32; 2]) -> Vec<(u32, &Spawn, [f32; 3])> {
        let mut found = Vec::new();
        for cell_x in cell(low[0])..=cell(high[0]) {
            for cell_z in cell(low[1])..=cell(high[1]) {
                for guid in self.cells.get(&(cell_x, cell_z)).into_iter().flatten() {
                    let Some(spawned) = self.entities.get(guid) else { continue };
                    let [x, _, z] = spawned.position;
                    if x >= low[0] && x < high[0] && z >= low[1] && z < high[1] {
                        found.push((*guid, &spawned.spawn, spawned.position));
                    }
                }
            }
        }
        found
    }

    /// The entity's `ServerEntityCreate`: where it stands now, with the commands it follows.
    pub fn create(&self, guid: u32) -> Option<ServerEntityCreate> {
        let spawned = self.entities.get(&guid)?;
        let mut create = spawned.spawn.create(guid, self.time(guid));
        let commands = match &spawned.commands {
            Some(commands) => commands.clone(),
            None => Movement::new(spawned.position, spawned.rotation).commands(),
        };
        create.commands = commands;
        Some(create)
    }
}

/// Builds the spawns of a world's rows. Returns them, and the rows left out with the reason.
pub fn spawns(game: &GameData, rows: &[WorldEntity]) -> (Vec<Spawn>, Vec<(u32, NotSpawned)>) {
    let mut spawner = Spawner::new(game);
    let (mut spawns, mut left_out) = (Vec::with_capacity(rows.len()), Vec::new());
    for row in rows {
        match spawner.spawn(row) {
            Ok(spawn) => spawns.push(spawn),
            Err(reason) => left_out.push((row.id, reason)),
        }
    }
    (spawns, left_out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_data::UnitProperty;
    use starcore_protocol::messages::entity::EntityCommand;

    /// Properties 7 (base health) and 41 (shield) from `CreatureLevel`, 0 for the others.
    fn game() -> GameData {
        let mut game = GameData::default();
        for property in [7, 41] {
            game.unit_properties.insert(property, UnitProperty { default_value: 0.0, flags: 0, ..Default::default() });
        }
        for level in 1..=10 {
            let mut values = vec![0.0; 100];
            values[7] = 100.0 * level as f32;
            values[41] = 10.0 * level as f32;
            game.creature_levels.insert(level, values);
        }
        game.creature_level_count = 10;
        game.creatures.insert(500, CreatureEntry { archetype: 1, difficulty: 2, tier: 99 });
        let mut archetype = vec![1.0; 200];
        archetype[7] = 1.5;
        game.creature_archetypes.insert(1, archetype);
        let mut difficulty = vec![1.0; 200];
        difficulty[7] = 2.0;
        difficulty[41] = 0.5;
        game.creature_difficulties.insert(2, difficulty);
        game.emote_stand_states.insert(418, Some(1));
        game.emote_stand_states.insert(5, None);
        game
    }

    fn row(entity_type: u8) -> WorldEntity {
        WorldEntity {
            id: 9,
            entity_type,
            creature: 500,
            world: 870,
            position: [10.0, 20.0, 30.0],
            rotation: [-1.5, 0.0, 0.0],
            display_info: 22283,
            outfit_info: 9032,
            faction1: 171,
            faction2: 172,
            quest_checklist_idx: 4,
            ..Default::default()
        }
    }

    #[test]
    fn creature_properties_and_stats_follow_nexusforever() {
        let game = game();
        let mut spawner = Spawner::new(&game);
        let mut creature = row(entity_type::NON_PLAYER);
        creature.stats = vec![(0, 1.0), (10, 3.0), (15, 1.0), (99, 5.0)];
        creature.emote = Some(418);
        creature.vendor = Some(Vendor::default());
        let spawn = spawner.spawn(&creature).unwrap();
        // Level 3: 300 health, scaled by archetype (1.5) and difficulty (2); the tier has no row.
        assert_eq!(spawn.property(7), Some(900.0));
        assert_eq!(spawn.property(41), Some(15.0));
        assert_eq!(spawn.property(8), Some(0.0), "no UnitProperty2 row");
        assert_eq!(
            spawn.stats(),
            [
                StatValue { stat: 0, value: StatData::Integer(900) },
                StatValue { stat: 10, value: StatData::Integer(3) },
                StatValue { stat: 15, value: StatData::Integer(1) },
                StatValue { stat: 20, value: StatData::Integer(15) },
                StatValue { stat: 12, value: StatData::Data(1, 0) },
            ],
            "unknown stats dropped, health updated in place, then shield and the emote's stand state appended"
        );
        assert_eq!(
            spawn.model(),
            &EntityModel::Creature { entity_type: entity_type::NON_PLAYER, creature_id: 500, quest_checklist_idx: 0 }
        );
        let create = spawn.create(77, 5);
        assert_eq!((create.guid, create.time, create.create_flags), (77, 5, CREATE_FLAG_HAS_INTERACTION_PREREQ));
        assert_eq!(
            (create.faction1, create.faction2, create.display_info, create.outfit_info),
            (171, 172, 22283, 9032)
        );
        assert_eq!(create.properties.len(), all_properties().count());
        assert_eq!(create.world_placement, Tagged::Flag(false));
        assert_eq!(create.commands[1], EntityCommand::SetPosition { position: [10.0, 20.0, 30.0], blend: false });
        assert_eq!(create.commands[4], EntityCommand::SetRotation { rotation: [-1.5, 0.0, 0.0], blend: false });
        assert_eq!(create.commands[6], EntityCommand::SetStateDefault { strafe: false });
    }

    #[test]
    fn other_entity_types() {
        let game = game();
        let mut spawner = Spawner::new(&game);

        let mut door = row(entity_type::DOOR);
        door.emote = Some(418);
        door.active_prop_id = 7;
        let door = spawner.spawn(&door).unwrap();
        assert_eq!(door.model(), &EntityModel::Object { entity_type: entity_type::DOOR, creature_id: 500 });
        assert_eq!(door.property(7), Some(101.0), "every door has 101 base health");
        assert_eq!(
            door.stats(),
            [
                StatValue { stat: 0, value: StatData::Integer(100) },
                StatValue { stat: 20, value: StatData::Integer(10) },
                StatValue { stat: 12, value: StatData::Data(3, 0) },
            ],
            "health from the level before the door's own; closed, whatever the emote"
        );
        assert_eq!(
            door.create(1, 0).world_placement,
            Tagged::Value(WorldPlacement { active_prop_id: 7, socket_id: 0 })
        );

        let mut simple = row(entity_type::SIMPLE);
        simple.creature = 1;
        simple.vendor = Some(Vendor::default());
        simple.stats = vec![(12, 2.0)];
        simple.emote = Some(418);
        let simple = spawner.spawn(&simple).unwrap();
        assert_eq!(
            simple.model(),
            &EntityModel::Creature { entity_type: entity_type::SIMPLE, creature_id: 1, quest_checklist_idx: 4 },
            "only simple entities keep their quest checklist index; their creature need not exist"
        );
        assert_eq!(simple.property(7), Some(100.0), "no creature multipliers");
        assert_eq!(
            simple.stats()[0],
            StatValue { stat: 12, value: StatData::Data(1, 418) },
            "an existing stat keeps the emote"
        );
        assert_eq!(simple.create(1, 0).create_flags, 0, "only non-player vendors are flagged");

        let mut plain = row(entity_type::HARVEST_UNIT);
        plain.emote = Some(5);
        assert_eq!(spawner.spawn(&plain).unwrap().stats().len(), 2, "an emote that keeps the stand state");
        plain.emote = Some(0);
        assert_eq!(spawner.spawn(&plain).unwrap().stats()[2], StatValue { stat: 12, value: StatData::Data(0, 0) });

        assert_eq!(spawner.spawn(&row(entity_type::TAXI)), Err(NotSpawned::Taxi));
        assert_eq!(spawner.spawn(&row(entity_type::CHEST)), Err(NotSpawned::UnknownType));
        let mut unknown = row(entity_type::NON_PLAYER);
        unknown.creature = 1;
        assert_eq!(spawner.spawn(&unknown), Err(NotSpawned::UnknownCreature));
        assert_eq!(spawner.properties.len(), 2, "properties are shared by kind and level: doors, the others");
    }

    #[test]
    fn entities_are_found_by_range() {
        let game = game();
        let at = |id: u32, x: f32, z: f32| WorldEntity { id, position: [x, 0.0, z], ..row(entity_type::HARVEST_UNIT) };
        let rows = [at(1, 0.0, 0.0), at(2, 127.0, 0.0), at(3, 128.0, 0.0), at(4, -100.0, -60.0), at(5, 0.0, 300.0)];
        let (spawns, left_out) = spawns(&game, &rows);
        assert!(left_out.is_empty());
        let mut guid = 100;
        let world = WorldEntities::new(spawns, || {
            guid += 1;
            guid
        });
        assert_eq!(world.len(), 5);
        assert_eq!(world.spawn(102).map(|s| s.id), Some(2));
        assert_eq!(world.in_range([0.0, 0.0, 0.0], 128.0), HashSet::from([101, 102, 104]), "strictly closer");
        assert_eq!(world.in_range([0.0, 0.0, 250.0], 128.0), HashSet::from([105]));
        assert_eq!(world.in_range([0.0, 200.0, 0.0], 128.0), HashSet::new(), "height counts");
        assert_eq!(world.create(105).map(|c| c.guid), Some(105));
        assert!(world.create(1).is_none());
    }
}
