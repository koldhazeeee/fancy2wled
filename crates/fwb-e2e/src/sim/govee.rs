//! A Govee light with LAN control: scan on port 4001 (multicast), control on port 4003.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use super::{Shared, lock};
use crate::Res;

pub(crate) const SKU: &str = "H0E2E";
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Light {
    pub(crate) on: bool,
    pub(crate) brightness: u8,
    pub(crate) colour: [u8; 3],
}

#[derive(Default)]
struct State {
    light: Light,
    /// Command name and data, as received.
    commands: Vec<(Instant, String, Value)>,
    /// Segment colours of every streamed frame.
    frames: Vec<(Instant, Vec<[u8; 3]>)>,
    /// Streaming switched on or off.
    stream: Vec<(Instant, bool)>,
}

pub(crate) struct Govee {
    state: Shared<State>,
}

impl Govee {
    pub(crate) fn start(own_ip: Ipv4Addr) -> Res<Self> {
        let state: Shared<State> = Arc::new(Mutex::new(State::default()));
        let control = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 4003))?;
        let scan = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 4001))?;
        scan.join_multicast_v4(&GROUP, &own_ip)?;
        for socket in [control, scan] {
            let state = Arc::clone(&state);
            std::thread::spawn(move || {
                let mut buffer = [0_u8; 2048];
                loop {
                    let Ok((length, from)) = socket.recv_from(&mut buffer) else {
                        continue;
                    };
                    let Some(packet) = buffer.get(..length) else { continue };
                    let Ok(message) = serde_json::from_slice::<Value>(packet) else {
                        continue;
                    };
                    answer(&socket, from, &state, &message, own_ip);
                }
            });
        }
        Ok(Self { state })
    }

    pub(crate) fn set_light(&self, light: Light) {
        lock(&self.state).light = light;
    }

    pub(crate) fn light(&self) -> Light {
        lock(&self.state).light
    }

    pub(crate) fn commands_since(&self, since: Instant) -> Vec<(String, Value)> {
        lock(&self.state)
            .commands
            .iter()
            .filter(|(at, _, _)| *at >= since)
            .map(|(_, c, d)| (c.clone(), d.clone()))
            .collect()
    }

    pub(crate) fn frames_since(&self, since: Instant) -> Vec<Vec<[u8; 3]>> {
        lock(&self.state)
            .frames
            .iter()
            .filter(|(at, _)| *at >= since)
            .map(|(_, f)| f.clone())
            .collect()
    }

    pub(crate) fn stream_since(&self, since: Instant) -> Vec<bool> {
        lock(&self.state)
            .stream
            .iter()
            .filter(|(at, _)| *at >= since)
            .map(|(_, on)| *on)
            .collect()
    }
}

fn answer(socket: &UdpSocket, from: SocketAddr, state: &Shared<State>, message: &Value, own_ip: Ipv4Addr) {
    let command = message["msg"]["cmd"].as_str().unwrap_or_default();
    let data = &message["msg"]["data"];
    let mut state = lock(state);
    let now = Instant::now();
    let reply = match command {
        "scan" => Some(json!({ "msg": { "cmd": "scan", "data": {
            "ip": own_ip.to_string(), "device": "AA:BB:CC:DD:EE:FF:00:11", "sku": SKU, "wifiVersionSoft": "1.02.03"
        } } })),
        "devStatus" => {
            let light = state.light;
            let [r, g, b] = light.colour;
            Some(json!({ "msg": { "cmd": "devStatus", "data": {
                "onOff": u8::from(light.on), "brightness": light.brightness,
                "color": { "r": r, "g": g, "b": b }, "colorTemInKelvin": 0
            } } }))
        }
        "razer" => {
            razer(&mut state, data["pt"].as_str().unwrap_or_default(), now);
            None
        }
        _ => {
            let value = u8::try_from(data["value"].as_u64().unwrap_or(0)).unwrap_or(u8::MAX);
            match command {
                "turn" => state.light.on = value != 0,
                "brightness" => state.light.brightness = value,
                "colorwc" => {
                    let channel = |k: &str| u8::try_from(data["color"][k].as_u64().unwrap_or(0)).unwrap_or(u8::MAX);
                    state.light.colour = [channel("r"), channel("g"), channel("b")];
                }
                _ => {}
            }
            state.commands.push((now, command.to_owned(), data.clone()));
            None
        }
    };
    if let Some(reply) = reply {
        let _ = socket.send_to(reply.to_string().as_bytes(), from);
    }
}

/// `BB lenHi lenLo cmd ... xor`: command B1 switches streaming, B0 carries the segment colours.
fn razer(state: &mut State, encoded: &str, now: Instant) {
    let packet = base64(encoded);
    let Some((&checksum, body)) = packet.split_last() else {
        return;
    };
    if body.iter().fold(0_u8, |x, &b| x ^ b) != checksum {
        return;
    }
    match body {
        [0xBB, 0x00, 0x01, 0xB1, on] => state.stream.push((now, *on != 0)),
        [0xBB, _, _, 0xB0, 0x00, count, colours @ ..] if colours.len() == usize::from(*count) * 3 => {
            let (colours, _) = colours.as_chunks::<3>();
            state.frames.push((now, colours.to_vec()));
        }
        _ => {}
    }
}

fn base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut bits, mut have) = (0_u32, 0_u32);
    for byte in text.bytes() {
        let Some(value) = ALPHABET.iter().position(|&c| c == byte) else {
            continue;
        };
        bits = (bits << 6) | u32::try_from(value).unwrap_or(0);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have).to_le_bytes()[0]);
        }
    }
    out
}
