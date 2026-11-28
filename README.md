# ict-firmware

Firmware for a low-cost in-circuit-test (ICT) fixture: an **ESP32** (NodeMCU, ESP-WROOM-32D)
and two **CD74HC4067** 16-channel multiplexers measure all 240 directed pin pairs of an
unpowered board and report them over USB serial to the **ICT-SCAN PRO** desktop app
(`testuj_plytke.py`), which compares them with a golden sample.

| Path | What |
|---|---|
| `crates/ict-core` | `no_std` engine: scan sequencing, settling, protocol, button arbitration, JSON |
| `crates/ict-sim` | Host simulator: the same engine on a modelled board with selectable faults |
| `firmware/` | esp-hal 1.2 bare-metal binary for the ESP32 |

The serial protocol and pinout contracts are in [`AGENTS.md`](AGENTS.md).

## Quick start

Prerequisites: Rust (stable), the `esp` toolchain via [`espup`](https://github.com/esp-rs/espup)
(`~/export-esp.sh`), `just`, `espflash`, `socat`, `jq`; `cargo-nextest` optional.

```bash
just check        # fmt + clippy (host and no_std) + tests + Xtensa cross-check; must be green
```

### Live simulator with ICT-SCAN PRO (no hardware)

```bash
just sim                  # terminal 1: virtual serial port + simulated fixture (Ctrl+C stops)
just sim reversed-diode   #   ...or any scenario below
just app                  # terminal 2: ICT-SCAN PRO with the simulator port in its port menu
```

`just sim` prints the port (`/dev/pts/N`). ICT-SCAN PRO's port menu only lists real serial
devices (`/dev/ttyUSB*`, `/dev/ttyACM*`, `/dev/ttyS*`), so either use `just app` (adds the port
to the menu; the app itself is unchanged; expects it in `../pcb-ict-diagnostics`, override with
`ICT_APP_DIR=...`) or create a symlink as root: `sudo ln -sfn /dev/pts/N /dev/ttyUSB-ictsim`.

| `--scenario` | Board under test |
|---|---|
| `good` | Healthy board: the golden sample |
| `short` | Solder bridge across the power rail `VCC-GND` (pins 0-15) |
| `bad-resistor` | R1 (pins 0-1) is 1.5 kΩ instead of 1 kΩ |
| `reversed-diode` | D1 (pins 6-8) fitted backwards |
| `open` | R2 (pins 2-3) open: cold solder joint |
| `cal-short` | Board removed, one jumper wire across `--jumper A-B` (default `3-12`): for **⚙ Kalibruj** |

Typical session: `just sim good`, then in the app save the golden sample (**★ Zapisz wzorzec**).
Restart with a fault scenario, then **▶ Testuj płytkę**. `target/debug/ict-sim --list` prints
the simulated board as a `lista_elementow.json` for the app (pin 0 = VCC, 15 = GND). Press **Enter** in the
`just sim` terminal (or `kill -USR1 <pid>`) to press the fixture's trigger button. Other options:
`target/debug/ict-sim --help`.

`just verify-sim <scenario>` runs the automated serial-contract check (PING/PONG, 240 pairs,
exact JSON key order, timing) through a virtual port.

### Flash the real fixture

```bash
just flash                          # build, flash and open the monitor (auto-detects the port)
just flash --port /dev/ttyUSB0      # explicit port
```

You must be in the `dialout` group. After the ESP32 boot log, the monitor stays silent: the
firmware only ever sends protocol replies. Close the monitor (Ctrl+C) before opening the port
in ICT-SCAN PRO; only one program can hold it. Check the board without the app:

```bash
DRAIN_MS=1500 .claude/skills/verify-serial/verify.sh -- socat - /dev/ttyUSB0,rawer,b115200
```

One scan takes ~0.2 s on the ESP32 model (~0.3 s in the debug simulator, whose circuit solver
adds host time) and its ~6.0 KB reply ~0.52 s at 115200 baud: about 0.8 s end to end (measured
on the simulator) against the app's 4.5 s timeout. The worst case, when many pairs keep
drifting and use up the scan's settling budget (`240 × (settle + 2 windows)` plus 0.4 s), is
bounded at about 1.25 s.

## Wiring (NodeMCU ESP32 / ESP-WROOM-32D)

Works with the 30- and 38-pin NodeMCU boards; the fixture is built on a 30-pin HW-394. No
strapping or flash pins are used.

```
 3V3 ──[R_ref 3.3 kΩ]──┬──────────────── GPIO34 (ADC1_CH6)  [optional Schottky clamp]
                       │
                  mux A SIG ── A.C0..C15 ──┐
                                           ├── test needles 0..15 ── board under test (unpowered)
 GND ──────────── mux B SIG ── B.C0..C15 ──┘
```

| From | To | Notes |
|---|---|---|
| ESP32 `3V3` | VCC (pin 24) of both CD74HC4067 | Muxes run at 3.3 V |
| ESP32 `GND` | GND (pin 12) of both muxes | Common ground |
| ESP32 `GPIO27` | `E` (pin 15) of **both** muxes | Shared `MUX_EN`, active-LOW |
| `GPIO27` | **10 kΩ to `3V3` (mandatory)** | Keeps both muxes off during reset and boot, before the firmware drives the pin. Scans work without it, so a missing one goes unnoticed |
| ESP32 `GPIO32`, `33`, `25`, `26` | Mux A `S0`, `S1`, `S2`, `S3` | Mux A = source |
| ESP32 `GPIO23`, `22`, `21`, `19` | Mux B `S0`, `S1`, `S2`, `S3` | Mux B = sink |
| `3V3` → `R_ref` 3.3 kΩ → node **TAP** | Mux A `SIG` (pin 1) | ≤ 1 mA into the board under test |
| node **TAP** | ESP32 `GPIO34` | ADC sense (input-only pin) |
| Mux B `SIG` (pin 1) | `GND` | |
| Mux A `C`*n* and Mux B `C`*n* | Test needle *n* (*n* = 0..15) | Both muxes' channel *n* go to the same needle |
| `GPIO34` | Optional Schottky clamp (e.g. BAT54S: to `GND` and to `3V3`), ~1 kΩ in series to `GPIO34` | Fit it for boards with rail capacitors (see notes) |
| `GPIO14` | Optional push button to `GND` | Trigger button; internal pull-up, no resistor needed |

Notes for the builder:

- The board under test must be **unpowered**. The fixture injects at most 1 mA.
- The firmware reports `mv = 3300 × (R + R_cal) / (3300 Ω + R + R_cal)`. An open pair reads
  3300, a short about 134 mV, a silicon diode about 0.7 V forward and 3300 reverse. `R_cal`
  (≈ 140 Ω of mux on-resistance and wiring) is measured by the app's **⚙ Kalibruj**: remove
  the board and join any two needles with a wire.
- Each pair settles adaptively (until consecutive sample windows agree, within 20 ms per pair
  and 0.4 s per scan), which covers rail decoupling up to about 1 µF. From a few µF to a few
  tens of µF the pairs across the rail hit the time limit and report a partial charge (in the
  simulator, 10 µF on a 10 kΩ rail reads ~1.4 V instead of ~2.5 V) that depends on the rail's
  residual charge, e.g. on how long ago the previous scan ran: judge that rail with care.
- Larger bulk capacitors (≳ 50 µF) charge so slowly through 3.3 kΩ that consecutive windows
  agree at once: the pair is accepted as settled and reads close to a dead short (~0.4 V at
  47 µF, ~0.14 V from 100 µF up, vs ~0.134 V for a real short) on a good board too, so the
  fixture cannot detect a `VCC`-`GND` short on such a rail.
- Fit the clamp when boards under test carry capacitors on a rail. The reverse pair (`15 → 0`)
  charges such a rail backwards, and if it has not discharged by the next `0 → 15` pair, it
  pulls the tap and `GPIO34` below ground (absolute maximum −0.3 V). The clamp holds that to a
  Schottky drop; the series resistor limits the current.
- Do not change any GPIO: the firmware has exactly this one pinout. `GPIO6`–`11` belong to the
  module's flash, and `0`, `2`, `5`, `12`, `15` are strapping pins.

## License

[GPL-3.0-or-later](LICENSE): GNU General Public License, version 3 or (at your option) any
later version.
