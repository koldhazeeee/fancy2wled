//! The relay under test, spoken to through its web API.

use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use serde_json::{Value, json};

use crate::Res;

pub(crate) struct Reply {
    pub(crate) status: u16,
    headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Reply {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The `error` text of a refused request.
    pub(crate) fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or_default().to_owned()
    }
}

pub(crate) struct Board {
    agent: ureq::Agent,
    base: String,
    pub(crate) ip: Ipv4Addr,
    /// This computer's address on the board's network: where the board is told to find the stand-ins.
    pub(crate) own_ip: Ipv4Addr,
}

impl Board {
    /// `address` is a name or address, with `:port` when the relay is not on port 80 (the PC server).
    pub(crate) fn connect(address: &str) -> Res<Self> {
        let (host, port) = match address.rsplit_once(':') {
            Some((host, port)) => (host, port.parse::<u16>()?),
            None => (address, 80),
        };
        let ip = (host, port)
            .to_socket_addrs()?
            .find_map(|a| match a {
                SocketAddr::V4(v4) => Some(*v4.ip()),
                SocketAddr::V6(_) => None,
            })
            .ok_or("the board's name has no IPv4 address")?;
        let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        probe.connect((ip, port))?;
        let SocketAddr::V4(own) = probe.local_addr()? else {
            return Err("no IPv4 address towards the board".into());
        };
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_idle_connections(0)
            .timeout_global(Some(Duration::from_secs(20)))
            .build();
        Ok(Self {
            agent: config.into(),
            base: if port == 80 {
                format!("http://{ip}")
            } else {
                format!("http://{ip}:{port}")
            },
            ip,
            own_ip: *own.ip(),
        })
    }

    fn reply(mut response: ureq::http::Response<ureq::Body>) -> Res<Reply> {
        let headers = response
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or_default().to_owned()))
            .collect();
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_vec()?;
        Ok(Reply { status, headers, body })
    }

    /// GET with extra headers. A connection the small web server dropped is tried once more.
    pub(crate) fn get_with(&self, path: &str, headers: &[(&str, &str)]) -> Res<Reply> {
        let send = || {
            let mut request = self.agent.get(format!("{}{path}", self.base));
            for (key, value) in headers {
                request = request.header(*key, *value);
            }
            request.call()
        };
        let response = send().or_else(|_| {
            std::thread::sleep(Duration::from_millis(300));
            send()
        })?;
        Self::reply(response)
    }

    pub(crate) fn get(&self, path: &str) -> Res<Reply> {
        self.get_with(path, &[])
    }

    /// GET as the setup page sends it, which the searches and the questions to devices need.
    pub(crate) fn get_as_page(&self, path: &str) -> Res<Reply> {
        self.get_with(path, &[("X-Fwb-Page", "1")])
    }

    pub(crate) fn get_json(&self, path: &str) -> Res<Value> {
        let reply = self.get_as_page(path)?;
        if reply.status != 200 {
            return Err(format!("GET {path} answered {}", reply.status).into());
        }
        Ok(serde_json::from_slice(&reply.body)?)
    }

    pub(crate) fn post_raw(&self, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Res<Reply> {
        let mut request = self.agent.post(format!("{}{path}", self.base));
        for (key, value) in headers {
            request = request.header(*key, *value);
        }
        Self::reply(request.send(body)?)
    }

    pub(crate) fn post(&self, path: &str, body: &Value) -> Res<Reply> {
        self.post_raw(
            path,
            &[("Content-Type", "application/json")],
            &serde_json::to_vec(body)?,
        )
    }

    /// A POST that has to succeed.
    pub(crate) fn post_ok(&self, path: &str, body: &Value) -> Res<Value> {
        let reply = self.post(path, body)?;
        if reply.status != 200 {
            return Err(format!("POST {path} answered {}: {}", reply.status, reply.error()).into());
        }
        Ok(reply.json())
    }

    /// Uses settings at once without writing them to flash; `revert` or a restart drops them.
    pub(crate) fn preview(&self, settings: &Value) -> Res<()> {
        let mut body = settings.clone();
        body["preview"] = json!(true);
        self.post_ok("/api/config", &body).map(drop)
    }

    pub(crate) fn revert(&self) -> Res<()> {
        self.post_ok("/api/config", &json!({ "revert": true })).map(drop)
    }

    pub(crate) fn config(&self) -> Res<Value> {
        self.get_json("/api/config")
    }

    pub(crate) fn status(&self) -> Res<Value> {
        self.get_json("/api/status")
    }
}
