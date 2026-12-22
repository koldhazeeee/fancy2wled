//! The timing stages: motion smoothing, Predict between packets, adaptive smoothing, the flash limiter and scene cuts.

use fwb_core::adaptive::OneEuro;
use fwb_core::frame::Picture;
use fwb_core::motion::Motion;
use fwb_core::predict::Predict;
use fwb_core::timing::{self, FlashLimit};

use crate::{hex, hex_picture, number, vectors};

/// Walks the fields of one long line.
struct Fields<'a>(std::slice::Iter<'a, &'a str>);

impl<'a> Fields<'a> {
    fn new(fields: &'a [&'a str]) -> Self {
        Self(fields.iter())
    }

    fn text(&mut self) -> &'a str {
        self.0.next().expect("another field")
    }

    fn next<T: std::str::FromStr>(&mut self) -> T {
        number(self.text())
    }

    fn zones(&mut self) -> fwb_core::frame::Zones {
        let bytes = hex(self.text());
        core::array::from_fn(|z| core::array::from_fn(|c| bytes[z * 3 + c]))
    }

    /// The largest difference between `got` and the next 72 values.
    fn worst(&mut self, got: &Picture) -> f32 {
        got.as_flattened()
            .iter()
            .map(|g| (g - self.next::<f32>()).abs())
            .fold(0.0, f32::max)
    }
}

#[test]
fn motion_smoothing() {
    let mut count = 0;
    for v in vectors("MOTION") {
        let mut f = Fields::new(&v);
        let (pushes, queries, percent): (usize, usize, i32) = (f.next(), f.next(), f.next());
        let (period, delay): (f32, f32) = (f.next(), f.next());
        let mut motion = Motion::default();
        for _ in 0..pushes {
            let ms = f.next();
            motion.push(ms, &hex_picture(f.text()));
        }
        assert!((motion.period_ms() - period).abs() < 0.01 && (motion.delay_ms(percent) - delay).abs() < 0.01);
        for q in 0..queries {
            let (ms, reached): (u32, u8) = (f.next(), f.next());
            let (got, settled) = motion.at(ms);
            assert_eq!(settled, reached != 0, "query {q}");
            assert!(f.worst(&got) < 0.02, "query {q} at {ms}");
        }
        count += 1;
    }
    assert!(count >= 8, "only {count} MOTION vectors");
}

#[test]
fn predicting_between_packets() {
    let mut count = 0;
    for v in vectors("PREDICT") {
        let mut f = Fields::new(&v);
        let (pushes, queries, speed, boost, frame): (usize, usize, i32, f32, f32) =
            (f.next(), f.next(), f.next(), f.next(), f.next());
        let name = f.text();
        let mut predict = Predict::default();
        for _ in 0..pushes {
            let (ms, steps): (u32, u32) = (f.next(), f.next());
            predict.push(ms, &f.zones(), speed, steps);
        }
        assert!(
            (predict.frame_ms() - frame).abs() < 0.01,
            "{name}: frame interval {}",
            predict.frame_ms()
        );
        for q in 0..queries {
            let (ms, settled): (u32, u8) = (f.next(), f.next());
            let (got, done) = predict.at(ms, boost);
            assert_eq!(done, settled != 0, "{name}: query {q}");
            assert!(f.worst(&got) < 0.02, "{name}: query {q} at {ms}");
        }
        count += 1;
    }
    assert!(count >= 11, "only {count} PREDICT vectors");
}

#[test]
fn adaptive_smoothing() {
    let mut count = 0;
    for v in vectors("ADAPT") {
        let mut f = Fields::new(&v);
        let (ticks, calm): (usize, i32) = (f.next(), f.next());
        let mut filter = OneEuro::default();
        for t in 0..ticks {
            let dt: f32 = f.next();
            let zones = hex_picture(f.text());
            let settled: u8 = f.next();
            let (got, done) = filter.step(&zones, dt, calm);
            assert_eq!(done, settled != 0, "calm {calm}: tick {t}");
            assert!(f.worst(&got) < 0.02, "calm {calm}: tick {t}");
        }
        count += 1;
    }
    assert!(count >= 4, "only {count} ADAPT vectors");
}

#[test]
fn limited_flashes() {
    let mut count = 0;
    for v in vectors("FLASH") {
        let mut f = Fields::new(&v);
        let (setting, rate): (i32, f32) = (f.next(), f.next());
        assert!((timing::flash_rate(setting) - rate).abs() < 0.01);
        let mut limit = FlashLimit::default();
        for t in 0..40 {
            let dt: f32 = f.next();
            let zones = hex_picture(f.text());
            let settled: u8 = f.next();
            let (got, done) = limit.step(&zones, dt, timing::flash_rate(setting));
            assert_eq!(done, settled != 0, "setting {setting}: tick {t}");
            assert!(f.worst(&got) < 0.02, "setting {setting}: tick {t}");
        }
        count += 1;
    }
    assert!(count >= 3, "only {count} FLASH vectors");
}

#[test]
fn scene_cuts() {
    let mut count = 0;
    let mut cuts = 0;
    for v in vectors("CUT") {
        let mut f = Fields::new(&v);
        let want: u8 = f.next();
        let (previous, now) = (f.zones(), f.zones());
        assert_eq!(timing::is_scene_cut(&previous, &now), want != 0, "vector {count}");
        cuts += u32::from(want != 0);
        count += 1;
    }
    assert!(count >= 127 && cuts > 0, "only {count} CUT vectors, {cuts} cuts");
}
