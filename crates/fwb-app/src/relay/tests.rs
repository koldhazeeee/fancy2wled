//! The relay on its own, for what the end-to-end test cannot reach on one computer.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

use super::jobs::Kind;
use super::{MarkBlock, Now, Relay};
use crate::net::{GoveeSessions, GoveeState, Listener, Network, Wire};
use crate::state::App;
use crate::store::MemoryStore;

#[derive(Default)]
struct Sent(Vec<SocketAddrV4>);

impl Wire for Sent {
    fn send(&mut self, to: SocketAddrV4, _: &[u8]) -> bool {
        self.0.push(to);
        true
    }
    fn micros(&self) -> u32 {
        0
    }
}

/// A relay with these settings previewed on an empty board.
fn relay(settings: &Value) -> Relay {
    let mut app = App::new(MemoryStore::default());
    app.preview(settings).unwrap();
    Relay::new(app.relay_config())
}

fn at(ms: u32) -> Now {
    Now { ms, us: ms * 1000 }
}

/// A Sync Box frame with every zone this colour.
fn frame(colour: [u8; 3]) -> Vec<u8> {
    let key = [1, 2, 3];
    let plain = [6, 4, 6].into_iter().chain(colour.into_iter().cycle().take(72));
    let mut datagram = vec![0x55, 0xAA, 0x5A, 81, 0, 0, 0, key[2]];
    datagram.extend(key);
    datagram.extend(plain.zip(key.into_iter().cycle()).map(|(p, k)| p ^ k));
    datagram
}

#[test]
fn only_the_chosen_box_is_listened_to() {
    let mut relay = relay(&json!({ "box": { "host": "192.0.2.10" } }));
    relay.datagram(&frame([1, 2, 3]), Ipv4Addr::new(192, 0, 2, 11), at(100));
    assert_eq!(super::zones_json(relay.latest_zones(100))["zones"], Value::Null);
    assert_eq!(relay.box_report(100).json("")["ignored"]["n"], 1);
    relay.datagram(&frame([1, 2, 3]), Ipv4Addr::new(192, 0, 2, 10), at(200));
    assert_eq!(
        super::zones_json(relay.latest_zones(200))["zones"][23],
        json!([1, 2, 3])
    );
}

#[test]
fn a_govee_light_gets_nothing_before_its_state_is_read() {
    let mut relay = relay(&json!({ "kind": "govee", "wled": { "host": "192.0.2.20", "count": 5 } }));
    let mut sent = Sent::default();
    for step in 1..20 {
        relay.datagram(&frame([200; 3]), Ipv4Addr::new(192, 0, 2, 9), at(step * 60));
        relay.step(at(step * 60), &mut sent);
    }
    // its prepare job is waiting; a frame now would switch the light on
    assert_eq!((relay.jobs_open(), sent.0.len()), (1, 0));
}

#[test]
fn markers_on_a_switched_off_target_ask_for_it_once() {
    let mut relay = relay(&json!({ "enabled": false, "wled": { "host": "192.0.2.30", "count": 10 } }));
    let block = MarkBlock {
        start: 0,
        count: 2,
        colour: [255, 0, 0],
    };
    relay.mark(0, &[block], 5, 1000);
    let mut sent = Sent::default();
    for step in 0..50 {
        relay.step(at(1000 + step * 10), &mut sent);
    }
    assert_eq!(relay.jobs_open(), 1, "one prepare, not one for every pass");
    assert!(!sent.0.is_empty(), "the markers are shown");
}

#[test]
fn a_stream_does_not_start_while_the_finder_reads_the_wled() {
    let mut relay = relay(&json!({ "wled": { "host": "192.0.2.30", "count": 10 } }));
    relay.finder_hold(0, true);
    relay.datagram(&frame([200; 3]), Ipv4Addr::new(192, 0, 2, 9), at(100));
    relay.step(at(100), &mut Sent::default());
    assert_eq!(relay.jobs_open(), 0);
    relay.finder_hold(0, false);
    relay.step(at(200), &mut Sent::default());
    assert!(relay.changing(0), "the stream starts once the hold is lifted");
}

