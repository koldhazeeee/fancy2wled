//! Firmware upload over the web, with the C++ firmware's rules (`src/ota.cpp`): the update password, the image checks,
//! and no update while the running image is unconfirmed (the bootloader could then not go back to a good one). The
//! platform provides the slot that is written.

use std::io::{ErrorKind, Read};

use fwb_core::auth::Attempt;
use fwb_core::image::{self, CHIP_ESP32S3, HEAD_LEN, MarkScanner};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::api::{After, Body, Response, Server, Source, foreign};
use crate::store::Store;

const CHUNK: usize = 4096;
/// A new firmware is confirmed after this long.
const CONFIRM_S: u64 = 45;

/// The firmware slot that is not running, and the state of the one that is.
#[derive(Clone, Debug)]
pub struct Slot {
    /// The running slot's name.
    pub running: String,
    /// `new`, `pending`, `valid`, `invalid`, `aborted`, `undefined` or `unknown`.
    pub state: &'static str,
    /// The largest image the other slot takes.
    pub max_bytes: usize,
    /// An update did not start properly and was undone.
    pub rolled_back: bool,
}

/// Where the bytes of an image go.
pub trait Writer {
    /// The next part of the image.
    ///
    /// # Errors
    ///
    /// Says why it could not be written.
    fn write(&mut self, data: &[u8]) -> Result<(), String>;
}

/// A refused or failed upload: the HTTP status and the message.
pub type Refusal = (u16, String);

/// Writes an image into the opened slot.
pub type Fill<'a> = dyn FnMut(&mut dyn Writer) -> Result<(), Refusal> + 'a;

/// The board's firmware slots.
pub trait Firmware: Send + Sync {
    /// The slots now.
    fn slot(&self) -> Slot;

    /// Opens the other slot for an image of `size` bytes and passes it to `fill`. When `fill` succeeds the image is made
    /// the one the next start runs; otherwise it is abandoned.
    ///
    /// # Errors
    ///
    /// What `fill` says, or why the update could not start or finish.
    fn flash(&self, size: usize, fill: &mut Fill<'_>) -> Result<(), Refusal>;
}

fn refuse<T>(status: u16, message: impl Into<String>) -> Result<T, Refusal> {
    Err((status, message.into()))
}

/// How many times in a row the body may not arrive in time before the upload is given up, as the C++ firmware did:
/// each wait is the web server's own few seconds.
const PATIENCE: u32 = 10;

/// How an image is arriving, for what is said when it does not.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Arriving {
    /// From the browser.
    Upload,
    /// From the release on the internet.
    Download,
}

impl Arriving {
    const fn noun(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
        }
    }
}

/// Some of the body; an early end is an interrupted transfer.
fn receive(body: &mut dyn Read, buffer: &mut [u8], how: Arriving) -> Result<usize, Refusal> {
    let interrupted = || refuse(400, format!("The {} was interrupted. Nothing was changed.", how.noun()));
    for _ in 0..=PATIENCE {
        match body.read(buffer) {
            Ok(0) => return interrupted(),
            Ok(length) => return Ok(length),
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {}
            Err(_) => return interrupted(),
        }
    }
    refuse(408, format!("The {} stalled. Nothing was changed.", how.noun()))
}

/// Refuses while the running image is not confirmed: the bootloader could then not go back to a good one.
pub(crate) fn confirmed(slot: &Slot, uptime_s: u64) -> Result<(), Refusal> {
    if slot.state != "pending" {
        return Ok(());
    }
    let seconds = CONFIRM_S.saturating_sub(uptime_s).max(1);
    refuse(
        400,
        format!(
            "The firmware that is running has not been confirmed yet (a new firmware is checked for about a minute \
             after it starts, so that a bad one can be undone). Try again in {seconds} seconds."
        ),
    )
}

/// An image on its way into the other slot.
pub(crate) struct Image<'a> {
    pub(crate) firmware: &'a dyn Firmware,
    /// Its length.
    pub(crate) total: usize,
    /// The SHA-256 it has to have, when the release says.
    pub(crate) sha256: Option<[u8; 32]>,
    pub(crate) how: Arriving,
}

