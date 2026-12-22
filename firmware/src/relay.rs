//! What runs on a joined network: the relay loop alone on the second core, its jobs, and Home Assistant.

use std::ffi::CStr;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::task::thread::ThreadSpawnConfiguration;
use fwb_app::api::{After, Device};
use fwb_app::ha::{Around, BoardStats, HomeAssistant};
use fwb_app::net::GoveeSessions as _;
use fwb_core::frame::BOX_PORT;

use crate::net::Udp;
use crate::{Board, Res, lock, mqtt, stats, try_lock};

/// Datagrams taken per pass at most.
const BATCH: usize = 16;

/// Starts a thread with its own priority, stack and (optionally) core.
pub(crate) fn spawn(
    name: &'static CStr,
    stack: usize,
    priority: u8,
    core: Option<Core>,
    run: impl FnOnce() + Send + 'static,
) -> Res<()> {
    ThreadSpawnConfiguration {
        name: Some(name),
        stack_size: stack,
        priority,
        pin_to_core: core,
        ..ThreadSpawnConfiguration::default()
    }
    .set()?;
    let spawned = std::thread::Builder::new().stack_size(stack).spawn(run);
    ThreadSpawnConfiguration::default().set()?;
    spawned?;
    Ok(())
}

impl Board {
    /// Hands every light back, as before a restart.
    pub(crate) fn stop_all(&self, wire: &mut Udp) {
        let now = self.now();
        lock(&self.relay).stop_all(now.ms, wire);
        self.jobs_ready.notify_one();
        let end = Instant::now() + Duration::from_secs(4);
        while Instant::now() < end && lock(&self.relay).jobs_open() > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A light that was being streamed to before the restart is handed back first.
    fn hand_back(&self) {
        let records = (0..fwb_app::settings::MAX_TARGETS)
            .filter_map(|i| self.sessions.load(i).map(|(host, state)| (i, host, state)))
            .collect();
        for stale in lock(&self.relay).hand_back_after_restart(records) {
            self.sessions.clear(stale);
        }
    }

    fn receive(&self, socket: &UdpSocket, buffer: &mut [u8]) -> bool {
        let Ok((length, SocketAddr::V4(from))) = socket.recv_from(buffer) else {
            return false;
        };
        if let Some(data) = buffer.get(..length) {
            lock(&self.relay).datagram(data, *from.ip(), self.now());
        }
        true
    }

    fn relay_loop(&self, socket: &UdpSocket, mut wire: Udp) {
        self.relay_task.store(stats::current_task(), Ordering::SeqCst);
        let mut buffer = [0; 512];
        let (mut window, mut worked, mut longest) = (Instant::now(), Duration::ZERO, Duration::ZERO);
        let mut wait = 1;
        loop {
            // until a datagram arrives or the relay wants to act
            let timeout = Duration::from_millis(u64::from(wait));
            if let Err(error) = socket.set_read_timeout(Some(timeout)) {
                log::warn!("box socket: {error}");
                std::thread::sleep(timeout);
            }
            let arrived = self.receive(socket, &mut buffer);
            let started = Instant::now();
            if arrived && socket.set_nonblocking(true).is_ok() {
                for _ in 1..BATCH {
                    if !self.receive(socket, &mut buffer) {
                        break;
                    }
                }
                if let Err(error) = socket.set_nonblocking(false) {
                    log::warn!("box socket: {error}");
                }
            }
            {
                let mut relay = lock(&self.relay);
                relay.step(self.now(), &mut wire);
                if relay.jobs_open() > 0 {
                    self.jobs_ready.notify_one();
                }
                wait = relay.wait_hint_ms().max(1);
            }
            let pass = started.elapsed();
            worked += pass;
            longest = longest.max(pass);
            if window.elapsed() >= Duration::from_secs(5) {
                let share = worked.as_secs_f32() / window.elapsed().as_secs_f32() * 100.0;
                *lock(&self.busy) = (share, longest.as_secs_f32() * 1000.0);
                (window, worked, longest) = (Instant::now(), Duration::ZERO, Duration::ZERO);
            }
        }
    }

    fn job_loop(&self) {
        loop {
            let job = {
                let mut relay = lock(&self.relay);
                loop {
                    if let Some(job) = relay.take_job(self.now().ms) {
                        break job;
                    }
                    let waited = self.jobs_ready.wait_timeout(relay, Duration::from_millis(50));
                    relay = waited.unwrap_or_else(PoisonError::into_inner).0;
                }
            };
            let done = job.run(&self.network, &self.sessions);
            lock(&self.relay).finish_job(done, self.now().ms);
        }
    }
}

/// Home Assistant, stepped by the main loop: a task of its own would need another stack.
pub(crate) struct Assistant {
    connection: HomeAssistant,
    load: stats::Load,
    stepped: Instant,
    facts: Option<Facts>,
}

/// The board's facts and measurements, as last gathered.
struct Facts {
    read: Instant,
    device: Device,
    stats: BoardStats,
}

/// Gathering them copies strings, searches the task list and walks the whole heap with interrupts off, which a send
/// can end up waiting for: once a second is plenty for what Home Assistant is told.
const FACTS_AGE: Duration = Duration::from_secs(1);

impl Assistant {
    pub(crate) fn new() -> Self {
        Self {
            connection: HomeAssistant::new(),
            load: stats::Load::default(),
            stepped: Instant::now(),
            facts: None,
        }
    }

    /// Call often; works every 20 ms.
    pub(crate) fn step(&mut self, board: &Board) {
        if self.stepped.elapsed() < Duration::from_millis(20) {
            return;
        }
        self.stepped = Instant::now();
        if self.facts.as_ref().is_some_and(|f| f.read.elapsed() >= FACTS_AGE) {
            self.facts = None;
        }
        let load = &mut self.load;
        let facts = self.facts.get_or_insert_with(|| {
            let (loop_busy, loop_max_ms) = *lock(&board.busy);
            Facts {
                read: Instant::now(),
                device: board.device(),
                stats: BoardStats {
                    cpu: load.sample(),
                    loop_busy,
                    loop_max_ms,
                    stack_mqtt: stats::mqtt_stack_free(),
                },
            }
        });
        let after = {
            // in use by a web request: next time, so the button and the light are not held up
            let Some(mut app) = try_lock(&board.app) else {
                return;
            };
            let mut around = Around {
                app: &mut app,
                relay: &board.relay,
                device: &facts.device,
                stats: facts.stats,
                now_ms: board.millis(),
            };
            self.connection.step(&mut around, &mqtt::BoardMqtt(&board.network))
        };
        *lock(&board.broker) = (self.connection.connected(), self.connection.error().to_owned());
        if after == After::Restart {
            self.connection.stop(); // "offline" before the board goes
            board.request_restart();
        }
    }
}

/// Opens the box port and starts the threads.
pub(crate) fn start(board: &Arc<Board>) -> Res<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, BOX_PORT))?;
    let wire = Udp::new(board.started)?;
    board.hand_back();
    // above the web server and MQTT, so the lights come first; alone on the second core
    let looped = Arc::clone(board);
    spawn(c"relay", 9_216, 6, Some(Core::Core1), move || {
        looped.relay_loop(&socket, wire);
    })?;
    let worker = Arc::clone(board);
    spawn(c"jobs", 7_168, 2, None, move || worker.job_loop())?;
    Ok(())
}
