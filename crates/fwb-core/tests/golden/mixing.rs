//! Mixing LEDs from zones: plain and vivid tables, blends, blur and single-colour lights.

use fwb_core::layout::{self, Edge, Entry};
use fwb_core::{level, mix, single};

use crate::{floats, hex, hex_picture, number, picture, vectors, vectors_with_geometry};

fn close(got: [f32; 3], want: &[f32], by: f32) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() < by)
}

fn apply(kind: &'static str, vivid: bool) -> usize {
    let mut count = 0;
    for (geometry, v) in vectors_with_geometry(kind) {
        let mut table = vec![Entry::default(); number(v[0])];
        let first: i32 = number(v[2]);
        let span = (first >= 0).then(|| (first, number(v[3])));
        layout::linear(&mut table, v[1] == "right", span, Edge::Top, geometry);
        let smooth = mix::smooth_info(&table, number(v[4]));
        assert_eq!(
            (smooth.length_start, smooth.length_end),
            (number(v[5]), number(v[6])),
            "ease lengths"
        );
        let zones = picture(&floats(v[7]));
        let mut out = vec![[0; 3]; table.len()];
        mix::apply_table(&table, &mix::levels(&zones), &mut out, &smooth, vivid);
        let bar = v.iter().position(|&f| f == "|").expect("a bar before the samples");
        let samples = &v[bar + 1..];
        assert!(samples.len() > 5, "too few samples");
        for sample in samples {
            let (index, colour) = sample.split_once(':').expect("index:r,g,b");
            let got = out[number::<usize>(index)].map(level::decimal);
            assert!(
                close(got, &floats(colour), 0.7),
                "{kind} {:?} LED {index}: {got:?}, want {colour}",
                &v[..7]
            );
        }
        count += 1;
    }
    count
}

#[test]
fn tables_applied() {
    assert!(apply("APPLY", false) >= 8);
    assert!(apply("APPLYV", true) >= 3);
}

#[test]
fn vivid_blends() {
    let mut count = 0;
    for v in vectors("VBLEND") {
        let colour = |t: &str| <[f32; 3]>::try_from(floats(t)).expect("three channels");
        let got = mix::vivid_blend(colour(v[0]), colour(v[1]), number(v[2]));
        let want: Vec<f32> = v[3..6].iter().map(|t| number(t)).collect();
        assert!(
            close(got, &want, 0.7),
            "{} -> {} at {}: {got:?}, want {want:?}",
            v[0],
            v[1],
            v[2]
        );
        count += 1;
    }
    assert!(count >= 100, "only {count} VBLEND vectors");
}

#[test]
fn blurred_strips() {
    let mut count = 0;
    for v in vectors("BLUR") {
        let (n, first, last, blur): (usize, i32, i32, i32) = (number(v[0]), number(v[1]), number(v[2]), number(v[3]));
        let bytes = hex(v[4]);
        let mut leds: Vec<level::Colour> = (0..n)
            .map(|i| [0, 1, 2].map(|c| level::level(f32::from(bytes[i * 3 + c]))))
            .collect();
        let span = (first >= 0).then_some((first, last));
        let mut scratch = vec![[0; 3]; mix::blur_scratch_len(n, span)];
        mix::blur(&mut leds, span, blur, &mut scratch);
        for (i, want) in v[5..].iter().enumerate() {
            let got = level::decimal(leds[i / 3][i % 3]);
            // a few 128ths of a level from rounding in each of the three passes
            assert!(
                (got - number::<f32>(want)).abs() < 0.05,
                "blur n {n} part {first}..{last} {blur}: {i} is {got}"
            );
        }
        count += 1;
    }
    assert!(count >= 10, "only {count} BLUR vectors");
}

#[test]
fn single_colour_lights() {
    let mut count = 0;
    for v in vectors("SINGLE") {
        let mode = single::Mode::from_index(number(v[0])).expect("a mode");
        let got = single::colour(&hex_picture(v[2]), single::zone_mask(number(v[1])), mode);
        let want: Vec<f32> = v[3..6].iter().map(|t| number(t)).collect();
        assert!(
            close(got, &want, 0.01),
            "single {mode:?} of set {}: {got:?}, want {want:?}",
            v[1]
        );
        count += 1;
    }
    for v in vectors("SINGLEU") {
        let got = single::usage(single::zone_mask(number(v[0])), number(v[1]));
        for (g, w) in got.iter().zip(&v[2..]) {
            assert!((g - number::<f32>(w)).abs() < 0.01, "usage of set {}: {got:?}", v[0]);
        }
        count += 1;
    }
    assert!(count >= 75, "only {count} SINGLE vectors");
}
