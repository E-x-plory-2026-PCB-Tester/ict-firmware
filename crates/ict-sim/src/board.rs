//! `ict-core` hardware traits implemented on the circuit model.
//!
//! Time is virtual: `now = wall-clock time since start + skipped time`. With pacing on,
//! delays really wait, so scans take as long as on the ESP32; with `--instant` they are
//! skipped (added to the offset) and scans finish at once while `scan_ms` still reports the
//! modelled duration.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ict_core::{Adc, Clock, MuxBus, Pair, TriggerButton};

use crate::circuit::Circuit;

/// One ADC1 conversion on the ESP32 takes about this long.
const ADC_CONVERSION_US: u32 = 40;
/// Input voltage that reads as raw 4095 at 11 dB (the ESP32 saturates near 3.2 V).
const ADC_FULL_SCALE_MV: f64 = 3200.0;
/// A simulated button press.
const PRESS_US: u64 = 120_000;
/// Contact bounce after each edge.
const BOUNCE_US: u64 = 2_000;

pub struct SimBoard {
    circuit: Circuit,
    paced: bool,
    start: Instant,
    skipped_us: u64,
    enabled: bool,
    selected: Option<Pair>,
    noise_mv: f64,
    rng: Rng,
    press_request: Arc<AtomicBool>,
    press_start_us: Option<u64>,
}

impl SimBoard {
    pub fn new(
        circuit: Circuit,
        paced: bool,
        noise_mv: f64,
        seed: u64,
        press_request: Arc<AtomicBool>,
    ) -> Self {
        Self {
            circuit,
            paced,
            start: Instant::now(),
            skipped_us: 0,
            enabled: false,
            selected: None,
            noise_mv,
            rng: Rng(seed),
            press_request,
            press_start_us: None,
        }
    }

    fn time_us(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_micros())
            .unwrap_or(u64::MAX)
            .saturating_add(self.skipped_us)
    }

    fn wait_until(&self, target_us: u64) {
        loop {
            let now = self.time_us();
            if now >= target_us {
                return;
            }
            let left = target_us - now;
            if left > 2_000 {
                std::thread::sleep(Duration::from_micros(left - 1_000));
            } else {
                std::hint::spin_loop();
            }
        }
    }
}

impl MuxBus for SimBoard {
    fn disable(&mut self) {
        self.enabled = false;
        let now = self.time_us();
        self.circuit.connect(now, None);
    }

    fn enable(&mut self) {
        self.enabled = true;
        let now = self.time_us();
        let connection = self.selected.map(|p| {
            (
                usize::from(p.source().index()),
                usize::from(p.sink().index()),
            )
        });
        self.circuit.connect(now, connection);
    }

    fn select(&mut self, pair: Pair) {
        if self.enabled {
            // Never happens with ict-core; would glitch current into other channels on hardware.
            eprintln!("ict-sim: MUX CONTRACT VIOLATION: S0..S3 changed while MUX_EN is LOW");
        }
        self.selected = Some(pair);
    }
}

impl Adc for SimBoard {
    fn read_raw(&mut self) -> u16 {
        self.delay_us(ADC_CONVERSION_US);
        let now = self.time_us();
        let mv = self.circuit.tap_mv(now) + self.rng.gaussian() * self.noise_mv;
        let raw = (mv / ADC_FULL_SCALE_MV * 4095.0).round().clamp(0.0, 4095.0);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0..=4095 above"
        )]
        let raw = raw as u16;
        raw
    }

    fn raw_to_mv(&self, raw: u16) -> u16 {
        let mv = (f64::from(raw) * ADC_FULL_SCALE_MV / 4095.0).round();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "raw <= 4095 maps into 0..=3200"
        )]
        let mv = mv as u16;
        mv
    }
}

impl Clock for SimBoard {
    fn now_us(&mut self) -> u64 {
        self.time_us()
    }

    fn delay_us(&mut self, us: u32) {
        if self.paced {
            let target = self.time_us().saturating_add(u64::from(us));
            self.wait_until(target);
        } else {
            self.skipped_us = self.skipped_us.saturating_add(u64::from(us));
        }
    }
}

impl TriggerButton for SimBoard {
    /// A requested press is held for 120 ms with 2 ms of contact bounce at each edge.
    fn is_pressed(&mut self) -> bool {
        let now = self.time_us();
        if self.press_start_us.is_none() && self.press_request.swap(false, Ordering::Relaxed) {
            self.press_start_us = Some(now);
        }
        let Some(start) = self.press_start_us else {
            return false;
        };
        let t = now.saturating_sub(start);
        let bounce_phase = |since_edge: u64| (since_edge / 300) % 2 == 1;
        if t < BOUNCE_US {
            !bounce_phase(t)
        } else if t < PRESS_US {
            true
        } else if t < PRESS_US + BOUNCE_US {
            bounce_phase(t - PRESS_US)
        } else {
            self.press_start_us = None;
            false
        }
    }
}

/// splitmix64 with a Box-Muller normal deviate.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `(0, 1]`.
    fn unit(&mut self) -> f64 {
        /// 2^-53: one step of a 53-bit mantissa.
        const STEP: f64 = 1.0 / 9_007_199_254_740_992.0;
        #[allow(
            clippy::cast_precision_loss,
            reason = "53 random bits fit the mantissa"
        )]
        let x = ((self.next_u64() >> 11) + 1) as f64;
        x * STEP
    }

    fn gaussian(&mut self) -> f64 {
        let (u1, u2) = (self.unit(), self.unit());
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}
