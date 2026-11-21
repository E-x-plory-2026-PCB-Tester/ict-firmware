//! The `SCAN` reply: one line of compact JSON, keys in contract order, streamed through a
//! small buffer (no 6 KB line buffer on the device).
//!
//! `{"board_id":"...","scan_ms":380,"readings":[{"a":0,"b":1,"mv":410},...]}\n`

use crate::hw::SerialPort;
use crate::scan::Readings;

/// Longest accepted board id.
pub const BOARD_ID_MAX_LEN: usize = 32;

/// `board_id` value: 1..=32 printable ASCII characters (so it can never contain a newline).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardId {
    buf: [u8; BOARD_ID_MAX_LEN],
    len: usize,
}

impl BoardId {
    /// `None` unless `id` is 1..=32 printable ASCII characters (`' '..='~'`).
    pub fn new(id: &str) -> Option<Self> {
        let bytes = id.as_bytes();
        if bytes.is_empty() || !bytes.iter().all(|b| (b' '..=b'~').contains(b)) {
            return None;
        }
        let mut buf = [0; BOARD_ID_MAX_LEN];
        buf.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(Self {
            buf,
            len: bytes.len(),
        })
    }

    /// `prefix` followed by the MAC as 12 uppercase hex digits, e.g. `ICT-24A1B2C3D4E5`.
    pub fn from_mac(prefix: &str, mac: &[u8; 6]) -> Option<Self> {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut text = [0u8; BOARD_ID_MAX_LEN];
        let prefix = prefix.as_bytes();
        let total = prefix.len().checked_add(12)?;
        text.get_mut(..prefix.len())?.copy_from_slice(prefix);
        let digits = text.get_mut(prefix.len()..total)?;
        for (pair, byte) in digits.chunks_exact_mut(2).zip(mac) {
            if let [hi, lo] = pair {
                *hi = HEX.get(usize::from(byte >> 4)).copied().unwrap_or(b'0');
                *lo = HEX.get(usize::from(byte & 0x0F)).copied().unwrap_or(b'0');
            }
        }
        Self::new(core::str::from_utf8(text.get(..total)?).ok()?)
    }

    /// The id text.
    pub fn as_str(&self) -> &str {
        self.buf
            .get(..self.len)
            .and_then(|b| core::str::from_utf8(b).ok())
            .unwrap_or("")
    }
}

/// Writes the complete scan line, including the trailing `\n`, and flushes it.
pub fn write_scan_line<S: SerialPort>(
    port: &mut S,
    board_id: &BoardId,
    scan_ms: u32,
    readings: &Readings,
) {
    let mut out = Buffered::new(port);
    out.bytes(br#"{"board_id":""#);
    for &b in board_id.as_str().as_bytes() {
        if b == b'"' || b == b'\\' {
            out.byte(b'\\');
        }
        out.byte(b);
    }
    out.bytes(br#"","scan_ms":"#);
    out.uint(scan_ms);
    out.bytes(br#","readings":["#);
    for (i, (pair, mv)) in readings.iter().enumerate() {
        if i > 0 {
            out.byte(b',');
        }
        out.bytes(br#"{"a":"#);
        out.uint(u32::from(pair.source().index()));
        out.bytes(br#","b":"#);
        out.uint(u32::from(pair.sink().index()));
        out.bytes(br#","mv":"#);
        out.uint(u32::from(mv));
        out.byte(b'}');
    }
    out.bytes(b"]}\n");
    out.finish();
}

/// Batches small writes into 64-byte chunks.
struct Buffered<'a, S: SerialPort> {
    port: &'a mut S,
    buf: [u8; 64],
    len: usize,
}

impl<'a, S: SerialPort> Buffered<'a, S> {
    fn new(port: &'a mut S) -> Self {
        Self {
            port,
            buf: [0; 64],
            len: 0,
        }
    }

    fn byte(&mut self, b: u8) {
        if self.len == self.buf.len() {
            self.drain();
        }
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = b;
            self.len = self.len.saturating_add(1);
        }
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn uint(&mut self, mut value: u32) {
        let mut digits = [0u8; 10];
        let mut start = digits.len();
        loop {
            start = start.saturating_sub(1);
            if let Some(d) = digits.get_mut(start) {
                // `value % 10 < 10`, so the cast cannot truncate.
                *d = b'0' + (value % 10) as u8;
            }
            value /= 10;
            if value == 0 || start == 0 {
                break;
            }
        }
        for &d in digits.get(start..).unwrap_or_default() {
            self.byte(d);
        }
    }

    fn drain(&mut self) {
        self.port
            .write_all(self.buf.get(..self.len).unwrap_or_default());
        self.len = 0;
    }

    fn finish(mut self) {
        self.drain();
        self.port.flush();
    }
}
