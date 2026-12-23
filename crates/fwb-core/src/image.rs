//! What an uploaded firmware file has to look like before it is written to flash. An ESP32 application image starts
//! with its header (magic `0xE9` at offset 0, the chip id at offset 12), followed by the first segment, which begins
//! with the application descriptor (magic `0xABCD5432` at offset 32). A bootloader, a partition table, a merged image or
//! a text file fail one of these. The image must also contain [`MARK`], so firmware of another project is refused.

/// Text every `Fancy2WLED` image contains.
pub const MARK: &[u8] = b"FANCY2WLED-IMAGE-MARK-1";
/// How much of the start of the file [`check_head`] needs.
pub const HEAD_LEN: usize = 112;
/// Chip id of the ESP32-S3 in an image header.
pub const CHIP_ESP32S3: u16 = 9;
/// Size of each firmware slot in the board's partition table.
pub const SLOT_SIZE: usize = 0x33_0000;

const MAGIC: u8 = 0xE9;
const DESCRIPTOR_MAGIC: u32 = 0xABCD_5432;

/// Why a file is not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Shorter than the parts that are checked.
    TooShort,
    /// Not an ESP32 image.
    NotAnImage,
    /// An image for another chip.
    WrongChip,
    /// An image without an application descriptor (a bootloader, say).
    NotAnApplication,
}

impl Refused {
    /// The message the setup page shows.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::TooShort => "That file is too small to be a firmware image.",
            Self::NotAnImage => {
                "That is not a firmware image (use the firmware .bin, not a merged or bootloader file)."
            }
            Self::WrongChip => "That firmware is for a different chip (this board has an ESP32-S3).",
            Self::NotAnApplication => {
                "That is not an application image (use the firmware .bin, not the bootloader or the partition table)."
            }
        }
    }
}

/// Checks the first bytes of an upload.
///
/// # Errors
///
/// Says why the file cannot be firmware for this board.
pub fn check_head(head: &[u8], chip: u16) -> Result<(), Refused> {
    let head = head.get(..HEAD_LEN).ok_or(Refused::TooShort)?;
    if head.first() != Some(&MAGIC) {
        return Err(Refused::NotAnImage);
    }
    let found_chip = head
        .get(12..14)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes);
    if found_chip != Some(chip) {
        return Err(Refused::WrongChip);
    }
    let descriptor = head
        .get(32..36)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes);
    if descriptor != Some(DESCRIPTOR_MAGIC) {
        return Err(Refused::NotAnApplication);
    }
    Ok(())
}

/// Looks for [`MARK`] in an upload that arrives in pieces.
#[derive(Clone, Copy, Debug, Default)]
pub struct MarkScanner {
    matched: usize,
    found: bool,
}

impl MarkScanner {
    /// The next piece, in order.
    pub fn push(&mut self, data: &[u8]) {
        for &byte in data {
            if self.found {
                return;
            }
            // the first character occurs nowhere else in the mark, so a failed match only restarts at this byte
            if MARK.get(self.matched) == Some(&byte) {
                self.matched += 1;
                self.found = self.matched == MARK.len();
            } else {
                self.matched = usize::from(MARK.first() == Some(&byte));
            }
        }
    }

    /// Whether the mark has been seen.
    #[must_use]
    pub const fn found(&self) -> bool {
        self.found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> [u8; HEAD_LEN] {
        let mut head = [0; HEAD_LEN];
        head[0] = MAGIC;
        head[12] = 9;
        head[32..36].copy_from_slice(&DESCRIPTOR_MAGIC.to_le_bytes());
        head
    }

    #[test]
    fn a_good_head_is_accepted() {
        assert_eq!(check_head(&head(), CHIP_ESP32S3), Ok(()));
    }

    #[test]
    fn each_fault_is_named() {
        assert_eq!(
            check_head(&head()[..HEAD_LEN - 1], CHIP_ESP32S3),
            Err(Refused::TooShort)
        );
        let mut bad = head();
        bad[0] = 0;
        assert_eq!(check_head(&bad, CHIP_ESP32S3), Err(Refused::NotAnImage));
        let mut bad = head();
        bad[12] = 2;
        assert_eq!(check_head(&bad, CHIP_ESP32S3), Err(Refused::WrongChip));
        let mut bad = head();
        bad[32] ^= 1;
        assert_eq!(check_head(&bad, CHIP_ESP32S3), Err(Refused::NotAnApplication));
    }

    #[test]
    fn the_mark_is_found_across_pieces() {
        let mut text = [b'F'; 64];
        text[30..30 + MARK.len()].copy_from_slice(MARK);
        for piece in 1..text.len() {
            let mut scanner = MarkScanner::default();
            for chunk in text.chunks(piece) {
                scanner.push(chunk);
            }
            assert!(scanner.found(), "pieces of {piece}");
        }
    }

    #[test]
    fn a_partial_mark_is_not_enough() {
        let mut scanner = MarkScanner::default();
        scanner.push(&MARK[..MARK.len() - 1]);
        scanner.push(b"x1");
        assert!(!scanner.found());
    }
}
