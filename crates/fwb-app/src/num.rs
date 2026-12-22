//! The number conversions of the relay, each in one place with its reason.

use std::time::Duration;

/// A duration or count as a float: they are far below where a float loses whole numbers.
#[expect(clippy::cast_precision_loss, reason = "milliseconds and counts stay small")]
pub(crate) const fn float(n: u32) -> f32 {
    n as f32
}

/// A small signed number as a float.
#[expect(clippy::cast_precision_loss, reason = "settings are small numbers")]
pub(crate) const fn signed(n: i32) -> f32 {
    n as f32
}

/// Microseconds as milliseconds.
pub(crate) fn micros_to_ms(us: u32) -> f32 {
    float(us) / 1000.0
}

/// A duration in milliseconds.
pub(crate) fn duration_ms(d: Duration) -> f32 {
    d.as_secs_f32() * 1000.0
}

/// A whole number held to 0..=255.
pub(crate) fn level(n: i32) -> u8 {
    u8::try_from(n.clamp(0, 255)).unwrap_or(0)
}

/// A level scaled by a gain of 0..=1, half rounding up.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a byte times at most 1 stays a byte"
)]
pub(crate) fn scaled(value: u8, gain: f32) -> u8 {
    (f32::from(value) * gain + 0.5) as u8
}

/// Whole milliseconds of a non-negative float, fractions cut off.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float to int cast saturates, which is wanted"
)]
pub(crate) fn whole_ms(ms: f32) -> u32 {
    ms as u32
}

/// A count as `u32`, saturating.
pub(crate) fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The relay's wrapping millisecond clock from the time since start.
#[expect(clippy::cast_possible_truncation, reason = "the clock wraps, as intended")]
pub(crate) const fn wrapping_ms(ms: u64) -> u32 {
    ms as u32
}

/// Microseconds on the relay's wrapping clock.
pub(crate) const fn wrapping_micros(ms: u64) -> u32 {
    wrapping_ms(ms.wrapping_mul(1000))
}

/// A colour channel rounded to a byte, half rounding up.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float to int cast saturates, which is wanted"
)]
pub(crate) fn rounded_level(v: f32) -> u8 {
    (v + 0.5) as u8
}
