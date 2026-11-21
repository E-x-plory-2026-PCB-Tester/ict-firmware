//! The wire: stdin/stdout or a serial/PTY device, read by a background thread so the
//! fixture can poll it without blocking.

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use ict_core::protocol::BAUD_RATE;
use ict_core::{RxEvent, SerialPort};

enum Chunk {
    Data(Vec<u8>),
    Closed,
}

pub struct SimSerial {
    rx: Receiver<Chunk>,
    pending: VecDeque<u8>,
    input_closed: bool,
    out: Box<dyn Write + Send>,
    output_broken: bool,
    /// Emulate UART transmit time at the protocol baud rate (8N1 = 10 bits per byte).
    paced: bool,
}

impl SimSerial {
    /// Protocol on stdin/stdout.
    pub fn stdio(paced: bool) -> Self {
        Self::spawn(io::stdin(), Box::new(io::stdout()), paced)
    }

    /// Protocol on a serial/PTY device (e.g. one end of a `socat ... rawer` pair).
    pub fn device(path: &Path, paced: bool) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let reader = file.try_clone()?;
        Ok(Self::spawn(reader, Box::new(file), paced))
    }

    fn spawn(
        mut input: impl Read + Send + 'static,
        out: Box<dyn Write + Send>,
        paced: bool,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(Chunk::Data(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // A PTY whose other side went away reads EIO.
                    Err(_) => break,
                }
            }
            tx.send(Chunk::Closed).ok();
        });
        Self {
            rx,
            pending: VecDeque::new(),
            input_closed: false,
            out,
            output_broken: false,
            paced,
        }
    }

    /// Blocks until input arrives or `timeout` passes.
    pub fn wait(&mut self, timeout: Duration) {
        if !self.pending.is_empty() || self.input_closed {
            if self.input_closed {
                std::thread::sleep(timeout);
            }
            return;
        }
        match self.rx.recv_timeout(timeout) {
            Ok(chunk) => self.accept(chunk),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.input_closed = true,
        }
    }

    /// Input ended (and is fully consumed) or output can no longer be written.
    pub fn is_finished(&self) -> bool {
        (self.input_closed && self.pending.is_empty()) || self.output_broken
    }

    fn accept(&mut self, chunk: Chunk) {
        match chunk {
            Chunk::Data(bytes) => self.pending.extend(bytes),
            Chunk::Closed => self.input_closed = true,
        }
    }
}

impl SerialPort for SimSerial {
    fn poll_rx(&mut self) -> RxEvent {
        while self.pending.is_empty() && !self.input_closed {
            match self.rx.try_recv() {
                Ok(chunk) => self.accept(chunk),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.input_closed = true,
            }
        }
        self.pending
            .pop_front()
            .map_or(RxEvent::Idle, RxEvent::Byte)
    }

    fn write_all(&mut self, bytes: &[u8]) {
        if self.output_broken {
            return;
        }
        if self.out.write_all(bytes).is_err() {
            self.output_broken = true;
            return;
        }
        if self.paced {
            // Hand the chunk over now, then take as long as a 115200 baud UART would.
            self.out.flush().ok();
            let bits = u64::try_from(bytes.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(10);
            let micros = bits.saturating_mul(1_000_000) / u64::from(BAUD_RATE);
            std::thread::sleep(Duration::from_micros(micros));
        }
    }

    fn flush(&mut self) {
        if !self.output_broken && self.out.flush().is_err() {
            self.output_broken = true;
        }
    }
}
