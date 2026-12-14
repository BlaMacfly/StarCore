//! Entities in the world, from NexusForever's `NexusForever.Network.World` (`Entity/` and the entity messages):
//! creation, destruction and the movement commands that clients and the server exchange.

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::messages::world::ItemVisual;
use crate::{Field, Message};

// ---------------------------------------------------------------- value encodings

/// A vector written as three packed half floats (`WritePackedVector3`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PackedVector3(pub [f32; 3]);

impl Field for PackedVector3 {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        self.0.iter().for_each(|&v| w.write_packed_f32(v));
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(Self([r.read_packed_f32()?, r.read_packed_f32()?, r.read_packed_f32()?]))
    }
}

/// A float written as a packed half float.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PackedF32(pub f32);

impl Field for PackedF32 {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_packed_f32(self.0);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(Self(r.read_packed_f32()?))
    }
}

/// A list NexusForever always sends empty and StarCore does not model yet: only its count, `bits` wide (32 by
/// default), which must be 0 when read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoEntries;

impl Field for NoEntries {
    fn write_field(&self, w: &mut BitWriter, bits: Option<u32>) {
        w.write_bits(0, bits.unwrap_or(32));
    }
    fn read_field(r: &mut BitReader<'_>, bits: Option<u32>) -> Result<Self, ReadError> {
        match r.read_bits(bits.unwrap_or(32))? {
            0 => Ok(Self),
            _ => Err(ReadError::InvalidValue("entries of a list StarCore does not model")),
        }
    }
}

/// Timed key frames: a count (`bits` wide), the times, then the values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keys<V> {
    pub times: Vec<u32>,
    /// One per time.
    pub values: Vec<V>,
}

impl<V: Field> Field for Keys<V> {
    fn write_field(&self, w: &mut BitWriter, bits: Option<u32>) {
        w.write_bits(self.times.len() as u64, bits.unwrap_or(32));
        self.times.iter().for_each(|&t| w.write_u32(t));
        self.values.iter().for_each(|v| v.write_field(w, None));
    }
    fn read_field(r: &mut BitReader<'_>, bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(bits.unwrap_or(32))? as usize;
        let times = (0..count).map(|_| r.read_u32()).collect::<Result<_, _>>()?;
        let values = (0..count).map(|_| V::read_field(r, None)).collect::<Result<_, _>>()?;
        Ok(Self { times, values })
    }
}

/// NexusForever reads some float fields with `ReadUInt` (a numeric conversion, not the float's bits) and writes them
/// with `Write(float)`: a relayed value changes, as it does in NexusForever.
fn read_u32_as_f32(r: &mut BitReader<'_>) -> Result<f32, ReadError> {
    Ok(r.read_u32()? as f32)
}

// ---------------------------------------------------------------- movement commands

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct PositionKeys {
    #[field(bits = 10)]
    pub keys: Keys<[f32; 3]>,
    #[field(bits = 2)]
    pub spline_type: u8,
    pub offset: u32,
    pub blend: bool,
}

/// Velocity and move key frames.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct VectorKeys {
    #[field(bits = 10)]
    pub keys: Keys<PackedVector3>,
    #[field(bits = 2)]
    pub spline_type: u8,
    pub offset: u32,
    pub blend: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct ScaleKeys {
    #[field(bits = 8)]
    pub keys: Keys<PackedF32>,
    #[field(bits = 2)]
    pub spline_type: u8,
    pub offset: u32,
    pub blend: bool,
}

