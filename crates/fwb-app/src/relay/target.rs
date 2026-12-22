//! What the relay keeps per target between ticks.

use std::net::Ipv4Addr;

use fwb_core::delay::RttRing;
use fwb_core::finish::FinishBuffers;
use fwb_core::level::Colour;
use fwb_core::mix::SmoothInfo;
use fwb_core::output::{TargetBuffers, TargetState};
use fwb_core::timing::Fade;

use crate::net::GoveeState;
use crate::settings::TargetKind;

/// A WLED's (or Govee light's) state from before the stream, and the host it was read from.
#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    pub(super) host: String,
    pub(super) on: bool,
    pub(super) brightness: i32,
    pub(super) colour: [u8; 3],
}

impl Snapshot {
    pub(super) const fn govee(&self) -> GoveeState {
        GoveeState {
            on: self.on,
            brightness: self.brightness,
            colour: self.colour,
        }
    }
}

/// A hand-back that did not reach the light (the network had gone, usually). It is tried again, and until one gets
/// through, the state from before the stream is kept: the light's own answer would be the stream's.
#[derive(Clone, Copy, Debug)]
pub(super) struct Owed {
    /// As asked for: put the state back, or switch off.
    pub(super) restore: bool,
    pub(super) force_off: bool,
    pub(super) tries: u8,
    pub(super) at_ms: u32,
}

/// A Govee light that was to be switched on for a stream and has not yet said it is: it is looked at a few times just
/// after the start. Not later, so that switching it off by hand is left alone.
#[derive(Clone, Copy, Debug)]
pub(super) struct Confirm {
    /// The brightness to ask for again with it.
    pub(super) brightness: i32,
    pub(super) tries: u8,
    /// Since when the next look is waited for.
    pub(super) at_ms: u32,
    /// A look is queued or running.
    pub(super) asked: bool,
}

/// The LED finder lighting a target.
#[derive(Clone, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts about a session")]
pub(super) struct Finder {
    pub(super) active: bool,
    pub(super) last_command_ms: u32,
    pub(super) last_send_ms: u32,
    pub(super) total: usize,
    pub(super) start: i32,
    pub(super) count: i32,
    pub(super) dirty: bool,
    /// Every LED alternately red and blue instead of one white block.
    pub(super) alternate: bool,
    pub(super) end_pending: bool,
    /// The WLED's state from before, `None` when it could not be read (then only "live" is handed back).
    pub(super) before: Option<(bool, i32)>,
}

/// A block of marker LEDs, in the strip's own numbers.
#[derive(Clone, Copy, Debug)]
pub struct MarkBlock {
    /// First LED.
    pub start: i32,
    /// How many.
    pub count: i32,
    /// Their colour.
    pub colour: [u8; 3],
}

/// Markers shown on a target for a while.
#[derive(Clone, Debug, Default)]
pub(super) struct Mark {
    pub(super) until_ms: Option<u32>,
    pub(super) last_send_ms: u32,
    pub(super) blocks: Vec<MarkBlock>,
    pub(super) dirty: bool,
}

/// Delay tracking: frame ages and round trips.
#[derive(Clone, Debug, Default)]
pub(super) struct Delay {
    age_sum_us: u64,
    age_count: u32,
    age_max_us: u32,
    window_start_ms: u32,
    /// The box frame the last age was measured for.
    pub(super) frame: u32,
    /// The last finished window: average and longest age.
    pub(super) published: Option<(f32, f32)>,
    pub(super) round_trips: RttRing,
    pub(super) probed_ms: u32,
    pub(super) answered_ms: Option<u32>,
    pub(super) probing: bool,
    pub(super) probes: u32,
    pub(super) wled_fps: i32,
}

impl Delay {
    /// A packet carrying a new box frame left this long after the frame was read.
    pub(super) fn age(&mut self, us: u32) {
        self.age_sum_us += u64::from(us);
        self.age_count += 1;
        self.age_max_us = self.age_max_us.max(us);
    }

    /// Publishes a finished five-second window.
    pub(super) fn roll(&mut self, now_ms: u32) {
        if now_ms.wrapping_sub(self.window_start_ms) < 5000 {
            return;
        }
        if self.age_count > 0 {
            let average = u32::try_from(self.age_sum_us / u64::from(self.age_count)).unwrap_or(u32::MAX);
            self.published = Some((
                crate::num::micros_to_ms(average),
                crate::num::micros_to_ms(self.age_max_us),
            ));
        }
        (self.age_sum_us, self.age_count, self.age_max_us) = (0, 0, 0);
        self.window_start_ms = now_ms;
    }
}

/// The finishing stage's memory, only while the stage is on.
#[derive(Default)]
struct Finishing {
    held: Vec<Colour>,
    residual: Vec<[i8; 3]>,
    dark: Vec<bool>,
    out: Vec<Colour>,
}

/// The colour work's memory: the wanted and shown colours, one per LED.
#[derive(Default)]
pub(super) struct Buffers {
    wanted: Vec<Colour>,
    shown: Vec<Colour>,
    finishing: Finishing,
}

