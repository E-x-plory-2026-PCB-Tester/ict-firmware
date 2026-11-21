#!/usr/bin/env bash
# Stop hook: block finishing while fmt / host clippy / host tests / firmware cross-check fail.
# Exit 2 + stderr makes Claude keep working on the reported problem.
# Loop guard: when Claude is already continuing because of this hook, let it stop.
set -uo pipefail

input="$(cat)"
if [[ "$(jq -r '.stop_hook_active // false' <<<"$input" 2>/dev/null)" == "true" ]]; then
    exit 0
fi

cd "${CLAUDE_PROJECT_DIR:-$PWD}" 2>/dev/null || exit 0
if ! command -v just >/dev/null 2>&1; then
    echo "stop-gate: 'just' not on PATH; skipping checks" >&2
    exit 0
fi

log="$(mktemp)"
trap 'rm -f "$log"' EXIT

# Concise excerpt: the interesting lines for each step, else the tail of the output.
excerpt() {
    local pattern
    case "$1" in
    fmt-check) pattern='^Diff in ' ;;
    test) pattern='panicked at|^ +FAIL |^test .* FAILED|error\[' ;;
    *) pattern='^(error|warning)(\[|:)' ;;
    esac
    # rustfmt colors its diff even off a TTY; strip ANSI escapes first.
    sed -i -E $'s/\x1b\\[[0-9;]*m|\x1b\\(B//g' "$log"
    local hits
    hits="$(grep -E -A5 "$pattern" "$log" | grep -v '^--$' | head -n 40)"
    if [[ -n "$hits" ]]; then printf '%s\n' "$hits"; else tail -n 25 "$log"; fi
}

for step in fmt-check lint-host test check-fw; do
    if ! just "$step" >"$log" 2>&1; then
        {
            echo "Stop blocked: \`just $step\` failed. Fix it, then re-run \`just check\`."
            [[ "$step" == fmt-check ]] && echo "Hint: \`just fmt\` rewrites the files."
            [[ "$step" == check-fw ]] && echo "(paths below are relative to firmware/)"
            excerpt "$step"
        } >&2
        exit 2
    fi
done
exit 0
