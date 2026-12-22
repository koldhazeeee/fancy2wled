//! A Govee light: check and scan, streaming per segment, the rate limit and putting it back.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sim::govee::{Light, SKU};
use crate::sim::sync_box::solid;
use crate::sim::wait_for;
use crate::{Context, Res};

pub(crate) fn run(context: &mut Context) -> Res<()> {
    check_and_scan(context)?;
    stream_and_restore(context)
}

fn check_and_scan(context: &mut Context) -> Res<()> {
    let before = Light {
        on: true,
        brightness: 44,
        colour: [1, 2, 3],
    };
    context.govee.set_light(before);
    let ip = context.board.own_ip;
    let info = context.board.get_json(&format!("/api/govee/info?host={ip}"))?;
    let ok = info["sku"] == SKU && info["on"] == true && info["bri"] == 44;
    context.report.check(27, "check a light", ok, &info);
    let found = context.board.get_json("/api/govee/discover")?;
    let ours = found["devices"]
        .as_array()
        .is_some_and(|list| list.iter().any(|d| d["ip"] == ip.to_string().as_str()));
    context.report.check(
        27,
        "scan finds it",
        ours,
        format!("{} devices", found["devices"].as_array().map_or(0, Vec::len)),
    );
    let name = context.board.get_as_page("/api/govee/info?host=not-an-ip")?;
    context
        .report
        .check(27, "a name is refused", name.status == 502, name.status);
    Ok(())
}

fn govee_target(ip: &str) -> Value {
    json!({
        "name": "E2E G", "kind": "govee", "enabled": true, "trim": 1.0, "sharp": 100, "sat": 1.0, "vivid": false,
        "darkOutside": false, "blur": 0, "linear": false, "white": [1.0, 1.0, 1.0],
        "wled": { "host": ip, "start": 0, "count": 10, "turnOn": true, "restore": true, "brightness": 60 },
        "layout": { "type": "linear", "edge": "top", "led0Right": false, "spanFirst": -1, "spanLast": -1,
                    "corner": 0, "ccw": false, "sides": [0, 0, 0, 0], "shift": 0 }
    })
}

fn stream_and_restore(context: &mut Context) -> Res<()> {
    let before = Light {
        on: false,
        brightness: 30,
        colour: [9, 8, 7],
    };
    context.govee.set_light(before);
    let ip = context.board.own_ip.to_string();
    let start = Instant::now();
    context.apply(|s| s["targets"] = json!([govee_target(&ip)]))?;
    context.sync_box.show(solid([120, 60, 30]));
    let streaming = wait_for(Duration::from_secs(8), || !context.govee.frames_since(start).is_empty());
    context.report.check(28, "streams to the light", streaming, "no frames");
    let frame = context.govee.frames_since(start).pop().unwrap_or_default();
    let right = frame.len() == 10 && frame.iter().all(|c| *c == [120, 60, 30]);
    context
        .report
        .check(28, "one colour per segment", right, format!("{frame:?}"));
    let light = context.govee.light();
    context.report.check(
        28,
        "switched on at the set brightness",
        light.on && light.brightness == 60,
        format!("{light:?}"),
    );
    context.report.check(
        28,
        "streaming switched on",
        context.govee.stream_since(start).contains(&true),
        "never",
    );

    // a picture that changes all the time must not flood the light
    let from = Instant::now();
    for n in 0..50_u8 {
        context.sync_box.show(solid([n * 5, 100, 200]));
        std::thread::sleep(Duration::from_millis(60));
    }
    let frames = context.govee.frames_since(from).len();
    context.report.check(
        28,
        "at most about twelve frames a second",
        (10..=40).contains(&frames),
        frames,
    );

    let stop = Instant::now();
    context.board.preview(&json!({ "relay": { "enabled": false } }))?;
    let restored = wait_for(Duration::from_secs(12), || context.govee.light() == before);
    context.report.check(
        28,
        "put back as it was",
        restored,
        format!("{:?}", context.govee.light()),
    );
    context.report.check(
        28,
        "streaming switched off",
        context.govee.stream_since(stop).contains(&false),
        "never",
    );
    let colour = context
        .govee
        .commands_since(stop)
        .into_iter()
        .find(|(c, _)| c == "colorwc");
    let restored = colour.is_some_and(|(_, d)| d["color"] == json!({ "r": 9, "g": 8, "b": 7 }));
    context
        .report
        .check(28, "its colour is sent back", restored, "no colorwc command");
    Ok(())
}
