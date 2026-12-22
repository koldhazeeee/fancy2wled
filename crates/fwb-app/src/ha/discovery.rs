//! MQTT discovery: the retained messages that make Home Assistant create the board's entities. Topics, ids and fields
//! as `src/mqtt_ha.cpp`, so existing entities, names and automations survive the update.

use serde_json::{Value, json};

use crate::json::number;
use crate::settings::{MAX_TARGETS, Settings};

/// Where and as whom the messages are published.
pub(super) struct Discovery<'a> {
    /// Home Assistant's discovery prefix.
    pub(super) prefix: &'a str,
    /// The board's own topic prefix.
    pub(super) base: &'a str,
    pub(super) id: &'a str,
    pub(super) version: &'a str,
    pub(super) url: String,
    /// One message: its topic and payload (empty removes the entity).
    pub(super) out: Vec<(String, String)>,
}

/// Performance sensors: object, name, unit, field and whether it is a data size.
const PERF: [(&str, &str, &str, &str, bool); 15] = [
    ("perf_cpu0", "CPU core 0 load", "%", "cpu0", false),
    ("perf_cpu1", "CPU core 1 load", "%", "cpu1", false),
    ("perf_loop_busy", "Main loop busy", "%", "loop_busy", false),
    ("perf_loop_max", "Main loop longest pass", "ms", "loop_max_ms", false),
    ("perf_frame_avg", "Frame work (average)", "ms", "frame_avg_ms", false),
    ("perf_frame_max", "Frame work (longest)", "ms", "frame_max_ms", false),
    ("perf_out_fps", "Frames sent to WLED", "fps", "out_fps", false),
    ("perf_age_avg", "Delay to WLED (average)", "ms", "age_avg_ms", false),
    ("perf_age_max", "Delay to WLED (longest)", "ms", "age_max_ms", false),
    (
        "perf_box_gap_max",
        "Sync Box frame gap (longest)",
        "ms",
        "box_gap_max_ms",
        false,
    ),
    ("perf_heap_free", "Free memory", "B", "heap_free", true),
    ("perf_heap_min", "Lowest free memory since boot", "B", "heap_min", true),
    ("perf_heap_big", "Largest free memory block", "B", "heap_big", true),
    ("perf_stack_loop", "Main task stack left", "B", "stack_loop", true),
    ("perf_stack_mqtt", "MQTT task stack left", "B", "stack_mqtt", true),
];

/// Numbers: object, name, minimum, maximum, step, unit.
const NUMBERS: [(&str, &str, f32, f32, f32, &str); 15] = [
    ("gamma", "Gamma", 0.6, 2.4, 0.05, ""),
    ("saturation", "Saturation", 0.0, 200.0, 5.0, "%"),
    ("smoothing", "Smoothing over time", 0.0, 90.0, 5.0, "%"),
    ("boost", "Reaction boost", 0.0, 100.0, 5.0, "%"),
    ("smooth_out", "Smooth beyond the TV", 0.0, 100.0, 5.0, "%"),
    ("box_speed", "Box speed", 10.0, 100.0, 5.0, "%"),
    ("motion", "Motion smoothing", 0.0, 100.0, 5.0, "%"),
    ("adaptive", "Adaptive smoothing", 0.0, 100.0, 5.0, ""),
    ("output_rate", "Output rate", 30.0, 60.0, 15.0, "fps"),
    ("black_cut", "Black cut-off", 0.0, 10.0, 1.0, ""),
    ("hold_steady", "Hold steady", 0.0, 8.0, 0.5, ""),
    ("fade", "Fade in and out", 0.0, 2000.0, 100.0, "ms"),
    ("temperature", "Colour temperature", -100.0, 50.0, 5.0, ""),
    ("vibrance", "Vibrance", -100.0, 100.0, 5.0, "%"),
    ("flash_limit", "Limit flashes", 0.0, 100.0, 5.0, ""),
];

const STATES: [&str; 11] = [
    "relaying",
    "TV off",
    "waiting for the Sync Box",
    "Sync Box frames not understood",
    "paused",
    "needs setup",
    "calibrating",
    "showing markers",
    "showing test pattern",
    "updating firmware",
    "starting",
];

/// Puts a field into a JSON object.
fn set(object: &mut Value, key: &str, value: impl Into<Value>) {
    if let Some(map) = object.as_object_mut() {
        map.insert(key.to_owned(), value.into());
    }
}

