//! The relay: Sync Box datagrams in, pixels for up to four targets out (`src/relay.cpp`).
//!
//! The platform feeds it the datagrams that arrive ([`Relay::datagram`]), calls [`Relay::step`] after them and again
//! after [`Relay::wait_hint_ms`], and runs its jobs ([`Relay::take_job`]) off that loop. Nothing here blocks.

mod input;
mod jobs;
mod perf;
mod session;
mod status;
mod step;
mod target;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::time::Duration;

use fwb_core::layout::Entry;
use fwb_core::level::Colour;
use fwb_core::mix::LinearLight;
use fwb_core::timing::FlashLimit;

pub use jobs::{Done, Job};
pub use perf::PerfSample;
pub use session::FinderTarget;
pub(crate) use status::{Summary, zones_json};
pub use target::MarkBlock;

use crate::settings::{MAX_TARGETS, Settings};

/// Time since start, both wrapping as the C++ `millis()` and `micros()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    /// Milliseconds.
    pub ms: u32,
    /// Microseconds.
    pub us: u32,
}

impl Now {
    /// From the time since start.
    #[must_use]
    #[expect(clippy::cast_possible_truncation, reason = "both clocks wrap, as intended")]
    pub const fn since_start(elapsed: Duration) -> Self {
        Self {
            ms: elapsed.as_millis() as u32,
            us: elapsed.as_micros() as u32,
        }
    }
}

/// The settings the relay runs with: a copy, so it never waits for the settings.
#[derive(Clone, Debug)]
pub struct Config {
    /// Changes whenever the settings do.
    pub generation: u32,
    /// The settings in use.
    pub settings: Settings,
    /// Each target's per-LED table.
    pub tables: [Vec<Entry>; MAX_TARGETS],
}

/// Milliseconds from `now` to `until` on the wrapping clock (negative: passed).
const fn signed_until(until: u32, now: u32) -> i32 {
    until.wrapping_sub(now).cast_signed()
}

/// The running relay. Its large parts are on the heap: a board's threads have small stacks.
pub struct Relay {
    config: Config,
    input: Box<input::BoxInput>,
    targets: Box<[target::Target; MAX_TARGETS]>,
    queue: VecDeque<jobs::Request>,
    /// The target of the job being run, and whether it reads or changes a WLED.
    running: Option<(usize, bool)>,
    finder_target: Option<usize>,
    /// A picture arrived since the last step.
    arrived: bool,
    /// A picture arrived that has not been sent on yet.
    new_picture: bool,
    last_tick_ms: u32,
    house_ms: u32,
    wait_hint_ms: u32,
    sequence: u8,
    updating: bool,
    hold: Hold,
    flash: FlashLimit,
    flash_us: u32,
    smoother_us: u32,
    linear: Box<LinearLight>,
    blur_scratch: Vec<Colour>,
    payload: Vec<u8>,
    /// Performance statistics, only while switched on.
    perf: Option<perf::Perf>,
}

/// Why nothing is sent, started or handed back just now.
#[derive(Clone, Copy, Debug, Default)]
struct Hold {
    /// Everything has been handed back for a restart: it stays that way.
    stopping: bool,
    /// The board is off the network. The lights are left as they are: one handed back now would not hear of it, and
    /// what it was like before the stream would be lost.
    offline: bool,
}

impl Relay {
    /// A relay with these settings.
    #[must_use]
    pub fn new(config: Config) -> Self {
        let mut relay = Self {
            input: Box::default(),
            targets: Box::new(core::array::from_fn(|_| target::Target::default())),
            queue: VecDeque::new(),
            running: None,
            finder_target: None,
            arrived: false,
            new_picture: false,
            last_tick_ms: 0,
            house_ms: 0,
            wait_hint_ms: 10,
            sequence: 0,
            updating: false,
            hold: Hold::default(),
            flash: FlashLimit::default(),
            flash_us: 0,
            smoother_us: 0,
            linear: Box::new(LinearLight::new()),
            blur_scratch: Vec::new(),
            payload: Vec::new(),
            perf: None,
            config: config.clone(),
        };
        relay.configure(config);
        relay
    }

    /// Takes new settings.
    pub fn configure(&mut self, config: Config) {
        self.input.set_filter(&config.settings.box_host);
        self.config = config;
    }

    /// The settings generation in use.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.config.generation
    }

    /// A datagram from the Sync Box port.
    pub fn datagram(&mut self, data: &[u8], from: Ipv4Addr, now: Now) {
        if self.input.datagram(data, from, now, &self.config.settings) {
            self.arrived = true;
            if let Some(perf) = &mut self.perf {
                perf.box_frame(now.us);
            }
        }
    }

    /// Starts or stops counting performance statistics.
    pub fn set_statistics(&mut self, on: bool, now_us: u32) {
        match (on, &self.perf) {
            (true, None) => self.perf = Some(perf::Perf::new(now_us)),
            (false, Some(_)) => self.perf = None,
            _ => {}
        }
    }

    /// The statistics since the last call, when they are on; a new window starts.
    pub fn take_statistics(&mut self, now_us: u32) -> Option<PerfSample> {
        self.perf.as_mut().map(|p| p.take(now_us))
    }

    /// How long the loop may sleep before the relay needs to act again (unless a datagram arrives).
    #[must_use]
    pub const fn wait_hint_ms(&self) -> u32 {
        self.wait_hint_ms
    }

    /// The board lost its network, or has it back.
    pub const fn set_offline(&mut self, offline: bool) {
        self.hold.offline = offline;
    }

    /// A firmware update is being written: nothing is streamed.
    pub const fn set_updating(&mut self, updating: bool) {
        self.updating = updating;
    }

    /// An update is being written.
    #[must_use]
    pub const fn updating(&self) -> bool {
        self.updating
    }
}
