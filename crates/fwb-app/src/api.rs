//! The web server's answers, whatever serves them (`src/webserver.cpp`): the setup page and the API. Status codes and
//! messages are part of the compatibility contract.

use std::borrow::Cow;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fwb_core::{host, ident};
use serde_json::{Value, json};

use crate::assets::{self, Asset};
use crate::json::{as_i32, from_network, number};
use crate::net::Network;
use crate::online::Online;
use crate::relay::{FinderTarget, MarkBlock, Relay, zones_json};
use crate::state::App;
use crate::store::Store;
use crate::update::{Firmware, confirmed};
use crate::{govee, num, wled};

/// Largest JSON request body that is read.
pub const MAX_BODY: usize = 16_384;
/// The board's name on the network.
const HOSTNAME: &str = "fancy2wled";
/// The setup access point's page, where every stray request is sent.
const PORTAL: &str = "http://192.168.5.5/";
/// Wi-Fi networks a scan reports at most.
const MAX_NETWORKS: usize = 20;

/// The request method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
}

/// One request, as the server received it. A firmware upload (`POST /api/ota`) goes to [`Server::update`] instead.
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
    /// The `If-None-Match` header.
    pub if_none_match: Option<&'a str>,
    /// The `X-Fwb-Page` header was sent. The setup page sends it with its look-ups; a page of another site cannot, as a
    /// browser asks the relay's leave before adding a header of its own, and the relay gives none.
    pub from_page: bool,
    /// The body.
    pub body: &'a [u8],
    /// Milliseconds since start.
    pub now_ms: u64,
    /// The name it came by and the page it came from.
    pub source: Source<'a>,
}

/// Who a request says it is for, and from.
#[derive(Clone, Copy, Debug, Default)]
pub struct Source<'a> {
    /// The `Host` header: the name the relay was reached by.
    pub host: Option<&'a str>,
    /// The `Origin` header: the page a browser sends it for.
    pub origin: Option<&'a str>,
}

/// Name endings that only a home network hands out.
const LOCAL_ENDINGS: [&str; 10] = [
    ".local",
    ".lan",
    ".home",
    ".home.arpa",
    ".internal",
    ".localdomain",
    ".fritz.box",
    // handed out by some providers' routers
    ".attlocal.net",
    ".mynetworksettings.com",
    ".speedport.ip",
];

/// An IP address, a bare name or a home network's name: none of which a site on the internet can use. So a page of its
/// own cannot be pointed at the relay under a name the browser takes for the page's own ("DNS rebinding").
fn local_name(host: &str) -> bool {
    if let Some(bracketed) = host.strip_prefix('[') {
        return bracketed
            .split_once(']')
            .is_some_and(|(address, _)| address.parse::<Ipv6Addr>().is_ok());
    }
    let name = host
        .rsplit_once(':')
        .filter(|(_, port)| port.parse::<u16>().is_ok())
        .map_or(host, |(name, _)| name);
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    !name.is_empty()
        && (name.parse::<Ipv4Addr>().is_ok()
            || !name.contains('.')
            || LOCAL_ENDINGS.iter().any(|ending| name.ends_with(ending)))
}

/// The requests that make the relay search the network or ask a device something.
const LOOK_UPS: [&str; 5] = [
    "/api/wifi/scan",
    "/api/wled/discover",
    "/api/wled/info",
    "/api/govee/discover",
    "/api/govee/info",
];

