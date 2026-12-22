//! Commands from Home Assistant: the same ranges as the entities announce; anything else is ignored, never guessed.

use serde_json::{Map, Value, json};

use super::Around;
use crate::api::After;
use crate::store::Store;

/// ON / OFF, also as 1 / 0 or true / false.
fn switch(payload: &str) -> Option<bool> {
    let p = payload.trim();
    if p.eq_ignore_ascii_case("on") || p == "1" || p.eq_ignore_ascii_case("true") {
        Some(true)
    } else if p.eq_ignore_ascii_case("off") || p == "0" || p.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// The whole payload as a number ("banana" or "12abc" are refused, not read as 0).
fn parse_number(payload: &str) -> Option<f32> {
    let p = payload.trim();
    if p.is_empty() || p.len() > 16 {
        return None;
    }
    p.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// The setting a `look/<name>/set` command changes.
fn look(name: &str, payload: &str) -> Option<(&'static str, Value)> {
    if name == "dither" || name == "snap_cuts" {
        let p = payload.trim();
        let on = p.eq_ignore_ascii_case("on");
        if !on && !p.eq_ignore_ascii_case("off") {
            return None;
        }
        let key = if name == "dither" { "dither" } else { "snapCuts" };
        return Some((key, json!(on)));
    }
    // the setting, its range as announced, and the divisor to its stored unit
    let (key, low, high, per) = match name {
        "brightness" => ("brightness", 0.0, 100.0, 100.0),
        "gamma" => ("gamma", 0.6, 2.4, 1.0),
        "saturation" => ("saturation", 0.0, 200.0, 100.0),
        "smoothing" => ("smoothing", 0.0, 90.0, 100.0),
        "boost" => ("boost", 0.0, 100.0, 100.0),
        "smooth_out" => ("smoothOut", 0.0, 100.0, 1.0),
        "box_speed" => ("boxSpeed", 10.0, 100.0, 1.0),
        "motion" => ("motion", 0.0, 100.0, 1.0),
        "adaptive" => ("adaptive", 0.0, 100.0, 1.0),
        "output_rate" => ("fps", 20.0, 60.0, 1.0),
        "black_cut" => ("blackCut", 0.0, 10.0, 1.0),
        "hold_steady" => ("deadband", 0.0, 8.0, 1.0),
        "fade" => ("fadeMs", 0.0, 2000.0, 1.0),
        "temperature" => ("temperature", -100.0, 50.0, 1.0),
        "vibrance" => ("vibrance", -100.0, 100.0, 1.0),
        "flash_limit" => ("flashLimit", 0.0, 100.0, 1.0),
        _ => return None,
    };
    let value = parse_number(payload).filter(|v| (low..=high).contains(v))?;
    Some((key, json!(f64::from(value / per))))
}

/// The change for `target/<n>/set` and `target/<n>/trim/set`.
fn target(rest: &str, payload: &str, targets: usize) -> Option<Value> {
    let (index, tail) = rest.split_once('/')?;
    let n: usize = index.parse().ok()?;
    if n.to_string() != index || n >= targets {
        return None;
    }
    match tail {
        "set" => Some(json!({ "target": n, "enabled": switch(payload)? })),
        "trim/set" => {
            let value = parse_number(payload).filter(|v| (0.0..=150.0).contains(v))?;
            Some(json!({ "target": n, "trim": f64::from(value / 100.0) }))
        }
        _ => None,
    }
}

/// Applies the command on topic `<base>/<rest>`: `None` when it is not one (nothing changes).
pub(super) fn apply<S: Store>(around: &mut Around<'_, S>, rest: &str, payload: &str) -> Option<After> {
    let change = if rest == "sync/set" {
        json!({ "relay": { "enabled": switch(payload)? } })
    } else if let Some(rest) = rest.strip_prefix("target/") {
        target(rest, payload, around.app.live().targets.len())?
    } else if let Some(name) = rest.strip_prefix("look/").and_then(|r| r.strip_suffix("/set")) {
        let (key, value) = look(name, payload)?;
        json!({ "look": Map::from_iter([(key.to_owned(), value)]) })
    } else {
        let button = rest.strip_prefix("button/")?.strip_suffix("/press")?;
        let now = around.now();
        return match button {
            "rainbow" => {
                around.relay().test_pattern(None, 60, now);
                Some(After::Nothing)
            }
            "stop_test" => {
                around.relay().test_pattern(None, 0, now);
                around.app.revert();
                crate::sync(around.app, around.relay);
                Some(After::Nothing)
            }
            "restart" => Some(After::Restart),
            _ => None,
        };
    };
    // a live preview the page has open is not saved with it
    around.app.change(&change, around.now_ms).ok()?;
    crate::sync(around.app, around.relay);
    Some(After::Nothing)
}
