//! Motion smoothing: the box sends a new picture about every 100 ms and they arrive unevenly; instead of jumping to
//! each, the output slides from one to the next, shown about one picture interval late. Pictures are placed on a slowly
//! adjusting clock, and pictures within 25 ms of the previous one replace it (a burst is one picture).

use crate::frame::Picture;
use crate::num;

/// Pictures kept to slide between.
pub const KNOTS: usize = 4;

#[derive(Clone, Copy)]
struct Knot {
    ms: u32,
    zones: Picture,
}

const EMPTY: Knot = Knot {
    ms: 0,
    zones: [[0.0; 3]; 24],
};

/// The latest pictures and their places on the clock. Times are milliseconds since start and may wrap.
#[derive(Clone)]
pub struct Motion {
    knots: [Knot; KNOTS],
    len: usize,
    last_arrival_ms: u32,
    period_ms: f32,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            knots: [EMPTY; KNOTS],
            len: 0,
            last_arrival_ms: 0,
            period_ms: 100.0,
        }
    }
}

/// Signed distance from `from` to `to` on the wrapping clock.
fn since(to: u32, from: u32) -> i32 {
    to.wrapping_sub(from).cast_signed()
}

impl Motion {
    /// Forgets the pictures.
    pub fn reset(&mut self) {
        self.len = 0;
        self.last_arrival_ms = 0;
        self.period_ms = 100.0;
    }

    /// The clock's estimate of the time between pictures.
    #[must_use]
    pub const fn period_ms(&self) -> f32 {
        self.period_ms
    }

    /// Pictures currently held.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether no picture has arrived yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn held(&self) -> &[Knot] {
        self.knots.get(..self.len).unwrap_or_default()
    }

    /// A picture that arrived at `now_ms`.
    pub fn push(&mut self, now_ms: u32, zones: &Picture) {
        let quiet = now_ms.wrapping_sub(self.last_arrival_ms);
        if self.len > 0 && quiet < 25 {
            if let Some(newest) = self.knots.get_mut(self.len - 1) {
                newest.zones = *zones;
            }
            self.last_arrival_ms = now_ms;
            return;
        }
        let previous = self.held().last().map(|k| k.ms);
        let place = match previous {
            Some(previous) if quiet <= 1500 => {
                let gap = num::millis(i64::from(quiet));
                if gap > 40.0 && gap < 160.0 {
                    // a slow estimate of the real period, ignoring drops and bursts
                    self.period_ms = 0.95 * self.period_ms + 0.05 * gap;
                }
                let arrived = num::millis(i64::from(since(now_ms, previous)));
                // one period after the previous picture, pulled gently toward the real arrival
                let step = (self.period_ms + 0.15 * (arrived - self.period_ms)).max(1.0);
                let place = previous.wrapping_add(num::to_millis(libm::floorf(step + 0.5)));
                // never earlier than it arrived: after a lost packet it would otherwise be placed in the past
                if since(place, now_ms) < 0 { now_ms } else { place }
            }
            _ => {
                // the first picture, or the box was silent: start over
                self.len = 0;
                self.period_ms = 100.0;
                now_ms
            }
        };
        if self.len == KNOTS {
            self.knots.rotate_left(1);
            self.len -= 1;
        }
        if let Some(slot) = self.knots.get_mut(self.len) {
            *slot = Knot {
                ms: place,
                zones: *zones,
            };
            self.len += 1;
        }
        self.last_arrival_ms = now_ms;
    }

    /// Whether the pictures from knot `from` on are all the same: then nothing changes until a different one arrives.
    fn still_from(&self, from: usize) -> bool {
        self.held().get(from..).is_none_or(|k| {
            k.windows(2)
                .all(|pair| matches!(pair, [a, b] if num::same_picture(&a.zones, &b.zones)))
        })
    }

    /// The picture to show at `time_ms`, holding the oldest before it and the newest after. The flag is true when
    /// nothing will change until another picture arrives.
    #[must_use]
    pub fn at(&self, time_ms: u32) -> (Picture, bool) {
        let (Some(first), Some(last)) = (self.held().first(), self.held().last()) else {
            return (EMPTY.zones, true);
        };
        if since(time_ms, last.ms) >= 0 {
            return (last.zones, true);
        }
        if since(time_ms, first.ms) <= 0 {
            return (first.zones, self.still_from(0));
        }
        for (i, pair) in self.held().windows(2).enumerate() {
            let [a, b] = pair else { continue };
            let into = since(time_ms, a.ms);
            let span = since(b.ms, a.ms);
            if into >= 0 && into < span {
                if self.still_from(i) {
                    return (a.zones, true);
                }
                let f = num::int(into) / num::int(span);
                let mix = core::array::from_fn(|z| {
                    core::array::from_fn(|c| {
                        let from = a.zones.get(z).and_then(|x| x.get(c)).copied().unwrap_or_default();
                        let to = b.zones.get(z).and_then(|x| x.get(c)).copied().unwrap_or_default();
                        from + (to - from) * f
                    })
                });
                return (mix, false);
            }
        }
        (last.zones, true)
    }

    /// How far behind the newest picture to show: `percent` of one picture interval.
    #[must_use]
    pub fn delay_ms(&self, percent: i32) -> f32 {
        self.period_ms.clamp(50.0, 160.0) * num::int(percent.clamp(0, 100)) / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn flat(v: f32) -> Picture {
        [[v; 3]; 24]
    }

    #[test]
    fn slides_between_pictures() {
        let mut m = Motion::default();
        assert_eq!(m.at(123), (flat(0.0), true));
        m.push(1000, &flat(0.0));
        m.push(1100, &flat(100.0));
        assert_eq!(m.at(1050), (flat(50.0), false));
        assert_eq!(m.at(1100), (flat(100.0), true));
        // within 25 ms: a burst, the picture is replaced
        m.push(1110, &flat(0.0));
        assert_eq!(m.len(), 2);
        // after a long silence the clock starts over
        m.push(4000, &flat(5.0));
        assert_eq!((m.len(), m.at(4000)), (1, (flat(5.0), true)));
    }

    #[test]
    fn a_wrapping_clock_is_no_problem() {
        let mut m = Motion::default();
        m.push(u32::MAX - 49, &flat(0.0));
        m.push(50, &flat(100.0));
        assert_eq!(m.at(0), (flat(50.0), false));
        assert_eq!(m.at(100), (flat(100.0), true));
    }
}
