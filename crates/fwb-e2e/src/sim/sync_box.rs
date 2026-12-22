//! The Sync Box: frames as `tools/reference/protocol.py` builds them, sent straight to the board.

use std::net::{Ipv4Addr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fwb_core::frame::{BOX_PORT, ZONES, Zones};

use super::{Shared, lock};
use crate::Res;

/// Frame interval of the continuous picture: one smoothing step of the box.
pub(crate) const INTERVAL: Duration = Duration::from_millis(60);

/// Builds a frame. `flip` sends the key's last byte with its lowest bit flipped, as the newer box does.
pub(crate) fn encode(zones: &Zones, key: &[u8], flip: bool) -> Vec<u8> {
    let plain = [0x06, 0x04, 0x06]
        .into_iter()
        .chain(zones.as_flattened().iter().copied());
    let body: Vec<u8> = plain.zip(key.iter().cycle()).map(|(p, k)| p ^ k).collect();
    let total = 8 + key.len() + body.len();
    let length = u8::try_from(total - 5).unwrap_or(0);
    let b6 = if length % 2 == 1 {
        length.wrapping_sub(0x1F)
    } else {
        length.wrapping_sub(0x1D)
    };
    let last = key.last().copied().unwrap_or(0);
    let mut frame = vec![0x55, 0xAA, 0x5A, length, 0, 0, b6, last];
    frame.extend_from_slice(key);
    if flip && let Some(sent) = frame.last_mut() {
        *sent ^= 1;
    }
    frame.extend(body);
    let sum = frame
        .iter()
        .fold(167_u8, |sum, &byte| sum.wrapping_add(byte))
        .wrapping_sub(length);
    if let Some(checksum) = frame.get_mut(5) {
        *checksum = sum;
    }
    frame
}

/// All zones one colour.
pub(crate) fn solid(colour: [u8; 3]) -> Zones {
    [colour; ZONES]
}

/// Every zone its own colour, so a LED shows which zones it follows.
pub(crate) fn distinct() -> Zones {
    let mut zones = solid([0, 0, 0]);
    for (z, zone) in (0_u8..).zip(zones.iter_mut()) {
        *zone = [20 + z * 9, 235 - z * 9, z.wrapping_mul(67).wrapping_add(40)];
    }
    zones
}

/// The key of the `n`th frame: 3 to 10 bytes, different every time.
fn key(n: u32) -> Vec<u8> {
    let length = 3 + n % 8;
    (0..length)
        .map(|i| (n.wrapping_mul(2_654_435_761).rotate_left(i * 3 + 7) >> 8).to_le_bytes()[0])
        .collect()
}

pub(crate) struct SyncBox {
    socket: Arc<UdpSocket>,
    picture: Shared<Option<Zones>>,
    sent: u32,
}

impl SyncBox {
    pub(crate) fn start(board: Ipv4Addr) -> Res<Self> {
        let socket = Arc::new(UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?);
        socket.connect((board, BOX_PORT))?;
        let picture: Shared<Option<Zones>> = Arc::new(Mutex::new(None));
        let (out, shown) = (Arc::clone(&socket), Arc::clone(&picture));
        std::thread::spawn(move || {
            let mut n = 1_000_u32;
            loop {
                let zones = *lock(&shown);
                if let Some(zones) = zones {
                    n = n.wrapping_add(1);
                    let _ = out.send(&encode(&zones, &key(n), n.is_multiple_of(2)));
                }
                std::thread::sleep(INTERVAL);
            }
        });
        Ok(Self {
            socket,
            picture,
            sent: 0,
        })
    }

    /// Keeps sending this picture.
    pub(crate) fn show(&self, zones: Zones) {
        *lock(&self.picture) = Some(zones);
    }

    /// Stops the continuous picture: the box goes quiet, or the test sends frames one by one.
    pub(crate) fn silence(&self) {
        if lock(&self.picture).take().is_some() {
            std::thread::sleep(INTERVAL + Duration::from_millis(20));
        }
    }

    /// One frame; the continuous picture stops, so only the frames sent here arrive.
    pub(crate) fn send(&mut self, zones: &Zones) {
        self.silence();
        self.sent = self.sent.wrapping_add(1);
        let _ = self
            .socket
            .send(&encode(zones, &key(self.sent), self.sent.is_multiple_of(2)));
    }

    /// `count` frames of one picture, one box interval apart.
    pub(crate) fn send_for(&mut self, zones: &Zones, count: u32, interval: Duration) {
        for _ in 0..count {
            self.send(zones);
            std::thread::sleep(interval);
        }
    }

    pub(crate) fn send_raw(&self, datagram: &[u8]) {
        self.silence();
        let _ = self.socket.send(datagram);
    }
}
