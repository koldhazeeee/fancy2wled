//! A WLED: its JSON API on port 80 and a DDP receiver on port 4048.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fwb_core::ddp;
use serde_json::{Value, json};

use super::{Shared, lock, wait_for};
use crate::Res;

/// LEDs the stand-in says it has.
pub(crate) const LEDS: u16 = 1200;
const KEPT_FRAMES: usize = 4000;

/// One complete DDP frame (every packet up to the one with the push flag).
#[derive(Clone)]
pub(crate) struct Frame {
    pub(crate) at: Instant,
    /// Byte offset of the first packet.
    pub(crate) offset: u32,
    pub(crate) data: Vec<u8>,
    pub(crate) sequence: u8,
    pub(crate) data_type: u8,
    /// Flags byte, offset and length of each packet.
    pub(crate) packets: Vec<(u8, u32, usize)>,
    /// Every packet had the same sequence number, id 1, and followed the one before.
    pub(crate) well_formed: bool,
}

#[derive(Default)]
struct State {
    on: bool,
    brightness: u8,
    posts: Vec<(Instant, Value)>,
    requests: Vec<Instant>,
    frames: Vec<Frame>,
    building: Option<Frame>,
}

pub(crate) struct Wled {
    state: Shared<State>,
}

impl Wled {
    pub(crate) fn start() -> Res<Self> {
        let state: Shared<State> = Arc::new(Mutex::new(State {
            brightness: 128,
            ..State::default()
        }));
        let http = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 80))?;
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ddp::PORT))?;
        let served = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in http.incoming().flatten() {
                let served = Arc::clone(&served);
                // the delay probe connects and closes without a request: an error here is normal
                std::thread::spawn(move || drop(serve(&stream, &served)));
            }
        });
        let received = Arc::clone(&state);
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 2048];
            loop {
                if let Ok(length) = udp.recv(&mut buffer)
                    && let Some(packet) = buffer.get(..length)
                {
                    receive(&mut lock(&received), packet);
                }
            }
        });
        Ok(Self { state })
    }

    /// What the stand-in reports as its state before the relay touches it.
    pub(crate) fn set_state(&self, on: bool, brightness: u8) {
        let mut state = lock(&self.state);
        state.on = on;
        state.brightness = brightness;
    }

    /// HTTP requests received since `since`.
    pub(crate) fn requests_since(&self, since: Instant) -> usize {
        lock(&self.state).requests.iter().filter(|&&at| at >= since).count()
    }

    /// State changes the relay asked for since `since`.
    pub(crate) fn posts_since(&self, since: Instant) -> Vec<Value> {
        lock(&self.state)
            .posts
            .iter()
            .filter(|(at, _)| *at >= since)
            .map(|(_, v)| v.clone())
            .collect()
    }

    /// Frames for the run of LEDs that starts at `first_led`, since `since`.
    pub(crate) fn frames_since(&self, first_led: u32, since: Instant) -> Vec<Frame> {
        let offset = first_led * 3;
        lock(&self.state)
            .frames
            .iter()
            .filter(|f| f.offset == offset && f.at >= since)
            .cloned()
            .collect()
    }

    pub(crate) fn latest(&self, first_led: u32) -> Option<Frame> {
        let offset = first_led * 3;
        lock(&self.state)
            .frames
            .iter()
            .rev()
            .find(|f| f.offset == offset)
            .cloned()
    }

    /// Waits for a frame newer than `since`.
    pub(crate) fn next_frame(&self, first_led: u32, since: Instant, limit: Duration) -> Option<Frame> {
        wait_for(limit, || !self.frames_since(first_led, since).is_empty());
        self.frames_since(first_led, since).pop()
    }

    /// Waits for a state change that satisfies `wanted`.
    pub(crate) fn wait_post(&self, since: Instant, limit: Duration, wanted: impl Fn(&Value) -> bool) -> Option<Value> {
        wait_for(limit, || self.posts_since(since).iter().any(&wanted));
        self.posts_since(since).into_iter().find(|v| wanted(v))
    }
}

fn receive(state: &mut State, packet: &[u8]) {
    let Some((header, data)) = packet.split_at_checked(ddp::HEADER_LEN) else {
        return;
    };
    let &[flags, sequence, data_type, id, o0, o1, o2, o3, l0, l1] = header else {
        return;
    };
    let offset = u32::from_be_bytes([o0, o1, o2, o3]);
    let length = usize::from(u16::from_be_bytes([l0, l1]));
    let good = id == 1 && length == data.len() && flags & 0xFE == 0x40;
    let mut frame = match state.building.take() {
        Some(mut frame) if frame.sequence == sequence => {
            let expected = frame
                .offset
                .saturating_add(u32::try_from(frame.data.len()).unwrap_or(u32::MAX));
            frame.well_formed &= offset == expected && frame.data_type == data_type;
            frame
        }
        _ => Frame {
            at: Instant::now(),
            offset,
            data: Vec::new(),
            sequence,
            data_type,
            packets: Vec::new(),
            well_formed: true,
        },
    };
    frame.well_formed &= good;
    frame.data.extend_from_slice(data);
    frame.packets.push((flags, offset, data.len()));
    if flags & 1 == 0 {
        state.building = Some(frame);
        return;
    }
    frame.at = Instant::now();
    state.frames.push(frame);
    if state.frames.len() > KEPT_FRAMES {
        state.frames.drain(..KEPT_FRAMES / 2);
    }
}

fn serve(stream: &TcpStream, state: &Shared<State>) -> Res<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut parts = request.split_ascii_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Ok(());
    };
    let mut length = 0_usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse()?;
        }
    }
    let mut body = vec![0; length.min(4096)];
    reader.read_exact(&mut body)?;
    let reply = {
        let mut state = lock(state);
        state.requests.push(Instant::now());
        match (method, path) {
            ("GET", "/json/info") => json!({
                "ver": "0.15.0-e2e", "name": "E2E WLED",
                "leds": { "count": LEDS, "rgbw": false, "fps": 42 }
            }),
            ("POST", "/json/state") => {
                let change: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                if let Some(on) = change["on"].as_bool() {
                    state.on = on;
                }
                if let Some(bri) = change["bri"].as_u64() {
                    state.brightness = u8::try_from(bri).unwrap_or(u8::MAX);
                }
                state.posts.push((Instant::now(), change));
                json!({ "success": true })
            }
            _ => json!({ "on": state.on, "bri": state.brightness }),
        }
    };
    let text = reply.to_string();
    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )?;
    Ok(())
}
