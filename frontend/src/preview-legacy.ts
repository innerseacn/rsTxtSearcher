/**
 * Preview pane controller (temporary legacy implementation kept while the
 * search screen is migrated to Vue 3). It owns the preview-view dynamic DOM
 * and is wired by App.vue; the next migration batch moves it to Vue.
 */
import {
  configGet,
  configSet,
  openFile,
  preview,
  previewTable,
  revealDir,
} from "./ipc";
import {
  applyChunk,
  applyTableWindow,
  beginLoad,
  canLoad,
  endLoad,
  fail,
  headerRowOf,
  nextMatchTarget,
  openPreview,
  planLoad,
  prevMatchTarget,
  previewLines,
  setHeaderRow,
  supersede,
  wrapMatch,
  type PreviewRender,
  type PreviewSession,
} from "./preview-session";
import { getLang, t, type TKey } from "./i18n";
import {
  DIST_BUCKETS,
  bucketCounts,
  bucketOf,
  highlightHtml,
  phraseLines,
  phrasePairs,
  previewHits,
  previewUnitLines,
  previewUnits,
  type PreviewHit,
} from "./preview-tools";
import { state } from "./state";

function el<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error("missing #" + id);
  return node as T;
}

/** A line rendered with both highlight layers (票 #104): the outer query terms
 *  (`pv-hit`) and the in-preview find term (`pv-inner`); a run that both hit
 *  gets `pv-both`. The split is exact per character (see preview-tools.ts). */
function highlightLine(line: string, terms: string[]): string {
  return highlightHtml(line, terms, pvInnerTerm);
}

/** Extensions the table view lays out as a grid (票 #90); everything else
 *  opens straight in the text stream. */
const TABLE_EXTS = new Set(["csv", "tsv", "xlsx", "xls"]);

let pv: PreviewSession | null = null;
/** Index of the highlighted match among the pane's marks; -1 = none yet. */
let pvMatch = -1;
/** `state.terms` reference used for the last preview render (change = new results). */
let renderedTerms: string[] | null = null;
/** In-preview find term (票 #104 layer 2); empty = find off. */
let pvInnerTerm = "";
/** Index of the highlighted find match among `pvInnerMarks()`; -1 = none. */
let pvInnerMatch = -1;
/** Debounce handle for the find input. */
let pvFindTimer: number | undefined;
/** Language the preview chrome was last built with (drives the i18n refresh). */
let previewLang: string = getLang();
/** Which tool panel is open under the preview toolbar; null = none. */
type PreviewTool = "hits" | "dist" | "phrase";
let previewTool: PreviewTool | null = null;
/** Signature of the last tool-panel render — skips rebuilds on nav-only changes. */
let previewToolSig = "";
/** #293 A: signature of the last hit projection — skips O(units×terms) rescans. */
let previewI18nSig = "";
/** Hit-list buttons in render order, for the current-match ring. */
let previewHitButtons: HTMLButtonElement[] = [];
/** Cap the rendered hit / co-occurrence entries; every count stays whole. */
const PREVIEW_LIST_MAX = 200;
/** 自动换行 preference (票 #139): read once at boot from the config, flipped
 *  live by the preview toolbar toggle and written straight back through
 *  `config_set` (UI-only field — the backend saves without a restart). */
let previewWrapPref = true;
/** Serializes the configGet→configSet chain behind the toggle so two quick
 *  clicks can never interleave and leave a stale `preview_wrap` on disk. */
let previewWrapPersist: Promise<void> = Promise.resolve();

function pvBody(): HTMLElement | null {
  return document.getElementById("preview-body");
}

/** All outer `<mark class="pv-hit">`s of the loaded rows, in document order —
 *  the single hit set behind the `n/m` counter, the ⌃/⌄ walk, the hit list and
 *  the histogram (票 #89 C / #104). The find layer lives in `pvInnerMarks`. */
function pvMarks(): HTMLElement[] {
  const body = pvBody();
  return body ? Array.from(body.querySelectorAll<HTMLElement>("mark.pv-hit")) : [];
}

/** Find-layer marks (`mark.pv-inner`) — the domain of 预览内再搜索 (票 #104). */
function pvInnerMarks(): HTMLElement[] {
  const body = pvBody();
  return body ? Array.from(body.querySelectorAll<HTMLElement>("mark.pv-inner")) : [];
}

/** A mark's row line number plus its line text and the match offset inside it —
 *  shared by the hit list, the histogram and the co-occurrence jump. */
function markTextContext(
  mark: HTMLElement,
): { line: number; text: string; start: number; end: number } | null {
  const pl = mark.closest<HTMLElement>(".pl");
  if (pl) {
    const ln = pl.querySelector<HTMLElement>(".ln");
    const lt = pl.querySelector<HTMLElement>(".lt");
    if (!lt) return null;
    const range = document.createRange();
    range.selectNodeContents(lt);
    range.setEndBefore(mark);
    const start = range.toString().length;
    return {
      line: ln ? Number(ln.textContent) || 0 : 0,
      text: lt.textContent ?? "",
      start,
      end: start + (mark.textContent?.length ?? 0),
    };
  }
  const td = mark.closest<HTMLElement>("td");
  const tr = mark.closest<HTMLElement>("tr");
  if (!td || !tr) return null;
  const rn = tr.querySelector<HTMLElement>(".pv-rowno");
  const range = document.createRange();
  range.selectNodeContents(td);
  range.setEndBefore(mark);
  const start = range.toString().length;
  return {
    line: rn ? Number(rn.textContent) || 0 : 0,
    text: td.textContent ?? "",
    start,
    end: start + (mark.textContent?.length ?? 0),
  };
}

