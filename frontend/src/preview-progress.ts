import type { PreviewMode } from "./preview-session.ts";

/** Delay before the thin progress strip appears, matching App.vue's search
 *  overlay (250ms) so short loads never flash. */
export const PREVIEW_PROGRESS_DELAY_MS = 250;

export type PreviewProgressStage =
  | "reading"
  | "parsing-table"
  | "next-window"
  | "locating"
  | "extract";

export type PreviewProgressUnit = "bytes" | "rows";

export interface PreviewProgressInput {
  /** A preview request is in flight (derived from session.loading). */
  active: boolean;
  /** The 250ms delay has elapsed for this loading run. */
  shown: boolean;
  stage: PreviewProgressStage;
  unit: PreviewProgressUnit;
  /** Bytes read so far (disk) or rows loaded so far (table). */
  loaded: number;
  /** Optional total from the backend; null = unknown (indeterminate only). */
  total: number | null;
  /** Keeps the percentage from ever moving backwards across responses. */
  previousPercent?: number | null;
}

export interface PreviewProgressView {
  visible: boolean;
  stage: PreviewProgressStage;
  indeterminate: boolean;
  /** Clamped 0..100, or null when the total is unknown. Never an ETA. */
  percent: number | null;
  loaded: number;
  total: number | null;
  unit: PreviewProgressUnit;
}

/** Pure progress derivation from the current session state -- no event stream,
 *  no guessed percentage or ETA while the backend total is unknown. */
export function derivePreviewProgress(input: PreviewProgressInput): PreviewProgressView {
  if (!input.active || !input.shown) {
    return {
      visible: false,
      stage: input.stage,
      indeterminate: true,
      percent: null,
      loaded: Math.max(0, input.loaded),
      total: input.total,
      unit: input.unit,
    };
  }
  const loaded = Math.max(0, input.loaded);
  const known = input.total !== null && Number.isFinite(input.total) && input.total > 0;
  if (!known) {
    return {
      visible: true,
      stage: input.stage,
      indeterminate: true,
      percent: null,
      loaded,
      total: null,
      unit: input.unit,
    };
  }
  const total = input.total as number;
  const clampedLoaded = Math.min(total, loaded);
  let percent = Math.floor((clampedLoaded / total) * 100);
  if (Number.isFinite(percent) && input.previousPercent != null) {
    percent = Math.max(percent, Math.min(100, input.previousPercent));
  }
  percent = Math.max(0, Math.min(100, Number.isFinite(percent) ? percent : 0));
  return {
    visible: true,
    stage: input.stage,
    indeterminate: false,
    percent,
    loaded: clampedLoaded,
    total,
    unit: input.unit,
  };
}

/** Human-readable byte count for the determinate byte progress label. */
export function formatProgressBytes(bytes: number): string {
  const n = Math.max(0, bytes);
  if (n < 1024) return Math.round(n) + " B";
  if (n < 1024 * 1024) return (n / 1024).toFixed(1) + " KB";
  if (n < 1024 * 1024 * 1024) return (n / (1024 * 1024)).toFixed(1) + " MB";
  return (n / (1024 * 1024 * 1024)).toFixed(2) + " GB";
}

/** Stage and unit implied by the session state -- derived, never pushed as an
 *  event. `extract` covers one-shot extraction / snapshot bodies. */
export function progressContext(
  mode: PreviewMode,
  ext: string,
  hasContent: boolean,
  locating: boolean,
): { stage: PreviewProgressStage; unit: PreviewProgressUnit } {
  if (mode === "table") {
    return { stage: locating ? "locating" : hasContent ? "next-window" : "parsing-table", unit: "rows" };
  }
  const oneShot = new Set(["pdf", "doc", "docx", "ppt", "pptx", "xls", "xlsx", "odt", "ods", "odp"]);
  const initial = oneShot.has(ext.toLowerCase()) ? "extract" : "reading";
  return {
    stage: locating ? "locating" : hasContent ? "next-window" : initial,
    unit: "bytes",
  };
}
