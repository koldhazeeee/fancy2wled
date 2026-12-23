//! Settings as `GET /api/config` shows them.

use fwb_core::layout::{self, Geometry};
use fwb_core::single;
use serde_json::{Value, json};

use crate::json::number;
use crate::settings::{LayoutType, Settings, Target, TargetKind};
use crate::tables;

pub(crate) const EDGES: [&str; 4] = ["top", "right", "bottom", "left"];
pub(crate) const MODES: [&str; 4] = ["average", "dominant", "ambient", "lightest"];
pub(crate) const ZONE_SETS: [&str; 5] = ["all", "top", "right", "bottom", "left"];
pub(crate) const LAYOUTS: [&str; 4] = ["linear", "loop", "table", "single"];
pub(crate) const LEVELS: [&str; 3] = ["sent", "restore", "video"];
pub(crate) const TV_MODES: [&str; 3] = ["nothing", "handback", "off"];
pub(crate) const AMBIENT: [&str; 5] = ["off", "average", "dominant", "ambient", "lightest"];
pub(crate) const BOX_LAYOUTS: [&str; 2] = ["first", "newer"];

/// The name for a stored index, the first when it is out of range.
fn name(names: &[&'static str], index: i32) -> &'static str {
    usize::try_from(index)
        .ok()
        .and_then(|i| names.get(i))
        .or_else(|| names.first())
        .copied()
        .unwrap_or_default()
}

/// Cut to `steps` parts per unit, rounding half up as the C++ firmware did.
pub(crate) fn rounded(x: f32, steps: f32) -> Value {
    number(libm_floor(x * steps + 0.5) / steps)
}

fn libm_floor(x: f32) -> f32 {
    x.floor()
}

/// The picture map: how many LEDs follow each zone.
pub(crate) fn usage_of(target: &Target, stored: Option<&[[u8; 4]]>, geometry: Geometry) -> [f32; 24] {
    let Ok(count) = usize::try_from(target.count) else {
        return [0.0; 24];
    };
    if target.layout == LayoutType::Single {
        // every LED follows the same mix of zones
        return single::usage(single::zone_mask(target.single_zones), count);
    }
    layout::zone_usage(&tables::build(target, stored, geometry))
}

fn target_json(target: &Target, stored: Option<&[[u8; 4]]>, geometry: Geometry) -> Value {
    let usage: Vec<Value> = usage_of(target, stored, geometry)
        .iter()
        .map(|&u| rounded(u, 10.0))
        .collect();
    let mut out = json!({
        "name": target.name,
        "kind": if target.kind == TargetKind::Govee { "govee" } else { "wled" },
        "sharp": target.sharp,
        "sat": number(target.saturation),
        "vivid": target.vivid,
        "darkOutside": target.dark_outside,
        "blur": target.blur,
        "linear": target.linear_light,
        "white": target.white.map(|w| rounded(w, 100.0)),
        "enabled": target.enabled,
        "trim": number(target.trim),
        "wled": {
            "host": target.host,
            "start": target.start,
            "count": target.count,
            "turnOn": target.turn_on,
            "restore": target.restore,
            "brightness": target.brightness,
        },
        "layout": {
            "type": name(&LAYOUTS, target.layout.index()),
            "single": name(&MODES, target.single),
            "zones": name(&ZONE_SETS, target.single_zones),
            "led0Right": target.led0_right,
            "edge": name(&EDGES, target.edge),
            "spanFirst": target.span_first,
            "spanLast": target.span_last,
            "corner": target.corner,
            "ccw": target.counter_clockwise,
            "sides": target.sides,
            "shift": target.shift,
            "hasTable": stored.is_some(),
        },
    });
    insert(&mut out, "usage", Value::Array(usage));
    out
}

/// Adds a field by moving it in.
fn insert(object: &mut Value, key: &str, value: Value) {
    if let Some(object) = object.as_object_mut() {
        object.insert(key.to_owned(), value);
    }
}

/// The whole configuration. `stored` gives each target's calibration.
pub(crate) fn settings_json<'a>(s: &Settings, stored: impl Fn(usize) -> Option<&'a [[u8; 4]]>) -> Value {
    let geometry = tables::geometry(s.box_layout);
    let targets: Vec<Value> = s
        .targets
        .iter()
        .enumerate()
        .map(|(i, t)| target_json(t, stored(i), geometry))
        .collect();
    let part = |key: &str| {
        let first = targets.first().and_then(|t| t.get(key));
        first.cloned().unwrap_or(Value::Null)
    };
    // the first target also under its old names, for tools written for one target
    let (wled, layout) = (part("wled"), part("layout"));
    let l = &s.look;
    let m = &s.mqtt;
    let mut out = json!({
        "look": {
            "brightness": number(l.brightness),
            "gamma": number(l.gamma),
            "saturation": number(l.saturation),
            "smoothing": number(l.smoothing),
            "boost": number(l.boost),
            "motion": l.motion,
            "adaptive": l.adaptive,
            "snapCuts": l.snap_cuts,
            "predict": l.predict,
            "fadeMs": l.fade_ms,
            "flashLimit": l.flash_limit,
            "deadband": number(l.deadband),
            "blackCut": l.black_cut,
            "dither": l.dither,
            "boxSpeed": l.box_speed,
            "temperature": l.temperature,
            "vibrance": l.vibrance,
            "levels": name(&LEVELS, l.levels),
            "smoothOut": l.smooth_out,
            "fps": l.fps,
        },
        "box": {
            "host": s.box_host,
            "mirror": s.box_mirror,
            "layout": name(&BOX_LAYOUTS, s.box_layout),
        },
        "relay": {
            "enabled": s.enabled,
            "tvOff": { "mode": name(&TV_MODES, i32::from(s.tv_mode as u8)), "seconds": s.tv_seconds },
        },
        "mqtt": {
            "enabled": m.on,
            "host": m.host,
            "port": m.port,
            "user": m.user,
            // the password itself is never sent back
            "passSet": !m.password.is_empty(),
            "base": m.base,
            "discovery": m.discovery,
            "perf": m.performance,
            "ambient": name(&AMBIENT, m.ambient),
        },
        "ota": { "enabled": s.update_on, "passSet": !s.update_password.is_empty(), "autoCheck": s.update_auto },
        "security": { "pagePass": !s.page_password.is_empty() },
    });
    for (key, value) in [("targets", Value::Array(targets)), ("wled", wled), ("layout", layout)] {
        insert(&mut out, key, value);
    }
    out
}
