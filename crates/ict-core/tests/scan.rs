//! Scan sequencing, mux safety, ADC conversion rule and settling behaviour.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests: a failed unwrap is a failed test"
)]

mod common;

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use common::{Event, MockBoard, Time, linear_cal, steady_raw};
use ict_core::adc::report_mv;
use ict_core::protocol::{ADC_SATURATION_RAW, MV_MAX, PAIR_COUNT};
use ict_core::scan::{ScanConfig, measure_pair, scan};
use ict_core::{Pair, Readings};

fn board() -> MockBoard {
    let time: Time = Rc::new(Cell::new(0));
    MockBoard::new(time)
}

fn run_scan(b: &mut MockBoard, cfg: &ScanConfig) -> (Readings, ict_core::ScanStats) {
    let mut readings = Readings::new();
    let stats = scan(b, cfg, &mut readings, |_| {});
    (readings, stats)
}

#[test]
fn pair_order_and_index_cover_all_240_directed_pairs() {
    let pairs: Vec<Pair> = Pair::all().collect();
    assert_eq!(pairs.len(), PAIR_COUNT);
    for (i, p) in pairs.iter().enumerate() {
        assert_ne!(p.source(), p.sink());
        assert_eq!(p.index(), i);
    }
    let unique: HashSet<(u8, u8)> = pairs
        .iter()
        .map(|p| (p.source().index(), p.sink().index()))
        .collect();
    assert_eq!(unique.len(), 240);
    assert!(unique.contains(&(3, 9)) && unique.contains(&(9, 3)));
    assert_eq!(
        pairs
            .first()
            .map(|p| (p.source().index(), p.sink().index())),
        Some((0, 1))
    );
    assert_eq!(
        pairs.last().map(|p| (p.source().index(), p.sink().index())),
        Some((15, 14))
    );
    assert!(Pair::from_indices(4, 4).is_none());
    assert!(Pair::from_indices(16, 0).is_none());
}

#[test]
fn channel_select_bits_are_s0_first() {
    let ch = ict_core::Channel::new(0b1010).unwrap();
    assert_eq!(ch.select_bits(), [false, true, false, true]);
    assert!(ict_core::Channel::new(16).is_none());
}

#[test]
fn every_pair_uses_disable_select_enable_sample_disable() {
    let mut b = board();
    let (_, _) = run_scan(&mut b, &ScanConfig::DEFAULT);

    assert!(b.violations.is_empty(), "{:?}", b.violations);
    assert!(!b.enabled, "muxes must be off after the scan");
    assert_eq!(b.events.first(), Some(&Event::Disable));
    assert_eq!(b.events.last(), Some(&Event::Disable));

    // Split the event log at each Select: Disable must directly precede it, Enable directly
    // follow it, then only reads, then Disable.
    let mut i = 0;
    let mut seen = Vec::new();
    while i < b.events.len() {
        if let Event::Select(pair) = b.events[i] {
            assert_eq!(
                b.events[i - 1],
                Event::Disable,
                "select without disable first"
            );
            assert_eq!(b.events[i + 1], Event::Enable, "enable must follow select");
            let mut j = i + 2;
            let mut reads = 0;
            while b.events[j] == Event::Read {
                reads += 1;
                j += 1;
            }
            assert!(reads >= 2, "at least two samples per pair");
            assert_eq!(b.events[j], Event::Disable, "disable right after sampling");
            seen.push(pair);
            i = j;
        }
        i += 1;
    }
    assert_eq!(seen, Pair::all().collect::<Vec<_>>());
}

#[test]
fn readings_follow_the_adc_model() {
    let mut b = board();
    let (readings, stats) = run_scan(&mut b, &ScanConfig::DEFAULT);
    for (pair, mv) in readings.iter() {
        assert_eq!(mv, linear_cal(steady_raw(pair)), "{pair:?}");
    }
    assert_eq!(stats.unsettled, 0);
}

#[test]
fn saturation_and_clamping_rule() {
    let cal = |raw: u16| raw; // pretend 1 code = 1 mV
    assert_eq!(report_mv(ADC_SATURATION_RAW, cal), MV_MAX);
    assert_eq!(report_mv(4095, cal), MV_MAX);
    assert_eq!(report_mv(u16::MAX, cal), MV_MAX);
    assert_eq!(report_mv(4084, |_| 3150), 3150);
    assert_eq!(report_mv(4084, |_| 3400), MV_MAX, "calibrated values clamp");
    assert_eq!(report_mv(0, cal), 0);
    assert_eq!(report_mv(1234, cal), 1234);
}

#[test]
fn saturated_raw_reports_3300_even_with_a_low_calibration() {
    let mut b = board();
    b.model = Box::new(|pair, _| if pair.index() == 0 { 4090 } else { 4084 });
    b.calibrate = |_| 3100;
    let (readings, _) = run_scan(&mut b, &ScanConfig::DEFAULT);
    assert_eq!(readings.get(Pair::from_indices(0, 1).unwrap()), 3300);
    assert_eq!(readings.get(Pair::from_indices(0, 2).unwrap()), 3100);
}

/// RC charge towards `target` raw with time constant `tau_us` from 0.
fn rc(target: f64, tau_us: f64, t_us: u64) -> u16 {
    #[allow(clippy::cast_precision_loss, reason = "test model")]
    let v = target * (1.0 - (-(t_us as f64) / tau_us).exp());
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "test model"
    )]
    let raw = v.round() as u16;
    raw
}