/// State and mode key frames (`StateFlags`, `ModeType`).
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct FlagKeys {
    #[field(bits = 8)]
    pub keys: Keys<u32>,
    pub offset: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct PositionPath {
    #[field(count = 10)]
    pub positions: Vec<[f32; 3]>,
    #[field(packed)]
    pub speed: f32,
    #[field(bits = 2)]
    pub spline_type: u8,
    #[field(bits = 4)]
    pub spline_mode: u8,
    pub offset: u32,
    pub blend: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct PositionSpline {
    pub spline_id: u32,
    pub speed: f32,
    pub position: f32,
    pub formation: PackedVector3,
    #[field(bits = 4)]
    pub spline_mode: u8,
    pub offset: u32,
    pub blend: bool,
    pub is_continuing: bool,
    pub adjust_speed_to_length: bool,
}

/// NexusForever quirks: the speed is read as a packed float but written as a float, and the heights and position
/// are read with `ReadUInt`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PositionMultiSpline {
    pub spline_ids: Vec<u32>,
    pub speed: f32,
    pub position: f32,
    pub takeoff_height: f32,
    pub landing_height: f32,
    pub formation: PackedVector3,
    pub spline_mode: u8,
    pub offset: u32,
    pub flags: u32,
    pub blend: bool,
    pub is_continuing: bool,
}

impl Field for PositionMultiSpline {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.spline_ids.len() as u64, 10);
        self.spline_ids.iter().for_each(|&id| w.write_u32(id));
        for value in [self.speed, self.position, self.takeoff_height, self.landing_height] {
            w.write_f32(value);
        }
        self.formation.write_field(w, None);
        w.write_bits(u64::from(self.spline_mode), 4);
        w.write_u32(self.offset);
        w.write_u32(self.flags);
        w.write_bool(self.blend);
        w.write_bool(self.is_continuing);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(10)? as usize;
        Ok(Self {
            spline_ids: (0..count).map(|_| r.read_u32()).collect::<Result<_, _>>()?,
            speed: r.read_packed_f32()?,
            position: read_u32_as_f32(r)?,
            takeoff_height: read_u32_as_f32(r)?,
            landing_height: read_u32_as_f32(r)?,
            formation: PackedVector3::read_field(r, None)?,
            spline_mode: r.read_bits(4)? as u8,
            offset: r.read_u32()?,
            flags: r.read_u32()?,
            blend: r.read_bool()?,
            is_continuing: r.read_bool()?,
        })
    }
}

/// NexusForever quirk: the gravity is read with `ReadUInt`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PositionProjectile {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub flight_time: u32,
    pub gravity: f32,
    pub offset: u32,
    pub blend: bool,
}

impl Field for PositionProjectile {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        self.position.write_field(w, None);
        self.rotation.write_field(w, None);
        w.write_u32(self.flight_time);
        w.write_f32(self.gravity);
        w.write_u32(self.offset);
        w.write_bool(self.blend);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(Self {
            position: Field::read_field(r, None)?,
            rotation: Field::read_field(r, None)?,
            flight_time: r.read_u32()?,
            gravity: read_u32_as_f32(r)?,
            offset: r.read_u32()?,
            blend: r.read_bool()?,
        })
    }
}

/// NexusForever quirk: the position is read with `ReadUInt`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RotationSpline {
    pub spline_id: u32,
    pub speed: u16,
    pub position: f32,
    pub spline_mode: u8,
    pub offset: u32,
    pub blend: bool,
    pub adjust_speed_to_length: bool,
}

impl Field for RotationSpline {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_u32(self.spline_id);
        w.write_u16(self.speed);
        w.write_f32(self.position);
        w.write_bits(u64::from(self.spline_mode), 4);
        w.write_u32(self.offset);
        w.write_bool(self.blend);
        w.write_bool(self.adjust_speed_to_length);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(Self {
            spline_id: r.read_u32()?,
            speed: r.read_u16()?,
            position: read_u32_as_f32(r)?,
            spline_mode: r.read_bits(4)? as u8,
            offset: r.read_u32()?,
            blend: r.read_bool()?,
            adjust_speed_to_length: r.read_bool()?,
        })
    }
}

/// NexusForever quirk: the position and heights are read with `ReadUInt`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RotationMultiSpline {
    pub spline_ids: Vec<u32>,
    pub speed: f32,
    pub position: f32,
    pub takeoff_height: f32,
    pub landing_height: f32,
    pub spline_mode: u8,
    pub offset: u32,
    pub flags: u32,
    pub blend: bool,
}

