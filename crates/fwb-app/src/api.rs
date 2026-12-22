//! The web API's settings routes, whatever serves them (`src/webserver.cpp`). Status codes and messages are part of the
//! compatibility contract.

use serde_json::{Value, json};

use crate::state::App;
use crate::store::Store;

/// Largest request body that is read.
pub const MAX_BODY: usize = 16_384;

/// The request method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
}

/// One request, as the server received it.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// GET or POST.
    pub method: Method,
    /// Without the query string.
    pub path: &'a str,
    /// The `Content-Type` header.
    pub content_type: Option<&'a str>,
    /// The `X-Fwb-Password` header.
    pub password: Option<&'a str>,
    /// The body.
    pub body: &'a [u8],
    /// Milliseconds since start.
    pub now_ms: u64,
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

/// The answer.
#[derive(Clone, Debug)]
pub struct Response {
    /// HTTP status.
    pub status: u16,
    /// Sent as JSON.
    pub body: Value,
    /// Then this.
    pub after: After,
}

/// Facts about the board that are not settings.
#[derive(Clone, Debug)]
pub struct Device {
    /// The firmware version.
    pub version: String,
    /// The board's id.
    pub id: String,
}

fn ok(body: Value) -> Response {
    Response {
        status: 200,
        body,
        after: After::Nothing,
    }
}

fn error(status: u16, message: impl Into<String>) -> Response {
    Response {
        status,
        body: json!({ "error": message.into() }),
        after: After::Nothing,
    }
}

fn done() -> Response {
    ok(json!({ "ok": true }))
}

/// The JSON body of a POST (empty: an empty object). Refusing other content types blocks cross-site form posts.
fn body(request: &Request<'_>) -> Result<Value, Response> {
    if !request.content_type.is_some_and(|t| t.contains("application/json")) {
        return Err(error(400, "Content-Type must be application/json"));
    }
    if request.body.is_empty() {
        return Ok(json!({}));
    }
    if request.body.len() > MAX_BODY {
        return Err(error(400, "Request too large"));
    }
    serde_json::from_slice(request.body).map_err(|_| error(400, "Invalid JSON"))
}

/// A POST that changes something: JSON, and the page password when one is set (header, or `auth` in the body).
fn protected<S: Store>(app: &mut App<S>, request: &Request<'_>) -> Result<Value, Response> {
    let doc = body(request)?;
    let given = request
        .password
        .or_else(|| doc.get("auth").and_then(Value::as_str))
        .unwrap_or_default();
    app.authorise(given, request.now_ms).map_err(|message| Response {
        status: 401,
        body: json!({ "error": message, "auth": true }),
        after: After::Nothing,
    })?;
    Ok(doc)
}

fn flag(doc: &Value, key: &str) -> bool {
    doc.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn whole(doc: &Value, key: &str, missing: i64) -> i64 {
    doc.get(key).and_then(Value::as_i64).unwrap_or(missing)
}

fn text<'a>(doc: &'a Value, key: &str) -> &'a str {
    doc.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The answer to a change: the configuration, or why not.
fn config_or<S: Store>(app: &App<S>, outcome: Result<(), String>) -> Response {
    match outcome {
        Ok(()) => ok(app.config()),
        Err(message) => error(400, message),
    }
}

fn status<S: Store>(app: &App<S>, device: &Device) -> Value {
    let live = app.live();
    json!({
        "ver": device.version,
        "id": device.id,
        "enabled": live.enabled,
        "https": false,
        "features": { "phoneCal": false },
    })
}

fn get<S: Store>(app: &App<S>, device: &Device, path: &str) -> Option<Response> {
    match path {
        "/api/config" => Some(ok(app.config())),
        "/api/status" => Some(ok(status(app, device))),
        _ => None,
    }
}

fn post<S: Store>(app: &mut App<S>, request: &Request<'_>) -> Option<Result<Response, Response>> {
    let now = request.now_ms;
    let answer =
        match request.path {
            "/api/config" => protected(app, request).map(|doc| {
                if flag(&doc, "revert") {
                    app.revert();
                    return ok(app.config());
                }
                let outcome = if flag(&doc, "preview") {
                    app.preview(&doc)
                } else {
                    app.save_from_page(&doc, now)
                };
                config_or(app, outcome)
            }),
            "/api/export" => protected(app, request).map(|doc| ok(app.export(flag(&doc, "secrets")))),
            "/api/import" => protected(app, request).map(|doc| {
                let outcome = app.import(&doc, now);
                config_or(app, outcome)
            }),
            "/api/targets" => protected(app, request).map(|doc| {
                let outcome = match text(&doc, "action") {
                    "add" => app.add_target(),
                    "remove" => app.remove_target(whole(&doc, "index", -1)),
                    _ => Err("action must be add or remove".to_owned()),
                };
                config_or(app, outcome)
            }),
            // changes nothing, so no password
            "/api/usage" => body(request).map(|doc| match app.usage(whole(&doc, "target", 0), &doc) {
                Ok((zones, leds)) => {
                    let zones: Vec<Value> = zones.iter().map(|&z| crate::view::rounded(z, 10.0)).collect();
                    ok(json!({ "leds": leds, "zones": zones }))
                }
                Err(message) => error(400, message),
            }),
            // asks for the current password itself
            "/api/pagepass" => body(request).map(|doc| {
                match app.set_page_password(text(&doc, "current"), text(&doc, "password"), now) {
                    Ok(()) => done(),
                    Err(message) => error(403, message),
                }
            }),
            "/api/reboot" => protected(app, request).map(|_| Response {
                after: After::Restart,
                ..done()
            }),
            "/api/reset" => protected(app, request).map(|_| {
                app.factory_reset();
                Response {
                    after: After::Restart,
                    ..done()
                }
            }),
            _ => return None,
        };
    Some(answer)
}

/// Answers a settings request.
#[must_use]
pub fn handle<S: Store>(app: &mut App<S>, device: &Device, request: &Request<'_>) -> Response {
    let answer = match request.method {
        Method::Get => get(app, device, request.path).map(Ok),
        Method::Post => post(app, request),
    };
    match answer {
        Some(Ok(response) | Err(response)) => response,
        None => error(404, "Not found"),
    }
}
