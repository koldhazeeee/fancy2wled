//! Everything done to one target's LEDs in an output tick, between "the picture to show" and the bytes that go to the
//! network: mixing from the zones, the target's own colour steps, easing over time, the finishing stage and packing.
//! The caller owns the buffers, so a tick never allocates.

use crate::ddp::Pixels;
use crate::finish::{self, FinishBuffers, FinishParams};
use crate::frame::{Picture, Rgbf};
use crate::layout::Entry;
use crate::level::{self, Colour, Level};
use crate::mix::{self, LinearLight, SmoothInfo};
use crate::num;
use crate::single;
use crate::timing;

/// 1.0 for a target's brightness and for an easing step.
const ONE: f32 = 32_768.0;

/// A share between 0 and `most` in 32768ths.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to a small positive number first"
)]
const fn share(value: f32, most: f32) -> u32 {
    (value.clamp(0.0, most) * ONE + 0.5) as u32
}

/// `wanted` at a target's brightness, `trim` being in 32768ths (at most 2.0).
fn at_brightness(wanted: Level, trim: u32) -> Level {
    Level::try_from((u32::from(wanted) * trim + (1 << 14)) >> 15).unwrap_or(Level::MAX)
}

/// Moves every shown channel `step` 32768ths of the way to its goal; the largest distance there was.
fn ease_toward(current: &mut [Colour], target: &[Colour], step: i32, goal: impl Fn(Level) -> Level) -> i32 {
    let mut worst = 0_i32;
    for (shown, wanted) in current.iter_mut().zip(target) {
        for (shown, &wanted) in shown.iter_mut().zip(wanted) {
            let distance = i32::from(goal(wanted)) - i32::from(*shown);
            // lies between the two, so it is a level
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "between two levels"
            )]
            let moved = (i32::from(*shown) + ((distance * step + (1 << 14)) >> 15)) as Level;
            *shown = moved;
            worst = worst.max(distance.abs());
        }
    }
    worst
}

/// One easing step of the shown colours toward `target * trim`: `current += (wanted - current) * (1 - decay)`.
/// Returns the largest distance still left, in colour levels (0.5 or less: nothing visible left to ease).
#[must_use]
pub fn ease(current: &mut [Colour], target: &[Colour], trim: f32, decay: f32) -> f32 {
    let step = i32::try_from(share(1.0 - decay, 1.0)).unwrap_or(0);
    let worst = if num::exactly(trim, 1.0) {
        ease_toward(current, target, step, |wanted| wanted)
    } else {
        let trim = share(trim, 2.0);
        ease_toward(current, target, step, |wanted| at_brightness(wanted, trim))
    };
    level::decimal(Level::try_from(worst).unwrap_or(Level::MAX)) * decay
}

/// `current = target * trim`, without easing.
pub fn scale(current: &mut [Colour], target: &[Colour], trim: f32) {
    if num::exactly(trim, 1.0) && current.len() == target.len() {
        current.copy_from_slice(target);
        return;
    }
    let trim = share(trim, 2.0);
    for (shown, wanted) in current.iter_mut().zip(target) {
        for (shown, &wanted) in shown.iter_mut().zip(wanted) {
            *shown = at_brightness(wanted, trim);
        }
    }
}

/// Moves the shown colours toward `goal` of the wanted ones and writes their bytes in the same pass, so the strip is
/// read once. Returns the largest distance there was.
fn advance_into(
    current: &mut [Colour],
    target: &[Colour],
    step: i32,
    goal: impl Fn(Level) -> Level,
    out: &mut [[u8; 3]],
) -> i32 {
    let mut worst = 0_i32;
    for ((shown, wanted), bytes) in current.iter_mut().zip(target).zip(out) {
        for ((shown, &wanted), byte) in shown.iter_mut().zip(wanted).zip(bytes) {
            let distance = i32::from(goal(wanted)) - i32::from(*shown);
            // lies between the two, so it is a level
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "between two levels"
            )]
            let moved = (i32::from(*shown) + ((distance * step + (1 << 14)) >> 15)) as Level;
            *shown = moved;
            *byte = level::byte(moved);
            worst = worst.max(distance.abs());
        }
    }
    worst
}

/// [`advance_into`] going the whole way: what is shown becomes the goal, so it need not be read.
fn jump_into(current: &mut [Colour], target: &[Colour], goal: impl Fn(Level) -> Level, out: &mut [[u8; 3]]) {
    for ((shown, wanted), bytes) in current.iter_mut().zip(target).zip(out) {
        for ((shown, &wanted), byte) in shown.iter_mut().zip(wanted).zip(bytes) {
            let moved = goal(wanted);
            *shown = moved;
            *byte = level::byte(moved);
        }
    }
}

