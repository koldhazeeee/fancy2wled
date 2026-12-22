//! One pass of the relay. A new Sync Box frame is turned into LED colours and sent at once; then a tick every 1000 / fps
//! milliseconds keeps the temporal smoothing moving until the lights reach it. A frame identical to the last one sent to
//! a target is not sent again, except once a second so a WLED does not leave realtime mode.

use std::net::SocketAddrV4;

use fwb_core::ddp::{self, Pixels};
use fwb_core::finish::FinishParams;
use fwb_core::frame::{Picture, Rgbf};
use fwb_core::govee::{self, MESSAGE_LEN};
use fwb_core::output::{self, TargetParams};
use fwb_core::{mix, single, timing};

use super::jobs::{CONFIRM_TRIES, Kind, RESOLVE_EVERY_MS, Values};
use super::target::{Confirm, Owed};
use super::{Now, Relay, signed_until};
use crate::net::Wire;
use crate::num;
use crate::settings::{LayoutType, MAX_TARGETS, Target as Settings, TargetKind, TvMode};

/// The box silent this long: stop relaying.
pub(super) const STALE_MS: u32 = 4000;
/// Smoothing over time is defined as the share left after one tick at 30 frames a second, whatever the output rate.
const SMOOTH_REFERENCE_MS: f32 = 1000.0 / 30.0;
/// Two output cycles are never closer than this.
const MIN_GAP_MS: u32 = 6;
/// An unchanged frame is sent again this often, so a WLED does not leave realtime mode (2.5 s).
const KEEPALIVE_MS: u32 = 1000;
/// A Govee light gets at most about twelve frames a second (UDP, no acknowledgement, no documented limit).
const GOVEE_GAP_MS: u32 = 80;
/// A name not found yet is tried again this often.
const RETRY_RESOLVE_MS: u32 = 15_000;
/// A hand-back that did not get through is tried again this often, this many times (five minutes of being on the
/// network; a light switched off at the wall is not chased for ever).
const HAND_BACK_AGAIN_MS: u32 = 10_000;
const HAND_BACK_TRIES: u8 = 30;
/// A Govee light is first looked at this long after it was switched on, then this often until it says it is on.
const CONFIRM_FIRST_MS: u32 = 2_000;
const CONFIRM_AGAIN_MS: u32 = 3_000;

/// The box's frame and how old things are, for this pass.
#[expect(clippy::struct_excessive_bools, reason = "independent facts about one pass")]
struct Pass {
    now: Now,
    /// The picture may be shown: the box talks, streaming is on and the TV is not off.
    fresh: bool,
    /// Black for long enough, and that is to be acted on.
    tv_hold: bool,
    picture: Picture,
    /// The picture was slid in time (true once it reached the newest): nothing eases on top.
    slid: Option<bool>,
    flash_settled: bool,
    all_converged: bool,
    /// Time spent handing frames to the network, when statistics are on.
    send_us: u32,
    sent: bool,
}

fn rainbow() -> Picture {
    const COLOURS: [Rgbf; 6] = [
        [255.0, 0.0, 0.0],
        [255.0, 130.0, 0.0],
        [255.0, 255.0, 0.0],
        [0.0, 255.0, 0.0],
        [0.0, 80.0, 255.0],
        [200.0, 0.0, 255.0],
    ];
    core::array::from_fn(|i| COLOURS.get(i % COLOURS.len()).copied().unwrap_or_default())
}

impl Relay {
    fn target_settings(&self, target: usize) -> Option<&Settings> {
        self.config.settings.targets.get(target)
    }

    fn targets_used(&self) -> usize {
        self.config.settings.targets.len().min(MAX_TARGETS)
    }

    /// Keeps a target's address in step with its settings: a new host drops the old address (an IP address is taken at
    /// once, a name is looked up by the background task).
    fn sync_address(&mut self, target: usize, now_ms: u32) {
        let generation = self.config.generation;
        let host = self.config.settings.targets.get(target).map_or("", |t| t.host.as_str());
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        if t.address_generation == Some(generation) {
            return;
        }
        t.address_generation = Some(generation);
        if host == t.resolved {
            return;
        }
        host.clone_into(&mut t.resolved);
        t.tried_ms = None;
        t.ip = crate::apply::address(host);
        t.host_is_name = !host.is_empty() && t.ip.is_none();
        t.resolved_ms = now_ms;
    }

