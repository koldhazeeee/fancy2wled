//! The slow work, one job after another off the relay loop: switching WLEDs on and handing them back, Govee lights, name
//! lookups and delay probes. A job is taken under the relay's lock, run without it, and its result put back under it.

use std::fmt::Write as _;
use std::net::Ipv4Addr;
use std::time::Duration;

use super::Relay;
use super::target::{Confirm, Owed, Snapshot};
use crate::govee;
use crate::net::{GoveeSessions, GoveeState, Network};
use crate::settings::TargetKind;
use crate::wled::{self, WledInfo};

/// Jobs that can wait; more are dropped, and asked for again when due.
const QUEUE: usize = 12;
/// A looked-up address is used for this long before it is looked up again.
pub(super) const RESOLVE_EVERY_MS: u32 = 60_000;
/// How often a Govee light is looked at, at most, to see that it came on.
pub(super) const CONFIRM_TRIES: u8 = 6;

/// What a WLED is handed back with.
#[derive(Clone, Copy, Debug)]
pub(super) enum Values {
    /// The state read when the stream began.
    Remembered,
    /// These (the finder's), when they could be read.
    Given(Option<(bool, i32)>),
}

#[derive(Clone, Debug)]
pub(super) enum Kind {
    /// Look a name up again.
    Resolve,
    PrepareWled {
        turn_on: bool,
        brightness: i32,
        /// The WLED was switched off by us: keep the state remembered before, not "off".
        keep: bool,
        /// Another target already streaming to this WLED: its "before" is this one's too.
        share: Option<usize>,
    },
    RestoreWled {
        restore: bool,
        /// Switch it off instead: the TV is off.
        force_off: bool,
        values: Values,
    },
    PrepareGovee {
        turn_on: bool,
        brightness: i32,
        segments: i32,
        restore: bool,
        keep: bool,
    },
    RestoreGovee {
        restore: bool,
        force_off: bool,
    },
    /// See that a light switched on for a stream is on.
    ConfirmGovee {
        brightness: i32,
    },
    ProbeWled {
        read_rate: bool,
    },
    ProbeGovee,
}

