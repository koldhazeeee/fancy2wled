//! Which picture zones each LED follows: the per-LED tables of straight runs and loops.
//!
//! Where the zones look was measured (`docs/PROTOCOL.md`): the first box's six windows across do not divide the picture
//! evenly, and a newer box has four windows along each edge with the corner zones on the sides.

use crate::frame::ZONES;
use crate::num;

/// Picture widths that [`Entry::d`] = 255 stands for.
pub const OUT_MAX: f32 = 2.0;
/// Smoothing beyond the TV never ramps faster than this (in `d` units, 0.15 picture widths).
pub const MIN_OUT_Q: i32 = 19;
/// Overshoot past the TV, in picture widths, before a LED counts as beyond it.
pub const DEAD_ZONE: f32 = 0.02;
/// Picture height over width.
pub const DEFAULT_ASPECT: f32 = 9.0 / 16.0;

/// One LED: it shows `zone[a] * (1 - f/255) + zone[b] * (f/255)`; `d` says how far it is beyond the TV (0 = level with
/// it, 255 = [`OUT_MAX`] picture widths).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// First zone.
    pub a: u8,
    /// Second zone.
    pub b: u8,
    /// Share of the second zone.
    pub f: u8,
    /// Distance beyond the TV.
    pub d: u8,
}

/// Where the box's zones look (setting `box.layout`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Geometry {
    /// The first box: six windows across.
    #[default]
    First,
    /// A newer box: four windows along each edge.
    Newer,
}

/// A side of the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    /// The top (a ceiling strip).
    #[default]
    Top,
    /// The right side.
    Right,
    /// The bottom.
    Bottom,
    /// The left side.
    Left,
}

impl Edge {
    /// The stored setting: 0 top, 1 right, 2 bottom, 3 left.
    #[must_use]
    pub const fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Top),
            1 => Some(Self::Right),
            2 => Some(Self::Bottom),
            3 => Some(Self::Left),
            _ => None,
        }
    }

    const fn horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    /// The border zones along this edge, in screen order (corners belong to two edges).
    const fn zones(self) -> &'static [u8] {
        match self {
            Self::Top => &[0, 1, 2, 3, 4, 5],
            Self::Right => &[5, 11, 17, 23],
            Self::Bottom => &[18, 19, 20, 21, 22, 23],
            Self::Left => &[0, 6, 12, 18],
        }
    }

    /// Where along its edge each of those zones looks: the middle of the window the box averages.
    const fn positions(self, geometry: Geometry) -> &'static [f32] {
        match (geometry, self.horizontal()) {
            (Geometry::First, true) => &[0.0797, 0.2359, 0.3922, 0.5797, 0.7359, 0.8922],
            (Geometry::Newer, true) => &[0.0083, 0.2346, 0.4065, 0.5938, 0.7664, 0.9917],
            (Geometry::First, false) => &[0.0287, 0.3356, 0.6134, 0.9736],
            (Geometry::Newer, false) => &[0.1111, 0.3574, 0.6352, 0.8889],
        }
    }
}

/// A LED at `t` along an edge blends the zones either side of it (before the first or after the last it holds that
/// one).
fn along(edge: Edge, t: f32, geometry: Geometry) -> Entry {
    let zones = edge.zones();
    let positions = edge.positions(geometry);
    let zone = |i: usize| zones.get(i).copied().unwrap_or(0);
    let at = |i: usize| positions.get(i).copied().unwrap_or(0.0);
    let last = positions.len().saturating_sub(1);
    if t <= at(0) {
        return Entry {
            a: zone(0),
            b: zone(1),
            f: 0,
            d: 0,
        };
    }
    if t >= at(last) {
        return Entry {
            a: zone(last),
            b: zone(last),
            f: 0,
            d: 0,
        };
    }
    let mut j = 0;
    while j + 2 < positions.len() && t >= at(j + 1) {
        j += 1;
    }
    let f = num::round_half_up((t - at(j)) / (at(j + 1) - at(j)) * 255.0).clamp(0, 255);
    Entry {
        a: zone(j),
        b: zone(j + 1),
        f: u8::try_from(f).unwrap_or(u8::MAX),
        d: 0,
    }
}

fn distance_byte(over: f32) -> u8 {
    let d = num::round_half_up(over.min(OUT_MAX) / OUT_MAX * 255.0).clamp(0, 255);
    u8::try_from(d).unwrap_or(u8::MAX)
}

