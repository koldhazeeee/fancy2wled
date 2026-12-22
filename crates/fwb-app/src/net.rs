//! What the relay needs from the platform: sockets, a small HTTP client, name lookups and somewhere to keep a Govee
//! light's state across restarts. The PC server and the firmware each provide these.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

/// The relay loop's way out: one datagram, never waiting.
pub trait Wire {
    /// False when the network stack refused it.
    fn send(&mut self, to: SocketAddrV4, data: &[u8]) -> bool;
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
