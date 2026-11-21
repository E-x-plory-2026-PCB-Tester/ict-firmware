#!/usr/bin/env bash
# Live ict-sim on a virtual serial port for ICT-SCAN PRO (used by `just sim`).
#
#   scripts/sim-pty.sh [ict-sim args...]     e.g. scripts/sim-pty.sh --scenario short
#
# socat creates a raw PTY pair (a virtual null-modem cable); ict-sim serves one end, the
# desktop app opens the other. Ctrl+C stops both. Enter in this terminal presses the button.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
sim="$root/target/debug/ict-sim"
run_dir="${XDG_RUNTIME_DIR:-/tmp}/ict-sim"

command -v socat >/dev/null || { echo "sim-pty: socat not found (sudo dnf install socat)" >&2; exit 69; }
[[ -x "$sim" ]] || { echo "sim-pty: build it first: cargo build -p ict-sim" >&2; exit 66; }

mkdir -p "$run_dir"
rm -f "$run_dir/sim" "$run_dir/app"
socat PTY,rawer,echo=0,link="$run_dir/sim" PTY,rawer,echo=0,link="$run_dir/app" \
    2>"$run_dir/socat.log" &
socat_pid=$!
trap 'kill "$socat_pid" 2>/dev/null || true; rm -f "$run_dir/sim" "$run_dir/app"' EXIT

for _ in $(seq 50); do
    [[ -e "$run_dir/sim" && -e "$run_dir/app" ]] && break
    sleep 0.05
done
[[ -e "$run_dir/app" ]] || { echo "sim-pty: socat failed: $(cat "$run_dir/socat.log")" >&2; exit 1; }
pts="$(readlink -f "$run_dir/app")"

cat >&2 <<EOF

  ICT-SCAN PRO port:  $pts   (stable link: $run_dir/app)

  The app's port menu only lists /dev/ttyUSB*, /dev/ttyACM* and /dev/ttyS*, so either:
    just app                                   # app with this port added to its menu (no root)
    sudo ln -sfn $pts /dev/ttyUSB-ictsim   # then refresh the menu, pick /dev/ttyUSB-ictsim

EOF

"$sim" --port "$run_dir/sim" "$@"
