//! Host protocol: PING/SCAN replies, line tolerance and the exact JSON line format.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests: a failed unwrap is a failed test"
)]

mod common;

use common::{fixture, is_scan_line, run_until};
use ict_core::line::{Command, LineReader};
use ict_core::{Activity, BoardId, Pair};

#[test]
fn ping_gets_exactly_pong_lf() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"PING\n");
    let acts = run_until(&mut fx, &time, 10_000);
    assert_eq!(acts, vec![Activity::Pong]);
    assert_eq!(fx.serial().out, b"PONG\n");
}

#[test]
fn scan_gets_exactly_one_json_line() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"SCAN\n");
    let acts = run_until(&mut fx, &time, 1_000_000);
    assert!(
        matches!(acts.as_slice(), [Activity::HostScan(_)]),
        "{acts:?}"
    );
    let out = &fx.serial().out;
    assert_eq!(fx.serial().lines().len(), 1);
    assert_eq!(out.last(), Some(&b'\n'));
    assert!(!out.contains(&b'\r'));
    let lines = fx.serial().lines();
    assert!(is_scan_line(&lines[0]), "{}", &lines[0][..80]);
}

#[test]
fn crlf_bare_cr_and_lowercase_are_tolerated() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"PING\r\n");
    fx.serial_mut().send_at(3_000, b"ping\r");
    fx.serial_mut().send_at(4_000, b"  Ping \t\n");
    let acts = run_until(&mut fx, &time, 10_000);
    assert_eq!(acts, vec![Activity::Pong; 3]);
    assert_eq!(fx.serial().out, b"PONG\nPONG\nPONG\n");
}

#[test]
fn empty_lines_and_garbage_produce_no_output() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"\n\n\r\n\r\r");
    fx.serial_mut()
        .send_at(3_000, b"HELLO\nPIN\nPINGG\nSCANNER\n");
    fx.serial_mut()
        .send_at(4_000, &[0x00, 0xFF, 0x80, b'\n', 0x1B, b'[', b'A', b'\n']);
    fx.serial_mut().send_at(5_000, b"{\"cmd\":\"SCAN\"}\n");
    let acts = run_until(&mut fx, &time, 20_000);
    assert!(acts.is_empty(), "{acts:?}");
    assert!(fx.serial().out.is_empty());
    // ...and the next real command still works.
    fx.serial_mut().send_at(21_000, b"PING\n");
    run_until(&mut fx, &time, 30_000);
    assert_eq!(fx.serial().out, b"PONG\n");
}

#[test]
fn glitch_bytes_around_a_command_are_ignored() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"\x00PING\xFF\n");
    fx.serial_mut().send_at(3_000, b"\xFF\xFEping\x00\r\n");
    let acts = run_until(&mut fx, &time, 10_000);
    assert_eq!(acts, vec![Activity::Pong; 2]);
    assert_eq!(fx.serial().out, b"PONG\nPONG\n");
}

#[test]
fn stray_printable_byte_expires_before_the_next_command() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"x");
    fx.serial_mut().send_at(3_000_000, b"PING\n");
    run_until(&mut fx, &time, 3_100_000);
    assert_eq!(fx.serial().out, b"PONG\n");
}

#[test]
fn rx_error_between_commands_does_not_eat_the_next_one() {
    let (mut fx, time) = fixture();
    fx.serial_mut().error_at(2_000);
    fx.serial_mut().send_at(3_000_000, b"PING\n");
    run_until(&mut fx, &time, 3_100_000);
    assert_eq!(fx.serial().out, b"PONG\n");
}

#[test]
fn line_split_across_a_long_transmit_is_not_expired() {
    let (mut fx, time) = fixture();
    fx.serial_mut().tx_us_per_byte = 87; // 115200 8N1: the scan line takes ~0.52 s
    fx.serial_mut().send_at(2_000, b"SCAN\n");
    // "PI" is read between pairs near the end of the scan; "NG\n" arrives 150 ms later,
    // while the line is still being sent, and is only read after it (> 0.5 s later).
    fx.serial_mut().send_at(190_000, b"PI");
    fx.serial_mut().send_at(340_000, b"NG\n");
    run_until(&mut fx, &time, 2_000_000);
    let lines = fx.serial().lines();
    assert_eq!(lines.len(), 2, "{:?}", lines.get(1));
    assert!(is_scan_line(&lines[0]));
    assert_eq!(lines[1], "PONG");
}

#[test]
fn overlong_line_is_dropped_whole_and_does_not_leak_into_the_next() {
    let (mut fx, time) = fixture();
    let mut long = vec![b'X'; 100];
    long.extend_from_slice(b"PING\n");
    fx.serial_mut().send_at(2_000, &long);
    fx.serial_mut().send_at(3_000, b"PING\n");
    run_until(&mut fx, &time, 10_000);
    assert_eq!(fx.serial().out, b"PONG\n");
}

#[test]
fn rx_error_drops_only_the_line_in_progress() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"PI");
    fx.serial_mut().error_at(2_100);
    fx.serial_mut().send_at(2_200, b"NG\n");
    fx.serial_mut().send_at(3_000, b"PING\n");
    run_until(&mut fx, &time, 10_000);
    assert_eq!(fx.serial().out, b"PONG\n");
}

