//! The finishing stage, after every timing stage and just before rounding: a near-black cut-off (with one level of
//! hysteresis), a deadband that holds small changes back, and dithering that carries the rounding error while colours
//! move. Independent implementation: `tools/reference/finish.py`.

use crate::frame::Rgbf;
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
    pub held: &'a mut [Rgbf],
    /// The carried rounding error.
    pub residual: &'a mut [Rgbf],
    /// Whether the LED is cut off.
    pub dark: &'a mut [bool],
    /// The result: whole levels as floats.
    pub out: &'a mut [Rgbf],
}

/// Finishes `current` into `buffers.out`. `moving`: the colours are still changing; `fresh`: the remembered state is not
/// valid (first frame, or the settings changed).
pub fn finish(current: &[Rgbf], buffers: &mut FinishBuffers<'_>, params: FinishParams, moving: bool, fresh: bool) {
    let cut = num::int(params.black_cut);
    let use_cut = params.black_cut > 0;
    let use_band = params.deadband > 0.0;
    let dither = params.dither && moving;
    let zipped = current
        .iter()
        .zip(buffers.held.iter_mut())
        .zip(buffers.residual.iter_mut())
        .zip(buffers.dark.iter_mut())
        .zip(buffers.out.iter_mut());
    for ((((colour, held), residual), dark), out) in zipped {
        let colour = colour.map(num::clamp_colour);
        let was_dark = *dark;
        *dark = if use_cut {
            let brightest = colour[0].max(colour[1]).max(colour[2]);
            if fresh {
                brightest < cut
            } else if was_dark {
                brightest < cut + 1.0
            } else {
                brightest < cut
            }
        } else {
            false
        };
        if *dark {
            (*held, *residual, *out) = ([0.0; 3], [0.0; 3], [0.0; 3]);
            continue;
        }
        let restart = fresh || was_dark; // coming back from dark: take the colour as it is
        for (((&x, held), error), out) in colour.iter().zip(held).zip(residual).zip(out) {
            if restart {
                *held = x;
                *error = 0.0;
            } else if !(use_band && x >= 1.0 && *held >= 1.0 && (x - *held).abs() <= params.deadband) {
                *held = x;
            }
            let value = if dither {
                let total = *held + *error;
                // never negative here (the colour is >= 0 and the error >= -0.5), so truncating rounds half up
                let rounded = libm::truncf(total + 0.5);
                *error = total - rounded;
                rounded
            } else {
                *error = 0.0;
                libm::truncf(*held + 0.5)
            };
            *out = num::clamp_colour(value);
        }
    }
}
