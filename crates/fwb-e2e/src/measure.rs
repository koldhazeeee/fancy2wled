//! Measures a relay while it streams: its own statistics (published over MQTT), free memory and how fast the setup
//! page answers. The stand-ins take the place of the real lights and box, so two firmwares measured with this do the
//! same work.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fwb_core::frame::Zones;
use serde_json::{Value, json};

use crate::sim::sync_box::solid;
use crate::{Context, Res, wled_target};

const BASE: &str = "fwb-measure";
/// Before counting starts: the streams are up and the board's memory has settled.
const WARM_UP: Duration = Duration::from_secs(15);
const PAGES: [&str; 3] = ["/api/status", "/api/config", "/"];
const BETWEEN_REQUESTS: Duration = Duration::from_millis(800);

/// A picture that is different in every box frame, so every frame is work.
fn moving(n: u32) -> Zones {
    let mut zones = solid([0; 3]);
    for (z, zone) in (0_u32..).zip(zones.iter_mut()) {
        let channel = |speed: u32, spread: u32| n.wrapping_mul(speed).wrapping_add(z * spread).to_le_bytes()[0];
        *zone = [channel(7, 11), channel(3, 23), channel(5, 5)];
    }
    zones
}

/// Three lights like a real room's: a strip blurred behind the TV, a long plain strip and a Govee light.
fn setup(context: &Context) -> Res<()> {
    let ip = context.board.own_ip;
    context.apply(|s| {
        let mut tv = wled_target(ip, "E2E blurred", 0, 210);
        tv["blur"] = json!(5);
        tv["sat"] = json!(1.2);
        tv["layout"]["spanFirst"] = json!(84);
        tv["layout"]["spanLast"] = json!(170);
        let mut long = wled_target(ip, "E2E long", 210, 266);
        long["sharp"] = json!(100);
        long["layout"]["edge"] = json!("right");
        let mut govee = wled_target(ip, "E2E segments", 0, 42);
        govee["kind"] = json!("govee");
        govee["vivid"] = json!(true);
        govee["sat"] = json!(1.3);
        govee["trim"] = json!(1.4);
        s["targets"] = json!([tv, long, govee]);
        s["look"]["brightness"] = json!(0.5);
        s["look"]["boost"] = json!(0.6);
        s["look"]["predict"] = json!(true);
        s["look"]["boxSpeed"] = json!(100);
        s["look"]["smoothOut"] = json!(50);
    })
}

/// The value below which `percent` of the readings are.
fn percentile(values: &mut [f64], percent: usize) -> f64 {
    values.sort_by(f64::total_cmp);
    let index = (values.len() * percent / 100).min(values.len().saturating_sub(1));
    values.get(index).copied().unwrap_or(0.0)
}

/// Every number the relay published, averaged over the window; the longest of the `max` figures, the lowest of the
/// lowest free memory.
fn statistics(samples: &[Value]) -> BTreeMap<String, f64> {
    let mut all: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for sample in samples {
        for (key, value) in sample.as_object().into_iter().flatten() {
            if let Some(value) = value.as_f64() {
                all.entry(key.clone()).or_default().push(value);
            }
        }
    }
    all.into_iter()
        .map(|(key, values)| {
            let summary = if key.contains("max") {
                values.iter().copied().fold(0.0, f64::max)
            } else if key.ends_with("_min") {
                values.iter().copied().fold(f64::MAX, f64::min)
            } else {
                values.iter().sum::<f64>() / f64::from(u32::try_from(values.len()).unwrap_or(1))
            };
            (key, summary)
        })
        .collect()
}

fn collect(context: &Context, seconds: u64) -> Res<Value> {
    let stop = AtomicBool::new(false);
    let board = &context.board;
    let sync_box = &context.sync_box;
    let (start, pages, samples) = std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                n += 1;
                sync_box.show(moving(n));
                std::thread::sleep(crate::sim::sync_box::INTERVAL);
            }
        });
        std::thread::sleep(WARM_UP);
        context.broker.clear();
        let start = Instant::now();
        let mut pages: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
        let mut failed = 0_u32;
        for path in PAGES.iter().cycle() {
            if start.elapsed() >= Duration::from_secs(seconds) {
                break;
            }
            let asked = Instant::now();
            match board.get_with(path, &[("Accept-Encoding", "gzip")]) {
                Ok(reply) if reply.status == 200 => {
                    pages
                        .entry(path)
                        .or_default()
                        .push(asked.elapsed().as_secs_f64() * 1000.0);
                }
                _ => failed += 1,
            }
            std::thread::sleep(BETWEEN_REQUESTS);
        }
        let samples: Vec<Value> = context
            .broker
            .messages_since(start)
            .into_iter()
            .filter(|m| m.topic == format!("{BASE}/perf"))
            .filter_map(|m| serde_json::from_str(&m.payload).ok())
            .collect();
        stop.store(true, Ordering::SeqCst);
        if failed > 0 {
            println!("{failed} page requests failed");
        }
        (start, pages, samples)
    });
    let per_second = |frames: usize| f64::from(u32::try_from(frames).unwrap_or(0)) / start.elapsed().as_secs_f64();
    let status = board.status()?;
    let pages: serde_json::Map<String, Value> = pages
        .into_iter()
        .map(|(path, mut times)| {
            let figures = json!({ "median_ms": percentile(&mut times, 50), "p90_ms": percentile(&mut times, 90),
                                  "requests": times.len() });
            (path.to_owned(), figures)
        })
        .collect();
    Ok(json!({
        "firmware": status["ver"],
        "samples": samples.len(),
        "statistics": statistics(&samples),
        "frames_per_second": { "blurred": per_second(context.wled.frames_since(0, start).len()),
                               "long": per_second(context.wled.frames_since(210, start).len()) },
        "pages": pages,
        "status": { "heap": status["heap"], "heapMin": status["heapMin"], "heapBig": status["heapBig"],
                    "stackLoop": status["stackLoop"] },
    }))
}

/// Points the board at the stand-in broker with statistics on, streams for `seconds` and prints what came of it.
pub(crate) fn run(context: &mut Context, seconds: u64) -> Res<()> {
    let host = context.board.own_ip.to_string();
    context.broker.clear();
    // saved before the preview starts: a save would otherwise take the preview with it (C++)
    context.board.post_ok(
        "/api/config",
        &json!({ "mqtt": { "enabled": true, "host": host, "port": 1883, "user": "", "base": BASE,
                           "discovery": "homeassistant", "perf": true, "ambient": "off" } }),
    )?;
    let outcome = setup(context).and_then(|()| collect(context, seconds));
    context.sync_box.silence();
    context.board.revert()?;
    context
        .board
        .post_ok("/api/config", &json!({ "mqtt": context.original["mqtt"] }))?;
    context.broker.drop_client();
    let result = outcome?;
    let text = serde_json::to_string_pretty(&result)?;
    println!("{text}");
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/e2e");
    let version = result["firmware"].as_str().unwrap_or("unknown");
    std::fs::write(folder.join(format!("measure-{version}.json")), text)?;
    Ok(())
}
