//! The shared look, applied to the box's 24 zones once per frame: brightness, gamma, saturation, colour temperature,
//! vibrance, the box's level offset and Reaction boost.

use crate::frame::{Picture, Rgbf};
use crate::num;

/// Brightness (0..=2), gamma (0.3..=4) and saturation (0..=3, around the luma), clamped to colour levels.
#[must_use]
pub fn adjust(raw: &Picture, brightness: f32, gamma: f32, saturation: f32) -> Picture {
    if num::exactly(saturation, 1.0) && num::exactly(gamma, 1.0) {
        // the usual case: only brightness
        return raw.map(|zone| zone.map(|v| num::clamp_colour(v * brightness)));
    }
    let scale = brightness * 255.0;
    raw.map(|zone| {
        let mut c = zone.map(|v| v * (1.0 / 255.0));
        if !num::exactly(saturation, 1.0) {
            let luma = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            c = c.map(|v| num::clamp01(luma + (v - luma) * saturation));
        }
        if !num::exactly(gamma, 1.0) {
            c = c.map(|v| libm::powf(v, gamma));
        }
        c.map(|v| num::clamp_colour(v * scale))
    })
}

/// Tanner Helland's fit of the colour of a black body.
fn black_body(kelvin: f32) -> Rgbf {
    let t = kelvin / 100.0;
    let (red, green) = if t <= 66.0 {
        (255.0, 99.470_8 * libm::logf(t) - 161.119_57)
    } else {
        (
            329.698_73 * libm::powf(t - 60.0, -0.133_204_76),
            288.122_17 * libm::powf(t - 60.0, -0.075_514_85),
        )
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_73 * libm::logf(t - 10.0) - 305.044_8
    };
    [red, green, blue].map(num::clamp_colour)
}

/// The channel gains of "colour temperature" (-100 warm to +50 cool, 0 neutral): the white point of
/// 6500 K * 2^(t / 100) relative to 6500 K, scaled so no channel is raised.
#[must_use]
pub fn temperature_gains(temperature: i32) -> Rgbf {
    let t = temperature.clamp(-100, 50);
    if t == 0 {
        return [1.0; 3];
    }
    let target = black_body(6500.0 * libm::powf(2.0, num::int(t) / 100.0));
    let reference = black_body(6500.0);
    let ratio = [
        target[0] / reference[0],
        target[1] / reference[1],
        target[2] / reference[2],
    ];
    let top = ratio[0].max(ratio[1]).max(ratio[2]);
    ratio.map(|g| g / top)
}

/// Vibrance (-1..=1: dull colours change most, the brightness stays) and then the white point.
pub fn tone(zones: &mut Picture, gains: Rgbf, vibrance: f32) {
    for zone in zones {
        if !num::exactly(vibrance, 0.0) {
            let max = zone[0].max(zone[1]).max(zone[2]);
            let min = zone[0].min(zone[1]).min(zone[2]);
            let strength = 1.0 + vibrance * (1.0 - (max - min) / 255.0);
            let middle = f32::midpoint(max, min);
            *zone = zone.map(|c| middle + (c - middle) * strength);
        }
        for (c, gain) in zone.iter_mut().zip(gains) {
            *c = num::clamp_colour(*c * gain);
        }
    }
}

/// "Box levels": what to do about the box lowering every value (setting `look.levels`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Levels {
    /// As the box sends them.
    #[default]
    Sent,
    /// Give the box's offset back.
    Restore,
    /// And stretch limited-range video (16 to 235) to the full range.
    Video,
}

impl Levels {
    /// The stored setting, 0 to 2.
    #[must_use]
    pub const fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Sent),
            1 => Some(Self::Restore),
            2 => Some(Self::Video),
            _ => None,
        }
    }
}

/// What the first box takes off every value, measured: 26 at Speed of Diffusion 100 %, 28 at 40 %.
#[must_use]
pub fn box_level_offset(box_speed: i32) -> f32 {
    let speed = box_speed.clamp(10, 100);
    if speed >= 40 {
        26.0 + 2.0 * num::int(100 - speed) / 60.0
    } else {
        28.0
    }
}