#[test]
fn capacitive_pair_is_sampled_after_it_settles() {
    let rail = Pair::from_indices(0, 15).unwrap();
    let mut b = board();
    b.model = Box::new(move |pair, t| {
        if pair == rail {
            rc(3000.0, 1_500.0, t)
        } else {
            steady_raw(pair)
        }
    });
    let mut extra = ScanConfig::DEFAULT.extra_budget_us;
    let sample = measure_pair(&mut b, rail, &ScanConfig::DEFAULT, &mut extra);
    assert!(sample.settled);
    // Within ~1.5 % of the final value, far better than an immediate sample (~13 %).
    assert!(sample.raw > 2950, "raw {} not settled", sample.raw);
    assert!(
        extra < ScanConfig::DEFAULT.extra_budget_us,
        "used extra windows"
    );
    assert!(!b.enabled);
}

#[test]
fn never_settling_input_is_bounded_by_pair_limit_and_scan_budget() {
    let mut b = board();
    // A slow ramp: consecutive windows always differ by more than the tolerance.
    b.model = Box::new(|_, t| u16::try_from((t / 10).min(4000)).unwrap());
    let cfg = ScanConfig::DEFAULT;
    let (_, stats) = run_scan(&mut b, &cfg);

    assert_eq!(usize::from(stats.unsettled), PAIR_COUNT);
    // Minimum per pair: settle + 2 windows of 8 conversions at 40 µs.
    let min_pair_us = u64::from(cfg.settle_us) + 2 * 8 * 40;
    let bound = 240 * min_pair_us + u64::from(cfg.extra_budget_us) + 240 * 8 * 40;
    assert!(
        stats.elapsed_us <= bound,
        "scan took {} µs, bound {bound} µs",
        stats.elapsed_us
    );
    assert!(!b.enabled);
    assert!(b.violations.is_empty());
}

#[test]
fn per_pair_limit_caps_a_single_slow_pair() {
    let rail = Pair::from_indices(0, 15).unwrap();
    let mut b = board();
    b.model = Box::new(move |pair, t| {
        if pair == rail {
            u16::try_from((t / 5).min(4000)).unwrap()
        } else {
            steady_raw(pair)
        }
    });
    let cfg = ScanConfig {
        max_pair_us: 5_000,
        ..ScanConfig::DEFAULT
    };
    let mut extra = cfg.extra_budget_us;
    let start = b.time.get();
    let sample = measure_pair(&mut b, rail, &cfg, &mut extra);
    let took = b.time.get() - start;
    assert!(!sample.settled);
    assert!(took <= 5_000 + 8 * 40, "pair took {took} µs");
}

#[test]
fn default_scan_time_leaves_room_for_transmit() {
    let mut b = board();
    let (_, stats) = run_scan(&mut b, &ScanConfig::DEFAULT);
    // ~6.0 KB at 115200 baud takes ~520 ms; keep the scan itself well under 0.5 s.
    assert!(stats.scan_ms < 400, "scan_ms = {}", stats.scan_ms);
    assert_eq!(
        u64::from(stats.scan_ms),
        (stats.elapsed_us + 500) / 1000,
        "scan_ms is the rounded elapsed time"
    );
}

#[test]
fn noisy_input_settles_close_to_its_mean() {
    let mut b = board();
    let rng = Cell::new(0x1234_5678_u32);
    b.model = Box::new(move |_, _| {
        // xorshift noise, ±12 codes around 2000
        let mut x = rng.get();
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        rng.set(x);
        u16::try_from(1988 + (x % 25)).unwrap()
    });
    let (readings, stats) = run_scan(&mut b, &ScanConfig::DEFAULT);
    let expected = linear_cal(2000);
    for (pair, mv) in readings.iter() {
        assert!(mv.abs_diff(expected) <= 5, "{pair:?}: {mv} vs {expected}");
    }
    assert!(stats.scan_ms < 600, "scan_ms = {}", stats.scan_ms);
}

#[test]
fn zero_window_config_is_clamped_not_divided_by() {
    let mut b = board();
    let cfg = ScanConfig {
        window: 0,
        ..ScanConfig::DEFAULT
    };
    let (readings, _) = run_scan(&mut b, &cfg);
    let p = Pair::from_indices(2, 5).unwrap();
    assert_eq!(readings.get(p), linear_cal(steady_raw(p)));
}

#[test]
fn between_pairs_hook_runs_once_per_pair_with_increasing_time() {
    let mut b = board();
    let mut readings = Readings::new();
    let mut times = Vec::new();
    let stats = scan(&mut b, &ScanConfig::DEFAULT, &mut readings, |now| {
        times.push(now);
    });
    assert_eq!(times.len(), 240);
    assert!(times.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(stats.unsettled, 0);
}

#[test]
fn frozen_clock_cannot_trap_a_pair_connected() {
    let mut b = board();
    b.adc_us = 0; // reads take no time: the time limits alone could never end the loop
    let reads = Cell::new(0_u32);
    b.model = Box::new(move |_, _| {
        reads.set(reads.get() + 1);
        if (reads.get() / 8).is_multiple_of(2) {
            100
        } else {
            3000
        }
    });
    let cfg = ScanConfig::DEFAULT;
    let mut extra = cfg.extra_budget_us;
    let sample = measure_pair(&mut b, Pair::from_indices(0, 15).unwrap(), &cfg, &mut extra);
    assert!(!sample.settled);
    assert!(!b.enabled);
    let read_count = b.events.iter().filter(|e| **e == Event::Read).count();
    let max_windows = 2 + usize::try_from(ict_core::scan::MAX_EXTRA_WINDOWS).unwrap();
    assert!(read_count <= max_windows * 8, "{read_count} reads");
}
