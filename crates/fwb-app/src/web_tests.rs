//! What the end-to-end test cannot reach on a PC: an upload that goes through (and the ways it must not), the setup
//! access point's Wi-Fi form and its captive portal.

use std::collections::BTreeMap;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Mutex;
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use fwb_core::image::{CHIP_ESP32S3, MARK};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::{After, Body, Device, Method, Request, Response, Server, Source};
use crate::net::{Listener, Network};
use crate::online::{Around, Internet, Online};
use crate::relay::Relay;
use crate::release;
use crate::state::App;
use crate::store::MemoryStore;
use crate::update::{Fill, Firmware, Refusal, Slot, Writer};

const PASSWORD: &str = "test-password-1";

struct NoNetwork;

impl Network for NoNetwork {
    fn http_get(&self, host: &str, path: &str, _: Duration) -> Option<Vec<u8>> {
        let answer = match path {
            "/json/info" => r#"{"ver":"0.15.0","name":"Shelf","leds":{"count":300,"rgbw":false,"fps":42}}"#,
            _ => r#"{"on":true,"bri":90}"#,
        };
        (host == "wled.local").then(|| answer.as_bytes().to_vec())
    }
    fn http_post_json(&self, _: &str, _: &str, _: &str, _: Duration) -> bool {
        false
    }
    fn resolve(&self, _: &str) -> Option<Ipv4Addr> {
        None
    }
    fn connect_time(&self, _: &str, _: u16, _: Duration) -> Option<f32> {
        None
    }
    fn send(&self, _: SocketAddrV4, _: &[u8]) -> bool {
        false
    }
    fn listen(&self, _: u16) -> Option<Box<dyn Listener + '_>> {
        None
    }
    fn sleep(&self, _: Duration) {}
    fn now(&self) -> Duration {
        Duration::ZERO
    }
    fn discover_wleds(&self) -> Vec<(String, Ipv4Addr)> {
        Vec::new()
    }
    fn wifi_networks(&self) -> Vec<String> {
        vec!["home".to_owned(), String::new(), "home".to_owned()]
    }
}

/// A slot that keeps what was written and whether it was made the next image.
#[derive(Default)]
struct Flash {
    written: Mutex<Vec<u8>>,
    finished: Mutex<bool>,
    pending: bool,
}

struct Write<'a>(&'a Flash);

impl Writer for Write<'_> {
    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        self.0.written.lock().unwrap().extend_from_slice(data);
        Ok(())
    }
}

impl Firmware for Flash {
    fn slot(&self) -> Slot {
        Slot {
            running: "app0".to_owned(),
            state: if self.pending { "pending" } else { "valid" },
            max_bytes: 20_000,
            rolled_back: false,
        }
    }
    fn flash(&self, _: usize, fill: &mut Fill<'_>) -> Result<(), Refusal> {
        fill(&mut Write(self))?;
        *self.finished.lock().unwrap() = true;
        Ok(())
    }
}

struct Board {
    app: App<MemoryStore>,
    relay: Mutex<Relay>,
    device: Device,
    online: Online,
}

impl Board {
    fn new() -> Self {
        let mut app = App::new(MemoryStore::default());
        app.save_from_page(&json!({ "ota": { "pass": PASSWORD, "enabled": true } }), 0)
            .unwrap();
        let relay = Mutex::new(Relay::new(app.relay_config()));
        let device = Device {
            version: "0.6.0".to_owned(),
            id: "000000000000".to_owned(),
            access_point: false,
            ssid: String::new(),
            ip: Ipv4Addr::LOCALHOST,
            rssi: 0,
            channel: 0,
            heap: [0; 3],
            stack_free: 0,
            reset_code: 1,
            uptime_s: 100,
            mqtt_connected: false,
            mqtt_error: String::new(),
        };
        let online = Online::new(
            release::key(&release::to_hex(signer().verifying_key().as_bytes())),
            RELEASES,
        );
        Self {
            app,
            relay,
            device,
            online,
        }
    }

    fn server<'a>(&'a mut self, flash: &'a Flash) -> Server<'a, MemoryStore> {
        Server {
            app: &mut self.app,
            relay: &self.relay,
            network: &NoNetwork,
            firmware: flash,
            online: &self.online,
            device: &self.device,
        }
    }