impl Field for RotationMultiSpline {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.spline_ids.len() as u64, 10);
        self.spline_ids.iter().for_each(|&id| w.write_u32(id));
        w.write_packed_f32(self.speed);
        for value in [self.position, self.takeoff_height, self.landing_height] {
            w.write_f32(value);
        }
        w.write_bits(u64::from(self.spline_mode), 4);
        w.write_u32(self.offset);
        w.write_u32(self.flags);
        w.write_bool(self.blend);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(10)? as usize;
        Ok(Self {
            spline_ids: (0..count).map(|_| r.read_u32()).collect::<Result<_, _>>()?,
            speed: r.read_packed_f32()?,
            position: read_u32_as_f32(r)?,
            takeoff_height: read_u32_as_f32(r)?,
            landing_height: read_u32_as_f32(r)?,
            spline_mode: r.read_bits(4)? as u8,
            offset: r.read_u32()?,
            flags: r.read_u32()?,
            blend: r.read_bool()?,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct RotationSpin {
    pub rotation: [f32; 3],
    pub flight_time: u32,
    #[field(packed)]
    pub spin: f32,
    pub offset: u32,
    pub blend: bool,
}

/// A movement command (NexusForever's `EntityCommand` and its models), written as its 5-bit id then its model.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityCommand {
    SetTime {
        time: u32,
    },
    SetPlatform {
        unit_id: u32,
    },
    SetPosition {
        position: [f32; 3],
        blend: bool,
    },
    SetPositionKeys(PositionKeys),
    SetPositionPath(PositionPath),
    SetPositionSpline(PositionSpline),
    SetPositionMultiSpline(PositionMultiSpline),
    SetPositionProjectile(PositionProjectile),
    SetVelocity {
        velocity: PackedVector3,
        blend: bool,
    },
    SetVelocityKeys(VectorKeys),
    SetVelocityDefaults {
        blend: bool,
    },
    SetMove {
        movement: PackedVector3,
        blend: bool,
    },
    SetMoveKeys(VectorKeys),
    SetMoveDefaults {
        blend: bool,
    },
    SetRotation {
        rotation: [f32; 3],
        blend: bool,
    },
    SetRotationKeys(PositionKeys),
    SetRotationSpline(RotationSpline),
    SetRotationMultiSpline(RotationMultiSpline),
    SetRotationFaceUnit {
        unit_id: u32,
        blend: bool,
    },
    SetRotationFacePosition {
        position: [f32; 3],
        blend: bool,
    },
    SetRotationSpin(RotationSpin),
    SetRotationDefaults {
        blend: bool,
    },
    SetScale {
        scale: PackedF32,
        blend: bool,
    },
    SetScaleKeys(ScaleKeys),
    /// `StateFlags`.
    SetState {
        state: u32,
    },
    SetStateKeys(FlagKeys),
    SetStateDefault {
        strafe: bool,
    },
    /// `ModeType`.
    SetMode {
        mode: u32,
    },
    SetModeKeys(FlagKeys),
    SetModeDefault {
        unused: bool,
    },
}

impl EntityCommand {
    /// The command's id (NexusForever's `EntityCommand` value).
    pub fn id(&self) -> u8 {
        match self {
            Self::SetTime { .. } => 0,
            Self::SetPlatform { .. } => 1,
            Self::SetPosition { .. } => 2,
            Self::SetPositionKeys(_) => 3,
            Self::SetPositionPath(_) => 4,
            Self::SetPositionSpline(_) => 5,
            Self::SetPositionMultiSpline(_) => 6,
            Self::SetPositionProjectile(_) => 7,
            Self::SetVelocity { .. } => 8,
            Self::SetVelocityKeys(_) => 9,
            Self::SetVelocityDefaults { .. } => 10,
            Self::SetMove { .. } => 11,
            Self::SetMoveKeys(_) => 12,
            Self::SetMoveDefaults { .. } => 13,
            Self::SetRotation { .. } => 14,
            Self::SetRotationKeys(_) => 15,
            Self::SetRotationSpline(_) => 16,
            Self::SetRotationMultiSpline(_) => 17,
            Self::SetRotationFaceUnit { .. } => 18,
            Self::SetRotationFacePosition { .. } => 19,
            Self::SetRotationSpin(_) => 20,
            Self::SetRotationDefaults { .. } => 21,
            Self::SetScale { .. } => 22,
            Self::SetScaleKeys(_) => 23,
            Self::SetState { .. } => 24,
            Self::SetStateKeys(_) => 25,
            Self::SetStateDefault { .. } => 26,
            Self::SetMode { .. } => 27,
            Self::SetModeKeys(_) => 28,
            Self::SetModeDefault { .. } => 29,
        }
    }

    /// Reads the model of command `id`; `None` for an id NexusForever has no model for.
    fn read_model(id: u8, r: &mut BitReader<'_>) -> Result<Option<Self>, ReadError> {
        fn read<T: Field>(r: &mut BitReader<'_>) -> Result<T, ReadError> {
            T::read_field(r, None)
        }
        Ok(Some(match id {
            0 => Self::SetTime { time: r.read_u32()? },
            1 => Self::SetPlatform { unit_id: r.read_u32()? },
            2 => Self::SetPosition { position: read(r)?, blend: r.read_bool()? },
            3 => Self::SetPositionKeys(read(r)?),
            4 => Self::SetPositionPath(read(r)?),
            5 => Self::SetPositionSpline(read(r)?),
            6 => Self::SetPositionMultiSpline(read(r)?),
            7 => Self::SetPositionProjectile(read(r)?),
            8 => Self::SetVelocity { velocity: read(r)?, blend: r.read_bool()? },
            9 => Self::SetVelocityKeys(read(r)?),
            10 => Self::SetVelocityDefaults { blend: r.read_bool()? },
            11 => Self::SetMove { movement: read(r)?, blend: r.read_bool()? },
            12 => Self::SetMoveKeys(read(r)?),
            13 => Self::SetMoveDefaults { blend: r.read_bool()? },
            14 => Self::SetRotation { rotation: read(r)?, blend: r.read_bool()? },
            15 => Self::SetRotationKeys(read(r)?),
            16 => Self::SetRotationSpline(read(r)?),
            17 => Self::SetRotationMultiSpline(read(r)?),
            18 => Self::SetRotationFaceUnit { unit_id: r.read_u32()?, blend: r.read_bool()? },
            19 => Self::SetRotationFacePosition { position: read(r)?, blend: r.read_bool()? },
            20 => Self::SetRotationSpin(read(r)?),
            21 => Self::SetRotationDefaults { blend: r.read_bool()? },
            22 => Self::SetScale { scale: read(r)?, blend: r.read_bool()? },
            23 => Self::SetScaleKeys(read(r)?),
            24 => Self::SetState { state: r.read_u32()? },
            25 => Self::SetStateKeys(read(r)?),
            26 => Self::SetStateDefault { strafe: r.read_bool()? },
            27 => Self::SetMode { mode: r.read_u32()? },
            28 => Self::SetModeKeys(read(r)?),
            29 => Self::SetModeDefault { unused: r.read_bool()? },
            _ => return Ok(None),
        }))
    }
}

impl Field for EntityCommand {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(u64::from(self.id()), 5);
        match self {
            Self::SetTime { time: value }
            | Self::SetPlatform { unit_id: value }
            | Self::SetState { state: value }
            | Self::SetMode { mode: value } => w.write_u32(*value),
            Self::SetPosition { position: vector, blend }
            | Self::SetRotation { rotation: vector, blend }
            | Self::SetRotationFacePosition { position: vector, blend } => {
                vector.write_field(w, None);
                w.write_bool(*blend);
            }
            Self::SetPositionKeys(keys) | Self::SetRotationKeys(keys) => keys.write_field(w, None),
            Self::SetPositionPath(path) => path.write_field(w, None),
            Self::SetPositionSpline(spline) => spline.write_field(w, None),
            Self::SetPositionMultiSpline(spline) => spline.write_field(w, None),
            Self::SetPositionProjectile(projectile) => projectile.write_field(w, None),
            Self::SetVelocity { velocity: vector, blend } | Self::SetMove { movement: vector, blend } => {
                vector.write_field(w, None);
                w.write_bool(*blend);
            }
            Self::SetVelocityKeys(keys) | Self::SetMoveKeys(keys) => keys.write_field(w, None),
            Self::SetVelocityDefaults { blend: flag }
            | Self::SetMoveDefaults { blend: flag }
            | Self::SetRotationDefaults { blend: flag }
            | Self::SetStateDefault { strafe: flag }
            | Self::SetModeDefault { unused: flag } => w.write_bool(*flag),
            Self::SetRotationSpline(spline) => spline.write_field(w, None),
            Self::SetRotationMultiSpline(spline) => spline.write_field(w, None),
            Self::SetRotationFaceUnit { unit_id, blend } => {
                w.write_u32(*unit_id);
                w.write_bool(*blend);
            }
            Self::SetRotationSpin(spin) => spin.write_field(w, None),
            Self::SetScale { scale, blend } => {
                scale.write_field(w, None);
                w.write_bool(*blend);
            }
            Self::SetScaleKeys(keys) => keys.write_field(w, None),
            Self::SetStateKeys(keys) | Self::SetModeKeys(keys) => keys.write_field(w, None),
        }
    }

    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let id = r.read_bits(5)? as u8;
        Self::read_model(id, r)?.ok_or(ReadError::InvalidValue("unknown entity command"))
    }
}