    /// Once a second: publish the frame ages, probe the targets now and then, and keep names looked up.
    fn housekeeping(&mut self, now_ms: u32) {
        for i in 0..self.targets_used() {
            self.sync_address(i, now_ms);
            let Some(t) = self.targets.get_mut(i) else {
                continue;
            };
            t.delay.roll(now_ms);
            let govee = t.kind == TargetKind::Govee;
            let every = if govee { 30_000 } else { 10_000 };
            let probe =
                t.prepared && !t.host.is_empty() && !t.delay.probing && now_ms.wrapping_sub(t.delay.probed_ms) >= every;
            let mut job = None;
            if probe {
                t.delay.probed_ms = now_ms;
                let kind = if govee {
                    Kind::ProbeGovee
                } else {
                    let read_rate = t.delay.probes % 6 == 0;
                    t.delay.probes = t.delay.probes.wrapping_add(1);
                    Kind::ProbeWled { read_rate }
                };
                job = Some((t.host.clone(), kind));
            }
            if let Some((host, kind)) = job {
                let posted = self.post(i, host, kind);
                if let Some(t) = self.targets.get_mut(i) {
                    t.delay.probing = posted;
                }
            }
            self.look_up_when_due(i, now_ms);
            self.hand_back_again(i, now_ms);
            self.confirm_when_due(i, now_ms);
        }
    }

    fn confirm_when_due(&mut self, target: usize, now_ms: u32) {
        let Some(t) = self.targets.get_mut(target).filter(|t| t.prepared) else {
            return;
        };
        let Some(confirm) = t.confirm else { return };
        let wait = if confirm.tries == CONFIRM_TRIES {
            CONFIRM_FIRST_MS
        } else {
            CONFIRM_AGAIN_MS
        };
        if confirm.asked || now_ms.wrapping_sub(confirm.at_ms) < wait {
            return;
        }
        let (host, brightness) = (t.host.clone(), confirm.brightness);
        let posted = self.post(target, host, Kind::ConfirmGovee { brightness });
        if posted && let Some(t) = self.targets.get_mut(target) {
            t.confirm = Some(Confirm {
                tries: confirm.tries.saturating_sub(1),
                asked: true,
                ..confirm
            });
        }
    }

    /// Tries again to hand back a light that did not hear it, unless something else has taken it over meanwhile.
    fn hand_back_again(&mut self, target: usize, now_ms: u32) {
        let busy = self.changing(target);
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        let Some(owed) = t.owed else { return };
        let lit = t.finder.active || t.finder.end_pending || t.held_for_finder || t.mark.until_ms.is_some();
        if busy || lit || t.prepared || now_ms.wrapping_sub(owed.at_ms) < HAND_BACK_AGAIN_MS {
            return;
        }
        let known = owed.force_off || t.before.as_ref().is_some_and(|b| b.host == t.host);
        if !known || owed.tries >= HAND_BACK_TRIES {
            t.owed = None;
            return;
        }
        t.owed = Some(Owed { at_ms: now_ms, ..owed });
        let (host, restore, force_off) = (t.host.clone(), owed.restore, owed.force_off);
        let job = if t.kind == TargetKind::Govee {
            Kind::RestoreGovee { restore, force_off }
        } else {
            Kind::RestoreWled {
                restore,
                force_off,
                values: Values::Remembered,
            }
        };
        self.post(target, host, job);
    }

    fn look_up_when_due(&mut self, target: usize, now_ms: u32) {
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        if !t.host_is_name || t.resolving {
            return;
        }
        let due = if t.ip.is_none() {
            t.tried_ms.is_none_or(|at| now_ms.wrapping_sub(at) >= RETRY_RESOLVE_MS)
        } else {
            now_ms.wrapping_sub(t.resolved_ms) >= RESOLVE_EVERY_MS
        };
        if due {
            t.tried_ms = Some(now_ms);
            let host = t.resolved.clone();
            let posted = self.post(target, host, Kind::Resolve);
            if let Some(t) = self.targets.get_mut(target) {
                t.resolving = posted;
            }
        }
    }