/** The hit projection, shared by the `n/m` counter, the hit list and the
 *  histogram. Pure: `previewUnits` derives the rendered units once and
 *  `preview-tools.ts` classifies their outer runs; the DOM here only scrolls /
 *  rings the matches (F3, `markCurrentMatch`). Table units stay per cell —
 *  never join(" "). */
function collectPreviewHits(): PreviewHit[] {
  const session = pv;
  if (!session) return [];
  const total = session.mode === "table" ? session.rows.length : session.rowCount;
  return previewHits(previewUnits(session), state.terms, pvInnerTerm, total);
}

/** Jumps to the first outer hit on `line` (co-occurrence rows are line-based). */
function pvJumpToLine(line: number): void {
  const marks = pvMarks();
  for (let i = 0; i < marks.length; i++) {
    const ctx = markTextContext(marks[i]);
    if (ctx && ctx.line === line) {
      pvShowMatch(i);
      return;
    }
  }
}

/** Loaded preview body as plain lines — text stream, or table rows joined.
 *  Rebuilt from the same `previewUnits` derivation the hit projection uses, so
 *  the phrase panel and the counter can never disagree on what a unit is. */
function previewToolLines(session: PreviewSession): string[] {
  return previewUnitLines(session);
}

function previewRowHtml(no: number, line: string): string {
  return `<div class="pl"><span class="ln">${no}</span><span class="lt">${highlightLine(line, state.terms)}</span></div>`;
}

/** #293 A: cached line split, keyed by session identity + text length + row count. */
let pvLinesCache: { session: PreviewSession; rowCount: number; textLen: number; lines: string[] } | null = null;

function previewLinesFor(session: PreviewSession): string[] {
  const c = pvLinesCache;
  if (c && c.session === session && c.rowCount === session.rowCount && c.textLen === session.text.length) {
    return c.lines;
  }
  const lines = previewLines(session.text);
  pvLinesCache = { session, rowCount: session.rowCount, textLen: session.text.length, lines };
  return lines;
}

/** Re-renders every row from `session.text`; keeps the scroll position. */
function renderPreviewRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const scrollTop = body.scrollTop;
  const scrollLeft = body.scrollLeft;
  const lines = previewLinesFor(session);
  body.innerHTML = lines.map((line, i) => previewRowHtml(i + 1, line)).join("");
  renderedTerms = state.terms;
  body.scrollTop = scrollTop;
  body.scrollLeft = scrollLeft;
  markCurrentMatch();
}

/** Appends `chunk` to the rendered rows: the previously-last row absorbs the
 *  chunk's head (it was an incomplete line) and every following line becomes a
 *  new numbered row — so line numbers stay continuous across chunks (#89 D).
 *  `oldCount` / `tail` come from the session transition (票 #148): the module
 *  already grew `rowCount`, so the old height and the previous last line are
 *  handed over instead of re-derived from the appended text. */
function extendPreviewRows(chunk: string, oldCount: number, tail: string): void {
  const body = pvBody();
  if (!body) return;
  const lines = previewLines(chunk);
  let html = "";
  if (oldCount === 0) {
    body.textContent = ""; // drop the 「加载中…」 placeholder with the first chunk
    html += previewRowHtml(1, lines[0]);
  } else {
    const lt = body.children[oldCount - 1]?.querySelector(".lt");
    if (lt) lt.innerHTML = highlightLine(tail + lines[0], state.terms);
  }
  const base = oldCount === 0 ? 1 : oldCount;
  for (let i = 1; i < lines.length; i++) {
    html += previewRowHtml(base + i, lines[i]);
  }
  if (html) body.insertAdjacentHTML("beforeend", html);
  renderedTerms = state.terms;
  markCurrentMatch();
}

/** One table cell: same term marking as text lines, so the `n/m` counter and
 *  the ⌃/⌄ walk keep working inside cells (#90). */
function tableCellHtml(cell: string): string {
  return `<td>${highlightLine(cell, state.terms)}</td>`;
}

/** One table row: sticky row number + cells, padded to `cols` with real
 *  (empty) cells so missing values never collapse the grid (#87/#90). The
 *  detected/overridden header row carries `pv-header` so its cells stick to
 *  the top while scrolling (票 #216). */
function tableRowHtml(no: number, cells: string[], cols: number, isHeader: boolean): string {
  let html = `<tr${isHeader ? ' class="pv-header"' : ""}><td class="pv-rowno">${no}</td>`;
  for (const cell of cells) html += tableCellHtml(cell);
  for (let i = cells.length; i < cols; i++) html += `<td class="pv-pad"></td>`;
  return html + "</tr>";
}

/** Keeps the "表头=第 N 行" control in step with the active sheet's effective
 *  row (票 #216); don't overwrite the field while the user is typing in it. */
function syncHeaderRowControl(session: PreviewSession, force = false): void {
  const input = document.getElementById("preview-header-row");
  if (!(input instanceof HTMLInputElement)) return;
  input.max = String(Math.max(1, session.rows.length));
  if (force || document.activeElement !== input) input.value = String(headerRowOf(session) + 1);
}

/** Re-renders every table row from `session.rows`; keeps the scroll position. */
function renderTableRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const scrollTop = body.scrollTop;
  const scrollLeft = body.scrollLeft;
  const header = headerRowOf(session);
  const html = session.rows
    .map((cells, i) => tableRowHtml(i + 1, cells, session.cols, i === header))
    .join("");
  body.innerHTML = `<table class="pv-table"><tbody>${html}</tbody></table>`;
  renderedTerms = state.terms;
  body.scrollTop = scrollTop;
  body.scrollLeft = scrollLeft;
  markCurrentMatch();
  syncHeaderRowControl(session);
}

