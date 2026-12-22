//! Colour temperature, vibrance, box levels and Reaction boost.

use fwb_core::look;

use crate::{hex_picture, number, vectors};

#[test]
fn colour_temperature_and_vibrance() {
    let mut count = 0;
    for v in vectors("TONE") {
        let gains = look::temperature_gains(number(v[0]));
        for (got, want) in gains.iter().zip(&v[2..5]) {
            assert!(
                (got - number::<f32>(want)).abs() < 0.001,
                "gains at {}: {gains:?}",
                v[0]
            );
        }
        let mut zones = hex_picture(v[5]);
        let vibrance: i16 = number(v[1]);
        look::tone(&mut zones, gains, f32::from(vibrance) / 100.0);
        for (got, want) in zones.as_flattened().iter().zip(&v[6..]) {
            assert!(
                (got - number::<f32>(want)).abs() < 0.05,
                "temperature {} vibrance {}: {got} {want}",
                v[0],
                v[1]
            );
        }
        count += 1;
    }
    assert!(count >= 12, "only {count} TONE vectors");
}

#[test]
fn box_levels() {
    let mut count = 0;
    for v in vectors("LEVELS") {
        let speed: i32 = number(v[1]);
        assert!(
            (look::box_level_offset(speed) - number::<f32>(v[2])).abs() < 0.001,
            "offset at {speed}"
        );
        let mut zones = hex_picture(v[3]);
        let levels = look::Levels::from_index(number(v[0])).expect("a mode");
        look::apply_levels(&mut zones, levels, speed);
        for (got, want) in zones.as_flattened().iter().zip(&v[4..]) {
            assert!(
                (got - number::<f32>(want)).abs() < 0.01,
                "levels {} at {speed}: {got} {want}",
                v[0]
            );
        }
        count += 1;
    }
    assert!(count >= 30, "only {count} LEVELS vectors");
}

#[test]
fn quiet_reaction_boost() {
    let mut count = 0;
    for v in vectors("LEADQ") {
        let [y, previous, factor, want]: [f32; 4] = core::array::from_fn(|i| number(v[i]));
        let got = look::lead_apply_quiet(y, previous, factor);
        assert!(
            (got - want).abs() < 0.001,
            "lead_apply_quiet({y}, {previous}, {factor}) = {got}, want {want}"
        );
        count += 1;
    }
    assert!(count >= 10, "only {count} LEADQ vectors");
}
