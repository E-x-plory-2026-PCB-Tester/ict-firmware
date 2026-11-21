//! Trigger button: debouncing and arbitration against host commands.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests: a failed unwrap is a failed test"
)]

mod common;

use common::{bouncy_press, fixture, is_scan_line, run_until};
use ict_core::Activity;
use ict_core::button::Debouncer;

const MS: u64 = 1_000;

fn button_scans(acts: &[Activity]) -> usize {
    acts.iter()
        .filter(|a| matches!(a, Activity::ButtonScan(_)))
        .count()
}

#[test]
fn debouncer_fires_once_per_press_after_bounce() {
    let mut d = Debouncer::new(false, 0, 20_000);
    let mut press = bouncy_press(10 * MS, 200 * MS);
    let mut events = Vec::new();
    for t in (0..400 * MS).step_by(100) {
        if d.update(press(t), t) {
            events.push(t);
        }
    }
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0] >= 30 * MS && events[0] < 35 * MS, "{events:?}");
    assert!(!d.is_pressed(), "released at the end");
}

#[test]
fn debouncer_ignores_short_glitches() {
    let mut d = Debouncer::new(false, 0, 20_000);
    for t in (0..100 * MS).step_by(100) {
        let glitch = (40 * MS..45 * MS).contains(&t);
        assert!(!d.update(glitch, t));
    }
}

#[test]
fn button_held_at_boot_never_fires_until_released_and_pressed_again() {
    let mut d = Debouncer::new(true, 0, 20_000);
    for t in (0..100 * MS).step_by(100) {
        assert!(!d.update(true, t));
    }
    let mut fired = 0;
    for t in (100 * MS..300 * MS).step_by(100) {
        let pressed = t >= 200 * MS;
        fired += usize::from(d.update(pressed, t));
    }
    assert_eq!(fired, 1);
}

#[test]
fn press_runs_one_unsolicited_scan() {
    let (mut fx, time) = fixture();
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 80 * MS));
    let acts = run_until(&mut fx, &time, 2_000 * MS);
    assert_eq!(button_scans(&acts), 1, "{acts:?}");
    let lines = fx.serial().lines();
    assert_eq!(lines.len(), 1);
    assert!(is_scan_line(&lines[0]));
}

#[test]
fn long_hold_is_still_one_scan_and_a_second_press_rearms() {
    let (mut fx, time) = fixture();
    let mut first = bouncy_press(10 * MS, 3_000 * MS);
    let mut second = bouncy_press(3_500 * MS, 3_600 * MS);
    fx.board_mut().button = Box::new(move |t| first(t) || second(t));
    let acts = run_until(&mut fx, &time, 5_000 * MS);
    assert_eq!(button_scans(&acts), 2, "{acts:?}");
    assert_eq!(fx.serial().lines().len(), 2);
}

#[test]
fn press_while_a_command_line_is_arriving_is_ignored() {
    let (mut fx, time) = fixture();
    // "PI" arrives just before the press is debounced; "NG\n" completes it later.
    fx.serial_mut().send_at(25 * MS, b"PI");
    fx.serial_mut().send_at(60 * MS, b"NG\n");
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 200 * MS));
    let acts = run_until(&mut fx, &time, 1_000 * MS);
    assert_eq!(acts, vec![Activity::PressIgnored, Activity::Pong]);
    assert_eq!(fx.serial().out, b"PONG\n");
}

#[test]
fn press_with_a_queued_command_is_ignored_and_does_not_fire_after_it() {
    let (mut fx, time) = fixture();
    // The SCAN arrives while the button is held down; the press is swallowed by the command.
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 1_500 * MS));
    fx.serial_mut().send_at(20 * MS, b"SCAN\n");
    let acts = run_until(&mut fx, &time, 3_000 * MS);
    assert_eq!(button_scans(&acts), 0, "{acts:?}");
    assert_eq!(fx.serial().lines().len(), 1, "only the host's scan line");
}

