/**
 * #290/#302: browser-side search telemetry, collapsed into one tracing module.
 * Mirrors the Rust gate shape: opt-in via `?profile=1` in the URL or the
 * `rstxt-search-profile` localStorage key (set to "0" to force off). Read once
 * per page load. When off, no performance.now() call and no console line.
 *
 * #302: this module is the single deep module for search tracing. It owns the
 * wire-format stage names, the gate, the alternating floor probe and the ping
 * adapter. Call sites (state.ts / main.ts) consume a facade and make zero
 * telemetry decisions — they only supply ping/business work as adapters.
 */
const GATE_KEY = "rstxt-search-profile";
let cached: boolean | undefined;
let probeTurn = 0;

function readFlag(): string | null {
  try {
    const stored = localStorage.getItem(GATE_KEY);
    if (stored !== null) return stored;
  } catch { /* no localStorage (test / non-browser) */ }
  try {
    return new URLSearchParams(window.location.search).get("profile");
  } catch { return null; }
}

export function searchProfileOn(): boolean {
  if (cached === undefined) {
    const flag = readFlag();
    cached = flag !== null && flag !== "0";
  }
  return cached;
}

export function profileStart(): number {
  return searchProfileOn() ? performance.now() : 0;
}

/** #295: the zero-work ping probe alternates before / after the search so the
 *  "first message after idle is more expensive" effect cannot bias the floor.
 *  Pure so the sampling policy is testable without a running WebView. */
export function floorProbeFirst(searchTurn: number): boolean {
  return searchTurn % 2 === 1;
}

/** #295: the floor probe is diagnostic only. A rejected ping is swallowed here
 *  and never reaches the caller's result-state path (no patch, no renderEmpty,
 *  no rethrow). ping + the success callback are injected so the isolation is
 *  testable without a WebView — state.ts itself cannot be imported under node
 *  because it uses bundler-only extensionless specifiers. */
export async function runFloorProbe(
  ping: () => Promise<unknown>,
  onSuccess: (startedAt: number) => void,
): Promise<void> {
  const startedAt = profileStart();
  try {
    await ping();
    onSuccess(startedAt);
  } catch {
    // Probe failure is invisible by design.
  }
}

export function formatProfileLine(
  stage: string,
  elapsedUs: number,
  detail = "",
): string {
  return `[search-profile] ${stage}=${elapsedUs}us${detail}`;
}

export function profileLog(stage: string, startedAt: number, detail = ""): void {
  if (!searchProfileOn()) return;
  const us = Math.round((performance.now() - startedAt) * 1000);
  console.info(formatProfileLine(stage, us, detail));
}

/** Test-only: drop the cached gate so a test can re-read the flag. */
export function resetProfileGateForTest(): void {
  cached = undefined;
}

// ---- #302 tracing facade -------------------------------------------------

/** Wire-format stage names. Owned here so callers never spell a stage. */
export type SearchStage =
  | "ipc_floor"
  | "dispatch"
  | "ipc_roundtrip"
  | "submit_to_ipc"
  | "project_and_patch"
  | "result_painted";
export type RenderStage = "render_all" | "render_changed" | "render_table" | "preview_deferred";

/** The continuation after a successful floor probe. A failed ping never
 *  reaches it — this is the seam that keeps diagnostic failure out of the
 *  result-state path. */
export type ProbeSink = (startedAt: number) => void;

/** One fresh search's telemetry context. Every method is a semantic step: the
 *  module decides gate, stage name, alternation and timing; the caller just
 *  supplies ping / the business work. */
export interface SearchTrace {
  /** Alternating pre-dispatch probe; no-op on a probe-after turn. */
  floorBefore(onSuccess?: ProbeSink): Promise<void>;
  /** Capture the submit anchor, run the loading patch, log `dispatch`. */
  dispatch(work: () => void): void;
  /** Time the IPC invoke itself; logs `ipc_roundtrip` only on success. */
  ipc<T>(work: () => Promise<T>): Promise<T>;
  /** Non-stale response landed: log `submit_to_ipc` (submit → data total). */
  submitted(hits: number, total: number): void;
  /** Time projection + the result patch, log `project_and_patch`. */
  project(work: () => void): void;
  /** Schedule the next-frame paint marker (no-op when gated off / no rAF). */
  resultPainted(): void;
  /** Complementary post-landing probe; no-op on a probe-first turn. */
  floorAfter(onSuccess?: ProbeSink): Promise<void>;
}

const floorLog: ProbeSink = (startedAt) => logStage("ipc_floor", startedAt);

/** Typed entry point for search stages — the wire format stays inside here. */
function logStage(stage: SearchStage, startedAt: number, detail?: string): void {
  profileLog(stage, startedAt, detail);
}

/** Begin one search trace. The ping adapter is injected; the module decides
 *  when to call it, on which turns, and how to swallow its failures. */
export function beginSearchTrace(ping: () => Promise<unknown>): SearchTrace {
  const enabled = searchProfileOn();
  const probeFirst = enabled && floorProbeFirst(++probeTurn);
  let submitAt = 0;
  return {
    async floorBefore(onSuccess = floorLog): Promise<void> {
      if (!probeFirst) return;
      await runFloorProbe(ping, onSuccess);
    },
    dispatch(work): void {
      submitAt = profileStart();
      work();
      logStage("dispatch", submitAt);
    },
    async ipc<T>(work: () => Promise<T>): Promise<T> {
      const t = profileStart();
      const out = await work();
      logStage("ipc_roundtrip", t);
      return out;
    },
    submitted(hits, total): void {
      logStage("submit_to_ipc", submitAt, ` hits=${hits} total=${total}`);
    },
    project(work): void {
      const t = profileStart();
      work();
      logStage("project_and_patch", t);
    },
    resultPainted(): void {
      if (!enabled || typeof requestAnimationFrame === "undefined") return;
      requestAnimationFrame(() => logStage("result_painted", submitAt));
    },
    async floorAfter(onSuccess = floorLog): Promise<void> {
      if (!enabled || probeFirst) return;
      await runFloorProbe(ping, onSuccess);
    },
  };
}

/** Run a synchronous UI render step under telemetry. Gate + stage name stay
 *  inside the module; the call site only supplies the work. */
export function traced(stage: RenderStage, work: () => void): void {
  const t = profileStart();
  work();
  profileLog(stage, t);
}
