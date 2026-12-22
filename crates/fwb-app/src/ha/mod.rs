//! Home Assistant over MQTT (`src/mqtt_ha.cpp`). The board connects out to the broker, announces itself with MQTT
//! discovery and then publishes its state and takes commands:
//!
//! ```text
//! <base>/status                online / offline (retained, last will)
//! <base>/state                 everything the entities need (every ~10 s and on change)
//! <base>/perf                  statistics, every 5 s, only while switched on
//! <base>/sync/set              ON / OFF       pause or resume
//! <base>/look/<name>/set       a number       the Look settings
//! <base>/target/<n>/set        ON / OFF       stream to target n or not
//! <base>/target/<n>/trim/set   0 - 150 %      that target's brightness
//! <base>/button/<name>/press   PRESS          rainbow, stop_test, restart
//! ```
//!
//! The platform calls [`HomeAssistant::step`] often, away from the relay loop, with its MQTT client.

mod commands;
mod discovery;
mod state;

use std::sync::{Mutex, MutexGuard, PoisonError};

use fwb_core::single;
use serde_json::Value;

use crate::api::{After, Device};
use crate::net::{Mqtt, MqttEvent, MqttOptions, MqttSession};
use crate::num;
use crate::relay::Relay;
use crate::state::App;
use crate::store::Store;

/// The topic prefix: the configured one, or `fancy2wled/<last 4 of the board id>`.
pub(crate) fn base_topic(configured: &str, id: &str) -> String {
    if configured.is_empty() {
        let id = id.to_ascii_lowercase();
        format!(
            "fancy2wled/{}",
            id.get(id.len().saturating_sub(4)..).unwrap_or_default()
        )
    } else {
        configured.to_owned()
    }
}

/// Announcements wait while this many bytes are still to go out: all 45 at once, again after each change, is memory a
/// board does not have.
const BACKLOG: usize = 4096;

/// Publishes the announcements from number `next` on while the backlog is small; `make` produces them all, in the same
/// order every time. Returns where to carry on, or `None` when all have gone.
fn send_from(
    session: &mut dyn MqttSession,
    next: usize,
    make: impl FnOnce(&mut dyn FnMut(&str, &str)),
) -> Option<usize> {
    let (mut number, mut sent) = (0, next);
    make(&mut |topic, payload| {
        if number == sent && session.backlog() < BACKLOG {
            session.publish(topic, payload.as_bytes(), true, true);
            sent += 1;
        }
        number += 1;
    });
    (sent < number).then_some(sent)
}

/// How long after a client could not be started the next try comes.
const RETRY_START_MS: u32 = 30_000;

/// Statistics only the platform can measure.
#[derive(Clone, Copy, Debug, Default)]
pub struct BoardStats {
    /// Processor load of each core, in percent.
    pub cpu: [f32; 2],
    /// Share of the time the relay loop was working, in percent.
    pub loop_busy: f32,
    /// Its longest pass, in ms.
    pub loop_max_ms: f32,
    /// Stack the MQTT task never used.
    pub stack_mqtt: u32,
}

/// What a step works with.
pub struct Around<'a, S: Store> {
    /// The settings.
    pub app: &'a mut App<S>,
    /// The running relay.
    pub relay: &'a Mutex<Relay>,
    /// The board.
    pub device: &'a Device,
    /// Measurements for the performance statistics.
    pub stats: BoardStats,
    /// Milliseconds since start.
    pub now_ms: u64,
}

impl<S: Store> Around<'_, S> {
    fn relay(&self) -> MutexGuard<'_, Relay> {
        self.relay.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The clock of the relay.
    fn now(&self) -> u32 {
        num::wrapping_ms(self.now_ms)
    }
}

