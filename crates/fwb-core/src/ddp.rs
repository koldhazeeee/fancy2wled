//! DDP, the protocol WLED takes realtime pixel data in (UDP 4048).

/// The UDP port a WLED listens on.
pub const PORT: u16 = 4048;
/// Bytes of the packet header.
pub const HEADER_LEN: usize = 10;
/// Most pixel bytes in one packet.
pub const MAX_DATA: usize = 1440;

/// What the pixel bytes mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pixels {
    /// Three bytes per LED.
    Rgb,
    /// Four bytes per LED.
    Rgbw,
}

impl Pixels {
    /// Bytes one LED takes.
    #[must_use]
    pub const fn bytes_per_led(self) -> usize {
        match self {
            Self::Rgb => 3,
            Self::Rgbw => 4,
        }
    }

    const fn data_type(self) -> u8 {
        match self {
            Self::Rgb => 0x0B,
            Self::Rgbw => 0x1B,
        }
    }
}

/// The header of one packet. `byte_offset` is the first LED's index times the bytes per LED; `push` marks the last
/// packet of a frame, which tells WLED to show it.
#[must_use]
pub const fn header(sequence: u8, pixels: Pixels, byte_offset: u32, length: u16, push: bool) -> [u8; HEADER_LEN] {
    let [o0, o1, o2, o3] = byte_offset.to_be_bytes();
    let [l0, l1] = length.to_be_bytes();
    // version 1 and the push flag; 1 = the device's default output
    let flags = if push { 0x41 } else { 0x40 };
    [flags, sequence, pixels.data_type(), 0x01, o0, o1, o2, o3, l0, l1]
}
