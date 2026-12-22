//! What the setup page does with the lights itself: the LED finder, marker blocks, lighting a picture zone and the
//! rainbow test pattern. Also handing everything back before a restart.

use fwb_core::ddp::Pixels;
use fwb_core::frame::ZONES;
use fwb_core::govee::MAX_SEGMENTS;
use fwb_core::layout;

use super::jobs::{Kind, Values};
use super::target::{Finder, MarkBlock};
use super::{Relay, signed_until};
use crate::net::Wire;
use crate::settings::{LayoutType, MAX_LEDS, MAX_TARGETS, TargetKind};
use crate::wled::WledInfo;

/// The finder's page gone silent: the session ends.
pub(super) const FINDER_WATCHDOG_MS: u32 = 30_000;
/// Most LEDs the finder lights.
const FINDER_MAX_LEDS: i32 = 2000;
/// Marker blocks at once.
const MARKS: usize = 8;

/// What a finder session needs before it can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinderTarget {
    /// A WLED to be asked first.
    Wled {
        /// Its address.
        host: String,
    },
    /// A Govee light: the session opens at once.
    Govee,
}

impl Relay {
    /// Which kind of light the finder would light on `target`.
    ///
    /// # Errors
    ///
    /// Says what is missing.
    pub fn finder_target(&self, target: usize) -> Result<FinderTarget, String> {
        let Some(settings) = self.config.settings.targets.get(target) else {
            return Err("There is no such target.".to_owned());
        };
        if settings.kind == TargetKind::Govee {
            return Ok(FinderTarget::Govee);
        }
        if settings.host.is_empty() {
            return Err("Set the WLED address first (on the setup page).".to_owned());
        }
        Ok(FinderTarget::Wled {
            host: settings.host.clone(),
        })
    }

    /// The finder is about to read the WLED on `target`: the relay starts nothing there until the session opens or
    /// the hold is lifted, so a stream cannot switch it on while it is read.
    pub fn finder_hold(&mut self, target: usize, hold: bool) {
        if let Some(t) = self.targets.get_mut(target) {
            t.held_for_finder = hold;
        }
    }

    /// Ends the session on another target.
    fn end_other_session(&mut self, target: usize) {
        if let Some(other) = self.finder_target.filter(|&o| o != target)
            && let Some(t) = self.targets.get_mut(other)
            && t.finder.active
        {
            t.finder.active = false;
            t.finder.end_pending = true;
        }
    }

    fn open_session(&mut self, target: usize, total: usize, before: Option<(bool, i32)>, now_ms: u32) {
        self.end_other_session(target);
        if let Some(t) = self.targets.get_mut(target) {
            t.finder = Finder {
                active: true,
                total,
                dirty: true,
                last_command_ms: now_ms,
                before,
                ..Finder::default()
            };
            t.test_until_ms = None;
            self.finder_target = Some(target);
        }
    }

    /// Starts the finder on a Govee light: its segments are lit (the relay switches it on and hands it back).
    ///
    /// # Errors
    ///
    /// Says what is missing.
    pub fn finder_begin_govee(&mut self, target: usize, now_ms: u32) -> Result<usize, String> {
        let Some(settings) = self.config.settings.targets.get(target) else {
            return Err("There is no such target.".to_owned());
        };
        if settings.host.is_empty() {
            return Err("Set the light's IP address first (on the setup page).".to_owned());
        }
        if crate::apply::address(&settings.host).is_none() {
            return Err("A Govee light is addressed by its IP address, for example 192.168.1.60.".to_owned());
        }
        let Some(segments) = usize::try_from(settings.count).ok().filter(|&s| s >= 1) else {
            return Err("Set the number of segments first.".to_owned());
        };
        let segments = segments.min(MAX_SEGMENTS);
        self.open_session(target, segments, None, now_ms);
        Ok(segments)
    }

    /// Starts the finder on a WLED that has answered (and been switched on at full brightness by the caller). Returns
    /// the LEDs it can light.
    pub fn finder_begin_wled(&mut self, target: usize, host: &str, info: &WledInfo, now_ms: u32) -> usize {
        let total = usize::try_from(info.leds.clamp(0, FINDER_MAX_LEDS)).unwrap_or(0);
        // What to hand back when the finder ends. A WLED being streamed to reads as the stream left it: its state from
        // before the stream is the one to keep.
        let streamed = self
            .targets
            .get(target)
            .filter(|t| t.prepared && t.kind == TargetKind::Wled && t.host == host)
            .and_then(|t| t.before.as_ref())
            .filter(|b| b.host == host)
            .map(|b| (b.on, b.brightness));
        self.open_session(target, total, streamed.or(info.state), now_ms);
        self.finder_hold(target, false);
        if let Some(t) = self.targets.get_mut(target) {
            t.wled_ok = true;
            t.wled_leds = info.leds;
            info.name.clone_into(&mut t.wled_name);
        }
        total
    }

