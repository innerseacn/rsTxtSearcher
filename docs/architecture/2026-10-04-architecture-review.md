# Architecture Review — 2026-10-04

> **Scope:** `rstxt-core` / `rstxt-parsers` / `rstxt-app` (Tauri IPC frontend excluded from this review)
> **Method:** hot-spot analysis of last 50 commits + GLOSSARY.md + ADRs
> **Trigger:** user request to surface deepening opportunities before the next feature wave
> **Full HTML report:** `/tmp/architecture-review-20261004-000303.html`

## TL;DR

| # | Candidate | Strength | Pain signal |
|---|---|---|---|
| 1 | **Parser Dispatch Consolidation** (`crates/parsers/src/lib.rs`) | **Strong** | #43/#44 merge produced 4 conflict hunks in this exact file; 3 public functions duplicate category-dispatch logic |
| 2 | **Search Module Split** (`crates/core/src/search.rs`, 1511 lines) | **Worth exploring** | Parser + Tantivy executor + ranker + row-bool post-filter all share one file |
| 3 | **IPC Command Registry** (`crates/app/src/ipc.rs`, 593 lines) | **Speculative** | Flat handler list is readable; pain is mild and future growth is bounded |

**Top recommendation = #1 Parser Dispatch Consolidation.** It has proven pain (recent merge conflicts), small scope, and high leverage for every future format addition (E4 shared helper, E5 eml, etc.).

---

## Candidate 1 — Parser Dispatch Consolidation (Strong)

### Files

- `crates/parsers/src/lib.rs` — `extract()` / `extract_bytes()` / `is_extractable()` (434 lines)
- `crates/parsers/src/pdf.rs`
- `crates/parsers/src/office.rs`
- `crates/parsers/src/sheet.rs`

### Problem

Three public functions duplicate category-dispatch logic. Every new format requires editing all three. The #43 (docx/pptx) and #44 (xlsx/xls) merge produced **4 conflict hunks** in `lib.rs` because both sides added arms to the same `match` block.

Current shape:

```rust
// lib.rs — 3 separate match statements over the same Category enum
pub fn extract(path: &Path) { match category_for_path(path) { ... } }
pub fn extract_bytes(bytes: &[u8], path: &Path) { match category_for_path(path) { ... } }
pub fn is_extractable(path: &Path) -> bool { match category_for_path(path) { ... } }
```

Adding E4 shared helper (zip + XML traversal) or E5 eml means touching all 3 functions again. The `is_extractable` comment is already stale after #43/#44 ("xlsx do not (no extractor yet, 票 #41)" — wrong now).

### Solution

Introduce an `ExtractorRegistry` keyed by `Category`. Each module registers its extractor once (lazy static or build-time table). The three public functions become thin wrappers:

```rust
pub struct ExtractorRegistry { ... }

impl ExtractorRegistry {
    fn register(mut self, cat: Category, ext: Box<dyn Extractor>) -> Self;
    pub fn extract(&self, path: &Path) -> Result<Extracted, ExtractError>;
    pub fn extract_bytes(&self, bytes: &[u8], path: &Path) -> Result<...>;
    pub fn is_extractable(&self, path: &Path) -> bool;
}

// Each module registers once (e.g., in a lazy_static or build_extractor_registry()):
registry.register(Category::Pdf, Box::new(PdfExtractor));
registry.register(Category::Sheet, Box::new(SheetExtractor));
registry.register(Category::Word, Box::new(OfficeExtractor::word()));
registry.register(Category::Slides, Box::new(OfficeExtractor::slides()));
```

### Benefits (locality / leverage / testability)

- **Locality:** dispatch logic lives in one place; adding a format = one registration site, not three match arms.
- **Leverage:** tests can register mock extractors without touching the file system.
- **Deletion test:** deleting the registry would scatter dispatch back to 3 places — yes, it concentrates complexity.

### Suggested ticket breakdown

| Sub-ticket | Scope | Done when |
|---|---|---|
| **T-arch-1a: Extractor trait + registry** | Define `trait Extractor { fn extract_file(...); fn extract_bytes(...); fn is_extractable(...); }` + `ExtractorRegistry` struct + `register()` builder | `registry.register(...)` compiles; 3 wrapper functions delegate to registry |
| **T-arch-1b: Migrate pdf/sheet/office** | Move each extractor behind the trait; register in one place | All existing tests pass (`cargo test --offline` 208+); no behavior change |
| **T-arch-1c: Cleanup stale comments + dead arms** | Remove "no extractor yet" comments from `lib.rs`, `pdf.rs`, `scan.rs`; delete `Unsupported` fallback paths that are now reachable | `grep "no extractor" crates/parsers` returns nothing; clippy 0 |

### ADR status