/// The table entry for a LED at picture position (`u`, `v`): (0, 0) is the top left, (1, 1) the bottom right. Positions
/// outside the picture snap to its nearest edge. `edge` forces a side, for a straight run whose side is known.
#[must_use]
pub fn entry_at(u: f32, v: f32, aspect: f32, edge: Option<Edge>, geometry: Geometry) -> Entry {
    let (cu, cv) = (num::clamp01(u), num::clamp01(v));
    let edge = edge.unwrap_or_else(|| {
        if u > 0.0 && u < 1.0 && v > 0.0 && v < 1.0 {
            // inside the picture: the nearest edge, the first of equals in the order top, bottom, left, right
            let mut best = (v, Edge::Top);
            for (distance, side) in [(1.0 - v, Edge::Bottom), (u, Edge::Left), (1.0 - u, Edge::Right)] {
                if distance < best.0 {
                    best = (distance, side);
                }
            }
            best.1
        } else if cv <= 0.0 {
            Edge::Top
        } else if cv >= 1.0 {
            Edge::Bottom
        } else if cu <= 0.0 {
            Edge::Left
        } else {
            Edge::Right
        }
    });
    let mut entry = along(edge, if edge.horizontal() { cu } else { cv }, geometry);
    // how far past the end of the edge, in picture widths; the offset across it does not count
    let over = if edge.horizontal() {
        (-u).max(u - 1.0).max(0.0)
    } else {
        (-v).max(v - 1.0).max(0.0) * aspect
    };
    entry.d = distance_byte((over - DEAD_ZONE).max(0.0));
    entry
}

/// A straight run along one side. `led0_right`: LED 0 is at the right end of a top or bottom run, or at the bottom of a
/// side run. `span`: the LEDs level with the two ends of the TV; `None` means the run is as long as the TV.
pub fn linear(out: &mut [Entry], led0_right: bool, span: Option<(i32, i32)>, edge: Edge, geometry: Geometry) {
    let count = i32::try_from(out.len()).unwrap_or(i32::MAX);
    let (first, last) = span
        .filter(|&(first, _)| first >= 0)
        .unwrap_or((0, count.saturating_sub(1)));
    let width = num::int(last.saturating_sub(first).saturating_add(1).max(1));
    for (i, entry) in (0_i32..).zip(out.iter_mut()) {
        let mut t = (num::int(i.saturating_sub(first)) + 0.5) / width;
        if led0_right {
            t = 1.0 - t;
        }
        let (u, v) = match edge {
            Edge::Top => (t, 0.0),
            Edge::Bottom => (t, 1.0),
            Edge::Left => (0.0, t),
            Edge::Right => (1.0, t),
        };
        *entry = entry_at(u, v, DEFAULT_ASPECT, Some(edge), geometry);
    }
}

/// The LEDs running around the four edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loop {
    /// 0 top left, 1 top right, 2 bottom right, 3 bottom left.
    pub start_corner: i32,
    /// Whether the LEDs run counter-clockwise.
    pub counter_clockwise: bool,
    /// LEDs on the top, right, bottom and left; `None` shares them by the picture's aspect.
    pub sides: Option<[i32; 4]>,
    /// Moves the start along by this many LEDs.
    pub shift: i32,
    /// The picture's aspect as width and height.
    pub aspect: (i32, i32),
}

/// The four side lengths for a loop of `count` LEDs.
fn automatic_sides(count: i32, (width, height): (i32, i32)) -> [i32; 4] {
    let total = 2.0 * (num::int(width) + num::int(height));
    let top = num::round_half_up(num::int(count) * num::int(width) / total);
    let right = num::round_half_up(num::int(count) * num::int(height) / total);
    [top, right, top, count - 2 * top - right]
}

/// The `index`th LED clockwise from the top left corner.
fn perimeter(index: i32, sides: [i32; 4], geometry: Geometry) -> Entry {
    let mut index = index;
    let mut side = 0;
    for length in sides.iter().take(3) {
        if index < *length {
            break;
        }
        index -= length;
        side += 1;
    }
    let edge = Edge::from_index(side).unwrap_or_default();
    let length = sides.get(usize::try_from(side).unwrap_or(0)).copied().unwrap_or(1);
    let mut t = (num::int(index) + 0.5) / num::int(length);
    if matches!(edge, Edge::Bottom | Edge::Left) {
        t = 1.0 - t; // walked right to left, then bottom to top
    }
    along(edge, t, geometry)
}

/// Fills a loop table. `false` (and nothing written) when the sides do not add up to the LED count, a side is empty, or
/// the corner does not exist.
#[must_use]
pub fn looped(out: &mut [Entry], layout: Loop, geometry: Geometry) -> bool {
    let Ok(count) = i32::try_from(out.len()) else {
        return false;
    };
    let sides = match layout.sides {
        Some(sides) if sides.iter().fold(0_i32, |sum, &s| sum.saturating_add(s)) != count => return false,
        Some(sides) => sides,
        None => automatic_sides(count, layout.aspect),
    };
    if sides.iter().any(|&s| s <= 0) {
        return false;
    }
    let [top, right, bottom, _] = sides;
    let offsets = [0, top, top + right, top + right + bottom];
    let Some(&offset) = usize::try_from(layout.start_corner).ok().and_then(|c| offsets.get(c)) else {
        return false;
    };
    let offset = i64::from(offset) + i64::from(layout.shift);
    for (i, entry) in (0_i64..).zip(out.iter_mut()) {
        let index = if layout.counter_clockwise {
            offset - 1 - i
        } else {
            offset + i
        };
        let index = i32::try_from(index.rem_euclid(i64::from(count))).unwrap_or(0);
        *entry = perimeter(index, sides, geometry);
    }
    true
}

