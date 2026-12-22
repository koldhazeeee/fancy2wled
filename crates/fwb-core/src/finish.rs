//! The finishing stage, after every timing stage and just before rounding: a near-black cut-off (with one level of
//! hysteresis), a deadband that holds small changes back, and dithering that carries the rounding error while colours
//! move. Independent implementation: `tools/reference/finish.py`.

use crate::level::{self, Colour, Level};
use crate::num;

/// The three settings; all off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FinishParams {
    /// Anti-flicker hold in levels (0 = off).
    pub deadband: f32,
    /// A LED whose brightest channel is below this goes dark (0 = off).
    pub black_cut: i32,
    /// Carry the rounding error to the next frame while colours move.
    pub dither: bool,
}

impl FinishParams {
    /// Whether any part does something.
    #[must_use]
    pub fn active(&self) -> bool {
        self.deadband > 0.0 || self.black_cut > 0 || self.dither
    }
}

/// What the stage remembers per LED, all as long as the strip.
pub struct FinishBuffers<'a> {
    /// The colour shown last.
    pub held: &'a mut [Colour],
    /// The carried rounding error, in the colour format's fractions of a level (half a level at most).
    pub residual: &'a mut [[i8; 3]],
    /// Whether the LED is cut off.
    pub dark: &'a mut [bool],
    /// The result: whole levels.
    pub out: &'a mut [Colour],
}

/// The settings in the colour format.
#[derive(Clone, Copy)]
struct Limits {
    cut: Level,
    band: Level,
    fresh: bool,
}

/// The stage with each part switched on or off when the program is built: one loop for every combination, so no LED
/// asks which parts are on.
fn run<const CUT: bool, const BAND: bool, const DITHER: bool>(
    current: &[Colour],
    buffers: &mut FinishBuffers<'_>,
    limits: Limits,
) {
    let zipped = current
        .iter()
        .zip(buffers.held.iter_mut())
        .zip(buffers.residual.iter_mut())
        .zip(buffers.dark.iter_mut())
        .zip(buffers.out.iter_mut());
    for ((((colour, held), residual), dark), out) in zipped {
        let colour = colour.map(|c| c.min(level::FULL));
        let was_dark = CUT && *dark;
        if CUT {
            let brightest = colour[0].max(colour[1]).max(colour[2]);
            // coming back from dark takes one level more than going dark did
            let threshold = if !limits.fresh && was_dark {
                limits.cut.saturating_add(level::STEP)
            } else {
                limits.cut
            };
            if brightest < threshold {
                *dark = true;
                (*held, *residual, *out) = ([0; 3], [0; 3], [0; 3]);
                continue;
            }
        }
        *dark = false;
        // coming back from dark: take the colour as it is
        let restart = limits.fresh || was_dark;
        if restart {
            *residual = [0; 3];
        }
        for (((&x, held), error), out) in colour.iter().zip(held).zip(residual).zip(out) {
            let keep = BAND && !restart && x >= level::STEP && *held >= level::STEP && x.abs_diff(*held) <= limits.band;
            let value = if keep { *held } else { x };
            *held = value;
            let whole = if DITHER {
                let total = i32::from(value) + i32::from(*error);
                // round half up; never below zero, the error being at least minus half a level
                let rounded = (total + i32::from(level::HALF)) >> level::SHIFT;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "what rounding leaves is within half a level, and the level is not negative"
                )]
                let (left, rounded) = ((total - (rounded << level::SHIFT)) as i8, rounded as Level);
                *error = left;
                rounded
            } else {
                *error = 0;
                (value + level::HALF) >> level::SHIFT
            };
            *out = whole.min(255) << level::SHIFT;
        }
    }
}

/// Finishes `current` into `buffers.out`. `moving`: the colours are still changing; `fresh`: the remembered state is not
/// valid (first frame, or the settings changed).
pub fn finish(current: &[Colour], buffers: &mut FinishBuffers<'_>, params: FinishParams, moving: bool, fresh: bool) {
    let limits = Limits {
        cut: level::level(num::int(params.black_cut)),
        band: level::level(params.deadband),
        fresh,
    };
    let cut = params.black_cut > 0;
    let band = params.deadband > 0.0;
    match (cut, band, params.dither && moving) {
        (false, false, false) => run::<false, false, false>(current, buffers, limits),
        (false, false, true) => run::<false, false, true>(current, buffers, limits),
        (false, true, false) => run::<false, true, false>(current, buffers, limits),
        (false, true, true) => run::<false, true, true>(current, buffers, limits),
        (true, false, false) => run::<true, false, false>(current, buffers, limits),
        (true, false, true) => run::<true, false, true>(current, buffers, limits),
        (true, true, false) => run::<true, true, false>(current, buffers, limits),
        (true, true, true) => run::<true, true, true>(current, buffers, limits),
    }
}
