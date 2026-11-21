//! The fixture state machine: host commands, trigger-button arbitration and scans.
//!
//! [`Fixture::poll`] is called in a tight loop. Arbitration (see `AGENTS.md`):
//! - Host commands are answered in arrival order; each answer is complete before the next.
//! - A debounced button press scans only when no host bytes are pending (no queued command,
//!   no fresh partial line); otherwise the press is ignored. Presses during a command or scan
//!   are ignored too, and the button must be released before it can fire again.
//! - Lines that start arriving during a button scan are tagged: a tagged `SCAN` is answered by
//!   that scan's line (nothing more is sent), a tagged `PING` is answered right after it.

use crate::button::Debouncer;
use crate::hw::{Board, RxEvent, SerialPort};
use crate::json::{BoardId, write_scan_line};
use crate::line::{Command, LineReader, Received};
use crate::protocol::RESP_PONG;
use crate::scan::{Readings, ScanConfig, ScanStats, scan};

/// Fixture behaviour knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixtureConfig {
    /// Scan timing.
    pub scan: ScanConfig,
    /// The button level must hold this long to count as pressed or released.
    pub debounce_us: u32,
    /// An unterminated line idle longer than this no longer blocks the button (line noise or a
    /// half-typed terminal command must not disable it forever). The line itself is kept.
    pub stale_line_us: u32,
}

impl FixtureConfig {
    /// Defaults for the ESP32 fixture.
    pub const DEFAULT: Self = Self {
        scan: ScanConfig::DEFAULT,
        debounce_us: 20_000,
        stale_line_us: 500_000,
    };
}

impl Default for FixtureConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What one [`Fixture::poll`] did (for logs and tests; nothing is sent for it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// Nothing to do.
    Idle,
    /// Answered `PING`.
    Pong,
    /// Answered `SCAN` with a fresh scan.
    HostScan(ScanStats),
    /// Ran a scan for a button press and sent its line unsolicited.
    ButtonScan(ScanStats),
    /// A `SCAN` that arrived during a button scan; that scan's line was its answer.
    ScanCoalesced,
    /// A debounced press was ignored because host bytes were pending.
    PressIgnored,
}

/// Received bytes handled per drain call; bounds the time spent away from other work.
const MAX_DRAIN_BYTES: usize = 256;
const QUEUE_CAPACITY: usize = 8;

/// The fixture: owns the board, the serial port and all protocol state.
pub struct Fixture<B, S> {
    board: B,
    serial: S,
    board_id: BoardId,
    config: FixtureConfig,
    lines: LineReader,
    queue: CommandQueue,
    button: Debouncer,
    readings: Readings,
}

impl<B: Board, S: SerialPort> Fixture<B, S> {
    /// Parks both muxes off and samples the button so a press held at boot never fires.
    pub fn new(mut board: B, serial: S, board_id: BoardId, config: FixtureConfig) -> Self {
        board.disable();
        let now = board.now_us();
        let pressed = board.is_pressed();
        Self {
            board,
            serial,
            board_id,
            config,
            lines: LineReader::new(),
            queue: CommandQueue::new(),
            button: Debouncer::new(pressed, now, config.debounce_us),
            readings: Readings::new(),
        }
    }

    /// Does at most one unit of work (one answer or one button scan) and returns what it did.
    pub fn poll(&mut self) -> Activity {
        let now = self.board.now_us();
        self.drain_rx(now, false);

        if let Some(received) = self.queue.pop() {
            let activity = self.answer(received);
            self.suppress_button();
            return activity;
        }

        let pressed = self.board.is_pressed();
        if !self.button.update(pressed, now) {
            return Activity::Idle;
        }
        // Bytes may have arrived while debouncing: check once more right before scanning.
        let now = self.board.now_us();
        self.drain_rx(now, false);
        if self.host_pending(now) {
            return Activity::PressIgnored;
        }
        let stats = self.run_scan(true);
        self.suppress_button();
        Activity::ButtonScan(stats)
    }

