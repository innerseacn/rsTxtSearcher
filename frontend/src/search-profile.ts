/**
 * #290: browser-side search telemetry. Mirrors the Rust gate shape:
 * opt-in via `?profile=1` in the URL or the `rstxt-search-profile`
 * localStorage key (set to "0" to force off). Read once per page load.
 * When off, no performance.now() call and no console line.
 */
const GATE_KEY = "rstxt-search-profile";
let cached: boolean | undefined;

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