    fn upload(&mut self, flash: &Flash, password: &str, image: &[u8]) -> Response {
        self.server(flash)
            .update(Source::default(), Some(password), image.len(), 0, &mut &*image)
    }

    fn request(&mut self, method: Method, path: &str, body: &str) -> Response {
        let flash = Flash::default();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        self.server(&flash).handle(&Request {
            method,
            path,
            query,
            content_type: Some("application/json"),
            password: None,
            if_none_match: None,
            from_page: true,
            body: body.as_bytes(),
            now_ms: 0,
            source: Source::default(),
        })
    }
}

/// An application image for this board, with the mark unless `foreign`.
fn image(foreign: bool) -> Vec<u8> {
    let mut image = vec![0_u8; 9000];
    image[0] = 0xE9;
    image[12..14].copy_from_slice(&CHIP_ESP32S3.to_le_bytes());
    image[32..36].copy_from_slice(&0xABCD_5432_u32.to_le_bytes());
    if !foreign {
        image[5000..5000 + MARK.len()].copy_from_slice(MARK);
    }
    image
}

fn error(response: &Response) -> String {
    match &response.body {
        Body::Json(value) => value["error"].as_str().unwrap_or_default().to_owned(),
        _ => String::new(),
    }
}

#[test]
fn a_good_image_is_written_and_the_board_restarts() {
    let (mut board, flash) = (Board::new(), Flash::default());
    let image = image(false);
    let response = board.upload(&flash, PASSWORD, &image);
    assert_eq!((response.status, response.after), (200, After::Restart));
    assert_eq!(*flash.written.lock().unwrap(), image);
    assert!(*flash.finished.lock().unwrap());
    assert!(board.relay.lock().unwrap().updating(), "the lights stay handed back");
}

#[test]
fn uploads_that_must_not_go_through() {
    let (mut board, flash) = (Board::new(), Flash::default());
    let foreign = board.upload(&flash, PASSWORD, &image(true));
    assert!(error(&foreign).starts_with("That file is not a Fancy2WLED firmware"));
    assert!(!*flash.finished.lock().unwrap());
    assert!(!board.relay.lock().unwrap().updating(), "streaming carries on");

    let wrong = board.upload(&flash, "not the password", &image(false));
    assert_eq!((wrong.status, error(&wrong).as_str()), (401, "Wrong update password."));
    let text = board.upload(&flash, PASSWORD, &[b'x'; 500]);
    assert!(error(&text).starts_with("That is not a firmware image"));
    let mut cut = image(false);
    cut.truncate(4000);
    let short = board
        .server(&flash)
        .update(Source::default(), Some(PASSWORD), 9000, 0, &mut cut.as_slice());
    assert_eq!(error(&short), "The upload was interrupted. Nothing was changed.");

    let unconfirmed = Flash {
        pending: true,
        ..Flash::default()
    };
    board.device.uptime_s = 10;
    let early = board.upload(&unconfirmed, PASSWORD, &image(false));
    assert!(error(&early).ends_with("Try again in 35 seconds."), "{}", error(&early));
    assert!(unconfirmed.written.lock().unwrap().is_empty());
}

