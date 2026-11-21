//! Hardware-independent core of the ICT-SCAN PRO fixture firmware.
//!
//! Protocol handling, scan sequencing and JSON formatting live here, behind the hardware
//! traits in [`hw`], so the same code runs on the ESP32 (`no_std`) and on the host (`ict-sim`,
//! tests). The firmware wires [`fixture::Fixture`] to real peripherals and calls
//! [`fixture::Fixture::poll`] forever.
#![no_std]

#[cfg(feature = "std")]
extern crate std;

pub mod adc;
pub mod button;
pub mod fixture;
pub mod hw;
pub mod json;
pub mod line;
pub mod protocol;
pub mod scan;

pub use fixture::{Activity, Fixture, FixtureConfig};
pub use hw::{Adc, Board, Channel, Clock, MuxBus, Pair, RxEvent, SerialPort, TriggerButton};
pub use json::BoardId;
pub use scan::{Readings, ScanConfig, ScanStats};
