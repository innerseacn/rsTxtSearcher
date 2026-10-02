# AGENTS.md

## Repo status

- Step 0 + Step 1 **done** (2026-10-01): Cargo workspace + Tauri v2 shell + offline build chain all verified. **Step 2 done** (2026-10-01): Tantivy index/registry/query/search in `rstxt-core` (56+1 tests green). **Step 3 done** (2026-10-01): text/code extraction only — scope cut approved by user (docx/pdf/eml/archives deferred to increment tickets after Step 5); `rstxt-parsers` + `category_for_path` single source of truth. **Step 4 done** (2026-10-01): `rstxt-service` — config.toml (Q1c: empty default roots), walkdir incremental scanner, notify watcher (500ms debounce), scheduler, `Service` handle; PLAN:131 add/modify/delete verification stable ×3. **Step 5 done** (2026-10-02): vanilla-TS UI (search shell + 模糊/精准/语法 + filters + virtual table + preview + settings + zh/en), 5 IPC commands + `scan_progress` events, settings save→restart chain; 110 tests + clippy 0 green; manual smoke passed (incl. bilingual + infinite-scroll append + progress bar). **Post-Step-5 increments done** (2026-10-02): UI 精修 (audit-driven: single-row toolbar, design tokens, settings drawer, dead `--bg`/18px-label/preview-hint fixes) and **Step 5.5 PDF 抽取** (`unpdf` pure-Rust, CJK predefined-CMap gate passed against poppler `pdftotext`, char/file/timeout guards, `is_extractable` as single source of truth) — 123 tests + clippy 0 green. Remaining: Steps 6–7 (PLAN.md checkboxes). Progress lives in GitHub issues — #1–#23 through Step 5 + the two increments; each later step gets fresh rolled tickets before work starts.
- rsTxtSearcher = cross-platform full-text file search app (Tauri v2 + Rust/Tantivy) replicating AnyTXT Searcher.
- `PLAN.md` is the source of truth for architecture, crate layout, and step-by-step plan (Steps 0–7). Read it before extending anything. It is plain markdown — edit normally (do not rewrite wholesale).
- Domain vocabulary: `CONTEXT.md` (created Step 2 — read it before touching query/index semantics).

## Environment (verified 2026-10-01)

- macOS 26.7.1 (Apple Silicon) + Xcode CLT; node 26.9.0 / npm 11.19.1 (Homebrew); rustup stable `1.98.1` (minimal + rustfmt + clippy). Exact versions, tarball fallbacks, vendor/npm rules: `scripts/offline-setup.md`.
- UI smoke tooling (macOS/orca): window-scoped `scroll --x/--y` does NOT reach WKWebView inner divs — use a phased CGEvent wheel (scrollPhase field 123) posted at table coordinates; NSPopUpButton (theme/language/interval dropdowns) rejects orca click/type → native dropdown interactions stay manual (checklist in T22).
- Offline-first: crates are **vendored** — root `.cargo/config.toml` replaces crates-io with `vendor/`, so every `cargo build` is offline by construction. Refresh `vendor/` only when deps change (move config aside → `cargo add` → `cargo vendor` → restore; then verify `--offline`) or at checkpoint/release, then commit it. npm deps: `package-lock.json` in git, offline via `npm ci --offline` (cache snapshot). Prefer the crate choices already decided in PLAN.md (all cross-platform, pure-Rust where possible) — alternatives were vetted.

## Layout (exists since Step 1)

Cargo workspace with `crates/app` (Tauri binary, productName `rsTxtSearcher`, identifier `com.rstxt.searcher`), `crates/core` (`rstxt-core`: schema/tokenizers, meta.db registry, indexer, query parser, search+snippets, category table — TDD'd, 61 tests), `crates/parsers` (`rstxt-parsers`: text/code extraction with chardetng+encoding_rs — 12 unit + 1 e2e tests; other formats deferred), `crates/service` (`rstxt-service`: config/walkdir scanner/notify watcher/scheduler/Service handle — 9 config + 7 scan + 3 notify + 2 e2e integration tests); frontend in `frontend/` (Vite + TypeScript, no UI framework).

Verified commands:

```sh
npm install             # first time; npm registry flaky → retry with ally tunnel env (see Network)
cargo build --offline   # all cargo builds are offline via vendored sources
cargo test --offline
npm run build           # tsc + vite → frontend/dist
npm run tauri dev       # dev window with live frontend
npm run tauri build     # → target/release/bundle/{macos/rsTxtSearcher.app, *.dmg}
```

CI: `.github/workflows/ci.yml` — every push to `main` runs on `ubuntu-latest`: apt Tauri deps → `npm ci` + `npm run build` → `cargo build/test/clippy --offline` (vendored sources, no crates.io; ubuntu keeps private-repo Actions minutes at 1× vs macOS 10×). Watch with `gh run watch`.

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
