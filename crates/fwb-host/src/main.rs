//! The relay's settings and web API on a PC, for the end-to-end test without a board:
//!
//! ```text
//! cargo run -p fwb-host -- [--port 8080] [--store settings.json]
//! cargo run -p fwb-e2e -- 127.0.0.1:8080 --no-lights --only config --only persist
//! ```
//!
//! It listens on this computer only. A restart request reloads the settings, which drops a preview.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fwb_app::api::{self, After, Device, Method, Request};
use fwb_app::state::App;
use fwb_app::store::MemoryStore;
use serde_json::Value;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct Host {
    app: Mutex<App<MemoryStore>>,
    device: Device,
    started: Instant,
    store_file: Option<PathBuf>,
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
    let path = target.split('?').next().unwrap_or_default().to_owned();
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
        content_type,
        password,
        body,
    }))
}

fn serve(host: &Host, mut stream: &TcpStream) -> Res<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let Some(received) = receive(stream)? else {
        return Ok(());
    };
    let now_ms = u64::try_from(host.started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let request = Request {
        method: received.method,
        path: &received.path,
        content_type: received.content_type.as_deref(),
        password: received.password.as_deref(),
        body: &received.body,
        now_ms,
    };
    let response = {
        let mut app = host.app.lock().unwrap_or_else(PoisonError::into_inner);
        let response = api::handle(&mut app, &host.device, &request);
        if response.after == After::Restart {
            app.reload();
        }
        if let Some(path) = host.store_file.as_deref().filter(|_| received.method == Method::Post) {
            std::fs::write(path, serde_json::to_vec_pretty(&app.store().to_json())?)?;
        }
        response
    };
    let reason = match response.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        _ => "Not Found",
    };
    let body = response.body.to_string();
    write!(
        stream,
        "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        response.status,
        body.len()
    )?;
    Ok(())
}

fn run() -> Res<()> {
    let mut port = 8080_u16;
    let mut store_file = None;
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "--port" => port = words.next().ok_or("--port needs a number")?.parse()?,
            "--store" => store_file = Some(PathBuf::from(words.next().ok_or("--store needs a file")?)),
            _ => return Err("usage: fwb-host [--port 8080] [--store settings.json]".into()),
        }
    }
    let app = App::new(load(store_file.as_deref())?);
    let host = Arc::new(Host {
        app: Mutex::new(app),
        device: Device {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            id: "000000000000".to_owned(),
        },
        started: Instant::now(),
        store_file,
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    eprintln!("fwb-host on http://127.0.0.1:{port}/api/config");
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
