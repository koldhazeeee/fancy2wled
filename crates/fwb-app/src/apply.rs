//! Applying a settings request to a copy of the settings and checking it. Nothing is committed here. The error texts
//! are part of the compatibility contract (`src/settings.cpp`).

use std::net::Ipv4Addr;

use fwb_core::auth::{Attempt, Lockout};
use fwb_core::host;
use serde_json::Value;

use crate::json::{as_bool, as_f32, as_i32, as_text, field, part};
use crate::settings::{
    LayoutType, MAX_LEDS, MAX_SEGMENTS, MAX_TARGETS, MAX_TOTAL_LEDS, Settings, Target, TargetKind, TvMode,
};
use crate::view::{AMBIENT, BOX_LAYOUTS, EDGES, LEVELS, MODES, TV_MODES, ZONE_SETS};

type Checked = Result<(), String>;

fn refuse<T>(message: impl Into<String>) -> Result<T, String> {
    Err(message.into())
}

/// The position of `value` (as text) in `names`.
fn choice(value: &Value, names: &[&str], message: &str) -> Result<i32, String> {
    let text = as_text(value);
    names
        .iter()
        .position(|&n| n == text)
        .and_then(|i| i32::try_from(i).ok())
        .ok_or_else(|| message.to_owned())
}

/// A float setting held to a range.
fn limited(value: &Value, low: f32, high: f32) -> f32 {
    as_f32(value).clamp(low, high)
}

/// A whole-number setting held to a range (fractions cut off after limiting, as before).
#[expect(clippy::cast_possible_truncation, reason = "limited to a small range first")]
fn whole(value: &Value, low: f32, high: f32) -> i32 {
    limited(value, low, high) as i32
}

fn allowed(text: &str, extra: &str) -> bool {
    text.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// Arduino's `String::trim`.
fn trimmed(text: &str) -> String {
    text.trim_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']).to_owned()
}

/// A literal IPv4 address as Arduino read them (leading zeros allowed).
pub(crate) fn address(text: &str) -> Option<Ipv4Addr> {
    let mut octets = [0; 4];
    let mut parts = text.split('.');
    for octet in &mut octets {
        let part = parts
            .next()
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))?;
        *octet = part.parse::<u8>().ok()?;
    }
    parts.next().is_none().then(|| Ipv4Addr::from(octets))
}

fn apply_identity(t: &mut Target, x: &Value) -> Checked {
    if let Some(v) = field(x, "name") {
        let name = trimmed(&as_text(v));
        if name.is_empty() || name.len() > 24 {
            return refuse("The target name must be 1 to 24 characters");
        }
        if !allowed(&name, " _-.") {
            return refuse("The target name may only contain letters, digits, spaces, - _ and .");
        }
        t.name = name;
    }
    if let Some(v) = field(x, "kind") {
        t.kind = match as_text(v).as_str() {
            "wled" => TargetKind::Wled,
            "govee" => TargetKind::Govee,
            _ => return refuse("The target type must be wled or govee"),
        };
    }
    if let Some(v) = field(x, "sharp") {
        t.sharp = whole(v, 0.0, 100.0);
    }
    if let Some(v) = field(x, "sat") {
        t.saturation = limited(v, 0.0, 3.0);
    }
    if let Some(v) = field(x, "vivid") {
        t.vivid = as_bool(v);
    }
    if let Some(v) = field(x, "darkOutside") {
        t.dark_outside = as_bool(v);
    }
    if let Some(v) = field(x, "blur") {
        t.blur = whole(v, 0.0, 20.0);
    }
    if let Some(v) = field(x, "enabled") {
        t.enabled = as_bool(v);
    }
    if let Some(v) = field(x, "trim") {
        t.trim = limited(v, 0.0, 2.0);
    }
    Ok(())
}

