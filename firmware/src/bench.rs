//! The hot paths of the relay, timed on the board: the same cases and the same made-up input as the C++ benchmark
//! (`bench/bench_cases.cpp` at the
//! v0.5.4 tag), printed in the same form so `bench/run_board.py` reads it.
//!
//! ```text
//! cargo build --release --features bench --bin fwb-bench
//! ```
//!
//! Written into the spare slot it never confirms itself, so the next restart brings the relay back.

use std::hint::black_box;
use std::time::{Duration, Instant};

use fwb_core::ddp::{self, Pixels};
use fwb_core::finish::{self, FinishBuffers, FinishParams};
use fwb_core::frame::{self, Picture, Rgb, ZONES, Zones};
use fwb_core::layout::{self, Edge, Entry, Geometry, Loop};
use fwb_core::level::{self, Colour};
use fwb_core::mix::{self, SmoothInfo};
use fwb_core::{govee, look, output, tv};

/// A typical long strip.
const LEDS: usize = 266;
/// Pictures rotated through, so no case sees the same input twice in a row.
const PICTURES: usize = 8;
const REPEATS: usize = 9;
const PASSES: usize = 3;
/// About how long one repetition takes, in seconds.
const TARGET: f64 = 0.040;
const SPAN: Option<(i32, i32)> = Some((40, 225));

/// Two real frames from a Sync Box, 88 and 91 bytes.
const FRAME_88: &str = "55aa5a5300c934219ae71786219ce311358e2953a732923554a035962848a52b883052a637942b49a2378f364fbb32912e55b92d923548a336932f57a73390344ab52590374da72a882b4abd368d3356ba2c90374da62b8b";
const FRAME_91: &str = "55aa5a56001b39004d2e92721063fb004b2a94c1bfd04fb0f99d3dc1a7d04cb2e29c3fdbbad64ab1f89f3cc7a1cd57a8e19a22c6a2cd50b3e28126c2a2d64bb0f89f3cdfb3c04aade79e3edba1ce51b0e18723dfbad256aafc8338";

/// The C++ benchmark's generator, so both see the same pictures.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

fn hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

struct Input {
    frames: [Vec<u8>; 2],
    bytes: [Zones; PICTURES],
    pictures: [Picture; PICTURES],
    linear: Vec<Entry>,
    looped: Vec<Entry>,
    smooth_linear: SmoothInfo,
    smooth_loop: SmoothInfo,
    segments: [Rgb; 50],
}

impl Input {
    fn new() -> Self {
        let mut rng = Rng(12345);
        let mut bytes = [[[0_u8; 3]; ZONES]; PICTURES];
        let mut pictures = [[[0.0_f32; 3]; ZONES]; PICTURES];
        for (byte, picture) in bytes.iter_mut().zip(pictures.iter_mut()) {
            let base = 30 + rng.next() % 150;
            for (byte, value) in byte.iter_mut().zip(picture.iter_mut()) {
                for (c, (byte, value)) in (0_u32..).zip(byte.iter_mut().zip(value.iter_mut())) {
                    let level = (base + rng.next() % 90 + c * 8).saturating_sub(40).min(255);
                    *byte = u8::try_from(level).unwrap_or(u8::MAX);
                    let part = u16::try_from(rng.next() % 100).unwrap_or(0);
                    *value = f32::from(*byte) + f32::from(part) / 100.0;
                }
            }
        }
        let mut linear = vec![Entry::default(); LEDS];
        layout::linear(&mut linear, false, SPAN, Edge::Top, Geometry::First);
        let mut looped = vec![Entry::default(); LEDS];
        let around = Loop {
            start_corner: 0,
            counter_clockwise: false,
            sides: None,
            shift: 0,
            aspect: (16, 9),
        };
        if !layout::looped(&mut looped, around, Geometry::First) {
            println!("no loop layout");
        }
        let smooth_linear = mix::smooth_info(&linear, 100);
        let smooth_loop = mix::smooth_info(&looped, 100);
        let mut segments = [[0_u8; 3]; 50];
        for value in segments.as_flattened_mut() {
            *value = rng.next().to_le_bytes()[0];
        }
        Self {
            frames: [hex(FRAME_88), hex(FRAME_91)],
            bytes,
            pictures,
            linear,
            looped,
            smooth_linear,
            smooth_loop,
            segments,
        }
    }

