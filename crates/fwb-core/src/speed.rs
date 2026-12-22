//! Finding the box's "Speed of Diffusion" from its packets alone. With setting s the box moves every channel a share s of
//! the way to the new picture per packet, so after a sudden change the second step is (1 - s) times the first. Each
//! such change gives an estimate of 1 - s by least squares over the channels that started to move together; the latest
//! estimates vote in bins of 0.05. Advice only: nothing in the output depends on it. Independent implementation:
//! `tools/reference/speed.py`.

use crate::frame::Zones;
use crate::num;

/// Estimates that vote.
pub const RING: usize = 24;
/// Estimates needed for an answer.
pub const MIN_EVENTS: usize = 10;
/// Channels that have to move together for one estimate.
pub const MIN_CHANNELS: u32 = 6;
/// Votes the winner needs to be called sure.
pub const MIN_PEAK: u32 = 5;
/// Times in a row the vote has to be sure of an answer before it is shown ...
pub const SHOW_RUN: u32 = 3;
/// ... and of a different one before it replaces it.
pub const CHANGE_RUN: u32 = 5;
/// Bins of 0.05: 0 is speed 100 %, 18 is 10 %.
const BINS: usize = 19;

/// What the vote says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpeedResult {
    /// Estimates the answer rests on.
    pub estimates: usize,
    /// The winning speed in percent; `None` with fewer than [`MIN_EVENTS`] estimates or no votes.
    pub percent: Option<i32>,
    /// The winner clearly wins: enough votes, a quarter of all, twice the runner-up's.
    pub sure: bool,
    /// Votes of the winner.
    pub peak: u32,
    /// Votes of the runner-up.
    pub second: u32,
}

/// The last packets and estimates.
#[derive(Clone)]
pub struct SpeedDetect {
    frames: [Zones; 4],
    steps: [u8; 4],
    have: usize,
    estimates: [f32; RING],
    count: usize,
    next: usize,
    /// Estimates made since the start.
    pub events: u32,
    shown: Option<i32>,
    candidate: Option<i32>,
    run: u32,
}

impl Default for SpeedDetect {
    fn default() -> Self {
        Self {
            frames: [[[0; 3]; 24]; 4],
            steps: [0; 4],
            have: 0,
            estimates: [0.0; RING],
            count: 0,
            next: 0,
            events: 0,
            shown: None,
            candidate: None,
            run: 0,
        }
    }
}

impl SpeedDetect {
    /// Starts over (another box may be set differently).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The answer held steady for the page.
    #[must_use]
    pub const fn shown(&self) -> Option<i32> {
        self.shown
    }

    /// The least-squares estimate of `1 - s` from the last four packets, when enough channels show one change.
    fn estimate(&self) -> Option<f32> {
        let [f0, f1, f2, f3] = &self.frames;
        let (mut numerator, mut denominator, mut used) = (0_i64, 0_i64, 0_u32);
        let channels = f0
            .as_flattened()
            .iter()
            .zip(f1.as_flattened())
            .zip(f2.as_flattened())
            .zip(f3.as_flattened());
        for (((&before, &y0), &y1), &y2) in channels {
            if before.abs_diff(y0) > 2 {
                continue; // it was already moving: not the start of a change
            }
            let (y0, y1, y2) = (i64::from(y0), i64::from(y1), i64::from(y2));
            let (d1, d2) = (y1 - y0, y2 - y1);
            let lowest = if y0 < y1 { y0.min(y2) } else { y1.min(y2) };
            if d1.abs() < 24 || lowest < 30 {
                continue; // too small to measure, or near the box's black cut-off
            }
            numerator += d1 * d2;
            denominator += d1 * d1;
            used += 1;
        }
        (used >= MIN_CHANNELS && denominator > 0).then(|| num::millis(numerator) / num::millis(denominator))
    }

    /// A packet; `steps` is [`crate::look::box_steps_for_gap`] since the one before.
    pub fn push(&mut self, zones: &Zones, steps: u32) {
        self.frames.rotate_left(1);
        self.steps.rotate_left(1);
        let [.., newest] = &mut self.frames;
        *newest = *zones;
        let [.., last] = &mut self.steps;
        *last = u8::try_from(steps).unwrap_or(u8::MAX);
        self.have = (self.have + 1).min(4);
        // a lost packet in between would hide steps
        let [_, a, b, c] = self.steps;
        if self.have < 4 || (a, b, c) != (1, 1, 1) {
            return;
        }
        let Some(q) = self.estimate() else { return };
        self.events += 1;
        if let Some(slot) = self.estimates.get_mut(self.next) {
            *slot = q;
        }
        self.next = (self.next + 1) % RING;
        self.count = (self.count + 1).min(RING);
        let result = self.result();
        let Some(percent) = result.percent.filter(|_| result.sure) else {
            self.run = 0;
            return;
        };
        if self.candidate == Some(percent) {
            self.run += 1;
        } else {
            self.candidate = Some(percent);
            self.run = 1;
        }
        let needed = if self.shown.is_none() || self.shown == self.candidate {
            SHOW_RUN
        } else {
            CHANGE_RUN
        };
        if self.run >= needed {
            self.shown = self.candidate;
        }
    }

    /// The vote now.
    #[must_use]
    pub fn result(&self) -> SpeedResult {
        let mut result = SpeedResult {
            estimates: self.count,
            ..SpeedResult::default()
        };
        if self.count < MIN_EVENTS {
            return result;
        }
        let mut votes = [0_u32; BINS];
        for &q in self.estimates.iter().take(self.count) {
            // outside the bins (a negative estimate is plainly polluted) votes for nobody
            let bin = usize::try_from(num::round_half_up(q * 20.0))
                .ok()
                .and_then(|bin| votes.get_mut(bin));
            if let Some(votes) = bin {
                *votes += 1;
            }
        }
        // a tie goes to the lower bin, the faster speed
        let (best, peak) = votes
            .iter()
            .enumerate()
            .fold((0, 0), |best, (i, &v)| if v > best.1 { (i, v) } else { best });
        if peak == 0 {
            return result;
        }
        result.second = votes
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != best)
            .map(|(_, &v)| v)
            .max()
            .unwrap_or(0);
        result.peak = peak;
        result.percent = Some(100 - 5 * i32::try_from(best).unwrap_or(0));
        let quarter = u32::try_from(self.count).unwrap_or(u32::MAX);
        result.sure = peak >= MIN_PEAK && peak * 4 >= quarter && peak >= 2 * result.second;
        result
    }
}
