//! From the 24 zone colours to the colours of a strip's LEDs: the table lookup with its easing beyond the TV, the
//! colour-wheel ("vivid") blend, and the per-strip steps that follow (saturation, blur, dark outside, linear light).
//!
//! Integer arithmetic throughout, on the [`Colour`] format of [`crate::level`].

use crate::frame::{Picture, Rgbf, ZONES};
use crate::layout::{Entry, MIN_OUT_Q};
use crate::level::{self, Colour, Level};
use crate::num;

/// The zones, in a table whose size lets an index be masked instead of checked.
const SLOTS: usize = 32;
type Zoned = [Colour; SLOTS];

/// 1.0 as a blend weight.
const ONE: i32 = 1 << 14;
/// The second zone's share for each table value `f` (`f / 255`), as a blend weight.
static WEIGHTS: [u16; 256] = weights();

const fn weights() -> [u16; 256] {
    let mut table = [0; 256];
    let mut rest: &mut [u16] = &mut table;
    let mut f: u32 = 0;
    while let Some((first, more)) = rest.split_first_mut() {
        #[expect(clippy::cast_possible_truncation, reason = "at most 1 << 14")]
        let weight = ((f * (1 << 14) + 127) / 255) as u16;
        *first = weight;
        rest = more;
        f += 1;
    }
    table
}

fn weight(f: u8) -> i32 {
    i32::from(WEIGHTS.get(usize::from(f)).copied().unwrap_or_default())
}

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

/// `a` moved toward `b` by `w` of [`ONE`].
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the result lies between the two levels"
)]
fn toward(a: Level, b: Level, w: i32) -> Level {
    let a = i32::from(a);
    (a + (((i32::from(b) - a) * w + ONE / 2) >> 14)) as Level
}

fn blend(a: Colour, b: Colour, w: i32) -> Colour {
    [toward(a[0], b[0], w), toward(a[1], b[1], w), toward(a[2], b[2], w)]
}

/// The average of the zones in `mask` (bit z = zone z; 0 means every zone).
fn average_of(zones: &Zoned, mask: u32) -> Colour {
    let mut sum = [0_u32; 3];
    let mut n = 0_u32;
    for (z, zone) in (0_u32..).zip(zones.iter().take(ZONES)) {
        if mask == 0 || mask & (1 << z) != 0 {
            for (s, &c) in sum.iter_mut().zip(zone) {
                *s += u32::from(c);
            }
            n += 1;
        }
    }
    let n = n.max(1);
    sum.map(|s| Level::try_from((s + n / 2) / n).unwrap_or(Level::MAX))
}

/// One sector of the colour wheel (60 degrees) in the hue's units.
const SECTOR: i32 = 1 << 12;
/// The whole wheel.
const WHEEL: i32 = 6 * SECTOR;
/// Darker than this (brightest channel, 2 % of full): no saturation of its own.
const DARK: i32 = 653;
/// Less saturated than this (4 %, of [`ONE`]): no hue of its own.
const GREY: i32 = 656;

/// Hue (0..[`WHEEL`]), saturation (0..=[`ONE`]) and value (the brightest channel).
#[derive(Clone, Copy)]
struct Hsv {
    h: i32,
    s: i32,
    v: i32,
}

#[expect(clippy::many_single_char_names, reason = "the usual names of colour conversions")]
fn to_hsv([r, g, b]: Colour) -> Hsv {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    let v = r.max(g).max(b);
    let d = v - r.min(g).min(b);
    let s = if v > 0 { (d * ONE + v / 2) / v } else { 0 };
    let h = if d <= 0 {
        0
    } else if v == r {
        let h = (g - b) * SECTOR / d;
        if h < 0 { h + WHEEL } else { h }
    } else if v == g {
        (b - r) * SECTOR / d + 2 * SECTOR
    } else {
        (r - g) * SECTOR / d + 4 * SECTOR
    };
    Hsv { h, s, v }
}

