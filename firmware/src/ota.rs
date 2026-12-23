//! The firmware slots, with ESP-IDF's update and rollback: the C++ era bootloader keeps a new image "pending" until the
//! application confirms it.

use std::sync::{Mutex, MutexGuard, PoisonError};

use esp_idf_svc::ota::{EspOta, EspOtaUpdate, SlotState};
use esp_idf_svc::sys::EspError;
use fwb_app::update::{Fill, Firmware, Refusal, Slot, Writer};
use fwb_core::image::SLOT_SIZE;

/// The update driver is one per program: one user at a time.
#[derive(Default)]
pub(crate) struct BoardFirmware {
    driver: Mutex<()>,
    /// The slots as last read: answered while an image is being written, which can take as long as a download.
    seen: Mutex<Option<Slot>>,
}

struct Update<'a, 'b>(&'a mut EspOtaUpdate<'b>);

impl Writer for Update<'_, '_> {
    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        self.0.write(data).map_err(|e| e.to_string())
    }
}

impl BoardFirmware {
    fn turn(&self) -> MutexGuard<'_, ()> {
        self.driver.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn seen(&self) -> MutexGuard<'_, Option<Slot>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps the running image: without this the next restart goes back to the one before.
    pub(crate) fn confirm(&self) -> Result<(), EspError> {
        let _turn = self.turn();
        let mut ota = EspOta::new()?;
        if ota.get_running_slot()?.state == SlotState::Unverified {
            ota.mark_running_slot_valid()?;
            log::info!("new firmware confirmed");
        }
        Ok(())
    }
}

impl Firmware for BoardFirmware {
    fn slot(&self) -> Slot {
        let _turn = match self.driver.try_lock() {
            Ok(turn) => turn,
            Err(_) => match self.seen().clone() {
                Some(seen) => return seen,
                None => self.turn(),
            },
        };
        let ota = EspOta::new().ok();
        let running = ota.as_ref().and_then(|o| o.get_running_slot().ok());
        let rolled_back = ota
            .as_ref()
            .and_then(|o| o.get_last_invalid_slot().ok())
            .flatten()
            .is_some();
        let state = running.as_ref().map_or("unknown", |slot| match slot.state {
            SlotState::Unverified => "pending",
            SlotState::Valid => "valid",
            SlotState::Invalid => "invalid",
            SlotState::Factory | SlotState::Unknown => "undefined",
        });
        let slot = Slot {
            running: running.map_or_else(|| "?".to_owned(), |slot| slot.label.as_str().to_owned()),
            state,
            max_bytes: SLOT_SIZE,
            rolled_back,
        };
        *self.seen() = Some(slot.clone());
        slot
    }

    fn flash(&self, size: usize, fill: &mut Fill<'_>) -> Result<(), Refusal> {
        let _turn = self.turn();
        let start = |e: EspError| (400, format!("The update could not start: {e}"));
        let mut ota = EspOta::new().map_err(start)?;
        let mut update = ota.initiate_update_with_known_size(size).map_err(start)?;
        if let Err(refusal) = fill(&mut Update(&mut update)) {
            if let Err(error) = update.abort() {
                log::warn!("abandoning the update: {error}");
            }
            return Err(refusal);
        }
        // makes the new image the one the next start runs, marked as pending
        update
            .complete()
            .map_err(|e| (400, format!("The update could not be finished: {e}")))
    }
}
