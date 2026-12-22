//! TV-off detection. The box sends no signal when the TV is switched off: it keeps streaming with every zone exactly
//! black. So "TV off" is inferred from the picture having been completely black for a while.

use crate::frame::Zones;

/// Every channel of every zone is 0.
#[must_use]
pub fn is_black(zones: &Zones) -> bool {
    zones.as_flattened().iter().all(|&c| c == 0)
}

/// How long the picture has been black. Times are milliseconds since start and may wrap.
#[derive(Clone, Copy, Debug, Default)]
pub struct BlackTracker {
    since: Option<u32>,
}

impl BlackTracker {
    /// Call for every frame read.
    pub fn frame(&mut self, zones: &Zones, now_ms: u32) {
        if is_black(zones) {
            self.since.get_or_insert(now_ms);
        } else {
            self.since = None; // any colour at all: the TV is on
        }
    }

    /// The box went silent: nothing is known any more.
    pub fn reset(&mut self) {
        self.since = None;
    }

    /// How long it has been black (0 = not black).
    #[must_use]
    pub fn black_for_ms(&self, now_ms: u32) -> u32 {
        self.since.map_or(0, |since| now_ms.wrapping_sub(since))
    }

    /// Black for at least `delay_ms`.
    #[must_use]
    pub fn is_off(&self, now_ms: u32, delay_ms: u32) -> bool {
        self.since.is_some() && self.black_for_ms(now_ms) >= delay_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_long_enough_is_off() {
        let black: Zones = [[0; 3]; 24];
        let mut one = black;
        one[5][2] = 1;
        let mut t = BlackTracker::default();
        assert!(!t.is_off(5000, 0));
        t.frame(&black, 1000);
        assert!(!t.is_off(15_999, 15_000));
        assert!(t.is_off(16_000, 15_000));
        t.frame(&black, 16_100);
        assert_eq!(t.black_for_ms(16_100), 15_100);
        t.frame(&one, 16_200);
        assert_eq!(t.black_for_ms(16_200), 0);
        t.frame(&black, u32::MAX - 15);
        assert!(t.is_off(0x400, 1000));
        t.reset();
        assert!(!t.is_off(90_000, 0));
    }
}
