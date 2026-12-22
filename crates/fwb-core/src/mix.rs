//! From the 24 zone colours to the colours of a strip's LEDs: the table lookup with its easing beyond the TV, the
//! colour-wheel ("vivid") blend, and the per-strip steps that follow (saturation, blur, dark outside, linear light).

use crate::frame::{Picture, Rgbf, ZONES};
use crate::layout::{Entry, MIN_OUT_Q};
use crate::num;

/// How the two tails of a strip (the LEDs before and after the part level with the TV) ease toward the colour of the
/// zone at their end. The default eases nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SmoothInfo {
    /// The first LED with `d == 0` (level with the TV); the LED count when there is none.
    pub first_zero: usize,
    /// One past the last LED with `d == 0`; 0 when there is none.
    pub after_zero: usize,
    /// Ease length for the LEDs before `first_zero`, in `d` units.
    pub length_start: i32,
    /// Ease length for the LEDs from `after_zero` on.
    pub length_end: i32,
    /// The zone each tail eases toward, as a bit mask (0: no tail).
    pub mask_start: u32,
    /// As `mask_start`, for the far tail.
    pub mask_end: u32,
}

fn tail_length(tail: &[Entry], percent: i32) -> i32 {
    let furthest = tail.iter().map(|e| e.d).max().unwrap_or(0);
    if percent <= 0 || furthest == 0 {
        return 0;
    }
    num::round_half_up(f32::from(furthest) * num::int(percent) / 100.0).max(MIN_OUT_Q)
}

/// The zone the strip's outermost LED shows: only that one, so colours elsewhere on screen never reach the tail.
fn tail_target(outer: Option<&Entry>) -> u32 {
    outer.map_or(0, |e| 1 << u32::from(if e.f < 128 { e.a } else { e.b }))
}

/// Works out the easing of a table's tails. `percent`: 0 off, 100 reaches the end colour at the strip's end.
#[must_use]
pub fn smooth_info(table: &[Entry], percent: i32) -> SmoothInfo {
    let count = table.len();
    let first_zero = table.iter().position(|e| e.d == 0).unwrap_or(count);
    let after_zero = table.iter().rposition(|e| e.d == 0).map_or(0, |i| i + 1);
    SmoothInfo {
        first_zero,
        after_zero,
        length_start: tail_length(table.get(..first_zero).unwrap_or_default(), percent),
        length_end: tail_length(table.get(after_zero..).unwrap_or_default(), percent),
        mask_start: if first_zero > 0 && first_zero < count {
            tail_target(table.first())
        } else {
            0
        },
        mask_end: if after_zero > 0 && after_zero < count {
            tail_target(table.last())
        } else {
            0
        },
    }
}

/// The average of the zones in `mask` (bit z = zone z; 0 means every zone).
fn average_of(zones: &Picture, mask: u32) -> Rgbf {
    let mut sum = [0.0; 3];
    let mut n = 0_usize;
    for (z, zone) in zones.iter().enumerate() {
        if mask == 0 || mask & (1 << z) != 0 {
            for (s, &c) in sum.iter_mut().zip(zone) {
                *s += c;
            }
            n += 1;
        }
    }
    sum.map(|s| s / num::count(n))
}

/// Hue (degrees), saturation and value (both 0..=1).
#[derive(Clone, Copy)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}

