//! The shapes spells hit (NexusForever's `Telegraph` and the maths of `MathsExtensions`): where a telegraph lies once
//! its offsets are applied, and whether a unit stands inside it.
//!
//! Positions are `[x, y, z]`, with `y` up; distances are measured on the ground (`x`, `z`). The maths follow
//! NexusForever's in `f32`, quirks included.

use crate::spell_data::TelegraphDamage;
use std::f32::consts::PI;

/// `DamageShape` values.
pub mod shape {
    pub const CIRCLE: u32 = 0;
    pub const SQUARE: u32 = 2;
    pub const CONE: u32 = 4;
    pub const PIE: u32 = 5;
    pub const RECTANGLE: u32 = 7;
    pub const LONG_CONE: u32 = 8;
}

/// Every unit's hit radius. NexusForever's `UnitEntity` reads it from the creature's model in its constructor, before
/// the creature is known, so it stays at its default for every unit.
pub const HIT_RADIUS: f32 = 1.0;

/// Side of the map cells NexusForever searches (`MapDefines.GridCellSize`).
pub const CELL_SIZE: f32 = 32.0;

/// A telegraph placed in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Telegraph {
    pub damage: TelegraphDamage,
    pub position: [f32; 3],
    /// `Rotation.X`.
    pub yaw: f32,
    /// Only a player's telegraphs give the edges of their cones a second chance.
    caster_is_player: bool,
}

/// `MathsExtensions.GetPointForTelegraph`.
fn point_for_telegraph(v: [f32; 3], angle: f32, distance: f32) -> [f32; 3] {
    [v[0] + angle.cos() * distance, v[1], v[2] - angle.sin() * distance]
}

