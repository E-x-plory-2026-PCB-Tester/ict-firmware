#!/usr/bin/env bash
# PostToolUse(Edit|Write): rustfmt the edited file when it is a .rs file inside this repo.
# Never blocks: bad JSON, missing/non-Rust paths and rustfmt errors all exit 0
# (syntax errors are left to the Stop gate and the compiler).
set -uo pipefail

root="${CLAUDE_PROJECT_DIR:-$PWD}"
cd "$root" 2>/dev/null || exit 0

file="$(jq -r '.tool_input.file_path // empty' 2>/dev/null)" || exit 0
[[ -n "$file" && "$file" == *.rs && -f "$file" ]] || exit 0

case "$(realpath -- "$file")" in
"$(realpath -- "$root")"/*) ;;
*) exit 0 ;;
esac

# Runs from the repo root, so rustup picks the stable toolchain for every file
# (firmware/ included) and rustfmt.toml is found by walking up from the file.
rustfmt --quiet -- "$file" >/dev/null 2>&1 || true
exit 0
