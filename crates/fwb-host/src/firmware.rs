//! Firmware slots on a PC: an upload is checked like on the board, then thrown away.

use fwb_app::update::{Firmware, Slot, Writer};
use fwb_core::image::SLOT_SIZE;

pub(crate) struct Discard;

struct Sink;

impl Writer for Sink {
    fn write(&mut self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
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

    fn begin(&self, _: usize) -> Result<Box<dyn Writer + '_>, String> {
        Ok(Box::new(Sink))
    }
}
