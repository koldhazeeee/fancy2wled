//! The relay's network on a PC: standard sockets, a small HTTP client, and Govee state kept in memory.

use std::collections::HashMap;
use std::io::Read as _;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fwb_app::net::{GoveeSessions, GoveeState, Listener, Network, Wire};
use fwb_app::relay::Now;

/// The relay loop's socket, and the relay's clock.
pub(crate) struct Udp {
    pub(crate) socket: UdpSocket,
    pub(crate) started: Instant,
}

impl Wire for Udp {
    fn send(&mut self, to: SocketAddrV4, data: &[u8]) -> bool {
        self.socket.send_to(data, to).is_ok()
    }

    fn micros(&self) -> u32 {
        Now::since_start(self.started.elapsed()).us
    }
}

pub(crate) struct HostNetwork {
    /// Everything is sent from, and listened to on, this address.
    address: Ipv4Addr,
    sender: UdpSocket,
    listening: Mutex<()>,
    started: Instant,
}

/// An open reply port; the next one waits until this one is closed.
struct Port<'a> {
    socket: UdpSocket,
    _turn: MutexGuard<'a, ()>,
}

impl Listener for Port<'_> {
    fn send(&mut self, to: SocketAddrV4, data: &[u8]) -> bool {
        self.socket.send_to(data, to).is_ok()
    }

    fn receive(&mut self, buffer: &mut [u8], within: Duration) -> Option<(usize, Ipv4Addr)> {
        let within = within.max(Duration::from_millis(1));
        self.socket.set_read_timeout(Some(within)).ok()?;
        match self.socket.recv_from(buffer) {
            Ok((length, SocketAddr::V4(from))) => Some((length, *from.ip())),
            _ => None,
        }
    }
}

impl HostNetwork {
    pub(crate) fn new(address: Ipv4Addr) -> std::io::Result<Self> {
        Ok(Self {
            address,
            sender: UdpSocket::bind((address, 0))?,
            listening: Mutex::new(()),
            started: Instant::now(),
        })
    }

    fn client(timeout: Duration) -> ureq::Agent {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_idle_connections(0)
            .timeout_global(Some(timeout))
            .build();
        config.into()
    }

    fn lookup(host: &str, port: u16) -> Option<SocketAddrV4> {
        (host, port).to_socket_addrs().ok()?.find_map(|a| match a {
            SocketAddr::V4(v4) => Some(v4),
            SocketAddr::V6(_) => None,
        })
    }
}

impl Network for HostNetwork {
    fn http_get(&self, host: &str, path: &str, timeout: Duration) -> Option<Vec<u8>> {
        let mut response = Self::client(timeout).get(format!("http://{host}{path}")).call().ok()?;
        if response.status().as_u16() != 200 {
            return None;
        }
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(65_536)
            .read_to_end(&mut body)
            .ok()?;
        Some(body)
    }

    fn http_post_json(&self, host: &str, path: &str, body: &str, timeout: Duration) -> bool {
        Self::client(timeout)
            .post(format!("http://{host}{path}"))
            .header("Content-Type", "application/json")
            .send(body.as_bytes())
            .is_ok_and(|response| response.status().as_u16() == 200)
    }

    fn resolve(&self, host: &str) -> Option<Ipv4Addr> {
        Self::lookup(host, 0).map(|a| *a.ip())
    }

    fn connect_time(&self, host: &str, port: u16, timeout: Duration) -> Option<f32> {
        let to = SocketAddr::V4(Self::lookup(host, port)?);
        let start = Instant::now();
        TcpStream::connect_timeout(&to, timeout).ok()?;
        Some(start.elapsed().as_secs_f32() * 1000.0)
    }

    fn send(&self, to: SocketAddrV4, data: &[u8]) -> bool {
        self.sender.send_to(data, to).is_ok()
    }

    fn listen(&self, port: u16) -> Option<Box<dyn Listener + '_>> {
        let turn = self.listening.lock().unwrap_or_else(PoisonError::into_inner);
        let socket = UdpSocket::bind((self.address, port)).ok()?;
        Some(Box::new(Port { socket, _turn: turn }))
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn discover_wleds(&self) -> Vec<(String, Ipv4Addr)> {
        Vec::new() // no mDNS here: the board does this
    }

    fn wifi_networks(&self) -> Vec<String> {
        Vec::new() // no Wi-Fi here either
    }
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<usize, (String, GoveeState)>>);

impl Sessions {
    fn records(&self) -> MutexGuard<'_, HashMap<usize, (String, GoveeState)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl GoveeSessions for Sessions {
    fn load(&self, target: usize) -> Option<(String, GoveeState)> {
        self.records().get(&target).cloned()
    }

    fn save(&self, target: usize, host: &str, state: GoveeState) {
        self.records().insert(target, (host.to_owned(), state));
    }

    fn clear(&self, target: usize) {
        self.records().remove(&target);
    }
}
