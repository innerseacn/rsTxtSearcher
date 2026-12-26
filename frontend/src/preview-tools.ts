/** Pure helpers behind the preview tool set (票 #104): the in-preview find
 *  highlighter, the position histogram and the phrase co-occurrence scan.
 *
 *  Kept DOM-free on purpose: the preview pane is the only caller, and the
 *  matching / bucketing rules are worth pinning without a browser
 *  (`frontend/test/preview-tools.test.ts` runs them on plain node, like csv.ts).
 *  The outer-query highlight and the inner-find highlight are two independent
 *  literal scans whose runs are merged per character, so overlapping matches
 *  never bleed into each other. */

/** One run of a line with a constant (outer hit, inner find) state. */
export interface Segment {
  text: string;
  /** Covered by an outer (query) term — the classic yellow mark. */
  hit: boolean;
  /** Covered by the in-preview find term — the secondary overlay. */
  inner: boolean;
}

export function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** Lines of `text` for row rendering; CRLF and lone CR end a line. The single
 *  splitter for both the rendered rows (`preview-session.ts` re-exports this)
 *  and the unit derivation below — no second definition can drift. */
export function previewLines(text: string): string[] {
  return text.split(/\r?\n/).map((s) => (s.endsWith("\r") ? s.slice(0, -1) : s));
}

/** All non-overlapping `[start, end)` ranges of `term` in `text` — literal,
 *  case-folded (empty term → none). */
export function matchRanges(text: string, term: string): Array<[number, number]> {
  const out: Array<[number, number]> = [];
  if (!term) return out;
  const re = new RegExp(escapeRegExp(term), "gi");
  for (let m = re.exec(text); m !== null; m = re.exec(text)) {
    out.push([m.index, m.index + m[0].length]);
    if (m.index === re.lastIndex) re.lastIndex++; // zero-width guard
  }
  return out;
}

/** Per-character classification of `line` into coalesced (hit, inner) runs.
 *  Overlapping outer / inner matches stay exact because each character is
 *  classified independently before the runs are merged. */
export function classifyLine(line: string, outerTerms: string[], innerTerm: string): Segment[] {
  const outer = outerTerms.map((t) => new RegExp(escapeRegExp(t), "gi"));
  const inner = innerTerm ? new RegExp(escapeRegExp(innerTerm), "gi") : null;
  return classifyCompiled(line, outer, inner);
}

/** Same per-character classification with precompiled patterns. The incremental
 *  deriver compiles once per term signature instead of once per cell/line. */
export function classifyCompiled(
  line: string,
  outer: RegExp[],
  inner: RegExp | null,
): Segment[] {
  const n = line.length;
  if (n === 0) return [];
  const hit = new Uint8Array(n);
  const innerMask = new Uint8Array(n);
  for (const re of outer) {
    re.lastIndex = 0;
    for (let m = re.exec(line); m !== null; m = re.exec(line)) {
      for (let i = m.index; i < m.index + m[0].length; i++) hit[i] = 1;
      if (m.index === re.lastIndex) re.lastIndex++;
    }
  }
  if (inner) {
    inner.lastIndex = 0;
    for (let m = inner.exec(line); m !== null; m = inner.exec(line)) {
      for (let i = m.index; i < m.index + m[0].length; i++) innerMask[i] = 1;
      if (m.index === inner.lastIndex) inner.lastIndex++;
    }
  }
  const segs: Segment[] = [];
  let start = 0;
  for (let i = 1; i <= n; i++) {
    if (i === n || hit[i] !== hit[start] || innerMask[i] !== innerMask[start]) {
      segs.push({ text: line.slice(start, i), hit: hit[start] === 1, inner: innerMask[start] === 1 });
      start = i;
    }
  }
  return segs;
}

/** Precompiled patterns for one (outerTerms, innerTerm) pair. */
export function compileClassifier(terms: string[], innerTerm: string): {
  outer: RegExp[];
  inner: RegExp | null;
} {
  return {
    outer: terms.filter((t) => t.length > 0).map((t) => new RegExp(escapeRegExp(t), "gi")),
    inner: innerTerm ? new RegExp(escapeRegExp(innerTerm), "gi") : null,
  };
}

/** `classifyLine` rendered as HTML: outer marks carry `pv-hit`, find marks
 *  carry `pv-inner`, coincident runs carry both (`pv-both`). */
