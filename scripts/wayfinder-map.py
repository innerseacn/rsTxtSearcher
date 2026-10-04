#!/usr/bin/env python3
"""Wayfinder map body tool: validate / append (one read-merge-write pass).

2026-10 retro #2: tiny validator for the map body — run it BEFORE every
`gh issue edit` on the map; a failure stops the write (no more silent format
drift from repeated body rewrites).
2026-10 retro #6: `append` does read -> merge -> validate -> write in ONE
call, so a round of decisions costs one read + one write instead of four.

Usage:
  scripts/wayfinder-map.py validate [--issue N | --file PATH]   (stdin if neither)
  scripts/wayfinder-map.py append --issue N [--line TEXT] [--dry-run]
      (line comes from stdin when --line is absent; one entry per invocation)

Validator rules for the `## Decisions so far` section:
  - the heading exists exactly once
  - every non-blank line is a `- ` bullet or an HTML comment
  - every bullet references an issue: `#<number>` or an `.../issues/<number>` link
Exit codes: 0 ok, 1 validation failed (write is aborted), 2 usage/IO/gh error.

Note: retro #2 sketched a strict `- <date> ... #<n>` line format; the live
map body has no dates, so the rules above keep the check drift-catching
without failing the real body on day one.
"""

import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HEADING = "## Decisions so far"
REPO_ROOT = Path(__file__).resolve().parent.parent


def die(msg: str) -> "sys.NoReturn":
    print(f"wayfinder-map: {msg}", file=sys.stderr)
    raise SystemExit(2)


def gh(*args: str) -> str:
    try:
        proc = subprocess.run(
            ["gh", *args],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=60,
        )
    except FileNotFoundError:
        die("`gh` CLI not found on PATH")
    except subprocess.TimeoutExpired:
        die(f"`gh {' '.join(args)}` timed out")
    if proc.returncode != 0:
        die(f"`gh {' '.join(args)}` failed: {proc.stderr.strip()}")
    return proc.stdout


def fetch_body(issue: int) -> str:
    return gh("issue", "view", str(issue), "--json", "body", "--jq", ".body")


def load_body(args: argparse.Namespace) -> str:
    if getattr(args, "issue", None) is not None:
        return fetch_body(args.issue)
    if getattr(args, "file", None):
        try:
            return Path(args.file).read_text(encoding="utf-8")
        except OSError as exc:
            die(f"cannot read {args.file}: {exc}")
    if sys.stdin.isatty():
        die("no body source: pass --issue N or --file PATH, or pipe the body on stdin")
    return sys.stdin.read()


def section_bounds(lines: list) -> "tuple[int, int] | None":
    """(heading index, end index-exclusive) for the Decisions section."""
    idxs = [i for i, ln in enumerate(lines) if ln.strip() == HEADING]
    if len(idxs) != 1:
        return None
    start = idxs[0]
    end = len(lines)
    for i in range(start + 1, len(lines)):
        if lines[i].startswith("## "):
            end = i
            break
    return start, end


def validate(body: str) -> "list[str]":
    lines = body.split("\n")
    errors = []
    n_heading = sum(1 for ln in lines if ln.strip() == HEADING)
    if n_heading == 0:
        return [f"missing heading `{HEADING}`"]
    if n_heading > 1:
        errors.append(f"heading `{HEADING}` appears {n_heading} times")
    start, end = section_bounds(lines)
    if start is None:
        return errors
    for i in range(start + 1, end):
        line = lines[i]
        if not line.strip():
            continue
        if line.lstrip().startswith("<!--"):
            continue
        if not line.startswith("- "):
            errors.append(f"line {i + 1}: not a `- ` bullet: {line[:70]!r}")
            continue
        if not re.search(r"(#\d+|issues/\d+)", line):
            errors.append(
                f"line {i + 1}: bullet references no issue `#<n>` or `/issues/<n>`: {line[:70]!r}"
            )
    return errors


def merge(body: str, entry: str) -> str:
    """Return body with `entry` appended at the end of the Decisions section."""
    lines = body.split("\n")
    bounds = section_bounds(lines)
    if bounds is None:
        die("cannot append: body does not have exactly one `## Decisions so far` heading")
    start, end = bounds
    insert_at = end
    for i in range(end - 1, start, -1):
        if lines[i].strip():
            insert_at = i + 1
            break
    else:
        # empty section: put the entry right after the heading, blank line after it
        lines.insert(start + 1, "")
        insert_at = start + 2
    lines.insert(insert_at, entry)
    merged = "\n".join(lines)
    return merged if merged.endswith("\n") else merged + "\n"

def cmd_validate(args: argparse.Namespace) -> int:
    body = load_body(args)
    errors = validate(body)
    if errors:
        print(f"wayfinder-map: {len(errors)} problem(s) in map body:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1
    print("wayfinder-map: OK — `## Decisions so far` section is well-formed.")
    return 0


def cmd_append(args: argparse.Namespace) -> int:
    entry = args.line if args.line is not None else sys.stdin.read()
    entry = entry.strip()
    if not entry:
        die("empty decision line — refusing (same rule as scripts/check-prompt.py: empty input fails silently later)")
    if "\n" in entry:
        die("decision line must be a single line (one entry per invocation)")
    if not entry.startswith("- "):
        entry = "- " + entry

    body = fetch_body(args.issue)
    errors = validate(body)
    if errors:
        print("wayfinder-map: current map body already fails validation — fix it first:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    merged = merge(body, entry)
    errors = validate(merged)
    if errors:
        print("wayfinder-map: merged body fails validation — nothing written:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    if args.dry_run:
        sys.stdout.write(merged)
        print(f"wayfinder-map: dry run — would append {len(entry)} chars to issue #{args.issue}.", file=sys.stderr)
        return 0

    with tempfile.NamedTemporaryFile(
        "w", suffix=".md", prefix=f"map{args.issue}-", encoding="utf-8", delete=False
    ) as tmp:
        tmp.write(merged)
        tmp_path = tmp.name
    gh("issue", "edit", str(args.issue), "--body-file", tmp_path)
    Path(tmp_path).unlink(missing_ok=True)
    print(f"wayfinder-map: appended 1 entry to issue #{args.issue} (validated, single read+write).")
    return 0


def main(argv: "list[str]") -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)

    p_val = sub.add_parser("validate", help="validate a map body")
    src = p_val.add_mutually_exclusive_group()
    src.add_argument("--issue", type=int, help="map issue number (fetched via gh)")
    src.add_argument("--file", help="read the body from a file instead")
    p_val.set_defaults(func=cmd_validate)

    p_app = sub.add_parser("append", help="read-merge-write one decision line into the map")
    p_app.add_argument("--issue", type=int, required=True, help="map issue number")
    p_app.add_argument("--line", help="decision line (stdin when absent)")
    p_app.add_argument("--dry-run", action="store_true", help="print merged body, do not write")
    p_app.set_defaults(func=cmd_append)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
