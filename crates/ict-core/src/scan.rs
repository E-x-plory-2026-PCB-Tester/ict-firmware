//! 240-pair matrix scan with mux-safe sequencing and adaptive settling.
//!
//! Per pair: `MUX_EN` HIGH → select both muxes → `MUX_EN` LOW → settle → sample windows until
//! two consecutive window means agree → `MUX_EN` HIGH. The disable at the end is done by a drop
//! guard, so it also happens on any early return added later.
//!
//! Settling (capacitors on power rails, cable/mux capacitance): the reading is the mean of a
//! window of samples, and a pair is accepted once two consecutive window means differ by at
//! most [`ScanConfig::stable_raw`] codes, i.e. the input has stopped drifting. Pairs still
//! drifting may take extra windows, bounded per pair by [`ScanConfig::max_pair_us`] and per
//! scan by [`ScanConfig::extra_budget_us`]. The worst case is therefore
//! `240 × (settle + 2 windows) + extra_budget_us`, which keeps scan + transmit far inside the
//! desktop app's 4.5 s timeout. A capacitor that cannot fully charge in time reads a partial
//! charge that depends on its charge when the pair starts (left by earlier pairs, including the
//! previous scan's reverse pairs, and decaying with the time since), so such readings need not
//! repeat between the golden sample and the board under test.

use core::ops::{Deref, DerefMut};

use crate::adc::report_mv;
use crate::hw::{Adc, Clock, MuxBus, Pair};
use crate::protocol::{MV_MAX, PAIR_COUNT};

/// Largest accepted [`ScanConfig::window`].
pub const MAX_WINDOW: u8 = 64;

/// Hard cap on windows beyond the first two per pair, independent of the clock: the time
/// limits alone cannot end the loop if the clock does not advance across ADC reads.
pub const MAX_EXTRA_WINDOWS: u32 = 256;

/// Scan timing knobs. [`ScanConfig::DEFAULT`] targets ~0.2 s per scan on an ESP32
/// (~40 µs per ADC1 conversion: 240 × (200 µs settle + 2 windows × 8 × 40 µs)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanConfig {
    /// Wait after `MUX_EN` LOW before the first sample.
    pub settle_us: u32,
    /// Extra wait between samples (the ADC conversion time already spaces them).
    pub sample_gap_us: u32,
    /// Samples averaged per window, `1..=MAX_WINDOW` (out-of-range values are clamped).
    pub window: u8,
    /// Settled when consecutive window means differ by at most this many raw codes.
    pub stable_raw: u16,
    /// Upper bound on time spent on one pair, including settle.
    pub max_pair_us: u32,
    /// Time per scan that drifting pairs may spend beyond their first two windows.
    pub extra_budget_us: u32,
}

impl ScanConfig {
    /// Defaults tuned for the ESP32 fixture.
    pub const DEFAULT: Self = Self {
        settle_us: 200,
        sample_gap_us: 0,
        window: 8,
        stable_raw: 6,
        max_pair_us: 20_000,
        extra_budget_us: 400_000,
    };

    fn window_len(&self) -> u32 {
        u32::from(self.window.clamp(1, MAX_WINDOW))
    }
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Reported millivolts for every directed pair, in [`Pair::all`] order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readings {
    mv: [u16; PAIR_COUNT],
}

impl Readings {
    /// All pairs at [`MV_MAX`] (open circuit).
    pub const fn new() -> Self {
        Self {
            mv: [MV_MAX; PAIR_COUNT],
        }
    }

    /// Reported millivolts for `pair`.
    pub fn get(&self, pair: Pair) -> u16 {
        self.mv.get(pair.index()).copied().unwrap_or(MV_MAX)
    }

    /// Store `mv` (clamped to `0..=3300`) for `pair`.
    pub fn set(&mut self, pair: Pair, mv: u16) {
        if let Some(slot) = self.mv.get_mut(pair.index()) {
            *slot = mv.min(MV_MAX);
        }
    }

    /// `(pair, mv)` in [`Pair::all`] order.
    pub fn iter(&self) -> impl Iterator<Item = (Pair, u16)> + '_ {
        Pair::all().zip(self.mv.iter().copied())
    }
}

impl Default for Readings {
    fn default() -> Self {
        Self::new()
    }
}

/// Outcome of one scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanStats {
    /// Scan duration as reported in the JSON (`scan_ms`), rounded to the nearest ms.
    pub scan_ms: u32,
    /// Exact scan duration.
    pub elapsed_us: u64,
    /// Pairs accepted while their input was still drifting (time or budget ran out).
    pub unsettled: u16,
}

