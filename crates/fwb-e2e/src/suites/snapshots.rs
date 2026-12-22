//! Exact colours for still pictures: every layout and colour setting. `--record` writes the frames the reference
//! firmware produces; otherwise the relay must produce the same frames, to within one level of rounding.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sim::sync_box::distinct;
use crate::{Context, Res};

struct Scenario {
    name: String,
    feature: u8,
    /// Merged into the neutral settings; `target` and `layout` into the one target.
    change: Value,
}

fn scenario(name: impl Into<String>, feature: u8, change: Value) -> Scenario {
    Scenario {
        name: name.into(),
        feature,
        change,
    }
}

fn layouts() -> Vec<Scenario> {
    let mut list = Vec::new();
    for edge in ["top", "right", "bottom", "left"] {
        list.push(scenario(
            format!("linear {edge}"),
            13,
            json!({ "layout": { "edge": edge } }),
        ));
        let reversed = json!({ "layout": { "edge": edge, "led0Right": true } });
        list.push(scenario(format!("linear {edge} reversed"), 13, reversed));
    }
    let span =
        |percent: u32| json!({ "layout": { "spanFirst": 15, "spanLast": 44 }, "look": { "smoothOut": percent } });
    for percent in [0, 50, 100] {
        list.push(scenario(format!("TV part, smooth beyond {percent}"), 17, span(percent)));
    }
    for corner in 0..4 {
        for ccw in [false, true] {
            let change = json!({ "layout": { "type": "loop", "corner": corner, "ccw": ccw } });
            list.push(scenario(format!("loop corner {corner} ccw {ccw}"), 14, change));
        }
    }
    let sides = json!({ "layout": { "type": "loop", "sides": [22, 8, 20, 10], "shift": 5 } });
    list.push(scenario("loop with sides and shift", 14, sides));
    for mode in ["average", "dominant", "ambient", "lightest"] {
        for zones in ["all", "top", "right", "bottom", "left"] {
            let change = json!({ "layout": { "type": "single", "single": mode, "zones": zones } });
            list.push(scenario(format!("single {mode} of {zones}"), 15, change));
        }
    }
    for edge in ["top", "left"] {
        let change = json!({ "layout": { "edge": edge }, "box": { "layout": "newer" } });
        list.push(scenario(format!("newer box, {edge}"), 5, change));
    }
    list.push(scenario("mirrored box", 4, json!({ "box": { "mirror": true } })));
    for sharp in [50, 100] {
        list.push(scenario(
            format!("sharp edges {sharp}"),
            17,
            json!({ "target": { "sharp": sharp } }),
        ));
    }
    list
}

fn looks() -> Vec<Scenario> {
    let mut list = Vec::new();
    for (key, values) in [
        ("brightness", vec![0.5, 1.5]),
        ("gamma", vec![0.7, 2.2]),
        ("saturation", vec![0.0, 2.0]),
        ("temperature", vec![-60.0, 40.0]),
        ("vibrance", vec![-50.0, 60.0]),
    ] {
        for value in values {
            list.push(scenario(
                format!("{key} {value}"),
                18,
                json!({ "look": { key: value } }),
            ));
        }
    }
    for levels in ["restore", "video"] {
        let change = json!({ "look": { "levels": levels, "boxSpeed": 100 } });
        list.push(scenario(format!("box levels {levels}"), 18, change));
    }
    let target = |change: Value| json!({ "target": change });
    list.push(scenario("target brightness", 19, target(json!({ "trim": 0.5 }))));
    list.push(scenario("target saturation", 19, target(json!({ "sat": 1.8 }))));
    list.push(scenario(
        "white balance",
        19,
        target(json!({ "white": [1.2, 1.0, 0.8] })),
    ));
    list.push(scenario("vivid blending", 19, target(json!({ "vivid": true }))));
    list.push(scenario("linear light", 19, target(json!({ "linear": true }))));
    list.push(scenario("blur", 19, target(json!({ "blur": 5 }))));
    let dark = json!({ "target": { "darkOutside": true }, "layout": { "spanFirst": 15, "spanLast": 44 } });
    list.push(scenario("dark outside the TV", 19, dark));
    list
}

/// Puts the keys of `change` into the settings.
fn merge(settings: &mut Value, change: &Value) {
    for section in ["look", "box", "target", "layout"] {
        let Some(keys) = change[section].as_object() else {
            continue;
        };
        let into = match section {
            "target" => &mut settings["targets"][0],
            "layout" => &mut settings["targets"][0]["layout"],
            _ => &mut settings[section],
        };
        for (key, value) in keys {
            into[key.as_str()] = value.clone();
        }
    }
}

fn file() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("snapshots/output.json")
}

fn hex(data: &[u8]) -> String {
    data.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The largest difference between the frame and the recorded one; `None` when the sizes differ.
fn difference(data: &[u8], recorded: &str) -> Option<u8> {
    if recorded.len() != data.len() * 2 {
        return None;
    }
    let mut worst = 0;
    for (byte, pair) in data.iter().zip(recorded.as_bytes().as_chunks::<2>().0) {
        let want = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        worst = worst.max(byte.abs_diff(want));
    }
    Some(worst)
}

pub(crate) fn run(context: &mut Context) -> Res<()> {
    let recorded: BTreeMap<String, String> = if context.record {
        BTreeMap::new()
    } else {
        let text = std::fs::read(file()).map_err(|e| format!("no recorded frames ({e}): run with --record once"))?;
        serde_json::from_slice(&text)?
    };
    let mut seen = BTreeMap::new();
    context.sync_box.show(distinct());
    for Scenario { name, feature, change } in layouts().into_iter().chain(looks()) {
        std::thread::sleep(Duration::from_millis(60));
        context.apply(|settings| merge(settings, &change))?;
        // a frame identical to the one before is only sent again after a second (the keep-alive)
        std::thread::sleep(Duration::from_millis(150));
        let settled = context.wled.next_frame(0, Instant::now(), Duration::from_millis(1400));
        let Some(frame) = settled.or_else(|| context.wled.latest(0)) else {
            context.report.check(feature, &name, false, "no frame");
            continue;
        };
        if context.record {
            let lit = frame.data.iter().any(|&b| b > 0);
            context
                .report
                .check(feature, &format!("{name} (recorded)"), lit, "all black");
        } else if let Some(want) = recorded.get(&name) {
            let worst = difference(&frame.data, want);
            let ok = worst.is_some_and(|w| w <= 1);
            context
                .report
                .check(feature, &name, ok, format!("differs by {worst:?}"));
        } else {
            context.report.check(feature, &name, false, "nothing recorded");
        }
        seen.insert(name, hex(&frame.data));
    }
    if context.record {
        std::fs::create_dir_all(file().parent().ok_or("no folder")?)?;
        let mut text = serde_json::to_string_pretty(&seen)?;
        text.push('\n');
        std::fs::write(file(), text)?;
        println!("  recorded {} frames", seen.len());
    }
    Ok(())
}
