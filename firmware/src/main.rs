//! `Fancy2WLED` for the `AtomS3` Lite: the shared relay, settings, web API and Home Assistant (`crates/`) on ESP-IDF.
//!
//! Safety net: the bootloader keeps a new image "pending" until it is confirmed here, after 45 s on the network (or in
//! the setup access point of a board with no network stored) with the web server running. A new image that does not get
//! there restarts, which brings the old firmware back.

mod flash;
mod led;
mod mqtt;
mod net;
mod online;
mod ota;
mod relay;
mod stats;
mod web;
mod wifi;

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::reset::{self, ResetReason};
use esp_idf_svc::log::EspLogger;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use fwb_app::api::Device;
use fwb_app::boot::{self, Link as Network, Pressed};
use fwb_app::online::Online;
use fwb_app::relay::{Now, Relay};
use fwb_app::state::App;
use fwb_app::update::Firmware as _;

use crate::flash::{FlashSessions, FlashStore};
use crate::led::{Button, Led, Press};
use crate::net::{BoardNetwork, Udp};
use crate::ota::BoardFirmware;
use crate::wifi::{Link, Radio};

pub(crate) type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const HOSTNAME: &str = "fancy2wled";

/// The C++ firmware refuses an upload without this text.
#[used]
static IMAGE_MARK: [u8; 23] = *b"FANCY2WLED-IMAGE-MARK-1";

const GIVE_UP_AFTER: Duration = Duration::from_secs(120);
/// How often the link is looked at.
const LINK_CHECK: Duration = Duration::from_millis(250);
/// How long one try at rejoining gets before the next.
const REJOIN_AFTER: Duration = Duration::from_secs(5);
/// How long an answer gets before the restart it asked for.
const RESTART_AFTER: Duration = Duration::from_millis(1200);