#[expect(clippy::many_single_char_names, reason = "the usual names of colour conversions")]
fn from_hsv(Hsv { mut h, s, v }: Hsv) -> Colour {
    // a blend of two hues lies within one turn of the wheel either side
    if h >= WHEEL {
        h -= WHEEL;
    } else if h < 0 {
        h += WHEEL;
    }
    // saturation in 4096ths keeps the product inside 32 bits
    let c = (v * (s >> 2) + SECTOR / 2) >> 12;
    let m = v - c;
    let sector = h >> 12;
    let rising = h & (2 * SECTOR - 1);
    let x = (c * (SECTOR - (rising - SECTOR).abs()) + SECTOR / 2) >> 12;
    let [r, g, b] = match sector {
        1 => [x, c, 0],
        2 => [0, c, x],
        3 => [0, x, c],
        4 => [x, 0, c],
        5 => [c, 0, x],
        _ => [c, x, 0],
    };
    [r + m, g + m, b + m].map(|channel| Level::try_from(channel).unwrap_or(0))
}

/// `a` moved toward `b` by `w` of [`ONE`], for differences of any size a hue, saturation or value can have.
fn step_toward(a: i32, difference: i32, w: i32) -> i32 {
    a + (((difference >> 1) * w + (ONE / 4)) >> 13)
}

fn blend_hsv(a: Hsv, b: Hsv, w: i32) -> Colour {
    let (ha, mut sa, va, hb, mut sb, vb) = (a.h, a.s, a.v, b.h, b.s, b.v);
    // black has no saturation of its own: green from black is a darker green, not a paler one
    if va < DARK && vb >= DARK {
        sa = sb;
    } else if vb < DARK && va >= DARK {
        sb = sa;
    }
    // a grey or a black has no hue worth keeping
    let has_hue_a = sa >= GREY && va >= DARK;
    let has_hue_b = sb >= GREY && vb >= DARK;
    let h = match (has_hue_a, has_hue_b) {
        (true, true) => {
            let mut turn = hb - ha;
            if turn > WHEEL / 2 {
                turn -= WHEEL;
            } else if turn <= -WHEEL / 2 {
                turn += WHEEL;
            }
            step_toward(ha, turn, w)
        }
        (true, false) => ha,
        (false, true) => hb,
        (false, false) => 0,
    };
    from_hsv(Hsv {
        h,
        s: step_toward(sa, sb - sa, w),
        v: step_toward(va, vb - va, w),
    })
}

/// Blends two colours along the colour wheel: the hue takes the shorter way round (red, orange, yellow, green),
/// saturation and brightness blend straight. `w` = 0 gives `a`, 1 gives `b`.
#[must_use]
pub fn vivid_blend(a: Rgbf, b: Rgbf, w: f32) -> Rgbf {
    let w = i32::from(level::level(num::clamp01(w) * 128.0));
    blend_hsv(to_hsv(level::colour(a)), to_hsv(level::colour(b)), w).map(level::decimal)
}

/// `3x^2 - 2x^3` for `x` = `d / length`, as a blend weight.
fn smoothstep(d: u8, length: i32) -> i32 {
    let x = ((i32::from(d) << 14) / length).min(ONE);
    (((x * x) >> 14) * (3 * ONE - 2 * x)) >> 14
}

/// The zones of a picture, in a table that needs no bounds check.
fn zoned(zones: &[Colour; ZONES]) -> Zoned {
    let mut table = [[0; 3]; SLOTS];
    for (slot, &zone) in table.iter_mut().zip(zones) {
        *slot = zone;
    }
    table
}

fn zone(zones: &Zoned, index: u8) -> Colour {
    zones.get(usize::from(index) & (SLOTS - 1)).copied().unwrap_or_default()
}

/// Each LED the straight mix of its two zones.
fn straight(table: &[Entry], zones: &Zoned, out: &mut [Colour]) {
    for (entry, led) in table.iter().zip(out) {
        *led = blend(zone(zones, entry.a), zone(zones, entry.b), weight(entry.f));
    }
}

