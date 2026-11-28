# ict-firmware — agent contract

Firmware for an in-circuit-test fixture (ESP32 + two CD74HC4067 muxes) that talks to the
**ICT-SCAN PRO** desktop app (Python) over USB serial. Only non-obvious rules live here.

## Repo layout and toolchains

| Path | Toolchain | Role |
|---|---|---|
| `crates/ict-core` | `stable` | `#![no_std]` lib. All protocol, scan sequencing and JSON formatting, behind hardware traits. `std` feature = host-only extras; never required by core logic. No `esp-hal` imports. |
| `crates/ict-sim` | `stable` | Host bin. Runs `ict-core` against simulated PCB faults. Speaks the protocol on **stdin/stdout**; logs go to stderr only (stdout is the wire). |
| `firmware/` | `esp` (`firmware/rust-toolchain.toml`) | esp-hal 1.2 bare-metal bin for `xtensa-esp32-none-elf`, `build-std = ["core"]`. Thin: pin wiring + hardware-trait impls for `ict-core`. |

- `firmware/` is **excluded** from the root workspace (own `Cargo.lock`, own `target/`) so host
  `cargo test` / rust-analyzer never see Xtensa. Never add it to `members`.
- `firmware/` depends on `ict-core` with `default-features = false`; anything std-only in
  `ict-core` must sit behind `#[cfg(feature = "std")]` or the firmware build breaks.
- `~/export-esp.sh` is sourced only inside `justfile` recipes (`{{ esp }}` helper = throwaway
  `bash -c` subshell). Never source it from shell configs. Plain `cargo` in `firmware/` without
  it fails in `build.rs` with a hint; use `just check-fw` / `just build-fw` instead.
- rust-analyzer diagnostics like ``can't find crate for `core` `` inside `firmware/` or the
  cargo registry are expected (build-std). `just check-fw` is the source of truth.
- Protocol constants live in `ict_core::protocol`; use them, never re-type literals. The host
  smoke test pins them to this contract.

## Verification

- `just check` = `fmt-check` + `lint-host` + `test` + `check-fw` (real Xtensa cross-check).
  It must pass with zero warnings before any commit. Warm run ≈ 0.5 s.
- `.claude/settings.json` hooks: PostToolUse runs `rustfmt` on edited `.rs` files; Stop runs the
  same four gates and blocks finishing on failure (one retry; `stop_hook_active` guard).
- Lints (root `[workspace.lints]`, mirrored in `firmware/Cargo.toml` `[lints]`; keep both in
  sync): `unsafe_code` deny; `clippy::all` deny; `pedantic` warn (= error under `-D warnings`);
  `unwrap_used` / `expect_used` / `panic` deny outside tests. Silence narrowly with
  `#[allow(lint, reason = "...")]`. `lint-host` also lints `ict-core` with
  `--no-default-features`: nothing else catches warnings in its no-std (firmware) build.
- Unrecoverable firmware init errors (e.g. a rejected constant config): `panic!` under a narrow
  `#[allow(clippy::panic, reason)]` so esp-backtrace reports once and halts. Never
  `software_reset()`: the same error recurs every boot and floods UART0 with boot logs.
- `just fmt` uses one stable `rustfmt` for both trees (root `rustfmt.toml` applies to both).
- Serial contract end-to-end without hardware: `verify-serial` skill.

## USB serial protocol (contract with ICT-SCAN PRO; do not change unilaterally)

- UART0 via the on-board USB bridge, **115200 baud**, 8N1. The app times out after **4.5 s**.
- ASCII lines terminated by a bare `\n` (no `\r`), both directions.
- Only protocol lines ever reach UART0, idle or busy: command replies and button-scan lines.
  No logs, `esp_println!`, banners or heartbeats, ever. (esp-backtrace panic output is the only
  exception: fatal.) The app matches replies line by line, so any stray line breaks it.
- `PING\n` → `PONG\n`
- `SCAN\n` → exactly one line of compact JSON, keys in exactly this order (verify-serial checks it):
  `{"board_id":"...","scan_ms":380,"readings":[{"a":0,"b":1,"mv":410},...]}`
  - Top-level keys exactly `board_id` (string), `scan_ms` (integer ms), `readings`.
  - `readings`: all **240 directed pairs** over 16 channels: every `(a, b)` with `a != b`,
    both `a->b` and `b->a`. Each entry has keys exactly `a`, `b` (0..=15), `mv`.
  - `mv`: integer millivolts in `0..=3300` from eFuse-calibrated ADC1; **raw code ≥ 4085
    (saturation) → report `3300`**.
  - No embedded newlines.