#[test]
fn commands_in_one_burst_are_answered_in_order() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"PING\nSCAN\nPING\n");
    let acts = run_until(&mut fx, &time, 1_000_000);
    assert_eq!(acts.len(), 3, "{acts:?}");
    let lines = fx.serial().lines();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], "PONG");
    assert!(is_scan_line(&lines[1]));
    assert_eq!(lines[2], "PONG");
}

#[test]
fn ping_sent_during_a_host_scan_is_answered_after_it() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"SCAN\n");
    fx.serial_mut().send_at(50_000, b"PING\n");
    run_until(&mut fx, &time, 1_000_000);
    let lines = fx.serial().lines();
    assert_eq!(lines.len(), 2);
    assert!(is_scan_line(&lines[0]));
    assert_eq!(lines[1], "PONG");
}

#[test]
fn second_host_scan_gets_its_own_line() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"SCAN\n");
    fx.serial_mut().send_at(50_000, b"SCAN\n");
    run_until(&mut fx, &time, 2_000_000);
    let lines = fx.serial().lines();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|l| is_scan_line(l)));
}

/// Reference formatter (std `format!`) for the exact contract line.
fn reference_line(board_id: &str, scan_ms: u32, readings: &ict_core::Readings) -> String {
    let entries: Vec<String> = readings
        .iter()
        .map(|(p, mv)| {
            format!(
                r#"{{"a":{},"b":{},"mv":{}}}"#,
                p.source().index(),
                p.sink().index(),
                mv
            )
        })
        .collect();
    format!(
        r#"{{"board_id":"{board_id}","scan_ms":{scan_ms},"readings":[{}]}}"#,
        entries.join(",")
    ) + "\n"
}

#[test]
fn scan_line_matches_the_contract_byte_for_byte() {
    let (mut fx, time) = fixture();
    fx.serial_mut().send_at(2_000, b"SCAN\n");
    let acts = run_until(&mut fx, &time, 1_000_000);
    let Activity::HostScan(stats) = acts[0] else {
        panic!("{acts:?}")
    };
    let expected = reference_line("ICT-TEST", stats.scan_ms, fx.readings());
    assert_eq!(
        String::from_utf8(fx.serial().out.clone()).unwrap(),
        expected
    );
}

#[test]
fn scan_line_encodes_extreme_values() {
    let mut readings = ict_core::Readings::new();
    readings.set(Pair::from_indices(0, 1).unwrap(), 0);
    readings.set(Pair::from_indices(15, 14).unwrap(), 9_999); // clamps to 3300
    let mut port = common::MockSerial::new(std::rc::Rc::new(std::cell::Cell::new(0)));
    let id = BoardId::new("ICT-\"Q\"\\").unwrap();
    ict_core::json::write_scan_line(&mut port, &id, u32::MAX, &readings);
    let line = String::from_utf8(port.out.clone()).unwrap();
    assert!(line.starts_with(
        r#"{"board_id":"ICT-\"Q\"\\","scan_ms":4294967295,"readings":[{"a":0,"b":1,"mv":0},"#
    ));
    assert!(line.ends_with("{\"a\":15,\"b\":14,\"mv\":3300}]}\n"));
    assert_eq!(port.flushes.len(), 1, "line is flushed once at the end");
}

#[test]
fn board_id_validation() {
    assert!(BoardId::new("").is_none());
    assert!(BoardId::new("bad\nid").is_none());
    assert!(BoardId::new("tab\there").is_none());
    assert!(BoardId::new("zażółć").is_none());
    assert!(BoardId::new(&"x".repeat(33)).is_none());
    assert_eq!(BoardId::new(&"x".repeat(32)).unwrap().as_str().len(), 32);
    let mac = [0x24, 0xA1, 0xB2, 0xC3, 0xD4, 0x0E];
    assert_eq!(
        BoardId::from_mac("ICT-", &mac).unwrap().as_str(),
        "ICT-24A1B2C3D40E"
    );
    assert!(BoardId::from_mac(&"p".repeat(21), &mac).is_none());
}

#[test]
fn line_reader_tags_lines_by_their_first_byte() {
    let mut r = LineReader::new();
    assert_eq!(r.push(b'S', 0, true), None);
    assert!(r.is_partial());
    assert_eq!(r.push(b'C', 1, false), None);
    assert_eq!(r.push(b'A', 2, false), None);
    assert_eq!(r.push(b'N', 3, false), None);
    let got = r.push(b'\n', 4, false).unwrap();
    assert_eq!(got.command, Command::Scan);
    assert!(got.tagged);
    assert!(!r.is_partial());
    let got = "PING\n".bytes().find_map(|b| r.push(b, 5, false)).unwrap();
    assert!(!got.tagged);
    assert_eq!(r.idle_us(105), 100);
}

#[test]
fn command_parse() {
    assert_eq!(Command::parse(b"PING"), Some(Command::Ping));
    assert_eq!(Command::parse(b" scan "), Some(Command::Scan));
    assert_eq!(Command::parse(b"SCAN!"), None);
    assert_eq!(Command::parse(b""), None);
}