/// `MathsExtensions.GetDistance`: on the ground.
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn distance_2d(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// `MathsExtensions.GetAngle`: left is positive, up neutral, right negative.
fn angle(a: [f32; 3], b: [f32; 3]) -> f32 {
    let mut angle = (a[2] - b[2]).atan2(b[0] - a[0]);
    angle -= PI / 2.0;
    if angle < -PI {
        angle += PI * 2.0;
    }
    angle
}

/// `MathsExtensions.NormaliseRotationRadians`, which tests the value it was given rather than the remainder for the
/// lower bound.
fn normalise(radians: f32) -> f32 {
    let mut r = radians % (2.0 * PI);
    if r > PI {
        r -= 2.0 * PI;
    } else if radians < -PI {
        r += 2.0 * PI;
    }
    r
}

/// `Telegraph.RotatePoint`.
fn rotate_point(point: [f32; 3], rotation: f32) -> [f32; 3] {
    let x = point[0] * rotation.cos() + point[2] * rotation.sin();
    let z = -point[0] * rotation.sin() + point[2] * rotation.cos();
    [-x, point[1], -z]
}

/// `Telegraph.IsPointInsidePolygon`: crossings on the ground.
fn point_inside_polygon(polygon: &[[f32; 3]], position: [f32; 3]) -> bool {
    let mut inside = false;
    for current in 0..polygon.len() {
        let (vc, vn) = (polygon[current], polygon[(current + 1) % polygon.len()]);
        if ((vc[2] > position[2] && vn[2] < position[2]) || (vc[2] < position[2] && vn[2] > position[2]))
            && position[0] < (vn[0] - vc[0]) * (position[2] - vc[2]) / (vn[2] - vc[2]) + vc[0]
        {
            inside = !inside;
        }
    }
    inside
}

/// `Telegraph.GetClosestPoint`.
fn closest_point(start: [f32; 2], end: [f32; 2], circle: [f32; 2]) -> [f32; 2] {
    let length = distance_2d(start, end);
    let dot =
        ((circle[0] - start[0]) * (end[0] - start[0]) + (circle[1] - start[1]) * (end[1] - start[1])) / length.powi(2);
    [start[0] + dot * (end[0] - start[0]), start[1] + dot * (end[1] - start[1])]
}

/// `Telegraph.IsPointIntersectingLine`, with its 0.1 tolerance.
fn point_on_line(start: [f32; 2], end: [f32; 2], point: [f32; 2]) -> bool {
    const BUFFER: f32 = 0.1;
    let (d1, d2) = (distance_2d(point, start), distance_2d(point, end));
    let length = distance_2d(start, end);
    d1 + d2 >= length - BUFFER && d1 + d2 <= length + BUFFER
}

/// `Telegraph.IsRadiusIntersectingLine`.
fn radius_intersects_line(start: [f32; 3], end: [f32; 3], circle: [f32; 3], radius: f32) -> bool {
    if distance(start, circle) < radius || distance(end, circle) < radius {
        return true;
    }
    let (start, end, circle) = ([start[0], start[2]], [end[0], end[2]], [circle[0], circle[2]]);
    let closest = closest_point(start, end, circle);
    if !point_on_line(start, end, closest) {
        return false;
    }
    distance_2d(closest, circle) <= radius
}

/// `Telegraph.IsHitInsidePolygon`.
fn hit_inside_polygon(polygon: &[[f32; 3]], position: [f32; 3], hit_radius: f32) -> bool {
    point_inside_polygon(polygon, position)
        || (0..polygon.len())
            .any(|i| radius_intersects_line(polygon[i], polygon[(i + 1) % polygon.len()], position, hit_radius))
}

impl Telegraph {
    /// A telegraph of a caster standing at `position`, facing `yaw`, with the row's offsets applied.
    pub fn new(damage: TelegraphDamage, position: [f32; 3], yaw: f32, caster_is_player: bool) -> Self {
        let mut telegraph = Self { damage, position, yaw, caster_is_player };
        telegraph.apply_position_offsets();
        telegraph.apply_rotation_offsets();
        telegraph
    }

    fn apply_position_offsets(&mut self) {
        let d = &self.damage;
        if d.z_position_offset == 0.0 && d.x_position_offset == 0.0 && d.y_position_offset == 0.0 {
            return;
        }
        let mut start = self.position;
        if d.z_position_offset != 0.0 {
            start = point_for_telegraph(self.position, self.yaw + PI / 2.0, d.z_position_offset);
        }
        start[1] += d.y_position_offset;
        self.position = point_for_telegraph(start, self.yaw + PI, d.x_position_offset);
    }

    fn apply_rotation_offsets(&mut self) {
        if self.damage.rotation_degrees == 0.0 {
            return;
        }
        let mut radians = self.yaw + self.damage.rotation_degrees.to_radians();
        if radians > PI {
            radians -= 2.0 * PI;
        } else if radians <= -PI {
            radians += 2.0 * PI;
        }
        self.yaw = radians;
    }

    /// `Telegraph.GridSearchSize`: how far around the telegraph's position NexusForever looks for units.
    pub fn search_size(&self) -> f32 {
        match self.damage.shape {
            shape::CIRCLE => self.damage.params[0],
            shape::CONE | shape::LONG_CONE | shape::SQUARE | shape::RECTANGLE => self.damage.params[1],
            _ => 0.0,
        }
    }

    /// The map cells NexusForever's `BaseMap.Search` visits for this telegraph: its samples step by a cell from the
    /// position less the search size to past the position plus the size.
    pub fn search_cells(&self) -> Vec<(i32, i32)> {
        let radius = self.search_size();
        let mut cells = Vec::new();
        let mut z = self.position[2] - radius;
        while z < self.position[2] + radius + CELL_SIZE {
            let mut x = self.position[0] - radius;
            while x < self.position[0] + radius + CELL_SIZE {
                cells.push(cell_of([x, 0.0, z]));
                x += CELL_SIZE;
            }
            z += CELL_SIZE;
        }
        cells
    }

    /// `Telegraph.InsideTelegraph`: whether a unit of this hit radius standing at `position` is hit. Shapes
    /// NexusForever does not handle (rings, crosses) hit nobody.
    pub fn contains(&self, position: [f32; 3], hit_radius: f32) -> bool {
        let hit_radius = hit_radius * 0.5;
        let caster_hit_radius = HIT_RADIUS * 0.5;
        let [p0, p1, p2] = self.damage.params;
        match self.damage.shape {
            shape::CIRCLE => {
                distance_2d([self.position[0], self.position[2]], [position[0], position[2]]) <= p0 + hit_radius
            }
            shape::CONE | shape::LONG_CONE => {
                // NexusForever widens the angle by half the start radius.
                self.hit_inside_angle(
                    position,
                    hit_radius,
                    p0 - caster_hit_radius,
                    p1 + caster_hit_radius,
                    p2 + p0 / 2.0,
                )
            }
            shape::SQUARE | shape::RECTANGLE => {
                let (width, height, length) = (p0, p1, p2);
                if position[1] >= self.position[1] + height || position[1] <= self.position[1] - height {
                    return false;
                }
                let mut bottom_right = [-width, 0.0, -length];
                let mut bottom_left = [width, 0.0, -length];
                let top_right = [-width, 0.0, length];
                let top_left = [width, 0.0, length];
                // A rectangle starts at its position.
                if self.damage.shape == shape::RECTANGLE {
                    bottom_right[2] = 0.0;
                    bottom_left[2] = 0.0;
                }
                let place = |p: [f32; 3]| {
                    let r = rotate_point(p, self.yaw);
                    [r[0] + self.position[0], r[1] + self.position[1], r[2] + self.position[2]]
                };
                let polygon = [place(bottom_left), place(top_left), place(top_right), place(bottom_right)];
                hit_inside_polygon(&polygon, position, hit_radius)
            }
            shape::PIE => {
                let (radius, angle) = (p1, p2);
                if distance(self.position, position) - hit_radius > radius {
                    return false;
                }
                !self.hit_inside_angle(position, hit_radius, 0.0, radius, angle)
            }
            _ => false,
        }
    }

    /// `Telegraph.IsHitInsideAngle`.
    fn hit_inside_angle(&self, target: [f32; 3], hit_radius: f32, start_radius: f32, radius: f32, angle: f32) -> bool {
        let distance = distance(self.position, target);
        if distance - hit_radius > radius || distance + hit_radius < start_radius {
            return false;
        }
        let angle_radians = normalise(self::angle(self.position, target) - self.yaw);
        let angle_degrees = normalise(angle_radians).to_degrees().abs();
        if angle_degrees <= angle / 2.0 && angle_degrees >= -angle / 2.0 {
            return true;
        }
        // Only a player's telegraph checks whether the unit's edge reaches the cone's side, so that players can
        // dodge creatures' attacks.
        if !self.caster_is_player || angle_degrees > angle || angle_degrees < -angle {
            return false;
        }
        let side = if angle_radians.to_degrees() < 0.0 { -angle / 2.0 } else { angle / 2.0 };
        let direction = side.to_radians() + self.yaw + PI / 2.0;
        let edge = if start_radius > 0.0 {
            point_for_telegraph(point_for_telegraph(self.position, direction, start_radius), direction, radius)
        } else {
            point_for_telegraph(self.position, direction, radius)
        };
        radius_intersects_line(self.position, edge, target, hit_radius)
    }
}

/// The map cell of a position (`MapGrid.GetCell`: grids and cells are aligned on multiples of the cell size).
pub fn cell_of(position: [f32; 3]) -> (i32, i32) {
    ((position[0] / CELL_SIZE).floor() as i32, (position[2] / CELL_SIZE).floor() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn telegraph(shape: u32, params: [f32; 3]) -> TelegraphDamage {
        TelegraphDamage { id: 1, shape, params, ..Default::default() }
    }

    /// A caster at the origin facing yaw 0 looks along -z (`GetPointForTelegraph(yaw + π/2)`).
    #[test]
    fn facing_and_offsets() {
        let mut damage = telegraph(shape::CIRCLE, [2.0, 0.0, 0.0]);
        damage.z_position_offset = 10.0;
        let t = Telegraph::new(damage, [0.0, 0.0, 0.0], 0.0, true);
        assert!(t.position[0].abs() < 1e-4 && (t.position[2] + 10.0).abs() < 1e-4, "{:?}", t.position);
        damage.z_position_offset = 0.0;
        damage.x_position_offset = 3.0;
        damage.y_position_offset = 1.5;
        let t = Telegraph::new(damage, [0.0, 0.0, 0.0], 0.0, true);
        assert!((t.position[0] + 3.0).abs() < 1e-4 && t.position[1] == 1.5, "{:?}", t.position);
        damage.rotation_degrees = 270.0;
        let t = Telegraph::new(damage, [0.0, 0.0, 0.0], 0.0, true);
        assert!((t.yaw + PI / 2.0).abs() < 1e-4, "{}", t.yaw);
    }

    #[test]
    fn circles_count_half_the_hit_radius() {
        let t = Telegraph::new(telegraph(shape::CIRCLE, [5.0, 0.0, 0.0]), [10.0, 0.0, 10.0], 0.0, true);
        assert!(t.contains([15.4, 30.0, 10.0], HIT_RADIUS));
        assert!(!t.contains([15.6, 0.0, 10.0], HIT_RADIUS));
        assert_eq!(t.search_size(), 5.0);
    }

    #[test]
    fn rectangles_start_at_the_caster_and_squares_around_it() {
        // Half width 2, height 5, length 10: the rectangle runs from the caster to 10 in front of it.
        let rectangle = Telegraph::new(telegraph(shape::RECTANGLE, [2.0, 5.0, 10.0]), [0.0; 3], 0.0, true);
        let square = Telegraph::new(telegraph(shape::SQUARE, [2.0, 5.0, 10.0]), [0.0; 3], 0.0, true);
        let front = [0.0, 0.0, -8.0];
        let behind = [0.0, 0.0, 8.0];
        assert!(rectangle.contains(front, HIT_RADIUS));
        assert!(!rectangle.contains(behind, HIT_RADIUS));
        assert!(square.contains(front, HIT_RADIUS) && square.contains(behind, HIT_RADIUS));
        assert!(!rectangle.contains([0.0, 6.0, -8.0], HIT_RADIUS), "too high");
        assert!(!rectangle.contains([2.6, 0.0, -5.0], HIT_RADIUS), "beside");
        assert!(rectangle.contains([2.4, 0.0, -5.0], HIT_RADIUS), "the unit's edge reaches the side");
    }

    #[test]
    fn cones_and_their_edges() {
        // Start 0, radius 10, 90 degrees.
        let cone = |player| Telegraph::new(telegraph(shape::CONE, [0.0, 10.0, 90.0]), [0.0; 3], 0.0, player);
        assert!(cone(false).contains([0.0, 0.0, -8.0], HIT_RADIUS));
        assert!(cone(false).contains([-4.0, 0.0, -6.0], HIT_RADIUS));
        assert!(!cone(false).contains([0.0, 0.0, 8.0], HIT_RADIUS), "behind");
        assert!(!cone(false).contains([0.0, 0.0, -11.5], HIT_RADIUS), "too far: 10, plus half the caster's hit radius");
        // Just outside the angle: only a player's cone catches the unit's edge.
        let edge = [-5.4, 0.0, -5.0];
        assert!(!cone(false).contains(edge, HIT_RADIUS));
        assert!(cone(true).contains(edge, HIT_RADIUS));
    }

    #[test]
    fn pies_hit_outside_their_angle() {
        let pie = Telegraph::new(telegraph(shape::PIE, [0.0, 10.0, 90.0]), [0.0; 3], 0.0, false);
        assert!(!pie.contains([0.0, 0.0, -5.0], HIT_RADIUS));
        assert!(pie.contains([0.0, 0.0, 5.0], HIT_RADIUS));
        assert!(!pie.contains([0.0, 0.0, 12.0], HIT_RADIUS));
        assert_eq!(pie.search_size(), 0.0);
        assert_eq!(pie.search_cells(), vec![(0, 0)]);
    }

    #[test]
    fn search_cells_step_by_a_cell() {
        let t = Telegraph::new(telegraph(shape::CIRCLE, [20.0, 0.0, 0.0]), [40.0, 0.0, -10.0], 0.0, true);
        // x samples 20, 52, 84 (< 92); z samples -30, 2, 34 (< 42).
        assert_eq!(t.search_cells(), vec![(0, -1), (1, -1), (2, -1), (0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)]);
    }

    #[test]
    fn normalising_tests_the_original_value() {
        assert!((normalise(3.0 * PI / 2.0) + PI / 2.0).abs() < 1e-5);
        // -3π/2 % 2π is -3π/2, below -π: brought back to π/2.
        assert!((normalise(-3.0 * PI / 2.0) - PI / 2.0).abs() < 1e-5);
        assert!((normalise(-PI / 2.0) + PI / 2.0).abs() < 1e-6);
    }
}
