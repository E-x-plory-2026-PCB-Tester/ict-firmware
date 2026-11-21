---
name: verify-serial
description: End-to-end check of the ICT-SCAN PRO USB-serial contract without hardware. Spins up a socat virtual PTY pair, runs ict-sim on one end, sends PING and SCAN from the other, and validates the single-line JSON reply (exact keys, 240 directed pairs, a != b, 0..=3300 mV, latency well under 4.5 s). Use after changing ict-core protocol/scan/JSON code or ict-sim, or before pointing the desktop app at the simulator.
---

# verify-serial

Proves `ict-sim` (and therefore `ict-core`) honours the serial contract in `AGENTS.md`
exactly as the desktop app will see it: through a real PTY, byte for byte.

## Run it

```bash
cargo build -p ict-sim
.claude/skills/verify-serial/verify.sh            # PASS => exit 0
```

- `BUDGET_MS=1000 .claude/skills/verify-serial/verify.sh` tightens the SCAN round-trip budget
  (default 2000 ms; the app's hard timeout is 4500 ms).
- `DRAIN_MS=<ms>` discards input until the line is quiet that long before sending `PING`.
- `verify.sh -- <cmd> [args…]` tests any program that speaks the protocol on stdin/stdout
  (e.g. `-- target/debug/ict-sim --scenario cal-short`). `just verify-sim <scenario>` builds
  `ict-sim` and runs exactly that. Scenarios: `good`, `short`, `bad-resistor`,
  `reversed-diode`, `open`, `cal-short` (`target/debug/ict-sim --help`).

## What the script does

1. `socat PTY,rawer,echo=0,link=$tmp/sim PTY,rawer,echo=0,link=$tmp/app` creates a virtual
   null-modem cable. `rawer` matters: no echo and no `\n` -> `\r\n` translation.
2. Starts the simulator with stdio bound to one end: `ict-sim <$tmp/sim >$tmp/sim`.
   `ict-sim` must speak the protocol on stdin/stdout and keep logs on **stderr** only.
3. Opens `$tmp/app` as the desktop app would and checks:
   - `PING\n` -> exactly `PONG\n` (bare LF, no CR).
   - `SCAN\n` -> one line holding exactly one JSON object with keys exactly, in this order,
     `board_id` (string), `scan_ms` (non-negative int), `readings` (array).
   - `readings`: exactly 240 objects with keys exactly `a`, `b`, `mv` in that order; `a`, `b` integers
     `0..=15`, `a != b`, all 240 ordered pairs distinct (both `a->b` and `b->a`); `mv` an
     integer in `0..=3300`.
   - SCAN round-trip under the budget, and nothing else arrives within 300 ms after the reply
     (catches debug noise on the UART).
4. Kills socat and the simulator and deletes the temp dir, even on failure.

On failure it prints the first violations (up to 20) to stderr and exits non-zero. Fix the
cause in `ict-core`/`ict-sim`, never by loosening the checks: they mirror the app's parser.

## Manual session with the real desktop app

```bash
just sim reversed-diode   # socat PTY pair + ict-sim --port; prints the app-side /dev/pts/N
just app                  # in a 2nd terminal: ICT-SCAN PRO with that port in its menu
```

The app's port menu (pyserial `comports()`) never lists PTYs, hence `just app` (wraps
`comports`, app unchanged) or a root symlink `/dev/ttyUSB-ictsim -> /dev/pts/N`. Enter in the
`just sim` terminal (or `kill -USR1 <pid>`) presses the simulated trigger button. Ctrl+C stops
socat and the simulator.

## Real hardware

Same checks against the board, with socat bridging stdio to UART0 instead of a simulator:

```bash
DRAIN_MS=1500 .claude/skills/verify-serial/verify.sh -- socat - /dev/ttyUSB0,rawer,b115200
```

`DRAIN_MS` discards the ROM/bootloader boot log (CRLF lines) that appears if opening the
port resets the board. Close `just flash`'s monitor first; only one process may hold the port.