#[expect(clippy::many_single_char_names, reason = "the usual names of colour conversions")]
fn to_hsv([r, g, b]: Rgbf) -> Hsv {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let s = if max > 0.0 { d / max } else { 0.0 };
    let h = if d <= 0.0 {
        0.0
    } else if num::exactly(max, r) {
        let mut h = (g - b) / d;
        if h < 0.0 {
            h += 6.0;
        }
        h * 60.0
    } else if num::exactly(max, g) {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    Hsv { h, s, v: max / 255.0 }
}

#[expect(clippy::many_single_char_names, reason = "the usual names of colour conversions")]
fn from_hsv(Hsv { mut h, s, v }: Hsv) -> Rgbf {
    if !(0.0..360.0).contains(&h) {
        // a blend of two hues lands in (-180, 540): one step wraps it; anything else takes the general wrap
        if (360.0..720.0).contains(&h) {
            h -= 360.0;
        } else if (-360.0..0.0).contains(&h) {
            h += 360.0;
        } else {
            h -= 360.0 * libm::floorf(h / 360.0);
        }
    }
    let mut hs = h / 60.0;
    let mut sector = num::floor_to_index(hs);
    if sector > 5 {
        sector = 0;
        hs = 0.0;
    }
    let c = v * s;
    let m = v - c;
    let even = num::count(sector & !1);
    let x = c * (1.0 - libm::fabsf((hs - even) - 1.0));
    let [r, g, b] = match sector {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    [(r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0]
}

fn blend_hsv(a: Hsv, b: Hsv, w: f32) -> Rgbf {
    let (ha, mut sa, va, hb, mut sb, vb) = (a.h, a.s, a.v, b.h, b.s, b.v);
    // black has no saturation of its own: green from black is a darker green, not a paler one
    if va < 0.02 && vb >= 0.02 {
        sa = sb;
    } else if vb < 0.02 && va >= 0.02 {
        sb = sa;
    }
    // a grey or a black has no hue worth keeping
    let has_hue_a = sa >= 0.04 && va >= 0.02;
    let has_hue_b = sb >= 0.04 && vb >= 0.02;
    let h = match (has_hue_a, has_hue_b) {
        (true, true) => {
            let mut turn = hb - ha;
            if turn > 180.0 {
                turn -= 360.0;
            } else if turn <= -180.0 {
                turn += 360.0;
            }
            ha + turn * w
        }
        (true, false) => ha,
        (false, true) => hb,
        (false, false) => 0.0,
    };
    from_hsv(Hsv {
        h,
        s: sa + (sb - sa) * w,
        v: va + (vb - va) * w,
    })
}

/// Blends two colours along the colour wheel: the hue takes the shorter way round (red, orange, yellow, green),
/// saturation and brightness blend straight. `w` = 0 gives `a`, 1 gives `b`.
#[must_use]
pub fn vivid_blend(a: Rgbf, b: Rgbf, w: f32) -> Rgbf {
    blend_hsv(to_hsv(a), to_hsv(b), w)
}

fn smoothstep(x: f32) -> f32 {
    let x = num::clamp01(x);
    x * x * (3.0 - 2.0 * x)
}

/// Mixes each LED from its two zones, converting a zone to HSV at most once per table for the vivid blend.
struct Mixer<'a> {
    zones: &'a Picture,
    vivid: bool,
    hsv: [Option<Hsv>; ZONES],
}

impl Mixer<'_> {
    fn zone(&self, index: u8) -> Rgbf {
        self.zones.get(usize::from(index)).copied().unwrap_or_default()
    }

    fn hsv(&mut self, index: u8) -> Hsv {
        let colour = self.zone(index);
        self.hsv
            .get_mut(usize::from(index))
            .map_or_else(|| to_hsv(colour), |h| *h.get_or_insert_with(|| to_hsv(colour)))
    }

    fn colour(&mut self, e: Entry) -> Rgbf {
        let a = self.zone(e.a);
        let w = f32::from(e.f) / 255.0;
        if self.vivid && e.a != e.b && e.f != 0 && e.f != 255 {
            let (ha, hb) = (self.hsv(e.a), self.hsv(e.b));
            return blend_hsv(ha, hb, w);
        }
        if e.f == 0 || e.a == e.b {
            return a;
        }
        let b = self.zone(e.b);
        [
            a[0] + (b[0] - a[0]) * w,
            a[1] + (b[1] - a[1]) * w,
            a[2] + (b[2] - a[2]) * w,
        ]
    }

    /// The LEDs of one part of the strip; `tail` is its ease length and end colour, for the parts beyond the TV.
    fn part(&mut self, table: &[Entry], out: &mut [Rgbf], tail: Option<(i32, Rgbf)>) {
        for (&entry, led) in table.iter().zip(out) {
            *led = self.colour(entry);
            if let Some((length, end)) = tail.filter(|&(length, _)| length > 0 && entry.d > 0) {
                let g = smoothstep(f32::from(entry.d) / num::int(length));
                for (c, &e) in led.iter_mut().zip(&end) {
                    *c += (e - *c) * g;
                }
            }
        }
    }
}

/// Fills `out` with each LED's colour from the table and the zones. `out` is as long as the table.
pub fn apply_table(table: &[Entry], zones: &Picture, out: &mut [Rgbf], smooth: &SmoothInfo, vivid: bool) {
    let count = table.len().min(out.len());
    let start_colour = if smooth.length_start > 0 {
        average_of(zones, smooth.mask_start)
    } else {
        [0.0; 3]
    };
    let end_colour = if smooth.length_end > 0 {
        average_of(zones, smooth.mask_end)
    } else {
        [0.0; 3]
    };
    // before the first LED level with the TV, along it, and after the last one
    let a = smooth.first_zero.min(count);
    let b = smooth.after_zero.clamp(a, count);
    let mut mixer = Mixer {
        zones,
        vivid,
        hsv: [None; ZONES],
    };
    let (table, out) = (
        table.get(..count).unwrap_or_default(),
        out.get_mut(..count).unwrap_or_default(),
    );
    let Some((head, rest)) = out.split_at_mut_checked(a) else {
        return;
    };
    let Some((middle, tail)) = rest.split_at_mut_checked(b - a) else {
        return;
    };
    mixer.part(
        table.get(..a).unwrap_or_default(),
        head,
        Some((smooth.length_start, start_colour)),
    );
    mixer.part(table.get(a..b).unwrap_or_default(), middle, None);
    mixer.part(
        table.get(b..).unwrap_or_default(),
        tail,
        Some((smooth.length_end, end_colour)),
    );
}

/// Saturation of finished colours: 1 leaves them, 0 makes them grey, above 1 pushes each away from the grey of the same
/// brightness. Results are clamped.
pub fn saturate(leds: &mut [Rgbf], saturation: f32) {
    if num::exactly(saturation, 1.0) {
        return;
    }
    for led in leds {
        let [r, g, b] = *led;
        let grey = 0.299 * r + 0.587 * g + 0.114 * b;
        *led = [r, g, b].map(|c| num::clamp_colour(grey + (c - grey) * saturation));
    }
}

/// The half width of each of the three box averages for the "Blur (LEDs)" setting (together close to a Gaussian with
/// sigma = half the setting). At least 1 when the setting is above 0.
#[must_use]
pub fn blur_half_width(blur_leds: i32) -> usize {
    if blur_leds <= 0 {
        return 0;
    }
    let sigma = num::int(blur_leds) * 0.5;
    let h = num::round_half_up((libm::sqrtf(4.0 * sigma * sigma + 1.0) - 1.0) * 0.5);
    usize::try_from(h).unwrap_or(0).max(1)
}

/// The LEDs the picture-part settings cover, as indices: `span` first..=last, or the whole strip when there is none.
fn part_of(count: usize, span: Option<(i32, i32)>) -> (usize, usize) {
    let end = count.saturating_sub(1);
    let Some((first, last)) = span else { return (0, end) };
    let Ok(start) = usize::try_from(first) else {
        return (0, end);
    };
    let start = start.min(end);
    let stop = usize::try_from(last)
        .ok()
        .filter(|_| last >= first)
        .map_or(end, |l| l.min(end));
    (start, stop)
}

/// How long the scratch buffer for [`blur`] has to be.
#[must_use]
pub fn blur_scratch_len(count: usize, span: Option<(i32, i32)>) -> usize {
    let (a, b) = part_of(count, span);
    2 * if b >= a { b - a + 1 } else { count }
}

/// One box average, with the first and last colour repeated beyond the ends; a running sum, so any width costs the same.
fn box_pass(input: &[Rgbf], out: &mut [Rgbf], h: usize) {
    let end = input.len().saturating_sub(1);
    let at = |i: usize| input.get(i.min(end)).copied().unwrap_or_default();
    let scale = 1.0 / num::count(2 * h + 1);
    let mut sum = [0.0_f32; 3];
    for d in 0..=2 * h {
        for (s, c) in sum.iter_mut().zip(at(d.saturating_sub(h))) {
            *s += c;
        }
    }
    for (i, led) in out.iter_mut().enumerate() {
        *led = sum.map(|s| s * scale);
        let (add, drop) = (at(i + h + 1), at(i.saturating_sub(h)));
        for ((s, a), d) in sum.iter_mut().zip(add).zip(drop) {
            *s += a - d;
        }
    }
}

/// Blurs the picture part of a strip in place. Its two ends are held (repeated beyond it), so the LEDs outside are not
/// touched and nothing leaks in from them. `scratch` holds at least [`blur_scratch_len`] colours; otherwise nothing
/// happens.
pub fn blur(leds: &mut [Rgbf], span: Option<(i32, i32)>, blur_leds: i32, scratch: &mut [Rgbf]) {
    let h = blur_half_width(blur_leds);
    if leds.len() < 2 || h < 1 {
        return;
    }
    let (a, b) = part_of(leds.len(), span);
    let Some(part) = leds.get_mut(a..=b).filter(|p| p.len() >= 2) else {
        return;
    };
    let m = part.len();
    let Some((first, rest)) = scratch.split_at_mut_checked(m) else {
        return;
    };
    let Some(second) = rest.get_mut(..m) else { return };
    first.copy_from_slice(part);
    box_pass(first, second, h);
    box_pass(second, first, h);
    box_pass(first, second, h);
    part.copy_from_slice(second);
}

/// Switches off every LED outside the TV part. Nothing happens when no part is set (or it is upside down).
pub fn dark_outside(leds: &mut [Rgbf], span: Option<(i32, i32)>) {
    let Some((first, last)) = span else { return };
    let Ok(start) = usize::try_from(first) else { return };
    if last < first {
        return;
    }
    let after = usize::try_from(last.saturating_add(1)).unwrap_or(0);
    let start = start.min(leds.len());
    if let Some(head) = leds.get_mut(..start) {
        head.fill([0.0; 3]);
    }
    if let Some(tail) = leds.get_mut(after..) {
        tail.fill([0.0; 3]);
    }
}

/// Gamma 2.2 linear light, as tables: decoding is indexed by the value, encoding by the square root of the linear value
/// (fine near black, where the curve is steepest). Within about half a level of the exact powers.
#[derive(Clone)]
pub struct LinearLight {
    decode: [f32; 257],
    encode: [f32; 257],
}

impl Default for LinearLight {
    fn default() -> Self {
        Self::new()
    }
}

fn lookup(table: &[f32; 257], x: f32) -> f32 {
    let at = |i: usize| table.get(i).copied().unwrap_or(255.0);
    if x <= 0.0 {
        return at(0);
    }
    if x >= 256.0 {
        return at(256);
    }
    let i = num::floor_to_index(x);
    at(i) + (at(i + 1) - at(i)) * (x - num::count(i))
}

impl LinearLight {
    /// Builds the two tables (about 2 KB).
    #[must_use]
    pub fn new() -> Self {
        let step = |i: usize| num::count(i) / 256.0;
        Self {
            decode: core::array::from_fn(|i| 255.0 * libm::powf(step(i), 2.2)),
            encode: core::array::from_fn(|i| 255.0 * libm::powf(step(i) * step(i), 1.0 / 2.2)),
        }
    }

    /// An encoded level (0..=255) to linear light (0..=255).
    #[must_use]
    pub fn decode(&self, v: f32) -> f32 {
        lookup(&self.decode, v * (256.0 / 255.0))
    }

    /// Linear light back to an encoded level.
    #[must_use]
    pub fn encode(&self, v: f32) -> f32 {
        lookup(&self.encode, libm::sqrtf(num::clamp_colour(v) * (1.0 / 255.0)) * 256.0)
    }
}

#[cfg(test)]
mod tests {
    use std::{vec, vec::Vec};

    use super::*;

    fn leds(n: usize) -> Vec<Rgbf> {
        vec![[0.0; 3]; n]
    }

    #[test]
    fn vivid_blend_keeps_colours_bright() {
        let near = |a: Rgbf, b: Rgbf| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1.0);
        assert!(near(
            vivid_blend([255.0, 0.0, 0.0], [0.0, 255.0, 0.0], 0.5),
            [255.0, 255.0, 0.0]
        ));
        assert!(near(
            vivid_blend([0.0, 0.0, 0.0], [0.0, 255.0, 0.0], 0.5),
            [0.0, 127.5, 0.0]
        ));
        assert!(near(vivid_blend([255.0; 3], [255.0; 3], 0.3), [255.0; 3]));
    }

    #[test]
    fn blur_keeps_flat_colour_and_leaves_the_rest() {
        let mut strip = leds(20);
        strip.fill([10.0, 20.0, 30.0]);
        let mut scratch = leds(blur_scratch_len(20, Some((5, 14))));
        blur(&mut strip, Some((5, 14)), 5, &mut scratch);
        assert!(strip.iter().all(|c| (c[0] - 10.0).abs() < 1e-3));
        strip[0] = [255.0; 3];
        strip[10] = [255.0; 3];
        blur(&mut strip, Some((5, 14)), 5, &mut scratch);
        assert!((strip[0][0] - 255.0).abs() < 1e-3 && strip[5][0] > 10.0 && strip[10][0] < 255.0);
        assert_eq!([0, -4, 1, 5, 20].map(blur_half_width), [0, 0, 1, 2, 10]);
    }

    #[test]
    fn dark_outside_only_darkens_outside() {
        let mut strip = leds(10);
        strip.fill([1.0; 3]);
        dark_outside(&mut strip, Some((3, 6)));
        assert_eq!(
            strip.iter().map(|c| c[0] > 0.0).collect::<Vec<_>>()[..8],
            [false, false, false, true, true, true, true, false]
        );
        let mut strip = leds(4);
        strip.fill([1.0; 3]);
        dark_outside(&mut strip, Some((2, 1)));
        dark_outside(&mut strip, None);
        dark_outside(&mut strip, Some((0, 9)));
        assert!(strip.iter().all(|c| c[0] > 0.0));
    }
}
