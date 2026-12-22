//! What is written to flash: export and import, adding and removing targets, a stored calibration, the page password.
//! The board's own settings are put back after the run.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sim::sync_box::distinct;
use crate::sim::wait_for;
use crate::state::settings_only;
use crate::{Context, Res, wled_target};

const PASSWORD: &str = "fwb-e2e-password";

pub(crate) fn run(context: &mut Context) -> Res<()> {
    // saving while a preview is on would save the preview too
    context.board.revert()?;
    export_import(context)?;
    targets(context)?;
    calibration(context)?;
    save_keeps_the_preview_apart(context)?;
    page_password(context)
}

/// A save made while a preview is open writes what it asks for and nothing else. The C++ firmware saved the preview
/// too, so this is only asked of later versions.
fn save_keeps_the_preview_apart(context: &mut Context) -> Res<()> {
    let version = context.board.status()?["ver"].as_str().unwrap_or_default().to_owned();
    if version.starts_with("0.5") {
        println!("  the C++ firmware saves the preview along with a save: not checked");
        return Ok(());
    }
    let config = context.board.config()?;
    let before = config["look"]["vibrance"].clone();
    let other = if before == 33 { 34 } else { 33 };
    context.board.preview(&json!({ "look": { "vibrance": other } }))?;
    let enabled = &config["relay"]["enabled"];
    context
        .board
        .post_ok("/api/config", &json!({ "relay": { "enabled": enabled } }))?;
    let shown = context.board.config()?["look"]["vibrance"].clone();
    context
        .report
        .check(31, "a save leaves the preview shown", shown == other, &shown);
    context.board.revert()?;
    let kept = context.board.config()?["look"]["vibrance"].clone();
    context.report.check(31, "and does not save it", kept == before, &kept);
    Ok(())
}

fn export(context: &Context, secrets: bool) -> Res<Value> {
    context.board.post_ok("/api/export", &json!({ "secrets": secrets }))
}

fn export_import(context: &mut Context) -> Res<()> {
    let file = export(context, false)?;
    let report = &mut context.report;
    report.check(
        32,
        "export format",
        file["format"] == "fancy2wled-config" && file["version"] == 2,
        &file["version"],
    );
    let config = &file["config"];
    let clean = config.get("ota").is_none() && config["mqtt"].get("passSet").is_none() && config.get("wled").is_none();
    report.check(32, "export leaves out what stays on the board", clean, "extra keys");
    report.check(
        32,
        "export has no MQTT password",
        config["mqtt"].get("pass").is_none(),
        "password present",
    );
    report.check(32, "export lists tables", file["tables"].is_array(), &file["tables"]);
    let with_secrets = export(context, true)?;
    let has = with_secrets["config"]["mqtt"].get("pass").is_some();
    let set = context.board.config()?["mqtt"]["passSet"] == true;
    context.report.check(
        32,
        "export with secrets adds the password",
        has == set,
        "password missing or extra",
    );

    let mut changed = file.clone();
    changed["config"]["look"]["vibrance"] = json!(17);
    context.board.post_ok("/api/import", &changed)?;
    let got = context.board.config()?["look"]["vibrance"].clone();
    context.report.check(32, "import version 2", got == 17, &got);
    context.board.post_ok("/api/import", &file)?;
    let back = settings_only(&context.board.config()?) == settings_only(&context.original);
    context
        .report
        .check(32, "importing the export restores everything", back, "settings differ");

    let old = json!({ "format": "fancy2wled-config", "version": 1,
                      "config": { "look": { "vibrance": 23 }, "name": "Imported" } });
    context.board.post_ok("/api/import", &old)?;
    let config = context.board.config()?;
    let ok = config["look"]["vibrance"] == 23 && config["targets"][0]["name"] == "Imported";
    context
        .report
        .check(32, "import version 1", ok, &config["look"]["vibrance"]);
    context.board.post_ok("/api/import", &file)?;

    for (body, message) in [
        (json!({ "format": "other" }), "This is not a Fancy2WLED config file."),
        (
            json!({ "format": "fancy2wled-config" }),
            "This config file has no version number.",
        ),
        (
            json!({ "format": "fancy2wled-config", "version": 3 }),
            "This config file was made by a newer version of Fancy2WLED. Update this board first.",
        ),
        (
            json!({ "format": "fancy2wled-config", "version": 2 }),
            "The config file has no settings in it.",
        ),
    ] {
        let reply = context.board.post("/api/import", &body)?;
        context.report.check(
            32,
            &format!("import refused: {message}"),
            reply.error() == message,
            reply.error(),
        );
    }
    Ok(())
}