fn apply_output(t: &mut Target, w: &Value) -> Checked {
    if let Some(v) = field(w, "host") {
        // an address or a name; pasted URLs are tidied first
        let raw = as_text(v);
        let mut buffer = [0; host::MAX_HOST];
        let Some(tidy) = (raw.len() <= 200).then(|| host::normalize(&raw, &mut buffer)).flatten() else {
            return refuse("WLED address is too long");
        };
        if !allowed(tidy, ".-_") {
            return refuse("WLED address may only contain letters, digits, dots and dashes");
        }
        tidy.clone_into(&mut t.host);
    }
    if let Some(v) = field(w, "start") {
        t.start = as_i32(v);
    }
    if let Some(v) = field(w, "count") {
        t.count = as_i32(v);
    }
    if let Some(v) = field(w, "turnOn") {
        t.turn_on = as_bool(v);
    }
    if let Some(v) = field(w, "restore") {
        t.restore = as_bool(v);
    }
    if let Some(v) = field(w, "brightness") {
        t.brightness = as_i32(v);
    }
    if !(0..=20_000).contains(&t.start) {
        return refuse("First LED must be between 0 and 20000");
    }
    if !(0..=MAX_LEDS).contains(&t.count) {
        return refuse(format!("A target can have at most {MAX_LEDS} LEDs"));
    }
    if !(-1..=255).contains(&t.brightness) {
        return refuse("WLED brightness must be -1 (leave) or 0-255");
    }
    if t.kind == TargetKind::Govee {
        // a Govee light: found by IP address, streamed as a few segments, brightness in percent
        t.start = 0;
        t.white_min = false;
        if !t.host.is_empty() && address(&t.host).is_none() {
            return refuse("A Govee light is addressed by its IP address (for example 192.168.1.60), not a name.");
        }
        if t.count > MAX_SEGMENTS {
            return refuse(format!("A Govee light can have at most {MAX_SEGMENTS} segments"));
        }
        if t.brightness == 0 || t.brightness > 100 {
            return refuse("Govee brightness must be -1 (leave it) or 1-100 percent");
        }
    }
    Ok(())
}

fn apply_placement(t: &mut Target, x: &Value, y: &Value) -> Checked {
    if let Some(v) = field(y, "type") {
        t.layout = match as_text(v).as_str() {
            "linear" => LayoutType::Linear,
            "loop" => LayoutType::Loop,
            "table" => LayoutType::Table,
            "single" => LayoutType::Single,
            _ => return refuse("Unknown layout type"),
        };
    }
    if let Some(v) = field(x, "linear") {
        t.linear_light = as_bool(v);
    }
    if let Some(gains) = x.get("white").and_then(Value::as_array) {
        if gains.len() != 3 {
            return refuse("white must be three numbers (red, green, blue gains, 0.5 to 1.5)");
        }
        for (gain, v) in t.white.iter_mut().zip(gains) {
            *gain = limited(v, 0.5, 1.5);
        }
    }
    if let Some(v) = field(y, "single") {
        t.single = choice(v, &MODES, "single must be average, dominant, ambient or lightest")?;
    }
    if let Some(v) = field(y, "zones") {
        t.single_zones = choice(v, &ZONE_SETS, "zones must be all, top, right, bottom or left")?;
    }
    if let Some(v) = field(y, "led0Right") {
        t.led0_right = as_bool(v);
    }
    if let Some(v) = field(y, "edge") {
        t.edge = choice(v, &EDGES, "edge must be top, right, bottom or left")?;
    }
    if let Some(v) = field(y, "spanFirst") {
        t.span_first = as_i32(v);
    }
    if let Some(v) = field(y, "spanLast") {
        t.span_last = as_i32(v);
    }
    if let Some(v) = field(y, "corner") {
        t.corner = as_i32(v);
    }
    if let Some(v) = field(y, "ccw") {
        t.counter_clockwise = as_bool(v);
    }
    if let Some(v) = field(y, "shift") {
        t.shift = as_i32(v);
    }
    if let Some(sides) = y.get("sides").and_then(Value::as_array) {
        for (side, v) in t.sides.iter_mut().zip(sides) {
            *side = as_i32(v);
        }
    }
    Ok(())
}