impl Buffers {
    /// Grows to `count` LEDs; true when it had to (nothing shown is valid then).
    pub(super) fn grow(&mut self, count: usize) -> bool {
        if self.wanted.len() >= count {
            return false;
        }
        *self = Self {
            wanted: vec![[0; 3]; count],
            shown: vec![[0; 3]; count],
            finishing: Finishing::default(),
        };
        true
    }

    /// Makes or frees the finishing memory; true when it was made anew.
    pub(super) fn set_finishing(&mut self, on: bool, count: usize) -> bool {
        if !on {
            self.finishing = Finishing::default();
            return false;
        }
        if self.finishing.held.len() >= count {
            return false;
        }
        self.finishing = Finishing {
            held: vec![[0; 3]; count],
            residual: vec![[0; 3]; count],
            dark: vec![false; count],
            out: vec![[0; 3]; count],
        };
        true
    }

    /// The first `count` LEDs, for one tick.
    pub(super) fn tick<'a>(&'a mut self, count: usize, blur_scratch: &'a mut [Colour]) -> Option<TargetBuffers<'a>> {
        let finishing = &mut self.finishing;
        let finish = finishing.held.len().ge(&count).then_some(()).and_then(|()| {
            Some(FinishBuffers {
                held: finishing.held.get_mut(..count)?,
                residual: finishing.residual.get_mut(..count)?,
                dark: finishing.dark.get_mut(..count)?,
                out: finishing.out.get_mut(..count)?,
            })
        });
        Some(TargetBuffers {
            wanted: self.wanted.get_mut(..count)?,
            shown: self.shown.get_mut(..count)?,
            finish,
            blur_scratch,
        })
    }
}

/// One target while the relay runs.
#[expect(clippy::struct_excessive_bools, reason = "independent facts about the stream")]
pub(super) struct Target {
    pub(super) state: TargetState,
    pub(super) buffers: Buffers,
    /// The last frame sent (empty: nothing valid, so the next frame is always sent).
    pub(super) last: Vec<u8>,
    pub(super) last_start: i32,
    pub(super) last_rgbw: bool,
    pub(super) last_send_ms: u32,
    /// The WLED has been asked and switched on for this stream.
    pub(super) prepared: bool,
    pub(super) was_testing: bool,
    pub(super) fade: Fade,
    pub(super) fade_start_ms: u32,
    /// The brightness factor the fade began at (a reversed fade continues from where it was).
    pub(super) fade_from: f32,
    pub(super) smooth_us: u32,
    pub(super) computed: Option<u32>,
    pub(super) smooth: Option<(u32, SmoothInfo)>,
    // the address: a name is looked up by the background task, never by the relay loop
    pub(super) ip: Option<Ipv4Addr>,
    pub(super) resolved: String,
    pub(super) host_is_name: bool,
    pub(super) resolving: bool,
    pub(super) resolved_ms: u32,
    pub(super) tried_ms: Option<u32>,
    pub(super) address_generation: Option<u32>,
    /// The host and kind this stream was prepared for.
    pub(super) host: String,
    pub(super) kind: TargetKind,
    pub(super) restore: bool,
    pub(super) govee_enabled_ms: u32,
    /// A Govee light's state has been read, so frames may be sent.
    pub(super) govee_ready: bool,
    pub(super) before: Option<Snapshot>,
    /// Switched off because the TV went off: the next stream switches it on again.
    pub(super) off_by_tv: bool,
    pub(super) owed: Option<Owed>,
    pub(super) confirm: Option<Confirm>,
    pub(super) wled_ok: bool,
    pub(super) wled_leds: i32,
    pub(super) wled_name: String,
    pub(super) delay: Delay,
    pub(super) finder: Finder,
    /// The finder is reading this WLED: no stream starts meanwhile.
    pub(super) held_for_finder: bool,
    pub(super) test_until_ms: Option<u32>,
    pub(super) mark: Mark,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            state: TargetState::default(),
            buffers: Buffers::default(),
            last: Vec::new(),
            last_start: 0,
            last_rgbw: false,
            last_send_ms: 0,
            prepared: false,
            was_testing: false,
            fade: Fade::None,
            fade_start_ms: 0,
            fade_from: 0.0,
            smooth_us: 0,
            computed: None,
            smooth: None,
            ip: None,
            resolved: String::new(),
            host_is_name: false,
            resolving: false,
            resolved_ms: 0,
            tried_ms: None,
            address_generation: None,
            host: String::new(),
            kind: TargetKind::Wled,
            restore: true,
            govee_enabled_ms: 0,
            govee_ready: false,
            before: None,
            off_by_tv: false,
            owed: None,
            confirm: None,
            wled_ok: false,
            wled_leds: 0,
            wled_name: String::new(),
            delay: Delay::default(),
            finder: Finder::default(),
            held_for_finder: false,
            test_until_ms: None,
            mark: Mark::default(),
        }
    }
}

impl Target {
    /// The target was removed: its memory is freed and nothing takes it over any more.
    pub(super) fn forget_removed(&mut self) {
        self.buffers = Buffers::default();
        self.state = TargetState::default();
        self.last.clear();
        self.finder = Finder::default();
        self.test_until_ms = None;
        self.mark.until_ms = None;
    }

    /// Forgets what is shown: the next frame goes out at once, without easing.
    pub(super) fn forget_output(&mut self) {
        self.state.shown_valid = false;
        self.state.converged = false;
        self.last.clear();
    }
}
