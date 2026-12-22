//! A WLED's JSON API: who it is, how many LEDs it has, and whether it is on.

use std::time::Duration;

use serde_json::Value;

use crate::json::{as_i32, field, part};
use crate::net::Network;

const TIMEOUT: Duration = Duration::from_millis(1500);
const NOT_WLED: &str = "That did not look like a WLED device.";

/// What a WLED says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WledInfo {
    /// Its name.
    pub name: String,
    /// Its firmware version.
    pub version: String,
    /// LEDs it drives.
    pub leds: i32,
    /// With a white channel.
    pub rgbw: bool,
    /// The refresh rate it reports (0: unknown).
    pub fps: i32,
    /// On and brightness, when its state could be read. `None` must not be taken for "off".
    pub state: Option<(bool, i32)>,
}

fn parsed(body: Option<Vec<u8>>) -> Option<Value> {
    serde_json::from_slice(&body?).ok()
}

/// The refresh rate a WLED reports.
pub(crate) fn refresh_rate(net: &dyn Network, host: &str) -> i32 {
    let info = parsed(net.http_get(host, "/json/info", TIMEOUT)).unwrap_or(Value::Null);
    as_i32(part(part(&info, "leds"), "fps"))
}

/// Asks a WLED. Its state is asked for twice: one that just answered can still time out once.
pub(crate) fn query(net: &dyn Network, host: &str) -> Result<WledInfo, String> {
    if host.is_empty() {
        return Err("Enter the WLED address first.".to_owned());
    }
    let Some(body) = net.http_get(host, "/json/info", TIMEOUT) else {
        return Err(format!(
            "Cannot reach WLED at {host}. Check the address and that both are on the same network."
        ));
    };
    let info: Value = serde_json::from_slice(&body).map_err(|_| NOT_WLED)?;
    let leds = part(&info, "leds");
    let Some(count) = field(leds, "count") else {
        return Err(NOT_WLED.to_owned());
    };
    let text = |key: &str| info.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let state = (0..2).find_map(|_| {
        let state = parsed(net.http_get(host, "/json/state", TIMEOUT))?;
        let on = field(&state, "on")?.as_bool().unwrap_or(false);
        Some((on, field(&state, "bri").map_or(128, as_i32)))
    });
    Ok(WledInfo {
        name: text("name"),
        version: text("ver"),
        leds: as_i32(count),
        rgbw: leds.get("rgbw").and_then(Value::as_bool).unwrap_or(false),
        fps: leds.get("fps").map_or(0, as_i32),
        state,
    })
}

/// Sends a state change.
pub(crate) fn set_state(net: &dyn Network, host: &str, change: &str) -> bool {
    net.http_post_json(host, "/json/state", change, TIMEOUT)
}
