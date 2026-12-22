//! "Predict between packets": Wi-Fi delivers the box's frames in batches, so instead of holding the newest the output
//! carries on toward where the box's smoothing is heading. From two packets the box's target is
//! `T = y + K (y - previous y)`, and after j frame intervals its output is `T + (y - T) q^j`, `q = 1 - speed`. Reaction
//! boost is applied to that, and a picture that keeps moving the same way is carried on, damped. Independent
//! implementation: `tools/reference/predict.py`.

use crate::frame::{Picture, Zones};
use crate::look;
use crate::num;

/// Frame intervals after which it stops and waits for the next packet.
pub const MAX_STEPS: f32 = 4.0;
/// Share of a steady change that is carried on per frame.
pub const TREND_DAMP: f32 = 0.5;
/// A change below this many levels is not a trend.
pub const TREND_DEAD: f32 = 2.0;
/// A change above this many levels is a cut or a flash, not a trend.
pub const TREND_JUMP: f32 = 24.0;
const DEFAULT_FRAME_MS: f32 = 73.0;
const FRAME_RANGE_MS: (f32, f32) = (15.0, 150.0);
const WINDOW_MS: u32 = 1000;
const WINDOW_MIN: u32 = 6;

const BLACK: Picture = [[0.0; 3]; 24];

/// The newest packet and the targets it implies.
#[derive(Clone)]
pub struct Predict {
    valid: bool,
    newest: Picture,
    targets: [Picture; 3],
    held: usize,
    last_ms: u32,
    q: f32,
    frame_ms: f32,
    frame_known: bool,
    window_start_ms: u32,
    window_count: u32,
}

impl Default for Predict {
    fn default() -> Self {
        Self {
            valid: false,
            newest: BLACK,
            targets: [BLACK; 3],
            held: 0,
            last_ms: 0,
            q: 0.0,
            frame_ms: DEFAULT_FRAME_MS,
            frame_known: false,
            window_start_ms: 0,
            window_count: 0,
        }
    }
}

fn floats(zones: &Zones) -> Picture {
    zones.map(|z| z.map(f32::from))
}

impl Predict {
    /// Starts over.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The box's frame interval as measured from the packets.
    #[must_use]
    pub const fn frame_ms(&self) -> f32 {
        self.frame_ms
    }

    /// The box's frame interval: packets per window, whatever the batching.
    fn measure(&mut self, now_ms: u32) {
        self.window_count += 1;
        let elapsed = now_ms.wrapping_sub(self.window_start_ms);
        if elapsed >= WINDOW_MS && self.window_count >= WINDOW_MIN {
            let interval = (num::millis(i64::from(elapsed)) / num::millis(i64::from(self.window_count - 1)))
                .clamp(FRAME_RANGE_MS.0, FRAME_RANGE_MS.1);
            self.frame_ms = if self.frame_known {
                0.7 * self.frame_ms + 0.3 * interval
            } else {
                interval
            };
            self.frame_known = true;
            self.window_start_ms = now_ms;
            self.window_count = 1;
        }
    }

    /// A packet. `steps` is [`look::box_steps_for_gap`] since the one before (0: the first, or after a pause),
    /// `box_speed` the "Box speed" setting.
    pub fn push(&mut self, now_ms: u32, zones: &Zones, box_speed: i32, steps: u32) {
        self.q = if box_speed >= 100 {
            0.0
        } else {
            1.0 - num::int(box_speed.max(10)) / 100.0
        };
        let y = floats(zones);
        if !self.valid || steps == 0 {
            self.valid = true;
            self.newest = y;
            self.targets = [y, BLACK, BLACK];
            self.held = 1;
            self.last_ms = now_ms;
            self.window_start_ms = now_ms;
            self.window_count = 1;
            return;
        }
        self.measure(now_ms);
        let k = look::lead_factor(1.0, box_speed, steps);
        if steps != 1 {
            self.held = 0; // frames were lost in between: the changes are not one frame apart
        }
        if self.held == 3 {
            self.targets.rotate_left(1);
            self.held = 2;
        }
        if let Some(target) = self.targets.get_mut(self.held) {
            for ((out, &new), old) in target
                .as_flattened_mut()
                .iter_mut()
                .zip(y.as_flattened())
                .zip(self.newest.as_flattened())
            {
                let change = new - old;
                *out = num::clamp_colour(new + k * if change.abs() <= 1.0 { 0.0 } else { change });
            }
        }
        self.newest = y;
        self.held += 1;
        self.last_ms = now_ms;
    }

    /// The picture to show at `now_ms` with Reaction boost `boost` (0..=1). The flag is true when it no longer changes
    /// until the next packet. No packet yet: black and true.
    #[must_use]
    pub fn at(&self, now_ms: u32, boost: f32) -> (Picture, bool) {
        let mut out = BLACK;
        if !self.valid {
            return (out, true);
        }
        let boost = num::clamp01(boost);
        let since = now_ms.wrapping_sub(self.last_ms).cast_signed();
        let frames = (num::int(since) / self.frame_ms).clamp(0.0, MAX_STEPS);
        // what is left of (y - T) after that many frames, with the boost
        let keep = libm::powf(self.q, frames) * (1.0 - boost);
        let [older, middle, newer] = &self.targets;
        let target = self.targets.get(self.held.saturating_sub(1)).unwrap_or(older);
        let easing = self.q > 0.0 && boost < 1.0;
        let mut moving = false;
        for (i, shown) in out.as_flattened_mut().iter_mut().enumerate() {
            let at = |p: &Picture| p.as_flattened().get(i).copied().unwrap_or_default();
            let (y, t) = (at(&self.newest), at(target));
            let mut trend = 0.0;
            if self.held == 3 {
                let (d1, d2) = (at(middle) - at(older), at(newer) - at(middle));
                let (a1, a2) = (d1.abs(), d2.abs());
                let steady = a1 >= TREND_DEAD && a2 >= TREND_DEAD && (d1 > 0.0) == (d2 > 0.0);
                if steady && a1 <= TREND_JUMP && a2 <= TREND_JUMP {
                    trend = f32::midpoint(d1, d2);
                }
            }
            if !num::exactly(trend, 0.0) || (easing && !num::exactly(y, t)) {
                moving = true;
            }
            *shown = num::clamp_colour(t + (y - t) * keep + TREND_DAMP * trend * frames);
        }
        (out, frames >= MAX_STEPS || !moving)
    }
}