    fn picture(&self, n: usize) -> &Picture {
        self.pictures.get(n % PICTURES).unwrap_or(&[[0.0; 3]; ZONES])
    }
}

/// A strip's working memory.
struct Strip {
    wanted: Vec<Colour>,
    shown: Vec<Colour>,
    out: Vec<Colour>,
    held: Vec<Colour>,
    residual: Vec<[i8; 3]>,
    scratch: Vec<Colour>,
    dark: Vec<bool>,
    payload: Vec<u8>,
}

impl Strip {
    fn new(input: &Input) -> Self {
        let black = vec![[0; 3]; LEDS];
        let mut wanted = black.clone();
        let zones = mix::levels(input.picture(0));
        mix::apply_table(&input.linear, &zones, &mut wanted, &input.smooth_linear, false);
        Self {
            shown: wanted.clone(),
            wanted,
            out: black.clone(),
            held: black.clone(),
            residual: vec![[0; 3]; LEDS],
            scratch: vec![[0; 3]; 2 * LEDS],
            dark: vec![false; LEDS],
            payload: vec![0; LEDS * 4],
        }
    }

    fn mix(&mut self, input: &Input, n: usize, vivid: bool) {
        mix::apply_table(
            &input.linear,
            &mix::levels(input.picture(n)),
            &mut self.wanted,
            &input.smooth_linear,
            vivid,
        );
    }

    fn finish(&mut self, params: FinishParams, fresh: bool) {
        let mut buffers = FinishBuffers {
            held: &mut self.held,
            residual: &mut self.residual,
            dark: &mut self.dark,
            out: &mut self.out,
        };
        finish::finish(&self.shown, &mut buffers, params, true, fresh);
    }

    /// The last steps of a plain RGB tick, as the relay runs them.
    fn ease_and_pack(&mut self) -> (f32, usize) {
        output::ease_into_rgb(&mut self.shown, &self.wanted, 0.9, Some(0.5), &mut self.payload)
    }

    fn pack(&mut self, pixels: Pixels) -> usize {
        output::pack(&self.shown, pixels, &mut self.payload)
    }
}

const FINISH: FinishParams = FinishParams {
    deadband: 2.0,
    black_cut: 4,
    dither: true,
};

/// The mix with every per-strip step of a "rich" setup.
fn colour_steps(strip: &mut Strip, input: &Input, n: usize) {
    strip.mix(input, n, true);
    mix::saturate(&mut strip.wanted, 1.3);
    mix::blur(&mut strip.wanted, SPAN, 8, &mut strip.scratch);
    mix::dark_outside(&mut strip.wanted, SPAN);
}

