//! Govee lights over their LAN API: the blocking exchanges (asking a light, switching it on, putting it back, finding
//! lights). The stream itself is sent by the relay loop. UDP gets lost, so commands are sent twice and a state is checked
//! before it is believed.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use fwb_core::govee::{self, CONTROL_PORT, MESSAGE_LEN, REPLY_PORT, SCAN_PORT};
use serde_json::{Value, json};

use crate::json::{as_i32, from_network, part};
use crate::net::{GoveeState, Network};
use crate::num;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const ASK: &[u8] = br#"{"msg":{"cmd":"devStatus","data":{}}}"#;
const SCAN: &[u8] = br#"{"msg":{"cmd":"scan","data":{"account_topic":"reserve"}}}"#;
const ANSWER_WAIT: Duration = Duration::from_millis(900);
/// Lights a scan reports at most.
const MAX_FOUND: usize = 12;

/// A check of one light.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GoveeInfo {
    /// On or off.
    pub(crate) on: bool,
    /// Brightness in percent.
    pub(crate) brightness: i32,
    /// Model.
    pub(crate) sku: String,
    /// Device id.
    pub(crate) device: String,
    /// Wi-Fi firmware version.
    pub(crate) wifi_version: String,
}

const fn control_of(ip: Ipv4Addr) -> SocketAddrV4 {
    SocketAddrV4::new(ip, CONTROL_PORT)
}

/// Waits for messages with command `command` until `within` has passed; `take` returns true to stop.
fn answers(
    net: &dyn Network,
    listener: &mut dyn crate::net::Listener,
    command: &str,
    within: Duration,
    mut take: impl FnMut(&Value, Ipv4Addr) -> bool,
) {
    let end = net.now() + within;
    let mut buffer = [0; 600];
    while let Some(left) = end.checked_sub(net.now()).filter(|left| !left.is_zero()) {
        let Some((length, from)) = listener.receive(&mut buffer, left) else {
            continue;
        };
        // anyone on the network can send to this port
        let Some(message) = buffer.get(..length).and_then(from_network) else {
            continue;
        };
        let msg = part(&message, "msg");
        if msg.get("cmd").and_then(Value::as_str) == Some(command) && take(part(msg, "data"), from) {
            return;
        }
    }
}

/// Asks the light for its state (up to about two seconds).
pub(crate) fn status(net: &dyn Network, ip: Ipv4Addr) -> Option<GoveeState> {
    let mut listener = net.listen(REPLY_PORT)?;
    let mut state = None;
    for _ in 0..2 {
        listener.send(control_of(ip), ASK);
        answers(net, listener.as_mut(), "devStatus", ANSWER_WAIT, |data, from| {
            if from != ip {
                return false;
            }
            let colour = part(data, "color");
            let channel = |key: &str| num::level(as_i32(part(colour, key)));
            state = Some(GoveeState {
                on: as_i32(part(data, "onOff")) != 0,
                brightness: as_i32(part(data, "brightness")),
                colour: [channel("r"), channel("g"), channel("b")],
            });
            true
        });
        if state.is_some() {
            break;
        }
    }
    state
}

/// One status question and how long the answer took; a lost one is not asked again.
pub(crate) fn round_trip(net: &dyn Network, ip: Ipv4Addr) -> Option<f32> {
    let mut listener = net.listen(REPLY_PORT)?;
    let start = net.now();
    listener.send(control_of(ip), ASK);
    let mut taken = None;
    answers(net, listener.as_mut(), "devStatus", ANSWER_WAIT, |_, from| {
        if from != ip {
            return false;
        }
        taken = Some(num::duration_ms(net.now().saturating_sub(start)));
        true
    });
    taken
}

/// A control command, sent twice.
fn control(net: &dyn Network, ip: Ipv4Addr, command: &str, data: &Value) {
    let text = json!({ "msg": { "cmd": command, "data": data } }).to_string();
    net.send(control_of(ip), text.as_bytes());
    net.sleep(Duration::from_millis(70));
    net.send(control_of(ip), text.as_bytes());
}

fn turn(net: &dyn Network, ip: Ipv4Addr, on: bool) {
    control(net, ip, "turn", &json!({ "value": u8::from(on) }));
}

fn set_brightness(net: &dyn Network, ip: Ipv4Addr, percent: i32) {
    control(net, ip, "brightness", &json!({ "value": percent }));
}

/// Switches streaming mode, three times over.
fn stream(net: &dyn Network, ip: Ipv4Addr, on: bool) {
    let mut buffer = [0; MESSAGE_LEN];
    let Some(message) = govee::enable_message(on, &mut buffer) else {
        return;
    };
    for _ in 0..3 {
        net.send(control_of(ip), message.as_bytes());
        net.sleep(Duration::from_millis(150));
    }
}

/// Puts the light on or off and looks until it says so; false when it never does.
fn set_power(net: &dyn Network, ip: Ipv4Addr, on: bool) -> bool {
    for _ in 0..5 {
        turn(net, ip, on);
        net.sleep(Duration::from_millis(1500));
        if status(net, ip).is_some_and(|s| s.on == on) {
            return true;
        }
    }
    false
}