/// A relay streaming to one WLED.
fn streaming() -> (Relay, Sent) {
    let mut relay = relay(&json!({ "wled": { "host": "192.0.2.30", "count": 10 } }));
    let mut sent = Sent::default();
    relay.datagram(&frame([200; 3]), Ipv4Addr::new(192, 0, 2, 9), at(100));
    relay.step(at(100), &mut sent);
    assert!(!sent.0.is_empty() && relay.jobs_open() == 1);
    (relay, sent)
}

/// Frames keep coming and the loop keeps running for a while.
fn carry_on(relay: &mut Relay, sent: &mut Sent, from_ms: u32, colour: u8) {
    for step in 0..30 {
        let now = at(from_ms + step * 60);
        relay.datagram(&frame([colour; 3]), Ipv4Addr::new(192, 0, 2, 9), now);
        relay.step(now, sent);
    }
}

#[test]
fn nothing_starts_again_after_the_hand_back_for_a_restart() {
    let (mut relay, mut sent) = streaming();
    relay.stop_all(200, &mut sent);
    // the job that switched it on, and the one that hands it back
    let (packets, jobs) = (sent.0.len(), relay.jobs_open());
    assert_eq!(jobs, 2);
    carry_on(&mut relay, &mut sent, 300, 90);
    assert_eq!((sent.0.len(), relay.jobs_open()), (packets, jobs));
}

#[test]
fn a_board_off_the_network_leaves_the_lights_alone() {
    let (mut relay, mut sent) = streaming();
    relay.set_offline(true);
    let packets = sent.0.len();
    // far longer than a silent box takes to be handed back
    for step in 1..200 {
        relay.step(at(100 + step * 100), &mut sent);
    }
    assert_eq!((sent.0.len(), relay.jobs_open()), (packets, 1));
    relay.set_offline(false);
    carry_on(&mut relay, &mut sent, 21_000, 90);
    // streaming again, with what was read before still in hand: nothing is prepared anew or handed back
    assert!(sent.0.len() > packets);
    let queued = |wanted: fn(&Kind) -> bool| relay.queue.iter().filter(|r| wanted(&r.kind)).count();
    assert_eq!(queued(|k| matches!(k, Kind::PrepareWled { .. })), 1);
    assert_eq!(queued(|k| matches!(k, Kind::RestoreWled { .. })), 0);
}

/// A WLED that can be cut off: it answers, and takes changes, only while it is there.
struct Strip {
    there: std::sync::atomic::AtomicBool,
    /// On, and the brightness.
    state: Mutex<(bool, i64)>,
}

impl Strip {
    fn new() -> Self {
        Self {
            there: true.into(),
            state: Mutex::new((false, 40)),
        }
    }

    fn cut_off(&self, cut: bool) {
        self.there.store(!cut, std::sync::atomic::Ordering::SeqCst);
    }

    fn there(&self) -> bool {
        self.there.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn state(&self) -> (bool, i64) {
        *self.state.lock().unwrap()
    }
}

impl Network for Strip {
    fn http_get(&self, _: &str, path: &str, _: Duration) -> Option<Vec<u8>> {
        let (on, bri) = self.state();
        let reply = if path == "/json/info" {
            json!({ "name": "S", "leds": { "count": 10 } })
        } else {
            json!({ "on": on, "bri": bri })
        };
        self.there().then(|| reply.to_string().into_bytes())
    }
    fn http_post_json(&self, _: &str, _: &str, body: &str, _: Duration) -> bool {
        if self.there() {
            let change: Value = serde_json::from_str(body).unwrap();
            let mut state = self.state.lock().unwrap();
            state.0 = change["on"].as_bool().unwrap_or(state.0);
            state.1 = change["bri"].as_i64().unwrap_or(state.1);
        }
        self.there()
    }
    fn resolve(&self, _: &str) -> Option<Ipv4Addr> {
        None
    }
    fn connect_time(&self, _: &str, _: u16, _: Duration) -> Option<f32> {
        None
    }
    fn send(&self, _: SocketAddrV4, _: &[u8]) -> bool {
        self.there()
    }
    fn listen(&self, _: u16) -> Option<Box<dyn Listener + '_>> {
        None
    }
    fn sleep(&self, _: Duration) {}
    fn now(&self) -> Duration {
        Duration::ZERO
    }
    fn discover_wleds(&self) -> Vec<(String, Ipv4Addr)> {
        Vec::new()
    }
    fn wifi_networks(&self) -> Vec<String> {
        Vec::new()
    }
}