    /// Lights LEDs `start..start + count` white, or (alternate) all of them red and blue in turn.
    pub fn finder_light(&mut self, start: i32, count: i32, alternate: bool, now_ms: u32) {
        let Some(t) = self.finder_target.and_then(|i| self.targets.get_mut(i)) else {
            return;
        };
        if !t.finder.active {
            return;
        }
        t.finder.start = start.max(0);
        t.finder.count = count.max(0);
        t.finder.alternate = alternate;
        t.finder.dirty = true;
        t.finder.last_command_ms = now_ms;
    }

    /// Ends the finder; the relay loop does the work.
    pub fn finder_end(&mut self) {
        let Some(t) = self.finder_target.and_then(|i| self.targets.get_mut(i)) else {
            return;
        };
        if t.finder.active {
            t.finder.active = false;
            t.finder.end_pending = true;
        }
    }

    pub(super) fn finish_finder(&mut self, i: usize, now_ms: u32, wire: &mut dyn Wire) {
        let (host, kind) = self
            .config
            .settings
            .targets
            .get(i)
            .map_or_default(|t| (t.host.clone(), t.kind));
        let govee = kind == TargetKind::Govee;
        let ready = self.govee_ready(i);
        let Some(t) = self.targets.get_mut(i) else {
            return;
        };
        let (before, total) = (t.finder.before, t.finder.total);
        t.finder.end_pending = false;
        if self.finder_target == Some(i) {
            self.finder_target = None;
        }
        // switch off what was lit (a Govee light only once it streams: an earlier frame would switch it on)
        if total > 0 && (!govee || ready) {
            self.send(i, &vec![0; total * 3], 0, Pixels::Rgb, now_ms, wire);
        }
        if govee {
            // handed back like at the end of a stream (the picture prepares it again if it is still on)
            if self.targets.get(i).is_some_and(|t| t.prepared) {
                self.release(i, false, now_ms, wire);
            }
            if let Some(t) = self.targets.get_mut(i) {
                t.forget_output();
            }
            return;
        }
        // (another target still streaming to this WLED hands it back when it stops)
        if !host.is_empty() && self.sharing(i, &host).is_none() {
            self.post(
                i,
                host,
                Kind::RestoreWled {
                    restore: true,
                    force_off: false,
                    values: Values::Given(before),
                },
            );
        }
        if let Some(t) = self.targets.get_mut(i) {
            t.prepared = false;
            t.forget_output();
        }
    }

    pub(super) fn send_finder_frame(&mut self, i: usize, now_ms: u32, wire: &mut dyn Wire) {
        let Some(t) = self.targets.get_mut(i) else {
            return;
        };
        let f = &mut t.finder;
        f.dirty = false;
        f.last_send_ms = now_ms;
        let (total, start, count, alternate) = (f.total, f.start, f.count, f.alternate);
        t.last.clear();
        if total == 0 {
            return;
        }
        let mut payload = vec![0_u8; total * 3];
        let (leds, _) = payload.as_chunks_mut::<3>();
        let start = usize::try_from(start).unwrap_or(0);
        let end = start.saturating_add(usize::try_from(count).unwrap_or(0));
        for (q, led) in leds.iter_mut().enumerate() {
            if alternate {
                // every LED or segment in turn red and blue: where each one starts and ends
                *led = if q % 2 == 0 { [255, 0, 0] } else { [0, 0, 255] };
            } else if (start..end).contains(&q) {
                *led = [255; 3];
            }
        }
        self.send(i, &payload, 0, Pixels::Rgb, now_ms, wire);
    }

    pub(super) fn send_mark_frame(&mut self, i: usize, now_ms: u32, wire: &mut dyn Wire) {
        let Some((start, count, white_min)) = self
            .config
            .settings
            .targets
            .get(i)
            .map(|s| (s.start, s.count, s.white_min))
        else {
            return;
        };
        let Some(t) = self.targets.get_mut(i) else {
            return;
        };
        t.mark.dirty = false;
        t.mark.last_send_ms = now_ms;
        t.last.clear();
        if !(1..=MAX_LEDS).contains(&count) {
            return;
        }
        let Ok(count) = usize::try_from(count) else {
            return;
        };
        let pixels = if white_min { Pixels::Rgbw } else { Pixels::Rgb };
        // the whole run dark, only the markers lit
        let mut payload = vec![0_u8; count * pixels.bytes_per_led()];
        for block in &t.mark.blocks {
            for q in block.start..block.start.saturating_add(block.count) {
                let led = usize::try_from(q.saturating_sub(start))
                    .ok()
                    .filter(|&i| q >= start && i < count)
                    .and_then(|i| {
                        payload
                            .chunks_exact_mut(pixels.bytes_per_led())
                            .nth(i)
                            .and_then(|led| led.first_chunk_mut::<3>())
                    });
                if let Some(led) = led {
                    *led = block.colour;
                }
            }
        }
        self.send(i, &payload, start, pixels, now_ms, wire);
    }

