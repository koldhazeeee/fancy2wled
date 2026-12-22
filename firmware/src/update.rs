//! Firmware upload, with the C++ firmware's rules: the update password, the image checks, and no update while the
//! running image is unconfirmed (the bootloader could then not go back to a good one).

use std::sync::atomic::Ordering;
use std::time::Duration;

use esp_idf_svc::http::server::{EspHttpConnection, Request};
use esp_idf_svc::ota::{EspOta, SlotState};
use fwb_core::auth::Attempt;
use fwb_core::image::{self, CHIP_ESP32S3, HEAD_LEN, MarkScanner, SLOT_SIZE};
use serde_json::{Value, json};

use crate::web::Shared;

/// A refusal: the HTTP status and the message.
pub(crate) type Refusal = (u16, String);

const CHUNK: usize = 4096;

fn refuse<T>(status: u16, message: impl Into<String>) -> Result<T, Refusal> {
    Err((status, message.into()))
}

fn internal(error: impl std::fmt::Display) -> Refusal {
    (500, format!("Writing to flash failed: {error}"))
}

/// What `GET /api/ota` answers.
pub(crate) fn info(shared: &Shared) -> Value {
    let ota = EspOta::new();
    let running = ota.as_ref().ok().and_then(|o| o.get_running_slot().ok());
    let rolled_back = ota
        .as_ref()
        .ok()
        .and_then(|o| o.get_last_invalid_slot().ok())
        .flatten()
        .is_some();
    let state = running.as_ref().map_or("unknown", |slot| match slot.state {
        SlotState::Unverified => "pending",
        SlotState::Valid => "valid",
        SlotState::Invalid => "invalid",
        SlotState::Factory => "factory",
        SlotState::Unknown => "undefined",
    });
    json!({
        "enabled": shared.settings.update_enabled,
        "passSet": !shared.settings.update_password.is_empty(),
        "version": crate::VERSION,
        "slot": running.as_ref().map_or("?", |slot| slot.label.as_str()),
        "imageState": state,
        "maxBytes": SLOT_SIZE,
        "rolledBack": rolled_back,
        "busy": shared.updating.load(Ordering::SeqCst),
    })
}

fn authorise(shared: &Shared, request: &Request<&mut EspHttpConnection<'_>>) -> Result<(), Refusal> {
    if !shared.settings.update_enabled {
        return refuse(
            403,
            "Firmware updates are switched off. Set an update password and switch updates on in the setup page first.",
        );
    }
    let Some(given) = request.header("X-Update-Password") else {
        return refuse(401, "Enter the update password.");
    };
    let now = u64::try_from(shared.started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let Ok(mut lockout) = shared.lockout.lock() else {
        return refuse(500, "Try again after a restart.");
    };
    match lockout.attempt(given, &shared.settings.update_password, now) {
        Attempt::Right => Ok(()),
        Attempt::Wrong => refuse(401, "Wrong update password."),
        Attempt::Locked => refuse(429, "Too many wrong passwords. Wait a minute and try again."),
    }
}

/// Reads some of the body; an early end is an interrupted upload.
fn receive(request: &mut Request<&mut EspHttpConnection<'_>>, buffer: &mut [u8]) -> Result<usize, Refusal> {
    match request.read(buffer) {
        Ok(0) | Err(_) => refuse(400, "The upload was interrupted. Nothing was changed."),
        Ok(length) => Ok(length),
    }
}

fn write_image(request: &mut Request<&mut EspHttpConnection<'_>>, total: usize) -> Result<(), Refusal> {
    let mut buffer = vec![0; CHUNK];
    let mut have = 0;
    // the first bytes decide whether this is firmware at all
    while have < HEAD_LEN {
        let Some(space) = buffer.get_mut(have..) else { break };
        have += receive(request, space)?;
    }
    let head = buffer.get(..have).unwrap_or_default();
    image::check_head(head, CHIP_ESP32S3).map_err(|why| (400, why.message().to_owned()))?;

    let mut ota = EspOta::new().map_err(|_| (409, "An update is already running.".to_owned()))?;
    if ota.get_running_slot().map_err(internal)?.state == SlotState::Unverified {
        return refuse(
            400,
            "The firmware that is running has not been confirmed yet. Try again in a minute.",
        );
    }
    let mut update = ota.initiate_update_with_known_size(total).map_err(internal)?;
    let mut scanner = MarkScanner::default();
    let mut got = 0;
    let mut length = have;
    loop {
        let data = buffer.get(..length).unwrap_or_default();
        scanner.push(data);
        if let Err(error) = update.write(data) {
            let _ = update.abort();
            return Err(internal(error));
        }
        got += length;
        if got >= total {
            break;
        }
        let want = (total - got).min(CHUNK);
        length = match buffer.get_mut(..want).map(|space| receive(request, space)) {
            Some(Ok(length)) => length,
            Some(Err(refusal)) => {
                let _ = update.abort();
                return Err(refusal);
            }
            None => {
                let _ = update.abort();
                return refuse(500, "Out of memory.");
            }
        };
    }
    if !scanner.found() {
        let _ = update.abort();
        return refuse(
            400,
            "That file is not a Fancy2WLED firmware (it is for something else). Nothing was changed.",
        );
    }
    // makes the new image the one the next start runs, marked as pending
    update.complete().map_err(internal)
}

/// `POST /api/ota`: the body is the image. On success the board restarts shortly after the answer.
pub(crate) fn upload(shared: &Shared, request: &mut Request<&mut EspHttpConnection<'_>>) -> Result<(), Refusal> {
    authorise(shared, request)?;
    let total = request
        .header("Content-Length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if total < HEAD_LEN {
        return refuse(400, "That file is too small to be a firmware image.");
    }
    if total > SLOT_SIZE {
        return refuse(
            400,
            format!("That file is larger than the firmware slot ({} KB).", SLOT_SIZE / 1024),
        );
    }
    if shared.updating.swap(true, Ordering::SeqCst) {
        return refuse(409, "An update is already running.");
    }
    let outcome = write_image(request, total);
    if outcome.is_ok() {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(1200));
            esp_idf_svc::hal::reset::restart();
        });
    } else {
        shared.updating.store(false, Ordering::SeqCst);
    }
    outcome
}