/// Measures all [`PAIR_COUNT`] directed pairs into `out`.
///
/// `between_pairs(now_us)` runs after every pair with both muxes off; the fixture uses it to
/// keep draining UART RX during the scan.
pub fn scan<H: MuxBus + Adc + Clock>(
    hw: &mut H,
    cfg: &ScanConfig,
    out: &mut Readings,
    mut between_pairs: impl FnMut(u64),
) -> ScanStats {
    hw.disable();
    let start = hw.now_us();
    let mut extra_left = cfg.extra_budget_us;
    let mut unsettled: u16 = 0;

    for pair in Pair::all() {
        let sample = measure_pair(hw, pair, cfg, &mut extra_left);
        out.set(pair, report_mv(sample.raw, |raw| hw.raw_to_mv(raw)));
        if !sample.settled {
            unsettled = unsettled.saturating_add(1);
        }
        let now = hw.now_us();
        between_pairs(now);
    }

    hw.disable();
    let elapsed_us = hw.now_us().saturating_sub(start);
    ScanStats {
        scan_ms: u32::try_from(elapsed_us.saturating_add(500) / 1_000).unwrap_or(u32::MAX),
        elapsed_us,
        unsettled,
    }
}

/// A measured pair before conversion to millivolts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairSample {
    /// Mean raw code of the last window.
    pub raw: u16,
    /// `false` when the input was still drifting at the time or budget limit.
    pub settled: bool,
}

/// Connects `pair`, waits for the input to settle and returns the mean raw code.
/// Both muxes are off again when this returns.
pub fn measure_pair<H: MuxBus + Adc + Clock>(
    hw: &mut H,
    pair: Pair,
    cfg: &ScanConfig,
    extra_left_us: &mut u32,
) -> PairSample {
    let mut hw = Connected::new(hw, pair);
    let window = cfg.window_len();
    let tolerance = u32::from(cfg.stable_raw).saturating_mul(window);

    let start = hw.now_us();
    hw.delay_us(cfg.settle_us);
    let mut previous = window_sum(&mut *hw, window, cfg.sample_gap_us);
    let mut extra_windows: u32 = 0;
    loop {
        let window_start = hw.now_us();
        let current = window_sum(&mut *hw, window, cfg.sample_gap_us);
        let now = hw.now_us();
        if previous.abs_diff(current) <= tolerance {
            return PairSample {
                raw: mean(current, window),
                settled: true,
            };
        }
        // Another window costs about as long as this one did (at least 1 µs, so the budget
        // shrinks even with a coarse clock).
        let window_us = u32::try_from(now.saturating_sub(window_start))
            .unwrap_or(u32::MAX)
            .max(1);
        let pair_us = now.saturating_sub(start);
        let over_pair_limit =
            pair_us.saturating_add(u64::from(window_us)) > u64::from(cfg.max_pair_us);
        if over_pair_limit || *extra_left_us < window_us || extra_windows >= MAX_EXTRA_WINDOWS {
            return PairSample {
                raw: mean(current, window),
                settled: false,
            };
        }
        *extra_left_us = extra_left_us.saturating_sub(window_us);
        extra_windows = extra_windows.saturating_add(1);
        previous = current;
    }
}

fn window_sum<H: Adc + Clock>(hw: &mut H, window: u32, gap_us: u32) -> u32 {
    let mut sum: u32 = 0;
    for i in 0..window {
        if i > 0 && gap_us > 0 {
            hw.delay_us(gap_us);
        }
        sum = sum.saturating_add(u32::from(hw.read_raw()));
    }
    sum
}

fn mean(sum: u32, window: u32) -> u16 {
    let window = window.max(1);
    u16::try_from(sum.saturating_add(window / 2) / window).unwrap_or(u16::MAX)
}

/// Both muxes connected to one pair; dropping it drives `MUX_EN` HIGH again.
struct Connected<'a, H: MuxBus> {
    hw: &'a mut H,
}

impl<'a, H: MuxBus> Connected<'a, H> {
    fn new(hw: &'a mut H, pair: Pair) -> Self {
        hw.disable();
        hw.select(pair);
        hw.enable();
        Self { hw }
    }
}

impl<H: MuxBus> Drop for Connected<'_, H> {
    fn drop(&mut self) {
        self.hw.disable();
    }
}

impl<H: MuxBus> Deref for Connected<'_, H> {
    type Target = H;
    fn deref(&self) -> &H {
        self.hw
    }
}

impl<H: MuxBus> DerefMut for Connected<'_, H> {
    fn deref_mut(&mut self) -> &mut H {
        self.hw
    }
}
