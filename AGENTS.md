# AGENTS.md

## Repo status

- Step 0 + Step 1 **done** (2026-10-01): Cargo workspace + Tauri v2 shell + offline build chain all verified. **Step 2 done** (2026-10-01): Tantivy index/registry/query/search in `rstxt-core` (56+1 tests green). **Step 3 done** (2026-10-01): text/code extraction only — scope cut approved by user (docx/pdf/eml/archives deferred to increment tickets after Step 5); `rstxt-parsers` + `category_for_path` single source of truth. **Step 4 done** (2026-10-01): `rstxt-service` — config.toml (Q1c: empty default roots), walkdir incremental scanner, notify watcher (500ms debounce), scheduler, `Service` handle; PLAN:131 add/modify/delete verification stable ×3. **Step 5 done** (2026-10-02): vanilla-TS UI (search shell + 模糊/精准/语法 + filters + virtual table + preview + settings + zh/en), 5 IPC commands + `scan_progress` events, settings save→restart chain; 110 tests + clippy 0 green; manual smoke passed (incl. bilingual + infinite-scroll append + progress bar). **Post-Step-5 increments done** (2026-10-02): UI 精修 (audit-driven: single-row toolbar, design tokens, settings drawer, dead `--bg`/18px-label/preview-hint fixes) and **Step 5.5 PDF 抽取** (`unpdf` pure-Rust, CJK predefined-CMap gate passed against poppler `pdftotext`, char/file/timeout guards, `is_extractable` as single source of truth) — 123 tests + clippy 0 green. **Phase A 复刻增量 done** (2026-10-16): #97 doc/ppt OLE 抽取 (cfb + piece table / atom 扫描), #99 运行期 watcher 开关, #98 失败上报增强 (不支持格式按扩展名聚合 + 下钻 + CSV 导出 + 逐文件 `failed_at`) — 365 tests + clippy 0 green. **Phase B done** (2026-10-21): #104 预览四件套 (命中位置列表/分布直方图/短语共现/预览内再搜索, 纯前端, 零 IPC 改动), #105 OCR 接口先行 (`OcrEngine` trait + `ocr` feature gate 默认关, 零新依赖, 选型见 `docs/ocr-engine-selection.md`), #106 CLI/MCP 只读双轨 (新 crate `rstxt-agent` + `crates/core/src/agent_api.rs`, 手写 JSON-RPC 2.0 stdio, 索引/meta.db/config 零写入) — 413 tests + clippy 0 + 13 frontend tests green. Step 6 landed (2026-10-22, #113–#116); remaining: Step 7 packaging/i18n + the cross-platform phase (ADR-0006: Windows native first, macOS build/signing deferred). Progress lives in GitHub issues; each later step gets fresh rolled tickets before work starts.
- rsTxtSearcher = cross-platform full-text file search app (Tauri v2 + Rust/Tantivy) replicating AnyTXT Searcher.
- `PLAN.md` is the **historical** design record (2026-09-10, Steps 0–7): read it for the original architecture rationale and crate layout, but not for current status — use this file for landed work and GitHub issues for open work. Its step checkboxes and v1 scope are a historical baseline. It is plain markdown — edit normally (do not rewrite wholesale).
- Domain vocabulary: `GLOSSARY.md` (created Step 2 — read it before touching query/index semantics).

## Environment (Windows 11 + WSL2, verified 2026-11-01)