/// The client's movement: the commands of the unit it controls.
///
/// NexusForever quirks: the count is read as 32 bits (the server writes 5), and reading stops silently at a command
/// id without a model, keeping the commands read so far.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(client, opcode = ClientEntityCommand)]
pub struct ClientEntityCommand {
    pub time: u32,
    pub commands: ClientCommands,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClientCommands(pub Vec<EntityCommand>);

impl Field for ClientCommands {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_u32(self.0.len() as u32);
        self.0.iter().for_each(|c| c.write_field(w, None));
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_u32()?;
        let mut commands = Vec::new();
        for _ in 0..count {
            let id = r.read_bits(5)? as u8;
            match EntityCommand::read_model(id, r)? {
                Some(command) => commands.push(command),
                None => break,
            }
        }
        Ok(Self(commands))
    }
}

/// Movement of an entity, sent to the players who see it.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerEntityCommand)]
pub struct ServerEntityCommand {
    pub guid: u32,
    pub time: u32,
    pub time_reset: bool,
    pub server_controlled: bool,
    #[field(count = 5)]
    pub commands: Vec<EntityCommand>,
}

/// Gives the client control of a unit's movement (or takes it back).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMovementControl)]
pub struct ServerMovementControl {
    pub ticket: u32,
    pub immediate: bool,
    pub unit_id: u32,
}

