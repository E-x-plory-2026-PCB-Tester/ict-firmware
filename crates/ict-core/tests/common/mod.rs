//! Mock hardware shared by the integration tests: a virtual clock, a mux/ADC/button board
//! that records every call and checks the mux contract, and a scripted serial port.
#![allow(dead_code, reason = "each test binary uses a different subset")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers: a failed unwrap is a failed test"
)]

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;

use ict_core::{
    Activity, Adc, BoardId, Clock, Fixture, FixtureConfig, MuxBus, Pair, RxEvent, SerialPort,
    TriggerButton,
};

/// Shared virtual time in µs.
pub type Time = Rc<Cell<u64>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Disable,
    Enable,
    Select(Pair),
    Read,
}

type AdcModel = Box<dyn FnMut(Pair, u64) -> u16>;
type ButtonModel = Box<dyn FnMut(u64) -> bool>;

pub struct MockBoard {
    pub time: Time,
    /// `MUX_EN` LOW.
    pub enabled: bool,
    pub selected: Option<Pair>,
    enabled_at: u64,
    pub events: Vec<Event>,
    pub violations: Vec<String>,
    /// Time one conversion takes.
    pub adc_us: u64,
    /// Raw code for `(pair, µs since MUX_EN LOW)`.
    pub model: AdcModel,
    pub calibrate: fn(u16) -> u16,
    /// Raw button level at a time.
    pub button: ButtonModel,
}

/// Identity-like calibration: raw × 3300 / 4095.
pub fn linear_cal(raw: u16) -> u16 {
    u16::try_from(u32::from(raw) * 3300 / 4095).unwrap()
}

/// A steady per-pair raw code (settles immediately).
pub fn steady_raw(pair: Pair) -> u16 {
    u16::try_from(500 + pair.index() * 10).unwrap()
}

impl MockBoard {
    pub fn new(time: Time) -> Self {
        Self {
            time,
            enabled: false,
            selected: None,
            enabled_at: 0,
            events: Vec::new(),
            violations: Vec::new(),
            adc_us: 40,
            model: Box::new(|pair, _| steady_raw(pair)),
            calibrate: linear_cal,
            button: Box::new(|_| false),
        }
    }

    fn now(&self) -> u64 {
        self.time.get()
    }

    fn advance(&self, us: u64) {
        self.time.set(self.time.get() + us);
    }

    pub fn selects(&self) -> Vec<Pair> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Select(p) => Some(*p),
                _ => None,
            })
            .collect()
    }
}

impl MuxBus for MockBoard {
    fn disable(&mut self) {
        self.enabled = false;
        self.events.push(Event::Disable);
    }

    fn enable(&mut self) {
        if self.selected.is_none() {
            self.violations.push("enable before any select".into());
        }
        self.enabled = true;
        self.enabled_at = self.now();
        self.events.push(Event::Enable);
    }

    fn select(&mut self, pair: Pair) {
        if self.enabled {
            self.violations
                .push(format!("select {pair:?} while MUX_EN is LOW (enabled)"));
        }
        if pair.source() == pair.sink() {
            self.violations.push(format!("select a == b: {pair:?}"));
        }
        self.selected = Some(pair);
        self.events.push(Event::Select(pair));
    }
}

impl Adc for MockBoard {
    fn read_raw(&mut self) -> u16 {
        self.events.push(Event::Read);
        let Some(pair) = self.selected.filter(|_| self.enabled) else {
            self.violations.push("ADC read while muxes are off".into());
            return 4095;
        };
        let since = self.now() - self.enabled_at;
        let raw = (self.model)(pair, since).min(4095);
        self.advance(self.adc_us);
        raw
    }

    fn raw_to_mv(&self, raw: u16) -> u16 {
        (self.calibrate)(raw)
    }
}

impl Clock for MockBoard {
    fn now_us(&mut self) -> u64 {
        self.now()
    }

    fn delay_us(&mut self, us: u32) {
        self.advance(u64::from(us));
    }
}

