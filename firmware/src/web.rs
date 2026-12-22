//! A small web server: status, and the upload that takes the board back to the C++ firmware.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use esp_idf_svc::hal::reset::ResetReason;
use esp_idf_svc::http::Method;
use esp_idf_svc::http::server::{Configuration, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::io::{EspIOError, Write};
use fwb_core::auth::Lockout;
use fwb_core::ident;
use serde_json::{Value, json};

use crate::settings::Settings;
use crate::{HOSTNAME, Res, VERSION, update};

/// The address and signal strength, kept up to date by the main loop.
#[derive(Default)]
pub(crate) struct Link {
    pub(crate) address: String,
    pub(crate) rssi: i32,
}

pub(crate) struct Shared {
    pub(crate) settings: Settings,
    pub(crate) id: String,
    pub(crate) started: Instant,
    pub(crate) link: Mutex<Link>,
    pub(crate) lockout: Mutex<Lockout>,
    pub(crate) updating: AtomicBool,
}

const PAGE: &str = include_str!("page.html");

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

fn status(shared: &Shared) -> Value {
    let (address, rssi) = shared
        .link
        .lock()
        .map_or_else(|_| (String::new(), 0), |l| (l.address.clone(), l.rssi));
    let code = reset_code();
    let report = &shared.settings.report;
    let targets: Vec<Value> = shared
        .settings
        .targets
        .iter()
        .map(|t| json!({ "name": t.name, "kind": if t.govee { "govee" } else { "wled" }, "leds": t.leds }))
        .collect();
    json!({
        "ver": VERSION,
        "mode": "sta",
        "state": "rust test firmware",
        "hostname": HOSTNAME,
        "id": shared.id,
        "ip": address,
        "rssi": rssi,
        "uptime": shared.started.elapsed().as_secs(),
        "https": false,
        "features": { "phoneCal": false },
        "reset": {
            "code": code,
            "reason": ident::reset_reason_name(code),
            "unexpected": ident::reset_reason_unexpected(code),
        },
        "targets": targets,
        "storedSettings": {
            "read": report.present,
            "absent": report.absent,
            "wrongType": report.wrong_type,
        },
    })
}

fn reply(
    request: Request<&mut EspHttpConnection<'_>>,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<(), EspIOError> {
    let phrase = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        409 => "Conflict",
        429 => "Too Many Requests",
        _ => "Internal Server Error",
    };
    let headers = [
        ("Content-Type", content_type),
        ("Cache-Control", "no-store"),
        ("Connection", "close"),
    ];
    let mut response = request.into_response(status, Some(phrase), &headers)?;
    response.write_all(body)
}

fn json_reply(request: Request<&mut EspHttpConnection<'_>>, status: u16, body: &Value) -> Result<(), EspIOError> {
    reply(request, status, "application/json", body.to_string().as_bytes())
}

pub(crate) fn serve(shared: &Arc<Shared>) -> Res<EspHttpServer<'static>> {
    let mut server = EspHttpServer::new(&Configuration {
        stack_size: 10_240,
        ..Configuration::default()
    })?;
    server.fn_handler::<EspIOError, _>("/", Method::Get, |request| {
        reply(request, 200, "text/html; charset=utf-8", PAGE.as_bytes())
    })?;
    let state = Arc::clone(shared);
    server.fn_handler::<EspIOError, _>("/api/status", Method::Get, move |request| {
        json_reply(request, 200, &status(&state))
    })?;
    let state = Arc::clone(shared);
    server.fn_handler::<EspIOError, _>("/api/ota", Method::Get, move |request| {
        json_reply(request, 200, &update::info(&state))
    })?;
    let state = Arc::clone(shared);
    server.fn_handler::<EspIOError, _>("/api/ota", Method::Post, move |mut request| {
        match update::upload(&state, &mut request) {
            Ok(()) => json_reply(request, 200, &json!({ "ok": true, "restarting": true })),
            Err((status, message)) => json_reply(request, status, &json!({ "error": message })),
        }
    })?;
    Ok(server)
}
