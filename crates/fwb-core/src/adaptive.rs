//! Adaptive smoothing: the One Euro filter (Casiez, Roussel and Vogel, CHI 2012) on the zone colours. A still or slowly
//! drifting picture is smoothed hard, a fast change passes almost at once. The speed is estimated per zone, so a zone's
//! channels share one cutoff and its hue does not shift while it changes.

use core::f32::consts::TAU;

use crate::frame::Picture;

/// Cutoff of the speed estimate, in Hz.
pub const SPEED_CUTOFF_HZ: f32 = 1.0;
/// A longer gap between steps counts as this (the output stops ticking while the picture is still).
pub const MAX_STEP_MS: f32 = 100.0;

const BLACK: Picture = [[0.0; 3]; 24];

/// The filtered picture and what the filter remembers.
#[derive(Clone)]
pub struct OneEuro {
    valid: bool,
    filtered: Picture,
    previous: Picture,
    speed: [f32; 24],
}

impl Default for OneEuro {
    fn default() -> Self {
        Self {
            valid: false,
            filtered: BLACK,
            previous: BLACK,
            speed: [0.0; 24],
        }
    }
}

/// For calm 1..=100: the cutoff at rest (3.8 to 0.04 Hz) and how strongly speed raises it.
#[must_use]
pub fn parameters(calm: i32) -> (f32, f32) {
    let c = crate::num::int(calm.clamp(1, 100)) / 100.0;
    (4.0 * libm::powf(0.01, c), 0.02 * libm::powf(0.1, c))
}

fn alpha(cutoff_hz: f32, dt_s: f32) -> f32 {
    let tau = 1.0 / (TAU * cutoff_hz);
    1.0 / (1.0 + tau / dt_s)
}

impl OneEuro {
    /// Whether the filter holds a picture.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.valid
    }

    /// Forgets the picture: the next step starts at its input.
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    /// Starts at this picture.
    pub fn reset(&mut self, zones: &Picture) {
        self.filtered = *zones;
        self.previous = *zones;
        self.speed = [0.0; 24];
        self.valid = true;
    }

    fn settled(&self, zones: &Picture) -> bool {
        self.filtered
            .as_flattened()
            .iter()
            .zip(zones.as_flattened())
            .all(|(x, z)| (x - z).abs() <= 0.5)
    }

    /// One output tick: the filtered picture, and whether it is within half a level of the input everywhere.
    #[must_use]
    pub fn step(&mut self, zones: &Picture, dt_ms: f32, calm: i32) -> (Picture, bool) {
        if !self.valid || dt_ms.is_nan() || dt_ms <= 0.0 {
            if !self.valid {
                self.reset(zones);
            }
            return (self.filtered, self.settled(zones));
        }
        let dt = dt_ms.min(MAX_STEP_MS) / 1000.0;
        let (min_cutoff, beta) = parameters(calm);
        let speed_alpha = alpha(SPEED_CUTOFF_HZ, dt);
        let zipped = self
            .filtered
            .iter_mut()
            .zip(self.previous.iter_mut())
            .zip(&mut self.speed)
            .zip(zones);
        for (((filtered, previous), speed), zone) in zipped {
            let moved = zone
                .iter()
                .zip(previous.iter())
                .map(|(n, p)| (n - p).abs())
                .fold(0.0, f32::max);
            *speed += speed_alpha * (moved / dt - *speed);
            let a = alpha(min_cutoff + beta * *speed, dt);
            for (x, &input) in filtered.iter_mut().zip(zone) {
                *x += a * (input - *x);
            }
            *previous = *zone;
        }
        (self.filtered, self.settled(zones))
    }
}
