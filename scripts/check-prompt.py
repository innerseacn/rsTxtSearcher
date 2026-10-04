#!/usr/bin/env python3
"""Pre-dispatch prompt guard (2026-10 retro #1: empty-prompt silent success).

`orca worktree create --agent pi --prompt ""` succeeds and spawns a session
whose input box is empty: the session cold-starts, never runs a turn, and
never errors. Guard: refuse empty / suspiciously short prompts BEFORE the
prompt is handed to `orca worktree create --prompt` or `orca terminal send --text`.

Usage:
  scripts/check-prompt.py --file task.md      # validate a prompt file
  scripts/check-prompt.py --text "some task"  # validate literal text
  cat task.md | scripts/check-prompt.py       # validate stdin

Exit codes: 0 = ok, 1 = rejected, 2 = usage/IO error.
"""

import argparse
import sys

# Retro #1: a prompt under 10 chars is "suspicious" (a real task brief never
# fits); 0 chars after stripping is the hard reject.
MIN_CHARS = 10


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Reject empty/suspiciously short agent prompts before dispatch."
    )
    src = parser.add_mutually_exclusive_group()
    src.add_argument("--file", metavar="PATH", help="read the prompt from a file")
    src.add_argument("--text", metavar="STR", help="use this literal string as the prompt")
    args = parser.parse_args()

    if args.file is not None:
        try:
            with open(args.file, encoding="utf-8") as fh:
                prompt = fh.read()
        except OSError as exc:
            print(f"error: cannot read {args.file}: {exc}", file=sys.stderr)
            return 2
        origin = args.file
    elif args.text is not None:
        prompt = args.text
        origin = "--text"
    else:
        prompt = sys.stdin.read()
        origin = "stdin"

    stripped = prompt.strip()
    if not stripped:
        print(
            "REJECT: empty prompt (whitespace-only or zero-length) — "
            "dispatching it would create a session that silently never runs. "
            f"[source: {origin}]",
            file=sys.stderr,
        )
        return 1
    if len(stripped) < MIN_CHARS:
        print(
            f"REJECT: prompt is {len(stripped)} chars (< {MIN_CHARS}) — "
            f"suspiciously short, likely a truncated/failed template. [source: {origin}]",
            file=sys.stderr,
        )
        return 1

    print(f"ok: prompt passes pre-dispatch check ({len(stripped)} chars, {origin})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
