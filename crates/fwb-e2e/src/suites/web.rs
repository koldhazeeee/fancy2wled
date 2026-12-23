//! Pages, read-only API routes and the rules for requests. Nothing is changed.

use serde_json::json;

use crate::{Context, Res};

pub(crate) fn run(context: &mut Context) -> Res<()> {
    pages(context)?;
    read_only(context)?;
    other_reads(context)?;
    request_rules(context)
}

fn pages(context: &mut Context) -> Res<()> {
    for (path, kind) in [("/", "text/html"), ("/style.css", "text/css")] {
        let page = context.board.get(path)?;
        let report = &mut context.report;
        report.check(29, &format!("GET {path}"), page.status == 200, page.status);
        let content_type = page.header("content-type").unwrap_or_default().to_owned();
        report.check(
            29,
            &format!("{path} type"),
            content_type.starts_with(kind),
            &content_type,
        );
        let gzip = page.header("content-encoding") == Some("gzip") && page.body.starts_with(&[0x1F, 0x8B]);
        report.check(29, &format!("{path} is sent compressed"), gzip, "not gzip");
        let tag = page.header("etag").unwrap_or_default().to_owned();
        report.check(29, &format!("{path} has an ETag"), !tag.is_empty(), "none");
        let again = context.board.get_with(path, &[("If-None-Match", &tag)])?;
        context.report.check(
            29,
            &format!("{path} unchanged is a 304"),
            again.status == 304,
            again.status,
        );
    }
    let favicon = context.board.get("/favicon.ico")?;
    context
        .report
        .check(29, "favicon is empty", favicon.status == 204, favicon.status);
    for path in ["/nothing-here", "/calibrate", "/screen", "/analysis.js", "/api/screen"] {
        let status = context.board.get(path)?.status;
        context
            .report
            .check(29, &format!("{path} is not found"), status == 404, status);
    }
    Ok(())
}

fn read_only(context: &mut Context) -> Res<()> {
    let status = context.board.status()?;
    for key in [
        "ver",
        "mode",
        "ssid",
        "ip",
        "hostname",
        "id",
        "rssi",
        "channel",
        "uptime",
        "state",
        "enabled",
        "https",
        "heap",
        "heapMin",
        "heapBig",
        "stackLoop",
        "reset",
        "mqtt",
        "box",
        "features",
        "targets",
        "wled",
    ] {
        context
            .report
            .check(30, &format!("status has {key}"), status.get(key).is_some(), "missing");
    }
    context
        .report
        .check(30, "status mode", status["mode"] == "sta", &status["mode"]);
    context.report.check(
        30,
        "no phone calibration",
        status["features"]["phoneCal"] == false,
        &status["features"],
    );
    context.report.check(
        40,
        "reset reason is named",
        status["reset"]["reason"].is_string(),
        &status["reset"],
    );

    let summary = context.board.get_json("/api/ha")?;
    context.report.check(
        30,
        "ha summary",
        summary["api"] == 1 && summary["model"] == "AtomS3 Lite",
        &summary,
    );
    context
        .report
        .check(30, "ha summary id", summary["id"] == status["id"], &summary["id"]);

    Ok(())
}

fn other_reads(context: &mut Context) -> Res<()> {
    let diag = context.board.get("/api/diag")?;
    let body = diag.json();
    context.report.check(
        2,
        "diagnostics file",
        body["format"] == "fancy2wled-diagnostics",
        &body["format"],
    );
    let attached = diag
        .header("content-disposition")
        .is_some_and(|v| v.contains("attachment"));
    context
        .report
        .check(2, "diagnostics is a download", attached, "no attachment header");

    let zones = context.board.get_json("/api/zones")?;
    context.report.check(
        30,
        "zones",
        zones.get("zones").is_some() && zones.get("age").is_some(),
        &zones,
    );
    let leds = context.board.get_json("/api/leds")?;
    context
        .report
        .check(30, "live lights", leds["targets"].is_array(), &leds);

    let ota = context.board.get_json("/api/ota")?;
    for key in [
        "enabled",
        "passSet",
        "version",
        "slot",
        "imageState",
        "maxBytes",
        "rolledBack",
        "busy",
    ] {
        context
            .report
            .check(39, &format!("update info has {key}"), ota.get(key).is_some(), "missing");
    }
    // nothing is asked of the internet here: that needs a real release
    let releases = context.board.get_json("/api/update")?;
    for key in [
        "supported",
        "auto",
        "current",
        "available",
        "state",
        "checkedAgoS",
        "error",
    ] {
        context.report.check(
            39,
            &format!("release info has {key}"),
            releases.get(key).is_some(),
            &releases,
        );
    }
    context.report.check(
        39,
        "no regular check unless asked for",
        releases["auto"] == false && releases["state"] == "idle",
        &releases,
    );
    let scan = context.board.get_json("/api/wifi/scan")?;
    context
        .report
        .check(37, "Wi-Fi scan", scan["networks"].is_array(), &scan);
    let wleds = context.board.get_json("/api/wled/discover")?;
    context
        .report
        .check(34, "WLED discovery", wleds["devices"].is_array(), &wleds);
    // the C++ firmware answers these to anyone: only the Rust one is asked to refuse them
    let version = context.board.status()?["ver"].as_str().unwrap_or_default().to_owned();
    if !version.starts_with("0.5") {
        for path in ["/api/wifi/scan", "/api/wled/discover", "/api/govee/discover"] {
            let bare = context.board.get(path)?;
            context.report.check(
                33,
                &format!("{path} is refused to another page"),
                bare.status == 403,
                bare.status,
            );
        }
    }
    Ok(())
}

fn request_rules(context: &mut Context) -> Res<()> {
    let form = context
        .board
        .post_raw("/api/config", &[("Content-Type", "text/plain")], b"{}")?;
    let refused = form.status == 400 && form.error() == "Content-Type must be application/json";
    context
        .report
        .check(33, "a form post is refused", refused, form.error());
    let broken = context
        .board
        .post_raw("/api/config", &[("Content-Type", "application/json")], b"{nope")?;
    context.report.check(
        33,
        "broken JSON",
        broken.status == 400 && broken.error() == "Invalid JSON",
        broken.error(),
    );
    let large = vec![b' '; 17_000];
    let large = context
        .board
        .post_raw("/api/config", &[("Content-Type", "application/json")], &large);
    // the relay may close the connection before the whole request has arrived
    if let Ok(large) = large {
        context.report.check(
            33,
            "a huge request",
            large.error() == "Request too large",
            large.error(),
        );
    }
    let wifi = context.board.post("/api/wifi", &json!({ "ssid": "x", "pass": "" }))?;
    context.report.check(
        37,
        "Wi-Fi cannot be changed from the network",
        wifi.status == 403,
        wifi.status,
    );

    let ota = context.board.get_json("/api/ota")?;
    let upload = context
        .board
        .post_raw("/api/ota", &[("X-Update-Password", "wrong-password-e2e")], &[0; 200])?;
    let wanted = if ota["enabled"] == true { 401 } else { 403 };
    context.report.check(
        39,
        "an upload with a wrong password",
        upload.status == wanted,
        upload.status,
    );
    Ok(())
}
