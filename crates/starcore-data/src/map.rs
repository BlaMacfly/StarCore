//! Base map files (`map/*.nfmap`), written by NexusForever's MapGenerator from the client's `.area` files: for each
//! grid of a world, the cells that carry zone ids, zone boundaries and a terrain height map.
//!
//! Format (little-endian, NexusForever's `MapFile`, version 4): magic `NFMP`, version, client build, the asset path
//! (.NET `BinaryWriter` string: 7-bit encoded length, UTF-8), a grid count, then per grid its X, Y and cells; per cell
//! its X, Y, flags and, in flag order, 4 zone ids (`Zone`), 17×17 half-float heights (`Height`) and 64×64 zone
//! boundary bytes (`ZoneBound`), both stored row by row.
//!
//! Quirks kept from NexusForever: a grid is looked up with its Z index as the file's X and its X index as the file's Y,
//! while a cell is looked up with X as X; zone boundaries are sampled at even indexes only.

use crate::DataError;
use std::collections::HashMap;
use std::path::Path;

const MAGIC: u32 = 0x504D_464E; // "NFMP"
const VERSION: u32 = 4;
const BUILD: u32 = 16042;

/// Grids in a world along one axis; the middle one is at position 0.
pub const WORLD_GRID_COUNT: i32 = 128;
pub const WORLD_GRID_ORIGIN: i32 = WORLD_GRID_COUNT / 2;
/// World units on a side of a grid.
pub const GRID_SIZE: i32 = 512;
/// Cells along one side of a grid (32 world units each).
pub const GRID_CELL_COUNT: i32 = 16;

const FLAG_ZONE: u32 = 0x01;
const FLAG_HEIGHT: u32 = 0x02;
const FLAG_ZONE_BOUND: u32 = 0x10;

const BOUND_WORLD_ZONE_1: u8 = 0x08;
const BOUND_WORLD_ZONE_2: u8 = 0x10;
const BOUND_WORLD_ZONE_0: u8 = 0x20;
const BOUND_ROAD_MARCH: u8 = 0x01;

#[derive(Debug, Clone, Default)]
struct Cell {
    zone_ids: Option<[u32; 4]>,
    /// 17×17 heights, row by row (`[y * 17 + x]`).
    heights: Option<Vec<f32>>,
    /// 64×64 boundary flags, row by row (`[y * 64 + x]`).
    bounds: Option<Vec<u8>>,
}

impl Cell {
    fn zone_id(&self, x: f32, z: f32) -> Option<u32> {
        let ids = self.zone_ids?;
        if let Some(flags) = self.bound_flags(x, z) {
            for (flag, index) in [(BOUND_WORLD_ZONE_2, 2), (BOUND_WORLD_ZONE_1, 1), (BOUND_WORLD_ZONE_0, 0)] {
                if flags & flag != 0 {
                    return Some(ids[index]);
                }
            }
        }
        Some(ids[0])
    }

    fn bound_flags(&self, x: f32, z: f32) -> Option<u8> {
        let bounds = self.bounds.as_ref()?;
        let origin = (WORLD_GRID_ORIGIN * GRID_SIZE) as f32;
        let local_x = ((x + origin).floor() as u32 & 31) * 2;
        let local_z = ((z + origin).floor() as u32 & 31) * 2;
        bounds.get((local_z * 64 + local_x) as usize).copied()
    }

    /// NexusForever's `MapFileCell.GetTerrainHeight`: two triangles per 2×2 unit square.
    fn height(&self, x: f32, z: f32) -> Option<f32> {
        let heights = self.heights.as_ref()?;
        let origin = (WORLD_GRID_ORIGIN * GRID_SIZE) as f32;
        let (true_x, true_z) = (x + origin, z + origin);
        let (vertex_x, vertex_z) = ((true_x / 2.0).floor() as u32, (true_z / 2.0).floor() as u32);
        let (local_x, local_z) = ((vertex_x & 15) as usize, (vertex_z & 15) as usize);
        let at = |x: usize, y: usize| heights[y * 17 + x];
        let (p1, p2) = (at(local_x + 1, local_z), at(local_x, local_z + 1));
        let (square_x, square_z) = (true_x / 2.0 - vertex_x as f32, true_z / 2.0 - vertex_z as f32);
        Some(if square_x + square_z < 1.0 {
            let p0 = at(local_x, local_z);
            p0 + (p1 - p0) * square_x + (p2 - p0) * square_z
        } else {
            let p3 = at(local_x + 1, local_z + 1);
            p3 + (p1 - p3) * (1.0 - square_z) + (p2 - p3) * (1.0 - square_x)
        })
    }
}

