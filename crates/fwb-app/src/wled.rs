//! A WLED's JSON API: who it is, how many LEDs it has, and whether it is on.

use std::time::Duration;

use serde::Deserialize;

use crate::json::as_i32;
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

// A reply is read straight into the few fields the relay uses: whatever else it holds is stepped over without being
// kept, so a WLED with many segments (or something hostile in its place) costs no memory and no stack.

#[derive(Default, Deserialize)]
#[serde(default)]
struct Info {
    name: Option<String>,
    ver: Option<String>,
    leds: Leds,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Leds {
    count: Option<f64>,
    rgbw: Option<bool>,
    fps: Option<f64>,
}

#[derive(Deserialize)]
struct State {
    on: Option<bool>,
    bri: Option<f64>,
}

fn parsed<T: for<'a> Deserialize<'a>>(body: Option<Vec<u8>>) -> Option<T> {
    serde_json::from_slice(&body?).ok()
}

/// A reported number as a whole one.
fn whole(value: Option<f64>, missing: i32) -> i32 {
    value.map_or(missing, |v| as_i32(&v.into()))
}

/// The refresh rate a WLED reports.
pub(crate) fn refresh_rate(net: &dyn Network, host: &str) -> i32 {
    let info: Info = parsed(net.http_get(host, "/json/info", TIMEOUT)).unwrap_or_default();
    whole(info.leds.fps, 0)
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
    let info: Info = parsed(Some(body)).ok_or(NOT_WLED)?;
    let Some(count) = info.leds.count else {
        return Err(NOT_WLED.to_owned());
    };
    let state = (0..2).find_map(|_| {
        let state: State = parsed(net.http_get(host, "/json/state", TIMEOUT))?;
        Some((state.on?, whole(state.bri, 128)))
    });
    Ok(WledInfo {
        name: info.name.unwrap_or_default(),
        version: info.ver.unwrap_or_default(),
        leds: whole(Some(count), 0),
        rgbw: info.leds.rgbw.unwrap_or(false),
        fps: whole(info.leds.fps, 0),
        state,
    })
}

/// Sends a state change.
pub(crate) fn set_state(net: &dyn Network, host: &str, change: &str) -> bool {
    net.http_post_json(host, "/json/state", change, TIMEOUT)
}
