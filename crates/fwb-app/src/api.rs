//! The web API, whatever serves it (`src/webserver.cpp`). Status codes and messages are part of the compatibility
//! contract.

use std::net::Ipv4Addr;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fwb_core::{host, ident};
use serde_json::{Value, json};

use crate::json::as_i32;
use crate::net::Network;
use crate::relay::{FinderTarget, MarkBlock, Relay};
use crate::state::App;
use crate::store::Store;
use crate::{govee, num, wled};

/// Largest request body that is read.
pub const MAX_BODY: usize = 16_384;
/// The board's name on the network.
const HOSTNAME: &str = "fancy2wled";
const DIAGNOSTICS_FILE: &str = "fancy2wled-diagnostics.json";

/// The request method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
}

/// One request, as the server received it.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// GET or POST.
    pub method: Method,
    /// Without the query string.
    pub path: &'a str,
    /// The query string, without the `?`.
    pub query: &'a str,
    /// The `Content-Type` header.
    pub content_type: Option<&'a str>,
    /// The `X-Fwb-Password` header.
    pub password: Option<&'a str>,
    /// The body.
    pub body: &'a [u8],
    /// Milliseconds since start.
    pub now_ms: u64,
}

/// What the server has to do after answering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum After {
    /// Nothing.
    #[default]
    Nothing,
    /// Restart the board.
    Restart,
}

/// The answer.
#[derive(Clone, Debug)]
pub struct Response {
    /// HTTP status.
    pub status: u16,
    /// Sent as JSON.
    pub body: Value,
    /// Offered as a download with this file name.
    pub attachment: Option<&'static str>,
    /// Then this.
    pub after: After,
}

/// Facts about the board that are not settings.
#[derive(Clone, Debug)]
pub struct Device {
    /// The firmware version.
    pub version: String,
    /// The board's id.
    pub id: String,
    /// The setup access point is up instead of a network.
    pub access_point: bool,
    /// The network joined.
    pub ssid: String,
    /// The board's address.
    pub ip: Ipv4Addr,
    /// Signal strength.
    pub rssi: i32,
    /// Wi-Fi channel.
    pub channel: u8,
    /// Free memory now, lowest since start, and the largest block.
    pub heap: [u32; 3],
    /// Stack of the relay never used.
    pub stack_free: u32,
    /// Why it last started (ESP-IDF's code).
    pub reset_code: u8,
    /// Seconds since it started.
    pub uptime_s: u64,
}

/// What a request can reach. The settings are held for the length of a request; the relay only while it is read or
/// told something, so it never waits for the network.
pub struct Server<'a, S: Store> {
    /// The settings.
    pub app: &'a mut App<S>,
    /// The running relay.
    pub relay: &'a Mutex<Relay>,
    /// The network.
    pub network: &'a dyn Network,
    /// The board.
    pub device: &'a Device,
}

fn ok(body: Value) -> Response {
    Response {
        status: 200,
        body,
        attachment: None,
        after: After::Nothing,
    }
}

fn error(status: u16, message: impl Into<String>) -> Response {
    Response {
        status,
        ..ok(json!({ "error": message.into() }))
    }
}

fn done() -> Response {
    ok(json!({ "ok": true }))
}

/// The JSON body of a POST (empty: an empty object). Refusing other content types blocks cross-site form posts.
fn body(request: &Request<'_>) -> Result<Value, Response> {
    if !request.content_type.is_some_and(|t| t.contains("application/json")) {
        return Err(error(400, "Content-Type must be application/json"));
    }
    if request.body.is_empty() {
        return Ok(json!({}));
    }
    if request.body.len() > MAX_BODY {
        return Err(error(400, "Request too large"));
    }
    serde_json::from_slice(request.body).map_err(|_| error(400, "Invalid JSON"))
}

