//! Replays the golden vectors the C++ core was tested with (`test/golden.txt`, written by `tools/make_golden.py` from
//! the Python reference), so the two implementations are held to the same answers.
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "helpers outside #[test]: a malformed vector must stop the run"
)]

mod frames;
mod govee;
mod layouts;
mod looks;
mod mixing;
mod outputs;
mod stages;
mod ticks;

use fwb_core::layout::Geometry;

const GOLDEN: &str = include_str!("../../../../test/golden.txt");

/// The fields of every line of one kind, with the box geometry in force there (`GEOMETRY` lines switch it).
fn vectors_with_geometry(kind: &'static str) -> impl Iterator<Item = (Geometry, Vec<&'static str>)> {
    let mut geometry = Geometry::First;
    GOLDEN.lines().filter_map(move |line| {
        let mut fields = line.split_ascii_whitespace();
        let found = fields.next()?;
        if found == "GEOMETRY" {
            geometry = if fields.next() == Some("1") {
                Geometry::Newer
            } else {
                Geometry::First
            };
            return None;
        }
        (found == kind).then(|| (geometry, fields.collect()))
    })
}

/// The space-separated fields of every line of one kind.
fn vectors(kind: &'static str) -> impl Iterator<Item = Vec<&'static str>> {
    vectors_with_geometry(kind).map(|(_, fields)| fields)
}

fn hex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd number of hex digits");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex digits"))
        .collect()
}

/// Comma- or space-separated floats.
fn floats(text: &str) -> Vec<f32> {
    text.split(',').filter(|t| !t.is_empty()).map(number).collect()
}

/// A zone colour list: 144 hex digits, or 72 floats.
fn picture(values: &[f32]) -> fwb_core::frame::Picture {
    assert_eq!(values.len(), 72, "a picture has 72 values");
    core::array::from_fn(|z| [values[z * 3], values[z * 3 + 1], values[z * 3 + 2]])
}

fn hex_picture(text: &str) -> fwb_core::frame::Picture {
    let values: Vec<f32> = hex(text).into_iter().map(f32::from).collect();
    picture(&values)
}

fn number<T: std::str::FromStr>(text: &str) -> T {
    text.parse().unwrap_or_else(|_| panic!("not a number: {text}"))
}

/// A new kind of golden vector must get a test here before it is silently ignored.
#[test]
fn every_kind_is_checked() {
    let checked = [
        "ADAPT", "APPLY", "APPLYV", "BLUR", "CLASSIFY", "CUT", "DDP", "DECODE", "FINISH", "FLASH", "GEOMETRY", "GOVEE",
        "LEADQ", "LEVELS", "LINEAR", "LINMIX", "LOOP", "MOTION", "PREDICT", "SHARP", "SINGLE", "SINGLEU", "SPEED",
        "TONE", "USAGE", "UV", "VBLEND",
    ];
    for line in GOLDEN.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let kind = line.split_ascii_whitespace().next();
        assert!(
            kind.is_some_and(|k| checked.contains(&k)),
            "no test reads {kind:?} vectors"
        );
    }
}
