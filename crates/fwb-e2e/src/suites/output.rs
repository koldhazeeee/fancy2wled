//! Sync Box input and the DDP that comes out: decoding, the box lock, packet layout, start and hand-back.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sim::sync_box::{distinct, encode, solid};
use crate::sim::wait_for;
use crate::{Context, Res, wled_target};

const WAIT: Duration = Duration::from_secs(4);

pub(crate) fn run(context: &mut Context) -> Res<()> {
    decoding(context)?;
    box_lock(context)?;
    start_and_stop(context)?;
    packets(context)?;
    shared_wled(context)?;
    statistics(context)
}

/// Waits until the board's zones are these.
fn zones_are(context: &Context, zones: &[[u8; 3]]) -> bool {
    let want = json!(zones);
    wait_for(Duration::from_secs(3), || {
        context.board.get_json("/api/zones").is_ok_and(|z| z["zones"] == want)
    })
}

fn frames_counted(context: &Context) -> Res<(u64, u64, u64)> {
    let frames = context.board.status()?["box"]["frames"].clone();
    let count = |k: &str| frames[k].as_u64().unwrap_or(0);
    Ok((count("understood"), count("newLayout"), count("unreadable")))
}

fn decoding(context: &mut Context) -> Res<()> {
    context.apply(|_| {})?;
    let zones = distinct();
    for length in 3..=10_u8 {
        for flip in [false, true] {
            let key: Vec<u8> = (0..length).map(|i| i.wrapping_mul(37).wrapping_add(length)).collect();
            let mut sent = zones;
            if let Some(first) = sent.first_mut() {
                *first = [length, u8::from(flip), 200];
            }
            context.sync_box.send_raw(&encode(&sent, &key, flip));
            let ok = zones_are(context, &sent);
            context
                .report
                .check(1, &format!("{length}-byte key, flipped {flip}"), ok, "not decoded");
        }
    }
    let before = frames_counted(context)?;
    let good = encode(&solid([1, 2, 3]), &[9, 8, 7], false);
    let mut marker = good.clone();
    if let Some(byte) = marker.get_mut(11) {
        *byte ^= 0x40;
    }
    for _ in 0..3 {
        context.sync_box.send_raw(&marker);
        context.sync_box.send_raw(b"not a frame at all");
        std::thread::sleep(Duration::from_millis(40));
    }
    std::thread::sleep(Duration::from_millis(300));
    let after = frames_counted(context)?;
    context.report.check(
        2,
        "new payload counted",
        after.1 == before.1 + 3,
        format!("{before:?} -> {after:?}"),
    );
    context.report.check(
        2,
        "noise counted",
        after.2 == before.2 + 3,
        format!("{before:?} -> {after:?}"),
    );
    let samples = context.board.get_json("/api/diag")?["relay"]["samples"].clone();
    let kept = samples.as_array().is_some_and(|s| !s.is_empty());
    context
        .report
        .check(2, "a sample is kept for diagnostics", kept, &samples);
    Ok(())
}

fn box_lock(context: &mut Context) -> Res<()> {
    context.board.preview(&json!({ "box": { "host": "192.0.2.1" } }))?;
    let ignored = context.board.status()?["box"]["ignored"]["n"].as_u64().unwrap_or(0);
    let locked_out = solid([12, 34, 56]);
    context.sync_box.send_for(&locked_out, 5, Duration::from_millis(60));
    let status = context.board.status()?;
    let now = status["box"]["ignored"]["n"].as_u64().unwrap_or(0);
    context
        .report
        .check(3, "frames from another address are counted", now >= ignored + 5, now);
    let zones = context.board.get_json("/api/zones")?["zones"].clone();
    context
        .report
        .check(3, "and not used", zones != json!(locked_out), &zones);
    // a loopback address cannot be the box (the relay refuses it): on a PC server the filter is switched off instead,
    // and accepting one address is checked on a board
    let loopback = context.board.own_ip.is_loopback();
    let allowed = if loopback {
        println!("  accepting only one box address is checked on a board, not on this computer");
        String::new()
    } else {
        context.board.own_ip.to_string()
    };
    context.board.preview(&json!({ "box": { "host": allowed } }))?;
    context.sync_box.send(&locked_out);
    let ok = zones_are(context, &locked_out);
    if !loopback {
        context.report.check(3, "the right address is used", ok, "not decoded");
    }
    let shown = context.board.status()?["box"]["sender"].clone();
    context.report.check(
        3,
        "the sender is shown",
        shown == context.board.own_ip.to_string().as_str(),
        &shown,
    );

    context.board.preview(&json!({ "box": { "mirror": true } }))?;
    let mut picture = distinct();
    context.sync_box.send(&picture);
    let (rows, _) = picture.as_chunks_mut::<6>();
    for row in rows {
        row.reverse();
    }
    let ok = zones_are(context, &picture);
    context
        .report
        .check(4, "mirrored zones are swapped back", ok, "not mirrored");
    Ok(())
}

