# ict-firmware task runner. `just check` is the full verification entrypoint.

set shell := ["bash", "-euo", "pipefail", "-c"]

# Runs a command with espup's env sourced in a throwaway bash subshell (never in shell configs).
# Usage in recipes: `{{ esp }} cargo build`. Toolchain comes from firmware/rust-toolchain.toml.
esp := "bash -c 'source \"$HOME/export-esp.sh\" && \"$@\"' esp-env"

fw_elf := "target/xtensa-esp32-none-elf/release/firmware"

# Checkout of the ICT-SCAN PRO desktop app (testuj_plytke.py), for `just app`.
app_dir := env("ICT_APP_DIR", "../pcb-ict-diagnostics")

# List recipes
default:
    @just --list --unsorted

# Format the host workspace and firmware/ (one stable rustfmt for both trees)
fmt:
    cargo fmt --all
    cargo fmt --all --manifest-path firmware/Cargo.toml

# Fail on unformatted code in the host workspace or firmware/
fmt-check:
    cargo fmt --all --check
    cargo fmt --all --check --manifest-path firmware/Cargo.toml

# Clippy for host crates, plus ict-core without `std` (the firmware's build); any warning fails
lint-host:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy -p ict-core --no-default-features --all-targets -- -D warnings

# Host tests: nextest (+ doctests) when installed, plain cargo test otherwise
test:
    if command -v cargo-nextest >/dev/null 2>&1; then \
        cargo nextest run --workspace && cargo test --workspace --doc; \
    else \
        cargo test --workspace; \
    fi

# Cross-check firmware/ for xtensa-esp32-none-elf; any clippy warning fails
[working-directory('firmware')]
check-fw:
    {{ esp }} cargo check
    {{ esp }} cargo check --features pinout-hw394
    {{ esp }} cargo clippy -- -D warnings
    {{ esp }} cargo clippy --features pinout-hw394 -- -D warnings

# Release build of firmware/ for ESP-WROOM-32D
[working-directory('firmware')]
build-fw:
    {{ esp }} cargo build --release

# Flash the release build and open the monitor; extra args go to espflash (e.g. --port /dev/ttyUSB0)
[working-directory('firmware')]
flash *args: build-fw
    {{ esp }} espflash flash --monitor --chip esp32 {{ args }} {{ fw_elf }}

# Live simulator on a socat virtual serial port for ICT-SCAN PRO (Ctrl+C stops it)
[positional-arguments]
sim scenario="good" *args:
    cargo build -q -p ict-sim
    scripts/sim-pty.sh --scenario "$1" "${@:2}"

# ICT-SCAN PRO with the `just sim` port in its port menu (run `just sim` in another terminal)
app:
    python3 scripts/ictscan-with-sim.py "{{ app_dir }}/testuj_plytke.py" "${XDG_RUNTIME_DIR:-/tmp}/ict-sim/app"

# Serial contract check (verify-serial) against ict-sim for one scenario
verify-sim scenario="good":
    cargo build -q -p ict-sim
    .claude/skills/verify-serial/verify.sh -- target/debug/ict-sim --scenario {{ scenario }}

# Full verification: fmt-check, host clippy, host tests, firmware cross-check
check: fmt-check lint-host test check-fw
