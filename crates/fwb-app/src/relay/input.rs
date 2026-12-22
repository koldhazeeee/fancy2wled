//! What arrives on the Sync Box port: which datagrams count, what they say, and everything measured from them.

use std::collections::VecDeque;
use std::net::Ipv4Addr;

use fwb_core::adaptive::OneEuro;
use fwb_core::frame::{self, Datagram, Picture, Rgbf, Zones};
use fwb_core::look::{self, Levels};
use fwb_core::motion::Motion;
use fwb_core::predict::Predict;
use fwb_core::speed::SpeedDetect;
use fwb_core::timing;
use fwb_core::tv::BlackTracker;

use super::Now;
use crate::num;
use crate::settings::Settings;

/// A longer datagram is cut here: longer than any frame seen, so a bigger one is not cut short.
const MAX_DATAGRAM: usize = 300;
/// Unreadable datagrams kept, and how much of each.
const SAMPLES: usize = 4;
const SAMPLE_LEN: usize = 260;
/// The most kept of a frame that did decode.
const GOOD_LEN: usize = 93;
/// Gaps between packets, in bins: below each of these, and above the last.
const GAP_EDGES_MS: [u32; 10] = [5, 20, 40, 60, 80, 100, 120, 160, 200, 300];
/// The last minute in windows of five seconds.
pub(super) const WINDOWS: usize = 12;
pub(super) const WINDOW_MS: u32 = 5000;

/// How packets arrived in one window.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Window {
    pub(super) start_ms: u32,
    pub(super) packets: u32,
    pub(super) bursts: u32,
    pub(super) lost: u32,
    pub(super) gaps: [u32; 11],
}

/// A datagram that could not be read.
#[derive(Clone, Debug)]
pub(super) struct Odd {
    pub(super) ms: u32,
    pub(super) new_layout: bool,
    pub(super) checksum_ok: bool,
    pub(super) length: usize,
    pub(super) data: Vec<u8>,
}

/// The box's side of the relay.
pub(super) struct BoxInput {
    /// The latest picture as the box sent it (mirrored back if set).
    pub(super) zones: Zones,
    pub(super) have: bool,
    pub(super) last_frame_ms: u32,
    pub(super) last_frame_us: u32,
    pub(super) frames: u32,
    previous: Picture,
    previous_valid: bool,
    pub(super) speed: SpeedDetect,
    pub(super) interval_ms: f32,
    pub(super) sender: Ipv4Addr,
    /// Only this address is accepted; `None`: any.
    filter: Option<Ipv4Addr>,
    locked_to: String,
    /// Readable frames from another address than the filter.
    pub(super) ignored: u32,
    pub(super) ignored_ms: u32,
    pub(super) ignored_from: Ipv4Addr,
    /// The picture with the shared look applied: what the targets follow.
    pub(super) adjusted: Picture,
    pub(super) cut_pending: bool,
    pub(super) cuts: u32,
    pub(super) motion: Motion,
    pub(super) predict: Predict,
    pub(super) smoother: OneEuro,
    pub(super) black: BlackTracker,
    pub(super) understood: u32,
    pub(super) new_layout: u32,
    pub(super) unreadable: u32,
    pub(super) last_odd_ms: Option<u32>,
    pub(super) odd: VecDeque<Odd>,
    odd_stored_ms: u32,
    pub(super) good: Vec<u8>,
    pub(super) good_ms: u32,
    pub(super) windows: [Window; WINDOWS],
    pub(super) window: Option<usize>,
    /// The colour temperature's gains, worked out again only when the setting changes.
    temperature: (i32, Rgbf),
}