export function highlightHtml(line: string, outerTerms: string[], innerTerm: string): string {
  return classifyLine(line, outerTerms, innerTerm)
    .map((s) => {
      const t = escapeHtml(s.text);
      if (s.hit && s.inner) return `<mark class="pv-hit pv-inner pv-both">${t}</mark>`;
      if (s.hit) return `<mark class="pv-hit">${t}</mark>`;
      if (s.inner) return `<mark class="pv-inner">${t}</mark>`;
      return t;
    })
    .join("");
}

/** Number of position buckets the distribution histogram uses. */
export const DIST_BUCKETS = 10;

/** Bucket index (0..buckets-1) for a 0..1 ratio; clamped and NaN-safe. */
export function bucketOf(ratio: number, buckets = DIST_BUCKETS): number {
  if (!Number.isFinite(ratio)) return 0;
  return Math.max(0, Math.min(buckets - 1, Math.floor(ratio * buckets)));
}

export function bucketCounts(ratios: number[], buckets = DIST_BUCKETS): number[] {
  const counts = new Array<number>(buckets).fill(0);
  for (const r of ratios) counts[bucketOf(r, buckets)]++;
  return counts;
}

export interface PhraseLine {
  /** 1-based line number. */
  line: number;
  /** Distinct query terms present on the line, in argument order. */
  terms: string[];
}

/** Distinct query terms present in one line as case-folded substrings, in
 *  argument order. Shared by `phraseLines` and the incremental deriver. */
export function phraseLineTerms(line: string, terms: string[]): string[] {
  const needles = terms.filter((t) => t.length > 0);
  if (needles.length < 2) return [];
  const hay = line.toLowerCase();
  const present: string[] = [];
  for (const n of needles) {
    if (hay.includes(n.toLowerCase())) present.push(n);
  }
  return present;
}

/** Lines (1-based) holding at least two distinct `terms` as case-folded
 *  substrings — the co-occurrence list behind the phrase tool. */
export function phraseLines(lines: string[], terms: string[]): PhraseLine[] {
  const out: PhraseLine[] = [];
  if (terms.length < 2) return out;
  for (let i = 0; i < lines.length; i++) {
    const present = phraseLineTerms(lines[i], terms);
    if (present.length >= 2) out.push({ line: i + 1, terms: present });
  }
  return out;
}

/** Pair tallies over `phraseLines` output, biggest first. */
export function phrasePairs(rows: PhraseLine[]): Array<{ pair: string; n: number }> {
  const tally = new Map<string, number>();
  for (const row of rows) {
    for (let i = 0; i < row.terms.length; i++) {
      for (let j = i + 1; j < row.terms.length; j++) {
        const key = `${row.terms[i]}\u0000${row.terms[j]}`;
        tally.set(key, (tally.get(key) ?? 0) + 1);
      }
    }
  }
  return Array.from(tally.entries())
    .map(([key, n]) => ({ pair: key.replace("\u0000", " + "), n }))
    .sort((a, b) => b.n - a.n || a.pair.localeCompare(b.pair));
}

/** Whether a cell reads as a number (票 #216): trimmed, with an optional sign,
 *  thousands separators and a trailing percent. Used only by the header probe —
 *  the grid renders every cell verbatim and never reformats it. */
function isNumericCell(cell: string): boolean {
  const s = cell.trim();
  return s !== "" && /^[+-]?\d[\d,]*(?:\.\d+)?%?$/.test(s);
}

/** First row from `from` holding any non-empty cell, or null. */
function nextNonEmptyRow(rows: string[][], from: number): string[] | null {
  for (let i = from; i < rows.length; i++) {
    if (rows[i].some((cell) => cell.trim() !== "")) return rows[i];
  }
  return null;
}

/** 0-based index of the row most likely to be the table header (票 #216).
 *  A header carries at least one non-numeric label and is followed (past any
 *  blank rows) by a data row holding numbers; the first such row wins. Fully
 *  numeric grids, blank-only tables and grids with no numeric evidence fall
 *  back to row 0 — deterministic, never a guess. The preview tool row may
 *  override the result for the rest of the session. */
export function detectHeaderRow(rows: string[][]): number {
  if (rows.length === 0) return 0;
  for (let i = 0; i < rows.length; i++) {
    const filled = rows[i].filter((cell) => cell.trim() !== "");
    if (filled.length === 0) continue; // skip leading blank rows
    if (!filled.some((cell) => !isNumericCell(cell))) continue; // no text label
    const next = nextNonEmptyRow(rows, i + 1);
    if (next && next.some(isNumericCell)) return i;
  }
  return 0;
}

