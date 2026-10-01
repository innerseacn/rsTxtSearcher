import type { Hit } from "./ipc";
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

export class VirtualTable {
  private scroll: HTMLElement;
  private rows: HTMLElement;
  private spacer: HTMLElement;
  private empty: HTMLElement;
  private onPick: (index: number) => void;
  private onNearEnd: () => void;
  private raf = 0;

  constructor(
    onPick: (index: number) => void,
    onNearEnd: () => void,
  ) {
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
    this.onNearEnd = onNearEnd;

    scroll.addEventListener("scroll", () => {
      if (this.raf) return;
      this.raf = requestAnimationFrame(() => {
        this.raf = 0;
        this.render();
        const nearEnd =
          scroll.scrollTop + scroll.clientHeight >= scroll.scrollHeight - 240;
        if (nearEnd) this.onNearEnd();
      });
    });
    scroll.addEventListener("click", (e) => {
      const row = (e.target as HTMLElement).closest<HTMLElement>(".row");
      if (!row) return;
      const idx = Number(row.dataset.idx);
      if (Number.isNaN(idx)) return;
      this.onPick(idx);
    });
  }

  render(): void {
    const hits = state.hits;
    const msg = !state.hits.length && state.loading ? t("loading") : "";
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
}