    /// Another target streaming to the same WLED right now. Such targets share the WLED's "before" state, and it is
    /// handed back only when the last of them stops.
    pub(super) fn sharing(&self, target: usize, host: &str) -> Option<usize> {
        if host.is_empty() {
            return None;
        }
        self.targets
            .iter()
            .enumerate()
            .find(|&(j, t)| j != target && t.prepared && t.kind == TargetKind::Wled && t.host == host)
            .map(|(j, _)| j)
    }

    /// Asks for a target's WLED (or light) to be made ready for a stream.
    pub(super) fn prepare(&mut self, target: usize, turn_on: bool, brightness: i32) {
        let Some(settings) = self.target_settings(target) else {
            return;
        };
        let (host, kind, segments, restore) = (settings.host.clone(), settings.kind, settings.count, settings.restore);
        // (before this target counts as prepared itself)
        let share = (kind == TargetKind::Wled)
            .then(|| self.sharing(target, &host))
            .flatten();
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        t.prepared = true; // even if it fails: not tried again on every frame
        t.govee_ready = false;
        t.confirm = None;
        if t.host != host {
            t.owed = None; // it was owed to another light
        } else if let Some(owed) = &mut t.owed {
            owed.tries = 0;
        }
        host.clone_into(&mut t.host);
        t.restore = restore;
        // coming back after "TV off": switch it on whatever the target's setting says
        let resume = std::mem::take(&mut t.off_by_tv);
        t.kind = kind;
        if host.is_empty() {
            return;
        }
        let turn_on = turn_on || resume;
        let job = if kind == TargetKind::Govee {
            Kind::PrepareGovee {
                turn_on,
                brightness,
                segments,
                restore,
                keep: resume,
            }
        } else {
            Kind::PrepareWled {
                turn_on,
                brightness,
                keep: resume,
                share,
            }
        };
        self.post(target, host, job);
    }

    /// Stops streaming to a target: hands its WLED back (or, when the TV is off, switches it off) and forgets the stream.
    pub(super) fn release(&mut self, target: usize, switch_off: bool, now_ms: u32, wire: &mut dyn Wire) {
        let Some(t) = self.targets.get(target) else {
            return;
        };
        if t.prepared && !t.host.is_empty() {
            let (host, kind, restore) = (t.host.clone(), t.kind, t.restore);
            if kind == TargetKind::Wled && self.sharing(target, &host).is_some() {
                // another target still streams to this WLED: until the last one stops, this run goes dark
                let same = self.target_settings(target).is_some_and(|s| s.host == host);
                let (length, start, rgbw) = (t.last.len(), t.last_start, t.last_rgbw);
                if same && length > 0 {
                    let pixels = if rgbw { Pixels::Rgbw } else { Pixels::Rgb };
                    self.send(target, &vec![0; length], start, pixels, now_ms, wire);
                }
            } else {
                let job = if kind == TargetKind::Govee {
                    Kind::RestoreGovee {
                        restore,
                        force_off: switch_off,
                    }
                } else {
                    Kind::RestoreWled {
                        restore,
                        force_off: switch_off,
                        values: Values::Remembered,
                    }
                };
                self.post(target, host, job);
            }
            if switch_off && let Some(t) = self.targets.get_mut(target) {
                t.off_by_tv = true;
            }
        }
        if let Some(t) = self.targets.get_mut(target) {
            t.prepared = false;
            t.confirm = None;
            t.forget_output();
        }
    }

    /// Switched off because the TV went off, and "hand back" is wanted now (the setting changed while it was off).
    fn hand_back_after_off(&mut self, target: usize) {
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        t.off_by_tv = false;
        if t.host.is_empty() {
            return;
        }
        let (host, kind, restore) = (t.host.clone(), t.kind, t.restore);
        let job = if kind == TargetKind::Govee {
            Kind::RestoreGovee {
                restore,
                force_off: false,
            }
        } else {
            Kind::RestoreWled {
                restore,
                force_off: false,
                values: Values::Remembered,
            }
        };
        self.post(target, host, job);
    }

    fn govee_send(&mut self, target: usize, rgb: &[u8], to: SocketAddrV4, now_ms: u32, wire: &mut dyn Wire) {
        let mut buffer = [0; MESSAGE_LEN];
        let (segments, _) = rgb.as_chunks::<3>();
        let Some(message) = govee::frame_message(segments, &mut buffer) else {
            return;
        };
        if !wire.send(to, message.as_bytes()) {
            self.send_failed();
            return;
        }
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        // "streaming on" again every ten seconds, in case the light left the mode
        if now_ms.wrapping_sub(t.govee_enabled_ms) >= 10_000 {
            t.govee_enabled_ms = now_ms;
            if let Some(enable) = govee::enable_message(true, &mut buffer) {
                wire.send(to, enable.as_bytes());
            }
        }
    }

