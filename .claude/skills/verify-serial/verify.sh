#!/usr/bin/env bash
# End-to-end check of the ICT-SCAN PRO serial contract against a simulator on a socat PTY pair.
#
#   verify.sh                      # runs target/debug/ict-sim (build it first)
#   verify.sh -- <cmd> [args...]   # any program that speaks the protocol on stdin/stdout
#
# Env: BUDGET_MS (default 2000) max SCAN round-trip; the desktop app's hard limit is 4500.
#      DRAIN_MS  (default 0) discard input until the line is quiet this long before PING
#                (real boards: ROM/bootloader boot log after a reset).
# Exit 0 = contract holds. Non-zero = first failing check(s) printed to stderr.
set -euo pipefail

budget_ms="${BUDGET_MS:-2000}"
drain_ms="${DRAIN_MS:-0}"
host_timeout_s=4.5
root="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"

if [[ "${1:-}" == "--" ]]; then
    shift
    sim=("$@")
else
    sim=("$root/target/debug/ict-sim")
fi
[[ ${#sim[@]} -gt 0 ]] || { echo "usage: verify.sh [-- <sim cmd>...]" >&2; exit 64; }

for tool in socat jq; do
    command -v "$tool" >/dev/null || { echo "FAIL: '$tool' not on PATH" >&2; exit 69; }
done

dir="$(mktemp -d)"
pids=()
cleanup() {
    exec 3<&- 2>/dev/null || true
    for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done
    wait 2>/dev/null || true
    rm -rf "$dir"
}
trap cleanup EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }
now_ms() { date +%s%3N; }

# 1. Virtual null-modem: $dir/sim <-> $dir/app (raw, no echo, no CR/LF translation).
socat PTY,rawer,echo=0,link="$dir/sim" PTY,rawer,echo=0,link="$dir/app" 2>"$dir/socat.log" &
pids+=($!)
for _ in $(seq 50); do [[ -e "$dir/sim" && -e "$dir/app" ]] && break; sleep 0.05; done
[[ -e "$dir/sim" && -e "$dir/app" ]] || fail "socat PTY pair did not come up: $(cat "$dir/socat.log")"

# 2. Simulator owns one end via stdio; this script plays the desktop app on the other.
"${sim[@]}" <"$dir/sim" >"$dir/sim" 2>"$dir/sim.log" &
pids+=($!)
exec 3<>"$dir/app"

if ((drain_ms > 0)); then
    drained=0
    while IFS= read -r -t "$(printf '%d.%03d' $((drain_ms / 1000)) $((drain_ms % 1000)))" _ <&3; do
        drained=$((drained + 1))
    done
    echo "ok   drained $drained boot/log line(s) before PING"
fi

request() { # $1 = command; sets $reply and $elapsed_ms
    local t0
    t0="$(now_ms)"
    printf '%s\n' "$1" >&3
    IFS= read -r -t "$host_timeout_s" reply <&3 ||
        fail "no reply to $1 within ${host_timeout_s}s (sim stderr: $(tail -n 5 "$dir/sim.log"))"
    elapsed_ms=$(($(now_ms) - t0))
    [[ "$reply" != *$'\r' ]] || fail "$1 reply ends with CR; lines must end with a bare \\n"
}

# 3. PING -> PONG
request PING
[[ "$reply" == "PONG" ]] || fail "PING expected 'PONG', got '${reply:0:80}'"
echo "ok   PING -> PONG (${elapsed_ms} ms)"

# 4. SCAN -> one line of JSON matching the contract
request SCAN
scan_ms_rt=$elapsed_ms
printf '%s' "$reply" >"$dir/scan.json"
values=$(jq -s 'length' "$dir/scan.json" 2>/dev/null) || fail "SCAN reply is not valid JSON: '${reply:0:120}'"
[[ "$values" == 1 ]] || fail "SCAN reply line holds $values JSON values, expected exactly 1"

problems=$(jq -r '
  def int: type == "number" and . == floor;
  def ch: int and . >= 0 and . < 16;
  if type != "object" then "top level must be an object"
  else
    (if keys_unsorted != ["board_id", "scan_ms", "readings"]
       then "top-level keys must be exactly board_id, scan_ms, readings in that order (got \(keys_unsorted | join(",")))" else empty end),
    (if (.board_id | type) != "string" then "board_id must be a string" else empty end),
    (if (.scan_ms | int and . >= 0) | not then "scan_ms must be a non-negative integer" else empty end),
    (if (.readings | type) != "array" then "readings must be an array"
     else
       (if (.readings | length) != 240 then "readings has \(.readings | length) entries, expected 240" else empty end),
       (.readings | to_entries[] | .key as $i | .value |
          if type != "object" or keys_unsorted != ["a", "b", "mv"] then "readings[\($i)]: keys must be exactly a, b, mv in that order"
          elif ((.a | ch) and (.b | ch)) | not then "readings[\($i)]: a/b must be integers 0..=15"
          elif .a == .b then "readings[\($i)]: a == b (\(.a))"
          elif (.mv | int and . >= 0 and . <= 3300) | not then "readings[\($i)]: mv=\(.mv) outside 0..=3300"
          else empty end),
       (if ([.readings[] | objects | [.a, .b]] | unique | length) != 240
          then "readings must cover all 240 distinct directed pairs (a->b and b->a)" else empty end)
     end)
  end' "$dir/scan.json" | head -n 20)
[[ -z "$problems" ]] || fail $'SCAN JSON violates the contract:\n'"$problems"
echo "ok   SCAN -> 240 directed pairs, keys exact and ordered, mv in 0..=3300 (board_id=$(jq -r .board_id "$dir/scan.json"), scan_ms=$(jq .scan_ms "$dir/scan.json"))"

# 5. Latency and UART hygiene
((scan_ms_rt < budget_ms)) || fail "SCAN round-trip ${scan_ms_rt} ms exceeds budget ${budget_ms} ms (host limit 4500 ms)"
echo "ok   SCAN round-trip ${scan_ms_rt} ms (< ${budget_ms} ms budget, host limit 4500 ms)"
if IFS= read -r -t 0.3 extra <&3; then
    fail "unexpected output after SCAN reply (debug noise on UART?): '${extra:0:80}'"
fi
echo "ok   no stray output after reply"
echo "PASS: ICT-SCAN PRO serial contract"
