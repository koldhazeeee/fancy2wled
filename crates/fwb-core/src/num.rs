//! Number conversions for the colour maths, in one place so each lossy cast is visible and justified.

/// A small signed number as a float.
#[expect(clippy::cast_precision_loss, reason = "settings and offsets are far below 2^24")]
pub(crate) const fn int(n: i32) -> f32 {
    n as f32
}

/// `floor(x + 0.5)`: round half up.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the result saturates, and every caller clamps it"
)]
pub(crate) fn round_half_up(x: f32) -> i32 {
    libm::floorf(x + 0.5) as i32
}

/// The nearest whole colour level of a value: `(int)(v + 0.5)` clamped to 0..=255.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float to u8 cast saturates at 0 and 255, which is the clamp wanted"
)]
pub(crate) const fn level(v: f32) -> u8 {
    (v + 0.5) as u8
}

/// Clamps to 0..=255.
pub(crate) const fn clamp_colour(v: f32) -> f32 {
    v.clamp(0.0, 255.0)
}

/// Clamps to 0..=1.
pub(crate) const fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
