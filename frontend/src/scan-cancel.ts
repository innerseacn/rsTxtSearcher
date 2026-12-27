import { t } from "./i18n.ts";
import type { Progress } from "./ipc.ts";

/** #345: how long the status bar keeps the cancelled hint + resume button. */
export const CANCEL_NOTICE_MS = 8000;

export type ProgressEventOutcome =
  | { kind: "running"; progress: Progress }
  | { kind: "done" }
  | { kind: "cancelled"; indexed: number };

/** A terminal progress event hides the bar; `done` and `cancelled` are
 *  mutually exclusive on the wire, and `cancelled` carries the count already
 *  committed before the round stopped. */
export function resolveProgressEvent(p: Progress): ProgressEventOutcome {
  if (p.cancelled) return { kind: "cancelled", indexed: p.files_indexed };
  if (p.done) return { kind: "done" };
  return { kind: "running", progress: p };
}

/** #348: only a running full scan round has a cancel point. Plugin
 *  re-extraction emits progress with `cancellable: false`; checking the event
 *  itself avoids the 3-second status-poll race. */
export function canCancelProgress(p: Progress | null): boolean {
  return p !== null && p.cancellable && !p.done && !p.cancelled;
}

export function cancellingText(): string {
  return t("cancellingScan");
}

export function cancelNoticeText(indexed: number): string {
  return t("scanCancelled", { n: indexed });
}