impl Image<'_> {
    /// Checks the image and writes it; it is made the next one to start only if every check passes. `start` is called
    /// once the first bytes have shown it to be firmware, before anything is written.
    pub(crate) fn write(&self, uptime_s: u64, body: &mut dyn Read, start: impl FnOnce()) -> Result<(), Refusal> {
        let &Self {
            firmware,
            total,
            sha256,
            how,
        } = self;
        let mut buffer = vec![0; CHUNK];
        let mut have = 0;
        // the first bytes decide whether this is firmware at all
        while have < HEAD_LEN {
            let Some(space) = buffer.get_mut(have..) else { break };
            have += receive(body, space, how)?;
        }
        let slot = firmware.slot();
        confirmed(&slot, uptime_s)?;
        image::check_head(buffer.get(..have).unwrap_or_default(), CHIP_ESP32S3)
            .map_err(|why| (400, why.message().to_owned()))?;
        if total > slot.max_bytes {
            let kb = slot.max_bytes / 1024;
            return refuse(400, format!("That file is larger than the firmware slot ({kb} KB)."));
        }
        start();
        let mut fill = |writer: &mut dyn Writer| {
            let mut scanner = MarkScanner::default();
            let mut hash = sha256.map(|_| Sha256::new());
            let (mut got, mut length) = (0, have);
            loop {
                let data = buffer.get(..length).unwrap_or_default();
                scanner.push(data);
                if let Some(hash) = &mut hash {
                    hash.update(data);
                }
                writer
                    .write(data)
                    .map_err(|e| (500, format!("Writing to flash failed: {e}")))?;
                got += length;
                if got >= total {
                    break;
                }
                let want = (total - got).min(CHUNK);
                let Some(space) = buffer.get_mut(..want) else {
                    break;
                };
                length = receive(body, space, how)?;
            }
            if !scanner.found() {
                return refuse(
                    400,
                    "That file is not a Fancy2WLED firmware (it is for something else). Nothing was changed.",
                );
            }
            if let (Some(hash), Some(expected)) = (hash, sha256)
                && (got != total || <[u8; 32]>::from(hash.finalize()) != expected)
            {
                return refuse(
                    400,
                    "The download is not the file the release was signed for. Nothing was changed.",
                );
            }
            Ok(())
        };
        firmware.flash(total, &mut fill)
    }
}

impl<S: Store> Server<'_, S> {
    fn write_image(&self, total: usize, body: &mut dyn Read) -> Result<(), Refusal> {
        let image = Image {
            firmware: self.firmware,
            total,
            sha256: None,
            how: Arriving::Upload,
        };
        // the lights are handed back while the flash is written
        image.write(self.device.uptime_s, body, || self.relay().set_updating(true))
    }

    pub(crate) fn check_update(&mut self, password: Option<&str>, total: usize, now_ms: u64) -> Result<(), Refusal> {
        let settings = self.app.live();
        if !settings.update_on || settings.update_password.is_empty() {
            return refuse(
                403,
                "Firmware updates are switched off. Set an update password and switch updates on in the setup page \
                 first.",
            );
        }
        let Some(given) = password else {
            return refuse(401, "Enter the update password.");
        };
        match self.app.check_update_password(given, now_ms) {
            Attempt::Right => {}
            Attempt::Wrong => return refuse(401, "Wrong update password."),
            Attempt::Locked => return refuse(429, "Too many wrong passwords. Wait a minute and try again."),
        }
        if total < HEAD_LEN {
            return refuse(400, "That file is too small to be a firmware image.");
        }
        // (the download does not hold the lights until it has seen firmware arrive)
        if self.relay().updating() || self.online.installing() {
            return refuse(409, "An update is already running.");
        }
        Ok(())
    }

    /// `POST /api/ota`: the body is the image, `total` bytes long, the password in `X-Update-Password`. On success the
    /// board restarts.
    #[must_use]
    pub fn update(
        &mut self,
        source: Source<'_>,
        password: Option<&str>,
        total: usize,
        now_ms: u64,
        body: &mut dyn Read,
    ) -> Response {
        if let Some(refused) = foreign(source, self.device.access_point) {
            return refused;
        }
        let outcome = self.check_update(password, total, now_ms).and_then(|()| {
            self.write_image(total, body)
                .inspect_err(|_| self.relay().set_updating(false))
        });
        let mut response = match outcome {
            Ok(()) => Response {
                after: After::Restart,
                ..Response::new(200, Body::Json(json!({ "ok": true, "restarting": true })))
            },
            Err((status, message)) => Response::new(status, Body::Json(json!({ "error": message }))),
        };
        // the body may be left unread: the connection is not used again
        response.headers.push(("Connection", "close".to_owned()));
        response
    }
}
