//! Home Assistant over MQTT: the board is pointed at our broker, then at its own again.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sim::sync_box::solid;
use crate::sim::wait_for;
use crate::{Context, Res};

const BASE: &str = "fwb-e2e";
const WAIT: Duration = Duration::from_secs(5);

/// Every entity the relay announces, as `component/object`, besides one `light/target_<n>` per target.
const ENTITIES: &[&str] = &[
    "binary_sensor/box_problem",
    "binary_sensor/relaying",
    "binary_sensor/sync_box",
    "binary_sensor/tv_on",
    "binary_sensor/wled",
    "button/rainbow",
    "button/restart",
    "button/stop_test",
    "light/sync",
    "number/adaptive",
    "number/black_cut",
    "number/boost",
    "number/box_speed",
    "number/fade",
    "number/flash_limit",
    "number/gamma",
    "number/hold_steady",
    "number/motion",
    "number/output_rate",
    "number/saturation",
    "number/smooth_out",
    "number/smoothing",
    "number/temperature",
    "number/vibrance",
    "sensor/ambient",
    "sensor/box_fps",
    "sensor/frames_odd",
    "sensor/rssi",
    "sensor/state",
    "sensor/uptime",
    "switch/dither",
    "switch/snap_cuts",
];

pub(crate) fn run(context: &mut Context) -> Res<()> {
    // saving while a preview is on would save the preview too
    context.board.revert()?;
    context.broker.clear();
    let start = Instant::now();
    let host = context.board.own_ip.to_string();
    // the user name is left out, so the relay sends no password to our broker; the stored one is kept
    context.board.post_ok(
        "/api/config",
        &json!({ "mqtt": { "enabled": true, "host": host, "port": 1883, "user": "", "base": BASE,
                           "discovery": "homeassistant", "perf": false, "ambient": "average" } }),
    )?;
    let outcome = session(context, start);
    let original = context.original["mqtt"].clone();
    context.board.revert()?;
    context.board.post_ok("/api/config", &json!({ "mqtt": original }))?;
    context.broker.drop_client();
    outcome
}

fn session(context: &mut Context, start: Instant) -> Res<()> {
    let online = context
        .broker
        .wait_message(&format!("{BASE}/status"), start, Duration::from_secs(20));
    let ok = online.as_ref().is_some_and(|m| m.payload == "online" && m.retain);
    context
        .report
        .check(35, "announces itself online", ok, "no status message");
    if !ok {
        return Ok(());
    }
    let id = context.board.status()?["id"].as_str().unwrap_or_default().to_owned();
    let hello = context.broker.hello().unwrap_or_default();
    let will = hello.will_topic == format!("{BASE}/status") && hello.will_message == "offline";
    context.report.check(
        35,
        "client id and last will",
        will && hello.client_id == format!("fancy2wled-{id}"),
        &hello.client_id,
    );
    let base = context.board.status()?["mqtt"].clone();
    context.report.check(
        35,
        "status shows the broker link",
        base["connected"] == true && base["base"] == BASE,
        &base,
    );

    context.apply(|_| {})?;
    context.sync_box.show(solid([90, 45, 20]));
    discovery(context, start, &id);
    state_and_ambient(context);
    commands(context)?;
    performance(context, &id)
}

