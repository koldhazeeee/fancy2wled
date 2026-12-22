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

/// An LED or zone count as a float. Counts stay far below 2^24, so this is exact.
#[expect(clippy::cast_precision_loss, reason = "counts are far below 2^24")]
pub(crate) const fn count(n: usize) -> f32 {
    n as f32
}

/// The whole part of a non-negative value, as an index.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "callers pass values from 0 to a few hundred"
)]
pub(crate) const fn floor_to_index(v: f32) -> usize {
    v as usize
}

/// Exactly the same value, for settings where one precise number means "off" and for picking the largest channel.
pub(crate) const fn exactly(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}

/// A time or time difference in milliseconds as a float (the C++ rounded the same way).
#[expect(
    clippy::cast_precision_loss,
    reason = "millisecond values may round, as in the C++ firmware"
)]
pub(crate) const fn millis(n: i64) -> f32 {
    n as f32
}

/// Whole milliseconds of a non-negative float.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is a small positive number of milliseconds"
)]
pub(crate) const fn to_millis(v: f32) -> u32 {
    v as u32
}

/// Two pictures with exactly the same values.
pub(crate) fn same_picture(a: &crate::frame::Picture, b: &crate::frame::Picture) -> bool {
    a.as_flattened()
        .iter()
        .zip(b.as_flattened())
        .all(|(&x, &y)| exactly(x, y))
}
