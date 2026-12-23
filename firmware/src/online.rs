//! The project's releases, fetched over HTTPS with the certificates ESP-IDF carries, and the thread that checks for and
//! installs them.

use std::io::{self, Read};
use std::sync::Arc;
use std::time::Duration;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::http::Method;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};
use esp_idf_svc::sys::{ESP_ERR_HTTP_EAGAIN, EspError, esp_crt_bundle_attach};
use fwb_app::online::{Around, Internet};

use crate::{Board, Res, VERSION, lock, relay};

const TIMEOUT: Duration = Duration::from_secs(15);
/// GitHub answers with long headers, and sends a download on to a long address.
const BUFFER: usize = 4096;
/// The secure connection needs most of it.
const STACK: usize = 12_288;

struct Download(EspHttpConnection);

impl Read for Download {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer).map_err(|error| {
            if error.code() == ESP_ERR_HTTP_EAGAIN {
                io::ErrorKind::TimedOut.into()
            } else {
                io::Error::other(error)
            }
        })
    }
}

struct Releases;

impl Internet for Releases {
    fn open(&self, url: &str) -> Result<Box<dyn Read + '_>, String> {
        if !url.starts_with("https://") {
            return Err("Releases are only fetched over a secure connection.".to_owned());
        }
        let failed = |error: EspError| format!("Could not reach GitHub: {error}");
        let mut client = EspHttpConnection::new(&Configuration {
            timeout: Some(TIMEOUT),
            buffer_size: Some(BUFFER),
            buffer_size_tx: Some(BUFFER),
            crt_bundle_attach: Some(esp_crt_bundle_attach),
            ..Configuration::default()
        })
        .map_err(failed)?;
        client
            .initiate_request(Method::Get, url, &[("User-Agent", "fancy2wled")])
            .map_err(failed)?;
        client.initiate_response().map_err(failed)?;
        match client.status() {
            200 => Ok(Box::new(Download(client))),
            404 => Err("There is no signed release to update to.".to_owned()),
            status => Err(format!("GitHub answered {status}.")),
        }
    }
}

/// Starts the thread that does what the setup page, or the regular check, asks for. It shares the first core with the
/// network; the relay has the other to itself.
pub(crate) fn start(board: &Arc<Board>) -> Res<()> {
    let board = Arc::clone(board);
    relay::spawn(c"updates", STACK, 3, Some(Core::Core0), move || {
        loop {
            let auto = lock(&board.app).live().update_auto;
            let around = Around {
                internet: &Releases,
                firmware: &board.firmware,
                relay: &board.relay,
                version: VERSION,
                auto,
                now_ms: board.millis(),
            };
            if board.online.work(&around) {
                board.request_restart();
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    })
}
