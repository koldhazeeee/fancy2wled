//! Validation and clamping of settings, all as live previews. The error texts are part of the compatibility contract.

use serde_json::{Value, json};

use crate::{Context, Res};

pub(crate) fn run(context: &mut Context) -> Res<()> {
    context.apply(|_| {})?;
    refused(context)?;
    clamped(context)?;
    preview_is_not_saved(context)
}

fn expect(context: &mut Context, body: &Value, message: &str) -> Res<()> {
    let mut body = body.clone();
    body["preview"] = json!(true);
    let reply = context.board.post("/api/config", &body)?;
    let ok = reply.status == 400 && reply.error() == message;
    context.report.check(
        31,
        &format!("refused: {message}"),
        ok,
        format!("{} {}", reply.status, reply.error()),
    );
    Ok(())
}

fn refused(context: &mut Context) -> Res<()> {
    let ip = context.board.own_ip.to_string();
    let cases = [
        (json!({ "targets": [] }), "There can be 1 to 4 targets"),
        (
            json!({ "wled": { "count": 1001 } }),
            "A target can have at most 1000 LEDs",
        ),
        (
            json!({ "wled": { "brightness": 300 } }),
            "WLED brightness must be -1 (leave) or 0-255",
        ),
        (
            json!({ "wled": { "start": -1 } }),
            "First LED must be between 0 and 20000",
        ),
        (
            json!({ "wled": { "host": "a b" } }),
            "WLED address may only contain letters, digits, dots and dashes",
        ),
        (json!({ "name": "" }), "The target name must be 1 to 24 characters"),
        (
            json!({ "name": "no!" }),
            "The target name may only contain letters, digits, spaces, - _ and .",
        ),
        (json!({ "kind": "x" }), "The target type must be wled or govee"),
        (json!({ "target": 7, "name": "a" }), "There is no target 8"),
        (
            json!({ "white": [1, 1] }),
            "white must be three numbers (red, green, blue gains, 0.5 to 1.5)",
        ),
        (json!({ "layout": { "type": "x" } }), "Unknown layout type"),
        (
            json!({ "layout": { "single": "x" } }),
            "single must be average, dominant, ambient or lightest",
        ),
        (
            json!({ "layout": { "zones": "x" } }),
            "zones must be all, top, right, bottom or left",
        ),
        (
            json!({ "layout": { "edge": "x" } }),
            "edge must be top, right, bottom or left",
        ),
        (json!({ "layout": { "corner": 4 } }), "Corner must be 0-3"),
        (
            json!({ "layout": { "spanFirst": 9, "spanLast": 3 } }),
            "The right-edge LED must come after the left-edge LED",
        ),
        (
            json!({ "layout": { "sides": [1, -1, 1, 1] } }),
            "LEDs per side cannot be negative",
        ),
        (
            json!({ "layout": { "sides": [1, 1, 1, 1] } }),
            "LEDs per side must be four numbers that add up to the number of LEDs (or leave all four blank)",
        ),
        (
            json!({ "box": { "host": "nonsense" } }),
            "The Sync Box address must be an IP address like 192.168.1.10 (or empty to accept any box)",
        ),
        (json!({ "box": { "layout": "x" } }), "box.layout must be first or newer"),
        (
            json!({ "look": { "levels": "x" } }),
            "levels must be sent, restore or video",
        ),
        (
            json!({ "relay": { "tvOff": { "mode": "x" } } }),
            "When the TV is off: choose off, handback or nothing",
        ),
        (
            json!({ "relay": { "tvOff": { "seconds": 2 } } }),
            "The TV-off delay must be between 3 and 600 seconds",
        ),
        (
            json!({ "kind": "govee", "wled": { "host": "light.local" } }),
            "A Govee light is addressed by its IP address (for example 192.168.1.60), not a name.",
        ),
        (
            json!({ "kind": "govee", "wled": { "host": ip, "count": 61 } }),
            "A Govee light can have at most 60 segments",
        ),
        (
            json!({ "kind": "govee", "wled": { "host": ip, "count": 10, "brightness": 101 } }),
            "Govee brightness must be -1 (leave it) or 1-100 percent",
        ),
    ];
    for (body, message) in &cases {
        expect(context, body, message)?;
    }
    let many: Vec<Value> = (0..3)
        .map(|i| crate::wled_target(context.board.own_ip, &format!("T{i}"), i * 1000, 900))
        .collect();
    expect(
        context,
        &json!({ "targets": many }),
        "The targets have 2700 LEDs in total; the limit is 2000",
    )
}

fn clamped(context: &mut Context) -> Res<()> {
    context.board.preview(&json!({
        "look": { "brightness": 9, "gamma": 0, "saturation": -1, "smoothing": 1, "boost": 2, "fps": 500,
                  "fadeMs": 9999, "temperature": -500, "deadband": 99, "blackCut": 99, "boxSpeed": 1 },
        "sharp": 500, "sat": 9, "blur": 99, "trim": 9, "white": [0, 9, 1]
    }))?;
    let config = context.board.config()?;
    let look = &config["look"];
    let target = &config["targets"][0];
    for (name, got, want) in [
        ("brightness", &look["brightness"], 2.0),
        ("gamma", &look["gamma"], 0.3),
        ("saturation", &look["saturation"], 0.0),
        ("smoothing", &look["smoothing"], 0.95),
        ("boost", &look["boost"], 1.0),
        ("fps", &look["fps"], 60.0),
        ("fadeMs", &look["fadeMs"], 2000.0),
        ("temperature", &look["temperature"], -100.0),
        ("deadband", &look["deadband"], 8.0),
        ("blackCut", &look["blackCut"], 10.0),
        ("boxSpeed", &look["boxSpeed"], 10.0),
        ("sharp", &target["sharp"], 100.0),
        ("sat", &target["sat"], 3.0),
        ("blur", &target["blur"], 20.0),
        ("trim", &target["trim"], 2.0),
        ("white red", &target["white"][0], 0.5),
        ("white green", &target["white"][1], 1.5),
    ] {
        let close = got.as_f64().is_some_and(|g| (g - want).abs() < 0.001);
        context
            .report
            .check(31, &format!("{name} is limited to {want}"), close, got);
    }
    let pasted = format!("  HTTP://{}/ ", context.board.own_ip);
    context.board.preview(&json!({ "wled": { "host": pasted } }))?;
    let host = context.board.config()?["targets"][0]["wled"]["host"].clone();
    let want = context.board.own_ip.to_string();
    context
        .report
        .check(31, "a pasted address is tidied", host == want.as_str(), &host);
    Ok(())
}

fn preview_is_not_saved(context: &mut Context) -> Res<()> {
    context.board.revert()?;
    let config = context.board.config()?;
    let same = crate::state::settings_only(&config) == crate::state::settings_only(&context.original);
    context
        .report
        .check(31, "revert drops the preview", same, "settings differ");
    let usage = context.board.post_ok(
        "/api/usage",
        &json!({ "target": 0, "wled": { "count": 24 }, "layout": { "type": "loop" } }),
    )?;
    let sum: f64 = usage["zones"]
        .as_array()
        .map_or(0.0, |z| z.iter().filter_map(Value::as_f64).sum());
    context.report.check(
        17,
        "usage of an unsaved edit",
        usage["leds"] == 24 && (sum - 24.0).abs() < 0.5,
        &usage,
    );
    let unchanged = context.board.config()?["targets"][0]["wled"]["count"] == config["targets"][0]["wled"]["count"];
    context
        .report
        .check(17, "usage stores nothing", unchanged, "the count changed");
    Ok(())
}
