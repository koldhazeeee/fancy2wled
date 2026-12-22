//! The relay on a PC, for the end-to-end test without a board:
//!
//! ```text
//! cargo run -p fwb-host -- [--port 8080] [--store settings.json] [--address 127.0.0.1]
//! cargo run -p fwb-e2e -- 127.0.0.1:8080
//! ```
//!
//! Everything (web, box port, lights) is on `--address`, by default this computer only. A restart request hands the
//! lights back and starts the relay afresh with the saved settings.

mod net;
mod relay;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fwb_app::api::{self, After, Device, Method, Request, Server};
use fwb_app::relay::Relay;
use fwb_app::state::App;
use fwb_app::store::MemoryStore;
use serde_json::Value;

use crate::net::Udp;
use crate::relay::Running;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct Host {
    app: Mutex<App<MemoryStore>>,
    running: Arc<Running>,
    address: Ipv4Addr,
    /// When it last started, and whether that was a restart it was asked for.
    started: Mutex<(Instant, bool)>,
    store_file: Option<PathBuf>,
}

impl Host {
    /// The board's facts, as far as a PC has them.
    fn device(&self) -> Device {
        let (since, restarted) = *self.started.lock().unwrap_or_else(PoisonError::into_inner);
        Device {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            id: "000000000000".to_owned(),
            access_point: false,
            ssid: String::new(),
            ip: self.address,
            rssi: 0,
            channel: 0,
            heap: [0; 3],
            stack_free: 0,
            // ESP-IDF's codes: 3 software restart, 1 power on
            reset_code: if restarted { 3 } else { 1 },
            uptime_s: since.elapsed().as_secs(),
        }
    }
}

fn load(path: Option<&Path>) -> Res<MemoryStore> {
    let Some(path) = path.filter(|p| p.exists()) else {
        return Ok(MemoryStore::default());
    };
    let json: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    Ok(MemoryStore::from_json(&json))
}

/// The request line and the headers that matter, then the body.
struct Received {
    method: Method,
    path: String,
    query: String,
    content_type: Option<String>,
    password: Option<String>,
    body: Vec<u8>,
}

fn receive(stream: &TcpStream) -> Res<Option<Received>> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_ascii_whitespace();
    let method = match parts.next() {
        Some("GET") => Method::Get,
        Some("POST") => Method::Post,
        _ => return Ok(None),
    };
    let target = parts.next().ok_or("no path")?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (path, query) = (path.to_owned(), query.to_owned());
    let (mut content_type, mut password, mut length) = (None, None, 0_usize);
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-type" => content_type = Some(value.to_owned()),
            "x-fwb-password" => password = Some(value.to_owned()),
            "content-length" => length = value.parse()?,
            _ => {}
        }
    }
    // a larger body is refused by the API; this much is enough to tell
    let mut body = vec![0; length.min(api::MAX_BODY + 1)];
    reader.read_exact(&mut body)?;
    Ok(Some(Received {
        method,
        path,
        query,
        content_type,
        password,
        body,
    }))
}

fn answer(host: &Host, received: &Received) -> Res<api::Response> {
    let request = Request {
        method: received.method,
        path: &received.path,
        query: &received.query,
        content_type: received.content_type.as_deref(),
        password: received.password.as_deref(),
        body: &received.body,
        now_ms: host.running.millis(),
    };
    let mut app = host.app.lock().unwrap_or_else(PoisonError::into_inner);
    let mut server = Server {
        app: &mut app,
        relay: &host.running.relay,
        network: &host.running.network,
        device: &host.device(),
    };
    let response = server.handle(&request);
    if response.after == After::Restart {
        let mut wire = Udp(UdpSocket::bind((host.address, 0))?);
        host.running.stop_all(&mut wire);
        app.reload();
        *host.running.lock() = Relay::new(app.relay_config());
        host.running.hand_back();
        *host.started.lock().unwrap_or_else(PoisonError::into_inner) = (Instant::now(), true);
    }
    if let Some(path) = host.store_file.as_deref().filter(|_| received.method == Method::Post) {
        std::fs::write(path, serde_json::to_vec_pretty(&app.store().to_json())?)?;
    }
    Ok(response)
}

fn serve(host: &Host, mut stream: &TcpStream) -> Res<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let Some(received) = receive(stream)? else {
        return Ok(());
    };
    let response = answer(host, &received)?;
    let reason = match response.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        502 => "Bad Gateway",
        _ => "Not Found",
    };
    let attachment = response.attachment.map_or_else(String::new, |file| {
        format!("Content-Disposition: attachment; filename=\"{file}\"\r\n")
    });
    let body = response.body.to_string();
    write!(
        stream,
        "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\n\
         {attachment}Connection: close\r\n\r\n{body}",
        response.status,
        body.len()
    )?;
    Ok(())
}

fn run() -> Res<()> {
    let mut port = 8080_u16;
    let mut store_file = None;
    let mut address = Ipv4Addr::LOCALHOST;
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "--port" => port = words.next().ok_or("--port needs a number")?.parse()?,
            "--store" => store_file = Some(PathBuf::from(words.next().ok_or("--store needs a file")?)),
            "--address" => address = words.next().ok_or("--address needs an IPv4 address")?.parse()?,
            _ => return Err("usage: fwb-host [--port 8080] [--store settings.json] [--address 127.0.0.1]".into()),
        }
    }
    let app = App::new(load(store_file.as_deref())?);
    let listener = TcpListener::bind((address, port))?;
    let running = relay::start(address, Relay::new(app.relay_config()))?;
    let host = Arc::new(Host {
        app: Mutex::new(app),
        running,
        address,
        started: Mutex::new((Instant::now(), false)),
        store_file,
    });
    eprintln!("fwb-host on http://{address}:{port}/api/status");
    for stream in listener.incoming().flatten() {
        let host = Arc::clone(&host);
        std::thread::spawn(move || {
            if let Err(error) = serve(&host, &stream) {
                eprintln!("request failed: {error}");
            }
        });
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}
