//! End-to-end test of a `Fancy2WLED` relay as a black box. It plays the Sync Box, stands in for WLEDs, a Govee light
//! and an MQTT broker, drives the web API and checks what comes out. `docs/rust-port/FEATURES.md` lists what it covers.
//!
//! ```text
//! cargo run -p fwb-e2e -- <board address> [--record] [--no-flash] [--only <suite>]...
//! cargo run -p fwb-e2e -- <board address> restore
//! cargo run -p fwb-e2e -- <board address> measure [--seconds <n>]
//! cargo run -p fwb-e2e -- 127.0.0.1:8080 --no-lights --only config --only persist
//! ```
//!
//! The last one tests the settings alone, on the PC server (`fwb-host`), which streams nothing: `--no-lights` leaves
//! out what needs pixels.
//!
//! Most tests use the setup page's live preview, so nothing is written to the board's flash. The ones that must write
//! (`persist`, `mqtt`, `reboot`; skipped with `--no-flash`) start from a copy of the settings, which is put back at the end.
#![expect(
    clippy::indexing_slicing,
    reason = "JSON fields are read by name everywhere; a missing one reads as null, which the checks report"
)]

mod board;
mod measure;
mod report;
mod sim;
mod state;
mod suites;

use std::net::Ipv4Addr;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::board::Board;
use crate::report::Report;
use crate::sim::govee::Govee;
use crate::sim::mqtt::Broker;
use crate::sim::sync_box::SyncBox;
use crate::sim::wled::Wled;

pub(crate) type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) struct Context {
    pub(crate) board: Board,
    pub(crate) wled: Wled,
    pub(crate) govee: Govee,
    pub(crate) broker: Broker,
    pub(crate) sync_box: SyncBox,
    pub(crate) report: Report,
    /// The settings the board had before the test.
    pub(crate) original: Value,
    pub(crate) record: bool,
    /// False: the relay under test streams nothing, so what needs pixels is left out.
    pub(crate) lights: bool,
}

/// A target that streams to the stand-in WLED: a straight run along the top edge.
pub(crate) fn wled_target(ip: Ipv4Addr, name: &str, start: u32, count: u32) -> Value {
    json!({
        "name": name, "kind": "wled", "enabled": true, "trim": 1.0, "sharp": 0, "sat": 1.0, "vivid": false,
        "darkOutside": false, "blur": 0, "linear": false, "white": [1.0, 1.0, 1.0],
        "wled": { "host": ip.to_string(), "start": start, "count": count, "turnOn": true, "restore": true,
                  "brightness": -1 },
        "layout": { "type": "linear", "edge": "top", "led0Right": false, "spanFirst": -1, "spanLast": -1,
                    "corner": 0, "ccw": false, "sides": [0, 0, 0, 0], "shift": 0, "single": "average",
                    "zones": "all" }
    })
}

/// Everything off that changes colours over time, one target of 60 LEDs, and only this computer accepted as the box.
pub(crate) fn neutral(ip: Ipv4Addr) -> Value {
    // a loopback address cannot be the box (the relay refuses it): the PC server is left to accept any
    let box_host = if ip.is_loopback() {
        String::new()
    } else {
        ip.to_string()
    };
    json!({
        "targets": [wled_target(ip, "E2E A", 0, 60)],
        "look": {
            "brightness": 1.0, "gamma": 1.0, "saturation": 1.0, "smoothing": 0.0, "boost": 0.0, "motion": 0,
            "adaptive": 0, "snapCuts": false, "predict": false, "fadeMs": 0, "flashLimit": 0, "deadband": 0.0,
            "blackCut": 0, "dither": false, "boxSpeed": 40, "temperature": 0, "vibrance": 0, "levels": "sent",
            "smoothOut": 0, "fps": 30
        },
        "box": { "host": box_host, "mirror": false, "layout": "first" },
        "relay": { "enabled": true, "tvOff": { "mode": "handback", "seconds": 15 } }
    })
}

impl Context {
    /// Stops streaming (the stand-ins are handed back) without going back to the saved settings, which would take the
    /// real lights over between tests. The next `apply` starts a fresh stream.
    pub(crate) fn park(&self) -> Res<()> {
        self.sync_box.silence();
        self.apply(|s| s["relay"]["enabled"] = json!(false))?;
        std::thread::sleep(Duration::from_millis(1500));
        Ok(())
    }

