//! Whole output ticks recorded from the C++ core before it was removed (`test/golden_tick.txt`): the same settings, pictures and state
//! must give the same bytes. The C++ core works in decimals and this one in whole numbers, so a value close to where
//! two levels meet may round the other way: no byte may be more than one off, and only a few may differ at all.

use fwb_core::ddp::Pixels;
use fwb_core::finish::{FinishBuffers, FinishParams};
use fwb_core::frame::Picture;
use fwb_core::layout::Entry;
use fwb_core::level::Colour;
use fwb_core::mix::{self, LinearLight};
use fwb_core::output::{self, TargetBuffers, TargetParams, TargetState};
use fwb_core::single;

use crate::{hex, number};

const TICKS: &str = include_str!("../../../../test/golden_tick.txt");

struct Strip {
    table: Vec<Entry>,
    smooth_percent: i32,
    span: Option<(i32, i32)>,
    wanted: Vec<Colour>,
    shown: Vec<Colour>,
    held: Vec<Colour>,
    residual: Vec<[i8; 3]>,
    dark: Vec<bool>,
    finished: Vec<Colour>,
    state: TargetState,
}

impl Strip {
    fn new(fields: &[&str]) -> Self {
        let leds: usize = number(fields[0]);
        let table: Vec<Entry> = fields[2..]
            .iter()
            .map(|e| {
                let p: Vec<u8> = e.split(',').map(number).collect();
                Entry {
                    a: p[0],
                    b: p[1],
                    f: p[2],
                    d: p[3],
                }
            })
            .collect();
        assert_eq!(table.len(), leds);
        let zeros = vec![[0; 3]; leds];
        Self {
            table,
            smooth_percent: number(fields[1]),
            span: None,
            wanted: zeros.clone(),
            shown: zeros.clone(),
            held: zeros.clone(),
            residual: vec![[0; 3]; leds],
            dark: vec![false; leds],
            finished: zeros,
            state: TargetState::default(),
        }
    }
}

fn flag(field: &str) -> bool {
    field != "0"
}

#[test]
fn output_ticks_match_the_cpp_core() {
    let light = LinearLight::new();
    let mut strip: Option<Strip> = None;
    let mut spans = span_of_strips();
    let (mut ticks, mut off, mut bytes) = (0, 0_usize, 0_usize);
    for line in TICKS.lines().filter(|l| !l.starts_with('#')) {
        let v: Vec<&str> = line.split_ascii_whitespace().collect();
        if v[0] == "SEQ" {
            let mut next = Strip::new(&v[1..]);
            next.span = spans.next().expect("a span per strip");
            strip = Some(next);
            continue;
        }
        if v[0] == "SPAN" {
            continue;
        }
        let strip = strip.as_mut().expect("a strip before its ticks");
        let generation: u32 = number(v[1]);
        let [
            vivid,
            linear,
            dark_outside,
            white_min,
            interpolated,
            settled,
            testing,
            reset,
            finish_buffers,
        ] = core::array::from_fn(|i| flag(v[2 + i]));
        let [saturation, trim]: [f32; 2] = core::array::from_fn(|i| number(v[11 + i]));
        let white: [f32; 3] = core::array::from_fn(|i| number(v[13 + i]));
        let [smoothing, dt_ms]: [f32; 2] = core::array::from_fn(|i| number(v[16 + i]));
        let (blur, mode, set): (i32, i32, i32) = (number(v[18]), number(v[19]), number(v[20]));
        let params_finish = FinishParams {
            deadband: number(v[21]),
            black_cut: number(v[22]),
            dither: flag(v[23]),
        };
        let zones: Picture = core::array::from_fn(|z| core::array::from_fn(|c| number(v[24 + z * 3 + c])));
        let (converged, reused) = (flag(v[96]), flag(v[97]));
        let want = hex(v[98]);
        if reset {
            strip.state.shown_valid = false;
        }
        let params = TargetParams {
            table: &strip.table,
            single: (mode >= 0).then(|| (single::zone_mask(set), single::Mode::from_index(mode).expect("a mode"))),
            zones: &zones,
            generation,
            smooth: mix::smooth_info(&strip.table, strip.smooth_percent),
            vivid,
            saturation,
            white,
            linear_light: linear.then_some(&light),
            blur,
            span: strip.span,
            dark_outside,
            trim,
            testing,
            slid: interpolated.then_some(settled),
            smoothing,
            dt_ms,
            reference_ms: 1000.0 / 30.0,
            finish: params_finish,
            pixels: if white_min { Pixels::Rgbw } else { Pixels::Rgb },
        };
        let mut scratch = vec![[0; 3]; mix::blur_scratch_len(strip.table.len(), strip.span)];
        let mut buffers = TargetBuffers {
            wanted: &mut strip.wanted,
            shown: &mut strip.shown,
            finish: finish_buffers.then_some(FinishBuffers {
                held: &mut strip.held,
                residual: &mut strip.residual,
                dark: &mut strip.dark,
                out: &mut strip.finished,
            }),
            blur_scratch: &mut scratch,
        };
        let mut out = vec![0; strip.table.len() * 4];
        let (length, kept) = output::tick(&params, &mut strip.state, &mut buffers, &mut out);
        assert_eq!(length, want.len(), "tick {ticks}: length");
        for (i, (&got, &want)) in out[..length].iter().zip(&want).enumerate() {
            assert!(got.abs_diff(want) <= 1, "tick {ticks}, byte {i}: {got}, want {want}");
            off += usize::from(got != want);
        }
        bytes += length;
        assert_eq!(
            (strip.state.converged, kept),
            (converged, reused),
            "tick {ticks}: state"
        );
        ticks += 1;
    }
    assert_eq!(ticks, 480);
    println!("{off} of {bytes} bytes differ by one");
    assert!(off * 100 < bytes, "{off} of {bytes} bytes differ");
}

/// Each strip's TV part.
fn span_of_strips() -> impl Iterator<Item = Option<(i32, i32)>> {
    TICKS.lines().filter_map(|line| line.strip_prefix("SPAN ")).map(|rest| {
        let mut v = rest.split_ascii_whitespace();
        let (first, last): (i32, i32) = (number(v.next().expect("first")), number(v.next().expect("last")));
        (first >= 0).then_some((first, last))
    })
}