fn check_placement(t: &Target, table_leds: usize) -> Checked {
    if !(0..=3).contains(&t.corner) {
        return refuse("Corner must be 0-3");
    }
    if t.span_first >= 0 && t.span_last < t.span_first {
        return refuse("The right-edge LED must come after the left-edge LED");
    }
    if t.sides.iter().any(|&s| s < 0) {
        return refuse("LEDs per side cannot be negative");
    }
    if t.sides.iter().any(|&s| s > 0) {
        let sum = t.sides.iter().fold(0_i32, |sum, &s| sum.saturating_add(s));
        if sum != t.count || t.sides.iter().any(|&s| s <= 0) {
            return refuse(
                "LEDs per side must be four numbers that add up to the number of LEDs (or leave all four blank)",
            );
        }
    }
    if t.layout == LayoutType::Table {
        if table_leds == 0 {
            return refuse("There is no calibrated layout for this target.");
        }
        if usize::try_from(t.count) != Ok(table_leds) {
            return refuse(format!(
                "The calibrated layout is for {table_leds} LEDs. Change the count back."
            ));
        }
    }
    Ok(())
}

/// Applies the name / kind / trim, "wled" and "layout" parts of a request to one target. `x` holds name and the like
/// (the request itself, or one element of "targets"); `table_leds` is the length of its stored calibration (0: none).
pub(crate) fn apply_target(t: &mut Target, table_leds: usize, x: &Value) -> Checked {
    let (w, y) = (part(x, "wled"), part(x, "layout"));
    apply_identity(t, x)?;
    apply_output(t, w)?;
    apply_placement(t, x, y)?;
    check_placement(t, table_leds)
}

/// The keys that address one target from the top level of a request.
const TARGET_KEYS: [&str; 13] = [
    "wled",
    "layout",
    "name",
    "trim",
    "enabled",
    "kind",
    "sharp",
    "sat",
    "vivid",
    "darkOutside",
    "blur",
    "white",
    "linear",
];

fn apply_targets(s: &mut Settings, d: &Value, table_leds: &[usize; MAX_TARGETS]) -> Checked {
    let leds = |i: usize| table_leds.get(i).copied().unwrap_or(0);
    if let Some(list) = d.get("targets").and_then(Value::as_array) {
        // the whole list (an import): replaces the targets
        if list.is_empty() || list.len() > MAX_TARGETS {
            return refuse(format!("There can be 1 to {MAX_TARGETS} targets"));
        }
        let mut targets = Vec::with_capacity(list.len());
        for (i, request) in list.iter().enumerate() {
            let mut target = s.targets.get(i).cloned().unwrap_or_else(|| Target::numbered(i));
            apply_target(&mut target, leds(i), request)?;
            targets.push(target);
        }
        s.targets = targets;
    } else if TARGET_KEYS.iter().any(|key| field(d, key).is_some()) {
        let index = d.get("target").and_then(Value::as_i64).unwrap_or(0);
        let Some((i, target)) = usize::try_from(index)
            .ok()
            .and_then(|i| s.targets.get_mut(i).map(|t| (i, t)))
        else {
            return refuse(format!("There is no target {}", index.saturating_add(1)));
        };
        apply_target(target, leds(i), d)?;
    }
    let total = s.targets.iter().fold(0_i32, |sum, t| sum.saturating_add(t.count));
    if total > MAX_TOTAL_LEDS {
        return refuse(format!(
            "The targets have {total} LEDs in total; the limit is {MAX_TOTAL_LEDS}"
        ));
    }
    Ok(())
}

