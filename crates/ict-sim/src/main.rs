//! Host simulator for the ICT-SCAN PRO fixture.
//!
//! Will run `ict-core` against simulated PCB fault scenarios, speaking the
//! serial protocol on stdin/stdout so `socat` can expose it as a virtual
//! serial port to the desktop app. Not implemented yet.

use std::process::ExitCode;

use ict_core::protocol;

fn main() -> ExitCode {
    eprintln!(
        "ict-sim {}: simulator not implemented yet ({} channels, {} directed pairs)",
        env!("CARGO_PKG_VERSION"),
        protocol::CHANNELS,
        protocol::PAIR_COUNT,
    );
    ExitCode::FAILURE
}
