//! The `AtomS3` Lite's RGB LED (GPIO35) and button (GPIO41), as the C++ firmware used them:
//!
//! ```text
//! purple blink  setup access point      blue blink   joining Wi-Fi
//! blue          waiting for the box     green        relaying
//! yellow        needs a WLED            white        finder / test pattern / markers
//! violet        paused                  red blink    box frames arrive but cannot be read
//! ```
//!
//! A short tap turns the sync on or off; holding for 8 s resets to factory settings (red blink after 3 s).

use std::time::Duration;

use esp_idf_svc::hal::gpio::{Gpio35, Gpio41, Input, PinDriver, Pull};
use esp_idf_svc::hal::rmt::config::{TransmitConfig, TxChannelConfig};
use esp_idf_svc::hal::rmt::encoder::{BytesEncoder, BytesEncoderConfig};
use esp_idf_svc::hal::rmt::{PinState, Symbol, TxChannelDriver};
use esp_idf_svc::hal::units::Hertz;

use crate::Res;

const RESOLUTION: Hertz = Hertz(10_000_000);
/// Shorter than this is contact bounce.
const TAP_MIN: Duration = Duration::from_millis(40);
/// Longer than this is not a tap.
const TAP_MAX: Duration = Duration::from_secs(1);
const WARN_AFTER: Duration = Duration::from_secs(3);
const RESET_AFTER: Duration = Duration::from_secs(8);

pub(crate) struct Led {
    channel: TxChannelDriver<'static>,
    encoder: BytesEncoder,
    shown: Option<[u8; 3]>,
}

impl Led {
    pub(crate) fn new(pin: Gpio35<'static>) -> Res<Self> {
        let channel = TxChannelDriver::new(
            pin,
            &TxChannelConfig {
                resolution: RESOLUTION,
                ..TxChannelConfig::default()
            },
        )?;
        // a WS2812 bit is a high then a low pulse; the lengths say 0 or 1
        let bit = |high: u64, low: u64| {
            Symbol::new_with(
                RESOLUTION,
                PinState::High,
                Duration::from_nanos(high),
                PinState::Low,
                Duration::from_nanos(low),
            )
        };
        let encoder = BytesEncoder::with_config(&BytesEncoderConfig {
            bit0: bit(400, 850)?,
            bit1: bit(800, 450)?,
            msb_first: true,
            ..BytesEncoderConfig::default()
        })?;
        Ok(Self {
            channel,
            encoder,
            shown: None,
        })
    }

    /// Shows a colour; the LED is only told when it changes.
    pub(crate) fn show(&mut self, [r, g, b]: [u8; 3]) {
        if self.shown == Some([r, g, b]) {
            return;
        }
        self.shown = Some([r, g, b]);
        if let Err(error) = self
            .channel
            .send_and_wait(&mut self.encoder, &[g, r, b], &TransmitConfig::default())
        {
            log::warn!("status light: {error}");
        }
    }
}

/// What the button asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    None,
    Tap,
    /// Held long enough to warn that a reset is coming.
    Warning,
    Reset,
}

pub(crate) struct Button {
    pin: PinDriver<'static, Input>,
    held: Option<std::time::Instant>,
}

impl Button {
    pub(crate) fn new(pin: Gpio41<'static>) -> Res<Self> {
        Ok(Self {
            pin: PinDriver::input(pin, Pull::Up)?,
            held: None,
        })
    }

    pub(crate) fn poll(&mut self) -> Press {
        if self.pin.is_low() {
            let since = *self.held.get_or_insert_with(std::time::Instant::now);
            return if since.elapsed() > RESET_AFTER {
                Press::Reset
            } else if since.elapsed() > WARN_AFTER {
                Press::Warning
            } else {
                Press::None
            };
        }
        match self.held.take().map(|since| since.elapsed()) {
            Some(held) if held >= TAP_MIN && held <= TAP_MAX => Press::Tap,
            _ => Press::None,
        }
    }
}
