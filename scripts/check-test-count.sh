#!/usr/bin/env bash
# 2026-10 retro #5 — test-count drift check. WARN on increase, FAIL on loss.
#
# Runs `cargo test --offline`, sums "N passed" over every "test result:" line
# and compares against scripts/test-count-baseline.txt (Windows: the -windows
# file, because the 4 symlink-root tests are Unix-only).
#   - cargo test itself fails  -> propagate the failure (the gate still fails).
#   - count increases          -> warning only; real increments are allowed,
#     but the baseline number must be updated explicitly in the same commit.
#   - count decreases          -> failure; a suite vanished or a platform gate
#     silently dropped its tests (2026-12-09 retro).
#
# Usage: scripts/check-test-count.sh [cargo-test-output-file]
# CI passes the log captured by the preceding `Cargo test` step (via
# `set -o pipefail; cargo test --offline 2>&1 | tee cargo-test.log`) so the
# full suite is not run twice — every extra full run doubles the exposure to
# transient filesystem races in I/O-heavy tests. Without an argument, this
# script still runs `cargo test --offline` itself (local usage).
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) baseline_file="$here/test-count-baseline-windows.txt" ;;
  *) baseline_file="$here/test-count-baseline.txt" ;;
esac

if [ "$#" -gt 0 ]; then
  out="$1"
  if [ ! -f "$out" ]; then
    echo "check-test-count: missing cargo test output file: $out" >&2
    exit 2
  fi
else
  out="$(mktemp)"
  trap 'rm -f "$out"' EXIT
  cargo test --offline >"$out" 2>&1
  status=$?
  if [ "$status" -ne 0 ]; then
    cat "$out"
    echo "check-test-count: cargo test failed (exit $status) — see output above." >&2
    exit "$status"
  fi
fi

actual="$(awk '/^test result/ {sum += $4} END {print sum + 0}' "$out")"
baseline="$(grep -E '^[0-9]+' "$baseline_file" 2>/dev/null | head -n 1 | tr -d '[:space:]')"
if [ -z "$baseline" ]; then
  echo "check-test-count: no baseline number found in $baseline_file" >&2
  exit 2
fi

if [ "$actual" -lt "$baseline" ]; then
  msg="test count LOST: baseline=$baseline actual=$actual — a test suite may have gone missing."
  if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    echo "::error::$msg"
  else
    echo "ERROR: $msg" >&2
  fi
  exit 1
fi

if [ "$actual" -gt "$baseline" ]; then
  msg="test count drift: baseline=$baseline actual=$actual — if intentional, update scripts/test-count-baseline.txt in the same commit."
  if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    echo "::warning::$msg"
  else
    echo "WARNING: $msg" >&2
  fi
  exit 0
fi

echo "check-test-count: OK — $actual tests (baseline $baseline)."