// ---------------------------------------------------------------- creation

/// A stat's initial value (`StatValueInitial`): 5-bit `Stat`, 2-bit type, then the value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatValue {
    pub stat: u8,
    pub value: StatData,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StatData {
    Integer(u32),
    Float(f32),
    /// Stats 12 and 13: a value and data.
    Data(u32, u32),
    /// Type 3: nothing follows.
    None,
}

impl Field for StatValue {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(u64::from(self.stat), 5);
        match self.value {
            StatData::Integer(value) => {
                w.write_bits(0, 2);
                w.write_u32(value);
            }
            StatData::Float(value) => {
                w.write_bits(1, 2);
                w.write_f32(value);
            }
            StatData::Data(value, data) => {
                w.write_bits(2, 2);
                w.write_u32(value);
                w.write_u32(data);
            }
            StatData::None => w.write_bits(3, 2),
        }
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let stat = r.read_bits(5)? as u8;
        let value = match r.read_bits(2)? {
            0 => StatData::Integer(r.read_u32()?),
            1 => StatData::Float(r.read_f32()?),
            2 => StatData::Data(r.read_u32()?, r.read_u32()?),
            _ => StatData::None,
        };
        Ok(Self { stat, value })
    }
}

/// A property's base and current value (`PropertyValue`, 8-bit `Property`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Field)]
pub struct PropertyValue {
    pub property: u8,
    pub base_value: f32,
    pub value: f32,
}

/// What a player looks like to others (`PlayerEntityModel`).
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct PlayerEntityModel {
    pub id: u64,
    #[field(bits = 14)]
    pub realm_id: u16,
    pub name: String,
    #[field(bits = 5)]
    pub race: u8,
    #[field(bits = 5)]
    pub class: u8,
    #[field(bits = 2)]
    pub sex: u8,
    pub group_id: u64,
    #[field(count = 8)]
    pub pet_ids: Vec<u32>,
    pub guild_name: String,
    #[field(bits = 4)]
    pub guild_type: u8,
    #[field(count = 5)]
    pub guild_ids: Vec<u64>,
    #[field(count = 6)]
    pub bones: Vec<f32>,
    #[field(bits = 3)]
    pub pvp_flag: u8,
    pub unknown_4c: u8,
    #[field(bits = 14)]
    pub title: u16,
}

/// What a dead player's ghost looks like (`GhostEntityModel`): NexusForever's `GhostEntity` leaves the id, realm,
/// group and bones empty.
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct GhostEntityModel {
    pub id: u64,
    #[field(bits = 14)]
    pub realm_id: u16,
    pub name: String,
    #[field(bits = 5)]
    pub race: u8,
    #[field(bits = 5)]
    pub class: u8,
    #[field(bits = 2)]
    pub sex: u8,
    pub group_id: u64,
    pub guild_name: String,
    #[field(bits = 4)]
    pub guild_type: u8,
    #[field(count = 5)]
    pub guild_ids: Vec<u64>,
    #[field(count = 6)]
    pub bones: Vec<f32>,
    #[field(bits = 14)]
    pub title: u16,
}

