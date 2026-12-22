//! Just enough of an MQTT 3.1.1 broker for one relay: it records what is published and can send commands.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{Shared, lock, wait_for};
use crate::Res;

pub(crate) const PORT: u16 = 1883;

#[derive(Clone)]
pub(crate) struct Message {
    pub(crate) at: Instant,
    pub(crate) topic: String,
    pub(crate) payload: String,
    pub(crate) retain: bool,
}

/// What the client said when it connected (never the password).
#[derive(Clone, Default)]
pub(crate) struct Hello {
    pub(crate) client_id: String,
    pub(crate) will_topic: String,
    pub(crate) will_message: String,
}

#[derive(Default)]
struct State {
    messages: Vec<Message>,
    subscriptions: Vec<String>,
    hello: Option<Hello>,
    client: Option<TcpStream>,
}

pub(crate) struct Broker {
    state: Shared<State>,
}

impl Broker {
    pub(crate) fn start() -> Res<Self> {
        let state: Shared<State> = Arc::new(Mutex::new(State::default()));
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = Arc::clone(&shared);
                std::thread::spawn(move || drop(serve(stream, &shared)));
            }
        });
        Ok(Self { state })
    }

    /// Closes the connection, so the next test sees a fresh one.
    pub(crate) fn drop_client(&self) {
        let mut state = lock(&self.state);
        if let Some(client) = state.client.take() {
            let _ = client.shutdown(std::net::Shutdown::Both);
        }
    }

    pub(crate) fn clear(&self) {
        let mut state = lock(&self.state);
        state.messages.clear();
        state.subscriptions.clear();
        state.hello = None;
    }

    pub(crate) fn hello(&self) -> Option<Hello> {
        lock(&self.state).hello.clone()
    }

    pub(crate) fn subscriptions(&self) -> Vec<String> {
        lock(&self.state).subscriptions.clone()
    }

    pub(crate) fn messages_since(&self, since: Instant) -> Vec<Message> {
        lock(&self.state)
            .messages
            .iter()
            .filter(|m| m.at >= since)
            .cloned()
            .collect()
    }

    pub(crate) fn latest(&self, topic: &str) -> Option<Message> {
        lock(&self.state)
            .messages
            .iter()
            .rev()
            .find(|m| m.topic == topic)
            .cloned()
    }

    pub(crate) fn wait_message(&self, topic: &str, since: Instant, limit: Duration) -> Option<Message> {
        let find = || self.messages_since(since).into_iter().rev().find(|m| m.topic == topic);
        wait_for(limit, || find().is_some());
        find()
    }

    /// Sends a command to the relay.
    pub(crate) fn publish(&self, topic: &str, payload: &str) -> Res<()> {
        let mut body = u16::try_from(topic.len())?.to_be_bytes().to_vec();
        body.extend_from_slice(topic.as_bytes());
        body.extend_from_slice(payload.as_bytes());
        let state = lock(&self.state);
        let mut client = state
            .client
            .as_ref()
            .ok_or("the relay is not connected to the broker")?;
        client.write_all(&packet(0x30, &body))?;
        Ok(())
    }
}

fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut length = body.len();
    loop {
        let mut byte = u8::try_from(length % 128).unwrap_or(0);
        length /= 128;
        if length > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if length == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

fn read_packet(stream: &mut TcpStream) -> Res<(u8, Vec<u8>)> {
    let mut byte = [0_u8];
    stream.read_exact(&mut byte)?;
    let [first] = byte;
    let (mut length, mut shift) = (0_usize, 0_u32);
    loop {
        stream.read_exact(&mut byte)?;
        let [b] = byte;
        length |= usize::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 21 {
            return Err("bad MQTT length".into());
        }
    }
    let mut body = vec![0; length.min(64 * 1024)];
    stream.read_exact(&mut body)?;
    Ok((first, body))
}

/// A length-prefixed string; returns it and what follows.
fn string(data: &[u8]) -> Option<(String, &[u8])> {
    let (length, rest) = data.split_at_checked(2)?;
    let &[high, low] = length else { return None };
    let (text, rest) = rest.split_at_checked(usize::from(u16::from_be_bytes([high, low])))?;
    Some((String::from_utf8_lossy(text).into_owned(), rest))
}

fn connect(body: &[u8]) -> Option<Hello> {
    let (_protocol, rest) = string(body)?;
    let flags = *rest.get(1)?;
    let (client_id, mut rest) = string(rest.get(4..)?)?;
    let mut hello = Hello {
        client_id,
        ..Hello::default()
    };
    if flags & 0x04 != 0 {
        let (topic, after) = string(rest)?;
        let (message, after) = string(after)?;
        (hello.will_topic, hello.will_message, rest) = (topic, message, after);
    }
    let _ = rest;
    Some(hello)
}

fn serve(mut stream: TcpStream, state: &Shared<State>) -> Res<()> {
    loop {
        let (first, body) = read_packet(&mut stream)?;
        match first >> 4 {
            1 => {
                stream.write_all(&[0x20, 0x02, 0x00, 0x00])?;
                let mut state = lock(state);
                state.hello = connect(&body);
                state.client = Some(stream.try_clone()?);
            }
            3 => {
                let (topic, mut rest) = string(&body).ok_or("bad PUBLISH")?;
                if first & 0x06 != 0 {
                    let (id, after) = rest.split_at_checked(2).ok_or("bad PUBLISH")?;
                    stream.write_all(&packet(0x40, id))?;
                    rest = after;
                }
                lock(state).messages.push(Message {
                    at: Instant::now(),
                    topic,
                    payload: String::from_utf8_lossy(rest).into_owned(),
                    retain: first & 1 != 0,
                });
            }
            8 => {
                let (id, mut rest) = body.split_at_checked(2).ok_or("bad SUBSCRIBE")?;
                let mut reply = id.to_vec();
                while let Some((filter, after)) = string(rest) {
                    reply.push(after.first().copied().unwrap_or(0).min(1));
                    lock(state).subscriptions.push(filter);
                    rest = after.get(1..).unwrap_or_default();
                }
                stream.write_all(&packet(0x90, &reply))?;
            }
            10 => stream.write_all(&packet(0xB0, body.get(..2).unwrap_or_default()))?,
            12 => stream.write_all(&[0xD0, 0x00])?,
            14 => return Ok(()),
            _ => {}
        }
    }
}