#[test]
fn wifi_is_joined_only_from_the_setup_access_point() {
    let mut board = Board::new();
    let refused = board.request(Method::Post, "/api/wifi", r#"{"ssid":"home","pass":"secret-99"}"#);
    assert_eq!(refused.status, 403);
    board.device.access_point = true;
    let empty = board.request(Method::Post, "/api/wifi", r#"{"ssid":""}"#);
    assert_eq!(empty.status, 400);
    let joined = board.request(Method::Post, "/api/wifi", r#"{"ssid":"home","pass":"secret-99"}"#);
    assert_eq!((joined.status, joined.after), (200, After::Restart));
    assert_eq!(board.app.saved().ssid, "home");

    // the captive portal: a stray request leads to the setup page
    let stray = board.request(Method::Get, "/generate_204", "");
    assert_eq!(stray.status, 302);
    assert!(stray.headers.iter().any(|(k, v)| *k == "Location" && v.ends_with('/')));
    let scan = board.request(Method::Get, "/api/wifi/scan", "");
    let Body::Json(scan) = scan.body else {
        panic!("not JSON");
    };
    assert_eq!(scan["networks"], Value::from(vec!["home"]));
}

#[test]
fn a_wled_is_checked_from_the_address_box() {
    let mut board = Board::new();
    let found = board.request(Method::Get, "/api/wled/info?host=http%3A%2F%2Fwled.local%2F", "");
    let Body::Json(found) = found.body else {
        panic!("not JSON");
    };
    let want = json!({ "name": "Shelf", "ver": "0.15.0", "leds": 300, "rgbw": false, "on": true, "bri": 90 });
    assert_eq!(found, want);
    let gone = board.request(Method::Get, "/api/wled/info?host=other.local", "");
    assert_eq!(gone.status, 502);
    assert!(error(&gone).starts_with("Cannot reach WLED at other.local."));
}

impl Board {
    fn from(&mut self, method: Method, path: &str, content_type: &str, source: Source<'_>) -> u16 {
        let flash = Flash::default();
        self.server(&flash)
            .handle(&Request {
                method,
                path,
                query: "",
                content_type: Some(content_type),
                password: None,
                if_none_match: None,
                from_page: false,
                body: b"{}",
                now_ms: 0,
                source,
            })
            .status
    }
}

/// The status of an empty settings change sent this way.
fn post(board: &mut Board, content_type: &str, host: &str, origin: Option<&str>) -> u16 {
    let source = Source {
        host: Some(host),
        origin,
    };
    board.from(Method::Post, "/api/config", content_type, source)
}

#[test]
fn other_sites_cannot_use_the_relay_through_a_browser() {
    let mut board = Board::new();
    let json = "application/json";
    // the page itself, however the relay was reached
    for host in [
        "192.0.2.5",
        "192.0.2.5:80",
        "fancy2wled.local",
        "FANCY2WLED.lan.",
        "relay",
        "[fe80::1]",
        "a.fritz.box",
        "fancy2wled.attlocal.net",
        "fancy2wled.mynetworksettings.com",
        "fancy2wled.speedport.ip:80",
    ] {
        let origin = format!("http://{host}");
        assert_eq!(post(&mut board, json, host, Some(&origin)), 200, "{host}");
    }
    // a program, which sends no page's name; and the type with its usual addition
    let typed = "application/json; charset=utf-8";
    assert_eq!(post(&mut board, typed, "192.0.2.5", None), 200);
    // another site's page, and the type it can send without asking first
    for origin in ["http://evil.example", "null", "http://192.0.2.5.evil.example"] {
        assert_eq!(post(&mut board, json, "192.0.2.5", Some(origin)), 403, "{origin}");
    }
    let sneaky = "text/plain;x=application/json";
    assert_eq!(post(&mut board, sneaky, "192.0.2.5", None), 400);
    // a public name pointed at the board, for reading too
    for host in [
        "evil.example",
        "fancy2wled.local.evil.example",
        "192.0.2.5.evil.example:80",
    ] {
        let origin = format!("http://{host}");
        assert_eq!(post(&mut board, json, host, Some(&origin)), 403, "{host}");
        let source = Source {
            host: Some(host),
            origin: None,
        };
        assert_eq!(board.from(Method::Get, "/api/config", json, source), 403);
    }
}

/// A body that arrives in pieces, each after the reader has given up waiting `stalls` times.
struct Stalling<'a> {
    data: &'a [u8],
    stalls: u32,
    waited: u32,
}

impl Read for Stalling<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.waited < self.stalls {
            self.waited += 1;
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.waited = 0;
        let length = buffer.len().min(1000);
        self.data.read(&mut buffer[..length])
    }
}

#[test]
fn an_upload_waits_out_a_slow_network() {
    let image = image(false);
    for (stalls, goes_through) in [(10, true), (11, false)] {
        let (mut board, flash) = (Board::new(), Flash::default());
        let mut body = Stalling {
            data: &image,
            stalls,
            waited: 0,
        };
        let response = board
            .server(&flash)
            .update(Source::default(), Some(PASSWORD), image.len(), 0, &mut body);
        assert_eq!(response.status == 200, goes_through, "{stalls}: {}", error(&response));
        assert_eq!(*flash.finished.lock().unwrap(), goes_through);
    }
}

#[test]
fn another_sites_plain_request_cannot_set_off_a_look_up() {
    let mut board = Board::new();
    // what a picture's address on another page brings: no `Origin`, and no header of the page's own
    for path in [
        "/api/wifi/scan",
        "/api/wled/discover",
        "/api/wled/info",
        "/api/govee/discover",
        "/api/govee/info",
    ] {
        assert_eq!(board.from(Method::Get, path, "", Source::default()), 403, "{path}");
    }
    // plain reads set nothing off
    assert_eq!(board.from(Method::Get, "/api/status", "", Source::default()), 200);
}

const RELEASES: &str = "https://example.invalid/releases";

fn signer() -> SigningKey {
    SigningKey::from_bytes(&[5; 32])
}

/// What is on the internet: an address and what is behind it. Keeps every address asked for.
#[derive(Default)]
struct Served {
    files: BTreeMap<String, Vec<u8>>,
    asked: Mutex<Vec<String>>,
}

impl Internet for Served {
    fn open(&self, url: &str) -> Result<Box<dyn Read + '_>, String> {
        self.asked.lock().unwrap().push(url.to_owned());
        let file = self.files.get(url).ok_or("Could not fetch it.")?;
        Ok(Box::new(file.as_slice()))
    }
}

