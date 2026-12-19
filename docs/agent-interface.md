# Agent interface — CLI + MCP (stdio)

Ticket: #106 (Phase B §3, part of #100). Both entry points are **read-only**:
they search, preview, report, and hand a path to the OS opener. They never
write the index, the registry, `config.toml`, or trigger a scan.

Binary: `rstxt-agent` (crate `crates/agent`, workspace member `rstxt-agent`).

```sh
cargo build --offline -p rstxt-agent
./target/debug/rstxt-agent --help
```

## Data directory

Resolution follows the app, with one deliberate difference: the agent does not
write `logs/data-dir.log` when a pointer falls back.

1. `$RSTXT_HOME` when set and non-empty
2. `~/.rstxt-location` → `current` (then `previous`) when that directory exists
3. `~/.rstxt`

Files used: `<data>/index/` (Tantivy) and `<data>/meta.db` (SQLite registry).
Missing files are errors — the agent never creates them. An old registry
schema (`user_version < 3`) or an index schema that differs from the compiled
one is refused with a message telling you to open the app once (the app owns
migration and rebuild).

## CLI

Success: one compact JSON document on stdout, exit 0.
Usage error: message + usage block on stderr, exit 2.
Runtime error: `{"error":{"code":"…","message":"…"}}` on stderr, exit 1.

```text
rstxt-agent search <query> [options]
rstxt-agent preview <path> [--offset N]
rstxt-agent stats
rstxt-agent failures [--limit N] [--offset N] [--ext EXT]
rstxt-agent open <path>
rstxt-agent reveal <path>
rstxt-agent mcp
rstxt-agent help | --version
```

### search

Same backend semantics as the UI: `precise` (default) does literal verification,
`fuzzy` does n-gram recall; the boolean query grammar (`& | ! ( ) "…"`, full-width
equivalents) is identical. The full result set is fetched once (guard: 20,000
rows), then filters/sort/paging are applied client-side — the UI model since
#70/#71.

| Option | Meaning |
| --- | --- |
| `--mode precise\|fuzzy` | Search mode (default `precise`). |
| `--limit N` | Page size, default 20, clamped to 1–20000. |
| `--offset N` | Rows to skip, default 0. |
| `--sort name\|path\|category\|mtime\|size` | Client sort; default direction descending (UI first click), `--asc` flips. `path` is the UI's 「目录」 column. |
| `--name S` | File name contains, case-insensitive. |
| `--path S` | Full path contains, case-insensitive. |
| `--group G` | Extension group `document\|sheet\|image\|other` (repeatable, OR). This is the UI's 「类别」 filter — not the index `category` field. |
| `--ext E` | Extension with or without dot (repeatable, OR). |
| `--time today\|yesterday\|60d` | UI preset, local-time boundaries. |
| `--after YYYY-MM-DD` | Local day, inclusive. |
| `--before YYYY-MM-DD` | Local day, inclusive. Intersects with `--time`. |
| `--min-size BYTES` / `--max-size BYTES` | Inclusive byte bounds. |

```sh
RSTXT_HOME=/tmp/rstxt-manual ./target/debug/rstxt-agent \
  search '报告 & !旧版' --mode precise --limit 5 \
  --group document --ext md --sort mtime --asc
```

Output (`SearchOut`):

```json
{
  "query": "needle", "mode": "precise",
  "hits": [{
    "path": "/abs/notes.md", "name": "notes.md", "ext": "md",
    "category": "text", "ext_group": "document",
    "mtime": 1700000000, "size": 23,
    "score": 1.0, "matched_shards": 1, "verified": true
  }],
  "total": 2, "filtered_total": 1,
  "truncated": false, "total_is_lower_bound": false,
  "elapsed_ms": 1, "terms": ["needle"], "offset": 0, "limit": 20
}
```

- `total` = matches before result filters (the UI counter).
- `filtered_total` = after filters, before paging — use this with `offset`.
- `truncated` / `total_is_lower_bound` mean the same as the UI: the 20,000-row
  guard or the precise-verify budget was hit, never a silent cut.

### preview

Same contract as the UI preview (ADR-0004): plain text/code/csv files are read
from disk in 256 KiB chunks, cut on a UTF-8 boundary; `next_offset` resumes
*at* the cut. Container formats (`pdf`, `docx`, `pptx`, `xlsx`, `xls`) serve the
indexed extract once. Unreadable files fall back to the index snapshot with
`reason: "unreadable"`; non-UTF-8 bytes with `reason: "non_utf8"`.

### stats

```json
{
  "data_dir": "/tmp/rstxt-manual",
  "index_dir": "/tmp/rstxt-manual/index",
  "registry_path": "/tmp/rstxt-manual/meta.db",
  "schema_version": 3,
  "files_total": 120, "files_indexed": 118, "files_failed": 2,
  "unsupported_total": 7, "unsupported_exts": 4,
  "by_category": [{"key": "text", "count": 90}],
  "failed_by_reason": [{"key": "parse", "count": 2}]
}
```

### failures

One call returns both mutually exclusive ledgers of #98:

- `failed[]` — extraction failures (`name`, `path`, `ext`, `category`,
  `reason` = `parse|timeout|too_large`, `detail`, `mtime`, `size`, `failed_at`),
  path-ordered, `--limit` (default 500) / `--offset`.
- `unsupported_exts[]` — coverage rollup (`ext`, `count`, `last_seen`),
  count-descending then extension.
- `unsupported_files` — only when `--ext` is given: paths for that extension,
  50 rows per window, `total` is the exact rollup count.

Extensionless files use `--ext ''`.

### open / reveal

`open PATH` launches the platform opener; `reveal PATH` opens the containing
folder with the item selected. Commands: macOS `open` / `open -R`, Windows
`explorer` / `explorer /select,<path>`, Linux `xdg-open` (no portable reveal —
it degrades to opening the item). Non-existent paths are refused before any
process is spawned.

## MCP (stdio)

`rstxt-agent mcp` speaks **line-delimited JSON-RPC 2.0**: one JSON object per
line on stdin, one response line on stdout, flushed per response. It is
synchronous and has no dependencies beyond `serde_json` — no MCP SDK crate.

Methods:

| Method | Behaviour |
| --- | --- |
| `initialize` | Echoes the client's `protocolVersion` (fallback `2024-11-05`), advertises `tools.listChanged=false`, `serverInfo.name=rstxt-agent`. |
| `notifications/initialized` | Ignored (no response), like every notification. |
| `tools/list` | The four tools below. |
| `tools/call` | `params.name` + `params.arguments`; result is `{ "content": [{ "type": "text", "text": "<pretty JSON>" }] }`. |
| anything else | JSON-RPC `-32601`; unknown tool → `-32602`; bad arguments → `-32602`; runtime failure → `-32603`. |

Tools: `search`, `preview`, `stats`, `failures` — argument shapes mirror the CLI
flags (`filters.groups`, `filters.exts`, `filters.min_size`, …). **No scan or
index trigger is exposed.**

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"demo","version":"1"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search","arguments":{"query":"报告","limit":3}}}' \
  | RSTXT_HOME=/tmp/rstxt-manual ./target/debug/rstxt-agent mcp
```

Three response lines come back (the notification is silent); the third has the
same `SearchOut` JSON as the CLI inside `content[0].text`.

Error envelope:

```json
{"jsonrpc":"2.0","id":3,"error":{"code":-32602,"message":"Invalid params: unknown tool 'scan'"}}
```

Parse failure `-32700`, invalid request `-32600`. Notifications (no `id`) never
get a response, including malformed ones.

## Read-only boundary

| Resource | Access | Never happens |
| --- | --- | --- |
| `meta.db` | `SQLITE_OPEN_READ_ONLY`, `PRAGMA user_version` read only | create, migrate, upsert, vacuum |
| `index/` | `Index::open_in_dir` + one reader | writer, lock acquisition, directory creation, schema wipe |
| `config.toml` | not opened | read-modify-write |
| scanner/watcher/scheduler | not constructed | scan trigger, watch registration |
| `~/.rstxt-location` | read in the resolver | pointer rewrite, `data-dir.log` fallback line |

If the index schema and the compiled schema differ, the agent refuses to read
(field handles are positional — GLOSSARY.md records the crash this prevents) and
asks you to open the app once.

Automated proof: `crates/agent/tests/cli_mcp.rs` snapshots every file (bytes +
mtime) in a fixture data directory, runs `search`/`preview`/`stats`/`failures`
through the real binary and a full MCP session, then asserts the snapshot is
unchanged. `crates/core/src/agent_api.rs` tests the registry/index refusals and
the read-only connection.

## Field mapping to the UI IPC

| Agent field | UI IPC counterpart |
| --- | --- |
| `search.hits[].path/name/ext/category/ext_group/mtime/size` | `SearchOut.hits[]` (`HitOut`) |
| `search.hits[].score/matched_shards/verified` | present in core `Hit`, not sent to the UI — diagnostics for agents |
| `search.total/truncated/total_is_lower_bound/elapsed_ms/terms` | same names and meaning in `ipc/search.rs::SearchOut` |
| `search.filtered_total/offset/limit` | agent-only (the UI filters/pages in the frontend) |
| `preview.path/text/next_offset/eof/source/reason` | `PreviewOut` (same enum values `disk`/`extract`/`snapshot`, `unreadable`/`non_utf8`) |
| `failures.failed[]` | agent-only (old UI failure-list IPC removed 2026-12-19) |
| `failures.unsupported_exts[]` | agent-only (old UI coverage IPC removed 2026-12-19) |
| `failures.unsupported_files.rows[]` | agent-only (old UI coverage IPC removed 2026-12-19) |
| `open` / `reveal` | UI row buttons (same OS openers) — CLI only, not an MCP tool |

## Known limits

- Filters expose the include polar only: no glob/case toggle and no per-dimension
  exclude flags (the UI has them; #76). Name/path matching is case-insensitive.
- Sorting is Rust lexical order, not `localeCompare`; for ASCII names the order
  is identical, CJK ordering can differ from the UI.
- Text preview pages by byte offset; container formats are one-shot.
- Linux `reveal` degrades to `xdg-open`.
- UTF-16/GBK text files are served as `snapshot` + `non_utf8` (same as the UI).