    fn send_failed(&mut self) {
        if let Some(perf) = &mut self.perf {
            perf.send_failed();
        }
    }

    /// Sends pixels to a target's WLED (DDP, in packets) or Govee light.
    pub(super) fn send(
        &mut self,
        target: usize,
        payload: &[u8],
        start: i32,
        pixels: Pixels,
        now_ms: u32,
        wire: &mut dyn Wire,
    ) {
        let Some(kind) = self.target_settings(target).map(|t| t.kind) else {
            return;
        };
        self.sync_address(target, now_ms);
        let Some(ip) = self.targets.get(target).and_then(|t| t.ip) else {
            return;
        };
        if kind == TargetKind::Govee {
            let to = SocketAddrV4::new(ip, govee::CONTROL_PORT);
            self.govee_send(target, payload, to, now_ms, wire);
            return;
        }
        let to = SocketAddrV4::new(ip, ddp::PORT);
        let per = pixels.bytes_per_led();
        let base = num::count(usize::try_from(start).unwrap_or(0).saturating_mul(per));
        let step = ddp::MAX_DATA - ddp::MAX_DATA % per;
        self.sequence = self.sequence % 15 + 1;
        let mut packet = [0; ddp::HEADER_LEN + ddp::MAX_DATA];
        let chunks = payload.chunks(step);
        let last = chunks.len().saturating_sub(1);
        for (n, chunk) in chunks.enumerate() {
            let offset = base.saturating_add(num::count(n * step));
            let length = u16::try_from(chunk.len()).unwrap_or(0);
            let header = ddp::header(self.sequence, pixels, offset, length, n == last);
            let used = ddp::HEADER_LEN + chunk.len();
            let (head, data) = packet.split_at_mut(ddp::HEADER_LEN);
            head.copy_from_slice(&header);
            if let Some(data) = data.get_mut(..chunk.len()) {
                data.copy_from_slice(chunk);
            }
            // out of buffers: this frame is dropped
            if !packet.get(..used).is_some_and(|p| wire.send(to, p)) {
                self.send_failed();
                break;
            }
        }
    }

    /// A target the finder or the markers have taken over, or one that stops; true when it streams the picture.
    fn takeover(&mut self, i: usize, now: Now, wire: &mut dyn Wire) -> bool {
        let now_ms = now.ms;
        let Some(settings) = self.target_settings(i) else {
            return false;
        };
        let enabled = settings.enabled && !settings.host.is_empty() && settings.count > 0;
        let (kind, turn_on, brightness) = (settings.kind, settings.turn_on, settings.brightness);
        let Some(t) = self.targets.get(i) else {
            return false;
        };
        let changed = settings.host != t.host || kind != t.kind;
        let marking = t.mark.until_ms.is_some_and(|until| signed_until(until, now_ms) > 0);
        // (a switched-off target can still be lit by the finder or markers)
        let held = t.finder.active || t.finder.end_pending || marking;
        if t.prepared && (changed || (!enabled && !held)) {
            self.release(i, false, now_ms, wire);
        }
        let Some(t) = self.targets.get_mut(i) else {
            return false;
        };
        if t.held_for_finder {
            return false; // nothing starts while the finder reads the WLED
        }
        if t.finder.end_pending {
            self.finish_finder(i, now_ms, wire);
            return false;
        }
        if t.finder.active {
            if now_ms.wrapping_sub(t.finder.last_command_ms) > super::session::FINDER_WATCHDOG_MS {
                self.finder_end();
                return false;
            }
            if kind == TargetKind::Govee {
                // a Govee light is switched on and into streaming first
                if !t.prepared {
                    self.prepare(i, true, 60);
                }
                if !self.govee_ready(i) {
                    return false;
                }
            }
            let due = self
                .targets
                .get(i)
                .is_some_and(|t| t.finder.dirty || now_ms.wrapping_sub(t.finder.last_send_ms) > 150);
            if due {
                self.send_finder_frame(i, now_ms, wire);
            }
            return false;
        }
        if t.mark.until_ms.is_some() && !marking {
            t.mark.until_ms = None;
            t.state.shown_valid = false; // expired: the picture takes over again
        }
        if marking {
            let due = t.mark.dirty || now_ms.wrapping_sub(t.mark.last_send_ms) > 200;
            if !t.prepared {
                self.prepare(i, turn_on, brightness);
            }
            // (the markers stay due and go out once a light is ready)
            if due && (kind != TargetKind::Govee || self.govee_ready(i)) {
                self.send_mark_frame(i, now_ms, wire);
            }
            return false;
        }
        enabled
    }

