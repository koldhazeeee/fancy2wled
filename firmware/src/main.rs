//! The first Rust firmware for the `AtomS3` Lite (stage 3 of `docs/rust-port/PLAN.md`). It joins Wi-Fi with the stored
//! settings, serves a status page and an upload back to the C++ firmware, and does not drive any lights.
//!
//! Safety net: the bootloader keeps a new image "pending" until it is confirmed here, after 45 s with Wi-Fi up and the
//! web server running. Anything that goes wrong before that restarts the board, which brings the old firmware back.

mod network;
mod settings;
mod update;
mod web;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::reset;
use esp_idf_svc::log::EspLogger;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::ota::{EspOta, SlotState};

pub(crate) type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const HOSTNAME: &str = "fancy2wled";

/// The C++ firmware refuses an upload without this text.
#[used]
static IMAGE_MARK: [u8; 23] = *b"FANCY2WLED-IMAGE-MARK-1";

const CONFIRM_AFTER: Duration = Duration::from_secs(45);
const GIVE_UP_AFTER: Duration = Duration::from_secs(120);

static CONFIRMED: AtomicBool = AtomicBool::new(false);

fn confirm() -> Res<()> {
    let mut ota = EspOta::new()?;
    if ota.get_running_slot()?.state == SlotState::Unverified {
        ota.mark_running_slot_valid()?;
        log::info!("new firmware confirmed");
    }
    CONFIRMED.store(true, Ordering::SeqCst);
    Ok(())
}

fn run() -> Res<()> {
    // a hang before confirmation ends in a restart too
    std::thread::spawn(|| {
        std::thread::sleep(GIVE_UP_AFTER);
        if !CONFIRMED.load(Ordering::SeqCst) {
            log::error!("not confirmed in time; restarting");
            reset::restart();
        }
    });
    let started = Instant::now();
    let peripherals = Peripherals::take()?;
    let events = EspSystemEventLoop::take()?;
    // never `take()`: it erases every setting if it thinks the partition is full or from a newer version
    let flash = EspDefaultNvsPartition::take_with(false)?;
    let settings = settings::load(flash)?;
    log::info!(
        "{} settings read, {} absent, wrong type: {:?}",
        settings.report.present,
        settings.report.absent.len(),
        settings.report.wrong_type
    );
    if settings.ssid.is_empty() {
        return Err("no Wi-Fi network is stored".into());
    }
    let mut wifi = network::join(peripherals.modem, &events, &settings.ssid, &settings.password)?;
    let id = network::device_id(&wifi)?;
    let _mdns = network::announce(&id)?;
    let shared = Arc::new(web::Shared {
        settings,
        id,
        started,
        link: Mutex::default(),
        lockout: Mutex::default(),
        updating: AtomicBool::new(false),
    });
    let _server = web::serve(&shared)?;
    let serving = Instant::now();
    log::info!("{HOSTNAME} {VERSION} is serving");
    loop {
        let connected = wifi.is_connected().unwrap_or(false);
        if let Ok(mut link) = shared.link.lock() {
            let address = wifi
                .wifi()
                .sta_netif()
                .get_ip_info()
                .map_or_else(|_| String::new(), |i| i.ip.to_string());
            *link = web::Link {
                address,
                rssi: wifi.wifi().get_rssi().unwrap_or(0),
            };
        }
        if !CONFIRMED.load(Ordering::SeqCst) && connected && serving.elapsed() >= CONFIRM_AFTER {
            confirm()?;
        }
        if !connected {
            let _ = wifi.connect().and_then(|()| wifi.wait_netif_up());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn main() {
    esp_idf_svc::sys::link_patches();
    EspLogger::initialize_default();
    log::info!("Fancy2WLED {VERSION} ({})", String::from_utf8_lossy(&IMAGE_MARK));
    if let Err(error) = run() {
        log::error!("{error}; restarting");
        std::thread::sleep(Duration::from_secs(5));
        reset::restart();
    }
}
