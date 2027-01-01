/** Pure state derivation for the `plugin_bootstrap_progress` Tauri event
 *  (#OCR progress, variant A: inline button progress). */

export type BootstrapPhase = "download" | "verify" | "extract" | "mark" | "done" | "error";

/** Wire shape emitted by `plugin_bootstrap` in crates/app/src/ipc/plugins.rs. */
export interface BootstrapProgressEvent {
  id: string;
  phase: BootstrapPhase | string;
  index: number;
  total: number;
  component: string;
  bytes: number;
  total_bytes: number;
  percent: number;
  elapsed_ms: number;
  message?: string;
}

export interface BootstrapProgressState {
  id: string;
  phase: string;
  index: number;
  total: number;
  component: string;
  percent: number;
  elapsedMs: number;
  message: string | null;
  /** Timestamp of the last accepted event (performance.now()), for stall detection. */
  lastEventAt: number;
}

/** No new progress event for this long => the button switches to warn/stalled. */
export const BOOTSTRAP_STALL_MS = 20_000;

export interface BootstrapProgressView {
  active: boolean;
  stalled: boolean;
  /** Marquee before the first event; frozen fill once stalled. */
  indeterminate: boolean;
  percent: number | null;
  index: number;
  total: number;
  phase: string;
  component: string;
  message: string | null;
  elapsedMs: number;
  waitedMs: number;
}

function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, value));
}

/** Merge one event into a plugin's progress state. Foreign ids are ignored;
 *  `done`/`error` are terminal and clear the state. Index and percent are
 *  monotonic within a run so a delayed/out-of-order event never moves the fill
 *  backwards. */
export function mergeBootstrapProgress(
  current: BootstrapProgressState | null,
  event: BootstrapProgressEvent,
  nowMs: number,
  activeId: string,
): BootstrapProgressState | null {
  if (event.id !== activeId) return current;
  if (event.phase === "done" || event.phase === "error") return null;
  const base = current?.id === activeId ? current : null;
  return {
    id: activeId,
    phase: event.phase,
    index: clamp(Math.max(event.index, base?.index ?? 0), 0, event.total > 0 ? event.total : Number.MAX_SAFE_INTEGER),
    total: Math.max(event.total, base?.total ?? 0),
    component: event.component,
    percent: clamp(Math.max(event.percent, base?.percent ?? 0), 0, 100),
    elapsedMs: Math.max(event.elapsed_ms, base?.elapsedMs ?? 0),
    message: event.message ?? null,
    lastEventAt: nowMs,
  };
}

/** Derive the button view from the current state + wall clock. Pure: the
 *  caller owns the timer that refreshes `nowMs`. */
export function deriveBootstrapProgressView(input: {
  running: boolean;
  state: BootstrapProgressState | null;
  startedAtMs: number;
  nowMs: number;
  stallMs?: number;
}): BootstrapProgressView {
  const state = input.running ? input.state : null;
  const stallMs = input.stallMs ?? BOOTSTRAP_STALL_MS;
  const base = state ? state.lastEventAt : input.startedAtMs;
  const waitedMs = input.running ? Math.max(0, input.nowMs - base) : 0;
  const stalled = input.running && waitedMs >= stallMs;
  const indeterminate = input.running && !stalled && state === null;
  return {
    active: input.running,
    stalled,
    indeterminate,
    percent: state === null ? null : clamp(state.percent, 0, 100),
    index: state?.index ?? 0,
    total: state?.total ?? 0,
    phase: state?.phase ?? "",
    component: state?.component ?? "",
    message: state?.message ?? null,
    elapsedMs: state === null ? waitedMs : state.elapsedMs,
    waitedMs,
  };
}

/** `k/22` component count shown beside the phase text. */
export function formatBootstrapCount(index: number, total: number): string {
  const t = Math.max(0, Math.floor(total));
  const i = clamp(Math.floor(index), 0, t > 0 ? t : Number.MAX_SAFE_INTEGER);
  return `${i}/${t}`;
}

/** Seconds with one decimal below a minute, `XmXXs` above (matches prototype). */
export function formatBootstrapDuration(ms: number): string {
  const secs = Math.max(0, ms) / 1000;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  return `${Math.floor(secs / 60)}m${String(Math.floor(secs % 60)).padStart(2, "0")}s`;
}
