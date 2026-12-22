//! The relay's threads: one receiving the box, one stepping the relay, one running its jobs.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fwb_app::net::GoveeSessions as _;
use fwb_app::relay::{Now, Relay};
use fwb_core::frame::BOX_PORT;

use crate::net::{HostNetwork, Sessions, Udp};

pub(crate) struct Running {
    pub(crate) relay: Mutex<Relay>,
    jobs_ready: Condvar,
    pub(crate) network: HostNetwork,
    sessions: Sessions,
    pub(crate) started: Instant,
    /// The relay loop's share of busy time and longest pass over the last five seconds.
    busy: Mutex<(f32, f32)>,
}

type Datagram = (Vec<u8>, Ipv4Addr);

impl Running {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Relay> {
        self.relay.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn now(&self) -> Now {
        Now::since_start(self.started.elapsed())
    }

    /// The relay loop's busy share (percent) and longest pass (ms), for the statistics.
    pub(crate) fn busy(&self) -> (f32, f32) {
        *self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends from this computer with the relay's clock.
    pub(crate) fn wire(&self, address: Ipv4Addr) -> std::io::Result<Udp> {
        Ok(Udp {
            socket: UdpSocket::bind((address, 0))?,
            started: self.started,
        })
    }

    pub(crate) fn millis(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Hands every light back, as before a restart of the board.
    pub(crate) fn stop_all(&self, wire: &mut Udp) {
        let now = self.now();
        self.lock().stop_all(now.ms, wire);
        self.jobs_ready.notify_one();
        let end = Instant::now() + Duration::from_secs(4);
        while Instant::now() < end && self.lock().jobs_open() > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A light that was being streamed to before the restart is handed back first.
    pub(crate) fn hand_back(&self) {
        let records = (0..4)
            .filter_map(|i| self.sessions.load(i).map(|(host, state)| (i, host, state)))
            .collect();
        for stale in self.lock().hand_back_after_restart(records) {
            self.sessions.clear(stale);
        }
    }

    fn relay_loop(&self, datagrams: &Receiver<Datagram>, mut wire: Udp) {
        let mut waiting: Option<Datagram> = None;
        let (mut window, mut worked, mut longest) = (Instant::now(), Duration::ZERO, Duration::ZERO);
        loop {
            let started = Instant::now();
            let hint = {
                let mut relay = self.lock();
                for (data, from) in waiting.take().into_iter().chain(datagrams.try_iter()) {
                    relay.datagram(&data, from, self.now());
                }
                relay.step(self.now(), &mut wire);
                if relay.jobs_open() > 0 {
                    self.jobs_ready.notify_one();
                }
                relay.wait_hint_ms()
            };
            let pass = started.elapsed();
            worked += pass;
            longest = longest.max(pass);
            if window.elapsed() >= Duration::from_secs(5) {
                let share = worked.as_secs_f32() / window.elapsed().as_secs_f32() * 100.0;
                *self.busy.lock().unwrap_or_else(PoisonError::into_inner) = (share, longest.as_secs_f32() * 1000.0);
                (window, worked, longest) = (Instant::now(), Duration::ZERO, Duration::ZERO);
            }
            // until a datagram arrives or the relay wants to act; a short sleep keeps this exact on Windows
            let due = Instant::now() + Duration::from_millis(u64::from(hint.max(1)));
            while waiting.is_none() && Instant::now() < due {
                std::thread::sleep(Duration::from_millis(1));
                waiting = datagrams.try_recv().ok();
            }
        }
    }

    fn job_loop(&self) {
        loop {
            let job = {
                let mut relay = self.lock();
                loop {
                    if let Some(job) = relay.take_job(self.now().ms) {
                        break job;
                    }
                    let waited = self.jobs_ready.wait_timeout(relay, Duration::from_millis(20));
                    relay = waited.unwrap_or_else(PoisonError::into_inner).0;
                }
            };
            let done = job.run(&self.network, &self.sessions);
            self.lock().finish_job(done, self.now().ms);
        }
    }
}

/// Opens the sockets and starts the threads.
pub(crate) fn start(address: Ipv4Addr, relay: Relay) -> std::io::Result<Arc<Running>> {
    let box_socket = UdpSocket::bind((address, BOX_PORT))?;
    let running = Arc::new(Running {
        relay: Mutex::new(relay),
        jobs_ready: Condvar::new(),
        network: HostNetwork::new(address)?,
        sessions: Sessions::default(),
        started: Instant::now(),
        busy: Mutex::default(),
    });
    let wire = running.wire(address)?;
    let (sender, datagrams) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = [0_u8; 2048];
        loop {
            if let Ok((length, SocketAddr::V4(from))) = box_socket.recv_from(&mut buffer)
                && let Some(data) = buffer.get(..length)
                && sender.send((data.to_vec(), *from.ip())).is_err()
            {
                return;
            }
        }
    });
    running.hand_back();
    let looped = Arc::clone(&running);
    std::thread::spawn(move || looped.relay_loop(&datagrams, wire));
    let worker = Arc::clone(&running);
    std::thread::spawn(move || worker.job_loop());
    Ok(running)
}
