//! Settings that change colours over time, checked by how the output moves after a change.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sim::sync_box::solid;
use crate::{Context, Res};

const BOX_PACE: Duration = Duration::from_millis(60);

pub(crate) fn run(context: &mut Context) -> Res<()> {
    smoothing(context)?;
    reaction_boost(context)?;
    time_filters(context)?;
    predict(context)?;
    finishing(context)?;
    fades_and_limits(context)
}

/// The first byte of every frame since `since`: one channel of the first LED over time.
fn reds(context: &Context, since: Instant) -> Vec<u8> {
    context
        .wled
        .frames_since(0, since)
        .iter()
        .filter_map(|f| f.data.first().copied())
        .collect()
}

/// Shows `from`, switches the setting on, then shows `to`, and returns the output from the change on.
fn step(context: &Context, look: &Value, from: u8, to: u8, watch: Duration) -> Res<Vec<u8>> {
    context.apply(|_| {})?;
    context.sync_box.show(solid([from; 3]));
    std::thread::sleep(Duration::from_millis(600));
    context.apply(|s| {
        if let Some(look) = look.as_object() {
            for (key, value) in look {
                s["look"][key.as_str()] = value.clone();
            }
        }
    })?;
    std::thread::sleep(Duration::from_millis(600));
    let change = Instant::now();
    context.sync_box.show(solid([to; 3]));
    std::thread::sleep(watch);
    Ok(reds(context, change).into_iter().skip_while(|&v| v == from).collect())
}

fn rising(values: &[u8]) -> bool {
    values.windows(2).all(|w| matches!(w, [a, b] if a <= b))
}

fn smoothing(context: &mut Context) -> Res<()> {
    let sharp = step(
        context,
        &json!({ "smoothing": 0.0 }),
        0,
        255,
        Duration::from_millis(500),
    )?;
    context.report.check(
        20,
        "no smoothing jumps at once",
        sharp.first() == Some(&255),
        format!("{sharp:?}"),
    );
    let soft = step(
        context,
        &json!({ "smoothing": 0.9 }),
        0,
        255,
        Duration::from_millis(3000),
    )?;
    let first = soft.first().copied().unwrap_or(255);
    let last = soft.last().copied().unwrap_or(0);
    let ok = first < 100 && last >= 250 && rising(&soft);
    context
        .report
        .check(20, "smoothing eases in", ok, format!("first {first}, last {last}"));
    // Frames go out on every tick, and at once when a box frame arrives: between the tick rate and the tick rate plus
    // the box's 16 a second, depending on how evenly the network delivers the box's frames.
    for (fps, range) in [(30, 24..=47), (60, 48..=77)] {
        context.apply(|s| {
            s["look"]["smoothing"] = json!(0.95);
            s["look"]["fps"] = json!(fps);
        })?;
        context.sync_box.show(solid([0; 3]));
        std::thread::sleep(Duration::from_millis(3000));
        context.sync_box.show(solid([255; 3]));
        std::thread::sleep(Duration::from_millis(100));
        let from = Instant::now();
        // Count over two seconds, as Wi-Fi delivers in bursts, and keep turning the picture around: it would settle
        // within the second otherwise, and settled pictures are not resent.
        for level in [255, 0, 255, 0] {
            context.sync_box.show(solid([level; 3]));
            std::thread::sleep(Duration::from_millis(500));
        }
        let frames = context.wled.frames_since(0, from).len() / 2;
        context.report.check(
            20,
            &format!("{fps} frames a second while moving"),
            range.contains(&frames),
            frames,
        );
    }
    Ok(())
}

fn reaction_boost(context: &mut Context) -> Res<()> {
    context.apply(|s| s["look"]["boost"] = json!(1.0))?;
    context.sync_box.send_for(&solid([100; 3]), 8, BOX_PACE);
    let change = Instant::now();
    context.sync_box.send_for(&solid([150; 3]), 4, BOX_PACE);
    std::thread::sleep(Duration::from_millis(200));
    let values = reds(context, change);
    // at 40 % the box is heading for 150 + 1.5 * 50
    let peak = values.iter().copied().max().unwrap_or(0);
    let back = values.last() == Some(&150);
    context.report.check(
        20,
        "Reaction boost overshoots to the target",
        peak == 225 && back,
        format!("{values:?}"),
    );
    Ok(())
}