type Case = (&'static str, fn(&Input, &mut Strip, usize));

const CASES: &[Case] = &[
    ("classify_frame_88", |input, _, _| {
        black_box(frame::classify(black_box(&input.frames[0])));
    }),
    ("classify_frame_91", |input, _, _| {
        black_box(frame::classify(black_box(&input.frames[1])));
    }),
    ("black_frame", |input, _, n| {
        let mut tracker = tv::BlackTracker::default();
        if let Some(zones) = input.bytes.get(n % PICTURES) {
            tracker.frame(black_box(zones), u32::try_from(n).unwrap_or(0));
        }
        black_box(tracker.is_off(100, 10));
    }),
    ("adjust_zones_default", |input, _, n| {
        black_box(look::adjust(black_box(input.picture(n)), 0.5, 1.0, 1.0));
    }),
    ("adjust_zones_gamma", |input, _, n| {
        black_box(look::adjust(black_box(input.picture(n)), 1.0, 1.2, 1.3));
    }),
    ("apply_table_linear", |input, strip, n| {
        strip.mix(input, n, false);
        black_box(&strip.wanted);
    }),
    ("apply_table_loop", |input, strip, n| {
        mix::apply_table(
            &input.looped,
            &mix::levels(input.picture(n)),
            &mut strip.wanted,
            &input.smooth_loop,
            false,
        );
        black_box(&strip.wanted);
    }),
    ("apply_table_vivid", |input, strip, n| {
        strip.mix(input, n, true);
        black_box(&strip.wanted);
    }),
    ("saturate_266", |_, strip, _| {
        strip.out.copy_from_slice(&strip.wanted);
        mix::saturate(&mut strip.out, black_box(1.3));
        black_box(&strip.out);
    }),
    ("blur_266", |_, strip, _| {
        strip.out.copy_from_slice(&strip.wanted);
        mix::blur(&mut strip.out, SPAN, black_box(8), &mut strip.scratch);
        black_box(&strip.out);
    }),
    ("dark_outside_266", |_, strip, _| {
        strip.out.copy_from_slice(&strip.wanted);
        mix::dark_outside(&mut strip.out, black_box(SPAN));
        black_box(&strip.out);
    }),
    ("ease_266", |_, strip, n| {
        if let Some(led) = strip.wanted.get_mut(n % LEDS) {
            let three = 3 * level::STEP;
            led[0] = if n & 1 == 1 {
                led[0].saturating_add(three)
            } else {
                led[0].saturating_sub(three)
            };
        }
        black_box(output::ease(&mut strip.shown, &strip.wanted, 0.9, 0.5));
    }),
    ("finish_all_266", |_, strip, n| {
        strip.finish(FINISH, n == 0);
        black_box(&strip.out);
    }),
    ("pack_rgb_266", |_, strip, _| {
        black_box(strip.pack(Pixels::Rgb));
    }),
    ("pack_rgbw_266", |_, strip, _| {
        black_box(strip.pack(Pixels::Rgbw));
    }),
    ("tick_minimal_266", |input, strip, n| {
        strip.mix(input, n, false);
        black_box(strip.ease_and_pack());
    }),
    ("tick_rich_266", |input, strip, n| {
        colour_steps(strip, input, n);
        black_box(strip.ease_and_pack());
    }),
    ("tick_everything_266", |input, strip, n| {
        colour_steps(strip, input, n);
        black_box(output::ease(&mut strip.shown, &strip.wanted, 0.9, 0.5));
        strip.finish(FINISH, n == 0);
        black_box(output::pack(&strip.out, Pixels::Rgb, &mut strip.payload));
    }),
    ("govee_json_50", |input, _, _| {
        let mut json = [0; 1024];
        black_box(govee::frame_message(black_box(&input.segments), &mut json).map(str::len));
    }),
    ("ddp_header", |_, _, n| {
        let sequence = n.to_le_bytes()[0];
        let offset = u32::try_from(n & 0xFFF).unwrap_or(0);
        black_box(ddp::header(
            black_box(sequence),
            Pixels::Rgbw,
            offset,
            1440,
            n.is_multiple_of(8),
        ));
    }),
];

fn run(case: fn(&Input, &mut Strip, usize), input: &Input, strip: &mut Strip, times: usize) -> f64 {
    let from = Instant::now();
    for n in 0..times {
        case(input, strip, n);
    }
    from.elapsed().as_secs_f64()
}

/// The fastest and the middle time of one operation, in nanoseconds, and how often it ran per repetition.
fn measure(case: fn(&Input, &mut Strip, usize), input: &Input) -> (f64, f64, usize) {
    let mut strip = Strip::new(input);
    run(case, input, &mut strip, 1); // warm up the caches
    let mut times = 1;
    let times = loop {
        let took = run(case, input, &mut strip, times);
        if took >= TARGET / 4.0 || times >= 1 << 24 {
            let scaled = f64::from(u32::try_from(times).unwrap_or(1)) * TARGET / took.max(1e-6);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a positive count, far below 2^32"
            )]
            break (scaled as usize).max(1);
        }
        times *= 2;
    };
    let count = f64::from(u32::try_from(times).unwrap_or(1));
    let mut all = [0.0_f64; REPEATS];
    for one in &mut all {
        *one = run(case, input, &mut strip, times) * 1e9 / count;
        std::thread::sleep(Duration::from_millis(5)); // the idle task must get a turn
    }
    all.sort_by(f64::total_cmp);
    (all[0], all[REPEATS / 2], times)
}

fn main() {
    esp_idf_svc::sys::link_patches();
    let input = Input::new();
    std::thread::sleep(Duration::from_secs(3)); // time to open the serial port
    for _ in 0..PASSES {
        println!("BENCH_BEGIN cpu_mhz=240");
        for &(name, case) in CASES {
            let (fastest, middle, times) = measure(case, &input);
            println!("BENCH {{\"n\":\"{name}\",\"min\":{fastest:.1},\"med\":{middle:.1},\"iters\":{times}}}");
        }
        println!("BENCH_END");
    }
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}
