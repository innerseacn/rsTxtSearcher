# AGENTS.md

## Repo status

- Greenfield project: **no code yet**. The only content is `PLAN.md` (untracked) — the full spec for rsTxtSearcher, a cross-platform full-text file search app (Tauri v2 + Rust/Tantivy) replicating AnyTXT Searcher.
- `PLAN.md` is the source of truth for architecture, crate layout, and step-by-step plan (Steps 0–7). Read it before scaffolding anything. It is **hashline-formatted** (header lines with `#HL` refs); use hashline edit tools when modifying it, don't rewrite it wholesale.

## Environment (verified 2026-10-01)

- macOS (Apple Silicon), Homebrew node/npm present; **no Rust toolchain** (`cargo`/`rustc` missing, no `~/.cargo`). Step 0 of PLAN.md covers installing rustup.
- Offline-first constraints are part of the spec: crates go through `cargo vendor` + `vendor/`, npm deps via lockfile + tarballs. Prefer the crate choices already decided in PLAN.md (all cross-platform, pure-Rust where possible) — alternatives were vetted.

## Planned layout (will exist after Step 1)

Cargo workspace with `crates/app` (Tauri binary), `crates/core` (`rstxt-core`: Tantivy index + jieba + meta.db), `crates/parsers` (`rstxt-parsers`), `crates/service` (`rstxt-service`: walkdir/notify scanning); frontend in `frontend/` (Vite + TypeScript, no UI framework).

Expected commands once scaffolded (verify against `package.json`/`Cargo.toml` then, not before):

```sh
cargo build --offline    # vendored deps
cargo test
npm run build
npm run tauri build      # produces .app/.dmg
```

## Key decisions (locked in PLAN.md — don't relitigate)

- Data dir `~/.rstxt/` (config.toml, index/, meta.db, logs/), override with env **`RSTXT_HOME`**.
- Same-process indexing in the Tauri app (no separate daemon/FFI layer yet; daemon is a later split).
- Tokenizers: `jieba-rs` for precise/whole-word search, Tantivy built-in `cjk` for fuzzy. Traditional/simplified mixing is phase 2.
- v1 scope excludes: rar (no pure-Rust reader), OCR, old OLE doc/ppt, paid licensing. Don't add these unprompted.

## Agent skills

### Issue tracker

GitHub issues for `innerseacn/rsTxtSearcher`, managed via the `gh` CLI (proxy: see Network below). See `docs/agents/issue-tracker.md`.

### Triage labels

Five canonical labels: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` + `docs/adr/` at the repo root (created lazily by `/domain-modeling`). See `docs/agents/domain.md`.

### Network

GitHub/境外网络不稳定: use the **ally-proxy** skill — SSH SOCKS5 tunnel (ports 10808–10818, `ally` host in `~/.ssh/config`); `gh`/HTTPS commands need `HTTPS_PROXY=socks5h://127.0.0.1:$PORT` env. `git` over SSH already tunnels via `ProxyJump ally`. rustup/npm/crates.io go direct first; retry via tunnel on failure. Never export proxy env for the whole session.