#[test]
fn stale_partial_line_does_not_block_the_button() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2 * MS, b"garbage-without-newline");
    fx.board_mut().button = Box::new(bouncy_press(1_000 * MS, 1_100 * MS));
    let acts = run_until(&mut fx, &time, 3_000 * MS);
    assert_eq!(button_scans(&acts), 1, "{acts:?}");
}

#[test]
fn scan_sent_during_a_button_scan_is_answered_by_that_line() {
    let (mut fx, time) = fixture();
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 60 * MS));
    // Button scan starts ~30 ms and lasts ~250 ms.
    fx.serial_mut().send_at(100 * MS, b"SCAN\n");
    let acts = run_until(&mut fx, &time, 3_000 * MS);
    assert_eq!(button_scans(&acts), 1, "{acts:?}");
    assert!(acts.contains(&Activity::ScanCoalesced), "{acts:?}");
    let lines = fx.serial().lines();
    assert_eq!(lines.len(), 1, "no second line for the coalesced SCAN");
    assert!(is_scan_line(&lines[0]));
}

#[test]
fn scan_straddling_the_end_of_a_button_scan_is_still_coalesced() {
    let (mut fx, time) = fixture();
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 60 * MS));
    // The button scan runs ~32-234 ms; the rest of the line lands just after it.
    fx.serial_mut().send_at(200 * MS, b"SC");
    fx.serial_mut().send_at(250 * MS, b"AN\n");
    let acts = run_until(&mut fx, &time, 3_000 * MS);
    assert!(acts.contains(&Activity::ScanCoalesced), "{acts:?}");
    assert_eq!(fx.serial().lines().len(), 1);
}

#[test]
fn junk_during_a_button_scan_does_not_swallow_a_later_scan() {
    let (mut fx, time) = fixture();
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 60 * MS));
    fx.serial_mut().send_at(100 * MS, b" ");
    fx.serial_mut().send_at(10_000 * MS, b"SCAN\n");
    let acts = run_until(&mut fx, &time, 11_000 * MS);
    assert_eq!(button_scans(&acts), 1, "{acts:?}");
    assert!(
        acts.iter().any(|a| matches!(a, Activity::HostScan(_))),
        "{acts:?}"
    );
    assert_eq!(
        fx.serial().lines().len(),
        2,
        "the late SCAN gets its own line"
    );
}

#[test]
fn tagged_scan_completing_after_the_grace_window_gets_its_own_line() {
    let (mut fx, time) = fixture();
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 60 * MS));
    // Starts during the scan (ends ~234 ms), completes 300 ms after it: within the stale
    // timeout but past the 100 ms coalescing grace.
    fx.serial_mut().send_at(200 * MS, b" ");
    fx.serial_mut().send_at(540 * MS, b"SCAN\n");
    let acts = run_until(&mut fx, &time, 2_000 * MS);
    assert!(!acts.contains(&Activity::ScanCoalesced), "{acts:?}");
    assert_eq!(fx.serial().lines().len(), 2);
}

#[test]
fn ping_sent_during_a_button_scan_is_answered_right_after_it() {
    let (mut fx, time) = fixture();
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 60 * MS));
    fx.serial_mut().send_at(100 * MS, b"PING\nSCAN\n");
    let acts = run_until(&mut fx, &time, 3_000 * MS);
    assert_eq!(button_scans(&acts), 1, "{acts:?}");
    let lines = fx.serial().lines();
    assert_eq!(lines.len(), 2, "{:?}", &lines[1..]);
    assert!(is_scan_line(&lines[0]));
    assert_eq!(lines[1], "PONG");
}

#[test]
fn commands_after_a_button_scan_behave_normally() {
    let (mut fx, time) = fixture();
    fx.board_mut().button = Box::new(bouncy_press(10 * MS, 60 * MS));
    fx.serial_mut().send_at(2_000 * MS, b"SCAN\n");
    let acts = run_until(&mut fx, &time, 4_000 * MS);
    assert_eq!(button_scans(&acts), 1);
    assert!(acts.iter().any(|a| matches!(a, Activity::HostScan(_))));
    assert_eq!(fx.serial().lines().len(), 2);
}
