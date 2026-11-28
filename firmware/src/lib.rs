//! Board support for the ICT fixture: ESP32 implementations of `ict-core`'s hardware traits.
//!
//! Everything here is a thin pin/peripheral adapter; sequencing, timing and the protocol
//! live in `ict-core`.
#![no_std]

use esp_hal::Blocking;
use esp_hal::analog::adc::{Adc as AdcDriver, AdcCalLine, AdcCalScheme, AdcPin};
use esp_hal::delay::Delay;
use esp_hal::gpio::{Input, Level, Output};
use esp_hal::peripherals::{ADC1, GPIO34};
use esp_hal::time::Instant;
use esp_hal::uart::Uart;
use ict_core::{Adc, Clock, MuxBus, Pair, RxEvent, SerialPort, TriggerButton};

/// Polls of an in-flight conversion before giving up (a conversion takes tens of µs; this is
/// several ms). Never reached on working silicon.
const ADC_POLL_LIMIT: u32 = 100_000;

/// Polls per read once the ADC has timed out, until a conversion completes again: a dead ADC
/// then costs one timeout per scan instead of one per sample (minutes per scan).
const ADC_STUCK_POLL_LIMIT: u32 = 1;

/// Reported when the ADC never finishes: reads as an open circuit instead of hanging the scan
/// with a pair connected.
const ADC_STUCK_RAW: u16 = 4095;

/// Mux, ADC, time base and trigger button of the fixture.
pub struct EspBoard<'d> {
    /// Shared active-LOW enable of both muxes (`GPIO26` by default; `GPIO27` with
    /// `pinout-hw394`).
    pub mux_en: Output<'d>,
    /// Mux A (source) `S0..S3`.
    pub mux_a: [Output<'d>; 4],
    /// Mux B (sink) `S0..S3`.
    pub mux_b: [Output<'d>; 4],
    /// ADC1 driver.
    pub adc: AdcDriver<'d, ADC1<'d>, Blocking>,
    /// Divider tap, enabled uncalibrated so raw codes stay visible.
    pub sense: AdcPin<GPIO34<'d>, ADC1<'d>>,
    /// eFuse line-fit calibration for raw → mV.
    pub cal: AdcCalLine<ADC1<'d>>,
    /// Active-LOW trigger button with pull-up (`GPIO27` by default; `GPIO14` with
    /// `pinout-hw394`).
    pub button: Input<'d>,
    /// Busy-wait delay.
    pub delay: Delay,
    /// The last conversion timed out; start `false`.
    pub adc_stuck: bool,
}

fn drive_select(pins: &mut [Output<'_>; 4], bits: [bool; 4]) {
    for (pin, bit) in pins.iter_mut().zip(bits) {
        pin.set_level(Level::from(bit));
    }
}

impl MuxBus for EspBoard<'_> {
    fn disable(&mut self) {
        self.mux_en.set_high();
    }

    fn enable(&mut self) {
        self.mux_en.set_low();
    }

    fn select(&mut self, pair: Pair) {
        drive_select(&mut self.mux_a, pair.source().select_bits());
        drive_select(&mut self.mux_b, pair.sink().select_bits());
    }
}

impl Adc for EspBoard<'_> {
    fn read_raw(&mut self) -> u16 {
        // On ESP32, `read_oneshot` only ever returns `WouldBlock` while converting.
        let limit = if self.adc_stuck {
            ADC_STUCK_POLL_LIMIT
        } else {
            ADC_POLL_LIMIT
        };
        for _ in 0..limit {
            if let Ok(raw) = self.adc.read_oneshot(&mut self.sense) {
                self.adc_stuck = false;
                return raw;
            }
        }
        self.adc_stuck = true;
        ADC_STUCK_RAW
    }

    fn raw_to_mv(&self, raw: u16) -> u16 {
        self.cal.adc_val(raw)
    }
}

impl Clock for EspBoard<'_> {
    fn now_us(&mut self) -> u64 {
        Instant::now().duration_since_epoch().as_micros()
    }

    fn delay_us(&mut self, us: u32) {
        self.delay.delay_micros(us);
    }
}

impl TriggerButton for EspBoard<'_> {
    fn is_pressed(&mut self) -> bool {
        self.button.is_low()
    }
}

/// UART0 (on-board USB bridge), the protocol's only output.
pub struct EspSerial<'d> {
    /// The blocking UART0 driver.
    pub uart: Uart<'d, Blocking>,
}

impl SerialPort for EspSerial<'_> {
    fn poll_rx(&mut self) -> RxEvent {
        let mut byte = [0u8; 1];
        match self.uart.read_buffered(&mut byte) {
            Ok(0) => RxEvent::Idle,
            Ok(_) => {
                let [b] = byte;
                RxEvent::Byte(b)
            }
            Err(_) => RxEvent::Error,
        }
    }

    fn write_all(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            match self.uart.write(bytes) {
                Ok(written) => bytes = bytes.get(written..).unwrap_or_default(),
                // `TxError` has no variants in esp-hal 1.2 (it is `#[non_exhaustive]`, so the
                // arm is still required); never reached.
                Err(_) => return,
            }
        }
    }

    fn flush(&mut self) {
        // Cannot fail (see `write_all`).
        self.uart.flush().ok();
    }
}