    /// A Govee light's frames switch it on: nothing may be sent until its state from before has been read.
    pub(super) fn govee_ready(&self, target: usize) -> bool {
        self.targets.get(target).is_some_and(|t| t.prepared && t.govee_ready)
    }

    /// The picture every target shows in this tick: slid, filtered, predicted or as it is, then flash-limited.
    fn picture(&mut self, now: Now, fresh: bool) -> (Picture, Option<bool>, bool) {
        let look = self.config.settings.look.clone();
        let motion = look.motion;
        let mut slid = None;
        let mut picture = self.input.adjusted;
        if motion > 0 {
            if !self.input.motion.is_empty() {
                let delay = num::whole_ms(self.input.motion.delay_ms(motion));
                let (at, settled) = self.input.motion.at(now.ms.wrapping_sub(delay));
                (picture, slid) = (at, Some(settled));
            }
        } else if look.adaptive > 0 && fresh {
            // one filtered picture for every target, once per tick (motion smoothing wins when both are set)
            let dt = if self.input.smoother.is_valid() {
                num::micros_to_ms(now.us.wrapping_sub(self.smoother_us))
            } else {
                0.0
            };
            self.smoother_us = now.us;
            let (at, settled) = self.input.smoother.step(&self.input.adjusted, dt, look.adaptive);
            (picture, slid) = (at, Some(settled));
        } else if look.predict && fresh {
            // what the box sends next, worked out from its own smoothing: the same steps as for every packet follow
            let (mut raw, settled) = self.input.predict.at(now.ms, look.boost);
            super::input::BoxInput::levels(&mut raw, &self.config.settings);
            picture = self.input.look(&raw, &self.config.settings);
            slid = Some(settled);
        }
        if look.adaptive <= 0 || motion > 0 || !fresh {
            self.input.smoother.invalidate(); // it starts afresh from the next picture
        }
        let mut settled = true;
        if look.flash_limit > 0 && fresh {
            // last, so nothing undoes it
            let dt = if self.flash.is_valid() {
                num::micros_to_ms(now.us.wrapping_sub(self.flash_us))
            } else {
                0.0
            };
            self.flash_us = now.us;
            let (limited, done) = self.flash.step(&picture, dt, timing::flash_rate(look.flash_limit));
            (picture, settled) = (limited, done);
        } else {
            self.flash.reset();
        }
        (picture, slid, settled)
    }

    /// Fades, TV off and pauses; false when the target does not stream in this pass.
    fn keep_streaming(&mut self, i: usize, testing: bool, pass: &Pass, wire: &mut dyn Wire) -> bool {
        let now_ms = pass.now.ms;
        let settings = &self.config.settings;
        let fade_ms = settings.look.fade_ms;
        let fade_time = u32::try_from(fade_ms).unwrap_or(0);
        let (enabled, tv_mode) = (settings.enabled, settings.tv_mode);
        let updating = self.updating;
        let Some(t) = self.targets.get_mut(i) else {
            return false;
        };
        let elapsed = now_ms.wrapping_sub(t.fade_start_ms);
        if !pass.fresh && !testing {
            // the box quiet, paused or the TV off: give this WLED back, after fading what it shows to black (not while
            // an update is starting: that hands back at once)
            let can_fade = fade_ms > 0 && t.prepared && !updating && !t.last.is_empty();
            if can_fade && t.fade != timing::Fade::Out {
                t.fade_from = timing::fade_gain(t.fade, elapsed, fade_ms, t.fade_from);
                t.fade = timing::Fade::Out;
                t.fade_start_ms = now_ms;
            }
            if !can_fade || now_ms.wrapping_sub(t.fade_start_ms) >= fade_time {
                t.fade = timing::Fade::None;
                if t.prepared {
                    let off = enabled && pass.tv_hold && tv_mode == TvMode::Off;
                    self.release(i, off, now_ms, wire);
                } else if t.off_by_tv && enabled && pass.tv_hold && tv_mode == TvMode::HandBack {
                    self.hand_back_after_off(i); // switched off earlier; the setting now says hand back
                }
                return false;
            }
        } else if t.fade == timing::Fade::Out {
            // the picture came back during a fade out: fade back in from where it got to
            t.fade_from = timing::fade_gain(timing::Fade::Out, elapsed, fade_ms, t.fade_from);
            t.fade = timing::Fade::In;
            t.fade_start_ms = now_ms;
        }
        true
    }