    /// Shows the rainbow on one target or (None) all of them for `seconds`; 0 ends it.
    pub fn test_pattern(&mut self, target: Option<usize>, seconds: u32, now_ms: u32) {
        for i in 0..self.config.settings.targets.len().min(MAX_TARGETS) {
            if target.is_some_and(|only| only != i) {
                continue;
            }
            if let Some(t) = self.targets.get_mut(i) {
                t.test_until_ms = (seconds > 0).then(|| now_ms.wrapping_add(seconds.saturating_mul(1000)));
                if seconds == 0 {
                    t.state.shown_valid = false;
                }
            }
        }
    }

    /// Lights marker blocks on a target for `seconds` (0 or none: clears them). The finder owns the LEDs while it runs.
    pub fn mark(&mut self, target: usize, blocks: &[MarkBlock], seconds: u32, now_ms: u32) {
        if target >= self.config.settings.targets.len() {
            return;
        }
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        if t.finder.active {
            return;
        }
        if seconds == 0 || blocks.is_empty() {
            if t.mark.until_ms.take().is_some() {
                t.state.shown_valid = false;
            }
            return;
        }
        t.mark.blocks = blocks.iter().take(MARKS).copied().collect();
        t.mark.until_ms = Some(now_ms.wrapping_add(seconds.saturating_mul(1000)));
        t.mark.dirty = true; // a running test pattern resumes by itself when the markers expire
    }

    /// Lights, in white on every enabled WLED target, the LEDs that follow `zone` of the picture for `seconds` (0
    /// clears). Returns the LEDs lit per target; a Govee light and a single-colour light are left alone.
    pub fn zone_mark(&mut self, zone: u8, seconds: u32, now_ms: u32) -> [usize; MAX_TARGETS] {
        let mut lit = [0; MAX_TARGETS];
        if usize::from(zone) >= ZONES {
            return lit;
        }
        for (i, count) in lit.iter_mut().enumerate() {
            let Some(settings) = self.config.settings.targets.get(i) else {
                break;
            };
            let table = self.config.tables.get(i).map_or(&[][..], Vec::as_slice);
            if settings.kind != TargetKind::Wled
                || !settings.enabled
                || settings.layout == LayoutType::Single
                || table.is_empty()
                || usize::try_from(settings.count) != Ok(table.len())
            {
                continue;
            }
            let mut runs = [(0, 0); MARKS];
            let found = if seconds > 0 {
                layout::zone_runs(table, zone, &mut runs)
            } else {
                0
            };
            let start = settings.start;
            let blocks: Vec<MarkBlock> = runs
                .iter()
                .take(found)
                .map(|&(first, length)| MarkBlock {
                    start: start.saturating_add(i32::try_from(first).unwrap_or(0)),
                    count: i32::try_from(length).unwrap_or(0),
                    colour: [255; 3],
                })
                .collect();
            *count = runs.iter().take(found).map(|r| r.1).sum();
            // no run (or 0 seconds) clears what this target was showing
            self.mark(i, &blocks, seconds, now_ms);
        }
        lit
    }

    /// Markers or the test pattern, on any target.
    pub(super) fn showing(&self, now_ms: u32) -> (bool, bool, bool) {
        let active = |until: Option<u32>| until.is_some_and(|u| signed_until(u, now_ms) > 0);
        let mut found = (false, false, false);
        for t in &self.targets {
            found.0 |= t.finder.active;
            found.1 |= active(t.mark.until_ms);
            found.2 |= active(t.test_until_ms);
        }
        found
    }

    /// Before a restart: hands every target back as when the stream stops, and starts nothing again: the loop goes on
    /// running while the caller waits for the jobs, and would take the lights over once more.
    pub fn stop_all(&mut self, now_ms: u32, wire: &mut dyn Wire) {
        self.hold.stopping = true;
        for i in 0..MAX_TARGETS {
            if self
                .targets
                .get(i)
                .is_some_and(|t| t.finder.active || t.finder.end_pending)
            {
                self.finish_finder(i, now_ms, wire); // put back like at the end of the finder
            }
            if self.targets.get(i).is_some_and(|t| t.prepared) {
                self.release(i, false, now_ms, wire); // (two targets on one WLED: the last hands it back)
            }
        }
    }
}