fn flag(doc: &Value, key: &str) -> bool {
    doc.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn whole(doc: &Value, key: &str, missing: i64) -> i64 {
    doc.get(key).and_then(Value::as_i64).unwrap_or(missing)
}

fn number(doc: &Value, key: &str, missing: i32) -> i32 {
    doc.get(key).filter(|v| v.is_number()).map_or(missing, as_i32)
}

fn text<'a>(doc: &'a Value, key: &str) -> &'a str {
    doc.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A target index from a request: `None` when negative.
fn index(doc: &Value, missing: i32) -> Option<usize> {
    usize::try_from(number(doc, "target", missing)).ok()
}

/// "http%3A%2F%2Fwled.local%2F" -> "<http://wled.local/>" (the page encodes what was typed in an address box).
fn url_decode(text: &str) -> String {
    let mut bytes = text.bytes();
    let mut out = Vec::new();
    while let Some(b) = bytes.next() {
        let escaped = || {
            let mut rest = bytes.clone();
            let high = crate::json::hex_digit(rest.next()?)?;
            let low = crate::json::hex_digit(rest.next()?)?;
            Some(high * 16 + low)
        };
        match b {
            b'%' => {
                if let Some(value) = escaped() {
                    out.push(value);
                    bytes.next();
                    bytes.next();
                } else {
                    out.push(b'%');
                }
            }
            b'+' => out.push(b' '),
            _ => out.push(b),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The address in `?host=`, tidied; `too_long` is the answer when it does not fit.
fn host_query(request: &Request<'_>, too_long: &str) -> Result<String, Response> {
    let raw = request
        .query
        .split('&')
        .find_map(|pair| pair.strip_prefix("host="))
        .ok_or_else(|| error(400, "host is required"))?;
    let raw = url_decode(raw);
    let mut buffer = [0; host::MAX_HOST];
    host::normalize(&raw, &mut buffer)
        .map(str::to_owned)
        .ok_or_else(|| error(400, too_long))
}

fn mark_blocks(doc: &Value) -> Vec<MarkBlock> {
    let list = doc.get("blocks").and_then(Value::as_array).map(Vec::as_slice);
    list.unwrap_or_default()
        .iter()
        .filter_map(|block| {
            let start = number(block, "start", -1);
            let count = number(block, "count", 0);
            if !(0..=20_000).contains(&start) || !(1..=200).contains(&count) {
                return None;
            }
            let colour = block.get("color").and_then(Value::as_array);
            let channel =
                |i: usize, missing: u8| colour.and_then(|c| c.get(i)).map_or(missing, |v| num::level(as_i32(v)));
            Some(MarkBlock {
                start,
                count,
                colour: [channel(0, 255), channel(1, 0), channel(2, 0)],
            })
        })
        .take(8)
        .collect()
}

impl<S: Store> Server<'_, S> {
    fn relay(&self) -> MutexGuard<'_, Relay> {
        self.relay.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands changed settings to the relay. Call after changing them outside a request.
    pub fn sync(&self) {
        let mut relay = self.relay();
        if relay.generation() != self.app.generation() {
            relay.configure(self.app.relay_config());
        }
    }

    /// The settings generation is handed on before anything that reads the relay's copy.
    fn synced(&self) -> MutexGuard<'_, Relay> {
        self.sync();
        self.relay()
    }

    /// A POST that changes something: JSON, and the page password when one is set (header, or `auth` in the body).
    fn protected(&mut self, request: &Request<'_>) -> Result<Value, Response> {
        let doc = body(request)?;
        let given = request
            .password
            .or_else(|| doc.get("auth").and_then(Value::as_str))
            .unwrap_or_default();
        self.app.authorise(given, request.now_ms).map_err(|message| Response {
            status: 401,
            ..ok(json!({ "error": message, "auth": true }))
        })?;
        Ok(doc)
    }

    /// The answer to a change: the configuration, or why not.
    fn config_or(&self, outcome: Result<(), String>) -> Response {
        match outcome {
            Ok(()) => ok(self.app.config()),
            Err(message) => error(400, message),
        }
    }

    fn reset_json(&self) -> Value {
        let code = self.device.reset_code;
        json!({
            "code": code,
            "reason": ident::reset_reason_name(code),
            "unexpected": ident::reset_reason_unexpected(code),
        })
    }

    fn mqtt_json(&self) -> Value {
        let settings = &self.app.live().mqtt;
        let base = if settings.base.is_empty() {
            let id = self.device.id.to_ascii_lowercase();
            format!(
                "fancy2wled/{}",
                id.get(id.len().saturating_sub(4)..).unwrap_or_default()
            )
        } else {
            settings.base.clone()
        };
        json!({ "enabled": settings.on, "connected": false, "error": "", "base": base })
    }

    fn status(&self, now_ms: u64) -> Value {
        let relay = self.synced();
        let now = num::wrapping_ms(now_ms);
        let device = self.device;
        let [free, lowest, largest] = device.heap;
        let targets = relay.targets_json(now);
        let first = targets.first().map_or(
            Value::Null,
            |t| json!({ "host": t["host"], "ok": t["ok"], "leds": t["leds"], "name": t["wledName"] }),
        );
        json!({
            "ver": device.version,
            "mode": if device.access_point { "ap" } else { "sta" },
            "ssid": device.ssid,
            "ip": device.ip.to_string(),
            "hostname": HOSTNAME,
            "id": device.id,
            "rssi": device.rssi,
            "channel": device.channel,
            "uptime": device.uptime_s,
            "state": relay.state(now),
            "enabled": self.app.live().enabled,
            "https": false,
            "heap": free,
            "heapMin": lowest,
            "heapBig": largest,
            "stackLoop": device.stack_free,
            "reset": self.reset_json(),
            "mqtt": self.mqtt_json(),
            "box": relay.box_json(now),
            "features": { "phoneCal": false },
            "targets": targets,
            "wled": first,
        })
    }

    fn diagnostics(&self, now_ms: u64) -> Value {
        let relay = self.synced();
        let now = num::wrapping_ms(now_ms);
        json!({
            "format": "fancy2wled-diagnostics",
            "version": 1,
            "firmware": self.device.version,
            "uptimeSeconds": self.device.uptime_s,
            "lastReset": self.reset_json(),
            "expected": {
                "port": 19875,
                "sizes": "86-93 bytes",
                "start": "55 aa 5a, then the length byte = size - 5",
                "checksum": "header byte 5 = 167 + the sum of every byte except bytes 3 and 5, mod 256",
                "payloadStartsWith": "06 04 06 after undoing the key (the key is size - 83 bytes at offset 8)",
            },
            "relay": relay.diagnostics_json(now),
            "state": relay.state(now),
            "boxFps": relay.box_fps_json(now),
            "how": "Attach this file to an issue on the project's GitHub page together with your Sync Box's firmware \
                    versions (from its app).",
        })
    }

    fn wled_discover(&self) -> Value {
        let devices: Vec<Value> = self
            .network
            .discover_wleds()
            .into_iter()
            .take(12)
            .map(|(name, ip)| {
                // what to type in the address box: the name keeps working if the address changes
                let host = if name.is_empty() {
                    ip.to_string()
                } else {
                    format!("{name}.local")
                };
                let shown = if name.is_empty() { "WLED" } else { &name };
                json!({ "name": shown, "ip": ip.to_string(), "host": host })
            })
            .collect();
        json!({ "devices": devices })
    }

    fn wled_info(&self, request: &Request<'_>) -> Result<Response, Response> {
        let host = host_query(request, "WLED address is too long")?;
        let info = wled::query(self.network, &host).map_err(|e| error(502, e))?;
        let mut answer = json!({ "name": info.name, "ver": info.version, "leds": info.leds, "rgbw": info.rgbw });
        // left out when the WLED's state could not be read (not "off")
        if let (Some((on, brightness)), Some(object)) = (info.state, answer.as_object_mut()) {
            object.insert("on".to_owned(), json!(on));
            object.insert("bri".to_owned(), json!(brightness));
        }
        Ok(ok(answer))
    }

    fn govee_info(&self, request: &Request<'_>) -> Result<Response, Response> {
        let host = host_query(request, "The address is too long")?;
        let info = govee::query(self.network, &host).map_err(|e| error(502, e))?;
        let name = if info.sku.is_empty() {
            "Govee light".to_owned()
        } else {
            format!("Govee {}", info.sku)
        };
        Ok(ok(json!({
            "name": name,
            "sku": info.sku,
            "device": info.device,
            "wifi": info.wifi_version,
            "on": info.on,
            "bri": info.brightness,
        })))
    }

    fn get(&self, request: &Request<'_>) -> Option<Result<Response, Response>> {
        let now = num::wrapping_ms(request.now_ms);
        let answer = match request.path {
            "/api/config" => Ok(ok(self.app.config())),
            "/api/status" => Ok(ok(self.status(request.now_ms))),
            "/api/zones" => Ok(ok(self.synced().zones_json(now))),
            "/api/leds" => Ok(ok(self.synced().leds_json())),
            "/api/diag" => Ok(Response {
                attachment: Some(DIAGNOSTICS_FILE),
                ..ok(self.diagnostics(request.now_ms))
            }),
            "/api/wled/discover" => Ok(ok(self.wled_discover())),
            "/api/wled/info" => self.wled_info(request),
            "/api/govee/discover" => Ok(ok(json!({ "devices": govee::discover(self.network) }))),
            "/api/govee/info" => self.govee_info(request),
            _ => return None,
        };
        Some(answer)
    }

    /// A stream that is just starting reads the WLED's state first: the finder waits for it, or it would take the
    /// state of the stream before, or the stream's own, as what to hand back.
    fn wait_for_stream_start(&self, target: usize) {
        for _ in 0..100 {
            if !self.relay().preparing(target) {
                return;
            }
            self.network.sleep(Duration::from_millis(50));
        }
    }

    fn finder_begin(&mut self, doc: &Value, now_ms: u32) -> Response {
        let Some(target) = index(doc, 0) else {
            return error(502, "There is no such target.");
        };
        let found = self.synced().finder_target(target);
        let total = match found {
            Err(message) => Err(message),
            Ok(FinderTarget::Govee) => self.relay().finder_begin_govee(target, now_ms),
            Ok(FinderTarget::Wled { host }) => {
                self.wait_for_stream_start(target);
                wled::query(self.network, &host).map(|info| {
                    wled::set_state(self.network, &host, "{\"on\":true,\"bri\":255}");
                    self.relay().finder_begin_wled(target, &host, &info, now_ms)
                })
            }
        };
        match total {
            Ok(total) => ok(json!({ "total": total })),
            Err(message) => error(502, message),
        }
    }

    fn lights(&mut self, request: &Request<'_>) -> Option<Result<Response, Response>> {
        let now = num::wrapping_ms(request.now_ms);
        let path = request.path;
        if !matches!(
            path,
            "/api/test" | "/api/mark" | "/api/zonemark" | "/api/cal/begin" | "/api/cal/led" | "/api/cal/end"
        ) {
            return None;
        }
        let doc = match self.protected(request) {
            Ok(doc) => doc,
            Err(response) => return Some(Err(response)),
        };
        let answer = match path {
            "/api/test" => {
                let pattern = doc.get("pattern").and_then(Value::as_str).unwrap_or("off");
                let seconds = u32::try_from(number(&doc, "seconds", 20).clamp(1, 3600)).unwrap_or(1);
                let rainbow = pattern == "rainbow";
                // no target given: every target
                let target = index(&doc, -1);
                self.synced()
                    .test_pattern(target, if rainbow { seconds } else { 0 }, now);
                if !rainbow {
                    self.app.revert(); // test over: forget unsaved preview changes
                }
                done()
            }
            "/api/mark" => {
                let seconds = u32::try_from(number(&doc, "seconds", 8).clamp(0, 300)).unwrap_or(0);
                if let Some(target) = index(&doc, 0) {
                    self.synced().mark(target, &mark_blocks(&doc), seconds, now);
                }
                done()
            }
            "/api/zonemark" => {
                let zone = u8::try_from(number(&doc, "zone", -1)).ok().filter(|&z| z < 24);
                let Some(zone) = zone else {
                    return Some(Err(error(400, "zone must be 0 to 23")));
                };
                let seconds = u32::try_from(number(&doc, "seconds", 8).clamp(0, 60)).unwrap_or(0);
                let lit = self.synced().zone_mark(zone, seconds, now);
                let total: usize = lit.iter().sum();
                ok(json!({ "ok": true, "leds": total, "targets": lit }))
            }
            "/api/cal/begin" => self.finder_begin(&doc, now),
            "/api/cal/led" => {
                let (start, count) = (number(&doc, "start", 0), number(&doc, "count", 0));
                self.synced().finder_light(start, count, flag(&doc, "alt"), now);
                done()
            }
            _ => {
                self.synced().finder_end();
                done()
            }
        };
        Some(Ok(answer))
    }

    fn settings_post(&mut self, request: &Request<'_>) -> Option<Result<Response, Response>> {
        let now = request.now_ms;
        let answer = match request.path {
            "/api/config" => self.protected(request).map(|doc| {
                if flag(&doc, "revert") {
                    self.app.revert();
                    return ok(self.app.config());
                }
                let outcome = if flag(&doc, "preview") {
                    self.app.preview(&doc)
                } else {
                    self.app.save_from_page(&doc, now)
                };
                self.config_or(outcome)
            }),
            "/api/export" => self
                .protected(request)
                .map(|doc| ok(self.app.export(flag(&doc, "secrets")))),
            "/api/import" => self.protected(request).map(|doc| {
                let outcome = self.app.import(&doc, now);
                self.config_or(outcome)
            }),
            "/api/targets" => self.protected(request).map(|doc| {
                let outcome = match text(&doc, "action") {
                    "add" => self.app.add_target(),
                    "remove" => self.app.remove_target(whole(&doc, "index", -1)),
                    _ => Err("action must be add or remove".to_owned()),
                };
                self.config_or(outcome)
            }),
            // changes nothing, so no password
            "/api/usage" => body(request).map(|doc| match self.app.usage(whole(&doc, "target", 0), &doc) {
                Ok((zones, leds)) => {
                    let zones: Vec<Value> = zones.iter().map(|&z| crate::view::rounded(z, 10.0)).collect();
                    ok(json!({ "leds": leds, "zones": zones }))
                }
                Err(message) => error(400, message),
            }),
            // asks for the current password itself
            "/api/pagepass" => body(request).map(|doc| {
                match self
                    .app
                    .set_page_password(text(&doc, "current"), text(&doc, "password"), now)
                {
                    Ok(()) => done(),
                    Err(message) => error(403, message),
                }
            }),
            "/api/reboot" => self.protected(request).map(|_| Response {
                after: After::Restart,
                ..done()
            }),
            "/api/reset" => self.protected(request).map(|_| {
                self.app.factory_reset();
                Response {
                    after: After::Restart,
                    ..done()
                }
            }),
            _ => return None,
        };
        Some(answer)
    }

    /// Answers a request; settings it changed are handed to the relay.
    #[must_use]
    pub fn handle(&mut self, request: &Request<'_>) -> Response {
        let answer = match request.method {
            Method::Get => self.get(request),
            Method::Post => self.lights(request).or_else(|| self.settings_post(request)),
        };
        self.sync();
        match answer {
            Some(Ok(response) | Err(response)) => response,
            None => error(404, "Not found"),
        }
    }
}
