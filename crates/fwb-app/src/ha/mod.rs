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
    }

    fn start<S: Store>(&mut self, around: &Around<'_, S>, mqtt: &dyn Mqtt) {
        self.stop();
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
        }
    }

    fn discover<S: Store>(&mut self, around: &Around<'_, S>) {
        let messages = discovery::Discovery {
            prefix: &self.discovery,
            base: &self.base,
            id: &around.device.id,
            version: &around.device.version,
            url: format!("http://{}/", around.device.ip),
            out: Vec::new(),
        }
        .all(around.app.live());
        for (topic, payload) in messages {
            self.publish(&topic, &payload, true, true);
        }
    }

    fn on_connected<S: Store>(&mut self, around: &Around<'_, S>) {
        self.connected = true;
        self.error.clear();
        let status = self.topic("status");
        self.publish(&status, "online", true, true);
        self.discover(around);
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
                MqttEvent::Connected => self.on_connected(around),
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
        if self.generation != Some(generation) {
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
                    self.discover(around);
                }
                self.last_targets = targets;
            }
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
