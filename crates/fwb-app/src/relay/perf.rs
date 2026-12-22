//! Performance statistics for Home Assistant (`src/perf.cpp`): counted only while switched on. The platform adds what
//! only it can measure (processor load, memory, stacks).

use crate::num;

/// Gaps between box frames, in bins: below each of these (microseconds), and above the last.
const GAP_EDGES_US: [u32; 10] = [
    5000, 20_000, 40_000, 60_000, 80_000, 100_000, 120_000, 160_000, 200_000, 300_000,
];

/// A sum, a largest value and a count.
#[derive(Clone, Copy, Debug, Default)]
struct Series {
    sum_us: u64,
    max_us: u32,
    count: u32,
}

impl Series {
    fn add(&mut self, us: u32) {
        self.sum_us += u64::from(us);
        self.max_us = self.max_us.max(us);
        self.count += 1;
    }

    fn average_ms(self) -> f32 {
        if self.count == 0 {
            return 0.0;
        }
        num::micros_to_ms(u32::try_from(self.sum_us / u64::from(self.count)).unwrap_or(u32::MAX))
    }
}

/// The window being counted.
#[derive(Debug, Default)]
pub(super) struct Perf {
    started_us: u32,
    /// Time to build and send one output frame.
    frame: Series,
    /// Time to hand a frame to the network stack.
    send: Series,
    /// From reading a box frame to the first packet that carries it.
    age: Series,
    gap: Series,
    previous_box_us: Option<u32>,
    gap_bins: [u32; 11],
    skipped: u32,
    send_fails: u32,
    /// The box frame the last age was measured for.
    aged_frame: u32,
}

/// Statistics since the last window.
#[derive(Clone, Copy, Debug, Default)]
pub struct PerfSample {
    /// Length of the window.
    pub window_s: f32,
    /// Time to build and send one output frame: average and longest.
    pub frame_ms: [f32; 2],
    /// Frames sent per second.
    pub out_fps: f32,
    /// Age of a box frame when its first packet left: average and longest.
    pub age_ms: [f32; 2],
    /// Time between box frames: average and longest.
    pub box_gap_ms: [f32; 2],
    /// Time to hand one frame to the network: average and longest.
    pub send_ms: [f32; 2],
    /// Box frame gaps: <5, <20, <40, <60, <80, <100, <120, <160, <200, <300, >=300 ms.
    pub gap_bins: [u32; 11],
    /// Output frames not sent because they were identical to the last.
    pub skipped: u32,
    /// Packets the network stack refused.
    pub send_fails: u32,
}

impl Perf {
    pub(super) fn new(now_us: u32) -> Self {
        Self {
            started_us: now_us,
            ..Self::default()
        }
    }

    pub(super) fn box_frame(&mut self, now_us: u32) {
        if let Some(previous) = self.previous_box_us {
            let gap = now_us.wrapping_sub(previous);
            self.gap.add(gap);
            let bin = GAP_EDGES_US.iter().position(|&edge| gap < edge).unwrap_or(10);
            if let Some(count) = self.gap_bins.get_mut(bin) {
                *count += 1;
            }
        }
        self.previous_box_us = Some(now_us);
    }

    pub(super) const fn skip(&mut self) {
        self.skipped += 1;
    }

    pub(super) const fn send_failed(&mut self) {
        self.send_fails += 1;
    }

    /// One output pass that sent something: how long it took, how long the sending took, and the age of box frame
    /// number `frame` read at `read_us`.
    pub(super) fn output(&mut self, work_us: u32, send_us: u32, frame: u32, read_us: u32, now_us: u32) {
        self.frame.add(work_us);
        self.send.add(send_us);
        if frame != self.aged_frame {
            self.aged_frame = frame;
            self.age.add(now_us.wrapping_sub(read_us));
        }
    }

    /// The window's statistics; a new one starts.
    pub(super) fn take(&mut self, now_us: u32) -> PerfSample {
        let window_s = num::micros_to_ms(now_us.wrapping_sub(self.started_us)) / 1000.0;
        let pair = |s: Series| [s.average_ms(), num::micros_to_ms(s.max_us)];
        let sample = PerfSample {
            window_s,
            frame_ms: pair(self.frame),
            out_fps: if window_s > 0.0 {
                num::float(self.frame.count) / window_s
            } else {
                0.0
            },
            age_ms: pair(self.age),
            box_gap_ms: pair(self.gap),
            send_ms: pair(self.send),
            gap_bins: self.gap_bins,
            skipped: self.skipped,
            send_fails: self.send_fails,
        };
        *self = Self {
            started_us: now_us,
            previous_box_us: self.previous_box_us,
            aged_frame: self.aged_frame,
            ..Self::default()
        };
        sample
    }
}
