//! What is published: the state the entities read, and the performance statistics.

use serde_json::{Map, Value, json};

use super::BoardStats;
use crate::api::Device;
use crate::json::number;
use crate::relay::{PerfSample, Summary};
use crate::settings::Settings;

/// A share as a whole percentage, half rounding up.
fn percent(value: f32) -> i64 {
    let rounded = (value * 100.0 + 0.5).floor();
    format!("{rounded}").parse().unwrap_or(0)
}

/// Cut to `steps` parts per unit, half rounding up.
fn cut(value: f32, steps: f32) -> Value {
    number((value * steps + 0.5).floor() / steps)
}

/// The names and number of targets: when they change, the per-target entities are announced again.
pub(super) fn targets_key(s: &Settings) -> String {
    s.targets
        .iter()
        .fold(s.targets.len().to_string(), |key, t| format!("{key}|{}", t.name))
}

/// What makes the published state change.
pub(super) fn change_key(s: &Settings, summary: &Summary) -> String {
    let l = &s.look;
    let targets = s.targets.iter().fold(String::new(), |key, t| {
        format!("{key}{}{},", u8::from(t.enabled), percent(t.trim))
    });
    format!(
        "{}{}{}{}{}{}|{}|{}|{}|{}|{}|{}|{targets}",
        summary.state,
        summary.box_problem,
        summary.box_fps > 0.0,
        summary.wled_ok,
        s.enabled,
        summary.tv_off,
        percent(l.brightness),
        l.gamma,
        percent(l.saturation),
        percent(l.smoothing),
        l.smooth_out,
        percent(l.boost),
    )
}

/// `<base>/state`.
pub(super) fn json(s: &Settings, summary: &Summary, device: &Device) -> Value {
    let l = &s.look;
    let targets: Vec<Value> = s
        .targets
        .iter()
        .zip(summary.targets_ok)
        .map(|(t, ok)| json!({ "on": t.enabled, "trim": percent(t.trim), "ok": ok }))
        .collect();
    let connected = summary.box_fps > 0.0;
    let fields: [(&str, Value); 31] = [
        ("state", json!(summary.state)),
        ("box_connected", json!(connected)),
        ("box_problem", json!(summary.box_problem)),
        // inferred: the box is streaming and the picture is not (long enough) black
        ("tv_on", json!(connected && !summary.tv_off)),
        ("frames_odd", json!(summary.frames_odd)),
        ("box_fps", cut(summary.box_fps, 10.0)),
        ("wled_ok", json!(summary.wled_ok)),
        ("wled_leds", json!(summary.wled_leds)),
        ("rssi", json!(device.rssi)),
        ("uptime", json!(device.uptime_s)),
        ("enabled", json!(s.enabled)),
        // the Home Assistant control is 0-100 % (the setup page can go higher)
        ("brightness", json!(percent(l.brightness).min(100))),
        ("gamma", number(l.gamma)),
        ("saturation", json!(percent(l.saturation))),
        ("smoothing", json!(percent(l.smoothing))),
        ("boost", json!(percent(l.boost))),
        ("smooth_out", json!(l.smooth_out)),
        ("box_speed", json!(l.box_speed)),
        ("motion", json!(l.motion)),
        ("adaptive", json!(l.adaptive)),
        ("snap_cuts", json!(l.snap_cuts)),
        ("output_rate", json!(l.fps)),
        ("black_cut", json!(l.black_cut)),
        ("hold_steady", number(l.deadband)),
        ("dither", json!(l.dither)),
        ("fade", json!(l.fade_ms)),
        ("temperature", json!(l.temperature)),
        ("vibrance", json!(l.vibrance)),
        ("flash_limit", json!(l.flash_limit)),
        ("relaying", json!(summary.state == "relaying")),
        ("targets", Value::Array(targets)),
    ];
    Value::Object(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect::<Map<_, _>>(),
    )
}

/// `<base>/perf`.
pub(super) fn statistics(p: &PerfSample, board: BoardStats, device: &Device) -> Value {
    let r1 = |v: f32| cut(v, 10.0);
    let r3 = |v: f32| cut(v, 1000.0);
    let [free, lowest, largest] = device.heap;
    let [frame_avg, frame_max] = p.frame_ms;
    let [age_avg, age_max] = p.age_ms;
    let [gap_avg, gap_max] = p.box_gap_ms;
    let [send_avg, send_max] = p.send_ms;
    let [cpu0, cpu1] = board.cpu;
    let fields: [(&str, Value); 22] = [
        ("cpu0", r1(cpu0)),
        ("cpu1", r1(cpu1)),
        ("loop_busy", r1(board.loop_busy.min(100.0))),
        ("loop_max_ms", r3(board.loop_max_ms)),
        ("frame_avg_ms", r3(frame_avg)),
        ("frame_max_ms", r3(frame_max)),
        ("out_fps", r1(p.out_fps)),
        ("age_avg_ms", r1(age_avg)),
        ("age_max_ms", r1(age_max)),
        ("box_gap_avg_ms", r1(gap_avg)),
        ("box_gap_max_ms", r1(gap_max)),
        ("send_avg_ms", r3(send_avg)),
        ("send_max_ms", r3(send_max)),
        ("gap_hist", json!(p.gap_bins)),
        ("skipped", json!(p.skipped)),
        ("send_fails", json!(p.send_fails)),
        ("heap_free", json!(free)),
        ("heap_min", json!(lowest)),
        ("heap_big", json!(largest)),
        ("stack_loop", json!(device.stack_free)),
        ("stack_mqtt", json!(board.stack_mqtt)),
        ("window_s", r1(p.window_s)),
    ];
    Value::Object(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect::<Map<_, _>>(),
    )
}