impl Default for BoxInput {
    fn default() -> Self {
        Self {
            zones: [[0; 3]; 24],
            have: false,
            last_frame_ms: 0,
            last_frame_us: 0,
            frames: 0,
            previous: [[0.0; 3]; 24],
            previous_valid: false,
            speed: SpeedDetect::default(),
            interval_ms: 0.0,
            sender: Ipv4Addr::UNSPECIFIED,
            filter: None,
            locked_to: String::new(),
            ignored: 0,
            ignored_ms: 0,
            ignored_from: Ipv4Addr::UNSPECIFIED,
            adjusted: [[0.0; 3]; 24],
            cut_pending: false,
            cuts: 0,
            motion: Motion::default(),
            predict: Predict::default(),
            smoother: OneEuro::default(),
            black: BlackTracker::default(),
            understood: 0,
            new_layout: 0,
            unreadable: 0,
            last_odd_ms: None,
            odd: VecDeque::new(),
            odd_stored_ms: 0,
            good: Vec::new(),
            good_ms: 0,
            windows: [Window::default(); WINDOWS],
            window: None,
            temperature: (0, [1.0; 3]),
        }
    }
}

impl BoxInput {
    /// Takes the box filter from the settings; another box may be set differently, so its speed is measured anew.
    pub(super) fn set_filter(&mut self, host: &str) {
        self.filter = crate::apply::address(host).filter(|ip| !ip.is_unspecified());
        if host != self.locked_to {
            host.clone_into(&mut self.locked_to);
            self.speed.reset();
        }
    }

    /// Brightness, gamma and saturation, then colour temperature and vibrance.
    pub(super) fn look(&mut self, raw: &Picture, s: &Settings) -> Picture {
        let l = &s.look;
        let mut out = look::adjust(raw, l.brightness, l.gamma, l.saturation);
        if l.temperature != 0 || l.vibrance != 0 {
            if l.temperature != self.temperature.0 {
                self.temperature = (l.temperature, look::temperature_gains(l.temperature));
            }
            look::tone(&mut out, self.temperature.1, num::signed(l.vibrance) / 100.0);
        }
        out
    }

    /// "Box levels": the box's level offset given back.
    pub(super) fn levels(picture: &mut Picture, s: &Settings) {
        let levels = Levels::from_index(s.look.levels).unwrap_or_default();
        look::apply_levels(picture, levels, s.look.box_speed);
    }

    fn keep_odd(&mut self, data: &[u8], new_layout: bool, checksum_ok: bool, now_ms: u32) {
        if new_layout {
            self.new_layout = self.new_layout.wrapping_add(1);
        } else {
            self.unreadable = self.unreadable.wrapping_add(1);
        }
        self.last_odd_ms = Some(now_ms);
        // at most a sample every half second, the last four
        if !self.odd.is_empty() && now_ms.wrapping_sub(self.odd_stored_ms) < 500 {
            return;
        }
        if self.odd.len() == SAMPLES {
            self.odd.pop_front();
        }
        self.odd.push_back(Odd {
            ms: now_ms,
            new_layout,
            checksum_ok,
            length: data.len(),
            data: data.get(..SAMPLE_LEN).unwrap_or(data).to_vec(),
        });
        self.odd_stored_ms = now_ms;
    }

    fn count_arrival(&mut self, now_ms: u32, gap: Option<u32>) {
        let current = self.window.and_then(|i| self.windows.get(i));
        if current.is_none_or(|w| now_ms.wrapping_sub(w.start_ms) >= WINDOW_MS) {
            let next = self.window.map_or(0, |i| (i + 1) % WINDOWS);
            self.window = Some(next);
            if let Some(window) = self.windows.get_mut(next) {
                *window = Window {
                    start_ms: now_ms,
                    ..Window::default()
                };
            }
        }
        let Some(window) = self.window.and_then(|i| self.windows.get_mut(i)) else {
            return;
        };
        window.packets += 1;
        let Some(gap) = gap else { return };
        let bin = GAP_EDGES_MS.iter().position(|&edge| gap < edge).unwrap_or(10);
        if let Some(count) = window.gaps.get_mut(bin) {
            *count += 1;
        }
        if gap < 5 {
            window.bursts += 1;
        }
        window.lost += look::box_steps_for_gap(gap).saturating_sub(1);
    }