/// `EntityType` values.
pub mod entity_type {
    pub const NON_PLAYER: u8 = 0;
    pub const CHEST: u8 = 1;
    pub const DESTRUCTIBLE: u8 = 2;
    pub const VEHICLE: u8 = 3;
    pub const DOOR: u8 = 4;
    pub const HARVEST_UNIT: u8 = 5;
    pub const CORPSE_UNIT: u8 = 6;
    pub const MOUNT: u8 = 7;
    pub const COLLECTABLE_UNIT: u8 = 8;
    pub const TAXI: u8 = 9;
    pub const SIMPLE: u8 = 10;
    pub const PLATFORM: u8 = 11;
    pub const MAIL_BOX: u8 = 12;
    pub const AI_TURRET: u8 = 13;
    pub const INSTANCE_PORTAL: u8 = 14;
    pub const BIND_POINT: u8 = 19;
    pub const PLAYER: u8 = 20;
    pub const GHOST: u8 = 23;
    pub const SIMPLE_COLLIDABLE: u8 = 32;
}

/// Entity types whose model is a creature id and a quest checklist index.
const CREATURE_MODELS: [u8; 6] = [
    entity_type::NON_PLAYER,
    entity_type::COLLECTABLE_UNIT,
    entity_type::SIMPLE,
    entity_type::PLATFORM,
    entity_type::AI_TURRET,
    entity_type::SIMPLE_COLLIDABLE,
];
/// Entity types whose model is a creature id only.
const OBJECT_MODELS: [u8; 5] = [
    entity_type::DESTRUCTIBLE,
    entity_type::DOOR,
    entity_type::HARVEST_UNIT,
    entity_type::MAIL_BOX,
    entity_type::BIND_POINT,
];

/// An entity's type (6 bits) and the model that goes with it: players, their ghosts, and the entity types of
/// NexusForever's world database.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityModel {
    /// `EntityType.Player` (20).
    Player(PlayerEntityModel),
    /// A creature (18 bits) and its quest checklist index: `NonPlayerEntityModel`, `CollectableUnitEntityModel`,
    /// `SimpleEntityModel`, `PlatformEntityModel`, `AiTurretEntityModel`, `SimpleCollidableEntityModel`.
    Creature { entity_type: u8, creature_id: u32, quest_checklist_idx: u8 },
    /// A creature (18 bits) only: `DestructibleEntityModel`, `DoorEntityModel`, `HarvestUnitEntityModel`,
    /// `MailboxEntityModel`, `BindpointEntityModel`.
    Object { entity_type: u8, creature_id: u32 },
    /// `InstancePortalEntityModel` (14).
    InstancePortal { creature_id: u32, remaining_time_ms: u32 },
    /// `EntityType.Ghost` (23).
    Ghost(GhostEntityModel),
}

impl EntityModel {
    /// The model of a world database entity of this type, if StarCore models it.
    pub fn world(entity_type: u8, creature_id: u32, quest_checklist_idx: u8) -> Option<Self> {
        if CREATURE_MODELS.contains(&entity_type) {
            Some(Self::Creature { entity_type, creature_id, quest_checklist_idx })
        } else if OBJECT_MODELS.contains(&entity_type) {
            Some(Self::Object { entity_type, creature_id })
        } else if entity_type == entity_type::INSTANCE_PORTAL {
            Some(Self::InstancePortal { creature_id, remaining_time_ms: 0 })
        } else {
            None
        }
    }

    pub fn entity_type(&self) -> u8 {
        match self {
            Self::Player(_) => entity_type::PLAYER,
            Self::Creature { entity_type, .. } | Self::Object { entity_type, .. } => *entity_type,
            Self::InstancePortal { .. } => entity_type::INSTANCE_PORTAL,
            Self::Ghost(_) => entity_type::GHOST,
        }
    }
}

impl Default for EntityModel {
    fn default() -> Self {
        Self::Player(PlayerEntityModel::default())
    }
}

