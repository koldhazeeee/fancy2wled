//! The relay on a PC, for the end-to-end test without a board:
//!
//! ```text
//! cargo run -p fwb-host -- [--port 8080] [--store settings.json] [--address 127.0.0.1]
//! cargo run -p fwb-e2e -- 127.0.0.1:8080
//! ```
//!
//! Everything (web, box port, lights, MQTT) is on `--address`, by default this computer only. A restart request hands the
//! lights back and starts the relay afresh with the saved settings.

mod firmware;
mod internet;
mod mqtt;
mod net;
mod relay;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fwb_app::api::{self, After, Device, Method, Request, Response, Server, Source};
use fwb_app::ha::{Around, BoardStats, HomeAssistant};
use fwb_app::online::{Around as OnlineAround, Online};
use fwb_app::relay::Relay;
use fwb_app::state::App;
use fwb_app::store::MemoryStore;
use serde_json::Value;

use crate::relay::Running;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The most of a request that is read after answering it.
const MAX_UNREAD: u64 = 8 << 20;

struct Host {
    app: Mutex<App<MemoryStore>>,
    running: Arc<Running>,
    address: Ipv4Addr,
    /// When it last started, and whether that was a restart it was asked for.
    started: Mutex<(Instant, bool)>,
    /// The MQTT connection: up, or why not.
    broker: Mutex<(bool, String)>,
    /// A restart: the Home Assistant connection starts over.
    restarted: AtomicBool,
    store_file: Option<PathBuf>,
    online: Online,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    /// The board's facts, as far as a PC has them.
    fn device(&self) -> Device {
        let (since, restarted) = *lock(&self.started);
        let (mqtt_connected, mqtt_error) = lock(&self.broker).clone();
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
            mqtt_connected,
            mqtt_error,
        }
    }

    /// As a restart of the board: the lights handed back, then everything starts again from what is saved.
    fn restart(&self, app: &mut App<MemoryStore>) -> Res<()> {
        let mut wire = self.running.wire(self.address)?;
        self.running.stop_all(&mut wire);
        app.reload();
        *self.running.lock() = Relay::new(app.relay_config());
        self.running.hand_back();
        self.online.restarted();
        *lock(&self.started) = (Instant::now(), true);
        self.restarted.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn keep(&self, app: &App<MemoryStore>) -> Res<()> {
        if let Some(path) = self.store_file.as_deref() {
            std::fs::write(path, serde_json::to_vec_pretty(&app.store().to_json())?)?;
        }
        Ok(())
    }

    /// Checks for and installs releases, away from the web server and the relay.
    fn update_online(&self) {
        loop {
            let auto = lock(&self.app).live().update_auto;
            let around = OnlineAround {
                internet: &internet::Web,
                firmware: &firmware::Discard,
                relay: &self.running.relay,
                version: env!("CARGO_PKG_VERSION"),
                auto,
                now_ms: self.running.millis(),
            };
            if self.online.work(&around)
                && let Err(error) = self.restart(&mut lock(&self.app))
            {
                eprintln!("update: {error}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Home Assistant, away from the relay loop.
    fn home_assistant(&self) {
        let mut connection = HomeAssistant::new();
        loop {
            if self.restarted.swap(false, Ordering::SeqCst) {
                connection.stop();
                connection = HomeAssistant::new();
            }
            let device = self.device();
            let (loop_busy, loop_max_ms) = self.running.busy();
            {
                let mut app = lock(&self.app);
                let generation = app.generation();
                let mut around = Around {
                    app: &mut app,
                    relay: &self.running.relay,
                    device: &device,
                    stats: BoardStats {
                        loop_busy,
                        loop_max_ms,
                        ..BoardStats::default()
                    },
                    now_ms: self.running.millis(),
                };
                let after = connection.step(&mut around, &mqtt::Client);
                let outcome = if after == After::Restart {
                    self.restart(&mut app)
                } else if app.generation() != generation {
                    self.keep(&app)
                } else {
                    Ok(())
                };
                if let Err(error) = outcome {
                    eprintln!("home assistant: {error}");
                }
            }
            *lock(&self.broker) = (connection.connected(), connection.error().to_owned());
            std::thread::sleep(Duration::from_millis(20));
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

/// The request line and the headers that matter.
struct Head {
    method: Method,
    path: String,
    query: String,
    content_type: Option<String>,
    password: Option<String>,
    update_password: Option<String>,
    if_none_match: Option<String>,
    from_page: bool,
    host: Option<String>,
    origin: Option<String>,
    length: usize,
}

fn head(reader: &mut BufReader<&TcpStream>) -> Res<Option<Head>> {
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
    let mut head = Head {
        method,
        path: path.to_owned(),
        query: query.to_owned(),
        content_type: None,
        password: None,
        update_password: None,
        if_none_match: None,
        from_page: false,
        host: None,
        origin: None,
        length: 0,
    };
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim().to_owned();
        match name.to_ascii_lowercase().as_str() {
            "content-type" => head.content_type = Some(value),
            "x-fwb-password" => head.password = Some(value),
            "x-update-password" => head.update_password = Some(value),
            "if-none-match" => head.if_none_match = Some(value),
            "x-fwb-page" => head.from_page = true,
            "host" => head.host = Some(value),
            "origin" => head.origin = Some(value),
            "content-length" => head.length = value.parse()?,
            _ => {}
        }
    }
    Ok(Some(head))
}

fn answer(host: &Host, head: &Head, reader: &mut BufReader<&TcpStream>) -> Res<Response> {
    let device = host.device();
    let upload = head.method == Method::Post && head.path == "/api/ota";
    let mut body = Vec::new();
    if !upload {
        // a larger body is refused by the API; this much is enough to tell
        body.resize(head.length.min(api::MAX_BODY + 1), 0);
        reader.read_exact(&mut body)?;
    }
    let mut app = lock(&host.app);
    let generation = app.generation();
    let now_ms = host.running.millis();
    let mut server = Server {
        app: &mut app,
        relay: &host.running.relay,
        network: &host.running.network,
        firmware: &firmware::Discard,
        online: &host.online,
        device: &device,
    };
    let source = Source {
        host: head.host.as_deref(),
        origin: head.origin.as_deref(),
    };
    let response = if upload {
        let total = head.length;
        let mut image = reader.take(u64::try_from(total)?);
        server.update(source, head.update_password.as_deref(), total, now_ms, &mut image)
    } else {
        server.handle(&Request {
            method: head.method,
            path: &head.path,
            query: &head.query,
            content_type: head.content_type.as_deref(),
            password: head.password.as_deref(),
            if_none_match: head.if_none_match.as_deref(),
            from_page: head.from_page,
            body: &body,
            now_ms,
            source,
        })
    };
    if response.after == After::Restart {
        host.restart(&mut app)?;
    }
    if head.method == Method::Post && app.generation() != generation {
        host.keep(&app)?;
    }
    Ok(response)
}

const fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        _ => "Internal Server Error",
    }
}

fn serve(host: &Host, stream: &TcpStream) -> Res<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream);
    let Some(head) = head(&mut reader)? else {
        return Ok(());
    };
    let response = answer(host, &head, &mut reader)?;
    let body = response.body.bytes();
    let mut out = format!("HTTP/1.1 {} {}\r\n", response.status, reason(response.status));
    if let Some(content_type) = response.body.content_type() {
        out.push_str("Content-Type: ");
        out.push_str(content_type);
        out.push_str("\r\n");
    }
    for (name, value) in response.headers.iter().filter(|(name, _)| *name != "Connection") {
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    out.push_str("Content-Length: ");
    out.push_str(&body.len().to_string());
    out.push_str("\r\nConnection: close\r\n\r\n");
    let mut stream = stream;
    stream.write_all(out.as_bytes())?;
    stream.write_all(&body)?;
    // a refused upload or an oversized request is not read by the API: closing with bytes unread would reset the
    // connection before the answer arrives
    stream.shutdown(Shutdown::Write)?;
    std::io::copy(&mut reader.take(MAX_UNREAD), &mut std::io::sink())?;
    Ok(())
}

fn run() -> Res<()> {
    let mut port = 8080_u16;
    let mut store_file = None;
    let mut address = Ipv4Addr::LOCALHOST;
    let mut releases = fwb_app::release::RELEASES.to_owned();
    let mut key = fwb_app::release::built_in_key();
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "--port" => port = words.next().ok_or("--port needs a number")?.parse()?,
            "--store" => store_file = Some(PathBuf::from(words.next().ok_or("--store needs a file")?)),
            "--address" => address = words.next().ok_or("--address needs an IPv4 address")?.parse()?,
            "--releases" => releases = words.next().ok_or("--releases needs an address")?,
            "--release-key" => {
                let file = words.next().ok_or("--release-key needs a file")?;
                key = fwb_app::release::key(&std::fs::read_to_string(file)?);
            }
            _ => {
                return Err(
                    "usage: fwb-host [--port 8080] [--store settings.json] [--address 127.0.0.1] [--releases URL] \
                     [--release-key FILE]"
                        .into(),
                );
            }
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
        broker: Mutex::default(),
        restarted: AtomicBool::new(false),
        store_file,
        online: Online::new(key, releases),
    });
    let updater = Arc::clone(&host);
    std::thread::spawn(move || updater.update_online());
    let assistant = Arc::clone(&host);
    std::thread::spawn(move || assistant.home_assistant());
    eprintln!("fwb-host on http://{address}:{port}/");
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