struct NoRecords;

impl GoveeSessions for NoRecords {
    fn load(&self, _: usize) -> Option<(String, GoveeState)> {
        None
    }
    fn save(&self, _: usize, _: &str, _: GoveeState) {}
    fn clear(&self, _: usize) {}
}

fn run_jobs(relay: &mut Relay, strip: &Strip, now: Now) {
    while let Some(job) = relay.take_job(now.ms) {
        let done = job.run(strip, &NoRecords);
        relay.finish_job(done, now.ms);
    }
}

/// A stream to the strip (off, at 40, before it), and then the box goes quiet just as the network has gone: the
/// hand-back does not get there.
fn cut_off_while_handing_back(strip: &Strip) -> Relay {
    let mut relay = relay(&json!({ "wled": { "host": "192.0.2.30", "count": 10, "brightness": 200 } }));
    carry_on(&mut relay, &mut Sent::default(), 100, 90);
    run_jobs(&mut relay, strip, at(1900));
    assert_eq!(strip.state(), (true, 200));
    strip.cut_off(true);
    relay.step(at(7000), &mut Sent::default());
    run_jobs(&mut relay, strip, at(7000));
    strip.cut_off(false);
    assert_eq!(strip.state(), (true, 200));
    relay
}

#[test]
fn a_hand_back_that_did_not_arrive_is_tried_again() {
    let strip = Strip::new();
    let mut relay = cut_off_while_handing_back(&strip);
    for seconds in 8..40 {
        relay.step(at(seconds * 1000), &mut Sent::default());
        run_jobs(&mut relay, &strip, at(seconds * 1000));
    }
    assert_eq!(strip.state(), (false, 40));
}

#[test]
fn a_light_the_finder_is_using_is_left_alone() {
    let strip = Strip::new();
    let mut relay = cut_off_while_handing_back(&strip);
    relay.finder_hold(0, true);
    for seconds in 8..40 {
        relay.step(at(seconds * 1000), &mut Sent::default());
        run_jobs(&mut relay, &strip, at(seconds * 1000));
    }
    assert_eq!(strip.state(), (true, 200));
}

#[test]
fn a_stream_that_returns_first_keeps_the_state_from_before_it() {
    let strip = Strip::new();
    let mut relay = cut_off_while_handing_back(&strip);
    // the box is back before the next try: the strip now reads as the stream left it
    carry_on(&mut relay, &mut Sent::default(), 9000, 90);
    run_jobs(&mut relay, &strip, at(10_800));
    relay.step(at(16_000), &mut Sent::default());
    run_jobs(&mut relay, &strip, at(16_000));
    assert_eq!(strip.state(), (false, 40));
}

#[test]
fn a_govee_light_that_does_not_answer_has_not_been_handed_back() {
    let before = GoveeState {
        on: true,
        brightness: 30,
        colour: [1, 2, 3],
    };
    let ip = Ipv4Addr::new(192, 0, 2, 20);
    assert!(!crate::govee::restore(&Strip::new(), ip, true, Some(before), false));
    assert!(crate::govee::restore(
        &OneLight::default(),
        ip,
        true,
        Some(before),
        false
    ));
}

/// A network with one Govee light on it that answers its state, and a record of everything done, in order.
#[derive(Default)]
struct OneLight(Mutex<Vec<String>>);

impl OneLight {
    fn note(&self, what: &str) {
        self.0.lock().unwrap().push(what.to_owned());
    }
}

struct Answer<'a>(&'a OneLight);

