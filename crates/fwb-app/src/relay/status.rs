//! What the relay reports: the status, the box's zones, the lights as last sent, and the diagnostics file.

use fwb_core::delay::wled_show_ms;
use fwb_core::speed::MIN_EVENTS;
use serde_json::{Map, Value, json};

use super::input::{Odd, WINDOW_MS, WINDOWS};
use super::{Relay, target::Target};
use crate::json::{hex, number};
use crate::num;
use crate::settings::{MAX_TARGETS, Target as Settings, TargetKind, TvMode};

/// Frames older than this: the status says the box is not there.
const STATUS_STALE_MS: u32 = 2500;
/// Colours per target in the live view.
const SAMPLES: usize = 120;

/// What Home Assistant is told about the relay.
#[derive(Clone, Debug)]
pub(crate) struct Summary {
    pub(crate) state: &'static str,
    pub(crate) box_fps: f32,
    pub(crate) box_problem: bool,
    pub(crate) tv_off: bool,
    /// Datagrams on the box's port that could not be read.
    pub(crate) frames_odd: u32,
    /// Every usable target's WLED answered.
    pub(crate) wled_ok: bool,
    pub(crate) wled_leds: i32,
    pub(crate) targets_ok: [bool; MAX_TARGETS],
}

/// Cut to one decimal, half rounding up, as the C++ firmware did.
fn tenth(value: f32) -> Value {
    number((value * 10.0 + 0.5).floor() / 10.0)
}

/// An age in milliseconds, or -1.
fn ago(at: Option<u32>, now_ms: u32) -> Value {
    at.map_or(json!(-1), |at| json!(now_ms.wrapping_sub(at)))
}

impl Relay {
    fn fresh_for_status(&self, now_ms: u32) -> bool {
        self.input.have && now_ms.wrapping_sub(self.input.last_frame_ms) < STATUS_STALE_MS
    }

    /// Readable frames stopped but something else arrives: the box probably changed what it sends.
    fn box_problem(&self, now_ms: u32) -> bool {
        !self.fresh_for_status(now_ms)
            && self
                .input
                .last_odd_ms
                .is_some_and(|at| now_ms.wrapping_sub(at) < super::step::STALE_MS)
    }

    /// Frames a second from the box.
    fn box_fps(&self, now_ms: u32) -> f32 {
        if self.fresh_for_status(now_ms) && self.input.interval_ms > 0.0 {
            1000.0 / self.input.interval_ms
        } else {
            0.0
        }
    }

    /// A target that could be streamed to.
    fn usable(t: &Settings) -> bool {
        t.enabled && !t.host.is_empty() && t.count > 0
    }

