//! What the relay needs from the platform: sockets, a small HTTP client, name lookups and somewhere to keep a Govee
//! light's state across restarts. The PC server and the firmware each provide these.

use std::borrow::Cow;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

/// The relay loop's way out: one datagram, never waiting.
pub trait Wire {
    /// False when the network stack refused it.
    fn send(&mut self, to: SocketAddrV4, data: &[u8]) -> bool;
    /// Microseconds since start (the clock of the relay's `Now`), for timing its work.
    fn micros(&self) -> u32;
}

/// The host to write into a URL. ESP-IDF's URL parser refuses an underscore, which names on a home network may well
/// have, so such a name is looked up here and its address written instead. `None`: it could not be looked up.
pub fn url_host(host: &str, resolve: impl FnOnce(&str) -> Option<Ipv4Addr>) -> Option<Cow<'_, str>> {
    if host.contains('_') {
        resolve(host).map(|address| Cow::Owned(address.to_string()))
    } else {
        Some(Cow::Borrowed(host))
    }
}

/// How to reach an MQTT broker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MqttOptions {
    /// Its address or name.
    pub host: String,
    /// Its port.
    pub port: u16,
    /// Who connects.
    pub client_id: String,
    /// Log-in, when the broker asks for one.
    pub user: Option<String>,
    /// Its password (only sent with a user name).
    pub password: Option<String>,
    /// Where the broker publishes `will_message` if the connection is lost (retained, at least once).
    pub will_topic: String,
    /// What it publishes.
    pub will_message: &'static str,
}

/// What happens on an MQTT connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MqttEvent {
    /// The broker accepted the connection.
    Connected,
    /// The connection was lost; it is tried again.
    Disconnected,
    /// The broker refused, with its return code.
    Refused(u8),
    /// No answer from the broker.
    Unreachable,
    /// A message on a subscribed topic.
    Message {
        /// Its topic.
        topic: String,
        /// Its payload.
        payload: Vec<u8>,
    },
}

/// The platform's MQTT client.
pub trait Mqtt: Send + Sync {
    /// Starts connecting (and reconnecting) to a broker in the background; `None` when it cannot start.
    fn open(&self, options: MqttOptions) -> Option<Box<dyn MqttSession>>;
}

/// One connection, kept up until dropped. Publishing while disconnected does nothing.
pub trait MqttSession: Send {
    /// Sends a message.
    fn publish(&mut self, topic: &str, payload: &[u8], retain: bool, at_least_once: bool);
    /// Asks for the messages of a topic filter.
    fn subscribe(&mut self, filter: &str);
    /// The next event, without waiting.
    fn poll(&mut self) -> Option<MqttEvent>;
    /// Bytes published that have not gone out yet (and so are still held in memory).
    fn backlog(&self) -> usize;
}

/// The blocking calls of the background jobs and the setup page.
pub trait Network: Send + Sync {
    /// `GET http://host/path`; the body when answered 200.
    fn http_get(&self, host: &str, path: &str, timeout: Duration) -> Option<Vec<u8>>;
    /// `POST http://host/path` with a JSON body; true when answered 200.
    fn http_post_json(&self, host: &str, path: &str, body: &str, timeout: Duration) -> bool;
    /// A name's (or `.local` name's) address.
    fn resolve(&self, host: &str) -> Option<Ipv4Addr>;
    /// Milliseconds it took to open a TCP connection; `None` without an answer.
    fn connect_time(&self, host: &str, port: u16, timeout: Duration) -> Option<f32>;
    /// One datagram.
    fn send(&self, to: SocketAddrV4, data: &[u8]) -> bool;
    /// Listens on a UDP port, one listener at a time (waits for its turn).
    fn listen(&self, port: u16) -> Option<Box<dyn Listener + '_>>;
    /// Waits.
    fn sleep(&self, duration: Duration);
    /// A clock that only goes forward.
    fn now(&self) -> Duration;
    /// WLEDs that announce themselves: host name (may be empty) and address.
    fn discover_wleds(&self) -> Vec<(String, Ipv4Addr)>;
    /// Wi-Fi networks in reach, by name.
    fn wifi_networks(&self) -> Vec<String>;
}

/// An open UDP port.
pub trait Listener {
    /// Sends from this port (lights answer to where they were asked from, or to it by rule).
    fn send(&mut self, to: SocketAddrV4, data: &[u8]) -> bool;
    /// The next datagram within the time given: its length and sender.
    fn receive(&mut self, buffer: &mut [u8], within: Duration) -> Option<(usize, Ipv4Addr)>;
}

/// A Govee light as it was before the stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GoveeState {
    /// Switched on.
    pub on: bool,
    /// Brightness in percent.
    pub brightness: i32,
    /// Its plain colour.
    pub colour: [u8; 3],
}

/// Where a light's state is kept while it is being streamed to, so a restart cannot lose it. One record per target.
pub trait GoveeSessions: Send + Sync {
    /// The record of a target: the light's address and its state.
    fn load(&self, target: usize) -> Option<(String, GoveeState)>;
    /// Keeps a record.
    fn save(&self, target: usize, host: &str, state: GoveeState);
    /// Forgets it.
    fn clear(&self, target: usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_the_url_parser_refuses_goes_in_as_its_address() {
        let address = Ipv4Addr::new(192, 0, 2, 7);
        let unasked = |_: &str| panic!("nothing to look up");
        assert_eq!(
            url_host("wled-shelf.local", unasked).as_deref(),
            Some("wled-shelf.local")
        );
        let found = |name: &str| (name == "mqtt_broker.lan").then_some(address);
        assert_eq!(url_host("mqtt_broker.lan", found).as_deref(), Some("192.0.2.7"));
        assert_eq!(url_host("gone_away.lan", found), None);
    }
}