    /// One datagram; true when it was a picture.
    pub(super) fn datagram(&mut self, data: &[u8], from: Ipv4Addr, now: Now, s: &Settings) -> bool {
        let data = data.get(..MAX_DATAGRAM).unwrap_or(data);
        if self.filter.is_some_and(|filter| from != filter) {
            // a real Sync Box frame, from somewhere else: the box may have a new address
            if matches!(frame::classify(data), Datagram::Frame { .. }) {
                self.ignored = self.ignored.wrapping_add(1);
                self.ignored_ms = now.ms;
                self.ignored_from = from;
            }
            return false;
        }
        let mut zones = match frame::classify(data) {
            Datagram::Frame { zones, .. } => zones,
            Datagram::NewLayout { checksum_ok, .. } => {
                self.keep_odd(data, true, checksum_ok, now.ms);
                return false;
            }
            Datagram::Unreadable => {
                self.keep_odd(data, false, false, now.ms);
                return false;
            }
        };
        if s.box_mirror {
            frame::mirror(&mut zones);
        }
        self.picture(zones, data, from, now, s);
        true
    }

    fn picture(&mut self, zones: Zones, data: &[u8], from: Ipv4Addr, now: Now, s: &Settings) {
        let now_ms = now.ms;
        self.understood = self.understood.wrapping_add(1);
        if self.good.is_empty() || now_ms.wrapping_sub(self.good_ms) >= 2000 {
            data.get(..GOOD_LEN).unwrap_or(data).clone_into(&mut self.good);
            self.good_ms = now_ms;
        }
        let gap = now_ms.wrapping_sub(self.last_frame_ms);
        if gap > 1500 {
            // the box was silent: do not extrapolate across the gap, and forget "black since"
            self.previous_valid = false;
            self.black.reset();
        }
        self.black.frame(&zones, now_ms);
        let followed = self.have && gap <= 1500;
        self.count_arrival(now_ms, followed.then_some(gap));
        let cut = followed && timing::is_scene_cut(&self.zones, &zones);
        if cut {
            self.cuts = self.cuts.wrapping_add(1);
        }
        self.zones = zones;
        self.sender = from;
        // the box's smoothing steps since the previous packet (more than one if packets were lost)
        let steps = look::box_steps_for_gap(gap);
        if self.have && gap < 2000 {
            let gap = num::float(gap);
            self.interval_ms = if self.interval_ms > 0.0 {
                self.interval_ms * 0.9 + gap * 0.1
            } else {
                gap
            };
        }
        self.speed.push(&zones, steps);
        // always fed, so switching Predict on needs no warm-up
        self.predict.push(now_ms, &zones, s.look.box_speed, steps);
        self.last_frame_ms = now_ms;
        self.last_frame_us = now.us;
        self.have = true;
        self.frames = self.frames.wrapping_add(1);

        // what the lights should follow: the box's value, or (boost) the colour it is aiming at
        let mut wanted: Picture = zones.map(|z| z.map(f32::from));
        let raw = wanted;
        // motion smoothing replaces the boost
        if s.look.boost > 0.0 && s.look.motion == 0 && self.previous_valid {
            let lead = look::lead_factor(s.look.boost, s.look.box_speed, steps);
            for (value, previous) in wanted.as_flattened_mut().iter_mut().zip(self.previous.as_flattened()) {
                *value = look::lead_apply_quiet(*value, *previous, lead);
            }
        }
        self.previous = raw;
        self.previous_valid = true;
        Self::levels(&mut wanted, s);
        self.adjusted = self.look(&wanted, s);
        if cut && s.look.snap_cuts {
            // a scene cut: show it at once instead of smoothing into it
            self.cut_pending = true;
            self.motion.reset();
            if self.smoother.is_valid() {
                self.smoother.reset(&self.adjusted);
            }
        }
        if s.look.motion > 0 {
            self.motion.push(now_ms, &self.adjusted);
        }
    }
}
