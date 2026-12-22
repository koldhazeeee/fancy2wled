//! Delay tracking: round trips to each target, and an estimate of how long a WLED takes to show a frame.

use crate::num;

/// Probes kept.
pub const SAMPLES: usize = 20;

/// The last round trips to one target, in milliseconds; a probe without an answer is kept as lost.
#[derive(Clone, Debug, Default)]
pub struct RttRing {
    samples: [Option<f32>; SAMPLES],
    next: usize,
    count: usize,
}

/// What the ring says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RttSummary {
    /// Probes in the ring.
    pub samples: usize,
    /// How many of them got no answer.
    pub lost: usize,
    /// Over the answered ones; `None` when none was.
    pub average_ms: Option<f32>,
    /// The fastest.
    pub min_ms: Option<f32>,
    /// The slowest.
    pub max_ms: Option<f32>,
}

impl RttRing {
    /// A probe's round trip; `None` when no answer came.
    pub fn add(&mut self, round_trip_ms: Option<f32>) {
        if let Some(slot) = self.samples.get_mut(self.next) {
            *slot = round_trip_ms.filter(|ms| *ms >= 0.0);
        }
        self.next = (self.next + 1) % SAMPLES;
        self.count = (self.count + 1).min(SAMPLES);
    }

    /// Sums up the ring.
    #[must_use]
    pub fn summary(&self) -> RttSummary {
        let used = self.samples.iter().take(self.count);
        let answered = used.clone().flatten().copied();
        let ok = answered.clone().count();
        RttSummary {
            samples: self.count,
            lost: self.count - ok,
            average_ms: (ok > 0).then(|| answered.clone().sum::<f32>() / num::count(ok)),
            min_ms: answered.clone().reduce(f32::min),
            max_ms: answered.reduce(f32::max),
        }
    }
}

/// How long a WLED takes to show a frame it has received: it clocks the LEDs out one after the other (about 30
/// microseconds each for `WS281x` strips) and a frame waits half a refresh for the next one. A model, not a measurement.
/// `fps` 0 = unknown: only the clocking out is counted.
#[must_use]
pub fn wled_show_ms(total_leds: usize, fps: f32) -> Option<f32> {
    if total_leds == 0 {
        return None;
    }
    let wait = if fps > 1.0 { 500.0 / fps } else { 0.0 };
    Some(num::count(total_leds) * 0.030 + wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_sums_up() {
        let mut ring = RttRing::default();
        assert_eq!(ring.summary(), RttSummary::default());
        for ms in [Some(4.0), Some(5.0), Some(6.0), None] {
            ring.add(ms);
        }
        let s = ring.summary();
        assert_eq!((s.samples, s.lost, s.min_ms, s.max_ms), (4, 1, Some(4.0), Some(6.0)));
        assert!(s.average_ms.is_some_and(|a| (a - 5.0).abs() < 1e-4));
        for _ in 0..SAMPLES {
            ring.add(Some(10.0));
        }
        assert_eq!((ring.summary().samples, ring.summary().min_ms), (SAMPLES, Some(10.0)));
    }

    #[test]
    fn show_time_model() {
        assert!(wled_show_ms(600, 35.0).is_some_and(|ms| (ms - (18.0 + 500.0 / 35.0)).abs() < 1e-3));
        assert!(wled_show_ms(210, 0.0).is_some_and(|ms| (ms - 6.3).abs() < 1e-3));
        assert_eq!(wled_show_ms(0, 30.0), None);
    }
}