impl Listener for Answer<'_> {
    fn send(&mut self, _: SocketAddrV4, _: &[u8]) -> bool {
        self.0.note("ask");
        true
    }

    fn receive(&mut self, buffer: &mut [u8], _: Duration) -> Option<(usize, Ipv4Addr)> {
        let reply = br#"{"msg":{"cmd":"devStatus","data":{"onOff":0,"brightness":30,"color":{"r":9,"g":8,"b":7}}}}"#;
        buffer[..reply.len()].copy_from_slice(reply);
        Some((reply.len(), Ipv4Addr::new(192, 0, 2, 20)))
    }
}

impl Network for OneLight {
    fn http_get(&self, _: &str, _: &str, _: Duration) -> Option<Vec<u8>> {
        None
    }
    fn http_post_json(&self, _: &str, _: &str, _: &str, _: Duration) -> bool {
        false
    }
    fn resolve(&self, _: &str) -> Option<Ipv4Addr> {
        None
    }
    fn connect_time(&self, _: &str, _: u16, _: Duration) -> Option<f32> {
        None
    }
    fn send(&self, _: SocketAddrV4, data: &[u8]) -> bool {
        let message: Value = serde_json::from_slice(data).unwrap();
        self.note(message["msg"]["cmd"].as_str().unwrap());
        true
    }
    fn listen(&self, _: u16) -> Option<Box<dyn Listener + '_>> {
        Some(Box::new(Answer(self)))
    }
    fn sleep(&self, _: Duration) {}
    fn now(&self) -> Duration {
        Duration::ZERO
    }
    fn discover_wleds(&self) -> Vec<(String, Ipv4Addr)> {
        Vec::new()
    }
    fn wifi_networks(&self) -> Vec<String> {
        Vec::new()
    }
}

impl GoveeSessions for OneLight {
    fn load(&self, _: usize) -> Option<(String, GoveeState)> {
        None
    }
    fn save(&self, _: usize, _: &str, state: GoveeState) {
        self.note(&format!("save on={} at {}", state.on, state.brightness));
    }
    fn clear(&self, _: usize) {
        self.note("clear");
    }
}

#[test]
fn a_govee_lights_state_is_recorded_before_the_light_is_touched() {
    let mut relay = relay(&json!({ "kind": "govee", "wled": { "host": "192.0.2.20", "count": 5, "brightness": 60 } }));
    relay.datagram(&frame([200; 3]), Ipv4Addr::new(192, 0, 2, 9), at(100));
    relay.step(at(100), &mut Sent::default());
    let light = OneLight::default();
    let job = relay.take_job(100).unwrap();
    let done = job.run(&light, &light);
    relay.finish_job(done, 200);
    let log = light.0.lock().unwrap().clone();
    assert_eq!(log[..3], ["ask", "save on=false at 30", "turn"], "{log:?}");
}

#[test]
fn a_light_left_streaming_by_a_restart_is_handed_back() {
    let mut relay = relay(&json!({ "kind": "govee", "wled": { "host": "192.0.2.20", "count": 5 } }));
    let state = GoveeState {
        on: false,
        brightness: 30,
        colour: [9, 8, 7],
    };
    // the second record belongs to a target that is gone
    let records = vec![(0, "192.0.2.20".to_owned(), state), (1, "192.0.2.21".to_owned(), state)];
    assert_eq!(relay.hand_back_after_restart(records), [1]);
    let light = OneLight::default();
    let done = relay.take_job(0).unwrap().run(&light, &light);
    relay.finish_job(done, 0);
    let log = light.0.lock().unwrap().clone();
    assert!(log.contains(&"colorwc".to_owned()), "{log:?}");
    assert_eq!(log.last().map(String::as_str), Some("clear"), "{log:?}");
}

/// A Govee light that does not hear the first `deaf` messages to switch it on. It keeps every command it is sent.
#[derive(Default)]
struct HardOfHearing {
    deaf: usize,
    log: Mutex<Vec<String>>,
    on: std::sync::atomic::AtomicBool,
}

