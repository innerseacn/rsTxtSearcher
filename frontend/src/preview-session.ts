import type { PreviewOut, PreviewReason, PreviewSource, TablePreviewOut } from "./ipc";
import { detectHeaderRow, markNonEmptyColumns, previewLines } from "./preview-tools.ts";

// `previewLines` lives in the DOM-free helper module (票 #262) so the session
// row count, the rendered rows and the unit derivation all split text with one
// definition; re-exported here to keep the existing import sites stable.
export { previewLines };

/** Text stream or sheet grid (票 #90). */
export type PreviewMode = "text" | "table";

/** One open preview pane (票 #148 A): every field the pane used to keep in
 *  `PreviewPane.vue`, plus the supersede flag that replaced its object-identity check.
 *  In `text` mode rows mirror `text` 1:1 and grow chunk by chunk (#89); in
 *  `table` mode rows are the sheet grid and grow window by window (#90). */
export interface PreviewSession {
  path: string;
  mode: PreviewMode;
  /** All text loaded so far (chunks concatenated, or a one-shot body). */
  text: string;
  /** Rows currently rendered; the last one may still grow with the next chunk. */
  rowCount: number;
  /** Byte offset for the next disk chunk; null at eof and for one-shots. */
  nextOffset: number | null;
  /** Every table row loaded so far (mode `table`). */
  rows: string[][];
  /** Row index for the next table window; null at eof. */
  nextRow: number | null;
  /** Widest row loaded so far; pad cells keep every column visible (#87/#90). */
  cols: number;
  /** #341: 0-based columns that have held a non-empty cell so far. All-empty
   *  columns are folded from rendering; once non-empty, a column never hides. */
  nonEmptyCols: Set<number>;
  /** #339: optional backend totals for determinate progress; null = unknown. */
  totalBytes: number | null;
  totalRows: number | null;
  /** Active sheet id for the header-row state (票 #216). The preview IPC has
   *  one sheet per file today (key ""), but keying by sheet keeps overrides
   *  independent when multi-sheet preview lands. */
  sheet: string;
  /** Header-row state per sheet (票 #216): 0-based index + whether the user
   *  set it from the tool row. Auto-detected once from the first table window;
   *  session-only — never written to config or a sidecar. */
  headerState: Map<string, { row: number; manual: boolean }>;
  eof: boolean;
  source: PreviewSource;
  reason: PreviewReason | null;
  loading: boolean;
  /** A failed continuation request ends the auto-load loop (no retry storm). */
  stalled: boolean;
  error: string | null;
  /** A newer preview took the pane: every later event on this session is a
   *  no-op, so a slow response can never paint into the next file's pane. */
  superseded: boolean;
}

/** A fresh session for `path`; nothing is loaded until the first chunk lands. */
export function openPreview(path: string, mode: PreviewMode): PreviewSession {
  return {
    path,
    mode,
    text: "",
    rowCount: 0,
    nextOffset: 0,
    rows: [],
    nextRow: 0,
    cols: 0,
    nonEmptyCols: new Set(),
    totalBytes: null,
    totalRows: null,
    sheet: "",
    headerState: new Map(),
    eof: false,
    source: "disk",
    reason: null,
    loading: false,
    stalled: false,
    error: null,
    superseded: false,
  };
}

/** Header-row state of the session's active sheet (票 #216); unset = first row, not manual. */
export function headerStateOf(session: PreviewSession): { row: number; manual: boolean } {
  return session.headerState.get(session.sheet) ?? { row: 0, manual: false };
}

/** Effective 0-based header row for the session's active sheet (票 #216). */
export function headerRowOf(session: PreviewSession): number {
  return headerStateOf(session).row;
}

/** Whether the active sheet's header row came from the user's override. */
export function headerRowManual(session: PreviewSession): boolean {
  return headerStateOf(session).manual;
}

/** Detects the header once, on the first table window (票 #216). Later windows
 *  never re-detect, so the sticky row cannot jump while rows append. */
export function detectHeaderOnce(session: PreviewSession): void {
  if (session.headerState.has(session.sheet)) return;
  session.headerState.set(session.sheet, { row: detectHeaderRow(session.rows), manual: false });
}

/** User override from the preview tool row (票 #216), clamped to the rows
 *  loaded so far. Stays with this sheet and this session only. */
export function setHeaderRow(session: PreviewSession, row: number): void {
  const max = Math.max(0, session.rows.length - 1);
  const clamped = Math.max(0, Math.min(max, Math.floor(row)));
  session.headerState.set(session.sheet, { row: clamped, manual: true });
}

/** Marks `session` as replaced. Called by the pane owner before it drops the
 *  session, so in-flight responses are dropped instead of rendered. */
export function supersede(session: PreviewSession): void {
  session.superseded = true;
}

/** Whether another read may start: no request in flight, not at eof, not after
 *  a failure, not superseded. Single gate behind every continuation loop. */
export function canLoad(session: PreviewSession): boolean {
  return !session.loading && !session.eof && !session.stalled && !session.superseded;
}

/** What the next read should ask the backend for; `idle` = nothing to do. */
export type PreviewRequest =
  | { kind: "text"; offset: number }
  | { kind: "table"; row: number }
  | { kind: "idle" };