/** #293 A: terms changed but the row structure did not — rewrite only each
 *  text line's highlight span instead of rebuilding the whole pane. Falls back
 *  to a full render when the row count drifted. */
function rehighlightPreviewRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const lines = previewLinesFor(session);
  if (body.children.length !== lines.length) {
    renderPreviewRows(session);
    return;
  }
  const terms = state.terms;
  for (let i = 0; i < lines.length; i++) {
    const row = body.children[i] as HTMLElement | undefined;
    const lt = row?.children[1] as HTMLElement | undefined;
    if (lt) lt.innerHTML = highlightLine(lines[i], terms);
  }
  renderedTerms = terms;
  markCurrentMatch();
}

/** #293 A: table-mode counterpart — rewrite each data cell's highlight, keep
 *  the grid. Falls back to a full render when the row/column shape drifted. */
function rehighlightTableRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const table = body.querySelector<HTMLTableElement>(".pv-table");
  const tbody = table?.tBodies[0];
  if (!tbody || tbody.rows.length !== session.rows.length) {
    renderTableRows(session);
    return;
  }
  const terms = state.terms;
  for (let i = 0; i < session.rows.length; i++) {
    const cells = session.rows[i];
    const tr = tbody.rows[i];
    for (let j = 0; j < cells.length; j++) {
      const td = tr.cells[j + 1];
      if (td) td.innerHTML = highlightLine(cells[j], terms);
    }
  }
  renderedTerms = terms;
  markCurrentMatch();
  syncHeaderRowControl(session);
}

/** Appends a window of rows; widens earlier rows when this window is wider.
 *  `from` (rows before this window) and `widened` come from the session
 *  transition (票 #148) — the module already merged the rows and `cols`. */
function extendTableRows(
  session: PreviewSession,
  fresh: string[][],
  from: number,
  widened: boolean,
): void {
  const body = pvBody();
  if (!body) return;
  let tbody = body.querySelector<HTMLElement>(".pv-table tbody");
  if (!tbody) {
    body.innerHTML = `<table class="pv-table"><tbody></tbody></table>`;
    tbody = body.querySelector<HTMLElement>(".pv-table tbody");
  }
  if (!tbody) return;
  let html = "";
  const header = headerRowOf(session);
  fresh.forEach((cells, i) => {
    html += tableRowHtml(from + i + 1, cells, session.cols, from + i === header);
  });
  tbody.insertAdjacentHTML("beforeend", html);
  if (widened) {
    // A later window revealed wider rows: every earlier row gains placeholder
    // cells so all rows keep the same column count.
    const need = 1 + session.cols;
    for (const tr of Array.from(tbody.children)) {
      for (let pad = tr.children.length; pad < need; pad++) {
        tr.insertAdjacentHTML("beforeend", `<td class="pv-pad"></td>`);
      }
    }
  }
  renderedTerms = state.terms;
  markCurrentMatch();
  syncHeaderRowControl(session);
}

/** Applies the tool-row header override (票 #216): value is the 1-based row
 *  number, the session stores a 0-based index. A full re-render keeps the
 *  scroll offset, so setting the header never jumps the view. */
function applyHeaderRow(value: number): void {
  const session = pv;
  if (!session || session.mode !== "table") return;
  setHeaderRow(session, value - 1);
  if (session.rows.length > 0) renderTableRows(session);
  // the typed value may have been clamped — show the effective row even while
  // the field is still focused (Enter path).
  syncHeaderRowControl(session, true);
}

/** Re-applies the current-match class after rows were (re)rendered. */
function markCurrentMatch(): void {
  const marks = pvMarks();
  if (pvMatch >= marks.length) pvMatch = marks.length - 1;
  marks.forEach((m, i) => m.classList.toggle("pv-current", i === pvMatch));
  const inner = pvInnerMarks();
  if (pvInnerMatch >= inner.length) pvInnerMatch = inner.length - 1;
  inner.forEach((m, i) => m.classList.toggle("pv-inner-current", i === pvInnerMatch));
  renderPreviewNav();
}

/** Highlights match #idx (0-based) and scrolls it to the middle of the pane. */
function pvShowMatch(idx: number): void {
  const marks = pvMarks();
  if (marks.length === 0) {
    pvMatch = -1;
    renderPreviewNav();
    return;
  }
  pvMatch = Math.min(Math.max(idx, 0), marks.length - 1);
  marks.forEach((m, i) => m.classList.toggle("pv-current", i === pvMatch));
  marks[pvMatch].scrollIntoView({ block: "center", inline: "nearest" });
  renderPreviewNav();
}

function renderPreviewNav(): void {
  const hits = collectPreviewHits();
  const count = document.getElementById("preview-nav-count");
  if (count) {
    const total = hits.length;
    const cur = pvMatch >= 0 && pvMatch < total ? pvMatch + 1 : 0;
    count.textContent = `${cur}/${total}`;
  }
  renderPreviewFindNav();
  refreshPreviewTool(hits);
}

function renderPreviewFindNav(): void {
  const count = document.getElementById("preview-find-count");
  if (!count) return;
  const total = pvInnerMarks().length;
  const cur = pvInnerMatch >= 0 && pvInnerMatch < total ? pvInnerMatch + 1 : 0;
  count.textContent = `${cur}/${total}`;
}

/** Applies a new find term: re-renders rows so the `pv-inner` marks appear or
 *  disappear, then jumps to the first one. */