/// A world's base map.
#[derive(Debug, Clone, Default)]
pub struct MapFile {
    /// The client asset it was made from (`Map\…`).
    pub asset: String,
    /// Grids by their (X, Y) in the file, cells by their (X, Y) in the grid.
    grids: HashMap<(u32, u32), HashMap<(u32, u32), Cell>>,
}

impl MapFile {
    pub fn load(path: &Path) -> Result<Self, DataError> {
        let data = std::fs::read(path).map_err(|source| DataError::Io { path: path.into(), source })?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self::parse(&name, &data)
    }

    pub fn parse(name: &str, data: &[u8]) -> Result<Self, DataError> {
        let mut reader = Reader { data, offset: 0, name };
        if reader.u32()? != MAGIC {
            return Err(DataError::format(name, "not a NexusForever map file"));
        }
        let version = reader.u32()?;
        if version != VERSION {
            return Err(DataError::format(name, format!("map version {version}, expected {VERSION}")));
        }
        let build = reader.u32()?;
        if build != BUILD {
            return Err(DataError::format(name, format!("made from client build {build}, expected {BUILD}")));
        }
        let asset = reader.string()?;
        let mut grids = HashMap::new();
        for _ in 0..reader.u32()? {
            let key = (reader.u32()?, reader.u32()?);
            let mut cells = HashMap::new();
            for _ in 0..reader.u32()? {
                let cell_key = (reader.u32()?, reader.u32()?);
                let flags = reader.u32()?;
                if flags & !(FLAG_ZONE | FLAG_HEIGHT | FLAG_ZONE_BOUND) != 0 {
                    return Err(DataError::format(name, format!("unsupported cell flags {flags:#x}")));
                }
                let mut cell = Cell::default();
                if flags & FLAG_ZONE != 0 {
                    cell.zone_ids = Some([reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?]);
                }
                if flags & FLAG_HEIGHT != 0 {
                    cell.heights = Some((0..17 * 17).map(|_| reader.u16().map(half_to_f32)).collect::<Result<_, _>>()?);
                }
                if flags & FLAG_ZONE_BOUND != 0 {
                    cell.bounds = Some(reader.bytes(64 * 64)?.to_vec());
                }
                cells.insert(cell_key, cell);
            }
            grids.insert(key, cells);
        }
        if reader.offset != data.len() {
            return Err(DataError::format(name, "data after the last grid"));
        }
        Ok(Self { asset, grids })
    }

    /// Number of grids with data.
    pub fn grid_count(&self) -> usize {
        self.grids.len()
    }

    /// The world position (X, Z) of the centre of every cell the map has data for.
    pub fn cell_centres(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.grids.iter().flat_map(|(&(grid_z, grid_x), cells)| {
            cells.keys().map(move |&(cell_x, cell_z)| {
                let centre = |grid: u32, cell: u32| {
                    ((grid as i32 - WORLD_GRID_ORIGIN) * GRID_SIZE + cell as i32 * (GRID_SIZE / GRID_CELL_COUNT)) as f32
                        + (GRID_SIZE / GRID_CELL_COUNT / 2) as f32
                };
                [centre(grid_x, cell_x), centre(grid_z, cell_z)]
            })
        })
    }

    fn cell(&self, x: f32, z: f32) -> Option<&Cell> {
        let grid = |v: f32| {
            let index = WORLD_GRID_ORIGIN + (v / GRID_SIZE as f32).floor() as i32;
            (0..=WORLD_GRID_COUNT).contains(&index).then_some(index as u32)
        };
        let (grid_x, grid_z) = (grid(x)?, grid(z)?);
        let cells = self.grids.get(&(grid_z, grid_x))?;
        let cell = |v: f32| {
            let index = (GRID_CELL_COUNT as f32 * (WORLD_GRID_ORIGIN as f32 + v / GRID_SIZE as f32)).floor() as i32;
            (0..=WORLD_GRID_COUNT * GRID_CELL_COUNT)
                .contains(&index)
                .then_some(index as u32 & (GRID_CELL_COUNT as u32 - 1))
        };
        cells.get(&(cell(x)?, cell(z)?))
    }

    /// The `WorldZone` at a position, if the map knows it.
    pub fn world_zone_id(&self, position: [f32; 3]) -> Option<u32> {
        self.cell(position[0], position[2])?.zone_id(position[0], position[2])
    }

    /// The terrain height under a position, if the map has a height map there.
    pub fn terrain_height(&self, position: [f32; 3]) -> Option<f32> {
        self.cell(position[0], position[2])?.height(position[0], position[2])
    }

    /// Whether a position is on a road (faster mounts).
    pub fn has_road_march(&self, position: [f32; 3]) -> bool {
        self.cell(position[0], position[2])
            .and_then(|cell| cell.bound_flags(position[0], position[2]))
            .is_some_and(|flags| flags & BOUND_ROAD_MARCH != 0)
    }
}

