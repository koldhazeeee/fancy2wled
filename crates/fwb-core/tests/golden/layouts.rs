//! Per-LED tables: straight runs, loops, sharpened edges, picture positions and zone usage.

use fwb_core::layout::{self, Edge, Entry, Loop};

use crate::{number, vectors, vectors_with_geometry};

/// The C++ test's tolerance: the same zone weights to within 0.012 and the distance to within 2.
fn same(x: Entry, y: Entry) -> bool {
    let weights = |e: Entry| {
        let mut w = [0.0_f32; 24];
        w[usize::from(e.a)] += 1.0 - f32::from(e.f) / 255.0;
        w[usize::from(e.b)] += f32::from(e.f) / 255.0;
        w
    };
    let close = weights(x).iter().zip(weights(y)).all(|(a, b)| (a - b).abs() <= 0.012);
    close && x.d.abs_diff(y.d) <= 2
}

fn entry(text: &str) -> Entry {
    let parts: Vec<u8> = text.split(',').map(number).collect();
    Entry {
        a: parts[0],
        b: parts[1],
        f: parts[2],
        d: parts[3],
    }
}

fn entries(fields: &[&str]) -> Vec<Entry> {
    fields.iter().map(|f| entry(f)).collect()
}

fn compare(what: &str, got: &[Entry], want: &[Entry]) {
    assert_eq!(got.len(), want.len(), "{what}: size");
    for (i, (&g, &w)) in got.iter().zip(want).enumerate() {
        assert!(same(g, w), "{what}: LED {i} is {g:?}, want {w:?}");
    }
}

#[test]
fn picture_positions() {
    let mut count = 0;
    for (geometry, v) in vectors_with_geometry("UV") {
        let (u, w): (f32, f32) = (number(v[0]), number(v[1]));
        let got = layout::entry_at(u, w, layout::DEFAULT_ASPECT, None, geometry);
        assert!(same(got, entry(v[2])), "({u}, {w}): {got:?}, want {}", v[2]);
        count += 1;
    }
    assert!(count >= 691, "only {count} UV vectors");
}

fn span(first: &str, last: &str) -> Option<(i32, i32)> {
    let first: i32 = number(first);
    (first >= 0).then(|| (first, number(last)))
}

#[test]
fn straight_runs() {
    let mut count = 0;
    for (geometry, v) in vectors_with_geometry("LINEAR") {
        let mut got = vec![Entry::default(); number(v[0])];
        let edge = Edge::from_index(number(v[4])).unwrap_or_default();
        layout::linear(&mut got, v[1] != "0", span(v[2], v[3]), edge, geometry);
        compare(&format!("linear {:?}", &v[..5]), &got, &entries(&v[5..]));
        count += 1;
    }
    assert!(count >= 22, "only {count} LINEAR vectors");
}

#[test]
fn loops() {
    let mut count = 0;
    for (geometry, v) in vectors_with_geometry("LOOP") {
        let mut got = vec![Entry::default(); number(v[0])];
        let sides = (v[3] != "auto").then(|| {
            let s: Vec<i32> = v[3].split(',').map(number).collect();
            [s[0], s[1], s[2], s[3]]
        });
        let layout = Loop {
            start_corner: number(v[1]),
            counter_clockwise: v[2] != "0",
            sides,
            shift: number(v[4]),
            aspect: (number(v[5]), number(v[6])),
        };
        assert!(layout::looped(&mut got, layout, geometry), "loop {:?} refused", &v[..7]);
        compare(&format!("loop {:?}", &v[..7]), &got, &entries(&v[7..]));
        count += 1;
    }
    assert!(count >= 68, "only {count} LOOP vectors");
}

#[test]
fn sharpened_edges() {
    let mut count = 0;
    for v in vectors("SHARP") {
        let bar = v
            .iter()
            .position(|&f| f == "|")
            .expect("a bar between before and after");
        let mut got = entries(&v[1..bar]);
        layout::sharpen(&mut got, number(v[0]));
        compare(&format!("sharp {}", v[0]), &got, &entries(&v[bar + 1..]));
        count += 1;
    }
    assert!(count >= 23, "only {count} SHARP vectors");
}

#[test]
fn zone_usage() {
    let mut count = 0;
    for (geometry, v) in vectors_with_geometry("USAGE") {
        let (mut table, rest);
        if v[0] == "LINEAR" {
            table = vec![Entry::default(); number(v[1])];
            let edge = Edge::from_index(number(v[5])).unwrap_or_default();
            layout::linear(&mut table, v[2] != "0", span(v[3], v[4]), edge, geometry);
            rest = &v[6..];
        } else {
            table = vec![Entry::default(); number(v[1])];
            let layout = Loop {
                start_corner: number(v[2]),
                counter_clockwise: v[3] != "0",
                sides: None,
                shift: 0,
                aspect: (16, 9),
            };
            assert!(layout::looped(&mut table, layout, geometry));
            rest = &v[4..];
        }
        let got = layout::zone_usage(&table);
        let leds = f32::from(u16::try_from(table.len()).expect("a short strip"));
        let sum: f32 = got.iter().sum();
        assert!(
            (sum - leds).abs() < 0.01 * leds + 0.01,
            "usage adds up to {sum}, not {leds}"
        );
        for (z, (&g, w)) in got.iter().zip(rest).enumerate() {
            assert!(
                (g - number::<f32>(w)).abs() < 0.5 + 0.01 * leds,
                "{:?}: zone {z} is {g}, want {w}",
                &v[..3]
            );
        }
        count += 1;
    }
    assert!(count >= 8, "only {count} USAGE vectors");
}
