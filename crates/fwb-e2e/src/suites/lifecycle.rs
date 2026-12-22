//! When the relay takes lights over and gives them back, and what it can show on them itself.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sim::sync_box::solid;
use crate::sim::wled::LEDS;
use crate::{Context, Res};

const WAIT: Duration = Duration::from_secs(4);

pub(crate) fn run(context: &mut Context) -> Res<()> {
    silent_box(context)?;
    tv_off(context)?;
    patterns(context)?;
    finder(context)
}

fn silent_box(context: &mut Context) -> Res<()> {
    context.wled.set_state(true, 90);
    context.apply(|_| {})?;
    context.sync_box.show(solid([80; 3]));
    std::thread::sleep(Duration::from_millis(1500));
    let quiet = Instant::now();
    context.sync_box.silence();
    let back = context
        .wled
        .wait_post(quiet, Duration::from_secs(7), |p| p["live"] == false);
    let after = quiet.elapsed();
    let want = json!({ "live": false, "on": true, "bri": 90 });
    context.report.check(
        24,
        "a silent box hands the light back",
        back.as_ref() == Some(&want),
        format!("{back:?}"),
    );
    let on_time = (Duration::from_secs(3)..=Duration::from_secs(6)).contains(&after);
    context
        .report
        .check(24, "after about four seconds", on_time, format!("{after:?}"));
    let state = context.board.status()?["state"].clone();
    context
        .report
        .check(24, "state says waiting", state == "waiting for the Sync Box", &state);
    Ok(())
}

fn tv_off(context: &mut Context) -> Res<()> {
    for mode in ["handback", "off", "nothing"] {
        context.wled.set_state(true, 90);
        context.apply(|s| s["relay"]["tvOff"] = json!({ "mode": mode, "seconds": 3 }))?;
        context.sync_box.show(solid([80; 3]));
        std::thread::sleep(Duration::from_millis(1500));
        let dimmed = Instant::now();
        context.sync_box.show(solid([0; 3]));
        let back = context
            .wled
            .wait_post(dimmed, Duration::from_secs(6), |p| p["live"] == false);
        let status = context.board.status()?;
        context.report.check(
            23,
            &format!("{mode}: TV off is noticed"),
            status["box"]["tvOff"] == true,
            &status["box"],
        );
        match mode {
            "handback" => {
                let want = json!({ "live": false, "on": true, "bri": 90 });
                context
                    .report
                    .check(23, "handed back", back.as_ref() == Some(&want), format!("{back:?}"));
                context
                    .report
                    .check(23, "state says TV off", status["state"] == "TV off", &status["state"]);
            }
            "off" => {
                let want = json!({ "live": false, "on": false });
                context
                    .report
                    .check(23, "switched off", back.as_ref() == Some(&want), format!("{back:?}"));
                let wake = Instant::now();
                context.sync_box.show(solid([80; 3]));
                let on = context.wled.wait_post(wake, WAIT, |p| p["on"] == true);
                context
                    .report
                    .check(23, "switched on again with the picture", on.is_some(), "stays off");
            }
            _ => {
                context
                    .report
                    .check(23, "keeps the light", back.is_none(), format!("{back:?}"));
                let frame = context.wled.latest(0).map(|f| f.data.iter().all(|&b| b == 0));
                context
                    .report
                    .check(23, "showing black", frame == Some(true), format!("{frame:?}"));
            }
        }
    }
    Ok(())
}