impl Discovery<'_> {
    fn topic(&self, component: &str, object: &str) -> String {
        format!("{}/{component}/{}/{object}/config", self.prefix, self.id)
    }

    fn base_topic(&self, rest: &str) -> String {
        format!("{}/{rest}", self.base)
    }

    fn announce(&mut self, component: &str, object: &str, mut entity: Value) {
        set(&mut entity, "unique_id", format!("{}_{object}", self.id));
        set(&mut entity, "availability_topic", self.base_topic("status"));
        set(&mut entity, "payload_available", "online");
        set(&mut entity, "payload_not_available", "offline");
        let device = json!({
            "identifiers": [format!("fancy2wled_{}", self.id)],
            "name": "Fancy2WLED",
            "manufacturer": "Fancy2WLED",
            "model": "AtomS3 Lite relay",
            "sw_version": self.version,
            "configuration_url": self.url,
        });
        set(&mut entity, "device", device);
        let topic = self.topic(component, object);
        self.out.push((topic, entity.to_string()));
    }

    /// An empty retained message makes Home Assistant remove the entity.
    fn remove(&mut self, component: &str, object: &str) {
        let topic = self.topic(component, object);
        self.out.push((topic, String::new()));
    }

    fn with_state(&self, mut entity: Value, template: String) -> Value {
        set(&mut entity, "state_topic", self.base_topic("state"));
        set(&mut entity, "value_template", template);
        entity
    }

    fn switch_template(field: &str) -> String {
        format!("{{{{ 'ON' if value_json.{field} else 'OFF' }}}}")
    }

    fn value_template(field: &str) -> String {
        format!("{{{{ value_json.{field} }}}}")
    }

    fn performance(&mut self, on: bool) {
        for (object, name, unit, field, size) in PERF {
            if !on {
                self.remove("sensor", object);
                continue;
            }
            let mut entity = json!({
                "name": name,
                "state_topic": self.base_topic("perf"),
                "value_template": Self::value_template(field),
                "unit_of_measurement": unit,
                "state_class": "measurement",
                "entity_category": "diagnostic",
                "icon": "mdi:speedometer",
            });
            if size {
                set(&mut entity, "device_class", "data_size");
                set(&mut entity, "suggested_unit_of_measurement", "kB");
            }
            self.announce("sensor", object, entity);
        }
    }

    /// One light per target: on and off is "stream to this target", the slider its brightness compared with the others.
    fn targets(&mut self, s: &Settings) {
        for i in 0..MAX_TARGETS {
            let object = format!("target_{i}");
            self.remove("switch", &object);
            self.remove("number", &format!("target_{i}_trim"));
            let Some(target) = s.targets.get(i) else {
                self.remove("light", &object);
                continue;
            };
            let entity = json!({
                "name": target.name,
                "state_topic": self.base_topic("state"),
                "state_value_template": Self::switch_template(&format!("targets[{i}].on")),
                "command_topic": self.base_topic(&format!("target/{i}/set")),
                "payload_on": "ON",
                "payload_off": "OFF",
                "brightness_state_topic": self.base_topic("state"),
                "brightness_value_template": format!("{{{{ [value_json.targets[{i}].trim, 100] | min }}}}"),
                "brightness_command_topic": self.base_topic(&format!("target/{i}/trim/set")),
                "brightness_scale": 100,
                "icon": "mdi:led-strip-variant",
            });
            self.announce("light", &object, entity);
        }
    }

    fn sync_light(&mut self) {
        let entity = json!({
            "name": "Sync",
            "state_topic": self.base_topic("state"),
            "state_value_template": Self::switch_template("enabled"),
            "command_topic": self.base_topic("sync/set"),
            "payload_on": "ON",
            "payload_off": "OFF",
            "brightness_state_topic": self.base_topic("state"),
            "brightness_value_template": "{{ value_json.brightness }}",
            "brightness_command_topic": self.base_topic("look/brightness/set"),
            "brightness_scale": 100,
            "icon": "mdi:television-ambient-light",
        });
        self.announce("light", "sync", entity);
    }

    fn binary(&mut self, object: &str, name: &str, class: &str, field: &str) {
        let entity = json!({ "name": name, "device_class": class });
        let entity = self.with_state(entity, Self::switch_template(field));
        self.announce("binary_sensor", object, entity);
    }

    fn sensor(&mut self, object: &str, field: &str, entity: Value) {
        let entity = self.with_state(entity, Self::value_template(field));
        self.announce("sensor", object, entity);
    }

    fn status_entities(&mut self) {
        let state = json!({
            "name": "State",
            "device_class": "enum",
            "options": STATES,
            "icon": "mdi:information-outline",
        });
        self.sensor("state", "state", state);
        self.binary("sync_box", "Sync Box", "connectivity", "box_connected");
        // inferred from the picture being black for a while (the box sends no TV-off signal)
        self.binary("tv_on", "TV on", "power", "tv_on");
        // on: the box is sending, but nothing can be read (a firmware change?)
        self.binary(
            "box_problem",
            "Sync Box frames not understood",
            "problem",
            "box_problem",
        );
        let odd = json!({
            "name": "Frames not understood",
            "state_class": "total_increasing",
            "entity_category": "diagnostic",
            "icon": "mdi:alert-circle-outline",
        });
        self.sensor("frames_odd", "frames_odd", odd);
        self.binary("wled", "WLED", "connectivity", "wled_ok");
        self.binary("relaying", "Relaying", "running", "relaying");
        let rate = json!({
            "name": "Sync Box frame rate",
            "unit_of_measurement": "fps",
            "state_class": "measurement",
            "suggested_display_precision": 1,
            "icon": "mdi:speedometer",
        });
        self.sensor("box_fps", "box_fps", rate);
        let signal = json!({
            "name": "Wi-Fi signal",
            "device_class": "signal_strength",
            "unit_of_measurement": "dBm",
            "state_class": "measurement",
            "entity_category": "diagnostic",
        });
        self.sensor("rssi", "rssi", signal);
        let uptime = json!({
            "name": "Uptime",
            "device_class": "duration",
            "unit_of_measurement": "s",
            "entity_category": "diagnostic",
        });
        self.sensor("uptime", "uptime", uptime);
    }

    fn controls(&mut self) {
        for (object, name, minimum, maximum, step, unit) in NUMBERS {
            let mut entity = json!({
                "name": name,
                "command_topic": self.base_topic(&format!("look/{object}/set")),
                "min": number(minimum),
                "max": number(maximum),
                "step": number(step),
                "entity_category": "config",
                "icon": "mdi:tune",
            });
            if !unit.is_empty() {
                set(&mut entity, "unit_of_measurement", unit);
            }
            let entity = self.with_state(entity, Self::value_template(object));
            self.announce("number", object, entity);
        }
        for (object, name, icon) in [
            ("dither", "Dither", "mdi:blur"),
            ("snap_cuts", "Snap on scene cuts", "mdi:content-cut"),
        ] {
            let entity = json!({
                "name": name,
                "command_topic": self.base_topic(&format!("look/{object}/set")),
                "payload_on": "ON",
                "payload_off": "OFF",
                "entity_category": "config",
                "icon": icon,
            });
            let entity = self.with_state(entity, Self::switch_template(object));
            self.announce("switch", object, entity);
        }
        for (object, name, icon, restart) in [
            ("rainbow", "Rainbow test", "mdi:looks", false),
            ("stop_test", "Stop test", "mdi:stop", false),
            ("restart", "Restart", "mdi:restart", true),
        ] {
            let mut entity = json!({
                "name": name,
                "command_topic": self.base_topic(&format!("button/{object}/press")),
                "payload_press": "PRESS",
                "icon": icon,
            });
            if restart {
                set(&mut entity, "device_class", "restart");
                set(&mut entity, "entity_category", "config");
            }
            self.announce("button", object, entity);
        }
    }

    /// The picture's colour, for automations that colour any light (only while switched on).
    fn ambient(&mut self, on: bool) {
        if !on {
            self.remove("sensor", "ambient");
            return;
        }
        let entity = json!({
            "name": "Ambient colour",
            "state_topic": self.base_topic("ambient"),
            "value_template": "{{ value_json.hex }}",
            "json_attributes_topic": self.base_topic("ambient"),
            "icon": "mdi:palette",
        });
        self.announce("sensor", "ambient", entity);
    }

    /// Every message, in the order the C++ firmware sent them.
    pub(super) fn all(mut self, s: &Settings) -> Vec<(String, String)> {
        // the debug sensors are announced, or removed again when the switch is off
        self.performance(s.mqtt.performance);
        self.targets(s);
        // the sync switch and the brightness number became the Sync light
        self.remove("switch", "sync");
        self.remove("number", "brightness");
        self.sync_light();
        self.status_entities();
        self.controls();
        self.ambient(s.mqtt.ambient > 0);
        self.out
    }
}