/// Reads the light's state (`None` when it cannot be had: it cannot be put back then), hands it to `remember` before
/// anything changes, so a restart at any moment cannot lose it, then switches the light on and starts streaming.
pub(crate) fn prepare(
    net: &dyn Network,
    ip: Ipv4Addr,
    turn_on: bool,
    brightness: i32,
    remember: impl FnOnce(GoveeState),
) -> Option<GoveeState> {
    let mut before = status(net, ip);
    for _ in 0..2 {
        if before.is_none() {
            net.sleep(Duration::from_millis(400));
            before = status(net, ip);
        }
    }
    if let Some(state) = before {
        remember(state);
    }
    let settle = Duration::from_millis(300);
    if turn_on && !before.is_some_and(|s| s.on) {
        turn(net, ip, true);
        net.sleep(settle);
    }
    if (1..=100).contains(&brightness) {
        set_brightness(net, ip, brightness);
        net.sleep(settle);
    }
    stream(net, ip, true);
    before
}

/// Looks whether the light that was to be switched on says it is, and if it does not, asks for everything again:
/// nothing [`prepare`] sends is answered, so a lost message would leave the light dark for the whole stream. True when
/// the light says it is on.
pub(crate) fn confirm_on(net: &dyn Network, ip: Ipv4Addr, brightness: i32) -> bool {
    if status(net, ip).is_some_and(|s| s.on) {
        return true;
    }
    let settle = Duration::from_millis(300);
    turn(net, ip, true);
    net.sleep(settle);
    if (1..=100).contains(&brightness) {
        set_brightness(net, ip, brightness);
        net.sleep(settle);
    }
    stream(net, ip, true);
    false
}

/// Stops streaming and puts the light back (or switches it off). A scene cannot be restored over the LAN: the light
/// returns to the last plain colour it had. False when the light did not answer, so it may not have heard.
pub(crate) fn restore(
    net: &dyn Network,
    ip: Ipv4Addr,
    put_back: bool,
    before: Option<GoveeState>,
    force_off: bool,
) -> bool {
    stream(net, ip, false);
    net.sleep(Duration::from_millis(800));
    if force_off {
        return set_power(net, ip, false);
    }
    let Some(before) = before.filter(|_| put_back) else {
        return true;
    };
    let settle = Duration::from_millis(300);
    turn(net, ip, true);
    net.sleep(settle);
    let [r, g, b] = before.colour;
    control(
        net,
        ip,
        "colorwc",
        &json!({ "color": { "r": r, "g": g, "b": b }, "colorTemInKelvin": 0 }),
    );
    net.sleep(settle);
    if before.brightness >= 1 {
        set_brightness(net, ip, before.brightness);
        net.sleep(settle);
    }
    if !before.on {
        return set_power(net, ip, false);
    }
    // nothing sent above is answered: ask the light whether it is there to have heard it
    status(net, ip).is_some()
}

fn text(data: &Value, key: &str) -> String {
    data.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// Scans for lights: `{"name", "ip", "host", "device"}` for each.
pub(crate) fn discover(net: &dyn Network) -> Vec<Value> {
    let Some(mut listener) = net.listen(REPLY_PORT) else {
        return Vec::new();
    };
    listener.send(SocketAddrV4::new(GROUP, SCAN_PORT), SCAN);
    let mut seen: Vec<Ipv4Addr> = Vec::new();
    let mut found = Vec::new();
    answers(net, listener.as_mut(), "scan", Duration::from_secs(3), |data, from| {
        if seen.contains(&from) {
            return false;
        }
        seen.push(from);
        let ip = data
            .get("ip")
            .and_then(Value::as_str)
            .map_or_else(|| from.to_string(), str::to_owned);
        let sku = data.get("sku").and_then(Value::as_str).unwrap_or("light");
        found.push(json!({ "name": format!("Govee {sku}"), "ip": ip, "host": ip, "device": text(data, "device") }));
        found.len() >= MAX_FOUND
    });
    found
}

/// The setup page's "check this light".
pub(crate) fn query(net: &dyn Network, host: &str) -> Result<GoveeInfo, String> {
    if host.is_empty() {
        return Err("Enter the light's IP address first.".to_owned());
    }
    let ip: Ipv4Addr = crate::apply::address(host)
        .ok_or("A Govee light is addressed by its IP address (for example 192.168.1.60).")?;
    let state = status(net, ip);
    let mut info = GoveeInfo {
        on: state.is_some_and(|s| s.on),
        brightness: state.map_or(0, |s| s.brightness),
        ..GoveeInfo::default()
    };
    let mut answered = state.is_some();
    // the model and versions come with the answer to a scan
    if let Some(mut listener) = net.listen(REPLY_PORT) {
        listener.send(SocketAddrV4::new(GROUP, SCAN_PORT), SCAN);
        listener.send(SocketAddrV4::new(ip, SCAN_PORT), SCAN);
        answers(
            net,
            listener.as_mut(),
            "scan",
            Duration::from_millis(2500),
            |data, from| {
                if from != ip {
                    return false;
                }
                info.sku = text(data, "sku");
                info.device = text(data, "device");
                info.wifi_version = text(data, "wifiVersionSoft");
                answered = true;
                true
            },
        );
    }
    if answered {
        Ok(info)
    } else {
        Err(format!(
            "The light at {host} did not answer. Check the address, and that LAN control is switched on for it in the \
             Govee Home app."
        ))
    }
}
