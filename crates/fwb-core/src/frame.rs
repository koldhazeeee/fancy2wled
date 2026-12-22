//! Sync Box datagrams: decoding and classification. How the layout was worked out: `docs/PROTOCOL.md`.
//!
//! ```text
//! 55 AA 5A n 00 b5 b6 b7 | KEY (len - 83 bytes) | DATA (75 bytes)
//! n = len - 5      b5 = checksum      plaintext = DATA xor KEY = 06 04 06 + 24 x RGB
//! ```
//!
//! The key's last byte is taken from header byte `b7`: the first box sends the two equal, a newer box sends the
//! key's last byte with its lowest bit flipped and the true one only in `b7`.

/// Number of picture zones in one frame: 6 columns by 4 rows, zone = row * 6 + column, row 0 on top, column 0 on the left.
pub const ZONES: usize = 24;
/// Zones in one row of the picture.
pub const COLUMNS: usize = 6;
/// One colour as red, green, blue.
pub type Rgb = [u8; 3];
/// The colours of all zones of one picture.
pub type Zones = [Rgb; ZONES];
/// A colour being worked on, 0 to 255 per channel.
pub type Rgbf = [f32; 3];
/// A picture being worked on: every zone's colour as floats.
pub type Picture = [Rgbf; ZONES];
/// The UDP port the box broadcasts to.
pub const BOX_PORT: u16 = 19875;

const MAGIC: [u8; 3] = [0x55, 0xAA, 0x5A];
const MARK: [u8; 3] = [0x06, 0x04, 0x06];
const HEADER: usize = 8;
/// Marker plus 24 colours.
const PAYLOAD: usize = 3 + ZONES * 3;
const MAX_KEY: usize = 10;
/// Frame sizes with a key of 3 to 10 bytes.
const MIN_FRAME: usize = HEADER + 3 + PAYLOAD;
const MAX_FRAME: usize = HEADER + MAX_KEY + PAYLOAD;
/// Longest datagram that is still looked at for the box's framing.
const MAX_FRAMED: usize = 260;

/// What a datagram on the box's port is. This tells "the box is silent" from "the box changed what it sends".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Datagram {
    /// A frame that decodes.
    Frame {
        /// The picture.
        zones: Zones,
        /// Whether header byte 5 matches. Not required for decoding, so a changed checksum cannot break the relay.
        checksum_ok: bool,
    },
    /// The box's framing (magic bytes, length byte) around a payload that cannot be read.
    NewLayout {
        /// The first three payload bytes after undoing the key, when the size is one the key length is known for.
        head: Option<[u8; 3]>,
        /// Whether header byte 5 matches: if so it is the same protocol with a new payload.
        checksum_ok: bool,
    },
    /// Anything else: other data on the port, a changed header, a damaged datagram.
    Unreadable,
}

/// The key of a frame of a known size and the data it covers.
struct Keyed<'a> {
    key: [u8; MAX_KEY],
    key_len: usize,
    data: &'a [u8],
}

impl Keyed<'_> {
    fn split(frame: &[u8]) -> Option<Keyed<'_>> {
        if !(MIN_FRAME..=MAX_FRAME).contains(&frame.len()) {
            return None;
        }
        let key_len = frame.len() - HEADER - PAYLOAD;
        let (header, rest) = frame.split_at_checked(HEADER)?;
        let (sent, data) = rest.split_at_checked(key_len)?;
        let mut key = [0; MAX_KEY];
        let used = key.get_mut(..key_len)?;
        used.copy_from_slice(sent);
        *used.last_mut()? = *header.last()?;
        Some(Keyed { key, key_len, data })
    }

    /// The payload with the key undone.
    fn plain(&self) -> impl Iterator<Item = u8> {
        self.data
            .iter()
            .zip(self.key.iter().take(self.key_len).cycle())
            .map(|(&byte, &key)| byte ^ key)
    }
}

/// Magic bytes and a length byte that matches the size.
fn has_framing(frame: &[u8]) -> bool {
    frame.starts_with(&MAGIC) && frame.get(3).is_some_and(|&n| usize::from(n) + 5 == frame.len())
}

/// Decodes one datagram; `None` when it is not a readable frame.
#[must_use]
pub fn decode(frame: &[u8]) -> Option<Zones> {
    if !has_framing(frame) {
        return None;
    }
    let keyed = Keyed::split(frame)?;
    let mut plain = keyed.plain();
    if !MARK.iter().all(|&mark| plain.next() == Some(mark)) {
        return None;
    }
    let mut zones = [[0; 3]; ZONES];
    for (out, value) in zones.as_flattened_mut().iter_mut().zip(plain) {
        *out = value;
    }
    Some(zones)
}

/// Header byte 5: 167 plus the sum of every byte except bytes 3 and 5, modulo 256.
#[must_use]
pub fn checksum_ok(frame: &[u8]) -> bool {
    if frame.len() < HEADER {
        return false;
    }
    let sum = frame
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != 3 && i != 5)
        .fold(167_u8, |sum, (_, &byte)| sum.wrapping_add(byte));
    frame.get(5) == Some(&sum)
}

/// Decodes a datagram, or says what kind of unreadable it is.
#[must_use]
pub fn classify(frame: &[u8]) -> Datagram {
    if let Some(zones) = decode(frame) {
        return Datagram::Frame {
            zones,
            checksum_ok: checksum_ok(frame),
        };
    }
    if !(12..=MAX_FRAMED).contains(&frame.len()) || !has_framing(frame) {
        return Datagram::Unreadable;
    }
    let head = Keyed::split(frame).and_then(|keyed| {
        let mut plain = keyed.plain();
        Some([plain.next()?, plain.next()?, plain.next()?])
    });
    Datagram::NewLayout {
        head,
        checksum_ok: checksum_ok(frame),
    }
}

/// Swaps the picture's left and right, for a box that sends its zones mirrored (setting `box.mirror`).
pub fn mirror(zones: &mut Zones) {
    let (rows, _) = zones.as_chunks_mut::<COLUMNS>();
    for row in rows {
        row.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_swaps_columns_and_keeps_rows() {
        let mut zones: Zones = core::array::from_fn(|i| [u8::try_from(i).unwrap(), 0, 0]);
        mirror(&mut zones);
        let reds: [u8; ZONES] = core::array::from_fn(|i| zones[i][0]);
        assert_eq!(reds[..6], [5, 4, 3, 2, 1, 0]);
        assert_eq!(reds[18..], [23, 22, 21, 20, 19, 18]);
    }
}