/// Gives every lit value its offset back (0 stays 0).
pub fn apply_levels(zones: &mut Picture, levels: Levels, box_speed: i32) {
    if levels == Levels::Sent {
        return;
    }
    let offset = box_level_offset(box_speed);
    for zone in zones {
        for c in zone {
            let mut v = *c;
            if v > 0.0 {
                v += offset;
                if levels == Levels::Video {
                    v = (v - 16.0) * (255.0 / 219.0);
                }
            }
            *c = num::clamp_colour(v);
        }
    }
}

/// How much of the change since the previous packet Reaction boost adds: `boost` of what undoes the box's smoothing at
/// `box_speed` percent over `steps` of its smoothing steps.
#[must_use]
pub fn lead_factor(boost: f32, box_speed: i32, steps: u32) -> f32 {
    let mut k = 0.0;
    // nothing to undo at 100 %, or when the packets did not follow each other
    if box_speed < 100 && steps > 0 {
        let q = 1.0 - num::int(box_speed.max(10)) / 100.0;
        let mut left = 1.0;
        for _ in 0..steps.min(8) {
            left *= q;
        }
        k = left / (1.0 - left);
    }
    num::clamp01(boost) * k
}

/// The boosted value of one channel.
#[must_use]
pub fn lead_apply(value: f32, previous: f32, factor: f32) -> f32 {
    num::clamp_colour(value + factor * (value - previous))
}

/// [`lead_apply`] that ignores a change of at most one level: the box rounds, so that is mostly rounding, and boosting
/// it made dark scenes shimmer.
#[must_use]
pub fn lead_apply_quiet(value: f32, previous: f32, factor: f32) -> f32 {
    let change = value - previous;
    let previous = if change.abs() <= 1.0 { value } else { previous };
    lead_apply(value, previous, factor)
}

/// How many smoothing steps the box made between packets that arrived `gap_ms` apart (one about every 73 ms). 0 after a
/// pause of more than 600 ms: do not extrapolate across it.
#[must_use]
pub fn box_steps_for_gap(gap_ms: u32) -> u32 {
    let Ok(gap) = u16::try_from(gap_ms) else { return 0 };
    if gap > 600 {
        return 0;
    }
    let steps = num::floor_to_index(f32::from(gap) / 73.0 + 0.35);
    u32::try_from(steps).unwrap_or(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn flat(c: Rgbf) -> Picture {
        [c; 24]
    }

    #[test]
    fn adjust_scales_and_clamps() {
        assert_eq!(
            adjust(&flat([100.0, 200.0, 0.0]), 1.5, 1.0, 1.0)[0],
            [150.0, 255.0, 0.0]
        );
        let grey = adjust(&flat([200.0, 100.0, 50.0]), 1.0, 1.0, 0.0)[0];
        assert!((grey[0] - grey[1]).abs() < 0.01 && (grey[1] - grey[2]).abs() < 0.01);
        let dark = adjust(&flat([128.0; 3]), 1.0, 2.0, 1.0)[0];
        assert!((dark[0] - 64.25).abs() < 0.1);
    }

    #[test]
    fn gaps_count_the_boxs_steps() {
        assert_eq!(
            [0, 73, 120, 146, 203, 300, 600, 601, 70_000].map(box_steps_for_gap),
            [1, 1, 1, 2, 3, 4, 8, 0, 0]
        );
    }

    #[test]
    fn boost_rebuilds_the_target() {
        // the box at 40 %: y = 0.6 * previous + 0.4 * target
        let (previous, target) = (40.0, 200.0);
        let value = 0.6 * previous + 0.4 * target;
        assert!((lead_apply(value, previous, lead_factor(1.0, 40, 1)) - target).abs() < 1e-3);
        assert!(num::exactly(
            lead_apply(value, previous, lead_factor(1.0, 100, 1)),
            value
        ));
        assert!(num::exactly(lead_factor(1.0, 40, 0), 0.0));
    }
}