export function planLoad(session: PreviewSession): PreviewRequest {
  if (!canLoad(session)) return { kind: "idle" };
  return session.mode === "table"
    ? { kind: "table", row: session.nextRow ?? 0 }
    : { kind: "text", offset: session.nextOffset ?? 0 };
}

/** Notes a request as in flight (the caller resets it in `finally`). */
export function beginLoad(session: PreviewSession): void {
  session.loading = true;
}

export function endLoad(session: PreviewSession): void {
  session.loading = false;
}

/** DOM work the caller still has to do; the session itself carries the data. */
export type PreviewRender =
  | { kind: "none" }
  /** Append `chunk`: `oldCount` rows were on screen, `tail` is the previously
   *  last (possibly incomplete) line that absorbs the chunk's head. */
  | { kind: "append-text"; chunk: string; oldCount: number; tail: string }
  /** A one-shot body replaced everything on screen (match index resets). */
  | { kind: "replace-text" }
  /** No text arrived (eof or unreadable): only the source note may change. */
  | { kind: "eof-text" }
  | { kind: "append-table"; rows: string[][]; from: number; widened: boolean }
  | { kind: "empty-table" };

export interface PreviewTransition {
  session: PreviewSession;
  render: PreviewRender;
}

const NOTHING: PreviewRender = { kind: "none" };

/** Rows a text chunk adds: the first chunk replaces the placeholder, later
 *  chunks continue the previous (incomplete) last line. */
function grownRows(oldCount: number, lines: number): number {
  return oldCount === 0 ? lines : oldCount + lines - 1;
}

/** Applies one text-preview response. Only the very first load may return a
 *  whole body (`extract`/`snapshot`), and then it replaces whatever is on
 *  screen; `disk` chunks append and carry the next byte offset. */
export function applyChunk(session: PreviewSession, res: PreviewOut): PreviewTransition {
  if (session.superseded) return { session, render: NOTHING };
  if (res.text == null) {
    // Nothing readable left: stop reading, keep the note in sync.
    session.eof = true;
    session.nextOffset = null;
    session.source = res.source;
    session.reason = res.reason ?? null;
    if (res.total_bytes != null) session.totalBytes = res.total_bytes;
    return { session, render: { kind: "eof-text" } };
  }
  if (res.source !== "disk") {
    // extract / snapshot one-shot (first load, or a mid-stream fallback):
    // the whole body replaces whatever was on screen.
    session.text = res.text;
    session.rowCount = previewLines(res.text).length;
    session.nextOffset = null;
    session.eof = res.eof;
    session.source = res.source;
    session.reason = res.reason ?? null;
    if (res.total_bytes != null) session.totalBytes = res.total_bytes;
    return { session, render: { kind: "replace-text" } };
  }
  const oldCount = session.rowCount;
  const rawTail = session.text.slice(session.text.lastIndexOf("\n") + 1);
  const tail = rawTail.endsWith("\r") ? rawTail.slice(0, -1) : rawTail;
  session.text += res.text;
  session.rowCount = grownRows(oldCount, previewLines(res.text).length);
  session.nextOffset = res.next_offset ?? null;
  session.eof = res.eof;
  if (res.total_bytes != null) session.totalBytes = res.total_bytes;
  return { session, render: { kind: "append-text", chunk: res.text, oldCount, tail } };
}

/** Applies one table window: the source/reason vocabulary is the text path's,
 *  but the payload is a grid and `next_offset` is a row index. Every source
 *  windows, so a `snapshot` fallback keeps advancing. */
export function applyTableWindow(
  session: PreviewSession,
  res: TablePreviewOut,
): PreviewTransition {
  if (session.superseded) return { session, render: NOTHING };
  session.source = res.source;
  session.reason = res.reason ?? null;
  session.eof = res.eof;
  session.nextRow = res.next_offset ?? null;
  if (res.total_rows != null) session.totalRows = res.total_rows;
  if (res.rows.length === 0) return { session, render: { kind: "empty-table" } };
  const from = session.rows.length;
  const widened = res.rows.some((cells) => cells.length > session.cols);
  for (const cells of res.rows) {
    session.rows.push(cells);
    session.cols = Math.max(session.cols, cells.length);
  }
  session.nonEmptyCols = markNonEmptyColumns(session.nonEmptyCols, res.rows);
  detectHeaderOnce(session);
  return { session, render: { kind: "append-table", rows: res.rows, from, widened } };
}

/** A failed read stalls the session: the auto-load loops stop, no retry storm. */
export function fail(session: PreviewSession, err: unknown): PreviewTransition {
  session.stalled = true;
  session.error = String(err);
  return { session, render: NOTHING };
}

/** Index of the next hit to show: none selected yet → the first. */
export function nextMatchTarget(current: number): number {
  return current < 0 ? 0 : current + 1;
}

/** Index of the previous hit; wraps back to the last one at the top. */
export function prevMatchTarget(current: number, count: number): number {
  return current <= 0 ? count - 1 : current - 1;
}

/** Clamps a next-hit index that ran past the loaded hits back to the first. */
export function wrapMatch(next: number, count: number): number {
  return next >= count ? 0 : next;
}