fn apply_look(s: &mut Settings, k: &Value) -> Checked {
    let l = &mut s.look;
    for (key, value, low, high) in [
        ("brightness", &mut l.brightness, 0.0, 2.0),
        ("gamma", &mut l.gamma, 0.3, 4.0),
        ("saturation", &mut l.saturation, 0.0, 3.0),
        ("smoothing", &mut l.smoothing, 0.0, 0.95),
        ("boost", &mut l.boost, 0.0, 1.0),
        ("deadband", &mut l.deadband, 0.0, 8.0),
    ] {
        if let Some(v) = field(k, key) {
            *value = limited(v, low, high);
        }
    }
    for (key, value, low, high) in [
        ("motion", &mut l.motion, 0.0, 100.0),
        ("adaptive", &mut l.adaptive, 0.0, 100.0),
        ("fadeMs", &mut l.fade_ms, 0.0, 2000.0),
        ("flashLimit", &mut l.flash_limit, 0.0, 100.0),
        ("blackCut", &mut l.black_cut, 0.0, 10.0),
        ("boxSpeed", &mut l.box_speed, 10.0, 100.0),
        ("temperature", &mut l.temperature, -100.0, 50.0),
        ("vibrance", &mut l.vibrance, -100.0, 100.0),
        ("smoothOut", &mut l.smooth_out, 0.0, 100.0),
        ("fps", &mut l.fps, 20.0, 60.0),
    ] {
        if let Some(v) = field(k, key) {
            *value = whole(v, low, high);
        }
    }
    for (key, value) in [
        ("snapCuts", &mut l.snap_cuts),
        ("predict", &mut l.predict),
        ("dither", &mut l.dither),
    ] {
        if let Some(v) = field(k, key) {
            *value = as_bool(v);
        }
    }
    if let Some(v) = field(k, "levels") {
        l.levels = choice(v, &LEVELS, "levels must be sent, restore or video")?;
    }
    Ok(())
}

fn apply_box_and_relay(s: &mut Settings, d: &Value) -> Checked {
    let b = part(d, "box");
    if let Some(v) = field(b, "host") {
        let address = trimmed(&as_text(v));
        // anything else (a name, 0.0.0.0, a typo) would silently turn the filter off
        if !address.is_empty() && !host::valid_sender(&address) {
            return refuse("The Sync Box address must be an IP address like 192.168.1.10 (or empty to accept any box)");
        }
        s.box_host = address;
    }
    if let Some(v) = field(b, "mirror") {
        s.box_mirror = as_bool(v);
    }
    if let Some(v) = field(b, "layout") {
        s.box_layout = choice(v, &BOX_LAYOUTS, "box.layout must be first or newer")?;
    }
    let relay = part(d, "relay");
    if let Some(v) = field(relay, "enabled") {
        s.enabled = as_bool(v);
    }
    let tv = part(relay, "tvOff");
    if let Some(v) = field(tv, "mode") {
        let mode = choice(v, &TV_MODES, "When the TV is off: choose off, handback or nothing")?;
        s.tv_mode = match mode {
            0 => TvMode::Nothing,
            2 => TvMode::Off,
            _ => TvMode::HandBack,
        };
    }
    if let Some(v) = field(tv, "seconds") {
        let seconds = as_i32(v);
        if !(3..=600).contains(&seconds) {
            return refuse("The TV-off delay must be between 3 and 600 seconds");
        }
        s.tv_seconds = seconds;
    }
    Ok(())
}

fn topic(text: &str) -> bool {
    allowed(text, "_-/")
}

