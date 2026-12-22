//! Firmware slots on a PC: an upload is checked like on the board, then thrown away.

use fwb_app::update::{Fill, Firmware, Refusal, Slot, Writer};
use fwb_core::image::SLOT_SIZE;

pub(crate) struct Discard;

struct Sink;

impl Writer for Sink {
    fn write(&mut self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

impl Firmware for Discard {
    fn slot(&self) -> Slot {
        Slot {
            running: "pc".to_owned(),
            state: "valid",
            max_bytes: SLOT_SIZE,
            rolled_back: false,
        }
    }

    fn flash(&self, _: usize, fill: &mut Fill<'_>) -> Result<(), Refusal> {
        fill(&mut Sink)
    }
}