/// The connection to Home Assistant and what was last published.
#[derive(Default)]
pub struct HomeAssistant {
    session: Option<Box<dyn MqttSession>>,
    connected: bool,
    error: String,
    /// The MQTT settings the client was started with.
    generation: Option<u32>,
    base: String,
    discovery: String,
    /// Publish the state at the next chance.
    force: bool,
    checked_ms: u32,
    published_ms: u32,
    perf_ms: u32,
    targets_ms: u32,
    last_state: String,
    last_targets: String,
    ambient_checked_ms: u32,
    ambient_sent_ms: u32,
    ambient: Option<[u8; 3]>,
    /// The next announcement to send, while they are going out.
    announcing: Option<usize>,
    /// When the client could not be started (a name not looked up yet, say): it is tried again.
    failed_ms: Option<u32>,
}

impl HomeAssistant {
    /// Not connected yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The broker has accepted the connection.
    #[must_use]
    pub const fn connected(&self) -> bool {
        self.connected
    }

    /// Why it is not connected (empty: no problem known).
    #[must_use]
    pub fn error(&self) -> &str {
        &self.error
    }

    fn publish(&mut self, topic: &str, payload: &str, retain: bool, at_least_once: bool) {
        if let Some(session) = &mut self.session {
            session.publish(topic, payload.as_bytes(), retain, at_least_once);
        }
    }

    fn topic(&self, rest: &str) -> String {
        format!("{}/{rest}", self.base)
    }

    /// A clean disconnect does not trigger the last will, so "offline" is said first.
    pub fn stop(&mut self) {
        if self.connected {
            let status = self.topic("status");
            self.publish(&status, "offline", true, true);
        }
        self.session = None;
        self.connected = false;
        self.announcing = None;
    }

    fn start<S: Store>(&mut self, around: &Around<'_, S>, mqtt: &dyn Mqtt) {
        self.stop();
        self.failed_ms = None;
        let settings = &around.app.live().mqtt;
        self.base = base_topic(&settings.base, &around.device.id);
        settings.discovery.clone_into(&mut self.discovery);
        self.error.clear();
        self.last_state.clear();
        if !settings.on || settings.host.is_empty() {
            return;
        }
        let user = Some(settings.user.clone()).filter(|u| !u.is_empty());
        let options = MqttOptions {
            host: settings.host.clone(),
            port: u16::try_from(settings.port).unwrap_or(1883),
            client_id: format!("fancy2wled-{}", around.device.id),
            password: user.is_some().then(|| settings.password.clone()),
            user,
            will_topic: self.topic("status"),
            will_message: "offline",
        };
        self.session = mqtt.open(options);
        if self.session.is_none() {
            "Could not start the MQTT client".clone_into(&mut self.error);
            self.failed_ms = Some(around.now());
        }
    }

    /// Sends the announcements not yet gone, a few at a time.
    fn announce<S: Store>(&mut self, around: &Around<'_, S>) {
        let (Some(next), Some(session)) = (self.announcing, &mut self.session) else {
            return;
        };
        self.announcing = send_from(session.as_mut(), next, |publish| {
            discovery::Discovery {
                prefix: &self.discovery,
                base: &self.base,
                id: &around.device.id,
                version: &around.device.version,
                url: format!("http://{}/", around.device.ip),
                publish,
            }
            .all(around.app.live());
        });
    }

    fn on_connected(&mut self) {
        self.connected = true;
        self.error.clear();
        let status = self.topic("status");
        self.publish(&status, "online", true, true);
        self.announcing = Some(0);
        for filter in [
            "sync/set",
            "look/+/set",
            "target/+/set",
            "target/+/trim/set",
            "button/+/press",
        ] {
            let filter = self.topic(filter);
            if let Some(session) = &mut self.session {
                session.subscribe(&filter);
            }
        }
        self.force = true;
    }