impl HardOfHearing {
    fn turns(&self) -> usize {
        self.log.lock().unwrap().iter().filter(|c| *c == "turn").count()
    }
    fn lit(&self) -> bool {
        self.on.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn switch_off(&self) {
        self.on.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

struct Says<'a>(&'a HardOfHearing);

impl Listener for Says<'_> {
    fn send(&mut self, _: SocketAddrV4, _: &[u8]) -> bool {
        true
    }
    fn receive(&mut self, buffer: &mut [u8], _: Duration) -> Option<(usize, Ipv4Addr)> {
        let reply =
            json!({ "msg": { "cmd": "devStatus", "data": { "onOff": u8::from(self.0.lit()), "brightness": 30 } } })
                .to_string();
        buffer[..reply.len()].copy_from_slice(reply.as_bytes());
        Some((reply.len(), Ipv4Addr::new(192, 0, 2, 20)))
    }
}

impl Network for HardOfHearing {
    fn http_get(&self, _: &str, _: &str, _: Duration) -> Option<Vec<u8>> {
        None
    }
    fn http_post_json(&self, _: &str, _: &str, _: &str, _: Duration) -> bool {
        false
    }
    fn resolve(&self, _: &str) -> Option<Ipv4Addr> {
        None
    }
    fn connect_time(&self, _: &str, _: u16, _: Duration) -> Option<f32> {
        None
    }
    fn send(&self, _: SocketAddrV4, data: &[u8]) -> bool {
        let message: Value = serde_json::from_slice(data).unwrap();
        let command = message["msg"]["cmd"].as_str().unwrap().to_owned();
        let turn_on = command == "turn" && message["msg"]["data"]["value"] == 1;
        self.log.lock().unwrap().push(command);
        if turn_on && self.turns() > self.deaf {
            self.on.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        true
    }
    fn listen(&self, _: u16) -> Option<Box<dyn Listener + '_>> {
        Some(Box::new(Says(self)))
    }
    fn sleep(&self, _: Duration) {}
    fn now(&self) -> Duration {
        Duration::ZERO
    }
    fn discover_wleds(&self) -> Vec<(String, Ipv4Addr)> {
        Vec::new()
    }
    fn wifi_networks(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Frames arriving from `from` to `to` milliseconds, with the jobs run as they are asked for.
fn stream_to(relay: &mut Relay, light: &HardOfHearing, from: u32, to: u32) {
    for ms in (from..to).step_by(100) {
        relay.datagram(&frame([200; 3]), Ipv4Addr::new(192, 0, 2, 9), at(ms));
        relay.step(at(ms), &mut Sent::default());
        while let Some(job) = relay.take_job(ms) {
            let done = job.run(light, &NoRecords);
            relay.finish_job(done, ms);
        }
    }
}

fn govee_relay(turn_on: bool) -> Relay {
    relay(
        &json!({ "kind": "govee", "wled": { "host": "192.0.2.20", "count": 5, "brightness": 60, "turnOn": turn_on } }),
    )
}

#[test]
fn a_govee_light_that_missed_the_switch_on_is_asked_again() {
    // both copies of the first message are lost
    let light = HardOfHearing {
        deaf: 2,
        ..HardOfHearing::default()
    };
    let mut relay = govee_relay(true);
    stream_to(&mut relay, &light, 100, 30_000);
    assert!(light.lit());
    assert_eq!(light.turns(), 4, "asked once more, then left alone");
    // switched off by hand during the stream: that is the user's wish
    light.switch_off();
    stream_to(&mut relay, &light, 30_000, 120_000);
    assert_eq!((light.lit(), light.turns()), (false, 4));
}

#[test]
fn a_govee_light_that_never_answers_to_it_is_given_up_on() {
    let light = HardOfHearing {
        deaf: usize::MAX,
        ..HardOfHearing::default()
    };
    stream_to(&mut govee_relay(true), &light, 100, 300_000);
    assert_eq!(light.turns(), 2 + 2 * usize::from(super::jobs::CONFIRM_TRIES));
}

#[test]
fn a_govee_light_that_is_not_to_be_switched_on_is_not() {
    let light = HardOfHearing::default();
    stream_to(&mut govee_relay(false), &light, 100, 60_000);
    assert_eq!((light.lit(), light.turns()), (false, 0));
}