- Host: Windows 11 build 22000 + WSL2 Ubuntu 24.04. Canonical checkouts: `D:\dev\rsTxtSearcher` (Windows native MSVC build, `npm run tauri dev`) and `~/work/rsTxtSearcher` (WSL tests/clippy/frontend). Git sync only; never build across `/mnt/c` or `\\wsl$\` (ADR-0006).
- Windows toolchain status (2026-11-01): rustup 1.29.1 + Rust 1.99.1 MSVC, Node 26.13 LTS, VS Build Tools + Windows 11 SDK 10.0.22621, Python 3.13. `cargo test --offline --workspace` green (expect the Linux baseline in `scripts/test-count-baseline*.txt` minus the 4 Unix-only symlink tests; counts drift every batch — never cache them here), `cargo clippy --offline --workspace --all-targets -- -D warnings` = 0, `npm run tauri dev` window smoke passed (title `rsTxtSearcher`, responding).
- WSL toolchain status (2026-11-01): Rust 1.95, GTK/WebKit/appindicator/rsvg/ssl dev packages installed, Node 26.13 at `~/.local/node-v26.13.0/bin`; full `cargo test --offline --workspace` green (count = the Linux baseline file), full clippy = 0, frontend `npm run build` + `npm run test:csv` green. Shell `node` still resolves to Bun — prefix PATH or use the full path for frontend checks.
- Checkout hygiene: `.gitattributes` forces LF for source and `-text` for `vendor/**`; Windows checkouts must use `git config core.autocrlf false`. Never normalize vendor bytes — cargo vendor checksums are byte-exact.
- Exact install commands and platform notes: `scripts/offline-setup.md`.

## Environment (macOS, verified 2026-10-01)

- macOS 26.7.1 (Apple Silicon) + Xcode CLT; node 26.9.0 / npm 11.19.1 (Homebrew); rustup stable `1.98.1` (minimal + rustfmt + clippy). Exact versions, tarball fallbacks, vendor/npm rules: `scripts/offline-setup.md`.
- UI smoke tooling (macOS/orca): window-scoped `scroll --x/--y` does NOT reach WKWebView inner divs — use a phased CGEvent wheel (scrollPhase field 123) posted at table coordinates; NSPopUpButton (theme/language/interval dropdowns) rejects orca click/type → native dropdown interactions stay manual (checklist in T22). WKWebView *buttons*: orca `click` only focuses — follow with `press-key Return`; `set-value`/`cmd+a` never reach the webview (click field → Backspace × N → `type-text`); `click --x/--y` land ~0.873× too far right/down (aim x/0.873); an absolutely-positioned row container clicks at its centre — narrow to one row first.
- Offline-first: crates are **vendored** — root `.cargo/config.toml` replaces crates-io with `vendor/`, so every `cargo build` is offline by construction. Refresh `vendor/` only when deps change (move config aside → `cargo add` → `cargo vendor` → restore; then verify `--offline`) or at checkpoint/release, then commit it. npm deps: `package-lock.json` in git, offline via `npm ci --offline` (cache snapshot). Prefer the crate choices already decided in PLAN.md (all cross-platform, pure-Rust where possible) — alternatives were vetted. Two traps: `.gitignore`'s rust rule is anchored `/target/` — any new ignore rule must be checked against `comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` (an unanchored `target/` once swallowed `vendor/cc/src/target/*` and broke CI); `.opencode/opencode.json` sets `"snapshot": false` on purpose (vendor/ >50MB — re-enabling it bloats the OpenCode db with diff snapshots).

## Layout (exists since Step 1)

Cargo workspace with `crates/app` (Tauri binary, productName `rsTxtSearcher`, identifier `com.rstxt.searcher`), `crates/core` (`rstxt-core`: schema/tokenizers, meta.db registry, indexer, query parser, search+snippets, category table — `category_for_path` lives here), `crates/parsers` (`rstxt-parsers`: registry-based dispatch (`dispatch::ExtractorRegistry` + `Extractor::handles`) covering text/code (chardetng+encoding_rs), csv/tsv, xlsx/xls (calamine), docx/pptx (zip + quick-xml), pdf (`unpdf` text layer); `is_extractable` is what the scanner consults), `crates/service` (`rstxt-service`: config/walkdir scanner/notify watcher/scheduler/Service handle), `crates/agent` (`rstxt-agent`: 只读 CLI + MCP stdio 双轨，复用 `rstxt-core::agent_api`，索引/meta.db/config 零写入，无扫描入口); frontend in `frontend/` (Vite + vanilla TypeScript, no UI framework, no test runner — the `tsc` inside `npm run build` is the typecheck). Workspace test counts drift every batch — the per-OS baselines live in `scripts/test-count-baseline*.txt`; recount with `cargo test --offline --workspace` (in WSL without GTK, the four non-app crates cover everything but `rstxt-app`). The full workspace (including `rstxt-app`) needs Tauri system deps (GTK/WebKit) and is the CI gate. meta.db is at `user_version 3` (`files.failed_at` + the coverage tables `unsupported_ext` / `unsupported_file`, ticket #98) — migration is the `Registry::migrate` ladder, no data backfill. Frontend stays framework-free; the pure-function tests under `frontend/test` (run by `npm run test:csv` = `node --test frontend/test`, e.g. `frontend/src/csv.ts`, `result-view.ts`, `config-transition.ts`) add no dependency.

Verified commands:

```sh
npm install             # first time; npm registry flaky → retry with ally tunnel env (see Network)
npm run build           # tsc typecheck + vite → frontend/dist
cargo build --offline   # all cargo builds are offline via vendored sources
cargo test --offline --workspace            # whole workspace (needs Tauri system deps)
cargo test --offline -p rstxt-core -p rstxt-service -p rstxt-agent -p rstxt-parsers  # WSL without GTK: all but rstxt-app
cargo test --offline -p rstxt-core <substr> # one crate, or one test by name substring
cargo clippy --offline --all-targets -- -D warnings  # lint gate = CI (warnings are errors; rustfmt not in CI)
npm run tauri dev       # dev window with live frontend
npm run tauri build     # → target/release/bundle/{macos/rsTxtSearcher.app, *.dmg}
```

CI: `.github/workflows/ci.yml` runs `ubuntu-latest` + `windows-latest` (apt Tauri deps on Linux; `npm ci` + `npm run build` → `cargo build/test/clippy --offline` on both; per-OS test-count baseline). macOS is deferred with the Mac release phase (ADR-0006). Watch with `gh run watch`.

## Key decisions (locked in PLAN.md / this file — don't relitigate)

- Data dir `~/.rstxt/` (config.toml, index/, meta.db, logs/), override with env **`RSTXT_HOME`**.
- Same-process indexing in the Tauri app (no separate daemon/FFI layer yet; daemon is a later split).
- Tokenizers: `jieba-rs` for precise/whole-word search, Tantivy built-in `cjk` for fuzzy. Traditional/simplified mixing is phase 2.
- PDF extraction = `unpdf` (pure-Rust, Adobe CJK predefined CMaps) — vetted replacement for pdf-extract (silently drops CJK without /ToUnicode); mupdf is AGPL, pdfium-render breaks offline. No-text-layer PDFs are indexed with an empty body (no OCR); guards: 2M chars / 64MiB / 5s timeout.
- v1 scope excludes: rar (no pure-Rust reader), OCR, old OLE doc/ppt, paid licensing. Don't add these unprompted.
- Cross-platform phase (2026-11-01, ADR-0006): **Windows native product** + WSL2 only as a dev shell; dual checkout (Windows native build, WSL tests); no Linux release.
- Windows v1 scope: scan/search/preview + tray + global hotkey + single-instance. The `rstxt://` deep link, autostart, and Explorer 右键「在此搜索」 were **deferred** by ADR-0006 (2026-11-01) but have since landed on Windows via #121 / #122 / #123 (2026-11-07): `rstxt://` registered in release builds only, autostart via HKCU `Run` (the setting switch is now visible, gated by the backend `platform()` command), context menu via HKCU `Directory\shell\rsTxtSearcher` keys. NSIS per-user packaging + offline toolchain landed in #126. These are `#[cfg(windows)]` paths that WSL gates do not compile — Windows build/registry/installer acceptance stays a manual-test item (`docs/manual-test-checklist.md` E/L sections). macOS unchanged; keep macOS cfg branches intact.
- macOS remains a final target but this phase does **not** build, sign, notarize, or CI macOS; keep macOS cfg branches intact for later verification on a Mac.
- Windows path identity v1: configured spelling for display/keys + case-insensitive prefix matching; no file IDs; `skip_hidden` stays dot-prefix only.

## Repo conventions

- Extension→category mapping lives only in `rstxt-core::category_for_path` (Step 4 registry and parsers dispatch from it); unsupported formats are skipped entirely — never indexed by filename.
- Windows file replacement goes through `rstxt_core::paths::replace_file` (`MoveFileExW`); never `fs::rename` over an existing target (Windows refuses). `write_pointer` and relocation both use it.
- Windows path identity goes through `rstxt_core::rootset` (`under` / `same` / `configured_path`) — the single layer that folds drive case and verbatim spellings (#275); never compare `Path` prefixes case-sensitively on Windows.
- `.gitattributes` is load-bearing: source stays LF, `vendor/** -text` protects cargo vendor checksums. Do not "fix" line endings in vendor; Windows checkouts use `core.autocrlf=false`.
- macOS has no CI this phase; don't delete or reorder `#[cfg(target_os = "macos")]` paths or `Info.plist` when changing Windows code.
- Frontend coupling: `.row` height in `frontend/src/styles.css` must equal `ROW_H = 32` at `frontend/src/table.ts:5` (change both together); ~25 DOM ids in `frontend/index.html` are referenced from TS — don't rename them.
- PDF fixtures: the deterministic generator stays at `scripts/generate-pdf-fixtures.py` — never move it beside its output in `fixtures/corpus/pdf/` (it would self-index and pollute its own search results). Any PDF extraction change must re-verify CJK against poppler `pdftotext`; unreadable CJK = stop, don't merge.
- Ticket close = work landed: never `gh issue close` before `git status --short` is empty (including untracked new files) **and** `git log main..HEAD --oneline` shows your commits **and** the CI run on the landing commit is **green** — watch the run and attribute any red by reading the failed job's log before assuming a batch regression; a failure that reproduces deterministically on CI is a finding to fix or ticket (see #141), never something to rerun away (retro #11). A session closed #37 with an unreported "gates green" while its whole implementation sat uncommitted in the worktree; the coordinator had to commit it after the fact. Batch #1 of 2026-11-01 closed while CI was still running and the run came back red (unrelated, but nobody had looked) — same lesson from the other side. **2026-12-09 修订：**CI 状态只如实记录，不再是关票前置（用户常驻令）；改动触及路径身份 / 文件写入守卫时，关票前先跑 `/code-review`。
- Manual verification items live in `docs/manual-test-checklist.md` (A merged / B in-dev / C deferred). **Trigger（retro #8）：任何需要 hands-on testing 的变更 → 该清单加 checkbox**（路径 + 触发词都在这一行内联，别再绕 AGENTS.md → 相对路径 → read 两跳），不要把待手测项埋进 issue 评论。 **例外（2026-12-09，#272 定案）：所有 UI 变更不再要求手测**——不加 checkbox、不以手测作为合并/关票前置，回归由用户报告后另开票修；非 UI 的不可逆/不可见变更（扫描、索引、数据迁移、注册表、全局热键）仍按上面的 trigger。

- Office fixtures (#26 E5 / #45): same rule — the generator is `scripts/generate-office-fixtures.py`, output in `fixtures/corpus/office/`. Never move the generator next to its output. `python3 scripts/generate-office-fixtures.py --verify` must stay green (byte-level determinism + CJK ground truth; the check count drifts — trust the script's own output, don't cache it). The docx baseline `docx/cjk_doc.txt` comes from macOS `textutil`, not from the generator: if you change the docx fixture text, re-run `--refresh-textutil` and commit the refreshed baseline. Any office extraction change must re-verify CJK against these fixtures; unreadable CJK = stop, don't merge.

## Agent skills

### Issue tracker

GitHub issues for `innerseacn/rsTxtSearcher`, managed via the `gh` CLI (proxy: see Network below). See `docs/agents/issue-tracker.md`.

- `gh issue edit` 只接受操作标志（`--body-file` / `--title` / `--add-assignee` / `--add-label` …），**不接受 `--json`**——`--json` 是 `gh issue view` 的（2026-10 retro #7）。
- 改 wayfinder map 正文前先校验；追加走单次读-合-写：`python3 scripts/wayfinder-map.py append --issue <map> --line "…"`（内部 read→merge→validate→write 一轮完成，retro #2/#6；`--dry-run` 先看结果）。单独校验：`python3 scripts/wayfinder-map.py validate --issue <n>`（或 `--file` / stdin），校验不过一律停写。

### Triage labels

Five canonical labels: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `GLOSSARY.md` + `docs/adr/` at the repo root (created lazily by `/domain-modeling`). See `docs/agents/domain.md`.

### Network

GitHub/境外网络不稳定: use the **ally-proxy** skill — SSH SOCKS5 tunnel (ports 10808–10818, `ally` host in `~/.ssh/config`); `gh`/HTTPS commands need `HTTPS_PROXY=socks5h://127.0.0.1:$PORT` env. `git` over SSH already tunnels via `ProxyJump ally`. rustup/npm/crates.io go direct first; retry via tunnel on failure. Never export proxy env for the whole session.

### Session dispatch guardrails (Orca 派单 · 2026-10 retro #1/#3/#4)

Scope rule (retro #3): **项目特定教训写本文件；跨项目教训才进全局 `~/.pi/agent/AGENTS.md`。** 下列教训原在全局 AGENTS.md，因全部来自本项目 2026-10 ticket-fleet 派单实测，移入此处。

- **发送前：空 prompt 机械校验（retro #1）**。任何 `orca worktree create --prompt …` / `orca terminal send --text …` 之前，任务书必须先过 `python3 scripts/check-prompt.py --file <任务书>`（或 `--text "…"`、stdin）。空串 / 去空白后 <10 字符一律拒绝：`--prompt ""` 会成功创建 worktree + 会话，但输入框是空的——会话安静冷启动、永远不跑、也不自报错（实测 20+ 条消息才发现）。
- **发送后：回读终端验证（retro #1）**。`accepted: true` 不是提交成功的证据（回执可能带 `provider: unsupported`）。每次发送后读一次终端：状态栏 context % 必须在 10 秒内开始增长、出现转轮/Thinking 才算回合在跑；没跑就补发一次 `--text "" --enter`（不带文本的纯回车）再验。长文本的 `--enter` 对 pi TUI 不可靠——文本会卡在输入框，症状：`0.0%/200k` 不动、无 Thinking/Working、启动帮助页挂着、输入尾部偶有残渣字符（如 `.cargo/`，无害）。
- **prompt 模板禁用 sed/shell 替换（retro #4，机械规则）**。所有 agent prompt 一律用 **python** 生成（`python3 - <<'PY'` heredoc 或独立脚本）；**禁止** `sed 's/{TITLE}/…/'`、`awk`、`${var}` 拼接等 shell 替换生成 prompt。固定句法原因：标题含 `/`（如「4 档时间+本地时区 / system 主题 CSS」）时 sed 报 `bad flag in substitute command: 's'` 并输出**空串**，`worktree create --agent pi --prompt ""` 照样成功 = silent failure。生成后仍须过 `scripts/check-prompt.py` 闸门。

- **会话状态探测（retro #9，标准诊断流程）**：优先结构化命令——`orca terminal show --terminal <h> --json`（元数据 + preview）与 `orca terminal wait --terminal <h> --for tui-idle --timeout-ms <ms> --json`（等 TUI 空闲；`--for exit` 等会话结束）。**没有 `orca terminal status` 这个子命令**（实测 `Unknown command: terminal status`，2026-10）；结构化结果拿不到时回退 `orca terminal read` + 读状态栏（context % 增长 = 回合在跑，见上一条）。
- **绝不删还挂着活终端的 worktree（retro #10，2026-10-22 事故）**。`orca worktree rm --worktree name:<x>` 会把该 worktree 上**已绑定终端的 PTY 一起杀掉**——实测：worker 终端（`orca terminal create --worktree name:t113-skeleton`）的 cwd 虽在主工作区、终端却仍绑定那个 worktree，删 worktree 直接让 worker `process_exited`、dispatch 变 `failed`，20 分钟的实现全丢在工作区（幸而已暂存）。规则：①**删 worktree 前先 `orca terminal list` 确认该 worktree 上没有活终端**（有就先 `orca terminal close`）；② 更根本的是**别信 `--worktree name:<x>` 的绑定**——起终端后必须用 `orca terminal read` 看 TUI 顶部的 `Running in <path>`，**cwd 不在预期 worktree 就立刻纠正**（`orca terminal create --worktree path:<绝对路径>`）；③ 发现 worker 在主工作区干活时，正确补救是**把主工作区切到任务分支**（`git switch -c <branch>`，带着暂存改动走）而不是删 worktree；④ 误杀后恢复顺序：先 `git commit` 快照未提交的实现 → `task-update --status failed --result "<原因>"` 结掉旧 task → `worker-release --dispatch <旧>` → 用**新 dispatch + 续做 brief**（写明「实现已在分支 X，先 `git log`/`git status` 复核再收尾」）重启。
