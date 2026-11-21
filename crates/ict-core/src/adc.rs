//! Raw ADC code → reported millivolts.

use crate::protocol::{ADC_SATURATION_RAW, MV_MAX};

/// Applies the contract's conversion rule: `raw >= 4085` (saturated) reports [`MV_MAX`];
/// anything else is converted by `calibrate` (eFuse line fit) and clamped to `0..=3300`.
pub fn report_mv(raw: u16, calibrate: impl FnOnce(u16) -> u16) -> u16 {
    if raw >= ADC_SATURATION_RAW {
        MV_MAX
    } else {
        calibrate(raw).min(MV_MAX)
    }
}