/// As [`straight`], blending along the colour wheel; a zone is converted at most once.
fn around_the_wheel(table: &[Entry], zones: &Zoned, out: &mut [Colour]) {
    let mut seen = [None; SLOTS];
    let mut hsv = |index: u8| {
        let colour = zone(zones, index);
        seen.get_mut(usize::from(index) & (SLOTS - 1))
            .map_or_else(|| to_hsv(colour), |h| *h.get_or_insert_with(|| to_hsv(colour)))
    };
    for (entry, led) in table.iter().zip(out) {
        *led = if entry.a != entry.b && entry.f != 0 && entry.f != 255 {
            blend_hsv(hsv(entry.a), hsv(entry.b), weight(entry.f))
        } else {
            blend(zone(zones, entry.a), zone(zones, entry.b), weight(entry.f))
        };
    }
}

/// Eases the LEDs beyond the TV toward the colour of their end.
fn ease_tail(table: &[Entry], out: &mut [Colour], length: i32, end: Colour) {
    for (entry, led) in table.iter().zip(out) {
        if entry.d > 0 {
            *led = blend(*led, end, smoothstep(entry.d, length));
        }
    }
}

/// Fills `out` with each LED's colour from the table and the zones. `out` is as long as the table.
pub fn apply_table(table: &[Entry], zones: &[Colour; ZONES], out: &mut [Colour], smooth: &SmoothInfo, vivid: bool) {
    let count = table.len().min(out.len());
    let zones = zoned(zones);
    let table = table.get(..count).unwrap_or_default();
    let out = out.get_mut(..count).unwrap_or_default();
    if vivid {
        around_the_wheel(table, &zones, out);
    } else {
        straight(table, &zones, out);
    }
    // before the first LED level with the TV, and after the last one
    let a = smooth.first_zero.min(count);
    let b = smooth.after_zero.clamp(a, count);
    if smooth.length_start > 0
        && let (Some(table), Some(out)) = (table.get(..a), out.get_mut(..a))
    {
        ease_tail(table, out, smooth.length_start, average_of(&zones, smooth.mask_start));
    }
    if smooth.length_end > 0
        && let (Some(table), Some(out)) = (table.get(b..), out.get_mut(b..))
    {
        ease_tail(table, out, smooth.length_end, average_of(&zones, smooth.mask_end));
    }
}

/// The zones of a decimal picture in the per-LED format.
#[must_use]
pub fn levels(zones: &Picture) -> [Colour; ZONES] {
    zones.map(level::colour)
}

/// Saturation of finished colours: 1 leaves them, 0 makes them grey, above 1 pushes each away from the grey of the same
/// brightness. Results are clamped.
pub fn saturate(leds: &mut [Colour], saturation: f32) {
    if num::exactly(saturation, 1.0) {
        return;
    }
    // in 4096ths; the setting goes up to 3
    let amount = i32::from(level::level(saturation.min(7.0) * 32.0));
    for led in leds {
        let [r, g, b] = *led;
        // the usual weights of 0.299, 0.587 and 0.114, in 65536ths
        let grey = (19_595 * u32::from(r) + 38_470 * u32::from(g) + 7_471 * u32::from(b) + 32_768) >> 16;
        let grey = i32::try_from(grey).unwrap_or(0);
        *led = [r, g, b].map(|c| {
            let c = grey + (((i32::from(c) - grey) * amount + 2048) >> 12);
            Level::try_from(c.clamp(0, i32::from(level::FULL))).unwrap_or(0)
        });
    }
}