/// IEEE 754 half precision to single precision.
fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 if mantissa == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
    name: &'a str,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, length: usize) -> Result<&'a [u8], DataError> {
        let end = self.offset.checked_add(length).filter(|&end| end <= self.data.len());
        let end = end.ok_or_else(|| DataError::format(self.name, "truncated"))?;
        let bytes = &self.data[self.offset..end];
        self.offset = end;
        Ok(bytes)
    }

    fn u16(&mut self) -> Result<u16, DataError> {
        Ok(u16::from_le_bytes(self.bytes(2)?.try_into().unwrap_or_default()))
    }

    fn u32(&mut self) -> Result<u32, DataError> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap_or_default()))
    }

    /// .NET `BinaryReader.ReadString`.
    fn string(&mut self) -> Result<String, DataError> {
        let mut length = 0usize;
        for shift in (0..35).step_by(7) {
            let byte = self.bytes(1)?[0];
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                let text = self.bytes(length)?;
                return String::from_utf8(text.to_vec())
                    .map_err(|_| DataError::format(self.name, "asset name is not UTF-8"));
            }
        }
        Err(DataError::format(self.name, "bad string length"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half(value: f32) -> u16 {
        // exact for the small integers and halves used here
        if value == 0.0 {
            return 0;
        }
        let exponent = value.abs().log2().floor() as i32;
        let mantissa = ((value.abs() / 2f32.powi(exponent) - 1.0) * 1024.0).round() as u16;
        (if value < 0.0 { 0x8000 } else { 0 }) | (((exponent + 15) as u16) << 10) | mantissa
    }

    /// One grid around the world origin (file X = Z index 64, Y = X index 64), one cell (0, 0) with zones 7/8/9,
    /// heights rising by 1 per vertex along X, and a boundary marking zone 2 and a road at local (0, 0).
    fn map() -> Vec<u8> {
        let mut data = Vec::new();
        let u32s = |data: &mut Vec<u8>, values: &[u32]| values.iter().for_each(|v| data.extend(v.to_le_bytes()));
        u32s(&mut data, &[MAGIC, VERSION, BUILD]);
        data.push(9);
        data.extend(b"Map\\Test1");
        u32s(&mut data, &[1, 64, 64, 1, 0, 0, FLAG_ZONE | FLAG_HEIGHT | FLAG_ZONE_BOUND, 7, 8, 9, 0]);
        for _y in 0..17 {
            for x in 0..17 {
                data.extend(half(x as f32).to_le_bytes());
            }
        }
        let mut bounds = vec![0u8; 64 * 64];
        bounds[0] = BOUND_WORLD_ZONE_2 | BOUND_ROAD_MARCH;
        data.extend(bounds);
        data
    }

    #[test]
    fn zones_heights_and_roads() {
        let map = MapFile::parse("test.nfmap", &map()).unwrap();
        assert_eq!((map.asset.as_str(), map.grid_count()), ("Map\\Test1", 1));
        assert_eq!(map.world_zone_id([0.5, 0.0, 0.5]), Some(9), "zone 2 at the marked boundary");
        assert!(map.has_road_march([0.5, 0.0, 0.5]));
        assert_eq!(map.world_zone_id([3.0, 0.0, 0.5]), Some(7), "no boundary flag: zone 0");
        assert!(!map.has_road_march([3.0, 0.0, 0.5]));
        assert_eq!(map.terrain_height([0.0, 0.0, 0.0]), Some(0.0));
        assert_eq!(map.terrain_height([4.0, 0.0, 1.0]), Some(2.0), "one unit of height per 2 world units");
        assert_eq!(map.terrain_height([5.0, 0.0, 1.5]), Some(2.5));
        assert_eq!(map.world_zone_id([40.0, 0.0, 0.0]), None, "another cell");
        assert_eq!(map.world_zone_id([-1.0, 0.0, 0.0]), None, "another grid");
        assert_eq!(map.terrain_height([1.0e9, 0.0, 0.0]), None, "outside the world");
        assert_eq!(map.cell_centres().collect::<Vec<_>>(), [[16.0, 16.0]]);
    }

    #[test]
    fn bad_files() {
        let mut data = map();
        assert!(MapFile::parse("t", &data[..data.len() - 1]).is_err());
        data.push(0);
        assert!(MapFile::parse("t", &data).is_err(), "trailing data");
        let mut data = map();
        data[4] = 3;
        assert!(MapFile::parse("t", &data).unwrap_err().to_string().contains("map version 3"));
        assert!(MapFile::parse("t", b"NFMP").is_err());
    }

    #[test]
    fn half_floats() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x3555), 0.333_251_95);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
        assert_eq!(half_to_f32(0x7c00), f32::INFINITY);
    }
}