impl TriggerButton for MockBoard {
    fn is_pressed(&mut self) -> bool {
        let now = self.now();
        (self.button)(now)
    }
}

/// Serial port whose input bytes become readable at scheduled times.
pub struct MockSerial {
    pub time: Time,
    pub incoming: VecDeque<(u64, RxEvent)>,
    pub out: Vec<u8>,
    /// `(time, byte offset in out)` at every flush.
    pub flushes: Vec<(u64, usize)>,
    /// Transmit time per byte (87 µs at 115200 8N1); 0 = instant.
    pub tx_us_per_byte: u64,
}

impl MockSerial {
    pub fn new(time: Time) -> Self {
        Self {
            time,
            incoming: VecDeque::new(),
            out: Vec::new(),
            flushes: Vec::new(),
            tx_us_per_byte: 0,
        }
    }

    /// Schedules `bytes` to arrive at `at_us`.
    pub fn send_at(&mut self, at_us: u64, bytes: &[u8]) {
        for &b in bytes {
            self.incoming.push_back((at_us, RxEvent::Byte(b)));
        }
    }

    pub fn error_at(&mut self, at_us: u64) {
        self.incoming.push_back((at_us, RxEvent::Error));
    }

    /// Output split into lines (without the `\n`); a trailing partial line is kept.
    pub fn lines(&self) -> Vec<String> {
        let text = String::from_utf8(self.out.clone()).expect("output is UTF-8");
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }
}

impl SerialPort for MockSerial {
    fn poll_rx(&mut self) -> RxEvent {
        match self.incoming.front() {
            Some(&(at, event)) if at <= self.time.get() => {
                self.incoming.pop_front();
                event
            }
            _ => RxEvent::Idle,
        }
    }

    fn write_all(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
        let tx_us = self.tx_us_per_byte * u64::try_from(bytes.len()).unwrap();
        self.time.set(self.time.get() + tx_us);
    }

    fn flush(&mut self) {
        self.flushes.push((self.time.get(), self.out.len()));
    }
}

pub type MockFixture = Fixture<MockBoard, MockSerial>;

pub fn fixture_with(board: MockBoard, serial: MockSerial) -> MockFixture {
    Fixture::new(
        board,
        serial,
        BoardId::new("ICT-TEST").unwrap(),
        FixtureConfig::DEFAULT,
    )
}

pub fn fixture() -> (MockFixture, Time) {
    let time: Time = Rc::new(Cell::new(1_000));
    let fx = fixture_with(MockBoard::new(time.clone()), MockSerial::new(time.clone()));
    (fx, time)
}

/// Polls until virtual time reaches `until_us`, stepping 100 µs while idle. Checks after every
/// poll that both muxes are off and no mux contract violation happened.
pub fn run_until(fx: &mut MockFixture, time: &Time, until_us: u64) -> Vec<Activity> {
    let mut activities = Vec::new();
    while time.get() < until_us {
        let activity = fx.poll();
        assert!(!fx.board().enabled, "muxes left enabled after {activity:?}");
        assert!(
            fx.board().violations.is_empty(),
            "mux contract violated: {:?}",
            fx.board().violations
        );
        if activity == Activity::Idle {
            time.set(time.get() + 100);
        } else {
            activities.push(activity);
        }
    }
    activities
}

/// A press from `from_us` to `to_us` (exclusive) with 2 ms of contact bounce at each edge.
pub fn bouncy_press(from_us: u64, to_us: u64) -> impl FnMut(u64) -> bool {
    move |t| {
        let bouncing = |edge: u64| t >= edge && t < edge + 2_000 && ((t - edge) / 300) % 2 == 1;
        if t < from_us {
            false
        } else if t < to_us {
            !bouncing(from_us)
        } else {
            bouncing(to_us)
        }
    }
}

/// Is `line` a scan line (light structural check; the exact format is tested elsewhere)?
pub fn is_scan_line(line: &str) -> bool {
    line.starts_with(r#"{"board_id":"ICT-TEST","scan_ms":"#)
        && line.ends_with("}]}")
        && line.matches(r#"{"a":"#).count() == 240
}
