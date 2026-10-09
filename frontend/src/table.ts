import type { Hit, SnippetOut } from "./ipc";
import { snippetCached } from "./ipc";
import { state } from "./state";
import { categoryLabel, t } from "./i18n";
const ROW_H = 32;
const OVERSCAN = 6;

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

export function formatMtime(unix: number): string {
  const d = new Date(unix * 1000);
  const p = (n: number): string => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

function esc(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function dirOf(path: string): string {
  const i = path.lastIndexOf("/");
  return i <= 0 ? path : path.slice(0, i);
}

const HOVER_DELAY_MS = 2000;

/** UTF-8 byte length of a code point. */
function utf8Len(cp: number): number {
  if (cp < 0x80) return 1;
  if (cp < 0x800) return 2;
  if (cp < 0x10000) return 3;
  return 4;
}

/**
 * Render a row snippet as escaped HTML with `<mark>` over the highlighted
 * ranges. `highlights` are UTF-8 byte ranges *inside* the snippet (fragment-
 * relative, from the backend `snippet.highlighted()`).
 *
 * Safety: text is always HTML-escaped first; `<mark>` tags are static literals
 * spliced between escaped segments, so no snippet content can inject markup.
 */
function snippetHtml(snippet: string, highlights: [number, number][]): string {
  // Byte offset of every char index, plus the total byte length as sentinel.
  const starts: number[] = [];
  let total = 0;
  for (let i = 0; i < snippet.length; ) {
    const cp = snippet.codePointAt(i) as number;
    starts.push(total);
    total += utf8Len(cp);
    i += cp > 0xffff ? 2 : 1;
  }
  starts.push(total);

  /** Char index for a byte offset (largest i with starts[i] <= b). */
  const charAt = (b: number): number => {
    if (b <= 0) return 0;
    if (b >= total) return snippet.length;
    let i = 0;
    while (i + 1 < starts.length && starts[i + 1] <= b) i++;
    return i;
  };

  // Normalize: clamp, drop empties, sort, merge overlaps.
  const merged: [number, number][] = [];
  for (const [s0, e0] of highlights) {
    const s = Math.max(0, s0);
    const e = Math.max(0, e0);
    if (e <= s || s >= total) continue;
    const last = merged[merged.length - 1];
    if (last && s <= last[1]) last[1] = Math.max(last[1], e);
    else merged.push([s, Math.min(e, total)]);
  }

  let out = "";
  let cursor = 0;
  for (const [s, e] of merged) {
    if (s > cursor) out += esc(snippet.slice(charAt(cursor), charAt(s)));
    out += `<mark>${esc(snippet.slice(charAt(s), charAt(e)))}</mark>`;
    cursor = e;
  }
  if (cursor < total) out += esc(snippet.slice(charAt(cursor)));
  return out;
}

export class VirtualTable {
  private scroll: HTMLElement;
  private rows: HTMLElement;
  private spacer: HTMLElement;
  private empty: HTMLElement;
  private onPick: (index: number) => void;
  private raf = 0;
  private pop: HTMLElement;
  private hoverTimer = 0;
  private hoverIdx = -1;

  constructor(onPick: (index: number) => void) {
    const scroll = document.getElementById("table-scroll");
    const rows = document.getElementById("table-rows");
    const spacer = document.getElementById("table-spacer");
    const empty = document.getElementById("table-empty");
    if (!scroll || !rows || !spacer || !empty) {
      throw new Error("table markup missing");
    }
    this.scroll = scroll;
    this.rows = rows;
    this.spacer = spacer;
    this.empty = empty;
    this.onPick = onPick;

    // No near-end fetch (#71): the whole result set is already in `state.rows`,
    // scrolling is pure virtualization.
    scroll.addEventListener("scroll", () => {
      if (this.raf) return;
      this.raf = requestAnimationFrame(() => {
        this.raf = 0;
        this.render();
      });
    });
    scroll.addEventListener("click", (e) => {
      this.cancelHover();
      const row = (e.target as HTMLElement).closest<HTMLElement>(".row");
      if (!row) return;
      const idx = Number(row.dataset.idx);
      if (Number.isNaN(idx)) return;
      this.onPick(idx);
    });

    // Hover popup: delegated on the rows container (its children are
    // re-created on every render, the container itself persists).
    rows.addEventListener("mouseover", (e) => {
      const row = (e.target as HTMLElement).closest<HTMLElement>(".row");
      const idx = row ? Number(row.dataset.idx) : NaN;
      if (!Number.isNaN(idx) && idx === this.hoverIdx) return; // same row
      this.cancelHover(); // moving to another row (or gap): restart timer
      if (!row || Number.isNaN(idx)) return;
      const h = state.rows[idx];
      // Fuzzy never has a fragment (CONTEXT.md「摘要」known limit, #29 Q7):
      // don't even arm the timer — same guard as the old `!h.snippet` check,
      // just moved to the mode (nothing pre-computed survives #74).
      if (!h || state.mode === "fuzzy") return;
      this.hoverIdx = idx;
      this.hoverTimer = window.setTimeout(() => {
        this.hoverTimer = 0;
        if (this.hoverIdx !== idx) return;
        const cur = state.rows[idx];
        if (!cur) return;
        void this.fetchSnippet(idx, cur.path);
      }, HOVER_DELAY_MS);
    });
    rows.addEventListener("mouseout", (e) => {
      const from = (e.target as HTMLElement).closest<HTMLElement>(".row");
      const to = e.relatedTarget as Node | null;
      if (from && to && from.contains(to)) return; // still inside the same row
      this.cancelHover(); // left the row / window: cancel timer, collapse popup
    });

    this.pop = document.createElement("div");
    this.pop.id = "snippet-pop";
    this.pop.hidden = true;
    this.pop.setAttribute("aria-hidden", "true");
    document.body.appendChild(this.pop);
  }

  render(): void {
    this.cancelHover(); // rows are re-created below; collapse any popup/timer
    const hits = state.rows;
    const msg = !hits.length && state.loading ? t("loading") : "";
    this.empty.hidden = hits.length > 0 || !msg;
    if (msg) this.empty.textContent = msg;
    this.spacer.style.height = `${hits.length * ROW_H}px`;
    if (hits.length === 0) {
      this.rows.innerHTML = "";
      return;
    }
    const viewH = this.scroll.clientHeight || 480;
    const first = Math.max(0, Math.floor(this.scroll.scrollTop / ROW_H) - OVERSCAN);
    const visible = Math.ceil(viewH / ROW_H) + OVERSCAN * 2;
    const last = Math.min(hits.length, first + visible);
    const parts: string[] = [];
    for (let i = first; i < last; i++) {
      const h = hits[i] as Hit;
      const sel = i === state.selectedIndex ? " selected" : "";
      parts.push(
        `<div class="row${sel}" data-idx="${i}" style="top:${i * ROW_H}px">` +
          `<span class="col-name" title="${esc(h.path)}">${esc(h.name)}</span>` +
          `<span class="col-dir" title="${esc(h.path)}">${esc(dirOf(h.path))}</span>` +
          `<span class="col-type">${esc(categoryLabel(h.category))}</span>` +
          `<span class="col-mtime">${formatMtime(h.mtime)}</span>` +
          `<span class="col-size">${formatSize(h.size)}</span>` +
          `</div>`,
      );
    }
    this.rows.innerHTML = parts.join("");
  }

  scrollTopToTop(): void {
    this.scroll.scrollTop = 0;
  }
  private cancelHover(): void {
    if (this.hoverTimer) {
      window.clearTimeout(this.hoverTimer);
      this.hoverTimer = 0;
    }
    this.hoverIdx = -1;
    this.pop.hidden = true;
  }

  /** Hover popup fetch (#74): the 2s timer fired, so ask the backend for this
   *  row's fragment. `snippetCached` dedups in-flight requests and reuses a
   *  resolved one for the same query+mode+path, so rapid re-hovers never
   *  stack round trips. Any rejection (file deleted while the popup is open,
   *  index rebuilt under it, parse error) degrades to "popup stays closed" —
   *  logged, never thrown, the way `preview-action-err` swallows its failures. */
  private async fetchSnippet(idx: number, path: string): Promise<void> {
    let snip: SnippetOut;
    try {
      snip = await snippetCached(path, state.query, state.mode);
    } catch (e) {
      console.error("snippet failed", e);
      return;
    }
    // Hover moved to another row (or the table re-rendered) mid-flight.
    if (this.hoverIdx !== idx) return;
    const cur = state.rows[idx];
    if (!cur || cur.path !== path) return;
    if (!snip.text) return; // empty fragment: silent no-popup (#29 Q7)
    this.showPopup(idx, snip);
  }

  /** Show the snippet popup anchored to `idx`'s row: viewport-clamped, flips above when no room below, never covers the current row. */
  private showPopup(idx: number, snip: SnippetOut): void {
    const row = this.rows.querySelector<HTMLElement>(`.row[data-idx="${idx}"]`);
    if (!row) return; // re-rendered away in the meantime
    this.pop.innerHTML = snippetHtml(snip.text, snip.highlights);
    this.pop.hidden = false; // must precede the offsetWidth/Height measurement below
    const r = row.getBoundingClientRect();
    const pad = 8;
    const gap = 6;
    const pw = this.pop.offsetWidth;
    const ph = this.pop.offsetHeight;
    const maxY = Math.max(pad, window.innerHeight - ph - pad);
    const maxX = Math.max(pad, window.innerWidth - pw - pad);
    let y = r.bottom + gap;
    if (y + ph + pad > window.innerHeight) y = r.top - ph - gap; // flip above
    y = Math.min(Math.max(pad, y), maxY);
    const x = Math.min(Math.max(pad, r.left + 12), maxX);
    this.pop.style.left = `${x}px`;
    this.pop.style.top = `${y}px`;
  }
}
