//! Wire contract with the ICT-SCAN PRO desktop app (see `AGENTS.md`).

/// UART0 baud rate the desktop app opens the port with.
pub const BAUD_RATE: u32 = 115_200;

/// The desktop app abandons a command whose reply takes longer than this.
pub const HOST_TIMEOUT_MS: u32 = 4_500;

/// Liveness probe. Reply is [`RESP_PONG`]. Lines end with `\n`.
pub const CMD_PING: &str = "PING";

/// Full scan. Reply is one line of JSON.
pub const CMD_SCAN: &str = "SCAN";

/// Reply to [`CMD_PING`].
pub const RESP_PONG: &str = "PONG";

/// Fixture channels per `CD74HC4067` multiplexer.
pub const CHANNELS: usize = 16;

/// Directed pairs per scan: every ordered `(a, b)` with `a != b`.
pub const PAIR_COUNT: usize = CHANNELS * (CHANNELS - 1);

/// Largest reading reported, in millivolts.
pub const MV_MAX: u16 = 3_300;

/// Raw 12-bit ADC codes at or above this are reported as [`MV_MAX`].
pub const ADC_SATURATION_RAW: u16 = 4_085;
