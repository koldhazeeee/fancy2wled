//! What the relay reports: the status, the box's zones, the lights as last sent, and the diagnostics file.
//!
//! The relay is locked while it works, so what a reply needs is copied out here and the reply built from the copy, with
//! the lock already let go: building it takes long enough to make the lights wait.

use std::net::Ipv4Addr;

use fwb_core::delay::{RttSummary, wled_show_ms};
use fwb_core::frame::Zones;
use fwb_core::speed::{MIN_EVENTS, SpeedResult};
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

/// The figures behind the status.
pub(crate) struct Report {
    pub(crate) state: &'static str,
    pub(crate) input: BoxReport,
    pub(crate) targets: Vec<TargetReport>,
}

/// How evenly the box's packets arrived over the last minute.
struct Arrivals {
    seconds: f32,
    packets: u32,
    bursts: u32,
    lost: u32,
    gaps: [u32; 11],
}

/// The figures behind the status' "box" part.
pub(crate) struct BoxReport {
    fps: f32,
    /// Since the last frame, when there has been one.
    age_ms: Option<u32>,
    sender: Ipv4Addr,
    ignored: u32,
    ignored_from: Ipv4Addr,
    ignored_ago_ms: Option<u32>,
    speed: SpeedResult,
    speed_shown: Option<i32>,
    speed_events: u32,
    problem: bool,
    cuts: u32,
    arrivals: Arrivals,
    tv_off: bool,
    black_s: u32,
    understood: u32,
    new_layout: u32,
    unreadable: u32,
}

/// The figures behind one entry of the status' "targets"; its name and address come from the settings.
pub(crate) struct TargetReport {
    ip: Option<Ipv4Addr>,
    ip_age_s: u32,
    ok: bool,
    leds: i32,
    wled_name: String,
    /// The longest and average age of box frames on the way here.
    age_ms: Option<(f32, f32)>,
    probes: RttSummary,
    answered_ago_s: Option<u32>,
    wled_fps: i32,
}

/// What each target shows: its last frame, whether it is white-channel, and whether it is streaming.
pub(crate) struct LedsReport(Vec<(Vec<u8>, bool, bool)>);

/// Cut to one decimal, half rounding up, as the C++ firmware did.
fn tenth(value: f32) -> Value {
    number((value * 10.0 + 0.5).floor() / 10.0)
}

/// An age in milliseconds, or -1.
fn ago(at: Option<u32>, now_ms: u32) -> Value {
    at.map_or(json!(-1), |at| json!(now_ms.wrapping_sub(at)))
}

/// An age already worked out, or -1.
fn since(age: Option<u32>) -> Value {
    age.map_or(json!(-1), |age| json!(age))
}

impl BoxReport {
    /// The status' "box" part; `host` is the one box listened to, from the settings.
    #[must_use]
    pub(crate) fn json(&self, host: &str) -> Value {
        let seen = self.age_ms.is_some();
        let net = &self.arrivals;
        json!({
            "fps": number(self.fps),
            "age": since(self.age_ms),
            "sender": if seen { self.sender.to_string() } else { String::new() },
            "host": host,
            "ignored": {
                "n": self.ignored,
                "ip": if self.ignored > 0 { self.ignored_from.to_string() } else { String::new() },
                "agoMs": since(self.ignored_ago_ms),
            },
            "speed": {
                "pct": self.speed_shown.unwrap_or(-1),
                "n": self.speed.estimates,
                "mixed": self.speed_shown.is_none() && self.speed.estimates >= MIN_EVENTS,
                "agree": self.speed.peak,
                "changes": self.speed_events,
                "need": MIN_EVENTS,
            },
            "problem": self.problem,
            "cuts": self.cuts,
            "net": { "seconds": tenth(net.seconds), "packets": net.packets, "bursts": net.bursts, "lost": net.lost,
                     "hist": net.gaps },
            "tvOff": self.tv_off,
            "blackS": self.black_s,
            "frames": { "understood": self.understood, "newLayout": self.new_layout, "unreadable": self.unreadable },
        })
    }
}

impl TargetReport {
    fn delay_json(&self, kind: TargetKind) -> Value {
        let mut delay = Map::new();
        if let Some((average, longest)) = self.age_ms {
            delay.insert("ageMs".to_owned(), tenth(average));
            delay.insert("ageMaxMs".to_owned(), tenth(longest));
        }
        let probes = &self.probes;
        if probes.samples > 0 {
            delay.insert("probes".to_owned(), json!(probes.samples));
            delay.insert("lost".to_owned(), json!(probes.lost));
            delay.insert("probeAgeS".to_owned(), since(self.answered_ago_s));
            if let (Some(average), Some(min), Some(max)) = (probes.average_ms, probes.min_ms, probes.max_ms) {
                delay.insert("rttMs".to_owned(), tenth(average));
                delay.insert("rttMinMs".to_owned(), tenth(min));
                delay.insert("rttMaxMs".to_owned(), tenth(max));
            }
        }
        if kind == TargetKind::Wled {
            let leds = usize::try_from(self.leds).unwrap_or(0);
            if let Some(show) = wled_show_ms(leds, num::signed(self.wled_fps)) {
                delay.insert("showMs".to_owned(), tenth(show));
            }
            if self.wled_fps > 0 {
                delay.insert("fps".to_owned(), json!(self.wled_fps));
            }
        }
        Value::Object(delay)
    }