/// Steepens the blend between zones: 0 keeps it, 100 gives every LED to the zone it sits in. Entries of one zone are
/// left alone.
pub fn sharpen(table: &mut [Entry], percent: i32) {
    if percent <= 0 {
        return;
    }
    let share = if percent >= 100 { 1.0 } else { num::int(percent) / 100.0 };
    for entry in table.iter_mut().filter(|e| e.a != e.b) {
        let x = if percent >= 100 {
            if f32::from(entry.f) < 127.5 { 0.0 } else { 255.0 }
        } else {
            num::clamp_colour((f32::from(entry.f) - 127.5) * (1.0 / (1.0 - share)) + 127.5)
        };
        entry.f = num::level(x);
    }
}

/// How many LEDs follow each zone: an LED adds `1 - f/255` to zone `a` and `f/255` to zone `b`, so the numbers add up
/// to the LED count.
#[must_use]
pub fn zone_usage(table: &[Entry]) -> [f32; ZONES] {
    let mut usage = [0.0; ZONES];
    for entry in table {
        let w = f32::from(entry.f) / 255.0;
        if let Some(a) = usage.get_mut(usize::from(entry.a)) {
            *a += 1.0 - w;
        }
        if let Some(b) = usage.get_mut(usize::from(entry.b)) {
            *b += w;
        }
    }
    usage
}

/// The runs of consecutive LEDs that follow `zone` more than any other: written to `out` as (first LED, count), and
/// returns how many there are (at most `out.len()`).
pub fn zone_runs(table: &[Entry], zone: u8, out: &mut [(usize, usize)]) -> usize {
    let mut runs = 0_usize;
    let mut inside = false;
    for (i, entry) in table.iter().enumerate() {
        let mine = (if entry.f < 128 { entry.a } else { entry.b }) == zone;
        if mine && inside {
            if let Some(run) = runs.checked_sub(1).and_then(|r| out.get_mut(r)) {
                run.1 += 1;
            }
        } else if mine {
            let Some(run) = out.get_mut(runs) else { break };
            *run = (i, 1);
            runs += 1;
        }
        inside = mine;
    }
    runs
}

#[cfg(test)]
mod tests {
    use std::{vec, vec::Vec};

    use super::*;

    fn run(count: usize, led0_right: bool, edge: Edge) -> Vec<Entry> {
        let mut table = vec![Entry::default(); count];
        linear(&mut table, led0_right, None, edge, Geometry::First);
        table
    }

    #[test]
    fn each_side_uses_its_own_zones() {
        let ends = |table: &[Entry]| (table[0].a, table[table.len() - 1].b);
        assert_eq!(ends(&run(100, false, Edge::Top)), (0, 5));
        assert_eq!(ends(&run(100, false, Edge::Bottom)), (18, 23));
        assert_eq!(ends(&run(100, false, Edge::Left)), (0, 18));
        assert_eq!(ends(&run(100, false, Edge::Right)), (5, 23));
        let reversed = run(100, true, Edge::Bottom);
        assert_eq!((reversed[0].a, reversed[99].a), (23, 18));
        assert!(run(150, false, Edge::Top).iter().all(|e| e.d == 0));
    }

    #[test]
    fn impossible_loops_are_refused() {
        let mut table = [Entry::default(); 10];
        let layout = Loop {
            start_corner: 0,
            counter_clockwise: false,
            sides: None,
            shift: 0,
            aspect: (16, 9),
        };
        assert!(!looped(
            &mut table,
            Loop {
                sides: Some([1, 1, 1, 1]),
                ..layout
            },
            Geometry::First
        ));
        assert!(!looped(
            &mut table,
            Loop {
                start_corner: 7,
                ..layout
            },
            Geometry::First
        ));
    }

    #[test]
    fn zone_runs_cover_a_top_strip() {
        let table = run(210, false, Edge::Top);
        let mut total = 0;
        for zone in 0..24 {
            let mut runs = [(0, 0); 8];
            let n = zone_runs(&table, zone, &mut runs);
            assert!(zone <= 5 || n == 0, "a ceiling strip never follows a lower zone");
            total += runs[..n].iter().map(|r| r.1).sum::<usize>();
        }
        assert_eq!(total, 210);
        assert_eq!(zone_runs(&table, 0, &mut []), 0);
    }
}