function applyInnerTerm(term: string): void {
  if (term === pvInnerTerm) return;
  pvInnerTerm = term;
  pvInnerMatch = -1;
  previewToolSig = "";
  const session = pv;
  if (!session) return;
  if (session.mode === "table") {
    if (session.rows.length > 0) renderTableRows(session);
  } else if (session.text !== "") {
    renderPreviewRows(session);
  }
  if (pvInnerMarks().length > 0) pvShowInnerMatch(0);
  else renderPreviewFindNav();
}

function pvShowInnerMatch(idx: number): void {
  const marks = pvInnerMarks();
  if (marks.length === 0) {
    pvInnerMatch = -1;
    renderPreviewFindNav();
    return;
  }
  pvInnerMatch = Math.min(Math.max(idx, 0), marks.length - 1);
  marks.forEach((m, i) => m.classList.toggle("pv-inner-current", i === pvInnerMatch));
  marks[pvInnerMatch].scrollIntoView({ block: "center", inline: "nearest" });
  renderPreviewFindNav();
}

function pvInnerPrev(): void {
  const marks = pvInnerMarks();
  if (marks.length === 0) return;
  pvShowInnerMatch(pvInnerMatch <= 0 ? marks.length - 1 : pvInnerMatch - 1);
}

/** Next find match, growing the loaded text first when the current one is the
 *  last loaded — parity with the outer ⌄ walk (#89 C). */
async function pvInnerNext(): Promise<void> {
  const session = pv;
  if (!session) return;
  let marks = pvInnerMarks();
  const next = pvInnerMatch < 0 ? 0 : pvInnerMatch + 1;
  while (next >= marks.length && canLoad(session)) {
    await pvLoadMore(session);
    marks = pvInnerMarks();
  }
  if (marks.length === 0) return;
  pvShowInnerMatch(next >= marks.length ? 0 : next);
}

function toolNote(text: string): HTMLElement {
  const div = document.createElement("div");
  div.className = "tool-note";
  div.textContent = text;
  return div;
}

/** Rebuilds (or, when nothing changed, just re-rings) the open tool panel. The
 *  signature folds in the hit count and terms, so chunk loads and language
 *  switches rebuild while plain ⌃/⌄ navigation only moves the ring. */
function refreshPreviewTool(hits: PreviewHit[]): void {
  const panel = document.getElementById("preview-tool-panel");
  if (!panel) return;
  const hitCount = hits.length;
  const tabs = document.querySelector(".preview-tool-tabs");
  if (tabs) {
    tabs.querySelectorAll<HTMLButtonElement>("[data-tool]").forEach((b) => {
      const tool = b.dataset.tool as PreviewTool;
      b.classList.toggle("active", previewTool === tool);
      if (tool === "hits") b.textContent = t("previewToolHits", { n: hitCount });
      else b.textContent = t(tool === "dist" ? "previewToolDist" : "previewToolPhrase");
    });
  }
  if (previewTool === null) {
    panel.hidden = true;
    panel.textContent = "";
    previewToolSig = "";
    previewHitButtons = [];
    return;
  }
  const sig = [
    pv?.path ?? "",
    hitCount,
    previewTool,
    pvInnerTerm,
    state.terms.join("\u0001"),
    pv?.eof ? "e" : "",
    pv?.mode ?? "",
  ].join("|");
  if (sig === previewToolSig) {
    syncPreviewHitRing();
    return;
  }
  previewToolSig = sig;
  panel.hidden = false;
  panel.textContent = "";
  if (previewTool === "hits") renderHitsPanel(panel, hits);
  else if (previewTool === "dist") renderDistPanel(panel, hits);
  else renderPhrasePanel(panel);
  syncPreviewHitRing();
}

function syncPreviewHitRing(): void {
  previewHitButtons.forEach((btn, i) => btn.classList.toggle("current", i === pvMatch));
}

function renderHitsPanel(panel: HTMLElement, hits: PreviewHit[]): void {
  previewHitButtons = [];
  if (hits.length === 0) {
    panel.appendChild(toolNote(t("previewToolsNoHits")));
    return;
  }
  const list = document.createElement("div");
  list.className = "tool-list";
  const shown = Math.min(hits.length, PREVIEW_LIST_MAX);
  for (let i = 0; i < shown; i++) {
    const h = hits[i];
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "tool-row";
    const ln = document.createElement("span");
    ln.className = "th-line";
    ln.textContent = t("previewToolsLine", { n: h.line });
    const sn = document.createElement("span");
    sn.className = "th-snip";
    sn.innerHTML = highlightHtml(h.snippet, state.terms, pvInnerTerm);
    btn.append(ln, sn);
    btn.addEventListener("click", () => pvShowMatch(h.index));
    list.appendChild(btn);
    previewHitButtons.push(btn);
  }
  panel.appendChild(list);
  if (hits.length > shown) panel.appendChild(toolNote(t("previewToolsMore", { n: hits.length - shown })));
  if (pv && !pv.eof) panel.appendChild(toolNote(t("previewToolsPartial")));
}