fn target_count(context: &Context) -> Res<usize> {
    Ok(context.board.config()?["targets"].as_array().map_or(0, Vec::len))
}

fn targets(context: &mut Context) -> Res<()> {
    let start = target_count(context)?;
    if start == 4 {
        let full = context.board.post("/api/targets", &json!({ "action": "add" }))?;
        let ok = full.error() == "There can be at most 4 targets";
        context.report.check(11, "no fifth target", ok, full.error());
        context
            .board
            .post_ok("/api/targets", &json!({ "action": "remove", "index": 3 }))?;
    }
    let count = target_count(context)?;
    context.board.post_ok("/api/targets", &json!({ "action": "add" }))?;
    let added = context.board.config()?["targets"][count]["name"].clone();
    let name = format!("Target {}", count + 1);
    context.report.check(11, "add a target", added == name.as_str(), &added);
    context
        .board
        .post_ok("/api/targets", &json!({ "action": "remove", "index": count }))?;
    context
        .report
        .check(11, "remove a target", target_count(context)? == count, "count differs");
    let missing = context
        .board
        .post("/api/targets", &json!({ "action": "remove", "index": 9 }))?;
    let want = if count > 1 {
        "There is no target 10"
    } else {
        "At least one target is needed"
    };
    context
        .report
        .check(11, "remove a missing target", missing.error() == want, missing.error());
    let bad = context.board.post("/api/targets", &json!({ "action": "x" }))?;
    context.report.check(
        11,
        "unknown action",
        bad.error() == "action must be add or remove",
        bad.error(),
    );
    Ok(())
}

/// A stored calibration, on a target of its own that is removed again (which also erases its table).
fn calibration(context: &mut Context) -> Res<()> {
    let count = target_count(context)?;
    let index = if count == 4 { 3 } else { count };
    if count == 4 {
        context
            .board
            .post_ok("/api/targets", &json!({ "action": "remove", "index": 3 }))?;
    }
    context.board.post_ok("/api/targets", &json!({ "action": "add" }))?;
    // every LED follows one zone: LED i follows zone 23 - i
    let hex = (0..24_u8).rev().fold(String::new(), |mut hex, zone| {
        let _ = write!(hex, "{zone:02x}{zone:02x}0000");
        hex
    });
    let mut file = export(context, false)?;
    let mut target = wled_target(context.board.own_ip, "E2E table", 0, 24);
    target["layout"]["type"] = json!("table");
    file["config"]["targets"][index] = target;
    if let Some(tables) = file["tables"].as_array_mut() {
        tables.push(json!({ "target": index, "start": 0, "count": 24, "hex": hex }));
    }
    context.board.post_ok("/api/import", &file)?;
    let stored = context.board.config()?["targets"][index]["layout"].clone();
    let ok = stored["type"] == "table" && stored["hasTable"] == true;
    context.report.check(16, "a calibration can be imported", ok, &stored);
    let again = export(context, false)?;
    let kept = again["tables"]
        .as_array()
        .is_some_and(|t| t.iter().any(|t| t["hex"] == hex.as_str()));
    context.report.check(16, "and is exported again", kept, "table missing");

    if context.lights {
        follows_the_calibration(context, index)?;
    }

    context
        .board
        .post_ok("/api/targets", &json!({ "action": "remove", "index": index }))?;
    let reply = context.board.post(
        "/api/config",
        &json!({ "preview": true, "layout": { "type": "table" }, "target": 1,
                                                          "wled": { "count": 999 } }),
    )?;
    let ok = reply.status == 400;
    context
        .report
        .check(16, "no table for a changed count", ok, reply.error());
    context.board.revert()?;
    Ok(())
}