fn start_and_stop(context: &mut Context) -> Res<()> {
    context.park()?;
    context.wled.set_state(false, 77);
    let start = Instant::now();
    context.apply(|s| s["targets"][0]["wled"]["brightness"] = json!(100))?;
    context.sync_box.show(solid([200, 100, 50]));
    let on = context
        .wled
        .wait_post(start, WAIT, |p| p["on"] == true && p["bri"] == 100);
    let seen = context.wled.posts_since(start);
    context.report.check(
        9,
        "switched on at the set brightness",
        on.is_some(),
        format!("{seen:?}"),
    );
    // the stream starts with the picture the relay still holds, so the new one is waited for
    let latest = || {
        context
            .wled
            .latest(0)
            .map(|f| f.data.iter().take(3).copied().collect::<Vec<_>>())
    };
    let shown = wait_for(WAIT, || latest() == Some(vec![200, 100, 50]));
    context
        .report
        .check(7, "streams the picture", shown, format!("{:?}", latest()));

    let stop = Instant::now();
    context.board.preview(&json!({ "relay": { "enabled": false } }))?;
    let back = context.wled.wait_post(stop, WAIT, |p| p["live"] == false);
    let want = json!({ "live": false, "on": false, "bri": 77 });
    context.report.check(
        9,
        "handed back as it was",
        back.as_ref() == Some(&want),
        format!("{back:?}"),
    );
    let state = context.board.status()?["state"].clone();
    context.report.check(24, "paused", state == "paused", &state);

    let resume = Instant::now();
    context.board.preview(&json!({ "relay": { "enabled": true } }))?;
    let again = context.wled.next_frame(0, resume, WAIT);
    context.report.check(24, "resumed", again.is_some(), "no frames");

    context.park()?;
    let first = Instant::now();
    context.apply(|s| {
        s["targets"][0]["wled"]["turnOn"] = json!(false);
        s["targets"][0]["wled"]["restore"] = json!(false);
    })?;
    context.sync_box.show(solid([90; 3]));
    context.wled.next_frame(0, first, WAIT);
    std::thread::sleep(Duration::from_millis(500));
    let restart = Instant::now();
    context.board.preview(&json!({ "enabled": false }))?;
    let back = context.wled.wait_post(restart, WAIT, |p| p["live"] == false);
    let want = json!({ "live": false });
    context.report.check(
        9,
        "without restore only leaves live mode",
        back.as_ref() == Some(&want),
        format!("{back:?}"),
    );
    Ok(())
}

fn packets(context: &mut Context) -> Res<()> {
    // parked, not reverted: the saved settings would take the real lights over, and their slow jobs delay the rest
    context.park()?;
    let start = Instant::now();
    context.apply(|s| {
        s["targets"][0]["wled"]["start"] = json!(100);
        s["targets"][0]["wled"]["count"] = json!(600);
    })?;
    context.sync_box.show(distinct());
    let Some(frame) = context.wled.next_frame(100, start, WAIT) else {
        context.report.check(7, "600 LEDs at offset 100", false, "no frame");
        return Ok(());
    };
    let report = &mut context.report;
    report.check(7, "600 LEDs are 1800 bytes", frame.data.len() == 1800, frame.data.len());
    let shape: Vec<(u8, u32, usize)> = frame.packets.clone();
    let want = vec![(0x40, 300, 1440), (0x41, 1740, 360)];
    report.check(7, "two packets, push on the last", shape == want, format!("{shape:?}"));
    report.check(
        7,
        "RGB, id 1, one sequence",
        frame.data_type == 0x0B && frame.well_formed,
        frame.data_type,
    );
    report.check(
        7,
        "sequence 1 to 15",
        (1..=15).contains(&frame.sequence),
        frame.sequence,
    );

    // a still picture: nothing but the keep-alive
    std::thread::sleep(Duration::from_millis(600));
    let from = Instant::now();
    std::thread::sleep(Duration::from_millis(3500));
    let frames = context.wled.frames_since(100, from).len();
    context.report.check(
        8,
        "a still picture is sent about once a second",
        (2..=5).contains(&frames),
        frames,
    );
    let mut sequences: Vec<u8> = context
        .wled
        .frames_since(100, start)
        .iter()
        .map(|f| f.sequence)
        .collect();
    sequences.dedup();
    let follows = sequences.windows(2).all(|w| matches!(w, [a, b] if *b != *a));
    context
        .report
        .check(7, "the sequence number moves on", follows, format!("{sequences:?}"));
    Ok(())
}