    fn events<S: Store>(&mut self, around: &mut Around<'_, S>) -> After {
        let mut after = After::Nothing;
        while let Some(event) = self.session.as_mut().and_then(|s| s.poll()) {
            match event {
                MqttEvent::Connected => self.on_connected(),
                MqttEvent::Disconnected => {
                    self.connected = false;
                    if self.error.is_empty() {
                        "Disconnected from the broker".clone_into(&mut self.error);
                    }
                }
                MqttEvent::Refused(code) => {
                    self.connected = false;
                    self.error = if matches!(code, 4 | 5) {
                        "The broker refused the user name / password".to_owned()
                    } else {
                        format!("The broker refused the connection (code {code})")
                    };
                }
                MqttEvent::Unreachable => {
                    self.connected = false;
                    "Cannot reach the broker (check the address, the port and the firewall)"
                        .clone_into(&mut self.error);
                }
                MqttEvent::Message { topic, payload } => {
                    let Some(rest) = topic.strip_prefix(&self.base).and_then(|t| t.strip_prefix('/')) else {
                        continue;
                    };
                    let payload = String::from_utf8_lossy(&payload);
                    if let Some(wanted) = commands::apply(around, rest, &payload) {
                        self.force = true;
                        if wanted == After::Restart {
                            after = After::Restart;
                        }
                    }
                }
            }
        }
        after
    }

    /// The picture's colour as one light would show it, at most twice a second and only when it moved by more than 4
    /// levels (or every 30 s).
    fn publish_ambient<S: Store>(&mut self, around: &Around<'_, S>) {
        let now = around.now();
        let mode = around.app.live().mqtt.ambient;
        if mode <= 0 || now.wrapping_sub(self.ambient_checked_ms) < 500 {
            return;
        }
        self.ambient_checked_ms = now;
        let Some((zones, age)) = around.relay().latest_zones(now) else {
            return;
        };
        if age > 3000 {
            return;
        }
        let picture = zones.map(|z| z.map(f32::from));
        let mode = single::Mode::from_index(mode - 1).unwrap_or_default();
        let colour = single::colour(&picture, single::zone_mask(0), mode).map(num::rounded_level);
        let moved = self.ambient.map_or(u8::MAX, |last| {
            colour.iter().zip(last).map(|(&c, l)| c.abs_diff(l)).max().unwrap_or(0)
        });
        if moved <= 4 && now.wrapping_sub(self.ambient_sent_ms) < 30_000 {
            return;
        }
        self.ambient = Some(colour);
        self.ambient_sent_ms = now;
        let [r, g, b] = colour;
        // written out: the field order is the C++ firmware's
        let message = format!("{{\"r\":{r},\"g\":{g},\"b\":{b},\"hex\":\"#{r:02x}{g:02x}{b:02x}\"}}");
        let topic = self.topic("ambient");
        self.publish(&topic, &message, false, false);
    }

    fn publish_state<S: Store>(&mut self, around: &Around<'_, S>) {
        let now = around.now();
        if now.wrapping_sub(self.checked_ms) < 200 {
            return; // look for a change five times a second
        }
        self.checked_ms = now;
        let summary = around.relay().summary(now);
        let key = state::change_key(around.app.live(), &summary);
        if self.force || key != self.last_state || now.wrapping_sub(self.published_ms) > 10_000 {
            let message: Value = state::json(around.app.live(), &summary, around.device);
            let topic = self.topic("state");
            self.publish(&topic, &message.to_string(), false, false);
            self.last_state = key;
            self.published_ms = now;
            self.force = false;
        }
    }