/// Turns a request away before it is read when a page of another site may be behind it, using the browser of someone at
/// home: it came under a public name, or a browser says which page sent it and that is not the relay's own.
pub(crate) fn foreign(source: Source<'_>, access_point: bool) -> Option<Response> {
    // on the setup network phones arrive under whatever name they were looking for, and nothing else is there
    let rebound = !access_point && source.host.is_some_and(|host| !local_name(host));
    let other_page = source.origin.is_some_and(|origin| {
        let from = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"));
        !from.is_some_and(|from| source.host.is_some_and(|host| host.eq_ignore_ascii_case(from)))
    });
    (rebound || other_page).then(|| {
        error(
            403,
            "Refused: open the relay by its IP address or fancy2wled.local, and use its own page.",
        )
    })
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

/// What is sent after the headers.
#[derive(Clone, Debug)]
pub enum Body {
    /// Nothing.
    Empty,
    /// As `application/json`.
    Json(Value),
    /// A page, compressed (`Content-Encoding: gzip`).
    Page {
        /// Its type.
        content_type: &'static str,
        /// The compressed bytes.
        gzip: &'static [u8],
    },
    /// Plain text.
    Text(&'static str),
}

impl Body {
    /// The `Content-Type` header, when there is a body.
    #[must_use]
    pub const fn content_type(&self) -> Option<&'static str> {
        match self {
            Self::Empty => None,
            Self::Json(_) => Some("application/json"),
            Self::Page { content_type, .. } => Some(content_type),
            Self::Text(_) => Some("text/plain"),
        }
    }

    /// The bytes to send.
    #[must_use]
    pub fn bytes(&self) -> Cow<'_, [u8]> {
        match self {
            Self::Empty => Cow::Borrowed(&[]),
            Self::Json(value) => Cow::Owned(value.to_string().into_bytes()),
            Self::Page { gzip, .. } => Cow::Borrowed(gzip),
            Self::Text(text) => Cow::Borrowed(text.as_bytes()),
        }
    }
}

/// The answer.
#[derive(Clone, Debug)]
pub struct Response {
    /// HTTP status.
    pub status: u16,
    /// The body.
    pub body: Body,
    /// Headers besides the body's type and length.
    pub headers: Vec<(&'static str, String)>,
    /// Then this.
    pub after: After,
}

impl Response {
    /// An answer; what the API says is never kept by the browser.
    pub(crate) fn new(status: u16, body: Body) -> Self {
        let headers = match body {
            Body::Json(_) => vec![("Cache-Control", "no-store".to_owned())],
            _ => Vec::new(),
        };
        Self {
            status,
            body,
            headers,
            after: After::Nothing,
        }
    }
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
    /// The MQTT broker is connected.
    pub mqtt_connected: bool,
    /// Why it is not.
    pub mqtt_error: String,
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
    /// The firmware slots.
    pub firmware: &'a dyn Firmware,
    /// Updating from the internet.
    pub online: &'a Online,
    /// The board.
    pub device: &'a Device,
}

fn ok(body: Value) -> Response {
    Response::new(200, Body::Json(body))
}

fn error(status: u16, message: impl Into<String>) -> Response {
    Response::new(status, Body::Json(json!({ "error": message.into() })))
}

fn done() -> Response {
    ok(json!({ "ok": true }))
}

/// The JSON body of a POST (empty: an empty object). Refusing other content types blocks cross-site form posts.
fn body(request: &Request<'_>) -> Result<Value, Response> {
    // the type itself, not anywhere in it: a page of another site can send "text/plain;x=application/json" unasked
    let json = request
        .content_type
        .and_then(|t| t.split(';').next())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Err(error(400, "Content-Type must be application/json"));
    }
    if request.body.is_empty() {
        return Ok(json!({}));
    }
    if request.body.len() > MAX_BODY {
        return Err(error(400, "Request too large"));
    }
    // (also refuses what would overflow the stack or run the board out of memory)
    from_network(request.body).ok_or_else(|| error(400, "Invalid JSON"))
}

fn flag(doc: &Value, key: &str) -> bool {
    doc.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn whole(doc: &Value, key: &str, missing: i64) -> i64 {
    doc.get(key).and_then(Value::as_i64).unwrap_or(missing)
}

fn integer(doc: &Value, key: &str, missing: i32) -> i32 {
    doc.get(key).filter(|v| v.is_number()).map_or(missing, as_i32)
}

fn text<'a>(doc: &'a Value, key: &str) -> &'a str {
    doc.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A target index from a request: `None` when negative.