fn discovery(context: &mut Context, start: Instant, id: &str) {
    let prefix = |m: &str| {
        m.strip_prefix("homeassistant/")?
            .strip_suffix("/config")
            .map(str::to_owned)
    };
    let targets = context.original["targets"].as_array().map_or(0, Vec::len);
    let lights = (0..targets).map(|n| format!("light/target_{n}"));
    let want: BTreeSet<String> = ENTITIES.iter().map(|e| (*e).to_owned()).chain(lights).collect();
    // the entities announced so far, and whether each message is right
    let announced = |context: &Context| {
        let mut seen = BTreeSet::new();
        let mut sound = true;
        for message in context.broker.messages_since(start) {
            let Some(topic) = prefix(&message.topic) else { continue };
            if message.payload.is_empty() {
                continue; // an entity being removed
            }
            let mut parts = topic.split('/');
            let (Some(component), Some(node), Some(object)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let config: Value = serde_json::from_str(&message.payload).unwrap_or(Value::Null);
            sound &= node == id
                && message.retain
                && config["unique_id"] == format!("{id}_{object}").as_str()
                && config["availability_topic"] == format!("{BASE}/status").as_str()
                && config["device"]["identifiers"][0] == format!("fancy2wled_{id}").as_str();
            seen.insert(format!("{component}/{object}"));
        }
        (seen, sound)
    };
    // a board sends them a few at a time, between removals: wait for the entities, not for a number of messages
    wait_for(WAIT, || want.is_subset(&announced(context).0));
    std::thread::sleep(Duration::from_millis(500));
    let (seen, sound) = announced(context);
    let missing: Vec<&String> = want.difference(&seen).collect();
    let extra: Vec<&String> = seen.difference(&want).collect();
    let ok = missing.is_empty() && extra.is_empty();
    context.report.check(
        35,
        "announces every entity",
        ok,
        format!("missing {missing:?}, extra {extra:?}"),
    );
    context.report.check(
        35,
        "each with its id, availability and device",
        sound,
        "a discovery message is wrong",
    );
    let mut filters = context.broker.subscriptions();
    filters.sort();
    let want = [
        "button/+/press",
        "look/+/set",
        "sync/set",
        "target/+/set",
        "target/+/trim/set",
    ]
    .map(|f| format!("{BASE}/{f}"));
    context.report.check(
        35,
        "subscribes to its commands",
        filters == want,
        format!("{filters:?}"),
    );
}

fn state_and_ambient(context: &mut Context) {
    let topic = format!("{BASE}/state");
    wait_for(Duration::from_secs(15), || {
        context
            .broker
            .latest(&topic)
            .is_some_and(|m| m.payload.contains("\"state\":\"relaying\""))
    });
    let state: Value = context
        .broker
        .latest(&topic)
        .and_then(|m| serde_json::from_str(&m.payload).ok())
        .unwrap_or_default();
    for key in [
        "state",
        "box_connected",
        "box_problem",
        "tv_on",
        "frames_odd",
        "box_fps",
        "wled_ok",
        "wled_leds",
        "rssi",
        "uptime",
        "enabled",
        "brightness",
        "gamma",
        "saturation",
        "smoothing",
        "boost",
        "smooth_out",
        "box_speed",
        "motion",
        "adaptive",
        "snap_cuts",
        "output_rate",
        "black_cut",
        "hold_steady",
        "dither",
        "fade",
        "temperature",
        "vibrance",
        "flash_limit",
        "relaying",
        "targets",
    ] {
        context
            .report
            .check(35, &format!("state has {key}"), state.get(key).is_some(), "missing");
    }
    context
        .report
        .check(35, "state says relaying", state["state"] == "relaying", &state["state"]);
    let topic = format!("{BASE}/ambient");
    let picture = r##"{"r":90,"g":45,"b":20,"hex":"#5a2d14"}"##;
    let ok = wait_for(WAIT, || {
        context.broker.latest(&topic).is_some_and(|m| m.payload == picture)
    });
    let got = context.broker.latest(&topic).map(|m| m.payload);
    context.report.check(36, "ambient colour", ok, format!("{got:?}"));
}

/// Sends a command and waits until the settings show its effect.
fn command(context: &mut Context, topic: &str, payload: &str, pointer: &str, want: &Value) -> Res<()> {
    context.broker.publish(&format!("{BASE}/{topic}"), payload)?;
    let applied = wait_for(Duration::from_secs(3), || {
        context.board.config().is_ok_and(|c| same(c.pointer(pointer), want))
    });
    let got = context.board.config()?.pointer(pointer).cloned();
    context
        .report
        .check(35, &format!("{topic} {payload}"), applied, format!("{got:?}"));
    Ok(())
}

fn same(got: Option<&Value>, want: &Value) -> bool {
    match (got.and_then(Value::as_f64), want.as_f64()) {
        (Some(got), Some(want)) => (got - want).abs() < 0.001,
        _ => got == Some(want),
    }
}

fn commands(context: &mut Context) -> Res<()> {
    for (name, payload, key, want) in [
        ("brightness", "50", "brightness", json!(0.5)),
        ("gamma", "1.8", "gamma", json!(1.8)),
        ("saturation", "150", "saturation", json!(1.5)),
        ("smoothing", "20", "smoothing", json!(0.2)),
        ("boost", "40", "boost", json!(0.4)),
        ("smooth_out", "25", "smoothOut", json!(25)),
        ("box_speed", "75", "boxSpeed", json!(75)),
        ("motion", "30", "motion", json!(30)),
        ("adaptive", "35", "adaptive", json!(35)),
        ("output_rate", "45", "fps", json!(45)),
        ("black_cut", "3", "blackCut", json!(3)),
        ("hold_steady", "1.5", "deadband", json!(1.5)),
        ("fade", "300", "fadeMs", json!(300)),
        ("temperature", "-20", "temperature", json!(-20)),
        ("vibrance", "15", "vibrance", json!(15)),
        ("flash_limit", "10", "flashLimit", json!(10)),
        ("dither", "ON", "dither", json!(true)),
        ("snap_cuts", "ON", "snapCuts", json!(true)),
    ] {
        command(
            context,
            &format!("look/{name}/set"),
            payload,
            &format!("/look/{key}"),
            &want,
        )?;
    }
    for (topic, payload) in [
        ("look/brightness/set", "900"),
        ("look/gamma/set", "banana"),
        ("sync/set", "maybe"),
    ] {
        let before = context.board.config()?;
        context.broker.publish(&format!("{BASE}/{topic}"), payload)?;
        std::thread::sleep(Duration::from_millis(600));
        let unchanged = context.board.config()? == before;
        context.report.check(
            35,
            &format!("{topic} {payload} is ignored"),
            unchanged,
            "settings changed",
        );
    }
    command(context, "sync/set", "OFF", "/relay/enabled", &json!(false))?;
    command(context, "sync/set", "ON", "/relay/enabled", &json!(true))?;
    command(context, "target/0/set", "OFF", "/targets/0/enabled", &json!(false))?;
    command(context, "target/0/set", "ON", "/targets/0/enabled", &json!(true))?;
    command(context, "target/0/trim/set", "80", "/targets/0/trim", &json!(0.8))?;
    context
        .broker
        .publish(&format!("{BASE}/button/rainbow/press"), "PRESS")?;
    let shown = wait_for(Duration::from_secs(3), || {
        context
            .board
            .status()
            .is_ok_and(|s| s["state"] == "showing test pattern")
    });
    context.report.check(35, "rainbow button", shown, "no test pattern");
    context
        .broker
        .publish(&format!("{BASE}/button/stop_test/press"), "PRESS")?;
    let stopped = wait_for(Duration::from_secs(3), || {
        context
            .board
            .status()
            .is_ok_and(|s| s["state"] != "showing test pattern")
    });
    context.report.check(35, "stop button", stopped, "still showing");
    Ok(())
}

fn performance(context: &mut Context, id: &str) -> Res<()> {
    context.board.revert()?;
    let start = Instant::now();
    context
        .board
        .post_ok("/api/config", &json!({ "mqtt": { "perf": true } }))?;
    let stats = context
        .broker
        .wait_message(&format!("{BASE}/perf"), start, Duration::from_secs(20));
    let body: Value = stats
        .and_then(|m| serde_json::from_str(&m.payload).ok())
        .unwrap_or_default();
    for key in [
        "cpu0",
        "cpu1",
        "loop_busy",
        "frame_avg_ms",
        "out_fps",
        "age_avg_ms",
        "heap_free",
        "gap_hist",
    ] {
        context.report.check(
            36,
            &format!("statistics have {key}"),
            body.get(key).is_some(),
            "missing",
        );
    }
    let sensor = format!("homeassistant/sensor/{id}/perf_cpu0/config");
    let announced = context.broker.latest(&sensor).is_some_and(|m| !m.payload.is_empty());
    context
        .report
        .check(36, "statistics sensors are announced", announced, "not announced");
    let off = Instant::now();
    context
        .board
        .post_ok("/api/config", &json!({ "mqtt": { "perf": false } }))?;
    let removed = wait_for(Duration::from_secs(20), || {
        context
            .broker
            .messages_since(off)
            .iter()
            .any(|m| m.topic == sensor && m.payload.is_empty())
    });
    context
        .report
        .check(36, "and removed again", removed, "still announced");
    Ok(())
}