fn shared_wled(context: &mut Context) -> Res<()> {
    context.park()?;
    context.wled.set_state(false, 60);
    let ip = context.board.own_ip;
    let targets = json!([
        wled_target(ip, "E2E A", 0, 30),
        wled_target(ip, "E2E B", 100, 40),
        wled_target(ip, "E2E C", 200, 50),
        wled_target(ip, "E2E D", 300, 1000)
    ]);
    let start = Instant::now();
    context.apply(|s| s["targets"] = targets)?;
    context.sync_box.show(solid([10, 20, 30]));
    for (first, count) in [(0, 30), (100, 40), (200, 50), (300, 1000)] {
        let frame = context.wled.next_frame(first, start, WAIT);
        let size = frame.map(|f| f.data.len());
        context.report.check(
            11,
            &format!("run at LED {first}"),
            size == Some(count * 3),
            format!("{size:?}"),
        );
    }
    std::thread::sleep(Duration::from_millis(500));
    let stop = Instant::now();
    context.board.preview(&json!({ "relay": { "enabled": false } }))?;
    std::thread::sleep(Duration::from_secs(3));
    let backs: Vec<Value> = context
        .wled
        .posts_since(stop)
        .into_iter()
        .filter(|p| p["live"] == false)
        .collect();
    let want = json!({ "live": false, "on": false, "bri": 60 });
    context.report.check(
        10,
        "a shared WLED is handed back once",
        backs == vec![want],
        format!("{backs:?}"),
    );
    Ok(())
}

fn statistics(context: &mut Context) -> Res<()> {
    context.park()?;
    context.apply(|_| {})?;
    context
        .sync_box
        .send_for(&solid([10, 10, 10]), 4, Duration::from_millis(60));
    let cuts = context.board.status()?["box"]["cuts"].as_u64().unwrap_or(0);
    context
        .sync_box
        .send_for(&solid([220, 220, 220]), 4, Duration::from_millis(60));
    let status = context.board.status()?;
    let now = status["box"]["cuts"].as_u64().unwrap_or(0);
    context
        .report
        .check(6, "a scene cut is counted", now == cuts + 1, format!("{cuts} -> {now}"));
    let net = &status["box"]["net"];
    let binned: u64 = net["hist"]
        .as_array()
        .map_or(0, |h| h.iter().filter_map(Value::as_u64).sum());
    let packets = net["packets"].as_u64().unwrap_or(0);
    context
        .report
        .check(6, "arrival statistics", packets >= 8 && binned > 0, net);

    // the box smooths at 40 %: every frame moves that far towards the new picture
    let (mut shown, high, low) = (40.0_f32, 230.0_f32, 40.0_f32);
    for event in 0..18 {
        let target = if event % 2 == 0 { high } else { low };
        for _ in 0..7 {
            context.sync_box.send(&solid([level(shown); 3]));
            std::thread::sleep(Duration::from_millis(70));
            shown += 0.4 * (target - shown);
        }
        shown = target;
        context
            .sync_box
            .send_for(&solid([level(shown); 3]), 4, Duration::from_millis(70));
    }
    let speed = context.board.status()?["box"]["speed"].clone();
    context
        .report
        .check(6, "the box speed is measured", speed["pct"] == 40, &speed);
    Ok(())
}

/// A level between 0 and 255 as the box sends it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=255 first"
)]
fn level(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}