fn patterns(context: &mut Context) -> Res<()> {
    context.apply(|_| {})?;
    context.sync_box.show(solid([80; 3]));
    std::thread::sleep(Duration::from_millis(500));
    let start = Instant::now();
    context
        .board
        .post_ok("/api/test", &json!({ "pattern": "rainbow", "seconds": 20 }))?;
    std::thread::sleep(Duration::from_millis(500));
    let frame = context.wled.next_frame(0, start, WAIT).map(|f| f.data);
    let coloured = frame
        .as_ref()
        .is_some_and(|d| d.starts_with(&[255, 0, 0]) && d.ends_with(&[200, 0, 255]));
    context.report.check(
        25,
        "rainbow test pattern",
        coloured,
        format!("{:?}", frame.map(|d| d.len())),
    );
    let state = context.board.status()?["state"].clone();
    context
        .report
        .check(25, "state says test pattern", state == "showing test pattern", &state);
    context.board.post_ok("/api/test", &json!({ "pattern": "off" }))?;
    // "off" also drops a live preview, so set it up again
    context.apply(|_| {})?;
    std::thread::sleep(Duration::from_millis(500));

    let mark = Instant::now();
    context.board.post_ok(
        "/api/mark",
        &json!({ "target": 0, "seconds": 3, "blocks": [
            { "start": 0, "count": 2, "color": [255, 0, 0] }, { "start": 58, "count": 2, "color": [0, 0, 255] }
        ] }),
    )?;
    let frame = context.wled.next_frame(0, mark, WAIT).map_or_else(Vec::new, |f| f.data);
    let mut want = vec![0_u8; 180];
    for (i, byte) in want.iter_mut().enumerate() {
        *byte = if i < 6 && i % 3 == 0 || i >= 174 && i % 3 == 2 {
            255
        } else {
            0
        };
    }
    context
        .report
        .check(25, "markers", frame == want, format!("{} bytes", frame.len()));
    std::thread::sleep(Duration::from_millis(3600));
    let after = context.wled.latest(0).map(|f| f.data.first().copied());
    context
        .report
        .check(25, "the picture returns", after == Some(Some(80)), format!("{after:?}"));

    let zone = Instant::now();
    let reply = context
        .board
        .post_ok("/api/zonemark", &json!({ "zone": 0, "seconds": 3 }))?;
    let count = reply["leds"].as_u64().unwrap_or(0);
    let frame = context.wled.next_frame(0, zone, WAIT).map_or_else(Vec::new, |f| f.data);
    let lit = frame
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|c| **c == [255, 255, 255])
        .count();
    let ok = count > 0 && u64::try_from(lit).is_ok_and(|lit| lit == count);
    context
        .report
        .check(25, "light a zone", ok, format!("{count} LEDs said, {lit} lit"));
    let bad = context.board.post("/api/zonemark", &json!({ "zone": 24 }))?;
    context
        .report
        .check(25, "no such zone", bad.error() == "zone must be 0 to 23", bad.error());
    context
        .board
        .post_ok("/api/zonemark", &json!({ "zone": 0, "seconds": 0 }))?;
    Ok(())
}

fn finder(context: &mut Context) -> Res<()> {
    context.park()?;
    context.wled.set_state(false, 33);
    context.apply(|_| {})?;
    let start = Instant::now();
    let begin = context.board.post_ok("/api/cal/begin", &json!({ "target": 0 }))?;
    context
        .report
        .check(25, "finder starts", begin["total"] == LEDS, &begin);
    let on = context
        .wled
        .wait_post(start, WAIT, |p| p["on"] == true && p["bri"] == 255);
    context
        .report
        .check(25, "finder switches the WLED to full", on.is_some(), "no state change");
    let lit = |frame: &[u8]| -> Vec<usize> {
        frame
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, c)| **c != [0, 0, 0])
            .map(|(i, _)| i)
            .collect()
    };
    let led = Instant::now();
    context
        .board
        .post_ok("/api/cal/led", &json!({ "start": 10, "count": 5 }))?;
    std::thread::sleep(Duration::from_millis(400));
    let frame = context.wled.next_frame(0, led, WAIT).map_or_else(Vec::new, |f| f.data);
    let ok = lit(&frame) == (10..15).collect::<Vec<_>>();
    context
        .report
        .check(25, "finder lights the block", ok, format!("{:?}", lit(&frame)));
    let alt = Instant::now();
    context
        .board
        .post_ok("/api/cal/led", &json!({ "start": 0, "count": 0, "alt": true }))?;
    std::thread::sleep(Duration::from_millis(400));
    let frame = context.wled.next_frame(0, alt, WAIT).map_or_else(Vec::new, |f| f.data);
    let ok = frame.starts_with(&[255, 0, 0, 0, 0, 255, 255, 0, 0]);
    context.report.check(
        25,
        "finder alternates red and blue",
        ok,
        format!("{:?}", frame.get(..9)),
    );
    let end = Instant::now();
    context.board.post_ok("/api/cal/end", &json!({}))?;
    let back = context.wled.wait_post(end, WAIT, |p| p["live"] == false);
    let want: Value = json!({ "live": false, "on": false, "bri": 33 });
    context.report.check(
        25,
        "finder hands the light back",
        back.as_ref() == Some(&want),
        format!("{back:?}"),
    );
    Ok(())
}