    /// One target's colours for this tick: mixed, eased, finished, faded and packed into `payload`.
    fn colours(&mut self, i: usize, testing: bool, pass: &mut Pass, payload: &mut Vec<u8>) -> Option<(usize, Pixels)> {
        let rainbow = testing.then(|| self.input.look(&rainbow(), &self.config.settings));
        let s = &self.config.settings;
        let settings = s.targets.get(i)?;
        let table = self.config.tables.get(i)?;
        let count = usize::try_from(settings.count).ok()?;
        if count == 0 || table.len() != count {
            return None;
        }
        let t = self.targets.get_mut(i)?;
        if t.buffers.grow(count) {
            t.forget_output();
        }
        let generation = self.config.generation;
        if t.smooth.is_none_or(|(g, _)| g != generation) {
            t.smooth = Some((generation, mix::smooth_info(table, s.look.smooth_out)));
        }
        let finishing = FinishParams {
            deadband: s.look.deadband,
            black_cut: s.look.black_cut,
            dither: s.look.dither,
        };
        if t.buffers.set_finishing(finishing.active(), count) || !finishing.active() {
            t.state.forget_finish();
        }
        let span = (settings.span_first >= 0).then_some((settings.span_first, settings.span_last));
        let scratch = if settings.blur > 0 {
            mix::blur_scratch_len(count, span)
        } else {
            0
        };
        if self.blur_scratch.len() < scratch {
            self.blur_scratch.resize(scratch, [0; 3]);
        }
        let pixels = if settings.white_min { Pixels::Rgbw } else { Pixels::Rgb };
        let params = TargetParams {
            table,
            single: (settings.layout == LayoutType::Single).then(|| {
                let mode = single::Mode::from_index(settings.single).unwrap_or_default();
                (single::zone_mask(settings.single_zones), mode)
            }),
            zones: rainbow.as_ref().unwrap_or(&pass.picture),
            generation,
            smooth: t.smooth.map(|(_, info)| info)?,
            vivid: settings.vivid,
            saturation: settings.saturation,
            white: settings.white,
            linear_light: settings.linear_light.then_some(&self.linear),
            blur: settings.blur,
            span,
            dark_outside: settings.dark_outside,
            trim: settings.trim,
            testing,
            slid: pass.slid,
            smoothing: s.look.smoothing,
            dt_ms: num::micros_to_ms(pass.now.us.wrapping_sub(t.smooth_us)),
            reference_ms: SMOOTH_REFERENCE_MS,
            finish: finishing,
            pixels,
        };
        payload.resize(count * pixels.bytes_per_led(), 0);
        let mut buffers = t.buffers.tick(count, &mut self.blur_scratch)?;
        let (length, _) = output::tick(&params, &mut t.state, &mut buffers, payload);
        if !pass.flash_settled {
            t.state.converged = false; // Limit flashes is still catching up
        }
        if t.fade != timing::Fade::None {
            // the bytes that go out, so the fade is exact whatever the smoothing does
            let fade_ms = s.look.fade_ms;
            let elapsed = pass.now.ms.wrapping_sub(t.fade_start_ms);
            let gain = timing::fade_gain(t.fade, elapsed, fade_ms, t.fade_from);
            if t.fade == timing::Fade::In && elapsed >= u32::try_from(fade_ms).unwrap_or(0) {
                t.fade = timing::Fade::None;
            }
            if gain < 1.0 {
                for byte in payload.iter_mut() {
                    *byte = num::scaled(*byte, gain);
                }
            }
            if t.fade != timing::Fade::None {
                t.state.converged = false; // keep ticking until the fade is over
            }
        }
        t.computed = Some(generation);
        t.smooth_us = pass.now.us;
        Some((length, pixels))
    }