function renderDistPanel(panel: HTMLElement, hits: PreviewHit[]): void {
  if (hits.length === 0) {
    panel.appendChild(toolNote(t("previewToolsNoHits")));
    return;
  }
  const counts = bucketCounts(
    hits.map((h) => h.ratio),
    DIST_BUCKETS,
  );
  const peak = Math.max(...counts, 1);
  panel.appendChild(toolNote(t("previewToolsDistSummary", { n: hits.length })));
  const hist = document.createElement("div");
  hist.className = "tool-hist";
  const bars = document.createElement("div");
  bars.className = "hist-bars";
  for (let b = 0; b < DIST_BUCKETS; b++) {
    const col = document.createElement("button");
    col.type = "button";
    col.className = "hist-col";
    col.disabled = counts[b] === 0;
    const from = Math.round((b * 100) / DIST_BUCKETS);
    const to = Math.round(((b + 1) * 100) / DIST_BUCKETS);
    col.title = t("previewToolsBucket", { from, to, n: counts[b] });
    const val = document.createElement("span");
    val.className = "hist-n";
    val.textContent = counts[b] > 0 ? String(counts[b]) : "";
    const bar = document.createElement("span");
    bar.className = "hist-bar";
    bar.style.height = `${Math.max(counts[b] > 0 ? 6 : 0, Math.round((counts[b] / peak) * 100))}%`;
    col.append(val, bar);
    const first = hits.find((h) => bucketOf(h.ratio, DIST_BUCKETS) === b);
    col.addEventListener("click", () => {
      if (first) pvShowMatch(first.index);
    });
    bars.appendChild(col);
  }
  hist.appendChild(bars);
  panel.appendChild(hist);
  if (pv && !pv.eof) panel.appendChild(toolNote(t("previewToolsPartial")));
}

function renderPhrasePanel(panel: HTMLElement): void {
  const session = pv;
  if (!session) return;
  if (state.terms.length < 2) {
    panel.appendChild(toolNote(t("previewToolsPhraseSingle")));
    return;
  }
  const rows = phraseLines(previewToolLines(session), state.terms);
  if (rows.length === 0) {
    panel.appendChild(toolNote(t("previewToolsPhraseNone")));
    return;
  }
  const pairs = phrasePairs(rows);
  const summary = t("previewToolsPhraseSummary", { n: rows.length });
  panel.appendChild(
    toolNote(pairs.length > 0 ? `${summary} · ${pairs.map((p) => `${p.pair} ×${p.n}`).join("、")}` : summary),
  );
  const list = document.createElement("div");
  list.className = "tool-list";
  const shown = Math.min(rows.length, PREVIEW_LIST_MAX);
  for (let i = 0; i < shown; i++) {
    const row = rows[i];
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "tool-row tool-phrase";
    const ln = document.createElement("span");
    ln.className = "th-line";
    ln.textContent = t("previewToolsLine", { n: row.line });
    const tm = document.createElement("span");
    tm.className = "th-terms";
    tm.textContent = row.terms.join(" + ");
    btn.append(ln, tm);
    btn.addEventListener("click", () => pvJumpToLine(row.line));
    list.appendChild(btn);
  }
  panel.appendChild(list);
  if (rows.length > shown) panel.appendChild(toolNote(t("previewToolsMore", { n: rows.length - shown })));
  if (!session.eof) panel.appendChild(toolNote(t("previewToolsPartial")));
}

/** Installs the second toolbar row: in-preview find + the three tool tabs,
 *  plus the table-only "表头=第 N 行" override (票 #216). */
function buildPreviewTools(view: "text" | "table"): HTMLElement {
  const tools = document.createElement("div");
  tools.className = "preview-tools";

  const find = document.createElement("input");
  find.id = "preview-find";
  find.type = "text";
  find.autocomplete = "off";
  find.spellcheck = false;
  find.value = pvInnerTerm;
  find.placeholder = t("previewFindPlaceholder");
  find.setAttribute("aria-label", t("previewFindPlaceholder"));
  find.addEventListener("input", () => {
    window.clearTimeout(pvFindTimer);
    const value = find.value;
    pvFindTimer = window.setTimeout(() => applyInnerTerm(value.trim()), 180);
  });
  find.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      window.clearTimeout(pvFindTimer);
      applyInnerTerm(find.value.trim());
      if (e.shiftKey) pvInnerPrev();
      else void pvInnerNext();
    } else if (e.key === "Escape") {
      find.value = "";
      applyInnerTerm("");
    }
  });

  const prev = document.createElement("button");
  prev.id = "preview-find-prev";
  prev.type = "button";
  prev.textContent = "⌃";
  prev.title = t("previewFindPrev");
  prev.setAttribute("aria-label", t("previewFindPrev"));
  prev.addEventListener("click", () => pvInnerPrev());

  const count = document.createElement("span");
  count.id = "preview-find-count";
  count.textContent = "0/0";

  const next = document.createElement("button");
  next.id = "preview-find-next";
  next.type = "button";
  next.textContent = "⌄";
  next.title = t("previewFindNext");
  next.setAttribute("aria-label", t("previewFindNext"));
  next.addEventListener("click", () => void pvInnerNext());

  const clear = document.createElement("button");
  clear.id = "preview-find-clear";
  clear.type = "button";
  clear.textContent = "✕";
  clear.title = t("previewFindClear");
  clear.setAttribute("aria-label", t("previewFindClear"));
  clear.addEventListener("click", () => {
    find.value = "";
    applyInnerTerm("");
  });

  const tabs = document.createElement("div");
  tabs.className = "preview-tool-tabs";
  const mkTab = (tool: PreviewTool, key: TKey): void => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.dataset.tool = tool;
    btn.textContent = t(key, { n: 0 });
    btn.addEventListener("click", () => {
      previewTool = previewTool === tool ? null : tool;
      previewToolSig = "";
      refreshPreviewTool(collectPreviewHits());
    });
    tabs.appendChild(btn);
  };
  mkTab("hits", "previewToolHits");
  mkTab("dist", "previewToolDist");
  mkTab("phrase", "previewToolPhrase");

  // 表头行覆盖（票 #216）：只在表格模式出现，会话内有效（不写 config）。
  const headerWrap = document.createElement("label");
  headerWrap.id = "preview-header-row-wrap";
  headerWrap.className = "preview-header-row";
  headerWrap.hidden = view !== "table";
  headerWrap.title = t("previewHeaderRowTitle");
  const headerLabel = document.createElement("span");
  headerLabel.id = "preview-header-row-label";
  headerLabel.textContent = t("previewHeaderRow");
  const headerInput = document.createElement("input");
  headerInput.id = "preview-header-row";
  headerInput.type = "number";
  headerInput.min = "1";
  headerInput.max = "1";
  headerInput.step = "1";
  headerInput.value = "1";
  headerInput.setAttribute("aria-label", t("previewHeaderRowTitle"));
  headerInput.addEventListener("change", () => applyHeaderRow(Number(headerInput.value)));
  headerInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      applyHeaderRow(Number(headerInput.value));
    }
  });
  headerWrap.append(headerLabel, headerInput);

  tools.append(find, prev, count, next, clear, headerWrap, tabs);
  return tools;
}

