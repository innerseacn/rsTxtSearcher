import type { Hit } from "./ipc";
import { state } from "./state";
import { categoryLabel, t } from "./i18n";
import { resultActionFor, resultActionTitle, type ResultAction } from "./result-actions";
import {
  RESULT_CELL_TOOLTIP_DELAY_MS,
  placeTooltip,
  resultCellTooltip,
  resultDirText,
} from "./cell-tooltip";
const ROW_H = 32;
const OVERSCAN = 6;

// #344: 20px inline action slots at the end of the name / dir text. Icons are
// decorative; title & aria-label reuse the existing i18n keys.
const ICON_OPEN_FILE =
  `<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M14 4h6v6"/><path d="M20 4 10 14"/><path d="M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/></svg>`;
const ICON_REVEAL_DIR =
  `<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>`;

function actionButtonHtml(action: ResultAction, icon: string): string {
  const label = esc(resultActionTitle(action));
  return `<button type="button" class="row-act" data-action="${action}" title="${label}" aria-label="${label}">${icon}</button>`;
}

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

export class VirtualTable {
  private scroll: HTMLElement;
  private rows: HTMLElement;
  private spacer: HTMLElement;
  private empty: HTMLElement;
  private onPick: (index: number) => void;
  private onAction: (action: ResultAction, path: string) => void;
  private raf = 0;
  private tip: HTMLElement;
  private tipCell: HTMLElement | null = null;
  private tipTimer: number | undefined;
  private pointerX = 0;
  private pointerY = 0;

  constructor(
    onPick: (index: number) => void,
    onAction: (action: ResultAction, path: string) => void,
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
    this.onAction = onAction;

    const tip = document.createElement("div");
    tip.id = "cell-tooltip";
    tip.className = "cell-tooltip";
    tip.setAttribute("role", "tooltip");
    tip.hidden = true;
    document.body.appendChild(tip);
    this.tip = tip;
    window.addEventListener("blur", () => this.hideTooltip());

    this.rows.addEventListener("mouseover", (e) => this.onRowsMouseOver(e));
    this.rows.addEventListener("mouseout", (e) => this.onRowsMouseOut(e));
    this.rows.addEventListener("mousemove", (e) => {
      this.pointerX = e.clientX;
      this.pointerY = e.clientY;
    });

    // No near-end fetch (#71): the whole result set is already in `state.rows`,
    // scrolling is pure virtualization.
    scroll.addEventListener("scroll", () => {
      this.hideTooltip();
      if (this.raf) return;
      this.raf = requestAnimationFrame(() => {
        this.raf = 0;
        this.render();
      });
    });
    scroll.addEventListener("click", (e) => {
      const target = e.target as HTMLElement;
      const action = resultActionFor(target.closest<HTMLElement>("[data-action]")?.dataset.action);
      if (action) {
        const row = target.closest<HTMLElement>(".row");
        const hit = state.rows[Number(row?.dataset.idx)];
        if (hit) {
          // #344: never bubble into row selection / preview loading.
          e.stopPropagation();
          e.preventDefault();
          this.onAction(action, hit.path);
        }
        return;
      }
      const row = target.closest<HTMLElement>(".row");
      if (!row) return;
      const idx = Number(row.dataset.idx);
      if (Number.isNaN(idx)) return;
      this.onPick(idx);
    });
  }
  private onRowsMouseOver(e: MouseEvent): void {
    const target = e.target;
    if (!(target instanceof Element)) return;
    // 行内打开/定位按钮保留自己的原生 title，不弹单元格提示。
    if (target.closest(".row-act")) {
      this.hideTooltip();
      return;
    }
    const cell = target.closest<HTMLElement>(".col-name, .col-dir");
    const kind = cell?.classList.contains("col-name") ? "name" : "dir";
    if (!cell || !this.rows.contains(cell)) {
      this.hideTooltip();
      return;
    }
    if (cell === this.tipCell) return;
    this.hideTooltip();
    this.tipCell = cell;
    this.pointerX = e.clientX;
    this.pointerY = e.clientY;
    const row = cell.closest<HTMLElement>(".row");
    const idx = Number(row?.dataset.idx);
    const hit = Number.isNaN(idx) ? undefined : state.rows[idx];
    if (!hit) {
      this.tipCell = null;
      return;
    }
    const text = resultCellTooltip(hit, kind);
    if (!text) {
      this.tipCell = null;
      return;
    }
    this.tipTimer = window.setTimeout(() => {
      this.tipTimer = undefined;
      if (this.tipCell !== cell) return;
      this.showTooltip(text);
    }, RESULT_CELL_TOOLTIP_DELAY_MS);
  }

  private onRowsMouseOut(e: MouseEvent): void {
    const cell = this.tipCell;
    if (!cell) return;
    const related = e.relatedTarget;
    if (related instanceof Node && cell.contains(related)) return;
    this.hideTooltip();
  }

  private showTooltip(text: string): void {
    this.tip.textContent = text;
    this.tip.hidden = false;
    const rect = this.tip.getBoundingClientRect();
    const pos = placeTooltip(
      this.pointerX,
      this.pointerY,
      rect.width,
      rect.height,
      window.innerWidth,
      window.innerHeight,
    );
    this.tip.style.left = `${pos.left}px`;
    this.tip.style.top = `${pos.top}px`;
  }

  private hideTooltip(): void {
    if (this.tipTimer !== undefined) {
      window.clearTimeout(this.tipTimer);
      this.tipTimer = undefined;
    }
    this.tipCell = null;
    this.tip.hidden = true;
  }

  render(): void {
    this.hideTooltip();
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
          `<span class="col-name"><span class="cell-text">${esc(h.name)}</span>${actionButtonHtml("openFile", ICON_OPEN_FILE)}</span>` +
          `<span class="col-dir"><span class="cell-text">${esc(resultDirText(h.path))}</span>${actionButtonHtml("revealDir", ICON_REVEAL_DIR)}</span>` +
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
