//! Hardware seams. The firmware implements these on ESP32 peripherals; tests and `ict-sim`
//! implement them on models. Every method is infallible: the ESP32 GPIO, ADC1 and UART TX
//! operations used here cannot fail, and the core must never have an error path that could
//! leave a mux enabled.

use crate::protocol::{CHANNELS, PAIR_COUNT};

/// [`CHANNELS`] as `u8` (compile-time checked to fit).
#[allow(
    clippy::cast_possible_truncation,
    reason = "the assert below proves CHANNELS fits in u8"
)]
const CHANNELS_U8: u8 = CHANNELS as u8;
const _: () = assert!(CHANNELS <= u8::MAX as usize && CHANNELS_U8 as usize == CHANNELS);

/// One fixture channel (a `CD74HC4067` input), always `0..16`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Channel(u8);

impl Channel {
    /// `None` unless `index < 16`.
    pub const fn new(index: u8) -> Option<Self> {
        if index < CHANNELS_U8 {
            Some(Self(index))
        } else {
            None
        }
    }

    /// Channel number `0..16`.
    pub const fn index(self) -> u8 {
        self.0
    }

    /// `S0..S3` levels for this channel, `S0` first (`true` = HIGH).
    pub const fn select_bits(self) -> [bool; 4] {
        [
            self.0 & 0b0001 != 0,
            self.0 & 0b0010 != 0,
            self.0 & 0b0100 != 0,
            self.0 & 0b1000 != 0,
        ]
    }

    /// All 16 channels in ascending order.
    pub fn all() -> impl Iterator<Item = Self> + Clone {
        (0..CHANNELS_U8).map(Self)
    }
}

/// One directed measurement: mux A (source, fed from `VCC` through `R_ref`) on `source`,
/// mux B (sink, to `GND`) on `sink`. `source != sink` by construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pair {
    source: Channel,
    sink: Channel,
}

impl Pair {
    /// `None` when `source == sink` (that would short `R_ref` straight to `GND`).
    pub fn new(source: Channel, sink: Channel) -> Option<Self> {
        (source != sink).then_some(Self { source, sink })
    }

    /// Convenience for literals: `None` unless both are `< 16` and differ.
    pub fn from_indices(source: u8, sink: u8) -> Option<Self> {
        Self::new(Channel::new(source)?, Channel::new(sink)?)
    }

    /// Channel on mux A (`a` in the JSON).
    pub const fn source(self) -> Channel {
        self.source
    }

    /// Channel on mux B (`b` in the JSON).
    pub const fn sink(self) -> Channel {
        self.sink
    }

    /// All [`PAIR_COUNT`] directed pairs in scan (and JSON) order: `source` ascending, then
    /// `sink` ascending, skipping `sink == source`.
    pub fn all() -> impl Iterator<Item = Self> {
        Channel::all()
            .flat_map(|source| Channel::all().filter_map(move |sink| Self::new(source, sink)))
    }

    /// Position of this pair in [`Pair::all`] order, `0..PAIR_COUNT`.
    pub const fn index(self) -> usize {
        let a = self.source.0 as usize;
        let b = self.sink.0 as usize;
        let column = if b > a { b.saturating_sub(1) } else { b };
        a.saturating_mul(CHANNELS - 1).saturating_add(column)
    }
}

const _: () = assert!(PAIR_COUNT == CHANNELS * (CHANNELS - 1));

/// The two `CD74HC4067` muxes and their shared, active-LOW `MUX_EN`.
///
/// The core alone sequences these calls (see `AGENTS.md`): `disable` → `select` → `enable` →
/// settle → sample → `disable`. Implementations just drive the pins.
pub trait MuxBus {
    /// Drive `MUX_EN` HIGH: both muxes off.
    fn disable(&mut self);
    /// Drive `MUX_EN` LOW: both muxes conduct the selected channels.
    fn enable(&mut self);
    /// Set mux A `S0..S3` to `pair.source()` and mux B `S0..S3` to `pair.sink()`.
    /// Only ever called while disabled.
    fn select(&mut self, pair: Pair);
}

/// ADC1 on the divider tap (`GPIO34`, 11 dB, 12-bit).
pub trait Adc {
    /// One raw 12-bit conversion, `0..=4095`.
    fn read_raw(&mut self) -> u16;
    /// Calibrated millivolts for `raw` (eFuse line fit on the ESP32). The core applies the
    /// saturation rule before calling this and clamps the result.
    fn raw_to_mv(&self, raw: u16) -> u16;
}

/// Monotonic microsecond time base.
pub trait Clock {
    /// Microseconds since an arbitrary epoch; never decreases.
    fn now_us(&mut self) -> u64;
    /// Busy-wait (or advance simulated time) for `us` microseconds.
    fn delay_us(&mut self, us: u32);
}

/// Optional fixture trigger button.
pub trait TriggerButton {
    /// Raw, undebounced level: `true` while pressed. An unconnected button reads released.
    fn is_pressed(&mut self) -> bool;
}

/// Everything the fixture needs besides the serial port.
pub trait Board: MuxBus + Adc + Clock + TriggerButton {}

impl<T: MuxBus + Adc + Clock + TriggerButton> Board for T {}

/// Result of one non-blocking receive attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RxEvent {
    /// Nothing received.
    Idle,
    /// One received byte.
    Byte(u8),
    /// Bytes were lost or corrupted (FIFO overflow, framing, glitch, parity).
    Error,
}

/// UART0 to the desktop app. Nothing else may ever write to it.
pub trait SerialPort {
    /// Next received byte, without blocking.
    fn poll_rx(&mut self) -> RxEvent;
    /// Queue all of `bytes` for transmission, blocking while the TX FIFO is full.
    fn write_all(&mut self, bytes: &[u8]);
    /// Block until every queued byte has left the transmitter.
    fn flush(&mut self);
}