- Optional fixture trigger button: a press runs the same scan and emits the same JSON line,
  unsolicited. A scan line is identical whatever started it, so these arbitration rules hold:
  - Debounced: one scan per press, re-armed only after release.
  - Ignored while host bytes are pending or a command is being answered.
  - `SCAN` arriving during a button scan is answered by that scan's line (no second line);
    `PING` arriving during one is answered right after it.
  - App side: any JSON line is a scan result, even while waiting for `PONG`.
- After any reset the ESP32 ROM and 2nd-stage bootloader print a boot log (CRLF lines) on UART0
  before our code runs, and bytes sent meanwhile are lost. Opening the port may reset the board.
  So after opening, the app must drain input until quiet (~1.5 s) or retry `PING` until `PONG`
  before its first real command. Don't "fix" the boot log with a strapping pin.

## ADC (esp-hal 1.2.x specifics)

- ADC1 only (ADC2 is unusable alongside radio and not wired). Sense pin GPIO34 = ADC1_CH6,
  attenuation `_11dB`, 12-bit. The ADC driver needs esp-hal's `unstable` feature.
- Calibration = `AdcCalLine::<ADC1>::new_cal(Attenuation::_11dB)`: eFuse two-point if burned,
  else eFuse Vref, else 1100 mV default; LUT above raw 2880 at 11 dB. Returns mV.
- Enable the pin **uncalibrated** (`AdcConfig::enable_pin`, not `enable_pin_with_cal`) so the raw
  code stays visible: `raw >= 4085 → 3300`, else `cal.adc_val(raw)` clamped to `0..=3300`.
  `enable_pin_with_cal` returns mV only and makes the saturation rule impossible.

## Pinout: NodeMCU-ESP32 (ESP-WROOM-32D), 30- and 38-pin boards, no strapping pins

| Signal | GPIO | Notes |
|---|---|---|
| ADC sense (ADC1_CH6) | 34 | Input-only. Divider tap after `R_ref = 3.3 kΩ`. |
| MUX A `S0..S3` (CD74HC4067, source) | 32, 33, 25, 26 | |
| MUX B `S0..S3` (CD74HC4067, sink) | 23, 22, 21, 19 | |
| `MUX_EN` (shared, **active-LOW**) | 27 | **External ~10 kΩ pull-up to 3V3 required.** |
| Trigger button (optional) | 14 | Active-LOW, internal pull-up. |
| UART0 TX / RX | 1 / 3 | On-board USB bridge. |

- This is the wiring of the one physical fixture (30-pin HW-394), set by its builder. Exactly
  one pinout, no build-time variants: firmware built for another wiring drives that wiring's
  `MUX_EN` as an `S` line, i.e. muxes on permanently. A pin change updates `main.rs`, the
  `EspBoard` doc comments in `firmware/src/lib.rs`, this table and the README wiring table in
  one commit.
- GPIO27 is undriven from every reset (power-on, port-open, `software_reset`) until `main`
  runs, i.e. through ROM + bootloader. The pull-up is what keeps both muxes off then; `main`
  drives `MUX_EN` HIGH before touching anything else.
- Mux switching order, always: `MUX_EN` HIGH → set `S0..S3` on both muxes → `MUX_EN` LOW →
  settle → sample → `MUX_EN` HIGH. Muxes are off after every scan and on every early return or
  error path. Changing `S0..S3` while enabled glitches current into other channels.
- A panic halts without reset (esp-backtrace) and leaves GPIOs as they were, so a panic
  mid-scan leaves a pair connected. Scan code must not panic (no indexing that can go out
  of bounds, no unchecked arithmetic).
- Never use GPIO6–11 (module flash) or strapping pins 0, 2, 5, 12, 15.
- GPIO32/33 are the optional 32 kHz crystal pins; NodeMCU boards fit no crystal, so they are
  plain GPIOs here. GPIO14 is JTAG `MTMS`: no JTAG debugging while the button is wired.

## Git

- Conventional Commits: `feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `build:`, `chore:`,
  `ci:`; optional scope (`feat(core): ...`, `fix(fw): ...`, `test(sim): ...`).
- `just check` green before every commit. Commit `firmware/Cargo.lock` and root `Cargo.lock`.
