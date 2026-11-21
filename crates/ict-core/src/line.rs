//! Host command line assembly: tolerant of `\r\n`, bare `\r`, empty lines, overlong lines,
//! UART errors and garbage, none of which can corrupt the next command.

use crate::protocol::{CMD_PING, CMD_SCAN};

/// Longest line kept; longer lines are discarded whole (no command is that long).
pub const LINE_CAPACITY: usize = 32;

/// A recognised host command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// `PING` → `PONG`.
    Ping,
    /// `SCAN` → one JSON line.
    Scan,
}

impl Command {
    /// Parses one line (terminator already removed). Leading and trailing bytes that are not
    /// printable ASCII (whitespace, `NUL`, glitch bytes such as `0xFF`) are ignored and matching
    /// is ASCII case-insensitive; anything else is `None`.
    pub fn parse(line: &[u8]) -> Option<Self> {
        let start = line
            .iter()
            .position(u8::is_ascii_graphic)
            .unwrap_or(line.len());
        let end = line
            .iter()
            .rposition(u8::is_ascii_graphic)
            .map_or(start, |i| i.saturating_add(1));
        let line = line.get(start..end).unwrap_or_default();
        if line.eq_ignore_ascii_case(CMD_PING.as_bytes()) {
            Some(Self::Ping)
        } else if line.eq_ignore_ascii_case(CMD_SCAN.as_bytes()) {
            Some(Self::Scan)
        } else {
            None
        }
    }
}

/// A completed line holding a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Received {
    /// The command.
    pub command: Command,
    /// The line's first byte arrived while the reader was tagging (during a button scan). The
    /// fixture clears it again for lines that complete too late to belong to that scan.
    pub tagged: bool,
}

/// Assembles bytes into lines terminated by `\n` or `\r` (so `\r\n` is a line plus an
/// ignored empty line).
#[derive(Clone, Debug)]
pub struct LineReader {
    buf: [u8; LINE_CAPACITY],
    len: usize,
    /// Drop everything up to the next terminator (overflow or RX error).
    discarding: bool,
    tagged: bool,
    last_byte_us: u64,
}

impl LineReader {
    /// An empty reader.
    pub const fn new() -> Self {
        Self {
            buf: [0; LINE_CAPACITY],
            len: 0,
            discarding: false,
            tagged: false,
            last_byte_us: 0,
        }
    }

    /// Feeds one byte received at `now_us`. `tagging` marks lines that start now (see
    /// [`Received::tagged`]). Returns a command when this byte completes one.
    pub fn push(&mut self, byte: u8, now_us: u64, tagging: bool) -> Option<Received> {
        self.last_byte_us = now_us;
        if byte == b'\n' || byte == b'\r' {
            let line = self.buf.get(..self.len).unwrap_or_default();
            let command = if self.discarding {
                None
            } else {
                Command::parse(line)
            };
            let tagged = self.tagged;
            self.reset();
            return command.map(|command| Received { command, tagged });
        }
        if !self.is_partial() {
            self.tagged = tagging;
        }
        if self.discarding {
            return None;
        }
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = byte;
            self.len = self.len.saturating_add(1);
        } else {
            self.discarding = true;
        }
        None
    }

    /// The UART reported lost or corrupted bytes: drop the line in progress.
    pub fn poison(&mut self, now_us: u64, tagging: bool) {
        if !self.is_partial() {
            self.tagged = tagging;
        }
        self.last_byte_us = now_us;
        self.len = 0;
        self.discarding = true;
    }

    /// Bytes of an unterminated line are pending.
    pub fn is_partial(&self) -> bool {
        self.len > 0 || self.discarding
    }

    /// Microseconds since the last byte (or error) arrived.
    pub fn idle_us(&self, now_us: u64) -> u64 {
        now_us.saturating_sub(self.last_byte_us)
    }

    /// Drops an unterminated line (or the discard state after an RX error) on which nothing
    /// has arrived for `max_idle_us`, so stray bytes never prefix the next command. Returns
    /// whether something was dropped.
    pub fn expire(&mut self, now_us: u64, max_idle_us: u64) -> bool {
        let stale = self.is_partial() && self.idle_us(now_us) >= max_idle_us;
        if stale {
            self.reset();
        }
        stale
    }

    fn reset(&mut self) {
        self.len = 0;
        self.discarding = false;
        self.tagged = false;
    }
}

impl Default for LineReader {
    fn default() -> Self {
        Self::new()
    }
}