    /// Call often (every few tens of milliseconds): connects, takes commands and publishes. A restart asked for over
    /// MQTT is returned.
    #[must_use]
    pub fn step<S: Store>(&mut self, around: &mut Around<'_, S>, mqtt: &dyn Mqtt) -> After {
        let generation = around.app.mqtt_generation();
        let again = self
            .failed_ms
            .is_some_and(|at| around.now().wrapping_sub(at) >= RETRY_START_MS);
        if again || self.generation != Some(generation) {
            self.generation = Some(generation);
            self.start(around, mqtt);
        }
        let after = self.events(around);
        let now = around.now();
        let now_us = num::wrapping_micros(around.now_ms);
        // measured only while switched on and the broker is reachable
        let statistics = self.connected && around.app.live().mqtt.performance;
        around.relay().set_statistics(statistics, now_us);
        if !self.connected {
            return after;
        }
        // names or number of targets changed: announce them again
        if now.wrapping_sub(self.targets_ms) >= 1000 || self.last_targets.is_empty() {
            self.targets_ms = now;
            let targets = state::targets_key(around.app.live());
            if targets != self.last_targets {
                if !self.last_targets.is_empty() {
                    self.announcing = Some(0);
                }
                self.last_targets = targets;
            }
        }
        self.announce(around);
        if self.announcing.is_some() {
            return after; // the state follows once the entities are all announced, as before
        }
        if statistics && now.wrapping_sub(self.perf_ms) >= 5000 {
            self.perf_ms = now;
            let sample = around.relay().take_statistics(now_us);
            if let Some(sample) = sample {
                let message = state::statistics(&sample, around.stats, around.device);
                let topic = self.topic("perf");
                self.publish(&topic, &message.to_string(), false, false);
            }
        }
        self.publish_ambient(around);
        self.publish_state(around);
        after
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Holds what is published until "sent", as the board's client does.
    #[derive(Default)]
    struct Slow {
        held: usize,
        topics: Vec<String>,
    }

    impl MqttSession for Slow {
        fn publish(&mut self, topic: &str, payload: &[u8], _: bool, _: bool) {
            self.held += payload.len();
            self.topics.push(topic.to_owned());
        }
        fn subscribe(&mut self, _: &str) {}
        fn poll(&mut self) -> Option<MqttEvent> {
            None
        }
        fn backlog(&self) -> usize {
            self.held
        }
    }

    use std::sync::atomic::{AtomicU32, Ordering};

    /// Fails to start the first time, as when the broker's name cannot be looked up yet.
    struct SlowName(AtomicU32);

    impl Mqtt for SlowName {
        fn open(&self, _: MqttOptions) -> Option<Box<dyn MqttSession>> {
            (self.0.fetch_add(1, Ordering::SeqCst) > 0).then(|| Box::new(Slow::default()) as Box<dyn MqttSession>)
        }
    }

    #[test]
    fn a_client_that_could_not_start_is_tried_again() {
        let mut app = App::new(crate::store::MemoryStore::default());
        app.save_from_page(
            &serde_json::json!({ "mqtt": { "enabled": true, "host": "broker.lan" } }),
            0,
        )
        .unwrap();
        let relay = Mutex::new(Relay::new(app.relay_config()));
        let device = Device {
            version: String::new(),
            id: "000000000000".to_owned(),
            access_point: false,
            ssid: String::new(),
            ip: std::net::Ipv4Addr::LOCALHOST,
            rssi: 0,
            channel: 0,
            heap: [0; 3],
            stack_free: 0,
            reset_code: 0,
            uptime_s: 0,
            mqtt_connected: false,
            mqtt_error: String::new(),
        };
        let mqtt = SlowName(AtomicU32::new(0));
        let mut home = HomeAssistant::new();
        for (now_ms, tries) in [(0, 1), (29_000, 1), (30_000, 2), (90_000, 2)] {
            let mut around = Around {
                app: &mut app,
                relay: &relay,
                device: &device,
                stats: BoardStats::default(),
                now_ms,
            };
            let _ = home.step(&mut around, &mqtt);
            assert_eq!(mqtt.0.load(Ordering::SeqCst), tries, "at {now_ms} ms");
        }
        assert_eq!(home.error(), "");
    }

    #[test]
    fn announcements_go_out_in_turn_without_piling_up() {
        let payload = "x".repeat(1500);
        let make = |publish: &mut dyn FnMut(&str, &str)| (0..10).for_each(|i| publish(&i.to_string(), &payload));
        let mut session = Slow::default();
        let (mut next, mut steps) = (Some(0), 0);
        while let Some(from) = next {
            next = send_from(&mut session, from, make);
            assert!(session.held < BACKLOG + payload.len(), "{} bytes held", session.held);
            session.held = 0; // the network took them
            steps += 1;
        }
        let want: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        assert_eq!((session.topics, steps), (want, 4));
    }
}
