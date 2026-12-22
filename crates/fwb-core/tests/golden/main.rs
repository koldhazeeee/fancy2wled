//! Replays the golden vectors the C++ core is tested with (`test/golden.txt`, written by `tools/make_golden.py` from
//! the Python reference), so the two implementations are held to the same answers.
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "helpers outside #[test]: a malformed vector must stop the run"
)]

mod frames;
mod layouts;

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

fn number<T: std::str::FromStr>(text: &str) -> T {
    text.parse().unwrap_or_else(|_| panic!("not a number: {text}"))
}
