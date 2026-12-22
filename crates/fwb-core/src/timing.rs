//! Small pieces of the timing behaviour: limiting flashes, spotting scene cuts, fading and smoothing over time.

use crate::frame::{Picture, Zones};
use crate::num;

/// A cut needs at least this many zones ...
pub const CUT_ZONES: usize = 12;
/// ... that changed by more than this many levels.
pub const CUT_LEVELS: u8 = 60;

/// Whether half the picture jumped at once since the previous packet.
#[must_use]
pub fn is_scene_cut(previous: &Zones, now: &Zones) -> bool {
    let changed = previous
        .iter()
        .zip(now)
        .filter(|(p, n)| p.iter().zip(n.iter()).any(|(&a, &b)| a.abs_diff(b) > CUT_LEVELS))
        .count();
    changed >= CUT_ZONES
}

/// "Limit flashes": the fastest each zone's brightness may change, for the setting 1..=100 (the time from black to full
/// white in tens of ms).
#[must_use]
pub fn flash_rate(setting: i32) -> f32 {
    25_500.0 / num::int(setting.clamp(1, 100))
}

/// What was shown last, per zone.
#[derive(Clone, Default)]
pub struct FlashLimit {
    shown: Option<Picture>,
}

impl FlashLimit {
    /// Forgets the last picture: the next one is shown as it is.
    pub fn reset(&mut self) {
        self.shown = None;
    }

    /// Whether a picture has been shown.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.shown.is_some()
    }

    /// One output tick: each zone's brightness (its brightest channel) may change by at most `max_per_second * dt`,
    /// `dt` counted as at most 100 ms. Returns what to show and whether every zone shows its input.
    #[must_use]
    pub fn step(&mut self, input: &Picture, dt_ms: f32, max_per_second: f32) -> (Picture, bool) {
        let Some(shown) = self.shown.as_mut() else {
            self.shown = Some(*input);
            return (*input, true);
        };
        let step = max_per_second * dt_ms.clamp(0.0, 100.0) / 1000.0;
        let mut settled = true;
        for (previous, now) in shown.iter_mut().zip(input) {
            let brightest = |c: &[f32; 3]| c[0].max(c[1].max(c[2]));
            let (was, is) = (brightest(previous), brightest(now));
            if (is - was).abs() <= step {
                *previous = *now;
                continue;
            }
            settled = false;
            let level = if is > was { was + step } else { was - step };
            // the new colour at the limited brightness, or (to black) the old one dimmed
            *previous = if is > 0.0 {
                now.map(|c| c * (level / is))
            } else {
                previous.map(|c| c * (level / was))
            };
        }
        let out = *shown;
        if settled
            && out
                .as_flattened()
                .iter()
                .zip(input.as_flattened())
                .any(|(a, b)| (a - b).abs() > 0.5)
        {
            return (out, false);
        }
        (out, settled)
    }
}

/// Which way a fade goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fade {
    /// No fade.
    #[default]
    None,
    /// Toward full.
    In,
    /// Toward black.
    Out,
}

/// The brightness (0..=1) of a fade that began at `from`, `elapsed_ms` into `fade_ms`, along a smoothstep.
#[must_use]
pub fn fade_gain(direction: Fade, elapsed_ms: u32, fade_ms: i32, from: f32) -> f32 {
    let from = num::clamp01(from);
    let target = match direction {
        Fade::None => return 1.0,
        Fade::In => 1.0,
        Fade::Out => 0.0,
    };
    if fade_ms <= 0 {
        return target;
    }
    let x = num::clamp01(num::millis(i64::from(elapsed_ms)) / num::int(fade_ms));
    let s = x * x * (3.0 - 2.0 * x);
    match direction {
        Fade::In => from + (1.0 - from) * s,
        _ => from * (1.0 - s),
    }
}

/// Smoothing over time, independent of the tick rate: the share of the distance left after `dt_ms`, when `smoothing`
/// (0..=0.95) is left after one reference tick of `reference_ms`.
#[must_use]
pub fn smooth_decay(smoothing: f32, dt_ms: f32, reference_ms: f32) -> f32 {
    let s = smoothing.clamp(0.0, 0.95);
    if dt_ms <= 0.0 {
        return 1.0;
    }
    if s <= 0.0 || reference_ms <= 0.0 {
        return 0.0;
    }
    libm::powf(s, dt_ms / reference_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decay_is_the_same_however_time_is_sliced() {
        assert!((smooth_decay(0.5, 33.333, 33.333) - 0.5).abs() < 1e-5);
        assert!((smooth_decay(0.5, 66.666, 33.333) - 0.25).abs() < 1e-5);
        assert!((smooth_decay(0.99, 33.333, 33.333) - 0.95).abs() < 1e-5);
        assert!(num::exactly(smooth_decay(0.5, 0.0, 33.0), 1.0));
        assert!(num::exactly(smooth_decay(0.0, 5.0, 33.0), 0.0));
    }

    #[test]
    fn fades() {
        assert!(num::exactly(fade_gain(Fade::None, 123, 500, 0.3), 1.0));
        assert!(num::exactly(fade_gain(Fade::In, 0, 500, 0.0), 0.0));
        assert!(num::exactly(fade_gain(Fade::In, 500, 500, 0.0), 1.0));
        assert!((fade_gain(Fade::In, 250, 500, 0.0) - 0.5).abs() < 1e-6);
        assert!((fade_gain(Fade::Out, 250, 500, 0.8) - 0.4).abs() < 1e-6);
        assert!(num::exactly(fade_gain(Fade::Out, 0, 0, 1.0), 0.0));
    }
}