    /// One entry of the status' "targets" (with names and addresses).
    #[must_use]
    pub(crate) fn json(&self, s: &Settings) -> Value {
        json!({
            "name": s.name,
            "kind": if s.kind == TargetKind::Govee { "govee" } else { "wled" },
            "host": s.host,
            "ip": self.ip.map_or_default(|ip| ip.to_string()),
            "ipAge": self.ip.map_or(json!(-1), |_| json!(self.ip_age_s)),
            "enabled": s.enabled,
            "ok": self.ok,
            "leds": self.leds,
            "wledName": self.wled_name,
            "lat": self.delay_json(s.kind),
        })
    }
}

impl LedsReport {
    /// What each target shows now: the last frame sent, averaged down to at most 120 colours.
    #[must_use]
    pub(crate) fn json(&self) -> Value {
        let targets: Vec<Value> = self
            .0
            .iter()
            .map(|(last, rgbw, streaming)| {
                let per = if *rgbw { 4 } else { 3 };
                let leds = if *streaming { last.len() / per } else { 0 };
                let samples = leds.min(SAMPLES);
                let mut rgb = Vec::with_capacity(samples * 3);
                for k in 0..samples {
                    let (from, to) = (k * leds / samples, (k + 1) * leds / samples);
                    let mut sum = [0_u32; 3];
                    for led in last.chunks_exact(per).take(to).skip(from) {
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
}

/// The latest decoded picture and its age.
#[must_use]
pub(crate) fn zones_json(latest: Option<(Zones, u32)>) -> Value {
    match latest {
        Some((zones, age)) => json!({ "age": age, "zones": zones }),
        None => json!({ "age": null, "zones": null }),
    }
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

    fn arrivals(&self, now_ms: u32) -> Arrivals {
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
        Arrivals {
            seconds,
            packets,
            bursts,
            lost,
            gaps,
        }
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
    pub(crate) fn latest_zones(&self, now_ms: u32) -> Option<(Zones, u32)> {
        self.input
            .have
            .then(|| (self.input.zones, now_ms.wrapping_sub(self.input.last_frame_ms)))
    }

    /// The figures behind the status' "box" part.
    #[must_use]
    pub(crate) fn box_report(&self, now_ms: u32) -> BoxReport {
        let i = &self.input;
        let fresh = self.fresh_for_status(now_ms);
        BoxReport {
            fps: self.box_fps(now_ms),
            age_ms: i.have.then(|| now_ms.wrapping_sub(i.last_frame_ms)),
            sender: i.sender,
            ignored: i.ignored,
            ignored_from: i.ignored_from,
            ignored_ago_ms: (i.ignored > 0).then(|| now_ms.wrapping_sub(i.ignored_ms)),
            speed: i.speed.result(),
            speed_shown: i.speed.shown(),
            speed_events: i.speed.events,
            problem: self.box_problem(now_ms),
            cuts: i.cuts,
            arrivals: self.arrivals(now_ms),
            tv_off: fresh && self.tv_off(now_ms, STATUS_STALE_MS),
            black_s: if fresh { i.black.black_for_ms(now_ms) / 1000 } else { 0 },
            understood: i.understood,
            new_layout: i.new_layout,
            unreadable: i.unreadable,
        }
    }

    fn target_report(t: &Target, now_ms: u32) -> TargetReport {
        TargetReport {
            ip: t.ip,
            ip_age_s: now_ms.wrapping_sub(t.resolved_ms) / 1000,
            ok: t.wled_ok,
            leds: t.wled_leds,
            wled_name: t.wled_name.clone(),
            age_ms: t.delay.published,
            probes: t.delay.round_trips.summary(),
            answered_ago_s: t.delay.answered_ms.map(|at| now_ms.wrapping_sub(at) / 1000),
            wled_fps: t.delay.wled_fps,
        }
    }

    /// The figures behind the status, one entry for each target in the settings.
    #[must_use]
    pub(crate) fn report(&self, now_ms: u32) -> Report {
        Report {
            state: self.state(now_ms),
            input: self.box_report(now_ms),
            targets: self
                .targets
                .iter()
                .take(self.config.settings.targets.len())
                .map(|t| Self::target_report(t, now_ms))
                .collect(),
        }
    }

    /// Each target's last frame.
    #[must_use]
    pub(crate) fn leds_report(&self) -> LedsReport {
        LedsReport(
            self.targets
                .iter()
                .take(self.config.settings.targets.len())
                .map(|t| (t.last.clone(), t.last_rgbw, t.prepared))
                .collect(),
        )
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
