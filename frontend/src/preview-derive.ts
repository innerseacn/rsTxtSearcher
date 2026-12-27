import {
  classifyCompiled,
  compileClassifier,
  phraseLineTerms,
  snippet,
  type PhraseLine,
  type PreviewHit,
  type Segment,
} from "./preview-tools.ts";
import { previewLines, type PreviewMode } from "./preview-session.ts";

/** Fixed row heights used by the virtual scroller and the minimap fallback.
 *  Measured against styles.css in headless Chromium: `.pl` = 20px (line-height
 *  20px), `.pv-table td` = 25px (line-height 20px + 2px*2 padding + 1px collapsed
 *  border). #343 specifies 20px/25px for the minimap fallback, so the scroller
 *  constant, the CSS row box and the fallback all share one definition. */
export const TEXT_ROW_H = 20;
export const TABLE_ROW_H = 25;

/** Fallback row height for the minimap before a row is rendered (#343). */
export function minimapFallbackRowHeight(mode: PreviewMode): number {
  return mode === "table" ? TABLE_ROW_H : TEXT_ROW_H;
}
/** Rows kept on each side of the viewport so scrolling never shows a blank gap. */
export const OVERSCAN_ROWS = 24;

/** One projected outer hit before `ratio` is stretched over the loaded total. */
export interface DerivedHit {
  /** 1-based line / row number, matching the gutter and the phrase panel. */
  line: number;
  snippet: string;
}

/** Minimal structural source for incremental derivation -- satisfied by
 *  PreviewSession without importing it (it already depends on preview-tools). */
export interface DeriveSource {
  mode: "text" | "table";
  text: string;
  rows: string[][];
}

/** Bounded row window `[start, end)` around the scroll offset. Pure so the
 *  slicing math is pinned by tests without a DOM. */
export function virtualRange(
  total: number,
  scrollTop: number,
  viewportHeight: number,
  rowHeight = TEXT_ROW_H,
  overscan = OVERSCAN_ROWS,
): { start: number; end: number } {
  if (total <= 0) return { start: 0, end: 0 };
  const h = rowHeight > 0 ? rowHeight : TEXT_ROW_H;
  const visible = Math.max(1, Math.ceil(Math.max(0, viewportHeight) / h));
  const first = Math.max(0, Math.floor(Math.max(0, scrollTop) / h));
  const start = Math.max(0, first - overscan);
  const end = Math.min(total, first + visible + overscan);
  return { start, end };
}

/** Spacer heights that keep the scroll height equal to `total * rowHeight`. */
export function virtualSpacers(
  total: number,
  range: { start: number; end: number },
  rowHeight = TEXT_ROW_H,
): { top: number; bottom: number } {
  const h = rowHeight > 0 ? rowHeight : TEXT_ROW_H;
  return {
    top: Math.max(0, range.start * h),
    bottom: Math.max(0, (total - range.end) * h),
  };
}

/** Spacer heights for the virtual table, including the external sticky header.
 *  When the header is pinned above the visible window it reserves one extra
 *  row band (25px) at the top: rows 0..headerRow-1 take `leadSpacer`, the
 *  header takes one row, and the remaining rows up to `range.start` take
 *  `headerLeadGap`. Total height is then `totalRows * rowHeight + rowHeight`,
 *  so every visible row is shifted down by exactly one header band. */
export function tableVirtualSpacers(
  totalRows: number,
  range: { start: number; end: number },
  headerRow: number,
  rowHeight = TABLE_ROW_H,
): {
  headerOutside: boolean;
  leadSpacer: number;
  headerLeadGap: number;
  topGap: number;
  bottomGap: number;
  totalHeight: number;
} {
  const h = rowHeight > 0 ? rowHeight : TABLE_ROW_H;
  const headerOutside = headerRow >= 0 && headerRow < range.start;
  const leadSpacer = headerOutside ? headerRow * h : 0;
  const headerLeadGap = headerOutside ? Math.max(0, range.start - headerRow) * h : 0;
  const topGap = headerOutside ? 0 : Math.max(0, range.start) * h;
  const bottomGap = Math.max(0, totalRows - range.end) * h;
  const rendered = Math.max(0, range.end - range.start) * h;
  const totalHeight = leadSpacer + (headerOutside ? h : 0) + headerLeadGap + topGap + rendered + bottomGap;
  return { headerOutside, leadSpacer, headerLeadGap, topGap, bottomGap, totalHeight };
}