No ADR conflict. The existing ADRs (#0001 sort pushdown, #0002 data-dir rebuild) are orthogonal. If the team debates "static table vs. lazy_static vs. build-time macro," that's a bikeshed, not a tradeoff worth an ADR.

---

## Candidate 2 — Search Module Split (Worth exploring)

### Files

- `crates/core/src/search.rs` — 1511 lines
- `crates/core/src/query.rs` — query AST (already separate, good seam)

### Problem

Query parsing, query building, Tantivy search execution, result ranking, and row-level boolean post-filtering all share one file. Specific frictions:

- **Test isolation:** pure query-building tests must spin up a Tantivy index; ranking changes risk breaking parser tests.
- **Row-bool appended, not designed:** #46's row-level boolean logic was appended to `search.rs` instead of landing as a first-class seam (`line_satisfies_clauses`, `flatten_and_terms`, `is_row_level_and` mixed with Tantivy ranking code).
- **Cognitive load:** 1511 lines means understanding "how does a query become hits" requires reading the whole file.

### Solution

Split into three modules behind a thin facade:

```rust
// search.rs — thin facade (≤100 lines)
pub fn search(searcher: &Searcher, query_str: &str, opts: &SearchOptions) -> Result<SearchOut, SearchError> {
    let query = query_builder::build(query_str, opts.mode)?;
    let hits = exec::run(searcher, &query, opts)?;
    let verified = row_bool::verify(hits, opts)?;
    Ok(verified)
}
```

- `query_builder/` — parser + builder (pure functions, no Tantivy)
- `exec/` — searcher + ranker (needs Tantivy)
- `row_bool/` — post-filter (needs stored content, not Tantivy query)

### Benefits

- **Locality:** query-builder tests don't need a Tantivy index; row-bool tests don't need query parsing.
- **Leverage:** ranking can iterate without touching parser; parser can refactor without breaking search execution.
- **Deletion test:** deleting the facade would expose the three underlying modules — concentrates orchestration, not logic.

### Suggested ticket breakdown

| Sub-ticket | Scope | Done when |
|---|---|---|
| **T-arch-2a: Extract query_builder** | Move `build_query`, `compose_query`, `build_node`, `term_q`, `cut_precise/fuzzy` into `query_builder.rs` | All parser-only tests pass without Tantivy setup |
| **T-arch-2b: Extract exec** | Move `search()`, `rank()`, `doc_str/doc_i64`, `FileGroup` into `exec.rs` | Search e2e tests pass; ranking behavior unchanged |
| **T-arch-2c: Extract row_bool** | Move `is_row_level_and`, `flatten_and_terms`, `line_satisfies_*` into `row_bool.rs` | Row-bool tests pass in isolation; facade wires them back |

### Risks

- Tantivy lifetime plumbing (`Searcher` / `IndexReader`) may resist clean splitting — needs a grilling round on the `exec` module's interface.
- `export_terms` (#48) is a pure function that currently lives in `search.rs`; it should move to `query_builder`.

---

## Candidate 3 — IPC Command Registry (Speculative)

### Files

- `crates/app/src/ipc.rs` — 593 lines, 15+ command handlers

### Problem

Every Tauri IPC command is a free function in one file. State plumbing (`State<'_, AppState>`) is repeated. Adding a command = adding another function to a growing file. No seam for testing handlers in isolation.

### Solution

Introduce a command registry (trait or macro) that maps command names to handler structs. Each handler owns its request/response types and state access. The file becomes a wiring table, not an implementation dump.

### Why speculative

- The current flat structure is readable and the pain is mild.
- Future command growth is bounded (search, preview, config, status, failed files, data dir, pointer, relocate, restart — ~10 commands, not 50).
- Tauri's `State` wrapper makes pure-unit-testing handlers awkward regardless of structure; the win from a registry is marginal.

### Suggested ticket (if pursued later)

| Sub-ticket | Scope |
|---|---|
| **T-arch-3: Cmd trait + registry** | Define `trait Cmd { type Req; type Out; fn call(&AppState, Self::Req) -> Result<Self::Out, String>; }` + macro or table-driven registration; migrate 2-3 commands as proof-of-concept |

---

## Open questions (for grilling when user picks a candidate)

1. **Parser dispatch:** Static table (`lazy_static` / `once_cell`) or build-time function? The registry is constructed at startup — does the team want to pay the allocation cost once, or use a macro to generate a `match` at compile time?
2. **Search split:** `query_builder` should be pure, but `build_query` currently needs `tantivy::Schema` for field resolution. Can we separate schema-dependent field lookup from pure AST→Query conversion?
3. **IPC registry:** Is the goal testability (unit-test handlers without Tauri) or just organization? If testability, the `State<'_, AppState>` wrapper is the real blocker — does the team want to invest in Tauri test harness mocking?

---

## Next steps

1. **Open ticket for #1** (parser dispatch) — it has proven pain and a clear ticket breakdown above.
2. **Queue #2** for the next architecture pass after #1 lands (it's larger and needs more design care around Tantivy lifetimes).
3. **Defer #3** — revisit when IPC command count exceeds ~15 or testing pain becomes acute.