fn time_filters(context: &mut Context) -> Res<()> {
    context.apply(|s| s["look"]["motion"] = json!(100))?;
    let from = Instant::now();
    for n in 0..20 {
        context.sync_box.send_for(
            &solid([if n % 2 == 0 { 0 } else { 200 }; 3]),
            1,
            Duration::from_millis(100),
        );
    }
    let between = reds(context, from).iter().filter(|&&v| (30..=170).contains(&v)).count();
    context
        .report
        .check(21, "Motion smoothing slides between pictures", between >= 5, between);

    let adaptive = step(
        context,
        &json!({ "adaptive": 100 }),
        100,
        112,
        Duration::from_millis(1500),
    )?;
    let first = adaptive.first().copied().unwrap_or(112);
    context.report.check(
        21,
        "adaptive smoothing eases small changes",
        first < 108,
        format!("{adaptive:?}"),
    );

    let snapped = step(
        context,
        &json!({ "smoothing": 0.9, "snapCuts": true }),
        0,
        255,
        Duration::from_millis(400),
    )?;
    context.report.check(
        21,
        "a cut is shown at once",
        snapped.first() == Some(&255),
        format!("{snapped:?}"),
    );
    Ok(())
}

fn predict(context: &mut Context) -> Res<()> {
    for (on, label) in [
        (false, "without Predict it holds"),
        (true, "Predict carries on between packets"),
    ] {
        context.apply(|s| s["look"]["predict"] = json!(on))?;
        context
            .sync_box
            .send_for(&solid([100; 3]), 40, Duration::from_millis(38));
        let change = Instant::now();
        context.sync_box.send(&solid([150; 3]));
        std::thread::sleep(Duration::from_millis(300));
        let values = reds(context, change);
        let beyond = values.iter().any(|&v| v > 155);
        context.report.check(21, label, beyond == on, format!("{values:?}"));
    }
    Ok(())
}

fn finishing(context: &mut Context) -> Res<()> {
    let shown = |context: &Context, look: Value, level: u8| -> Res<Option<u8>> {
        context.apply(|s| {
            for key in ["blackCut", "deadband", "dither"] {
                if let Some(value) = look.get(key) {
                    s["look"][key] = value.clone();
                }
            }
        })?;
        // new settings start the finishing stage afresh, which takes whatever it is shown as it is: let that happen
        // to the picture from before, or a small step from it is not held back
        std::thread::sleep(Duration::from_millis(300));
        context.sync_box.show(solid([level; 3]));
        std::thread::sleep(Duration::from_millis(400));
        Ok(context.wled.latest(0).and_then(|f| f.data.first().copied()))
    };
    let dark = shown(context, json!({ "blackCut": 10 }), 5)?;
    context
        .report
        .check(22, "near black is cut off", dark == Some(0), format!("{dark:?}"));
    let lit = shown(context, json!({ "blackCut": 10 }), 40)?;
    context
        .report
        .check(22, "brighter is kept", lit == Some(40), format!("{lit:?}"));
    shown(context, json!({ "deadband": 3 }), 100)?;
    let held = shown(context, json!({ "deadband": 3 }), 102)?;
    context.report.check(
        22,
        "a small change is held back",
        held == Some(100),
        format!("{held:?}"),
    );
    let moved = shown(context, json!({ "deadband": 3 }), 120)?;
    context.report.check(
        22,
        "a larger one gets through",
        moved == Some(120),
        format!("{moved:?}"),
    );
    let dithered = shown(context, json!({ "dither": true }), 90)?;
    context.report.check(
        22,
        "a still picture is exact with dither",
        dithered == Some(90),
        format!("{dithered:?}"),
    );
    Ok(())
}

fn fades_and_limits(context: &mut Context) -> Res<()> {
    let limited = step(
        context,
        &json!({ "flashLimit": 100 }),
        0,
        255,
        Duration::from_millis(1800),
    )?;
    let early = limited.get(3).copied().unwrap_or(255);
    let last = limited.last().copied().unwrap_or(0);
    let ok = early < 100 && last == 255 && rising(&limited);
    context
        .report
        .check(22, "flashes are limited", ok, format!("early {early}, last {last}"));

    context.apply(|s| s["look"]["fadeMs"] = json!(1000))?;
    context.board.preview(&json!({ "relay": { "enabled": false } }))?;
    std::thread::sleep(Duration::from_millis(2000));
    context.sync_box.show(solid([200; 3]));
    let start = Instant::now();
    context.board.preview(&json!({ "relay": { "enabled": true } }))?;
    std::thread::sleep(Duration::from_millis(2000));
    let fading = reds(context, start);
    let ok = fading.first().is_some_and(|&v| v < 60) && fading.last() == Some(&200) && rising(&fading);
    context.report.check(
        22,
        "fades in",
        ok,
        format!("{:?}", fading.iter().step_by(6).collect::<Vec<_>>()),
    );
    let stop = Instant::now();
    context.board.preview(&json!({ "relay": { "enabled": false } }))?;
    let back = context
        .wled
        .wait_post(stop, Duration::from_secs(4), |p| p["live"] == false);
    let out = reds(context, stop);
    let ok = back.is_some() && out.last().is_some_and(|&v| v < 30);
    context
        .report
        .check(22, "fades out before handing back", ok, format!("{:?}", out.last()));
    Ok(())
}
