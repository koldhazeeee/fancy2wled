//! One colour for a whole light (a lamp or bulb). The zones are not equally big (each is the average over a window of
//! the picture), so each counts by its window's area: 1.25 for the bands of the top and bottom rows, 1 for the side
//! strips of the middle rows, 5 for the windows inside the middle rows.

use crate::frame::{Picture, Rgbf, ZONES};
use crate::num;

/// How the zones are combined.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The average by area.
    #[default]
    Average,
    /// By area times saturation squared: the strongest colour wins over a grey background.
    Dominant,
    /// By area times darkness squared: the overall tone counts more than a few bright highlights.
    Ambient,
    /// The zone with the highest luma.
    Lightest,
}

impl Mode {
    /// The stored setting, 0 to 3.
    #[must_use]
    pub const fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Average),
            1 => Some(Self::Dominant),
            2 => Some(Self::Ambient),
            3 => Some(Self::Lightest),
            _ => None,
        }
    }
}

/// The zones of a zone set, as a bit mask: 0 all, 1 the top row, 2 the right column, 3 the bottom row, 4 the left
/// column.
#[must_use]
pub const fn zone_mask(set: i32) -> u32 {
    match set {
        1 => 0x3F,
        2 => 1 << 5 | 1 << 11 | 1 << 17 | 1 << 23,
        3 => 0x3F << 18,
        4 => 1 | 1 << 6 | 1 << 12 | 1 << 18,
        _ => (1 << ZONES) - 1,
    }
}

/// The area of a zone's window.
#[must_use]
pub const fn zone_weight(zone: usize) -> f32 {
    let (row, column) = (zone / 6, zone % 6);
    if row == 0 || row == 3 {
        1.25
    } else if column == 0 || column == 5 {
        1.0
    } else {
        5.0
    }
}

fn chosen(zones: &Picture, mask: u32) -> impl Iterator<Item = (usize, Rgbf)> {
    zones
        .iter()
        .copied()
        .enumerate()
        .filter(move |&(z, _)| mask & (1 << z) != 0)
}

/// The colour the light shows.
#[must_use]
pub fn colour(zones: &Picture, mask: u32, mode: Mode) -> Rgbf {
    if mode == Mode::Lightest {
        let mut best = ([0.0; 3], -1.0);
        for (_, [r, g, b]) in chosen(zones, mask) {
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            if luma > best.1 {
                best = ([r, g, b], luma);
            }
        }
        return best.0;
    }
    let mut total = 0.0;
    let mut sum = [0.0_f32; 3];
    for (z, c) in chosen(zones, mask) {
        let max = c[0].max(c[1]).max(c[2]);
        let min = c[0].min(c[1]).min(c[2]);
        let weight = zone_weight(z)
            * match mode {
                Mode::Dominant => {
                    let chroma = (max - min) / 255.0;
                    chroma * chroma + 0.02
                }
                Mode::Ambient => {
                    let darkness = 1.05 - max / 255.0;
                    darkness * darkness
                }
                Mode::Average | Mode::Lightest => 1.0,
            };
        total += weight;
        for (s, v) in sum.iter_mut().zip(c) {
            *s += weight * v;
        }
    }
    if total > 0.0 { sum.map(|s| s / total) } else { [0.0; 3] }
}

/// The picture map of such a light: its `leds` shared among the zones of the mask by area.
#[must_use]
pub fn usage(mask: u32, leds: usize) -> [f32; ZONES] {
    let total: f32 = (0..ZONES).filter(|z| mask & (1 << z) != 0).map(zone_weight).sum();
    let mut out = [0.0; ZONES];
    if total <= 0.0 {
        return out;
    }
    for (z, share) in out.iter_mut().enumerate() {
        if mask & (1 << z) != 0 {
            *share = num::count(leds) * zone_weight(z) / total;
        }
    }
    out
}