/** Button label of the wrap toggle (票 #139): the text names the action the
 *  click performs, so a plain two-state button needs no extra state marker. */
/** Syncs the toolbar wrap switch's visual/aria state with `previewWrapPref`. */
function syncPreviewWrapButton(): void {
  const btn = document.getElementById("preview-wrap");
  if (!btn) return;
  btn.classList.toggle("on", previewWrapPref);
  btn.setAttribute("aria-checked", String(previewWrapPref));
}

/** Writes the wrap preference back through the settings config path (票 #139):
 *  `config_set` persists and — because `preview_wrap` is not scan-relevant —
 *  never restarts the service. The chain is serialized so rapid clicks can't
 *  interleave two read-modify-write rounds on a stale config. */
function persistPreviewWrap(): void {
  previewWrapPersist = previewWrapPersist
    .then(async () => {
      const cfg = await configGet();
      cfg.preview_wrap = previewWrapPref;
      await configSet(cfg);
    })
    .catch((e) => console.error("preview wrap persist failed", e));
}

/** 自动换行 toggle (票 #139): flips the `pv-wrap` class on the live preview
 *  body — no DOM rebuild, no animation. Wrapping changes every row's height
 *  while row identity is unchanged, so the vertical position is restored on
 *  the first visible row as an anchor; the horizontal offset is dropped
 *  (wrap mode has no horizontal runway) instead of restored. */
function togglePreviewWrap(): void {
  const body = pvBody();
  if (!body || !pv || pv.mode !== "text") return;
  const bodyTop = body.getBoundingClientRect().top;
  let anchor: HTMLElement | null = null;
  for (const pl of Array.from(body.querySelectorAll<HTMLElement>(".pl"))) {
    if (pl.getBoundingClientRect().bottom > bodyTop) {
      anchor = pl;
      break;
    }
  }
  previewWrapPref = !previewWrapPref;
  body.classList.toggle("pv-wrap", previewWrapPref);
  syncPreviewWrapButton();
  body.scrollLeft = 0;
  if (anchor) body.scrollTop += anchor.getBoundingClientRect().top - bodyTop;
  persistPreviewWrap();
}

/** Re-applies the preview chrome's zh/en strings on the live pane, rebuilding
 *  the tool panel only when the language actually changed (票 #104 i18n). */
export function applyPreviewI18n(): void {
  if (!pvBody()) return;
  const setTitle = (id: string, key: TKey): void => {
    const node = document.getElementById(id);
    if (!node) return;
    node.title = t(key);
    node.setAttribute("aria-label", t(key));
  };
  setTitle("preview-nav-prev", "previewNavPrev");
  setTitle("preview-nav-next", "previewNavNext");
  setTitle("preview-find-prev", "previewFindPrev");
  setTitle("preview-find-next", "previewFindNext");
  setTitle("preview-find-clear", "previewFindClear");
  setTitle("preview-header-row", "previewHeaderRowTitle");
  const headerLabel = document.getElementById("preview-header-row-label");
  if (headerLabel) headerLabel.textContent = t("previewHeaderRow");
  const find = document.getElementById("preview-find");
  if (find instanceof HTMLInputElement) {
    find.placeholder = t("previewFindPlaceholder");
    find.setAttribute("aria-label", t("previewFindPlaceholder"));
  }
  const open = document.getElementById("preview-open");
  if (open) open.textContent = t("openFile");
  const dir = document.getElementById("preview-dir");
  if (dir) dir.textContent = t("openDir");
  const modeTable = document.getElementById("preview-mode-table");
  if (modeTable) modeTable.textContent = t("previewModeTable");
  const modeText = document.getElementById("preview-mode-text");
  if (modeText) modeText.textContent = t("previewModeText");
  syncPreviewWrapButton();
  if (pv) updatePreviewSourceNote(pv);
  const lang = getLang();
  if (lang !== previewLang) {
    previewLang = lang;
    previewToolSig = "";
  }
  // #293 A: the hit projection is O(units×terms); only recompute when the
  // language, terms or loaded preview content actually changed.
  const sig = [
    lang,
    state.terms.join("\u0001"),
    pv?.path ?? "",
    pv?.eof ? "e" : "",
    pv?.mode ?? "",
    pv?.rowCount ?? 0,
    pv?.rows.length ?? 0,
  ].join("|");
  if (sig === previewI18nSig) return;
  previewI18nSig = sig;
  refreshPreviewTool(collectPreviewHits());
}

/** Source label on top of the pane (#89 A): disk needs none; extract carries
 *  the format's own note; snapshot says why the index copy is on screen. */
function updatePreviewSourceNote(session: PreviewSession): void {
  const note = document.getElementById("preview-source-note");
  if (!note) return;
  if (session.source !== "snapshot") {
    note.hidden = true;
    return;
  }
  note.textContent =
    session.reason === "non_utf8" ? t("previewSourceNonUtf8") : t("previewSourceUnavailable");
  note.hidden = false;
}