    /// What the relay is doing, in words.
    #[must_use]
    pub fn state(&self, now_ms: u32) -> &'static str {
        let settings = &self.config.settings;
        let (finding, marking, testing) = self.showing(now_ms);
        let tv_off = self.fresh_for_status(now_ms) && self.tv_off(now_ms, STATUS_STALE_MS);
        if self.updating {
            "updating firmware"
        } else if finding {
            "calibrating"
        } else if marking {
            "showing markers"
        } else if testing {
            "showing test pattern"
        } else if !settings.targets.iter().any(Self::usable) {
            "needs setup"
        } else if !settings.enabled {
            "paused"
        } else if !self.fresh_for_status(now_ms) {
            if self.box_problem(now_ms) {
                "Sync Box frames not understood"
            } else {
                "waiting for the Sync Box"
            }
        } else if tv_off && settings.tv_mode != TvMode::Nothing {
            "TV off"
        } else {
            "relaying"
        }
    }

    fn network_json(&self, now_ms: u32) -> Value {
        let (mut seconds, mut packets, mut bursts, mut lost) = (0.0, 0_u32, 0_u32, 0_u32);
        let mut gaps = [0_u32; 11];
        for (k, w) in self.input.windows.iter().enumerate() {
            // the windows of the last minute: a silent box leaves old ones behind
            let minute = num::count(WINDOWS) * WINDOW_MS;
            if w.packets == 0 || now_ms.wrapping_sub(w.start_ms) >= minute {
                continue;
            }
            packets += w.packets;
            bursts += w.bursts;
            lost += w.lost;
            for (total, gap) in gaps.iter_mut().zip(w.gaps) {
                *total += gap;
            }
            let span = if Some(k) == self.input.window {
                now_ms.wrapping_sub(w.start_ms)
            } else {
                WINDOW_MS
            };
            seconds += num::float(span) / 1000.0;
        }
        json!({ "seconds": tenth(seconds), "packets": packets, "bursts": bursts, "lost": lost, "hist": gaps })
    }

    /// The status in short.
    pub(crate) fn summary(&self, now_ms: u32) -> Summary {
        let fresh = self.fresh_for_status(now_ms);
        let usable = || {
            self.config
                .settings
                .targets
                .iter()
                .zip(&self.targets)
                .filter(|(s, _)| Self::usable(s))
        };
        Summary {
            state: self.state(now_ms),
            box_fps: self.box_fps(now_ms),
            box_problem: self.box_problem(now_ms),
            tv_off: fresh && self.tv_off(now_ms, STATUS_STALE_MS),
            frames_odd: self.input.new_layout.wrapping_add(self.input.unreadable),
            wled_ok: usable().next().is_some() && usable().all(|(_, t)| t.wled_ok),
            wled_leds: usable().fold(0, |sum, (_, t)| sum.saturating_add(t.wled_leds)),
            targets_ok: core::array::from_fn(|i| self.targets.get(i).is_some_and(|t| t.wled_ok)),
        }
    }

    /// The box's latest picture and how old it is.
    pub(crate) fn latest_zones(&self, now_ms: u32) -> Option<(fwb_core::frame::Zones, u32)> {
        self.input
            .have
            .then(|| (self.input.zones, now_ms.wrapping_sub(self.input.last_frame_ms)))
    }

    /// The status' "box" part.
    #[must_use]
    pub fn box_json(&self, now_ms: u32) -> Value {
        let i = &self.input;
        let fresh = self.fresh_for_status(now_ms);
        let speed = i.speed.result();
        let shown = i.speed.shown();
        let black = if fresh { i.black.black_for_ms(now_ms) / 1000 } else { 0 };
        json!({
            "fps": number(self.box_fps(now_ms)),
            "age": if i.have { json!(now_ms.wrapping_sub(i.last_frame_ms)) } else { json!(-1) },
            "sender": if i.have { i.sender.to_string() } else { String::new() },
            "host": self.config.settings.box_host,
            "ignored": {
                "n": i.ignored,
                "ip": if i.ignored > 0 { i.ignored_from.to_string() } else { String::new() },
                "agoMs": ago((i.ignored > 0).then_some(i.ignored_ms), now_ms),
            },
            "speed": {
                "pct": shown.unwrap_or(-1),
                "n": speed.estimates,
                "mixed": shown.is_none() && speed.estimates >= MIN_EVENTS,
                "agree": speed.peak,
                "changes": i.speed.events,
                "need": MIN_EVENTS,
            },
            "problem": self.box_problem(now_ms),
            "cuts": i.cuts,
            "net": self.network_json(now_ms),
            "tvOff": fresh && self.tv_off(now_ms, STATUS_STALE_MS),
            "blackS": black,
            "frames": { "understood": i.understood, "newLayout": i.new_layout, "unreadable": i.unreadable },
        })
    }

    fn delay_json(t: &Target, kind: TargetKind, now_ms: u32) -> Value {
        let mut delay = Map::new();
        if let Some((average, longest)) = t.delay.published {
            delay.insert("ageMs".to_owned(), tenth(average));
            delay.insert("ageMaxMs".to_owned(), tenth(longest));
        }
        let probes = t.delay.round_trips.summary();
        if probes.samples > 0 {
            delay.insert("probes".to_owned(), json!(probes.samples));
            delay.insert("lost".to_owned(), json!(probes.lost));
            let age = t
                .delay
                .answered_ms
                .map_or(json!(-1), |at| json!(now_ms.wrapping_sub(at) / 1000));
            delay.insert("probeAgeS".to_owned(), age);
            if let (Some(average), Some(min), Some(max)) = (probes.average_ms, probes.min_ms, probes.max_ms) {
                delay.insert("rttMs".to_owned(), tenth(average));
                delay.insert("rttMinMs".to_owned(), tenth(min));
                delay.insert("rttMaxMs".to_owned(), tenth(max));
            }
        }
        if kind == TargetKind::Wled {
            let leds = usize::try_from(t.wled_leds).unwrap_or(0);
            if let Some(show) = wled_show_ms(leds, num::signed(t.delay.wled_fps)) {
                delay.insert("showMs".to_owned(), tenth(show));
            }
            if t.delay.wled_fps > 0 {
                delay.insert("fps".to_owned(), json!(t.delay.wled_fps));
            }
        }
        Value::Object(delay)
    }

    /// The status' "targets" (with names and addresses).
    #[must_use]
    pub fn targets_json(&self, now_ms: u32) -> Vec<Value> {
        self.config
            .settings
            .targets
            .iter()
            .zip(&self.targets)
            .map(|(s, t)| {
                json!({
                    "name": s.name,
                    "kind": if s.kind == TargetKind::Govee { "govee" } else { "wled" },
                    "host": s.host,
                    "ip": t.ip.map_or_default(|ip| ip.to_string()),
                    "ipAge": t.ip.map_or(json!(-1), |_| json!(now_ms.wrapping_sub(t.resolved_ms) / 1000)),
                    "enabled": s.enabled,
                    "ok": t.wled_ok,
                    "leds": t.wled_leds,
                    "wledName": t.wled_name,
                    "lat": Self::delay_json(t, s.kind, now_ms),
                })
            })
            .collect()
    }

    /// The latest decoded picture.
    #[must_use]
    pub fn zones_json(&self, now_ms: u32) -> Value {
        if !self.input.have {
            return json!({ "age": null, "zones": null });
        }
        json!({ "age": now_ms.wrapping_sub(self.input.last_frame_ms), "zones": self.input.zones })
    }

    /// What each target shows now: the last frame sent, averaged down to at most 120 colours.
    #[must_use]
    pub fn leds_json(&self) -> Value {
        let targets: Vec<Value> = self
            .targets
            .iter()
            .take(self.config.settings.targets.len())
            .map(|t| {
                let per = if t.last_rgbw { 4 } else { 3 };
                let leds = if t.prepared { t.last.len() / per } else { 0 };
                let samples = leds.min(SAMPLES);
                let mut rgb = Vec::with_capacity(samples * 3);
                for k in 0..samples {
                    let (from, to) = (k * leds / samples, (k + 1) * leds / samples);
                    let mut sum = [0_u32; 3];
                    for led in t.last.chunks_exact(per).take(to).skip(from) {
                        // RGBW: the white LED adds to all three
                        let white = if per == 4 { led.get(3).copied().unwrap_or(0) } else { 0 };
                        for (total, &c) in sum.iter_mut().zip(led) {
                            *total += u32::from(c.saturating_add(white));
                        }
                    }
                    let n = num::count(to - from).max(1);
                    rgb.extend(sum.map(|total| u8::try_from(total / n).unwrap_or(255)));
                }
                json!({ "leds": leds, "rgb": hex(&rgb) })
            })
            .collect();
        json!({ "targets": targets })
    }

    fn sample_json(odd: &Odd, now_ms: u32) -> Value {
        json!({
            "ageMs": now_ms.wrapping_sub(odd.ms),
            "class": if odd.new_layout { "sync box framing, payload not understood" } else { "unreadable" },
            "len": odd.length,
            "checksumOk": odd.checksum_ok,
            "hex": hex(&odd.data),
        })
    }

    /// Counters and a few raw datagrams, for a bug report: colours and sizes only, nothing private.
    #[must_use]
    pub fn diagnostics_json(&self, now_ms: u32) -> Value {
        let i = &self.input;
        let samples: Vec<Value> = i.odd.iter().map(|odd| Self::sample_json(odd, now_ms)).collect();
        let mut relay = json!({
            "frames": {
                "understood": i.understood,
                "newLayout": i.new_layout,
                "unreadable": i.unreadable,
                "lastUnderstoodAgoMs": ago(i.have.then_some(i.last_frame_ms), now_ms),
                "lastOtherAgoMs": ago(i.last_odd_ms, now_ms),
            },
            "samples": samples,
        });
        if !i.good.is_empty()
            && let Some(relay) = relay.as_object_mut()
        {
            let good = json!({ "ageMs": now_ms.wrapping_sub(i.good_ms), "len": i.good.len(), "hex": hex(&i.good) });
            relay.insert("lastUnderstood".to_owned(), good);
        }
        relay
    }

    /// Frames a second from the box, for the status of the diagnostics file.
    #[must_use]
    pub fn box_fps_json(&self, now_ms: u32) -> Value {
        number(self.box_fps(now_ms))
    }
}