/** A window of `text` around `[start, end)`, trimmed and ellipsized. */
export function snippet(text: string, start: number, end: number, window = 40): string {
  const from = Math.max(0, start - window);
  const to = Math.min(text.length, end + window);
  const head = from > 0 ? "…" : "";
  const tail = to < text.length ? "…" : "";
  return `${head}${text.slice(from, to)}${tail}`;
}

/** One rendered unit of the preview body — a text line or a single table
 *  cell. A plain shape on purpose: this module must not import PreviewSession
 *  (preview-session.ts already depends on detectHeaderRow here). */
export interface PreviewHitUnit {
  /** 1-based gutter / row number shown in the pane. */
  line: number;
  /** Plain text of the unit, exactly as rendered — never joined across cells. */
  text: string;
}

/** A projected outer hit — the pure counterpart of a `mark.pv-hit`. */
export interface PreviewHit {
  /** Order among projected hits; the DOM navigation uses it to scroll. */
  index: number;
  line: number;
  /** 0..1 position in the loaded content — drives the histogram buckets. */
  ratio: number;
  snippet: string;
}

/** Minimal shape `previewUnits` derives from — satisfied structurally by
 *  PreviewSession without importing it (that module already depends on this
 *  one, so importing back would close a cycle). */
export interface PreviewUnitSource {
  mode: "text" | "table";
  text: string;
  rows: string[][];
}

/** The rendered units in document order — one per text line, or one per table
 *  cell tagged with its row. The single derivation behind both consumers: the
 *  hit projection (`collectPreviewHits`) and the phrase panel. Line numbers are
 *  1-based and identical to the gutter / row number the pane paints. */
export function previewUnits(source: PreviewUnitSource): PreviewHitUnit[] {
  if (source.mode === "table") {
    return source.rows.flatMap((cells, i) => cells.map((text) => ({ line: i + 1, text })));
  }
  return previewLines(source.text).map((text, i) => ({ line: i + 1, text }));
}

/** Rendered lines rebuilt from `previewUnits`: text lines stay verbatim, table
 *  cells sharing a row join with a single space (the phrase panel's per-row
 *  view). Index `i` is line `i + 1`, so `phraseLines` line numbers stay exact. */
export function previewUnitLines(source: PreviewUnitSource): string[] {
  const units = previewUnits(source);
  const count = source.mode === "table" ? source.rows.length : previewLines(source.text).length;
  const lines = new Array<string>(count).fill("");
  const seen = new Uint8Array(count);
  for (const u of units) {
    const i = u.line - 1;
    if (i < 0 || i >= count) continue;
    lines[i] = seen[i] === 1 ? `${lines[i]} ${u.text}` : u.text;
    seen[i] = 1;
  }
  return lines;
}

/** Projects `classifyLine`'s outer runs into hit records: the same set, order,
 *  line numbers and snippets the DOM `mark.pv-hit` walk produced. `innerTerm`
 *  is an explicit, independent literal scan — when it overlaps an outer run,
 *  `classifyLine` splits that run into `pv-hit` + `pv-both`, so two marks (and
 *  two records) appear exactly as `highlightHtml` renders them. */
export function previewHits(
  units: PreviewHitUnit[],
  terms: string[],
  innerTerm: string,
  total: number,
): PreviewHit[] {
  const out: PreviewHit[] = [];
  for (const unit of units) {
    let pos = 0;
    for (const seg of classifyLine(unit.text, terms, innerTerm)) {
      if (seg.hit) {
        const raw = total > 0 ? (unit.line - 0.5) / total : 0;
        out.push({
          index: out.length,
          line: unit.line,
          ratio: Math.max(0, Math.min(1, raw)),
          snippet: snippet(unit.text, pos, pos + seg.text.length),
        });
      }
      pos += seg.text.length;
    }
  }
  return out;
}

/** 1-based logical lines holding at least one outer (query) hit (#340).
 *  Derived from the same hit list that drives the blue-ring walk, so row
 *  tinting never needs per-hit DOM. */
export function hitLinesOf(hits: readonly { line: number }[]): Set<number> {
  const out = new Set<number>();
  for (const h of hits) out.add(h.line);
  return out;
}