    fn stream(&mut self, i: usize, pass: &mut Pass, payload: &mut Vec<u8>, wire: &mut dyn Wire) {
        let now_ms = pass.now.ms;
        let Some(t) = self.targets.get_mut(i) else {
            return;
        };
        let testing = t.test_until_ms.is_some_and(|until| signed_until(until, now_ms) > 0);
        if !testing {
            t.test_until_ms = None;
        }
        if !self.keep_streaming(i, testing, pass, wire) {
            return;
        }
        let fade_ms = self.config.settings.look.fade_ms;
        let Some((kind, start, turn_on, brightness)) = self
            .target_settings(i)
            .map(|s| (s.kind, s.start, s.turn_on, s.brightness))
        else {
            return;
        };
        if self.targets.get(i).is_some_and(|t| !t.prepared) {
            self.prepare(i, turn_on, brightness);
            if let Some(t) = self.targets.get_mut(i) {
                // a new stream fades in from black
                t.fade = if fade_ms > 0 {
                    timing::Fade::In
                } else {
                    timing::Fade::None
                };
                t.fade_from = 0.0;
                t.fade_start_ms = now_ms;
            }
        }
        let govee = kind == TargetKind::Govee;
        let ready = self.govee_ready(i);
        let Some(t) = self.targets.get_mut(i) else {
            return;
        };
        if testing != t.was_testing {
            t.was_testing = testing;
            t.state.converged = false;
        }
        // until its turn comes a Govee light's colours are not even mixed; the next frame is from that moment's picture
        let waiting = govee && !t.last.is_empty() && !testing && now_ms.wrapping_sub(t.last_send_ms) < GOVEE_GAP_MS;
        if (govee && !ready) || waiting {
            pass.all_converged = false;
            return;
        }
        let Some((length, pixels)) = self.colours(i, testing, pass, payload) else {
            return;
        };
        let rgbw = pixels == Pixels::Rgbw;
        let Some(frame) = payload.get(..length) else {
            return;
        };
        let Some(t) = self.targets.get(i) else {
            return;
        };
        if !t.state.converged {
            pass.all_converged = false;
        }
        let same = start == t.last_start && rgbw == t.last_rgbw && frame == t.last;
        let since = now_ms.wrapping_sub(t.last_send_ms);
        // a Govee light is not flooded: the newest colours go out on the next tick
        if !same && govee && !t.last.is_empty() && since < GOVEE_GAP_MS {
            pass.all_converged = false;
            return;
        }
        if same && since < KEEPALIVE_MS {
            if let Some(perf) = &mut self.perf {
                perf.skip();
            }
            return;
        }
        let sending = wire.micros();
        self.send(i, frame, start, pixels, now_ms, wire);
        pass.send_us = pass.send_us.wrapping_add(wire.micros().wrapping_sub(sending));
        pass.sent = true;
        let (frames, read_us) = (self.input.frames, self.input.last_frame_us);
        let Some(t) = self.targets.get_mut(i) else {
            return;
        };
        if t.delay.frame != frames {
            // the first packet that carries the newest box frame to this target
            t.delay.frame = frames;
            t.delay.age(pass.now.us.wrapping_sub(read_us));
        }
        frame.clone_into(&mut t.last);
        t.last_start = start;
        t.last_rgbw = rgbw;
        t.last_send_ms = now_ms;
    }

    /// Sends what each target shows again, so a WLED stays in realtime mode.
    fn keep_alive(&mut self, streaming: [bool; MAX_TARGETS], now_ms: u32, wire: &mut dyn Wire) {
        for (i, _) in streaming.iter().enumerate().filter(|&(_, &s)| s) {
            let Some(t) = self.targets.get_mut(i) else {
                continue;
            };
            if t.last.is_empty() || now_ms.wrapping_sub(t.last_send_ms) < KEEPALIVE_MS {
                continue;
            }
            t.last_send_ms = now_ms;
            let (frame, start) = (std::mem::take(&mut t.last), t.last_start);
            let pixels = if t.last_rgbw { Pixels::Rgbw } else { Pixels::Rgb };
            self.send(i, &frame, start, pixels, now_ms, wire);
            if let Some(t) = self.targets.get_mut(i) {
                t.last = frame;
            }
        }
    }