/// The usual strip's output, RGB without the finishing stage: one easing step (`decay` of the distance left; `None`
/// goes straight to the wanted colours) and the bytes. Returns the distance still left, in colour levels, and the
/// bytes written.
#[must_use]
pub fn ease_into_rgb(
    current: &mut [Colour],
    target: &[Colour],
    trim: f32,
    decay: Option<f32>,
    out: &mut [u8],
) -> (f32, usize) {
    let (bytes, _) = out.as_chunks_mut::<3>();
    let written = bytes.len().min(current.len()).min(target.len()) * 3;
    let whole = num::exactly(trim, 1.0);
    let trim = share(trim, 2.0);
    let Some(decay) = decay else {
        // straight to the wanted colours: what most ticks do while the picture is predicted or interpolated
        if whole {
            jump_into(current, target, |wanted| wanted, bytes);
        } else {
            jump_into(current, target, |wanted| at_brightness(wanted, trim), bytes);
        }
        return (0.0, written);
    };
    let step = i32::try_from(share(1.0 - decay, 1.0)).unwrap_or(0);
    let worst = if whole {
        advance_into(current, target, step, |wanted| wanted, bytes)
    } else {
        advance_into(current, target, step, |wanted| at_brightness(wanted, trim), bytes)
    };
    let left = level::decimal(Level::try_from(worst).unwrap_or(Level::MAX)) * decay;
    (left, written)
}

/// Rounds the colours to bytes: RGB, or RGBW with the common part of the three moved to white. Returns the bytes
/// written: whole LEDs, as many as fit.
pub fn pack(colours: &[Colour], pixels: Pixels, out: &mut [u8]) -> usize {
    match pixels {
        Pixels::Rgb => {
            let (leds, _) = out.as_chunks_mut::<3>();
            for (led, colour) in leds.iter_mut().zip(colours) {
                // one byte at a time: assembling the three first costs more than it saves on this chip
                for (byte, &value) in led.iter_mut().zip(colour) {
                    *byte = level::byte(value);
                }
            }
            leds.len().min(colours.len()) * 3
        }
        Pixels::Rgbw => {
            let (leds, _) = out.as_chunks_mut::<4>();
            for (led, colour) in leds.iter_mut().zip(colours) {
                let [r, g, b] = colour.map(level::byte);
                let white = r.min(g).min(b);
                *led = [r - white, g - white, b - white, white];
            }
            leds.len().min(colours.len()) * 4
        }
    }
}

/// What one target is to show in this tick.
pub struct TargetParams<'a> {
    /// The per-LED table.
    pub table: &'a [Entry],
    /// A single-colour light: every LED shows the colour of these zones in this way.
    pub single: Option<(u32, single::Mode)>,
    /// The picture: every zone's colour, already adjusted, boosted or slid in time.
    pub zones: &'a Picture,
    /// The settings generation: when it changes, nothing is reused.
    pub generation: u32,
    /// How the strip beyond the TV eases.
    pub smooth: SmoothInfo,
    /// Blend along the colour wheel.
    pub vivid: bool,
    /// The target's own saturation (1 = untouched).
    pub saturation: f32,
    /// The target's white balance (1 = untouched).
    pub white: Rgbf,
    /// Mix and blur in linear light (ignored with vivid blending).
    pub linear_light: Option<&'a LinearLight>,
    /// Blur along the picture part, in LEDs (0 = off).
    pub blur: i32,
    /// The TV part of the strip.
    pub span: Option<(i32, i32)>,
    /// Switch off the LEDs outside the TV part.
    pub dark_outside: bool,
    /// The target's brightness.
    pub trim: f32,
    /// The zones are a test pattern: the wanted colours are not kept for reuse.
    pub testing: bool,
    /// Set when the zones were already slid in time (motion, adaptive or predict), so nothing eases on top; true once
    /// that sliding has reached the newest picture.
    pub slid: Option<bool>,
    /// "Smoothing over time" (0..=0.95).
    pub smoothing: f32,
    /// Time since the previous tick.
    pub dt_ms: f32,
    /// The tick the smoothing setting refers to.
    pub reference_ms: f32,
    /// The finishing stage.
    pub finish: FinishParams,
    /// RGB or RGBW.
    pub pixels: Pixels,
}

/// What a target keeps between ticks, besides its buffers.
#[derive(Clone)]
pub struct TargetState {
    last_zones: Picture,
    wanted_valid: bool,
    wanted_len: usize,
    wanted_generation: u32,
    /// The shown colours are valid. False: the next tick shows the wanted colours at once.
    pub shown_valid: bool,
    /// After a tick: nothing visible is left to ease or slide.
    pub converged: bool,
    finish_generation: Option<u32>,
}