/// A release of `image` as version `version`, signed with `key`.
fn published(version: &str, image: &[u8], key: &SigningKey) -> Served {
    let hash: [u8; 32] = Sha256::digest(image).into();
    let text = release::describe(version, image.len(), &hash);
    let signature = release::to_hex(&key.sign(text.as_bytes()).to_bytes());
    let mut served = Served::default();
    served
        .files
        .insert(release::description_url(RELEASES), text.into_bytes());
    served
        .files
        .insert(release::signature_url(RELEASES), signature.into_bytes());
    served
        .files
        .insert(release::image_url(RELEASES, version), image.to_vec());
    served
}

impl Board {
    fn work(&self, internet: &Served, flash: &Flash, auto: bool, now_ms: u64) -> bool {
        self.online.work(&Around {
            internet,
            firmware: flash,
            relay: &self.relay,
            version: &self.device.version,
            auto,
            now_ms,
        })
    }

    fn update_status(&mut self) -> Value {
        match self.request(Method::Get, "/api/update", "").body {
            Body::Json(value) => value,
            _ => panic!("not JSON"),
        }
    }

    fn post_update(&mut self, what: &str, password: &str) -> Response {
        let body = json!({ "password": password }).to_string();
        self.request(Method::Post, &format!("/api/update/{what}"), &body)
    }
}

#[test]
fn a_newer_signed_release_is_found_and_installed() {
    let (mut board, flash) = (Board::new(), Flash::default());
    let internet = published("0.7.0", &image(false), &signer());
    let early = board.post_update("install", PASSWORD);
    assert_eq!(error(&early), "Check for updates first.");
    assert!(!board.work(&internet, &flash, false, 100_000), "nothing was asked for");
    assert!(internet.asked.lock().unwrap().is_empty(), "so nothing was fetched");

    assert_eq!(board.post_update("check", "").status, 200);
    assert_eq!(board.update_status()["state"], "checking");
    assert!(!board.work(&internet, &flash, false, 100_000));
    let status = board.update_status();
    assert_eq!(
        (status["available"].clone(), status["state"].clone()),
        (json!("0.7.0"), json!("idle"))
    );

    let wrong = board.post_update("install", "not the password");
    assert_eq!((wrong.status, error(&wrong).as_str()), (401, "Wrong update password."));
    assert_eq!(board.post_update("install", "").status, 401);
    assert_eq!(board.post_update("install", PASSWORD).status, 200);
    // from now until the restart, no upload gets in beside it
    let beside = board.upload(&Flash::default(), PASSWORD, &image(false));
    assert_eq!(
        (beside.status, error(&beside).as_str()),
        (409, "An update is already running.")
    );
    assert!(board.work(&internet, &flash, false, 101_000), "restarts");
    assert_eq!(board.upload(&Flash::default(), PASSWORD, &image(false)).status, 409);
    assert_eq!(*flash.written.lock().unwrap(), image(false));
    assert!(*flash.finished.lock().unwrap());
    assert!(board.relay.lock().unwrap().updating(), "the lights stay handed back");
}