static CONFIRMED: AtomicBool = AtomicBool::new(false);

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The lock if nobody holds it. The main loop takes the settings this way: a web request can hold them for seconds (an
/// upload, a search), and the button and the light must not wait that long.
pub(crate) fn try_lock<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(guard)) => Some(guard.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// What came of a tap of the button.
enum Toggle {
    /// The settings are in use: try again shortly.
    Busy,
    /// The change was refused.
    Refused,
    /// The sync is now on or off.
    Done(bool),
}

/// Everything the threads share.
pub(crate) struct Board {
    pub(crate) app: Mutex<App<FlashStore>>,
    pub(crate) relay: Mutex<Relay>,
    pub(crate) jobs_ready: Condvar,
    pub(crate) network: BoardNetwork,
    pub(crate) sessions: FlashSessions,
    pub(crate) firmware: BoardFirmware,
    pub(crate) online: Online,
    pub(crate) started: Instant,
    id: String,
    /// The setup access point is up instead of a network.
    access_point: bool,
    link: Mutex<Link>,
    /// The MQTT connection: up, or why not.
    pub(crate) broker: Mutex<(bool, String)>,
    /// The relay loop's busy share (percent) and longest pass (ms).
    pub(crate) busy: Mutex<(f32, f32)>,
    pub(crate) relay_task: AtomicUsize,
    restart_at: Mutex<Option<Instant>>,
}

fn reset_code() -> u8 {
    match ResetReason::get() {
        ResetReason::PowerOn => 1,
        ResetReason::ExternalPin => 2,
        ResetReason::Software => 3,
        ResetReason::Panic => 4,
        ResetReason::InterruptWatchdog => 5,
        ResetReason::TaskWatchdog => 6,
        ResetReason::Watchdog => 7,
        ResetReason::DeepSleep => 8,
        ResetReason::Brownout => 9,
        ResetReason::Sdio => 10,
        ResetReason::USBPeripheral => 11,
        _ => 0,
    }
}

impl Board {
    pub(crate) fn now(&self) -> Now {
        Now::since_start(self.started.elapsed())
    }

    pub(crate) fn millis(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The board's facts for the web API and Home Assistant.
    pub(crate) fn device(&self) -> Device {
        let link = lock(&self.link).clone();
        let (mqtt_connected, mqtt_error) = lock(&self.broker).clone();
        let address = if self.access_point {
            wifi::AP_IP
        } else {
            link.address.unwrap_or(Ipv4Addr::UNSPECIFIED)
        };
        Device {
            version: VERSION.to_owned(),
            id: self.id.clone(),
            access_point: self.access_point,
            ssid: link.ssid,
            ip: address,
            rssi: link.rssi,
            channel: link.channel,
            heap: stats::heap(),
            stack_free: stats::stack_free(self.relay_task.load(Ordering::SeqCst)),
            reset_code: reset_code(),
            uptime_s: self.started.elapsed().as_secs(),
            mqtt_connected,
            mqtt_error,
        }
    }

    /// Restarts shortly, after the lights are handed back.
    pub(crate) fn request_restart(&self) {
        lock(&self.restart_at).get_or_insert_with(|| Instant::now() + RESTART_AFTER);
    }

    fn restart_due(&self) -> bool {
        lock(&self.restart_at).is_some_and(|at| Instant::now() >= at)
    }

    /// The button's tap: the sync on or off, saved.
    fn toggle_sync(&self) -> Toggle {
        let Some(mut app) = try_lock(&self.app) else {
            return Toggle::Busy;
        };
        match boot::press(&mut app, boot::Button::Tap, self.millis()) {
            Ok(Pressed::Sync(on)) => {
                let config = app.relay_config(); // before the relay is locked: it takes a while
                lock(&self.relay).configure(config);
                Toggle::Done(on)
            }
            Ok(Pressed::Erased) => Toggle::Refused,
            Err(error) => {
                log::warn!("button: {error}");
                Toggle::Refused
            }
        }
    }

    fn colour(&self, state: &str, blink: bool) -> [u8; 3] {
        let on = |colour: [u8; 3]| if blink { colour } else { [0; 3] };
        if self.access_point {
            return on([20, 0, 24]);
        }
        if !lock(&self.link).connected {
            return [0, 0, if blink { 20 } else { 2 }];
        }
        match state {
            "updating firmware" => on([30, 0, 30]),
            "relaying" => [0, 14, 0],
            "needs setup" => [18, 12, 0],
            "paused" => [10, 0, 14],
            "TV off" => [0, 5, 5],
            "Sync Box frames not understood" => on([30, 0, 0]),
            "calibrating" | "showing test pattern" | "showing markers" => [14, 14, 14],
            _ => [0, 0, 14],
        }
    }
}

/// The status light and the button, run from the main loop.
struct Front {
    led: Led,
    button: Button,
    state: &'static str,
    state_read: Instant,
    drawn: Instant,
    flash: Option<([u8; 3], Instant)>,
    /// A tap not yet acted on.
    tapped: bool,
}

impl Front {
    /// The button: a tap or a long hold, with the warning blink.
    fn press(&mut self, blink: bool) -> Press {
        let press = self.button.poll();
        if press == Press::Warning {
            self.led.show([if blink { 40 } else { 0 }, 0, 0]);
        }
        press
    }

    fn draw(&mut self, board: &Board) {
        let blink = (board.millis() / 500) % 2 == 1;
        if let Some((colour, until)) = self.flash {
            if Instant::now() < until {
                self.led.show(colour);
                return;
            }
            self.flash = None;
        }
        if self.drawn.elapsed() < Duration::from_millis(120) {
            return;
        }
        self.drawn = Instant::now();
        if self.state_read.elapsed() >= Duration::from_millis(400) {
            self.state = lock(&board.relay).state(board.now().ms);
            self.state_read = Instant::now();
        }
        let colour = board.colour(self.state, blink);
        self.led.show(colour);
    }

    /// Shows what a tap did, briefly.
    fn tapped_to(&mut self, on: bool) {
        let colour = if on { [0, 40, 0] } else { [30, 0, 40] };
        self.flash = Some((colour, Instant::now() + Duration::from_millis(350)));
    }

    /// Erases every setting and restarts; the light goes red first.
    fn erase(&mut self, app: &mut App<FlashStore>, now_ms: u64) -> ! {
        self.led.show([40, 0, 0]);
        if let Err(error) = boot::press(app, boot::Button::Hold, now_ms) {
            log::warn!("button: {error}");
        }
        std::thread::sleep(Duration::from_millis(200));
        reset::restart();
    }

    /// The button and the light while the stored network is being joined: a tap and a long hold work as ever.
    fn while_joining(&mut self, app: &mut App<FlashStore>, elapsed_ms: u64) {
        let blink = (elapsed_ms / 500) % 2 == 1;
        match self.press(blink) {
            Press::Tap => match boot::press(app, boot::Button::Tap, elapsed_ms) {
                Ok(Pressed::Sync(on)) => self.tapped_to(on),
                Ok(Pressed::Erased) => {}
                Err(error) => log::warn!("button: {error}"),
            },
            Press::Reset => self.erase(app, elapsed_ms),
            Press::None => match self.flash {
                Some((colour, until)) if Instant::now() < until => self.led.show(colour),
                _ => self.led.show([0, 0, if blink { 20 } else { 2 }]),
            },
            Press::Warning => {}
        }
    }

    fn step(&mut self, board: &Board, wire: &mut Udp) {
        let blink = (board.millis() / 150) % 2 == 1;
        match self.press(blink) {
            Press::Warning => return,
            Press::Reset => {
                self.led.show([40, 0, 0]);
                if !board.access_point {
                    board.stop_all(wire); // hand the lights back before everything is erased
                }
                self.erase(&mut lock(&board.app), board.millis());
            }
            Press::Tap => self.tapped = true,
            Press::None => {}
        }
        if self.tapped {
            match board.toggle_sync() {
                Toggle::Busy => {}
                Toggle::Refused => self.tapped = false,
                Toggle::Done(on) => {
                    self.tapped = false;
                    self.tapped_to(on);
                }
            }
        }
        self.draw(board);
    }
}

/// The main loop: button, light, Home Assistant, Wi-Fi, confirmation and restarts.
fn supervise(board: &Board, radio: &Radio, front: &mut Front, mut wire: Udp) -> Res<()> {
    let (mut checked, mut lost, mut tried) = (Instant::now(), None::<Instant>, Instant::now());
    let serving = Instant::now();
    let saved = lock(&board.app).saved().ssid.clone();
    let mut assistant = (!board.access_point).then(relay::Assistant::new);
    loop {
        front.step(board, &mut wire);
        if let Some(assistant) = &mut assistant {
            assistant.step(board);
        }
        if checked.elapsed() >= LINK_CHECK {
            checked = Instant::now();
            if let Some(link) = radio.link_if_free() {
                if board.access_point {
                    if !link.connected && !saved.is_empty() && tried.elapsed() >= Duration::from_secs(30) {
                        tried = Instant::now();
                        radio.reconnect();
                    }
                } else if link.connected {
                    lost = None;
                } else if lost.is_none_or(|tried| tried.elapsed() >= REJOIN_AFTER) {
                    lost = Some(Instant::now()); // at once, then again every so often
                    radio.reconnect();
                }
                if !board.access_point {
                    lock(&board.relay).set_offline(!link.connected);
                }
                *lock(&board.link) = link;
            }
        }
        let connected = lock(&board.link).connected;
        let network = if board.access_point {
            Network::Setup {
                stored: !saved.is_empty(),
                connected,
            }
        } else {
            Network::Station { connected }
        };
        let decision = boot::decide(network, CONFIRMED.load(Ordering::SeqCst), serving.elapsed());
        if decision.confirm {
            board.firmware.confirm()?;
            CONFIRMED.store(true, Ordering::SeqCst);
        }
        if decision.rejoin {
            // the stored network is there after all (the router was still starting): start again, joined
            board.request_restart();
        }
        if board.restart_due() {
            if !board.access_point {
                board.stop_all(&mut wire);
            }
            reset::restart();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn run() -> Res<()> {
    let firmware = BoardFirmware::default();
    if firmware.slot().state == "pending" {
        // a new image that hangs or cannot get on the network restarts, which brings the old firmware back
        std::thread::Builder::new().stack_size(4096).spawn(|| {
            std::thread::sleep(GIVE_UP_AFTER);
            if !CONFIRMED.load(Ordering::SeqCst) {
                log::error!("not confirmed in time; restarting");
                reset::restart();
            }
        })?;
    } else {
        CONFIRMED.store(true, Ordering::SeqCst);
    }
    let started = Instant::now();
    let peripherals = Peripherals::take()?;
    let events = EspSystemEventLoop::take()?;
    // never `take()`: it erases every setting if it thinks the partition is full or from a newer version
    let partition = EspDefaultNvsPartition::take_with(false)?;
    let mut app = App::new(FlashStore::open(partition.clone())?);
    let sessions = FlashSessions::open(partition)?;
    let mut front = Front {
        led: Led::new(peripherals.pins.gpio35)?,
        button: Button::new(peripherals.pins.gpio41)?,
        state: "starting",
        state_read: Instant::now(),
        drawn: Instant::now(),
        flash: None,
        tapped: false,
    };
    let radio = Arc::new(Radio::new(peripherals.modem, &events)?);
    let id = radio.device_id()?;
    let (ssid, password) = (app.saved().ssid.clone(), app.saved().wifi_password.clone());
    let joined = !ssid.is_empty()
        && radio.join(&ssid, &password, &mut || {
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            front.while_joining(&mut app, elapsed_ms);
        })?;
    if !joined {
        log::warn!("opening the setup access point {}", wifi::AP_SSID);
        radio.open_access_point(&ssid, &password)?;
        wifi::captive_portal()?;
    }
    let mdns = if joined { Some(net::announce(&id)?) } else { None };
    let relay = Relay::new(app.relay_config());
    let board = Arc::new(Board {
        app: Mutex::new(app),
        relay: Mutex::new(relay),
        jobs_ready: Condvar::new(),
        network: BoardNetwork::new(Arc::clone(&radio), mdns, started)?,
        sessions,
        firmware,
        online: Online::built_in(),
        started,
        id,
        access_point: !joined,
        link: Mutex::new(radio.link()),
        broker: Mutex::default(),
        busy: Mutex::default(),
        relay_task: AtomicUsize::new(0),
        restart_at: Mutex::new(None),
    });
    if joined {
        relay::start(&board)?;
        online::start(&board)?;
    }
    let _server = web::serve(&board)?;
    log::info!("{HOSTNAME} {VERSION} is serving");
    supervise(&board, &radio, &mut front, Udp::new(started)?)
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
