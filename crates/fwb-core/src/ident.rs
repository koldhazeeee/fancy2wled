//! How the board names itself, and why it last restarted.

/// The board's id: the 12 hex digits of its MAC address, last byte first. That is what the C++ firmware printed (it
/// read the address as a little-endian number), and Home Assistant entities are named after it.
#[must_use]
pub fn device_id(mac: [u8; 6]) -> [u8; 12] {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut id = [b'0'; 12];
    let (pairs, _) = id.as_chunks_mut::<2>();
    for (pair, byte) in pairs.iter_mut().zip(mac.iter().rev()) {
        for (digit, nibble) in pair.iter_mut().zip([byte >> 4, byte & 15]) {
            *digit = HEX.get(usize::from(nibble)).copied().unwrap_or(b'0');
        }
    }
    id
}

/// ESP-IDF's reset reason code in words.
#[must_use]
pub const fn reset_reason_name(code: u8) -> &'static str {
    match code {
        1 => "power on",
        2 => "reset button",
        3 => "software restart",
        4 => "crash (panic)",
        5 => "watchdog (interrupt)",
        6 => "watchdog (a task stopped responding)",
        7 => "watchdog",
        8 => "deep sleep",
        9 => "brownout (the power supply dipped)",
        10 => "SDIO",
        11 => "restart over USB",
        _ => "unknown",
    }
}

/// Whether the reason points at a fault: a crash, a watchdog or a brownout.
#[must_use]
pub const fn reset_reason_unexpected(code: u8) -> bool {
    matches!(code, 4..=7 | 9)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_the_mac_backwards() {
        assert_eq!(&device_id([0xAA, 0xBB, 0xCC, 0x01, 0x02, 0x03]), b"030201CCBBAA");
    }

    #[test]
    fn faults_are_told_from_normal_starts() {
        assert!(reset_reason_unexpected(4) && reset_reason_unexpected(9));
        assert!(!reset_reason_unexpected(1) && !reset_reason_unexpected(3));
        assert_eq!(reset_reason_name(3), "software restart");
    }
}