    /// Call after the datagrams that arrived, and again after [`Relay::wait_hint_ms`].
    pub fn step(&mut self, now: Now, wire: &mut dyn Wire) {
        let now_ms = now.ms;
        if self.hold.stopping || self.hold.offline {
            self.wait_hint_ms = 20;
            return;
        }
        if std::mem::take(&mut self.arrived) {
            self.new_picture = true;
            for t in &mut self.targets {
                t.state.converged = false;
            }
        }
        if std::mem::take(&mut self.input.cut_pending) {
            // snap on scene cuts: no easing into the new picture
            for t in &mut self.targets {
                t.state.shown_valid = false;
            }
        }
        self.wait_hint_ms = 10;
        let used = self.targets_used();
        // targets that no longer exist: hand their WLED back and free their memory
        for i in used..MAX_TARGETS {
            if self.targets.get(i).is_some_and(|t| t.prepared) {
                self.release(i, false, now_ms, wire);
            }
            if self.finder_target == Some(i) {
                self.finder_target = None;
            }
            if let Some(t) = self.targets.get_mut(i) {
                t.forget_removed();
            }
        }
        if now_ms.wrapping_sub(self.house_ms) >= 1000 {
            self.house_ms = now_ms;
            self.housekeeping(now_ms);
        }
        let mut streaming = [false; MAX_TARGETS];
        for (i, streams) in streaming.iter_mut().enumerate().take(used) {
            *streams = self.takeover(i, now, wire);
        }
        if !streaming.contains(&true) {
            return;
        }

        let s = &self.config.settings;
        let tv_off = self.tv_off(now_ms, STALE_MS);
        // paused is as if the box were silent; so is "the TV is off" unless that was set to do nothing
        let tv_hold = tv_off && s.tv_mode != TvMode::Nothing;
        let fresh = s.enabled
            && self.input.have
            && now_ms.wrapping_sub(self.input.last_frame_ms) < STALE_MS
            && !tv_hold
            && !self.updating;
        let tick_ms = 1000 / u32::try_from(s.look.fps).ok().filter(|&f| f > 0).unwrap_or(30);
        let since = now_ms.wrapping_sub(self.last_tick_ms);
        let generation = self.config.generation;
        // a target that has to stop or is fading needs a tick too, even while the picture stands still
        let behind = self.targets.iter().zip(streaming).any(|(t, streams)| {
            streams
                && (!t.state.converged
                    || !t.state.shown_valid
                    || t.computed != Some(generation)
                    || (!fresh && t.prepared)
                    || t.fade != timing::Fade::None)
        });
        let event_due = self.new_picture && since >= MIN_GAP_MS;
        let tick_due = since >= tick_ms && behind;
        if !event_due && !tick_due {
            self.keep_alive(streaming, now_ms, wire);
            if self.new_picture {
                self.wait_hint_ms = MIN_GAP_MS.saturating_sub(since).max(1);
            } else if behind {
                self.wait_hint_ms = tick_ms.saturating_sub(since).max(1);
            }
            return;
        }
        self.last_tick_ms = now_ms;
        self.new_picture = false;

        let started = wire.micros();
        let (picture, slid, flash_settled) = self.picture(now, fresh);
        let mut pass = Pass {
            now,
            fresh,
            tv_hold,
            picture,
            slid,
            flash_settled,
            all_converged: true,
            send_us: 0,
            sent: false,
        };
        let mut payload = std::mem::take(&mut self.payload);
        for (i, _) in streaming.iter().enumerate().filter(|&(_, &s)| s) {
            self.stream(i, &mut pass, &mut payload, wire);
        }
        self.payload = payload;
        if pass.sent
            && let Some(perf) = &mut self.perf
        {
            let done = wire.micros();
            let work = done.wrapping_sub(started);
            perf.output(work, pass.send_us, self.input.frames, self.input.last_frame_us, done);
        }
        if !pass.all_converged {
            self.wait_hint_ms = tick_ms;
        }
    }

    /// The picture has been black for the configured time (frames still arriving within `recent_ms`).
    pub(super) fn tv_off(&self, now_ms: u32, recent_ms: u32) -> bool {
        let delay = u32::try_from(self.config.settings.tv_seconds)
            .unwrap_or(0)
            .saturating_mul(1000);
        self.input.have
            && now_ms.wrapping_sub(self.input.last_frame_ms) < recent_ms
            && self.input.black.is_off(now_ms, delay)
    }
}
