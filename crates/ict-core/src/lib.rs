//! Hardware-independent core of the ICT-SCAN PRO fixture firmware.
//!
//! Protocol handling, scan sequencing and JSON formatting live here, behind
//! hardware traits, so the same code runs on the ESP32 (`no_std`) and on the
//! host (`std` feature, used by `ict-sim` and tests).
#![no_std]

#[cfg(feature = "std")]
extern crate std;

pub mod protocol;