fn apply_mqtt(s: &mut Settings, mq: &Value) -> Checked {
    let m = &mut s.mqtt;
    if let Some(v) = field(mq, "enabled") {
        m.on = as_bool(v);
    }
    if let Some(v) = field(mq, "host") {
        let address = trimmed(&as_text(v));
        if address.len() > 63 {
            return refuse("The MQTT broker address is too long");
        }
        if !allowed(&address, ".-_") {
            return refuse("The MQTT broker address may only contain letters, digits, dots and dashes");
        }
        m.host = address;
    }
    if let Some(v) = field(mq, "perf") {
        m.performance = as_bool(v);
    }
    if let Some(v) = field(mq, "ambient") {
        m.ambient = choice(
            v,
            &AMBIENT,
            "ambient must be off, average, dominant, ambient or lightest",
        )?;
    }
    if let Some(v) = field(mq, "port") {
        m.port = as_i32(v);
    }
    if let Some(v) = field(mq, "user") {
        m.user = as_text(v);
        if m.user.len() > 64 {
            return refuse("The MQTT user name is too long");
        }
    }
    if let Some(v) = field(mq, "pass") {
        m.password = as_text(v);
        if m.password.len() > 96 {
            return refuse("The MQTT password is too long");
        }
    }
    if let Some(v) = field(mq, "base") {
        m.base = trimmed(&as_text(v));
        if m.base.len() > 48 || !topic(&m.base) {
            return refuse("The topic prefix may only contain letters, digits, - _ and /");
        }
    }
    if let Some(v) = field(mq, "discovery") {
        m.discovery = trimmed(&as_text(v));
        if m.discovery.is_empty() {
            "homeassistant".clone_into(&mut m.discovery);
        }
        if m.discovery.len() > 32 || !topic(&m.discovery) {
            return refuse("The discovery prefix may only contain letters, digits, - _ and /");
        }
    }
    if !(1..=65_535).contains(&m.port) {
        return refuse("The MQTT port must be between 1 and 65535");
    }
    if m.on && m.host.is_empty() {
        return refuse("Enter the MQTT broker address (your Home Assistant or Mosquitto host).");
    }
    Ok(())
}

/// The lockout and time for checking the current update password.
pub(crate) struct Guard<'a> {
    pub(crate) lockout: &'a mut Lockout,
    pub(crate) now_ms: u64,
}

pub(crate) const LOCKED: &str = "Too many wrong passwords. Wait a minute and try again.";

fn apply_update_settings(s: &mut Settings, ota: &Value, guard: Option<&mut Guard<'_>>) -> Checked {
    if let Some(v) = field(ota, "pass") {
        let password = as_text(v);
        if !fwb_core::auth::valid_password(&password) {
            return refuse("The update password must be 8 to 64 characters (letters, digits, symbols or spaces).");
        }
        // changing it needs the current one; a first password needs none
        if let Some(guard) = guard.filter(|_| !s.update_password.is_empty()) {
            let current = ota.get("currentPass").and_then(Value::as_str).unwrap_or_default();
            match guard.lockout.attempt(current, &s.update_password, guard.now_ms) {
                Attempt::Right => {}
                Attempt::Locked => return refuse(LOCKED),
                Attempt::Wrong => return refuse("The current update password is wrong."),
            }
        }
        s.update_password = password;
    }
    if let Some(v) = field(ota, "enabled") {
        let on = as_bool(v);
        if on && s.update_password.is_empty() {
            return refuse("Set an update password first.");
        }
        s.update_on = on;
    }
    if let Some(v) = field(ota, "autoCheck") {
        s.update_auto = as_bool(v);
    }
    Ok(())
}

/// Where a request comes from, which decides what of it counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// A live preview: used but not saved. MQTT and update settings are never previewed.
    Preview,
    /// A save from the setup page: everything.
    Save,
    /// A config file or Home Assistant: never the update settings.
    Import,
}

/// What a request changed, beyond the settings themselves.
pub(crate) struct Applied {
    /// MQTT settings were in it: the connection has to be made again.
    pub(crate) mqtt: bool,
}

/// Applies a request to `s` (a copy) and checks it. `guard` is for the current update password; without it a new
/// password is not asked for the old one (the caller checked it on another copy).
pub(crate) fn apply(
    s: &mut Settings,
    d: &Value,
    source: Source,
    table_leds: &[usize; MAX_TARGETS],
    guard: Option<&mut Guard<'_>>,
) -> Result<Applied, String> {
    apply_targets(s, d, table_leds)?;
    apply_look(s, part(d, "look"))?;
    apply_box_and_relay(s, d)?;
    let mut applied = Applied { mqtt: false };
    if let Some(mq) = field(d, "mqtt").filter(|_| source != Source::Preview) {
        applied.mqtt = true;
        apply_mqtt(s, mq)?;
    }
    if let Some(ota) = field(d, "ota").filter(|_| source == Source::Save) {
        apply_update_settings(s, ota, guard)?;
    }
    Ok(applied)
}