impl Field for EntityModel {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(u64::from(self.entity_type()), 6);
        match self {
            Self::Player(model) => model.write_field(w, None),
            Self::Creature { creature_id, quest_checklist_idx, .. } => {
                w.write_bits(u64::from(*creature_id), 18);
                w.write_u8(*quest_checklist_idx);
            }
            Self::Object { creature_id, .. } => w.write_bits(u64::from(*creature_id), 18),
            Self::InstancePortal { creature_id, remaining_time_ms } => {
                w.write_bits(u64::from(*creature_id), 18);
                w.write_u32(*remaining_time_ms);
            }
            Self::Ghost(model) => model.write_field(w, None),
        }
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let entity_type = r.read_bits(6)? as u8;
        if entity_type == entity_type::PLAYER {
            return Ok(Self::Player(PlayerEntityModel::read_field(r, None)?));
        }
        if entity_type == entity_type::GHOST {
            return Ok(Self::Ghost(GhostEntityModel::read_field(r, None)?));
        }
        if !CREATURE_MODELS.contains(&entity_type)
            && !OBJECT_MODELS.contains(&entity_type)
            && entity_type != entity_type::INSTANCE_PORTAL
        {
            return Err(ReadError::InvalidValue("entity type StarCore does not model"));
        }
        let creature_id = r.read_bits(18)? as u32;
        Ok(if CREATURE_MODELS.contains(&entity_type) {
            Self::Creature { entity_type, creature_id, quest_checklist_idx: r.read_u8()? }
        } else if OBJECT_MODELS.contains(&entity_type) {
            Self::Object { entity_type, creature_id }
        } else {
            Self::InstancePortal { creature_id, remaining_time_ms: r.read_u32()? }
        })
    }
}

/// A 2-bit type, then a flag (type 0), a value (type 1) or nothing (types 2 and 3): NexusForever's unknown
/// structures of `ServerEntityCreate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tagged<T> {
    Flag(bool),
    Value(T),
    Empty(u8),
}

impl<T> Default for Tagged<T> {
    fn default() -> Self {
        Self::Flag(false)
    }
}

impl<T: Field> Field for Tagged<T> {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        match self {
            Self::Flag(flag) => {
                w.write_bits(0, 2);
                w.write_bool(*flag);
            }
            Self::Value(value) => {
                w.write_bits(1, 2);
                value.write_field(w, None);
            }
            Self::Empty(kind) => w.write_bits(u64::from(*kind), 2),
        }
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(match r.read_bits(2)? {
            0 => Self::Flag(r.read_bool()?),
            1 => Self::Value(T::read_field(r, None)?),
            kind => Self::Empty(kind as u8),
        })
    }
}

/// `UnknownStructureA8`'s value: 17 bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct UnknownA8 {
    #[field(bits = 17)]
    pub value: u32,
}

/// Where an entity is attached (`WorldPlacement`): an active prop and a socket.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct WorldPlacement {
    pub active_prop_id: u64,
    #[field(bits = 14)]
    pub socket_id: u16,
}

/// `UnknownStructureC8`'s values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct UnknownC8 {
    pub unknown1: u32,
    #[field(bits = 18)]
    pub unknown2: u32,
}

/// Makes an entity appear for a player.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerEntityCreate)]
pub struct ServerEntityCreate {
    pub guid: u32,
    pub model: EntityModel,
    /// `EntityCreateFlag`.
    pub create_flags: u8,
    #[field(count = 5)]
    pub stats: Vec<StatValue>,
    pub time: u32,
    #[field(count = 5)]
    pub commands: Vec<EntityCommand>,
    #[field(count = 8)]
    pub properties: Vec<PropertyValue>,
    #[field(count = 7)]
    pub visible_items: Vec<ItemVisual>,
    #[field(bits = 9)]
    pub spell_init: NoEntries,
    pub current_spell_unique_id: u32,
    #[field(bits = 14)]
    pub faction1: u16,
    #[field(bits = 14)]
    pub faction2: u16,
    pub unit_tag_owner: u32,
    pub group_tag_owner: u64,
    pub unknown_a8: Tagged<UnknownA8>,
    pub world_placement: Tagged<WorldPlacement>,
    pub unknown_c8: Tagged<UnknownC8>,
    #[field(bits = 14)]
    pub mini_map_marker: u16,
    #[field(bits = 17)]
    pub display_info: u32,
    #[field(bits = 15)]
    pub outfit_info: u16,
}

