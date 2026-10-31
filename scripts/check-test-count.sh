#!/usr/bin/env bash
# 2026-10 retro #5 — test-count drift check (WARN-ONLY, never blocks).
#
# Runs `cargo test --offline`, sums "N passed" over every "test result:" line
# and compares against scripts/test-count-baseline.txt (Windows: the -windows
# file, because the 4 symlink-root tests are Unix-only).
#   - cargo test itself fails  -> propagate the failure (the gate still fails).
#   - count drifts             -> warning only; real increments are allowed,
#     but the baseline number must be updated explicitly in the same commit.
#
# Usage: scripts/check-test-count.sh
# CI: a step after `cargo test` (emits a GitHub ::warning:: annotation there).
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) baseline_file="$here/test-count-baseline-windows.txt" ;;
  *) baseline_file="$here/test-count-baseline.txt" ;;
esac
out="$(mktemp)"
trap 'rm -f "$out"' EXIT

cargo test --offline >"$out" 2>&1
status=$?
if [ "$status" -ne 0 ]; then
  cat "$out"
  echo "check-test-count: cargo test failed (exit $status) — see output above." >&2
  exit "$status"
fi

actual="$(awk '/^test result/ {sum += $4} END {print sum + 0}' "$out")"
baseline="$(grep -E '^[0-9]+' "$baseline_file" 2>/dev/null | head -n 1 | tr -d '[:space:]')"
if [ -z "$baseline" ]; then
  echo "check-test-count: no baseline number found in $baseline_file" >&2
  exit 2
fi

if [ "$actual" != "$baseline" ]; then
  msg="test count drift: baseline=$baseline actual=$actual — if intentional, update scripts/test-count-baseline.txt in the same commit."
  if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    echo "::warning::$msg"
  else
    echo "WARNING: $msg" >&2
  fi
  exit 0
fi

echo "check-test-count: OK — $actual tests (baseline $baseline)."
