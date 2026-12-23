//! The web server: every request goes to the shared web API (`fwb_app::api`).

use std::io::{BufWriter, Read, Write as _};
use std::sync::Arc;

use esp_idf_svc::http::Method;
use esp_idf_svc::http::server::{Configuration, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::io::{EspIOError, Write};
use esp_idf_svc::sys;
use fwb_app::api::{self, After, Body, Response, Server, Source};

use crate::{Board, Res, lock};

/// The reply body as a standard writer.
struct Outgoing<'a, W: Write>(&'a mut W);

impl<W: Write> std::io::Write for Outgoing<'_, W>
where
    W::Error: std::error::Error + Send + Sync + 'static,
{
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.write_all(data).map_err(std::io::Error::other)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The request body as a standard reader (for the firmware upload).
struct Incoming<'a, 'b, 'c>(&'a mut Request<&'b mut EspHttpConnection<'c>>);

impl Read for Incoming<'_, '_, '_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buffer).map_err(|error| {
            if timed_out(error) {
                std::io::ErrorKind::TimedOut.into() // the upload waits and tries again
            } else {
                std::io::Error::other(error)
            }
        })
    }
}

/// Nothing arrived within the server's own few seconds; more may still come.
fn timed_out(error: EspIOError) -> bool {
    error.0.code() == sys::HTTPD_SOCK_ERR_TIMEOUT
}

const fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        _ => "Internal Server Error",
    }
}

fn reply(request: Request<&mut EspHttpConnection<'_>>, response: &Response) -> Result<(), EspIOError> {
    let mut headers: Vec<(&str, &str)> = response
        .headers
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    if let Some(content_type) = response.body.content_type() {
        headers.push(("Content-Type", content_type));
    }
    let mut out = request.into_response(response.status, Some(reason(response.status)), &headers)?;
    match &response.body {
        Body::Empty => {}
        // written as it is made, in pieces: a second copy of a settings reply as text is memory the board needs
        Body::Json(value) => {
            let mut pieces = BufWriter::with_capacity(1024, Outgoing(&mut out));
            if let Err(error) = serde_json::to_writer(&mut pieces, value)
                .map_err(std::io::Error::from)
                .and_then(|()| pieces.flush())
            {
                log::warn!("sending a reply: {error}");
            }
        }
        body => out.write_all(&body.bytes())?,
    }
    Ok(())
}

fn handle(
    board: &Board,
    method: api::Method,
    mut request: Request<&mut EspHttpConnection<'_>>,
) -> Result<(), EspIOError> {
    let uri = request.uri().to_owned();
    let (path, query) = uri.split_once('?').unwrap_or((uri.as_str(), ""));
    let header = |name: &str| request.header(name).map(str::to_owned);
    let content_type = header("Content-Type");
    let password = header("X-Fwb-Password");
    let update_password = header("X-Update-Password");
    let if_none_match = header("If-None-Match");
    let from_page = header("X-Fwb-Page").is_some();
    let (host, origin) = (header("Host"), header("Origin"));
    let source = Source {
        host: host.as_deref(),
        origin: origin.as_deref(),
    };
    let length: usize = header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let upload = method == api::Method::Post && path == "/api/ota";

    let mut body = Vec::new();
    if !upload && method == api::Method::Post {
        // a larger body is refused by the API; this much is enough to tell
        let wanted = length.min(api::MAX_BODY + 1);
        let mut buffer = [0; 512];
        let mut stalls = 0;
        while body.len() < wanted {
            match request.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    body.extend_from_slice(buffer.get(..n).unwrap_or_default());
                    stalls = 0;
                }
                Err(error) if timed_out(error) && stalls < 10 => stalls += 1,
                Err(error) => return Err(error),
            }
        }
    }

    let device = board.device();
    let now_ms = board.millis();
    let response = {
        let mut app = lock(&board.app);
        let mut server = Server {
            app: &mut app,
            relay: &board.relay,
            network: &board.network,
            firmware: &board.firmware,
            online: &board.online,
            device: &device,
        };
        if upload {
            let password = update_password.as_deref();
            server.update(source, password, length, now_ms, &mut Incoming(&mut request))
        } else {
            server.handle(&api::Request {
                method,
                path,
                query,
                content_type: content_type.as_deref(),
                password: password.as_deref(),
                if_none_match: if_none_match.as_deref(),
                from_page,
                body: &body,
                now_ms,
                source,
            })
        }
    };
    let sent = reply(request, &response);
    if response.after == After::Restart {
        board.request_restart();
    }
    sent
}

pub(crate) fn serve(board: &Arc<Board>) -> Res<EspHttpServer<'static>> {
    let mut server = EspHttpServer::new(&Configuration {
        stack_size: 12_288,
        uri_match_wildcard: true,
        max_open_sockets: 4,
        lru_purge_enable: true,
        max_resp_headers: 8,
        ..Configuration::default()
    })?;
    for (method, ours) in [(Method::Get, api::Method::Get), (Method::Post, api::Method::Post)] {
        let board = Arc::clone(board);
        server.fn_handler::<EspIOError, _>("/*", method, move |request| handle(&board, ours, request))?;
    }
    Ok(server)
}