/// Previews only the target with the calibration, so the other lights are left alone while it runs.
fn follows_the_calibration(context: &mut Context, index: usize) -> Res<()> {
    let ip = context.board.own_ip;
    let mut preview = crate::neutral(ip);
    let mut targets: Vec<Value> = (0..index).map(|_| json!({ "enabled": false })).collect();
    targets.push(wled_target(ip, "E2E table", 0, 24));
    preview["targets"] = json!(targets);
    preview["targets"][index]["layout"]["type"] = json!("table");
    let start = Instant::now();
    context.board.preview(&preview)?;
    let zones = distinct();
    context.sync_box.show(zones);
    let want: Vec<u8> = zones.iter().rev().flatten().copied().collect();
    // the stream starts with the picture the relay still holds, so the calibrated one is waited for
    let latest = || {
        context
            .wled
            .frames_since(0, start)
            .pop()
            .map_or_else(Vec::new, |f| f.data)
    };
    let follows = wait_for(Duration::from_secs(4), || latest() == want);
    context.report.check(
        16,
        "LEDs follow the calibration",
        follows,
        format!("{} bytes", latest().len()),
    );
    context.sync_box.silence();
    context.board.revert()
}

fn page_password(context: &mut Context) -> Res<()> {
    if context.board.config()?["security"]["pagePass"] == true {
        println!("  the page already has a password: its tests are skipped");
        return Ok(());
    }
    let short = context
        .board
        .post("/api/pagepass", &json!({ "current": "", "password": "short" }))?;
    let ok = short.status == 403
        && short
            .error()
            .starts_with("The page password must be 8 to 64 characters");
    context
        .report
        .check(33, "a short password is refused", ok, short.error());
    context
        .board
        .post_ok("/api/pagepass", &json!({ "current": "", "password": PASSWORD }))?;
    let outcome = password_checks(context);
    let removed = context
        .board
        .post("/api/pagepass", &json!({ "current": PASSWORD, "password": "" }))?;
    context
        .report
        .check(33, "the password is removed", removed.status == 200, removed.error());
    outcome
}

fn password_checks(context: &mut Context) -> Res<()> {
    let change = json!({ "preview": true, "look": { "vibrance": 5 } });
    let body = serde_json::to_vec(&change)?;
    let json_type = ("Content-Type", "application/json");
    let none = context.board.post("/api/config", &change)?;
    let ok = none.status == 401 && none.json()["auth"] == true;
    context.report.check(33, "a change needs the password", ok, none.status);
    let header = context
        .board
        .post_raw("/api/config", &[json_type, ("X-Fwb-Password", PASSWORD)], &body)?;
    context
        .report
        .check(33, "password in the header", header.status == 200, header.error());
    let mut inside = change.clone();
    inside["auth"] = json!(PASSWORD);
    let inside = context.board.post("/api/config", &inside)?;
    context
        .report
        .check(33, "password in the body", inside.status == 200, inside.error());
    let open = context.board.post("/api/usage", &json!({ "target": 0 }))?;
    context.report.check(
        33,
        "reading the picture map needs none",
        open.status == 200,
        open.status,
    );
    let config = context.board.config()?;
    let hidden = !config.to_string().contains(PASSWORD) && config["security"]["pagePass"] == true;
    context
        .report
        .check(33, "the password is never sent back", hidden, "visible");

    let wrong = [json_type, ("X-Fwb-Password", "wrong-password")];
    let mut last = String::new();
    for _ in 0..5 {
        last = context.board.post_raw("/api/config", &wrong, &body)?.error();
    }
    let locked = "Too many wrong passwords. Wait a minute and try again.";
    context
        .report
        .check(33, "five wrong passwords lock it", last == locked, &last);
    let right = context
        .board
        .post_raw("/api/config", &[json_type, ("X-Fwb-Password", PASSWORD)], &body)?;
    context
        .report
        .check(33, "even the right one waits", right.error() == locked, right.error());
    println!("  waiting out the one-minute lock");
    std::thread::sleep(Duration::from_secs(62));
    let after = context
        .board
        .post_raw("/api/config", &[json_type, ("X-Fwb-Password", PASSWORD)], &body)?;
    context
        .report
        .check(33, "then it works again", after.status == 200, after.error());
    context.board.post_raw(
        "/api/config",
        &[json_type, ("X-Fwb-Password", PASSWORD)],
        br#"{"revert":true}"#,
    )?;
    Ok(())
}