    /// Readings of the most recent scan.
    pub fn readings(&self) -> &Readings {
        &self.readings
    }

    /// The board (e.g. for simulator controls).
    pub fn board(&self) -> &B {
        &self.board
    }

    /// The board, mutably.
    pub fn board_mut(&mut self) -> &mut B {
        &mut self.board
    }

    /// The serial port.
    pub fn serial(&self) -> &S {
        &self.serial
    }

    /// The serial port, mutably (e.g. to wait for input on the host).
    pub fn serial_mut(&mut self) -> &mut S {
        &mut self.serial
    }

    /// Gives back the board and serial port.
    pub fn into_parts(self) -> (B, S) {
        (self.board, self.serial)
    }

    fn answer(&mut self, received: Received) -> Activity {
        match (received.command, received.tagged) {
            (Command::Ping, _) => {
                self.serial.write_all(RESP_PONG.as_bytes());
                self.serial.write_all(b"\n");
                self.serial.flush();
                Activity::Pong
            }
            (Command::Scan, true) => Activity::ScanCoalesced,
            (Command::Scan, false) => Activity::HostScan(self.run_scan(false)),
        }
    }

    /// Scans, sends the line, then collects whatever arrived meanwhile (tagged when
    /// `button` is set).
    fn run_scan(&mut self, button: bool) -> ScanStats {
        let Self {
            board,
            serial,
            board_id,
            config,
            lines,
            queue,
            readings,
            ..
        } = self;
        let stats = scan(board, &config.scan, readings, |now| {
            drain_into(serial, lines, queue, now, button);
        });
        write_scan_line(serial, board_id, stats.scan_ms, readings);
        let now = board.now_us();
        drain_into(serial, lines, queue, now, button);
        stats
    }

    fn drain_rx(&mut self, now: u64, tagging: bool) {
        drain_into(
            &mut self.serial,
            &mut self.lines,
            &mut self.queue,
            now,
            tagging,
        );
    }

    fn host_pending(&self, now: u64) -> bool {
        !self.queue.is_empty()
            || (self.lines.is_partial()
                && self.lines.idle_us(now) < u64::from(self.config.stale_line_us))
    }

    fn suppress_button(&mut self) {
        let now = self.board.now_us();
        let pressed = self.board.is_pressed();
        self.button.suppress_if_pressed(pressed, now);
    }
}

fn drain_into<S: SerialPort>(
    serial: &mut S,
    lines: &mut LineReader,
    queue: &mut CommandQueue,
    now: u64,
    tagging: bool,
) {
    for _ in 0..MAX_DRAIN_BYTES {
        match serial.poll_rx() {
            RxEvent::Idle => break,
            RxEvent::Byte(byte) => {
                if let Some(received) = lines.push(byte, now, tagging) {
                    queue.push(received);
                }
            }
            RxEvent::Error => lines.poison(now, tagging),
        }
    }
}

/// Fixed-capacity FIFO of commands awaiting an answer. A host that floods commands faster
/// than they can be answered loses the excess.
struct CommandQueue {
    items: [Option<Received>; QUEUE_CAPACITY],
    head: usize,
    len: usize,
}

impl CommandQueue {
    const fn new() -> Self {
        Self {
            items: [None; QUEUE_CAPACITY],
            head: 0,
            len: 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, received: Received) {
        if self.len < QUEUE_CAPACITY
            && let Some(slot) = self.items.get_mut((self.head + self.len) % QUEUE_CAPACITY)
        {
            *slot = Some(received);
            self.len += 1;
        }
    }

    fn pop(&mut self) -> Option<Received> {
        if self.len == 0 {
            return None;
        }
        let item = self.items.get_mut(self.head).and_then(Option::take);
        self.head = (self.head + 1) % QUEUE_CAPACITY;
        self.len -= 1;
        item
    }
}