impl Kind {
    const fn changes_wled(&self) -> bool {
        matches!(self, Self::PrepareWled { .. } | Self::RestoreWled { .. })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Request {
    pub(super) target: usize,
    pub(super) host: String,
    pub(super) kind: Kind,
}

/// A job ready to run.
#[derive(Debug)]
pub struct Job {
    request: Request,
    /// A name's address that is still current.
    fresh: Option<Ipv4Addr>,
    /// The last address known.
    previous: Option<Ipv4Addr>,
    before: Option<Snapshot>,
    /// The last hand-back did not get through: `before` still stands.
    owed: bool,
}

#[derive(Debug)]
enum Outcome {
    Resolved {
        info: Option<Result<WledInfo, String>>,
    },
    Prepared {
        info: Result<WledInfo, String>,
        keep: bool,
        share: Option<usize>,
    },
    Restored {
        restore: bool,
        force_off: bool,
        /// Whether the light got it; `None` when nothing was owed to it.
        through: Option<bool>,
    },
    GoveePrepared {
        literal: bool,
        segments: i32,
        keep: bool,
        before: Option<GoveeState>,
        /// Look later that it came on, asking for this brightness again if not.
        confirm: Option<i32>,
    },
    Confirmed {
        on: bool,
    },
    Probed {
        round_trip: Option<f32>,
        rate: i32,
    },
}

/// What a job found.
#[derive(Debug)]
pub struct Done {
    target: usize,
    host: String,
    /// The address a name lookup found, when one was made.
    found: Option<Ipv4Addr>,
    outcome: Outcome,
}

/// The address to use for a WLED: an IP address when the host is (or resolves to) one, else the host as typed.
fn address(net: &dyn Network, job: &Job, again: bool) -> (String, Option<Ipv4Addr>) {
    let host = &job.request.host;
    if crate::apply::address(host).is_some() {
        return (host.clone(), None);
    }
    if let Some(ip) = job.fresh.filter(|_| !again) {
        return (ip.to_string(), None);
    }
    let found = net.resolve(host);
    // a name that stops answering keeps its last known address
    let used = found.or(job.previous).map_or_else(|| host.clone(), |ip| ip.to_string());
    (used, found)
}

fn restore_body(restore: bool, force_off: bool, before: Option<(bool, i32)>) -> String {
    let mut body = String::from("{\"live\":false");
    if force_off {
        // the TV is off: the lights go off too, the brightness untouched
        body.push_str(",\"on\":false");
    } else if let Some((on, brightness)) = before.filter(|_| restore) {
        // writing to a String cannot fail
        let _ = write!(body, ",\"on\":{on},\"bri\":{brightness}");
    }
    body.push('}');
    body
}

fn prepare_wled(net: &dyn Network, host: &str, turn_on: bool, brightness: i32) -> Result<WledInfo, String> {
    let info = wled::query(net, host)?;
    let (on, now) = info.state.unwrap_or((false, 0));
    let mut changes = Vec::new();
    if turn_on && !on {
        changes.push("\"on\":true".to_owned());
    }
    if brightness >= 0 && brightness != now {
        changes.push(format!("\"bri\":{brightness}"));
    }
    if !changes.is_empty() {
        wled::set_state(net, host, &format!("{{{}}}", changes.join(",")));
    }
    Ok(info)
}

/// Hands a WLED back. Whether it got there, when a stream's state was owed to it.
fn restore_wled(
    net: &dyn Network,
    host: &str,
    restore: bool,
    force_off: bool,
    values: Values,
    remembered: Option<&Snapshot>,
) -> Option<bool> {
    match values {
        // the finder's own hand-back: nothing of a stream's is owed
        Values::Given(values) => {
            wled::set_state(net, host, &restore_body(restore, force_off, values));
            None
        }
        Values::Remembered => {
            let before = remembered.map(|b| (b.on, b.brightness));
            let sent = wled::set_state(net, host, &restore_body(restore, force_off, before));
            (restore || force_off).then_some(sent)
        }
    }
}

impl Job {
    /// Does the work; takes as long as the network does. A Govee light's record is written and removed here.
    #[must_use]
    pub fn run(self, net: &dyn Network, sessions: &dyn GoveeSessions) -> Done {
        let target = self.request.target;
        let host = self.request.host.clone();
        let literal = crate::apply::address(&host);
        let mut found = None;
        let outcome = match self.request.kind {
            Kind::Resolve => {
                let (used, looked_up) = address(net, &self, true);
                found = looked_up;
                let moved = self.previous.is_some() && found.is_some_and(|ip| Some(ip) != self.previous);
                // a new address: check it is a WLED and refresh what the page shows
                Outcome::Resolved {
                    info: moved.then(|| wled::query(net, &used)),
                }
            }
            Kind::PrepareWled {
                turn_on,
                brightness,
                keep,
                share,
            } => {
                let (used, looked_up) = address(net, &self, false);
                found = looked_up;
                Outcome::Prepared {
                    info: prepare_wled(net, &used, turn_on, brightness),
                    keep,
                    share,
                }
            }
            Kind::RestoreWled {
                restore,
                force_off,
                values,
            } => {
                let (used, looked_up) = address(net, &self, false);
                found = looked_up;
                Outcome::Restored {
                    restore,
                    force_off,
                    through: restore_wled(net, &used, restore, force_off, values, self.before.as_ref()),
                }
            }
            Kind::PrepareGovee {
                turn_on,
                brightness,
                segments,
                restore,
                keep,
            } => {
                // after "TV off" the light reads as off: the record from before stays
                let record = restore && !((keep || self.owed) && self.before.is_some());
                let remember = |state| {
                    if record {
                        sessions.save(target, &host, state);
                    }
                };
                Outcome::GoveePrepared {
                    literal: literal.is_some(),
                    segments,
                    keep,
                    before: literal.and_then(|ip| govee::prepare(net, ip, turn_on, brightness, remember)),
                    confirm: (turn_on && literal.is_some()).then_some(brightness),
                }
            }
            Kind::ConfirmGovee { brightness } => Outcome::Confirmed {
                on: literal.is_some_and(|ip| govee::confirm_on(net, ip, brightness)),
            },
            Kind::RestoreGovee { restore, force_off } => Outcome::Restored {
                restore,
                force_off,
                through: literal.and_then(|ip| {
                    let before = self.before.as_ref().map(Snapshot::govee);
                    let through = govee::restore(net, ip, restore, before, force_off);
                    // switched off for the TV: the original state is still the one to hand back later. And a light
                    // that did not hear keeps its record, for the next try or the next start of the board.
                    if through && !force_off {
                        sessions.clear(target);
                    }
                    (restore || force_off).then_some(through)
                }),
            },
            Kind::ProbeWled { read_rate } => {
                let (used, looked_up) = address(net, &self, false);
                found = looked_up;
                let round_trip = net.connect_time(&used, 80, Duration::from_millis(800));
                let rate = if read_rate && round_trip.is_some() {
                    wled::refresh_rate(net, &used)
                } else {
                    0
                };
                Outcome::Probed { round_trip, rate }
            }
            Kind::ProbeGovee => Outcome::Probed {
                round_trip: literal.and_then(|ip| govee::round_trip(net, ip)),
                rate: 0,
            },
        };
        Done {
            target,
            host,
            found,
            outcome,
        }
    }
}

impl Relay {
    /// Queues a job; false when the queue is full.
    pub(super) fn post(&mut self, target: usize, host: String, kind: Kind) -> bool {
        if self.queue.len() >= QUEUE {
            return false;
        }
        self.queue.push_back(Request { target, host, kind });
        true
    }

    /// A job that reads or changes this target's WLED is waiting or running.
    #[must_use]
    pub fn changing(&self, target: usize) -> bool {
        self.running == Some((target, true)) || self.queue.iter().any(|r| r.target == target && r.kind.changes_wled())
    }

    /// The next job, with what it needs to know as it is now.
    pub fn take_job(&mut self, now_ms: u32) -> Option<Job> {
        let request = self.queue.pop_front()?;
        self.running = Some((request.target, request.kind.changes_wled()));
        let current = self
            .config
            .settings
            .targets
            .get(request.target)
            .is_some_and(|t| t.host == request.host);
        let state = self.targets.get(request.target);
        let previous = state.filter(|_| current).and_then(|t| t.ip);
        let fresh = previous.filter(|_| state.is_some_and(|t| now_ms.wrapping_sub(t.resolved_ms) < RESOLVE_EVERY_MS));
        let before = state.and_then(|t| t.before.clone()).filter(|b| b.host == request.host);
        let owed = state.is_some_and(|t| t.owed.is_some());
        Some(Job {
            request,
            fresh,
            previous,
            before,
            owed,
        })
    }

    /// Jobs waiting or running.
    #[must_use]
    pub fn jobs_open(&self) -> usize {
        self.queue.len() + usize::from(self.running.is_some())
    }

    /// Takes in what a job found.
    pub fn finish_job(&mut self, done: Done, now_ms: u32) {
        self.running = None;
        let Done {
            target,
            host,
            found,
            outcome,
        } = done;
        let current = self.config.settings.targets.get(target).is_some_and(|t| t.host == host);
        if let Some(ip) = found.filter(|_| current)
            && let Some(t) = self.targets.get_mut(target)
        {
            t.ip = Some(ip);
            t.resolved_ms = now_ms;
        }
        match outcome {
            Outcome::Resolved { info } => self.resolved(target, current, info),
            Outcome::Prepared { info, keep, share } => self.prepared(target, &host, info, keep, share),
            Outcome::Restored {
                restore,
                force_off,
                through,
            } => {
                if let (Some(through), Some(t)) = (through, self.targets.get_mut(target).filter(|t| t.host == host)) {
                    let tries = t.owed.map_or(1, |o| o.tries.saturating_add(1));
                    t.owed = (!through).then_some(Owed {
                        restore,
                        force_off,
                        tries,
                        at_ms: now_ms,
                    });
                }
            }
            Outcome::GoveePrepared {
                literal,
                segments,
                keep,
                before,
                confirm,
            } => {
                self.govee_prepared(target, &host, literal, segments, keep, before);
                self.look_at_later(target, &host, confirm, now_ms);
            }
            Outcome::Confirmed { on } => self.confirmed(target, &host, on, now_ms),
            Outcome::Probed { round_trip, rate } => {
                let Some(t) = self.targets.get_mut(target) else {
                    return;
                };
                t.delay.probing = false;
                // the target was changed meanwhile: this answer belongs to the old one
                if t.host == host {
                    t.delay.round_trips.add(round_trip);
                    t.delay.answered_ms = Some(now_ms);
                    if rate > 0 {
                        t.delay.wled_fps = rate;
                    }
                }
            }
        }
    }

    fn take_info(&mut self, target: usize, info: &Result<WledInfo, String>) {
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        t.wled_ok = info.is_ok();
        if let Ok(info) = info {
            t.wled_leds = info.leds;
            info.name.clone_into(&mut t.wled_name);
            if info.fps > 0 {
                t.delay.wled_fps = info.fps;
            }
        }
    }

    fn resolved(&mut self, target: usize, current: bool, info: Option<Result<WledInfo, String>>) {
        if let Some(t) = self.targets.get_mut(target) {
            t.resolving = false;
        }
        if let Some(info) = info.filter(|_| current) {
            self.take_info(target, &info);
        }
    }

    fn prepared(
        &mut self,
        target: usize,
        host: &str,
        info: Result<WledInfo, String>,
        keep: bool,
        share: Option<usize>,
    ) {
        if self.targets.get(target).is_none_or(|t| t.host != host) {
            return;
        }
        self.take_info(target, &info);
        // another target reached this WLED first (and may have switched it on): its "before" is ours
        let shared = share
            .filter(|&s| s != target)
            .and_then(|s| self.targets.get(s))
            .filter(|t| t.wled_ok)
            .map(|t| t.before.clone().filter(|b| b.host == host));
        let Some(t) = self.targets.get_mut(target) else {
            return;
        };
        // after "TV off" the WLED reads as off: what to hand back is the state kept from before
        // (and while a hand-back is owed, what it reads is still the stream's doing)
        if (keep || t.owed.is_some()) && t.before.as_ref().is_some_and(|b| b.host == host) {
            return;
        }
        t.before = match shared {
            Some(shared) => shared,
            None => info.ok().and_then(|i| i.state).map(|(on, brightness)| Snapshot {
                host: host.to_owned(),
                on,
                brightness,
                colour: [0; 3],
            }),
        };
    }

    fn govee_prepared(
        &mut self,
        target: usize,
        host: &str,
        literal: bool,
        segments: i32,
        keep: bool,
        before: Option<GoveeState>,
    ) {
        let Some(t) = self.targets.get_mut(target).filter(|t| t.host == host) else {
            return;
        };
        if !literal {
            t.wled_ok = false;
            return;
        }
        t.wled_ok = before.is_some();
        t.wled_leds = segments;
        "Govee light".clone_into(&mut t.wled_name);
        t.govee_ready = true;
        let Some(state) = before else {
            return;
        };
        if (keep || t.owed.is_some()) && t.before.as_ref().is_some_and(|b| b.host == host) {
            return;
        }
        t.before = Some(Snapshot {
            host: host.to_owned(),
            on: state.on,
            brightness: state.brightness,
            colour: state.colour,
        });
    }

    /// A light that was to be switched on is looked at shortly, unless its stream has ended meanwhile.
    fn look_at_later(&mut self, target: usize, host: &str, confirm: Option<i32>, now_ms: u32) {
        if let Some(t) = self.targets.get_mut(target).filter(|t| t.prepared && t.host == host) {
            t.confirm = confirm.map(|brightness| Confirm {
                brightness,
                tries: CONFIRM_TRIES,
                at_ms: now_ms,
                asked: false,
            });
        }
    }

    fn confirmed(&mut self, target: usize, host: &str, on: bool, now_ms: u32) {
        let Some(t) = self.targets.get_mut(target).filter(|t| t.host == host) else {
            return;
        };
        t.confirm = t.confirm.filter(|c| !on && c.tries > 0).map(|c| Confirm {
            at_ms: now_ms,
            asked: false,
            ..c
        });
    }

    /// After a restart: a light that was being streamed to when the board stopped is still as the stream left it. Hands
    /// it back from the record kept, before anything new is prepared. Returns the records that are no longer wanted.
    pub fn hand_back_after_restart(&mut self, records: Vec<(usize, String, GoveeState)>) -> Vec<usize> {
        let mut stale = Vec::new();
        for (target, host, state) in records {
            let wanted = self
                .config
                .settings
                .targets
                .get(target)
                .is_some_and(|t| t.kind == TargetKind::Govee && t.host == host && t.restore);
            let Some(t) = self.targets.get_mut(target).filter(|_| wanted) else {
                // the target was changed or removed meanwhile: nothing to hand back
                stale.push(target);
                continue;
            };
            t.before = Some(Snapshot {
                host: host.clone(),
                on: state.on,
                brightness: state.brightness,
                colour: state.colour,
            });
            self.post(
                target,
                host,
                Kind::RestoreGovee {
                    restore: true,
                    force_off: false,
                },
            );
        }
        stale
    }
}
