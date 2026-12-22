//! The colour format of the per-LED work: whole numbers with seven fraction bits, so one colour level is 128 and full
//! is 32640, with room for twice that (a target's brightness goes up to 200 %).
//!
//! Everything done for each LED is integer arithmetic. The `ESP32-S3` has no instruction that divides a decimal
//! number, and its floating point unit's results take several cycles to arrive.

use crate::frame::Rgbf;

/// One channel of one LED, in 1/128 of a colour level.
pub type Level = u16;
/// Red, green and blue of one LED.
pub type Colour = [Level; 3];

/// The fraction bits.
pub const SHIFT: u32 = 7;
/// One colour level.
pub const STEP: Level = 1 << SHIFT;
/// Half a colour level: added before the fraction is dropped, to round.
pub const HALF: Level = STEP / 2;
/// Level 255, the brightest an LED can show.
pub const FULL: Level = 255 * STEP;

/// A colour level (0..=255, fractions allowed) in this format; negative gives 0, very large the largest it holds.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float to u16 cast saturates, which is the clamp wanted"
)]
#[must_use]
pub const fn level(value: f32) -> Level {
    (value * 128.0 + 0.5) as Level
}

/// The colour level a value of this format stands for.
#[must_use]
pub fn decimal(value: Level) -> f32 {
    f32::from(value) * (1.0 / 128.0)
}

/// A decimal colour in this format.
#[must_use]
pub const fn colour(c: Rgbf) -> Colour {
    [level(c[0]), level(c[1]), level(c[2])]
}

/// The whole colour level nearest to `value`, at most 255.
#[must_use]
pub fn byte(value: Level) -> u8 {
    let whole = (u32::from(value) + u32::from(HALF)) >> SHIFT;
    whole.min(255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_round_and_stop_at_the_ends() {
        assert_eq!([level(-3.0), level(0.0), level(1.0), level(255.0)], [0, 0, STEP, FULL]);
        assert_eq!(level(1e9), Level::MAX);
        assert_eq!([0, 63, 64, FULL, Level::MAX].map(byte), [0, 0, 1, 255, 255]);
        assert!((decimal(level(12.5)) - 12.5).abs() < f32::EPSILON);
    }
}