    /// Previews the neutral settings with `change` made to them.
    pub(crate) fn apply(&self, change: impl FnOnce(&mut Value)) -> Res<()> {
        let mut settings = neutral(self.board.own_ip);
        change(&mut settings);
        self.board.preview(&settings)
    }
}

/// Whether the board's requests and pixels arrive here. Asks for up to two minutes, so a firewall prompt can be
/// answered in the meantime.
fn reachable(context: &Context) -> Res<bool> {
    let end = Instant::now() + Duration::from_secs(120);
    let mut told = false;
    while Instant::now() < end {
        context.board.revert()?;
        let start = Instant::now();
        context.apply(|_| {})?;
        context.sync_box.show(sim::sync_box::solid([40; 3]));
        let pixels = context.wled.next_frame(0, start, Duration::from_secs(5)).is_some();
        let request = sim::wait_for(Duration::from_secs(5), || context.wled.requests_since(start) > 0);
        if pixels && request {
            // parked like between suites, so the first one starts a fresh stream of its own
            context.park()?;
            return Ok(true);
        }
        if !told {
            println!("waiting for the board to reach this computer (pixels: {pixels}, requests: {request})...");
            println!("if Windows asks whether to allow fwb-e2e on the network, choose Allow");
            told = true;
        }
    }
    context.sync_box.silence();
    context.board.revert()?;
    Ok(false)
}

#[expect(clippy::struct_excessive_bools, reason = "the command line's switches")]
struct Args {
    board: String,
    restore: bool,
    /// Measure speed and memory instead of testing, for `seconds`.
    measure: bool,
    seconds: u64,
    record: bool,
    flash: bool,
    lights: bool,
    only: Vec<String>,
}

fn arguments() -> Res<Args> {
    let mut args = Args {
        board: String::new(),
        restore: false,
        measure: false,
        seconds: 90,
        record: false,
        flash: true,
        lights: true,
        only: Vec::new(),
    };
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "restore" => args.restore = true,
            "measure" => args.measure = true,
            "--seconds" => args.seconds = words.next().ok_or("--seconds needs a number")?.parse()?,
            "--record" => args.record = true,
            "--no-flash" => args.flash = false,
            "--no-lights" => args.lights = false,
            "--only" => args.only.push(words.next().ok_or("--only needs a suite name")?),
            _ if args.board.is_empty() && !word.starts_with('-') => args.board = word,
            _ => return Err(format!("unknown argument {word}").into()),
        }
    }
    if args.board.is_empty() {
        return Err(
            "usage: fwb-e2e <board address> [--record] [--no-flash] [--no-lights] [--only <suite>]... | restore".into(),
        );
    }
    Ok(args)
}

fn run() -> Res<bool> {
    let args = arguments()?;
    let board = Board::connect(&args.board)?;
    let status = board.status()?;
    let id = status["id"]
        .as_str()
        .ok_or("this is not a Fancy2WLED relay")?
        .to_owned();
    println!(
        "board {} ({id}), firmware {}",
        board.ip,
        status["ver"].as_str().unwrap_or("?")
    );
    if args.restore {
        state::restore(&board, &id)?;
        println!("settings put back");
        return Ok(true);
    }
    let original = state::save(&board, &id)?;
    let own_ip = board.own_ip;
    let mut context = Context {
        wled: Wled::start()?,
        govee: Govee::start(own_ip)?,
        broker: Broker::start()?,
        sync_box: SyncBox::start(board.ip)?,
        report: Report::default(),
        original,
        record: args.record,
        lights: args.lights,
        board,
    };
    if context.lights && !reachable(&context)? {
        state::restore(&context.board, &id)?;
        return Err("the board cannot reach this computer: allow fwb-e2e through the Windows firewall (or the router) and run again".into());
    }
    if args.measure {
        let outcome = measure::run(&mut context, args.seconds);
        state::finish(&mut context)?;
        outcome?;
        return Ok(context.report.passed());
    }
    for suite in suites::ALL {
        let wanted = args.only.is_empty() || args.only.iter().any(|n| n == suite.name);
        if !wanted || (suite.writes_flash && !args.flash) {
            continue;
        }
        println!("{}", suite.name);
        context.sync_box.silence();
        if let Err(error) = (suite.run)(&mut context) {
            context
                .report
                .check(suite.feature, &format!("{} stopped early", suite.name), false, error);
        }
        if suite.writes_flash {
            context.sync_box.silence();
            state::put_back(&context.board, &id)?;
        } else {
            context.park()?;
        }
    }
    state::finish(&mut context)?;
    println!("\n{}", context.report.summary());
    Ok(context.report.passed())
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}