/** Applies one transition's DOM work (票 #148: the module owns every state
 *  decision, this only paints). Returns true when new rows arrived. */
function applyPreviewTransition(session: PreviewSession, render: PreviewRender): boolean {
  switch (render.kind) {
    case "append-text":
      extendPreviewRows(render.chunk, render.oldCount, render.tail);
      return true;
    case "replace-text":
      updatePreviewSourceNote(session);
      pvMatch = -1;
      renderPreviewRows(session);
      return true;
    case "eof-text":
      updatePreviewSourceNote(session);
      return false;
    case "append-table":
      updatePreviewSourceNote(session);
      extendTableRows(session, render.rows, render.from, render.widened);
      return true;
    case "empty-table":
      updatePreviewSourceNote(session);
      if (session.rows.length === 0) {
        const body = pvBody();
        if (body) body.textContent = t("previewEmpty");
      }
      renderPreviewNav();
      return false;
    case "none":
      return false;
  }
}

/** Runs one read for `session`: the session module decides whether a read may
 *  start and what to ask for, this only performs the IPC call and the render.
 *  Returns false when nothing new arrived (idle, eof, failure, superseded). */
async function pvLoadMore(session: PreviewSession): Promise<boolean> {
  const req = planLoad(session);
  if (req.kind === "idle") return false;
  beginLoad(session);
  try {
    const transition =
      req.kind === "table"
        ? applyTableWindow(session, await previewTable(session.path, req.row))
        : applyChunk(session, await preview(session.path, req.offset));
    return applyPreviewTransition(session, transition.render);
  } catch (e) {
    fail(session, e);
    return false;
  } finally {
    endLoad(session);
  }
}

function pvPrevMatch(): void {
  const marks = pvMarks();
  if (marks.length === 0) return;
  pvShowMatch(prevMatchTarget(pvMatch, marks.length));
}

/** Next match: when the current one is the last loaded, continues the file
 *  first (#89 C); wraps to the first after eof, like the counter reset. */
async function pvNextMatch(): Promise<void> {
  const session = pv;
  if (!session) return;
  const next = nextMatchTarget(pvMatch);
  let marks = pvMarks();
  while (next >= marks.length && canLoad(session)) {
    await pvLoadMore(session);
    marks = pvMarks();
  }
  if (marks.length === 0) return;
  pvShowMatch(wrapMatch(next, marks.length));
}

/** Open-preview auto-locate (#89 C): keep reading until the first match shows
 *  up or the file ends; no match at all → stay at the top. */
async function pvLocateFirstMatch(session: PreviewSession): Promise<void> {
  let marks = pvMarks();
  while (marks.length === 0 && canLoad(session)) {
    await pvLoadMore(session);
    marks = pvMarks();
  }
  if (session.superseded) return;
  if (marks.length > 0) pvShowMatch(0);
  else renderPreviewNav();
}

/** Re-highlight the open preview when a new search response carries new terms;
 *  the highlight restarts at the first loaded hit. */
export function refreshPreviewHighlight(): void {
  if (!pv || renderedTerms === state.terms) return;
  if (pv.mode === "table") {
    if (pv.rows.length === 0) return;
    pvMatch = -1;
    rehighlightTableRows(pv);
  } else {
    if (pv.text === "") return;
    pvMatch = -1;
    rehighlightPreviewRows(pv);
  }
  if (pvMarks().length > 0) pvShowMatch(0);
  else renderPreviewNav();
}