/** 1-based selected line after one ArrowUp / ArrowDown step (#340), clamped to
 *  the loaded range [1, total] without wrapping. `null` when nothing is loaded. */
export function stepSelectedLine(
  selected: number | null,
  delta: -1 | 1,
  total: number,
): number | null {
  if (total <= 0) return null;
  if (selected === null) return 1;
  return Math.max(1, Math.min(total, selected + delta));
}

/** Monotonic set of 0-based data-column indices that have held a non-empty
 *  cell (trimmed) in any loaded table window (#341). Once seen, a column stays
 *  visible even if later rows are blank in it. */
export function markNonEmptyColumns(
  seen: ReadonlySet<number>,
  rows: readonly (readonly string[])[],
): Set<number> {
  const out = new Set(seen);
  for (const cells of rows) {
    for (let j = 0; j < cells.length; j++) {
      if (cells[j].trim() !== "") out.add(j);
    }
  }
  return out;
}

/** Ascending 0-based data-column indices to render (#341): all-empty columns
 *  are folded away; the sticky row-number column is outside this list. */
export function visibleColumns(cols: number, seenNonEmpty: ReadonlySet<number>): number[] {
  const out: number[] = [];
  for (let j = 0; j < cols; j++) {
    if (seenNonEmpty.has(j)) out.push(j);
  }
  return out;
}
/** Disabled placeholder slices shown in the minimap while loading (#343). */
export const MINIMAP_LOADING_SLICES = 10;

/** How many whole body rows fit in the preview viewport at once. Top padding
 *  comes from #preview-body::before (var(--sp-3) = 12px). Returns 0 when no
 *  content is loaded yet. */
export function windowRowsOf(
  bodyHeight: number,
  rowHeight: number,
  totalLines: number,
  topPad = 12,
): number {
  if (totalLines <= 0 || rowHeight <= 0) return 0;
  const rows = Math.floor((Math.max(0, bodyHeight) - topPad) / rowHeight);
  return Math.max(1, Math.min(totalLines, rows));
}

/** One minimap slice per window of `windowRows` lines (#335 定案 F / #343).
 *  Slices are 1-based by line number (top = document start, bottom = end),
 *  with percentage positions along the loaded content and a hit count each. */
export interface MinimapSlice {
  index: number;
  fromLine: number;
  toLine: number;
  fromPct: number;
  toPct: number;
  n: number;
  loading: boolean;
}

export function minimapSlices(
  totalLines: number,
  windowRows: number,
  hits: readonly { line: number }[],
): MinimapSlice[] {
  if (totalLines <= 0) {
    return Array.from({ length: MINIMAP_LOADING_SLICES }, (_, i) => ({
      index: i,
      fromLine: 0,
      toLine: 0,
      fromPct: (i * 100) / MINIMAP_LOADING_SLICES,
      toPct: ((i + 1) * 100) / MINIMAP_LOADING_SLICES,
      n: 0,
      loading: true,
    }));
  }
  const wr = Math.max(1, Math.min(totalLines, windowRows || 1));
  const count = Math.max(1, Math.ceil(totalLines / wr));
  const slices: MinimapSlice[] = Array.from({ length: count }, (_, i) => {
    const fromLine = i * wr + 1;
    const toLine = Math.min(totalLines, (i + 1) * wr);
    return {
      index: i,
      fromLine,
      toLine,
      fromPct: ((fromLine - 1) / totalLines) * 100,
      toPct: (toLine / totalLines) * 100,
      n: 0,
      loading: false,
    };
  });
  for (const h of hits) {
    const idx = Math.max(0, Math.min(count - 1, Math.floor((h.line - 1) / wr)));
    slices[idx].n++;
  }
  return slices;
}

/** Co-occurrence terms by 1-based line, for the unified hit list badge. */
export function coocByLine(rows: readonly PhraseLine[]): Map<number, string[]> {
  return new Map(rows.map((r) => [r.line, r.terms]));
}

/** Co-occurrence-only filter over the outer hit list (#343). Keeps the original
 *  hit order and indices so clicking a row still jumps to the same hit. */
export function filterCoocHits(
  hits: readonly PreviewHit[],
  phraseRows: readonly PhraseLine[],
): PreviewHit[] {
  if (phraseRows.length === 0) return [];
  const lines = new Set(phraseRows.map((r) => r.line));
  return hits.filter((h) => lines.has(h.line));
}
