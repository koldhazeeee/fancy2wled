//! A small MQTT 3.1.1 client for the PC: what Home Assistant needs (a last will, retained messages, subscriptions).
//! The board uses ESP-IDF's client instead.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fwb_app::net::{Mqtt, MqttEvent, MqttOptions, MqttSession};

const KEEP_ALIVE_S: u16 = 30;
const RECONNECT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The connection a session writes to, when it is up.
#[derive(Default)]
struct Shared {
    stream: Mutex<Option<TcpStream>>,
    closed: AtomicBool,
    packet: Mutex<u16>,
}

impl Shared {
    fn stream(&self) -> MutexGuard<'_, Option<TcpStream>> {
        self.stream.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, packet: &[u8]) {
        if let Some(stream) = self.stream().as_mut() {
            // a failure shows up in the reading thread
            let _ = stream.write_all(packet);
        }
    }

    fn next_packet(&self) -> u16 {
        let mut id = self.packet.lock().unwrap_or_else(PoisonError::into_inner);
        *id = id.checked_add(1).unwrap_or(1);
        *id
    }
}

struct Session {
    shared: Arc<Shared>,
    events: Receiver<MqttEvent>,
}

impl MqttSession for Session {
    fn publish(&mut self, topic: &str, payload: &[u8], retain: bool, at_least_once: bool) {
        let mut body = string(topic);
        if at_least_once {
            body.extend(self.shared.next_packet().to_be_bytes());
        }
        body.extend_from_slice(payload);
        let first = 0x30 | (u8::from(at_least_once) << 1) | u8::from(retain);
        self.shared.write(&packet(first, &body));
    }

    fn subscribe(&mut self, filter: &str) {
        let mut body = self.shared.next_packet().to_be_bytes().to_vec();
        body.extend(string(filter));
        body.push(1);
        self.shared.write(&packet(0x82, &body));
    }

    fn poll(&mut self) -> Option<MqttEvent> {
        self.events.try_recv().ok()
    }

    fn backlog(&self) -> usize {
        0 // written at once
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.write(&[0xE0, 0x00]);
        if let Some(stream) = self.shared.stream().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// A length-prefixed string.
fn string(text: &str) -> Vec<u8> {
    let length = u16::try_from(text.len()).unwrap_or(u16::MAX);
    let mut out = length.to_be_bytes().to_vec();
    out.extend_from_slice(text.as_bytes().get(..usize::from(length)).unwrap_or_default());
    out
}

fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut length = body.len();
    loop {
        let byte = u8::try_from(length % 128).unwrap_or(0);
        length /= 128;
        out.push(if length > 0 { byte | 0x80 } else { byte });
        if length == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

fn connect_packet(o: &MqttOptions) -> Vec<u8> {
    let mut flags = 0x02 | 0x04 | 0x08 | 0x20; // clean session; a retained, at-least-once will
    flags |= u8::from(o.user.is_some()) << 7;
    flags |= u8::from(o.password.is_some()) << 6;
    let mut body = string("MQTT");
    body.extend([4, flags]);
    body.extend(KEEP_ALIVE_S.to_be_bytes());
    body.extend(string(&o.client_id));
    body.extend(string(&o.will_topic));
    body.extend(string(o.will_message));
    for extra in [&o.user, &o.password].into_iter().flatten() {
        body.extend(string(extra));
    }
    packet(0x10, &body)
}

fn read_packet(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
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
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    let mut body = vec![0; length.min(64 * 1024)];
    stream.read_exact(&mut body)?;
    Ok((first, body))
}

/// A published message: topic, payload and, for at-least-once, its id.
fn published(first: u8, body: &[u8]) -> Option<(String, Vec<u8>, Option<[u8; 2]>)> {
    let (length, rest) = body.split_first_chunk::<2>()?;
    let (topic, rest) = rest.split_at_checked(usize::from(u16::from_be_bytes(*length)))?;
    let (id, payload) = if first & 0x06 == 0 {
        (None, rest)
    } else {
        let (id, payload) = rest.split_first_chunk::<2>()?;
        (Some(*id), payload)
    };
    Some((String::from_utf8_lossy(topic).into_owned(), payload.to_vec(), id))
}

/// One connection from start to loss. `Ok` is a broker that answered: its CONNACK code.
fn session(shared: &Shared, options: &MqttOptions, events: &Sender<MqttEvent>) -> std::io::Result<u8> {
    let address = (options.host.as_str(), options.port)
        .to_socket_addrs()?
        .find(SocketAddr::is_ipv4)
        .ok_or(std::io::ErrorKind::NotFound)?;
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    stream.write_all(&connect_packet(options))?;
    let (first, body) = read_packet(&mut stream)?;
    let code = body.get(1).copied().filter(|_| first == 0x20);
    let code = code.ok_or(std::io::ErrorKind::InvalidData)?;
    if code != 0 {
        return Ok(code);
    }
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    *shared.stream() = Some(stream.try_clone()?);
    let _ = events.send(MqttEvent::Connected);
    let mut pinged = Instant::now();
    while !shared.closed.load(Ordering::SeqCst) {
        if pinged.elapsed() >= Duration::from_secs(u64::from(KEEP_ALIVE_S) / 2) {
            shared.write(&[0xC0, 0x00]);
            pinged = Instant::now();
        }
        // wait for the first byte without losing part of a packet to the timeout
        match stream.peek(&mut [0]) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
                continue;
            }
            Err(e) => return Err(e),
        }
        let (first, body) = read_packet(&mut stream)?;
        if first >> 4 != 3 {
            continue; // acknowledgements and pings
        }
        let Some((topic, payload, id)) = published(first, &body) else {
            continue;
        };
        if let Some([high, low]) = id {
            shared.write(&[0x40, 0x02, high, low]);
        }
        let _ = events.send(MqttEvent::Message { topic, payload });
    }
    Ok(0)
}

fn run(shared: &Shared, options: &MqttOptions, events: &Sender<MqttEvent>) {
    while !shared.closed.load(Ordering::SeqCst) {
        let outcome = session(shared, options, events);
        let was_connected = shared.stream().take().is_some();
        if shared.closed.load(Ordering::SeqCst) {
            return;
        }
        let event = match outcome {
            Ok(code) if code != 0 => MqttEvent::Refused(code),
            _ if was_connected => MqttEvent::Disconnected,
            _ => MqttEvent::Unreachable,
        };
        let _ = events.send(event);
        let again = Instant::now() + RECONNECT;
        while Instant::now() < again && !shared.closed.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub(crate) struct Client;

impl Mqtt for Client {
    fn open(&self, options: MqttOptions) -> Option<Box<dyn MqttSession>> {
        let shared = Arc::new(Shared::default());
        let (sender, events) = mpsc::channel();
        let connection = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("mqtt".to_owned())
            .spawn(move || run(&connection, &options, &sender))
            .ok()?;
        Some(Box::new(Session { shared, events }))
    }
}
