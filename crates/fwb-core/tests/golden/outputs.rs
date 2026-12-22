//! The finishing stage, the linear-light mix through the output step, and the box speed detector.

use fwb_core::ddp::Pixels;
use fwb_core::finish::{self, FinishBuffers, FinishParams};
use fwb_core::layout::{self, Edge, Entry, Geometry};
use fwb_core::level::{self, Colour};
use fwb_core::look;
use fwb_core::mix::{self, LinearLight};
use fwb_core::output::{self, TargetBuffers, TargetParams, TargetState};
use fwb_core::speed::SpeedDetect;

use crate::{floats, hex, number, picture, vectors};

/// A decimal input in the colour format, cut rather than rounded: a value just under a threshold stays under it, and
/// rounding to whole levels gives what it gives from the decimal.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "test inputs are colour levels"
)]
fn cut_down(value: f32) -> u16 {
    (value * f32::from(level::STEP)) as u16
}

#[test]
fn finishing_stage() {
    let (mut count, mut off, mut seen) = (0, 0_u32, 0_u32);
    for v in vectors("FINISH") {
        let (leds, frames): (usize, usize) = (number(v[0]), number(v[1]));
        let params = FinishParams {
            deadband: number(v[2]),
            black_cut: number(v[3]),
            dither: v[4] != "0",
        };
        let name = v[5];
        let mut at = 6;
        let mut next = || {
            at += 1;
            v[at - 1]
        };
        let (mut held, mut residual, mut out) = (vec![[0; 3]; leds], vec![[0; 3]; leds], vec![[0; 3]; leds]);
        let mut dark = vec![false; leds];
        let mut drift = vec![0.0_f32; leds * 3];
        for frame in 0..frames {
            let (fresh, moving): (u8, u8) = (number(next()), number(next()));
            let current: Vec<Colour> = (0..leds).map(|_| [0, 1, 2].map(|_| cut_down(number(next())))).collect();
            assert_eq!(next(), "|");
            let mut buffers = FinishBuffers {
                held: &mut held,
                residual: &mut residual,
                dark: &mut dark,
                out: &mut out,
            };
            finish::finish(&current, &mut buffers, params, moving != 0, fresh != 0);
            let want: Vec<f32> = (0..leds * 3).map(|_| number(next())).collect();
            // A change within 1/128 of the hold steady width may be held where the decimals let it through, and by
            // that much the two can part. Dithering carries the rounding error from frame to frame, so there the
            // level comes a frame earlier or later: what has to agree is the running total, which is what is seen
            // (unless a value is being held too: then the two may hold different ones for a while).
            let allowed = params.deadband + 1.0;
            for ((got, want), total) in out
                .as_flattened()
                .iter()
                .map(|&v| level::decimal(v))
                .zip(&want)
                .zip(&mut drift)
            {
                assert!(
                    (got - want).abs() <= allowed,
                    "{name}: frame {frame}: {got}, want {want}"
                );
                if params.dither {
                    *total += got - want;
                    let held = params.deadband > 0.0;
                    assert!(
                        held || total.abs() <= 2.0,
                        "{name}: frame {frame}: {total} levels adrift"
                    );
                } else {
                    off += u32::from((got - want).abs() > 0.0);
                    seen += 1;
                }
            }
        }
        count += 1;
    }
    assert!(count >= 30, "only {count} FINISH vectors");
    println!("{off} of {seen} finished values differ by one");
    assert!(off * 100 < seen, "{off} of {seen} values differ");
}

/// One tick of a straight top run of `table`, from nothing.
fn first_tick(params: &TargetParams<'_>, leds: usize) -> Vec<Colour> {
    let (mut wanted, mut shown) = (vec![[0; 3]; leds], vec![[0; 3]; leds]);
    let mut out = vec![0; leds * 3];
    let mut buffers = TargetBuffers {
        wanted: &mut wanted,
        shown: &mut shown,
        finish: None,
        blur_scratch: &mut [],
    };
    output::tick(params, &mut TargetState::default(), &mut buffers, &mut out);
    wanted
}

#[test]
fn mixing_in_linear_light() {
    let light = LinearLight::new();
    let mut count = 0;
    for v in vectors("LINMIX") {
        let (leds, first, last): (usize, i32, i32) = (number(v[0]), number(v[1]), number(v[2]));
        let zones = picture(&floats(v[3]));
        let bar = v.iter().position(|&f| f == "|").expect("a bar");
        let mut table = vec![Entry::default(); leds];
        layout::linear(
            &mut table,
            false,
            (first >= 0).then_some((first, last)),
            Edge::Top,
            Geometry::First,
        );
        let params = TargetParams {
            table: &table,
            single: None,
            zones: &zones,
            generation: 0,
            smooth: mix::smooth_info(&table, 100),
            vivid: false,
            saturation: 1.0,
            white: [1.0; 3],
            linear_light: Some(&light),
            blur: 0,
            span: None,
            dark_outside: false,
            trim: 1.0,
            testing: false,
            slid: None,
            smoothing: 0.0,
            dt_ms: 0.0,
            reference_ms: 33.0,
            finish: FinishParams::default(),
            pixels: Pixels::Rgb,
        };
        let wanted = first_tick(&params, leds);
        for (got, want) in wanted
            .as_flattened()
            .iter()
            .map(|&v| level::decimal(v))
            .zip(&v[bar + 1..])
        {
            assert!(
                (got - number::<f32>(want)).abs() <= 1.0,
                "linear light {leds} LEDs: {got}, want {want}"
            );
        }
        count += 1;
    }
    assert!(count >= 6, "only {count} LINMIX vectors");
}

#[test]
fn box_speed_detection() {
    let mut count = 0;
    for v in vectors("SPEED") {
        let packets: usize = number(v[0]);
        let (events, estimates): (u32, usize) = (number(v[1]), number(v[2]));
        let (percent, sure, peak, second, shown): (i32, u8, u32, u32, i32) =
            (number(v[3]), number(v[4]), number(v[5]), number(v[6]), number(v[7]));
        let name = v[8];
        let mut detect = SpeedDetect::default();
        let mut previous = None;
        for packet in v[9..].chunks(2).take(packets) {
            let ms: u32 = number(packet[0]);
            let bytes = hex(packet[1]);
            let zones = core::array::from_fn(|z| core::array::from_fn(|c| bytes[z * 3 + c]));
            let steps = previous.map_or(0, |p: u32| look::box_steps_for_gap(ms.wrapping_sub(p)));
            detect.push(&zones, steps);
            previous = Some(ms);
        }
        let got = detect.result();
        let as_number = |p: Option<i32>| p.unwrap_or(-1);
        assert_eq!(
            (
                detect.events,
                got.estimates,
                as_number(got.percent),
                u8::from(got.sure),
                got.peak,
                got.second
            ),
            (events, estimates, percent, sure, peak, second),
            "{name}"
        );
        assert_eq!(as_number(detect.shown()), shown, "{name}: shown");
        count += 1;
    }
    assert!(count >= 21, "only {count} SPEED vectors");
}