#[test]
fn what_does_not_check_out_is_not_installed() {
    // signed with another key: not even offered
    let (mut board, flash) = (Board::new(), Flash::default());
    let internet = published("0.7.0", &image(false), &SigningKey::from_bytes(&[6; 32]));
    board.post_update("check", "");
    board.work(&internet, &flash, false, 100_000);
    let status = board.update_status();
    assert_eq!(status["available"], Value::Null);
    assert!(status["error"].as_str().unwrap().contains("not signed"), "{status}");

    // the same version, or an older one, is not an update
    for version in ["0.6.0", "0.5.4"] {
        board.post_update("check", "");
        board.work(&published(version, &image(false), &signer()), &flash, false, 100_000);
        assert_eq!(board.update_status()["available"], Value::Null, "{version}");
    }

    // a download that is not the file that was signed
    let mut internet = published("0.7.0", &image(false), &signer());
    let mut other = image(false);
    other[100] ^= 1;
    internet.files.insert(release::image_url(RELEASES, "0.7.0"), other);
    board.post_update("check", "");
    board.work(&internet, &flash, false, 100_000);
    assert_eq!(board.post_update("install", PASSWORD).status, 200);
    assert!(!board.work(&internet, &flash, false, 101_000));
    assert!(!*flash.finished.lock().unwrap());
    assert!(!board.relay.lock().unwrap().updating(), "streaming carries on");
    let why = board.update_status()["error"].as_str().unwrap().to_owned();
    assert!(why.contains("not the file the release was signed for"), "{why}");

    // one cut short
    internet
        .files
        .insert(release::image_url(RELEASES, "0.7.0"), image(false)[..4000].to_vec());
    board.post_update("install", PASSWORD);
    assert!(!board.work(&internet, &flash, false, 102_000));
    assert_eq!(
        board.update_status()["error"],
        "The download was interrupted. Nothing was changed."
    );
}

#[test]
fn an_update_from_the_internet_needs_what_an_upload_needs() {
    let (mut board, flash) = (Board::new(), Flash::default());
    let internet = published("0.7.0", &image(false), &signer());
    board.post_update("check", "");
    board.work(&internet, &flash, false, 100_000);
    board.device.uptime_s = 10;
    let pending = Flash {
        pending: true,
        ..Flash::default()
    };
    let early = board.server(&pending).handle(&Request {
        method: Method::Post,
        path: "/api/update/install",
        query: "",
        content_type: Some("application/json"),
        password: None,
        if_none_match: None,
        from_page: true,
        body: json!({ "password": PASSWORD }).to_string().as_bytes(),
        now_ms: 0,
        source: Source::default(),
    });
    assert!(error(&early).ends_with("Try again in 35 seconds."), "{}", error(&early));

    board
        .app
        .save_from_page(&json!({ "ota": { "enabled": false } }), 0)
        .unwrap();
    assert_eq!(board.post_update("install", PASSWORD).status, 403);

    let mut none = Board::new();
    none.online = Online::new(None, RELEASES);
    assert!(error(&none.post_update("check", "")).contains("no release key"));
    assert_eq!(none.update_status()["supported"], false);
    none.device.access_point = true;
    let mut offline = Board::new();
    offline.device.access_point = true;
    assert!(error(&offline.post_update("check", "")).contains("cannot reach the internet"));
}

#[test]
fn the_regular_check_is_off_until_it_is_switched_on() {
    const HOUR: u64 = 3_600_000;
    let (board, flash) = (Board::new(), Flash::default());
    let internet = published("0.7.0", &image(false), &signer());
    let asked = || internet.asked.lock().unwrap().len();
    board.work(&internet, &flash, false, 100 * HOUR);
    assert_eq!(asked(), 0);
    // switched on: not in the first minute, then every twelve hours
    board.work(&internet, &flash, true, 59_000);
    assert_eq!(asked(), 0);
    board.work(&internet, &flash, true, 61_000);
    assert_eq!(asked(), 2, "the description and its signature");
    board.work(&internet, &flash, true, 11 * HOUR);
    assert_eq!(asked(), 2);
    board.work(&internet, &flash, true, 13 * HOUR);
    assert_eq!(asked(), 4);
    // one that failed is tried again after an hour
    let nothing = Served::default();
    board.work(&nothing, &flash, true, 26 * HOUR);
    board.work(&nothing, &flash, true, 26 * HOUR + 30 * 60_000);
    assert_eq!(nothing.asked.lock().unwrap().len(), 1);
    board.work(&nothing, &flash, true, 27 * HOUR + 1);
    assert_eq!(nothing.asked.lock().unwrap().len(), 2);
    assert!(!*flash.finished.lock().unwrap(), "a check installs nothing");
}