/// White balance: each channel times its gain (the setting goes from 0.5 to 1.5).
pub fn white_balance(leds: &mut [Colour], gains: Rgbf) {
    if gains.iter().all(|&gain| num::exactly(gain, 1.0)) {
        return;
    }
    // in 16384ths
    let gains = gains.map(|gain| u32::from(level::level(gain.min(2.0) * 128.0)));
    for led in leds {
        for (c, gain) in led.iter_mut().zip(gains) {
            *c = Level::try_from((u32::from(*c) * gain + 8192) >> 14).unwrap_or(Level::MAX);
        }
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

/// Writes the average the running sum stands for, then moves the window on: `add` enters it and `drop` leaves it.
fn slide(led: &mut Colour, sum: &mut [u32; 3], inverse: u32, add: Colour, drop: Colour) {
    for (((value, s), a), d) in led.iter_mut().zip(sum).zip(add).zip(drop) {
        // the upper half of the product: one instruction
        #[expect(clippy::cast_possible_truncation, reason = "an average of levels is a level")]
        let average = ((u64::from(*s) * u64::from(inverse)) >> 32) as Level;
        *value = average;
        *s = s.wrapping_add(u32::from(a)).wrapping_sub(u32::from(d));
    }
}

/// One box average of width `2 * h + 1`, with the first and last colour repeated beyond the ends; a running sum, so any
/// width costs the same. `inverse` is `2^32 / width` rounded up, so no LED needs a division.
fn box_pass(input: &[Colour], out: &mut [Colour], h: usize, inverse: u32) {
    let count = input.len().min(out.len());
    let end = count.saturating_sub(1);
    let at = |i: usize| input.get(i.min(end)).copied().unwrap_or_default();
    // half the width, added before dividing, rounds to the nearest
    let mut sum = [u32::try_from(h).unwrap_or(0); 3];
    for d in 0..=2 * h {
        let colour = at(d.saturating_sub(h));
        for (s, c) in sum.iter_mut().zip(colour) {
            *s += u32::from(c);
        }
    }
    // the LEDs whose window reaches past an end come first and last; between them nothing needs clamping
    let head = h.min(count);
    let tail = count.saturating_sub(h + 1).max(head);
    for (i, led) in (0..head).zip(out.iter_mut()) {
        slide(led, &mut sum, inverse, at(i + h + 1), at(0));
    }
    if let (Some(middle), Some(entering), Some(leaving)) = (
        out.get_mut(head..tail),
        input.get(head + h + 1..),
        input.get(head.saturating_sub(h)..),
    ) {
        for ((led, &add), &drop) in middle.iter_mut().zip(entering).zip(leaving) {
            slide(led, &mut sum, inverse, add, drop);
        }
    }
    for (i, led) in (tail..count).zip(out.iter_mut().skip(tail)) {
        slide(led, &mut sum, inverse, at(end), at(i.saturating_sub(h)));
    }
}

/// Blurs the picture part of a strip in place. Its two ends are held (repeated beyond it), so the LEDs outside are not
/// touched and nothing leaks in from them. `scratch` holds at least [`blur_scratch_len`] colours; otherwise nothing
/// happens.
pub fn blur(leds: &mut [Colour], span: Option<(i32, i32)>, blur_leds: i32, scratch: &mut [Colour]) {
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
    let width = u32::try_from(2 * h + 1).unwrap_or(3).max(3);
    let inverse = u32::MAX / width + 1;
    first.copy_from_slice(part);
    box_pass(first, second, h, inverse);
    box_pass(second, first, h, inverse);
    box_pass(first, second, h, inverse);
    part.copy_from_slice(second);
}

/// Switches off every LED outside the TV part. Nothing happens when no part is set (or it is upside down).
pub fn dark_outside(leds: &mut [Colour], span: Option<(i32, i32)>) {
    let Some((first, last)) = span else { return };
    let Ok(start) = usize::try_from(first) else { return };
    if last < first {
        return;
    }
    let after = usize::try_from(last.saturating_add(1)).unwrap_or(0);
    let start = start.min(leds.len());
    if let Some(head) = leds.get_mut(..start) {
        head.fill([0; 3]);
    }
    if let Some(tail) = leds.get_mut(after..) {
        tail.fill([0; 3]);
    }
}

/// Gamma 2.2 linear light, as tables: decoding is indexed by the value, encoding by the square root of the linear value
/// (fine near black, where the curve is steepest). Within about half a level of the exact powers.
#[derive(Clone)]
pub struct LinearLight {
    decode: [Level; 257],
    encode: [Level; 257],
}

impl Default for LinearLight {
    fn default() -> Self {
        Self::new()
    }
}

/// Between the table's entries, `position` having seven fraction bits.
fn lookup(table: &[Level; 257], position: u32) -> Level {
    let at = |i: u32| {
        let i = usize::try_from(i).unwrap_or(usize::MAX);
        table.get(i).copied().unwrap_or(level::FULL)
    };
    let i = (position >> 7).min(255);
    let fraction = i32::try_from((position - (i << 7)).min(128)).unwrap_or(0);
    toward(at(i), at(i + 1), fraction << 7)
}

impl LinearLight {
    /// Builds the two tables (about 1 KB).
    #[must_use]
    pub fn new() -> Self {
        let step = |i: usize| num::count(i) / 256.0;
        Self {
            decode: core::array::from_fn(|i| level::level(255.0 * libm::powf(step(i), 2.2))),
            encode: core::array::from_fn(|i| level::level(255.0 * libm::powf(step(i) * step(i), 1.0 / 2.2))),
        }
    }

    /// An encoded level to linear light.
    #[must_use]
    pub fn decode(&self, value: Level) -> Level {
        // times 256/255, the table having one entry per 1/256 of the way
        lookup(&self.decode, (u32::from(value) * 257) >> 8)
    }

    /// Linear light back to an encoded level.
    #[must_use]
    pub fn encode(&self, value: Level) -> Level {
        // the square root of the share of full, in the table's steps
        lookup(&self.encode, (u32::from(value.min(level::FULL)) * 32_897).isqrt())
    }
}

#[cfg(test)]
mod tests {
    use std::{vec, vec::Vec};

    use super::*;

    fn leds(n: usize) -> Vec<Colour> {
        vec![[0; 3]; n]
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
        let flat = level::colour([10.0, 20.0, 30.0]);
        strip.fill(flat);
        let mut scratch = leds(blur_scratch_len(20, Some((5, 14))));
        blur(&mut strip, Some((5, 14)), 5, &mut scratch);
        assert!(strip.iter().all(|&c| c == flat), "{strip:?}");
        strip[0] = [level::FULL; 3];
        strip[10] = [level::FULL; 3];
        blur(&mut strip, Some((5, 14)), 5, &mut scratch);
        assert!(strip[0][0] == level::FULL && strip[5][0] > flat[0] && strip[10][0] < level::FULL);
        assert_eq!([0, -4, 1, 5, 20].map(blur_half_width), [0, 0, 1, 2, 10]);
    }

    #[test]
    fn dark_outside_only_darkens_outside() {
        let mut strip = leds(10);
        strip.fill([1; 3]);
        dark_outside(&mut strip, Some((3, 6)));
        assert_eq!(
            strip.iter().map(|c| c[0] > 0).collect::<Vec<_>>()[..8],
            [false, false, false, true, true, true, true, false]
        );
        let mut strip = leds(4);
        strip.fill([1; 3]);
        dark_outside(&mut strip, Some((2, 1)));
        dark_outside(&mut strip, None);
        dark_outside(&mut strip, Some((0, 9)));
        assert!(strip.iter().all(|c| c[0] > 0));
    }

    #[test]
    fn a_box_pass_is_the_plain_average() {
        // against the plain definition, for strips shorter and longer than the window
        for count in [2_u16, 3, 5, 6, 40] {
            for h in [1_usize, 2, 4, 9] {
                let input: Vec<Colour> = (0..count)
                    .map(|i| [i * 700, 30_000 - i * 500, (i % 3) * 9_000])
                    .collect();
                let mut out = leds(input.len());
                let width = u32::try_from(2 * h + 1).unwrap_or(1);
                box_pass(&input, &mut out, h, u32::MAX / width + 1);
                let last = input.len() - 1;
                for (i, led) in out.iter().enumerate() {
                    for c in 0..3 {
                        let sum: u32 = (0..=2 * h)
                            .map(|d| u32::from(input[(i + d).saturating_sub(h).min(last)][c]))
                            .sum();
                        let want = (sum + width / 2) / width;
                        assert_eq!(u32::from(led[c]), want, "{count} LEDs, half width {h}, LED {i}");
                    }
                }
            }
        }
    }

    #[test]
    fn linear_light_goes_there_and_back() {
        let light = LinearLight::new();
        for value in 0..=255_u16 {
            let level = value * level::STEP;
            let back = light.encode(light.decode(level));
            // near black the linear value has too few steps to come back exactly
            let allowed = if value < 8 { 3 * level::STEP } else { level::STEP };
            assert!(back.abs_diff(level) <= allowed, "{value}: {back}");
        }
    }
}
