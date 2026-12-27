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

export function cancellingText(): string {
  return t("cancellingScan");
}

export function cancelNoticeText(indexed: number): string {
  return t("scanCancelled", { n: indexed });
}
