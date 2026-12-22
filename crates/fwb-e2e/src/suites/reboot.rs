//! A restart: the lights are handed back first, the preview is gone and the saved settings are intact.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::sim::sync_box::solid;
use crate::sim::wait_for;
use crate::state::settings_only;
use crate::{Context, Res};

pub(crate) fn run(context: &mut Context) -> Res<()> {
    context.wled.set_state(false, 70);
    let start = Instant::now();
    context.apply(|_| {})?;
    context.sync_box.show(solid([60; 3]));
    // wait until the relay has read the stand-in's state: that is what it hands back before restarting
    let taken = context
        .wled
        .wait_post(start, Duration::from_secs(10), |p| p["on"] == true)
        .is_some();
    let streaming = taken && context.wled.next_frame(0, start, Duration::from_secs(5)).is_some();
    context
        .report
        .check(26, "streaming before the restart", streaming, "no frames");
    if let Some(low) = context.board.status()?["heapMin"].as_u64() {
        println!("  lowest free memory before the restart: {} KB", low / 1024);
    }
    let restart = Instant::now();
    context.board.post_ok("/api/reboot", &json!({}))?;
    let back = context
        .wled
        .wait_post(restart, Duration::from_secs(8), |p| p["live"] == false);
    let want = json!({ "live": false, "on": false, "bri": 70 });
    context.report.check(
        26,
        "handed back before restarting",
        back.as_ref() == Some(&want),
        format!("{back:?}"),
    );
    context.sync_box.silence();
    std::thread::sleep(Duration::from_secs(4));
    let returned = wait_for(Duration::from_secs(60), || context.board.status().is_ok());
    context
        .report
        .check(40, "comes back after a restart", returned, "no answer");
    let status = context.board.status()?;
    let fresh = status["uptime"].as_u64().is_some_and(|s| s < 60) && status["reset"]["reason"] == "software restart";
    context
        .report
        .check(40, "restart is the named reason", fresh, &status["reset"]);
    let same = settings_only(&context.board.config()?) == settings_only(&context.original);
    context.report.check(
        40,
        "saved settings survive, the preview does not",
        same,
        "settings differ",
    );
    Ok(())
}