export async function showPreview(path: string, ext: string, mode?: "text" | "table"): Promise<void> {
  // a new preview takes over; marking the old session superseded drops any
  // in-flight response from it (票 #148)
  if (pv) supersede(pv);
  pv = null;
  pvMatch = -1;
  renderedTerms = null;
  pvInnerTerm = "";
  pvInnerMatch = -1;
  window.clearTimeout(pvFindTimer);
  previewTool = null;
  previewToolSig = "";
  previewI18nSig = "";
  pvLinesCache = null;
  previewHitButtons = [];
  const canTable = TABLE_EXTS.has(ext.toLowerCase());
  const view: "text" | "table" = mode ?? (canTable ? "table" : "text");
  const pane = el("preview-view");
  document.getElementById("preview-actions")?.remove();
  document.getElementById("preview-tool-panel")?.remove();
  document.getElementById("preview-body")?.remove();
  const hint = document.getElementById("preview-empty");
  if (hint) hint.hidden = true;

  const actions = document.createElement("div");
  actions.id = "preview-actions";
  const top = document.createElement("div");
  top.className = "preview-top";
  const meta = document.createElement("div");
  meta.className = "preview-meta";
  const nameEl = document.createElement("strong");
  nameEl.id = "preview-name";
  nameEl.title = path;
  nameEl.textContent = path.split("/").pop() || path;
  meta.appendChild(nameEl);

  // #268 定案 A：目录与两条说明占满按钮下方的整行，作为 .preview-top 的兄弟
  // 节点构建（窄屏的 .preview-top{flex-wrap:wrap} 因此只作用于第一行按钮组）。
  const pathEl = document.createElement("span");
  pathEl.id = "preview-path";
  pathEl.title = path;
  pathEl.textContent = path;
  const secondRow: HTMLElement[] = [pathEl];
  if (ext === "pdf") {
    const note = document.createElement("span");
    note.id = "preview-text-note";
    note.className = "preview-note";
    note.textContent = t("pdfTextLayerNote");
    secondRow.push(note);
  }
  const sourceNote = document.createElement("span");
  sourceNote.id = "preview-source-note";
  sourceNote.className = "preview-note";
  sourceNote.hidden = true;
  secondRow.push(sourceNote);

  // hit navigation (票 #89 C): ⌃ / n/m / ⌄ — F3 and Shift+F3 mirror the buttons.
  const nav = document.createElement("div");
  nav.className = "preview-nav";
  const prevBtn = document.createElement("button");
  prevBtn.id = "preview-nav-prev";
  prevBtn.type = "button";
  prevBtn.textContent = "⌃";
  prevBtn.title = t("previewNavPrev");
  prevBtn.setAttribute("aria-label", t("previewNavPrev"));
  prevBtn.addEventListener("click", () => pvPrevMatch());
  const countEl = document.createElement("span");
  countEl.id = "preview-nav-count";
  countEl.textContent = "0/0";
  const nextBtn = document.createElement("button");
  nextBtn.id = "preview-nav-next";
  nextBtn.type = "button";
  nextBtn.textContent = "⌄";
  nextBtn.title = t("previewNavNext");
  nextBtn.setAttribute("aria-label", t("previewNavNext"));
  nextBtn.addEventListener("click", () => void pvNextMatch());
  nav.append(prevBtn, countEl, nextBtn);

  const report = document.createElement("span");
  report.id = "preview-action-err";
  const openBtn = document.createElement("button");
  openBtn.id = "preview-open";
  openBtn.type = "button";
  openBtn.textContent = t("openFile");
  openBtn.addEventListener("click", () => {
    openFile(path).catch((e) => {
      report.textContent = t("openFailed") + JSON.stringify(e);
    });
  });
  const dirBtn = document.createElement("button");
  dirBtn.id = "preview-dir";
  dirBtn.type = "button";
  dirBtn.textContent = t("openDir");
  dirBtn.addEventListener("click", () => {
    revealDir(path).catch((e) => {
      report.textContent = t("revealFailed") + JSON.stringify(e);
    });
  });
  const btns = document.createElement("div");
  btns.className = "preview-btns";
  // 自动换行 toggle (票 #139): text mode only — the table grid keeps its own
  // `white-space: pre` cells, so the button is simply absent there.
  if (view === "text") {
    const wrapBtn = document.createElement("button");
    wrapBtn.id = "preview-wrap";
    wrapBtn.type = "button";
    wrapBtn.className = "switch";
    wrapBtn.setAttribute("role", "switch");
    wrapBtn.setAttribute("aria-checked", String(previewWrapPref));
    wrapBtn.innerHTML =
      `<span class="switch-track"><span class="switch-knob"></span></span>` +
      `<span class="switch-label">${t("previewWrap")}</span>`;
    if (previewWrapPref) wrapBtn.classList.add("on");
    wrapBtn.addEventListener("click", togglePreviewWrap);
    btns.append(wrapBtn);
  }
  btns.append(openBtn, dirBtn);

  // 表格/原文 toggle (票 #90): sheet formats open as a grid by default; the
  // text view stays the chunked stream ("原文"), extract-backed for xlsx/xls.
  let viewToggle: HTMLElement | null = null;
  if (canTable) {
    viewToggle = document.createElement("div");
    viewToggle.className = "preview-modes";
    const mkBtn = (m: "table" | "text", key: TKey): void => {
      const btn = document.createElement("button");
      btn.id = m === "table" ? "preview-mode-table" : "preview-mode-text";
      btn.type = "button";
      btn.textContent = t(key);
      btn.classList.toggle("active", view === m);
      btn.addEventListener("click", () => {
        if (view !== m) void showPreview(path, ext, m);
      });
      viewToggle?.appendChild(btn);
    };
    mkBtn("table", "previewModeTable");
    mkBtn("text", "previewModeText");
  }
  top.append(meta, ...(viewToggle ? [viewToggle] : []), nav, btns);
  actions.append(top, ...secondRow, buildPreviewTools(view), report);
  pane.appendChild(actions);

  const toolPanel = document.createElement("div");
  toolPanel.id = "preview-tool-panel";
  toolPanel.hidden = true;
  pane.appendChild(toolPanel);

  const body = document.createElement("div");
  body.id = "preview-body";
  if (view === "text" && previewWrapPref) body.classList.add("pv-wrap");
  body.textContent = t("loading");
  pane.appendChild(body);

  const session = openPreview(path, view);
  pv = session;
  // bottom of the pane = keep reading (#89 D); fires again as the text grows.
  body.addEventListener("scroll", () => {
    if (session.superseded) return;
    if (body.scrollTop + body.clientHeight >= body.scrollHeight - 48) void pvLoadMore(session);
  });

  await pvLoadMore(session);
  if (session.superseded) return; // a newer preview superseded this one
  if (session.mode === "table" ? session.rows.length === 0 : session.text === "") {
    body.textContent = session.error ?? t("previewEmpty");
    renderPreviewNav();
    return;
  }
  void pvLocateFirstMatch(session);
}

/** F3 / Shift+F3 walk the open preview's hits (#89 C), mirroring the title-bar
 *  buttons; preventDefault keeps the webview's find affordance away. */
export function wirePreviewNav(): void {
  document.addEventListener("keydown", (e) => {
    if (e.key !== "F3" || e.altKey || e.ctrlKey || e.metaKey) return;
    if (!pv || !pvBody()) return;
    if (!el("settings-view").hidden || !el("failures-view").hidden) return;
    e.preventDefault();
    if (e.shiftKey) pvPrevMatch();
    else void pvNextMatch();
  });
}

/** Applies the boot config preview_wrap preference. */
export function setPreviewWrapPreference(value: boolean): void {
  previewWrapPref = value;
}

