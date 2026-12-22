//! Govee lights over their LAN API. The "razer" streaming mode takes one colour per segment and stretches them evenly
//! over the whole light. Independent implementation: `tools/reference/govee.py`.

use crate::frame::Rgb;

/// Most segments one frame can carry.
pub const MAX_SEGMENTS: usize = 60;
/// A multicast scan goes to this port ...
pub const SCAN_PORT: u16 = 4001;
/// ... lights answer to this one on the board ...
pub const REPLY_PORT: u16 = 4002;
/// ... and are controlled on this one.
pub const CONTROL_PORT: u16 = 4003;
/// Big enough for any message built here.
pub const MESSAGE_LEN: usize = 300;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const HEAD: &[u8] = br#"{"msg":{"cmd":"razer","data":{"pt":""#;
const TAIL: &[u8] = br#""}}}"#;

/// Standard base64 into `out`; `None` when it does not fit.
#[must_use]
pub fn base64<'a>(input: &[u8], out: &'a mut [u8]) -> Option<&'a str> {
    let length = input.len().div_ceil(3).checked_mul(4)?;
    let out = out.get_mut(..length)?;
    let (quads, _) = out.as_chunks_mut::<4>();
    for (chunk, quad) in input.chunks(3).zip(quads) {
        let mut bytes = [0; 3];
        bytes.iter_mut().zip(chunk).for_each(|(b, &c)| *b = c);
        let value = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
        for (i, (slot, shift)) in quad.iter_mut().zip([18, 12, 6, 0]).enumerate() {
            let index = usize::try_from((value >> shift) & 63).unwrap_or(0);
            // the last characters of a short final group are padding
            *slot = if i > chunk.len() {
                b'='
            } else {
                ALPHABET.get(index).copied().unwrap_or(b'=')
            };
        }
    }
    core::str::from_utf8(out).ok()
}

/// The command with `packet` base64-encoded inside.
fn wrap<'a>(packet: &[u8], out: &'a mut [u8]) -> Option<&'a str> {
    let room = out.len().checked_sub(HEAD.len() + TAIL.len())?;
    out.get_mut(..HEAD.len())?.copy_from_slice(HEAD);
    let encoded = base64(packet, out.get_mut(HEAD.len()..HEAD.len() + room)?)?.len();
    let end = HEAD.len() + encoded + TAIL.len();
    out.get_mut(HEAD.len() + encoded..end)?.copy_from_slice(TAIL);
    core::str::from_utf8(out.get(..end)?).ok()
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |x, &b| x ^ b)
}

/// Switches streaming mode on or off.
#[must_use]
pub fn enable_message(on: bool, out: &mut [u8]) -> Option<&str> {
    let mut packet = [0xBB, 0x00, 0x01, 0xB1, u8::from(on), 0];
    packet[5] = checksum(&packet[..5]);
    wrap(&packet, out)
}

/// One frame of 1 to [`MAX_SEGMENTS`] segment colours.
#[must_use]
pub fn frame_message<'a>(colours: &[Rgb], out: &'a mut [u8]) -> Option<&'a str> {
    let count = u8::try_from(colours.len())
        .ok()
        .filter(|_| (1..=MAX_SEGMENTS).contains(&colours.len()))?;
    let [high, low] = (2 + 3 * u16::from(count)).to_be_bytes();
    let mut packet = [0; 7 + 3 * MAX_SEGMENTS];
    packet
        .get_mut(..6)?
        .copy_from_slice(&[0xBB, high, low, 0xB0, 0x00, count]);
    let end = 6 + 3 * colours.len();
    packet.get_mut(6..end)?.copy_from_slice(colours.as_flattened());
    let sum = checksum(packet.get(..end)?);
    *packet.get_mut(end)? = sum;
    wrap(packet.get(..=end)?, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        let mut out = [0; MESSAGE_LEN];
        assert!(enable_message(true, &mut out).is_some_and(|m| m.contains(r#""pt":"uwABsQEK""#)));
        assert!(enable_message(false, &mut out).is_some_and(|m| m.contains(r#""pt":"uwABsQAL""#)));
        assert!(frame_message(&[], &mut out).is_none());
        assert!(frame_message(&[[1, 2, 3]; MAX_SEGMENTS + 1], &mut out).is_none());
        assert!(frame_message(&[[255; 3]; MAX_SEGMENTS], &mut out).is_some());
        assert!(frame_message(&[[1, 2, 3]; 20], &mut [0; 50]).is_none());
    }

    #[test]
    fn base64_pads() {
        let mut out = [0; 16];
        for (input, want) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input, &mut out), Some(want));
        }
        assert_eq!(base64(b"foobar", &mut [0; 7]), None);
    }
}