/** Global ordinal of the `domIndex`-th mark in the rendered rows. When the
 *  header is pinned above the visible window its marks come first in DOM order
 *  and use `firstAtHeader`; visible-window marks use `firstAtVisible`, which
 *  also skips hits in non-rendered rows between the header and the window. */
export function renderedMarkOrdinal(
  domIndex: number,
  headerMarkCount: number,
  firstAtHeader: number,
  firstAtVisible: number,
): number {
  return domIndex < headerMarkCount
    ? firstAtHeader + domIndex
    : firstAtVisible + (domIndex - headerMarkCount);
}

/** First index in a sorted list whose numeric key is >= `line`. */
function firstIndexAtLeastKey(
  length: number,
  keyAt: (index: number) => number,
  line: number,
): number {
  let lo = 0;
  let hi = length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (keyAt(mid) < line) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** First index whose value is >= `line` (sorted line arrays). */
export function firstNumberAtLeast(values: readonly number[], line: number): number {
  return firstIndexAtLeastKey(values.length, (i) => values[i], line);
}

/** First index whose `line` is >= `line` (hit / phrase arrays are sorted). */
export function firstIndexAtLeastLine(entries: Array<{ line: number }>, line: number): number {
  return firstIndexAtLeastKey(entries.length, (i) => entries[i].line, line);
}

function stripCR(s: string): string {
  return s.endsWith("\r") ? s.slice(0, -1) : s;
}

/** Incremental derivation of every pane tool index from appended chunks /
 *  windows. Only new lines or rows are classified; a changed search term or
 *  inner-find term rebuilds once from scratch, preserving existing semantics. */
export class PreviewDeriver {
  private signature = "";
  private textLen = 0;
  private lines: string[] = [];
  private derivedLines = 0;
  private derivedRows = 0;
  private hitEntries: DerivedHit[] = [];
  private innerLines: number[] = [];
  private phraseRows: PhraseLine[] = [];
  private classifier = compileClassifier([], "");
  /** Repeated cell/line texts (common in spreadsheets) classify once per term set. */
  private segmentCache = new Map<string, Segment[]>();

  /** Exact `previewLines` of the loaded text in text mode (empty in table mode). */
  get textLines(): readonly string[] {
    return this.lines;
  }

  /** All outer hits in document order; ratio is derived against the loaded
   *  total at read time so appended rows never reclassify earlier units. */
  get hits(): readonly DerivedHit[] {
    return this.hitEntries;
  }

  /** 1-based line of every inner-find occurrence, in document order. */
  get innerHitLines(): readonly number[] {
    return this.innerLines;
  }

  /** 1-based lines holding >= 2 distinct query terms (>= 2 terms required). */
  get phrases(): readonly PhraseLine[] {
    return this.phraseRows;
  }

  get innerTotal(): number {
    return this.innerLines.length;
  }

  /** `true` when the term signature changed and a full pass was needed. */
  sync(source: DeriveSource, terms: string[], innerTerm: string): boolean {
    const sig = source.mode + "\0" + terms.join("\0") + "\0" + innerTerm;
    let full = false;
    if (sig !== this.signature) {
      this.signature = sig;
      this.classifier = compileClassifier(terms, innerTerm);
      this.segmentCache.clear();
      this.reset();
      full = true;
    }
    if (source.mode === "text") {
      if (full || source.text.length < this.textLen || (this.lines.length === 0 && source.text !== "")) {
        this.resetDerived();
        this.lines = previewLines(source.text);
        this.textLen = source.text.length;
        this.derivedLines = 0;
      } else if (source.text.length > this.textLen) {
        // The previous last line may have grown: re-derive from that index.
        this.derivedLines = Math.min(this.derivedLines, this.appendLines(source.text.slice(this.textLen)));
        this.textLen = source.text.length;
      }
      // The previously-last line can grow with a chunk: drop its old derived
      // entries before re-deriving from that line onward.
      this.truncateFromLine(this.derivedLines + 1);
      this.deriveLines(this.derivedLines, this.lines.length, terms);
      this.derivedLines = this.lines.length;
    } else {
      if (full || source.rows.length < this.derivedRows) {
        this.resetDerived();
        this.derivedRows = 0;
      }
      this.deriveRows(source.rows, this.derivedRows, terms);
      this.derivedRows = source.rows.length;
    }
    return full;
  }

  /** Projected hits with the same `index`/`ratio`/`snippet` as `previewHits`. */
  projectHits(total: number): PreviewHit[] {
    return this.hitEntries.map((h, index) => ({
      index,
      line: h.line,
      ratio: total > 0 ? Math.max(0, Math.min(1, (h.line - 0.5) / total)) : 0,
      snippet: h.snippet,
    }));
  }

  /** First global hit index on or after `line` -- maps the visible DOM marks
   *  back to global `outerMatch` ordinals. */
  firstHitAtLine(line: number): number {
    return firstIndexAtLeastLine(this.hitEntries, line);
  }

  /** First global inner-mark index on or after `line`. */
  firstInnerAtLine(line: number): number {
    return firstNumberAtLeast(this.innerLines, line);
  }

  private reset(): void {
    this.textLen = 0;
    this.lines = [];
    this.derivedLines = 0;
    this.derivedRows = 0;
    this.resetDerived();
  }

  private resetDerived(): void {
    this.hitEntries = [];
    this.innerLines = [];
    this.phraseRows = [];
  }

  private truncateFromLine(line: number): void {
    this.hitEntries.length = firstIndexAtLeastLine(this.hitEntries, line);
    this.innerLines.length = firstNumberAtLeast(this.innerLines, line);
    this.phraseRows.length = firstIndexAtLeastLine(this.phraseRows, line);
  }

  /** Extend `lines` in O(delta) so appending a chunk never re-splits old
   *  text; returns the first line index whose derivation must be refreshed. */
  private appendLines(delta: string): number {
    if (this.lines.length === 0) {
      this.lines = previewLines(delta);
      return 0;
    }
    const base = this.lines.length - 1;
    const combined = this.lines[base] + delta;
    const lastNl = combined.lastIndexOf("\n");
    if (lastNl < 0) {
      this.lines[base] = stripCR(combined);
      return base;
    }
    const head = combined.slice(0, lastNl + 1);
    const tail = stripCR(combined.slice(lastNl + 1));
    const parts = previewLines(head);
    parts.pop(); // head ends with a newline -> its last split is the pending line
    this.lines.length = base;
    for (const p of parts) this.lines.push(p);
    this.lines.push(tail);
    return base;
  }

  private deriveLines(from: number, to: number, terms: string[]): void {
    const phrase = terms.length >= 2;
    for (let i = from; i < to; i++) {
      const line = this.lines[i];
      this.deriveUnit(line, i + 1);
      if (phrase) {
        const found = phraseLineTerms(line, terms);
        if (found.length >= 2) this.phraseRows.push({ line: i + 1, terms: found });
      }
    }
  }

  private deriveRows(rows: string[][], from: number, terms: string[]): void {
    const phrase = terms.length >= 2;
    for (let i = from; i < rows.length; i++) {
      const cells = rows[i];
      for (const cell of cells) this.deriveUnit(cell, i + 1);
      if (phrase) {
        // The phrase panel joins a row's cells with one space (previewUnitLines).
        const found = phraseLineTerms(cells.join(" "), terms);
        if (found.length >= 2) this.phraseRows.push({ line: i + 1, terms: found });
      }
    }
  }

  private deriveUnit(text: string, line: number): void {
    if (this.classifier.outer.length === 0 && !this.classifier.inner) return;
    let segs = this.segmentCache.get(text);
    if (!segs) {
      segs = classifyCompiled(text, this.classifier.outer, this.classifier.inner);
      if (this.segmentCache.size >= 20_000) this.segmentCache.clear();
      this.segmentCache.set(text, segs);
    }
    let pos = 0;
    let prevInner = false;
    for (const seg of segs) {
      if (seg.hit) this.hitEntries.push({ line, snippet: snippet(text, pos, pos + seg.text.length) });
      if (seg.inner && !prevInner) this.innerLines.push(line);
      prevInner = seg.inner;
      pos += seg.text.length;
    }
  }
}