/// Makes an entity disappear.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityDestroy)]
pub struct ServerEntityDestroy {
    pub guid: u32,
    pub unknown0: bool,
}

/// Tells the client which unit is its player.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerPlayerChanged)]
pub struct ServerPlayerChanged {
    pub guid: u32,
    /// Always 1.
    pub unknown1: u32,
}

/// A player's path, shown on its unit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerSetUnitPathType)]
pub struct ServerSetUnitPathType {
    pub unit_id: u32,
    #[field(bits = 3)]
    pub path: u8,
}

/// What a unit looks like now: every visual it has (`WorldEntity.BuildVisualUpdate`; a player's adds its race and
/// sex).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityVisualUpdate)]
pub struct ServerEntityVisualUpdate {
    pub unit_id: u32,
    #[field(bits = 5)]
    pub race: u8,
    #[field(bits = 2)]
    pub sex: u8,
    #[field(bits = 18)]
    pub creature_id: u32,
    #[field(bits = 17)]
    pub display_info: u32,
    #[field(bits = 15)]
    pub outfit_info: u16,
    pub item_color_set_id: u32,
    pub unknown6: bool,
    pub item_visuals: Vec<ItemVisual>,
}

/// The properties of a unit that changed.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerEntityPropertiesUpdate)]
pub struct ServerEntityPropertiesUpdate {
    pub unit_id: u32,
    #[field(count = 8)]
    pub properties: Vec<PropertyValue>,
}

/// Another unit's health, which refreshes its health bar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityHealthUpdate)]
pub struct ServerEntityHealthUpdate {
    pub unit_id: u32,
    pub health: u32,
    pub unknown0: bool,
}

/// An integer stat of a unit changed (`StatValueUpdate`: the stat, then the value with no type).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerEntityStatUpdateInteger)]
pub struct ServerEntityStatUpdateInteger {
    pub unit_id: u32,
    #[field(bits = 5)]
    pub stat: u8,
    pub value: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T: Field + PartialEq + std::fmt::Debug>(value: &T) -> T {
        let mut w = BitWriter::default();
        value.write_field(&mut w, None);
        let bytes = w.finish();
        T::read_field(&mut BitReader::new(&bytes), None).unwrap()
    }

    #[test]
    fn symmetric_commands_round_trip() {
        let commands = [
            EntityCommand::SetTime { time: 7 },
            EntityCommand::SetPosition { position: [1.0, -2.5, 3.0], blend: true },
            EntityCommand::SetVelocity { velocity: PackedVector3([1.0, 0.5, -2.0]), blend: false },
            EntityCommand::SetMoveKeys(VectorKeys {
                keys: Keys { times: vec![1, 2], values: vec![PackedVector3([1.0; 3]), PackedVector3([2.0; 3])] },
                spline_type: 2,
                offset: 9,
                blend: true,
            }),
            EntityCommand::SetStateKeys(FlagKeys { keys: Keys { times: vec![5], values: vec![0x40] }, offset: 1 }),
            EntityCommand::SetRotationSpin(RotationSpin {
                rotation: [0.0, 1.0, 0.0],
                flight_time: 3,
                spin: 0.5,
                offset: 2,
                blend: true,
            }),
            EntityCommand::SetModeDefault { unused: true },
        ];
        for command in commands {
            assert_eq!(round_trip(&command), command);
        }
    }

    #[test]
    fn client_commands_stop_at_an_unknown_id() {
        let mut w = BitWriter::default();
        w.write_u32(3);
        EntityCommand::SetTime { time: 1 }.write_field(&mut w, None);
        w.write_bits(31, 5);
        let bytes = w.finish();
        let commands = ClientCommands::read_field(&mut BitReader::new(&bytes), None).unwrap();
        assert_eq!(commands.0, [EntityCommand::SetTime { time: 1 }]);
    }

    #[test]
    fn uint_read_floats_convert_their_value() {
        let projectile = PositionProjectile { gravity: 2.0, ..Default::default() };
        let mut w = BitWriter::default();
        projectile.write_field(&mut w, None);
        let bytes = w.finish();
        let read = PositionProjectile::read_field(&mut BitReader::new(&bytes), None).unwrap();
        assert_eq!(read.gravity, 2.0f32.to_bits() as f32, "NexusForever's ReadUInt");
    }
}
