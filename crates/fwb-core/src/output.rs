//! Everything done to one target's LEDs in an output tick, between "the picture to show" and the bytes that go to the
//! network: mixing from the zones, the target's own colour steps, easing over time, the finishing stage and packing.
//! The caller owns the buffers, so a tick never allocates.

use crate::ddp::Pixels;
use crate::finish::{self, FinishBuffers, FinishParams};
use crate::frame::{Picture, Rgbf};
use crate::layout::Entry;
use crate::mix::{self, LinearLight, SmoothInfo};
use crate::num;
use crate::single;
use crate::timing;

/// One easing step of the shown colours toward `target * trim`: `current += (wanted - current) * (1 - decay)`.
/// Returns the largest distance still left (0.5 or less: nothing visible left to ease).
#[must_use]
pub fn ease(current: &mut [Rgbf], target: &[Rgbf], trim: f32, decay: f32) -> f32 {
    let step = 1.0 - decay;
    let mut worst = 0.0_f32;
    for (shown, &wanted) in current.as_flattened_mut().iter_mut().zip(target.as_flattened()) {
        let distance = wanted * trim - *shown;
        *shown += distance * step;
        worst = worst.max(distance.abs());
    }
    worst * decay
}

/// `current = target * trim`, without easing.
pub fn scale(current: &mut [Rgbf], target: &[Rgbf], trim: f32) {
    for (shown, &wanted) in current.as_flattened_mut().iter_mut().zip(target.as_flattened()) {
        *shown = wanted * trim;
    }
}

/// Rounds the colours to bytes: RGB, or RGBW with the common part of the three moved to white. Returns the bytes
/// written.
pub fn pack(colours: &[Rgbf], pixels: Pixels, out: &mut [u8]) -> usize {
    let mut bytes = out.iter_mut();
    let mut written = 0;
    for colour in colours {
        let [r, g, b] = colour.map(num::level);
        let w = r.min(g).min(b);
        let led: &[u8] = match pixels {
            Pixels::Rgbw => &[r - w, g - w, b - w, w],
            Pixels::Rgb => &[r, g, b],
        };
        for &value in led {
            let Some(slot) = bytes.next() else { return written };
            *slot = value;
            written += 1;
        }
    }
    written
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
    pub wanted: &'a mut [Rgbf],
    /// The colours shown.
    pub shown: &'a mut [Rgbf],
    /// The finishing stage's memory, only while it is on.
    pub finish: Option<FinishBuffers<'a>>,
    /// Room for [`mix::blur_scratch_len`] colours; no blur when too short.
    pub blur_scratch: &'a mut [Rgbf],
}

/// The wanted colours: the zones mixed onto the LEDs with the target's own steps.
fn mix_wanted(params: &TargetParams<'_>, wanted: &mut [Rgbf], scratch: &mut [Rgbf]) {
    let mut blurred = false;
    if let Some((mask, mode)) = params.single {
        wanted.fill(single::colour(params.zones, mask, mode));
    } else if let Some(light) = params.linear_light.filter(|_| !params.vivid) {
        // mix and blur in linear light, then back to the usual encoding
        let zones = params.zones.map(|z| z.map(|v| light.decode(v)));
        mix::apply_table(params.table, &zones, wanted, &params.smooth, false);
        mix::blur(wanted, params.span, params.blur, scratch);
        for v in wanted.as_flattened_mut() {
            *v = light.encode(*v);
        }
        blurred = true;
    } else {
        mix::apply_table(params.table, params.zones, wanted, &params.smooth, params.vivid);
    }
    mix::saturate(wanted, params.saturation);
    if params.white.iter().any(|&gain| !num::exactly(gain, 1.0)) {
        for led in wanted.iter_mut() {
            for (c, gain) in led.iter_mut().zip(params.white) {
                *c *= gain;
            }
        }
    }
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
    if fresh {
        scale(buffers.shown, buffers.wanted, params.trim);
        state.shown_valid = true;
        state.converged = params.slid.unwrap_or(true);
    } else if let Some(settled) = params.slid.filter(|_| !params.testing) {
        // the picture is already slid in time: no easing on top of it
        scale(buffers.shown, buffers.wanted, params.trim);
        state.converged = settled;
    } else {
        let decay = timing::smooth_decay(params.smoothing, params.dt_ms, params.reference_ms);
        // less than half a colour step away: nothing visible left to smooth
        state.converged = ease(buffers.shown, buffers.wanted, params.trim, decay) < 0.5;
    }
    let finishing = buffers.finish.as_mut().filter(|_| params.finish.active());
    let written = match finishing {
        Some(finishing) => {
            let restart = fresh || state.finish_generation != Some(params.generation);
            finish::finish(buffers.shown, finishing, params.finish, !state.converged, restart);
            state.finish_generation = Some(params.generation);
            pack(finishing.out, params.pixels, out)
        }
        None => pack(buffers.shown, params.pixels, out),
    };
    (written, reused)
}