impl Default for TargetState {
    fn default() -> Self {
        Self {
            last_zones: [[0.0; 3]; 24],
            wanted_valid: false,
            wanted_len: 0,
            wanted_generation: 0,
            shown_valid: false,
            converged: false,
            finish_generation: None,
        }
    }
}

impl TargetState {
    /// The finishing buffers were freed or newly made: their contents are not valid.
    pub fn forget_finish(&mut self) {
        self.finish_generation = None;
    }
}

/// One target's working memory; every slice but the scratch as long as the strip.
pub struct TargetBuffers<'a> {
    /// The colours mixed from the zones, before easing.
    pub wanted: &'a mut [Colour],
    /// The colours shown.
    pub shown: &'a mut [Colour],
    /// The finishing stage's memory, only while it is on.
    pub finish: Option<FinishBuffers<'a>>,
    /// Room for [`mix::blur_scratch_len`] colours; no blur when too short.
    pub blur_scratch: &'a mut [Colour],
}

/// The wanted colours: the zones mixed onto the LEDs with the target's own steps.
fn mix_wanted(params: &TargetParams<'_>, wanted: &mut [Colour], scratch: &mut [Colour]) {
    let mut blurred = false;
    if let Some((mask, mode)) = params.single {
        wanted.fill(level::colour(single::colour(params.zones, mask, mode)));
    } else if let Some(light) = params.linear_light.filter(|_| !params.vivid) {
        // mix and blur in linear light, then back to the usual encoding
        let zones = mix::levels(params.zones).map(|z| z.map(|v| light.decode(v)));
        mix::apply_table(params.table, &zones, wanted, &params.smooth, false);
        mix::blur(wanted, params.span, params.blur, scratch);
        for v in wanted.as_flattened_mut() {
            *v = light.encode(*v);
        }
        blurred = true;
    } else {
        let zones = mix::levels(params.zones);
        mix::apply_table(params.table, &zones, wanted, &params.smooth, params.vivid);
    }
    mix::saturate(wanted, params.saturation);
    mix::white_balance(wanted, params.white);
    if params.single.is_none() {
        if !blurred {
            mix::blur(wanted, params.span, params.blur, scratch);
        }
        if params.dark_outside {
            mix::dark_outside(wanted, params.span);
        }
    }
}

/// Runs the chain and writes the bytes. Returns how many, and whether the wanted colours were kept from the tick before
/// (same picture, settings and length).
pub fn tick(
    params: &TargetParams<'_>,
    state: &mut TargetState,
    buffers: &mut TargetBuffers<'_>,
    out: &mut [u8],
) -> (usize, bool) {
    let count = buffers.wanted.len();
    let reused = !params.testing
        && state.wanted_valid
        && state.wanted_len == count
        && state.wanted_generation == params.generation
        && num::same_picture(&state.last_zones, params.zones);
    if !reused {
        mix_wanted(params, buffers.wanted, buffers.blur_scratch);
        state.last_zones = *params.zones;
        state.wanted_valid = !params.testing;
        state.wanted_len = count;
        state.wanted_generation = params.generation;
    }
    let fresh = !state.shown_valid;
    // How the shown colours get to the wanted ones: straight there (nothing valid is shown, or the picture is already
    // slid in time and nothing eases on top), or by one easing step that leaves `decay` of the way.
    let slid = params.slid.filter(|_| !params.testing);
    let decay =
        (!fresh && slid.is_none()).then(|| timing::smooth_decay(params.smoothing, params.dt_ms, params.reference_ms));
    state.shown_valid = true;
    // less than half a colour step away: nothing visible left to smooth
    let converged = |left: f32| match decay {
        Some(_) => left < 0.5,
        None if fresh => params.slid.unwrap_or(true),
        None => slid.unwrap_or(true),
    };
    let finishing = buffers.finish.as_mut().filter(|_| params.finish.active());
    let written = if finishing.is_none() && params.pixels == Pixels::Rgb {
        let (left, written) = ease_into_rgb(buffers.shown, buffers.wanted, params.trim, decay, out);
        state.converged = converged(left);
        written
    } else {
        state.converged = converged(if let Some(decay) = decay {
            ease(buffers.shown, buffers.wanted, params.trim, decay)
        } else {
            scale(buffers.shown, buffers.wanted, params.trim);
            0.0
        });
        match finishing {
            Some(finishing) => {
                let restart = fresh || state.finish_generation != Some(params.generation);
                finish::finish(buffers.shown, finishing, params.finish, !state.converged, restart);
                state.finish_generation = Some(params.generation);
                pack(finishing.out, params.pixels, out)
            }
            None => pack(buffers.shown, params.pixels, out),
        }
    };
    (written, reused)
}