fn index(doc: &Value, missing: i32) -> Option<usize> {
    usize::try_from(integer(doc, "target", missing)).ok()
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
            let start = integer(block, "start", -1);
            let count = integer(block, "count", 0);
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

/// A page is sent compressed with an `ETag` made from its content: the browser keeps it but asks every time, and an
/// unchanged one is a "304 Not Modified".
fn page(request: &Request<'_>, asset: &Asset, content_type: &'static str) -> Response {
    let etag = format!("\"{:08x}\"", asset.tag);
    let unchanged = request.if_none_match.is_some_and(|had| had.contains(&etag));
    let mut response = if unchanged {
        Response::new(304, Body::Empty)
    } else {
        let mut response = Response::new(
            200,
            Body::Page {
                content_type,
                gzip: asset.gzip,
            },
        );
        response.headers.push(("Content-Encoding", "gzip".to_owned()));
        response
    };
    response.headers.push(("ETag", etag));
    response.headers.push(("Cache-Control", "no-cache".to_owned()));
    response
}

impl<S: Store> Server<'_, S> {
    pub(crate) fn relay(&self) -> MutexGuard<'_, Relay> {
        self.relay.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands changed settings to the relay. Call after changing them outside a request.
    pub fn sync(&self) {
        crate::sync(self.app, self.relay);
    }

    /// The settings generation is handed on before anything that reads the relay's copy.
    fn synced(&self) -> MutexGuard<'_, Relay> {
        self.sync();
        self.relay()
    }

    /// A stray request: in the setup access point everything leads to the setup page (the captive portal).
    fn stray(&self) -> Response {
        if self.device.access_point {
            let mut response = Response::new(302, Body::Empty);
            response.headers.push(("Location", PORTAL.to_owned()));
            response
        } else {
            Response::new(404, Body::Text("Not found"))
        }
    }

    /// A POST that changes something: JSON, and the page password when one is set (header, or `auth` in the body).
    fn protected(&mut self, request: &Request<'_>) -> Result<Value, Response> {
        let doc = body(request)?;
        let given = request
            .password
            .or_else(|| doc.get("auth").and_then(Value::as_str))
            .unwrap_or_default();
        self.app
            .authorise(given, request.now_ms)
            .map_err(|message| Response::new(401, Body::Json(json!({ "error": message, "auth": true }))))?;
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
        json!({
            "enabled": settings.on,
            "connected": self.device.mqtt_connected,
            "error": self.device.mqtt_error,
            "base": crate::ha::base_topic(&settings.base, &self.device.id),
        })
    }

    fn status(&self, now_ms: u64) -> Value {
        let now = num::wrapping_ms(now_ms);
        // copied out, and the relay let go before the reply is built
        let report = self.synced().report(now);
        let settings = self.app.live();
        let device = self.device;
        let [free, lowest, largest] = device.heap;
        let targets: Vec<Value> = report
            .targets
            .iter()
            .zip(&settings.targets)
            .map(|(t, s)| t.json(s))
            .collect();
        let first = targets.first().map_or(
            Value::Null,
            |t| json!({ "host": t["host"], "ok": t["ok"], "leds": t["leds"], "name": t["wledName"] }),
        );
        let mut out = json!({
            "ver": device.version,
            "mode": if device.access_point { "ap" } else { "sta" },
            "ssid": device.ssid,
            "ip": device.ip.to_string(),
            "hostname": HOSTNAME,
            "id": device.id,
            "rssi": device.rssi,
            "channel": device.channel,
            "uptime": device.uptime_s,
            "state": report.state,
            "enabled": settings.enabled,
            "https": false,
            "heap": free,
            "heapMin": lowest,
            "heapBig": largest,
            "stackLoop": device.stack_free,
            "features": { "phoneCal": false },
        });
        if let Some(object) = out.as_object_mut() {
            for (key, value) in [
                ("reset", self.reset_json()),
                ("mqtt", self.mqtt_json()),
                ("box", report.input.json(&settings.box_host)),
                ("targets", Value::Array(targets)),
                ("wled", first),
            ] {
                object.insert(key.to_owned(), value);
            }
        }
        out
    }

    /// The small, stable summary for the Home Assistant integration (`custom_components/fancy2wled`).
    fn home_assistant(&self, now_ms: u64) -> Value {
        let summary = self.synced().summary(num::wrapping_ms(now_ms));
        let settings = self.app.live();
        let look = &settings.look;
        json!({
            "api": 1,
            "id": self.device.id,
            "ver": self.device.version,
            "model": "AtomS3 Lite",
            "hostname": HOSTNAME,
            "state": summary.state,
            "uptime": self.device.uptime_s,
            "rssi": self.device.rssi,
            "box": { "connected": summary.box_fps > 0.0, "fps": number(summary.box_fps) },
            "wled": { "ok": summary.wled_ok, "leds": summary.wled_leds, "targets": settings.targets.len() },
            "enabled": settings.enabled,
            "look": {
                "brightness": number(look.brightness),
                "gamma": number(look.gamma),
                "saturation": number(look.saturation),
                "smoothing": number(look.smoothing),
                "boost": number(look.boost),
                "motion": look.motion,
                "deadband": number(look.deadband),
                "blackCut": look.black_cut,
                "dither": look.dither,
                "boxSpeed": look.box_speed,
                "smoothOut": look.smooth_out,
            },
        })
    }

    fn update_info(&self) -> Value {
        let slot = self.firmware.slot();
        let settings = self.app.live();
        let password = !settings.update_password.is_empty();
        json!({
            "enabled": settings.update_on && password,
            "passSet": password,
            "version": self.device.version,
            "slot": slot.running,
            "imageState": slot.state,
            "maxBytes": slot.max_bytes,
            "rolledBack": slot.rolled_back,
            "busy": self.relay().updating(),
        })
    }

    fn diagnostics(&self, now_ms: u64) -> Value {
        let relay = self.synced();
        let now = num::wrapping_ms(now_ms);
        let mut out = json!({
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
            "state": relay.state(now),
            "boxFps": relay.box_fps_json(now),
            "how": "Attach this file to an issue on the project's GitHub page together with your Sync Box's firmware \
                    versions (from its app).",
        });
        if let Some(object) = out.as_object_mut() {
            object.insert("relay".to_owned(), relay.diagnostics_json(now));
        }
        out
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

    fn wifi_networks(&self) -> Value {
        let mut networks: Vec<String> = Vec::new();
        for name in self.network.wifi_networks() {
            if !name.is_empty() && !networks.contains(&name) && networks.len() < MAX_NETWORKS {
                networks.push(name);
            }
        }
        json!({ "networks": networks })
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
        // these make the relay scan or ask devices, so another site must not be able to set them off: a browser sends
        // no `Origin` with a plain request such as a picture's address, so `foreign` cannot tell those apart
        if LOOK_UPS.contains(&request.path) && !request.from_page {
            return Some(Err(error(
                403,
                "Refused: this look-up is for the setup page. Reload it, or send the header X-Fwb-Page.",
            )));
        }
        let now = num::wrapping_ms(request.now_ms);
        let answer = match request.path {
            "/" => Ok(page(request, &assets::INDEX, "text/html; charset=utf-8")),
            "/style.css" => Ok(page(request, &assets::STYLE, "text/css")),
            "/favicon.ico" => Ok(Response::new(204, Body::Empty)),
            "/api/config" => Ok(ok(self.app.config())),
            "/api/status" => Ok(ok(self.status(request.now_ms))),
            "/api/ha" => Ok(ok(self.home_assistant(request.now_ms))),
            "/api/zones" => {
                let latest = self.synced().latest_zones(now);
                Ok(ok(zones_json(latest)))
            }
            "/api/leds" => {
                let shown = self.synced().leds_report();
                Ok(ok(shown.json()))
            }
            "/api/diag" => {
                let mut response = ok(self.diagnostics(request.now_ms));
                let file = "attachment; filename=\"fancy2wled-diagnostics.json\"";
                response.headers.push(("Content-Disposition", file.to_owned()));
                Ok(response)
            }
            "/api/ota" => Ok(ok(self.update_info())),
            "/api/update" => Ok(ok(self.online_report(request.now_ms))),
            "/api/wifi/scan" => Ok(ok(self.wifi_networks())),
            "/api/wled/discover" => Ok(ok(self.wled_discover())),
            "/api/wled/info" => self.wled_info(request),
            "/api/govee/discover" => Ok(ok(json!({ "devices": govee::discover(self.network) }))),
            "/api/govee/info" => self.govee_info(request),
            _ => return None,
        };
        Some(answer)
    }

    /// A stream starting (or stopping) on the WLED reads or changes its state: the finder lets that finish, or it
    /// would take the state of the stream before, or the stream's own, as what to hand back.
    fn wait_for_the_wled(&self, target: usize) {
        for _ in 0..100 {
            if !self.relay().changing(target) {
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
                self.relay().finder_hold(target, true);
                self.wait_for_the_wled(target);
                let asked = wled::query(self.network, &host).map(|info| {
                    wled::set_state(self.network, &host, "{\"on\":true,\"bri\":255}");
                    self.relay().finder_begin_wled(target, &host, &info, now_ms)
                });
                if asked.is_err() {
                    self.relay().finder_hold(target, false);
                }
                asked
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
                let seconds = u32::try_from(integer(&doc, "seconds", 20).clamp(1, 3600)).unwrap_or(1);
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
                let seconds = u32::try_from(integer(&doc, "seconds", 8).clamp(0, 300)).unwrap_or(0);
                if let Some(target) = index(&doc, 0) {
                    self.synced().mark(target, &mark_blocks(&doc), seconds, now);
                }
                done()
            }
            "/api/zonemark" => {
                let zone = u8::try_from(integer(&doc, "zone", -1)).ok().filter(|&z| z < 24);
                let Some(zone) = zone else {
                    return Some(Err(error(400, "zone must be 0 to 23")));
                };
                let seconds = u32::try_from(integer(&doc, "seconds", 8).clamp(0, 60)).unwrap_or(0);
                let lit = self.synced().zone_mark(zone, seconds, now);
                let total: usize = lit.iter().sum();
                ok(json!({ "ok": true, "leds": total, "targets": lit }))
            }
            "/api/cal/begin" => self.finder_begin(&doc, now),
            "/api/cal/led" => {
                let (start, count) = (integer(&doc, "start", 0), integer(&doc, "count", 0));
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

    /// Joining a network: only from the setup access point, where nobody else is.
    fn join_wifi(&mut self, request: &Request<'_>) -> Result<Response, Response> {
        if !self.device.access_point {
            return Err(error(
                403,
                "Wi-Fi can only be changed from the setup access point. Hold the button for 8 seconds to reset.",
            ));
        }
        let doc = body(request)?;
        self.app
            .set_wifi(text(&doc, "ssid"), text(&doc, "pass"))
            .map_err(|message| error(400, message))?;
        Ok(Response {
            after: After::Restart,
            ..done()
        })
    }

    fn online_report(&self, now_ms: u64) -> Value {
        let auto = self.app.live().update_auto;
        self.online.report(&self.device.version, auto, now_ms)
    }

    /// Why there is no updating from the internet here.
    fn no_internet(&self) -> Option<Response> {
        if !self.online.supported() {
            return Some(error(
                400,
                "This build has no release key, so it cannot update from the internet.",
            ));
        }
        self.device.access_point.then(|| {
            error(
                400,
                "The board is not on your network, so it cannot reach the internet.",
            )
        })
    }

    fn check_online(&mut self, now_ms: u64) -> Response {
        if let Some(refused) = self.no_internet() {
            return refused;
        }
        self.online.ask_check();
        ok(self.online_report(now_ms))
    }

    /// Installing from the internet asks for what an upload asks for: updates switched on, and their password.
    fn install_online(&mut self, doc: &Value, now_ms: u64) -> Response {
        if let Some(refused) = self.no_internet() {
            return refused;
        }
        let Some(release) = self.online.found() else {
            return error(400, "Check for updates first.");
        };
        if self.online.busy() {
            return error(409, "An update or a check is already running.");
        }
        let password = doc.get("password").and_then(Value::as_str).filter(|p| !p.is_empty());
        let allowed = self
            .check_update(password, release.size, now_ms)
            .and_then(|()| confirmed(&self.firmware.slot(), self.device.uptime_s));
        if let Err((status, message)) = allowed {
            return Response::new(status, Body::Json(json!({ "error": message })));
        }
        self.online.ask_install();
        ok(self.online_report(now_ms))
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
            "/api/update/check" => self.protected(request).map(|_| self.check_online(now)),
            "/api/update/install" => self.protected(request).map(|doc| self.install_online(&doc, now)),
            "/api/export" => self
                .protected(request)
                .map(|doc| ok(self.app.export(flag(&doc, "secrets")))),
            "/api/import" => self.protected(request).map(|doc| {
                let outcome = self.app.import(&doc, now);
                drop(doc); // the file's copy goes before the reply is built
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
            "/api/wifi" => self.join_wifi(request),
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
        if request.path.starts_with("/api/")
            && let Some(refused) = foreign(request.source, self.device.access_point)
        {
            return refused;
        }
        let answer = match request.method {
            Method::Get => self.get(request),
            Method::Post => self.lights(request).or_else(|| self.settings_post(request)),
        };
        self.sync();
        match answer {
            Some(Ok(response) | Err(response)) => response,
            None => self.stray(),
        }
    }
}
