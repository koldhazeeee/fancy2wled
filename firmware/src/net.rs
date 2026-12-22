//! What the relay needs from the platform, on ESP-IDF: sockets, its HTTP client, names (mDNS and DNS) and the Wi-Fi
//! scan.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use esp_idf_svc::http::Method;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};
use esp_idf_svc::mdns::{EspMdns, Interface, Protocol, QueryResult};
use fwb_app::net::{Listener, Network, Wire, url_host};
use fwb_app::relay::Now;

use crate::wifi::Radio;
use crate::{HOSTNAME, Res, VERSION};

/// The most read of an HTTP answer: a WLED's largest, with every segment in use, is about half of this.
const MAX_REPLY: usize = 24 * 1024;

/// The relay loop's socket, which never waits, and the relay's clock.
pub(crate) struct Udp {
    socket: UdpSocket,
    started: Instant,
}

impl Udp {
    pub(crate) fn new(started: Instant) -> std::io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, started })
    }
}

impl Wire for Udp {
    fn send(&mut self, to: SocketAddrV4, data: &[u8]) -> bool {
        self.socket.send_to(data, to).is_ok()
    }

    fn micros(&self) -> u32 {
        Now::since_start(self.started.elapsed()).us
    }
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
        self.socket
            .set_read_timeout(Some(within.max(Duration::from_millis(1))))
            .ok()?;
        match self.socket.recv_from(buffer) {
            Ok((length, SocketAddr::V4(from))) => Some((length, *from.ip())),
            _ => None,
        }
    }
}

/// `fancy2wled.local` and the services Home Assistant looks for.
pub(crate) fn announce(id: &str) -> Res<EspMdns> {
    let mut mdns = EspMdns::take()?;
    mdns.set_hostname(HOSTNAME)?;
    mdns.add_service(None, "_http", "_tcp", 80, &[])?;
    mdns.add_service(None, "_fancy2wled", "_tcp", 80, &[("id", id), ("ver", VERSION)])?;
    Ok(mdns)
}

pub(crate) struct BoardNetwork {
    sender: UdpSocket,
    listening: Mutex<()>,
    started: Instant,
    /// Only on a joined network.
    mdns: Option<Mutex<EspMdns>>,
    radio: Arc<Radio>,
}

fn request(method: Method, url: &str, body: Option<&str>, timeout: Duration) -> Option<(u16, Vec<u8>)> {
    let mut client = EspHttpConnection::new(&Configuration {
        timeout: Some(timeout),
        ..Configuration::default()
    })
    .ok()?;
    let length = body.map(|b| b.len().to_string());
    let headers: Vec<(&str, &str)> = length
        .iter()
        .flat_map(|length| {
            [
                ("Content-Type", "application/json"),
                ("Content-Length", length.as_str()),
            ]
        })
        .collect();
    client.initiate_request(method, url, &headers).ok()?;
    let mut rest = body.map_or_default(str::as_bytes);
    while !rest.is_empty() {
        let written = client.write(rest).ok().filter(|&n| n > 0)?;
        rest = rest.get(written..)?;
    }
    client.initiate_response().ok()?;
    let status = client.status();
    let mut reply = Vec::new();
    let mut buffer = [0; 512];
    while reply.len() < MAX_REPLY {
        match client.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => reply.extend_from_slice(buffer.get(..n)?),
            Err(_) => return None,
        }
    }
    Some((status, reply))
}

impl BoardNetwork {
    pub(crate) fn new(radio: Arc<Radio>, mdns: Option<EspMdns>, started: Instant) -> std::io::Result<Self> {
        Ok(Self {
            sender: UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?,
            listening: Mutex::new(()),
            started,
            mdns: mdns.map(Mutex::new),
            radio,
        })
    }

    fn mdns(&self) -> Option<MutexGuard<'_, EspMdns>> {
        let mdns = self.mdns.as_ref()?;
        Some(mdns.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Network for BoardNetwork {
    fn http_get(&self, host: &str, path: &str, timeout: Duration) -> Option<Vec<u8>> {
        let host = url_host(host, |name| self.resolve(name))?;
        let (status, body) = request(Method::Get, &format!("http://{host}{path}"), None, timeout)?;
        (status == 200).then_some(body)
    }

    fn http_post_json(&self, host: &str, path: &str, body: &str, timeout: Duration) -> bool {
        let Some(host) = url_host(host, |name| self.resolve(name)) else {
            return false;
        };
        request(Method::Post, &format!("http://{host}{path}"), Some(body), timeout)
            .is_some_and(|(status, _)| status == 200)
    }

    fn resolve(&self, host: &str) -> Option<Ipv4Addr> {
        if let Some(name) = host.strip_suffix(".local") {
            return self.mdns()?.query_a(name, Duration::from_millis(1500)).ok();
        }
        (host, 0).to_socket_addrs().ok()?.find_map(|a| match a {
            SocketAddr::V4(v4) => Some(*v4.ip()),
            SocketAddr::V6(_) => None,
        })
    }

    fn connect_time(&self, host: &str, port: u16, timeout: Duration) -> Option<f32> {
        let ip = host.parse().ok().or_else(|| self.resolve(host))?;
        let start = Instant::now();
        TcpStream::connect_timeout(&SocketAddr::V4(SocketAddrV4::new(ip, port)), timeout).ok()?;
        Some(start.elapsed().as_secs_f32() * 1000.0)
    }

    fn send(&self, to: SocketAddrV4, data: &[u8]) -> bool {
        self.sender.send_to(data, to).is_ok()
    }

    fn listen(&self, port: u16) -> Option<Box<dyn Listener + '_>> {
        let turn = self.listening.lock().unwrap_or_else(PoisonError::into_inner);
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).ok()?;
        Some(Box::new(Port { socket, _turn: turn }))
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn discover_wleds(&self) -> Vec<(String, Ipv4Addr)> {
        let Some(mdns) = self.mdns() else {
            return Vec::new();
        };
        let empty = QueryResult {
            instance_name: None,
            hostname: None,
            port: 0,
            txt: Vec::new(),
            addr: Vec::new(),
            interface: Interface::STA,
            ip_protocol: Protocol::V4,
        };
        let mut results = vec![empty; 12];
        let found = mdns
            .query_ptr("_wled", "_tcp", Duration::from_secs(2), 12, &mut results)
            .unwrap_or(0);
        results
            .into_iter()
            .take(found)
            .filter_map(|r| {
                let ip = r.addr.iter().find_map(|a| match a {
                    std::net::IpAddr::V4(v4) => Some(*v4),
                    std::net::IpAddr::V6(_) => None,
                })?;
                Some((r.hostname.unwrap_or_default(), ip))
            })
            .collect()
    }

    fn wifi_networks(&self) -> Vec<String> {
        self.radio.scan()
    }
}
