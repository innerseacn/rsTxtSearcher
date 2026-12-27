import { test } from "node:test";
import assert from "node:assert/strict";

import { setLang } from "../src/i18n.ts";
import type { Progress } from "../src/ipc.ts";
import {
  CANCEL_NOTICE_MS,
  canCancelProgress,
  cancelNoticeText,
  cancellingText,
  resolveProgressEvent,
} from "../src/scan-cancel.ts";

const base: Progress = {
  files_seen: 10,
  files_total: 100,
  files_indexed: 7,
  files_skipped: 2,
  files_removed: 0,
  files_failed: 1,
  files_unsupported: 0,
  unsupported_exts: 0,
  files_unsupported_removed: 0,
  elapsed_secs: 1.5,
  eta_secs: 12,
  done: false,
  cancelled: false,
  cancellable: true,
};

test("cancelled and done are terminal: neither keeps the progress bar visible", () => {
  assert.deepEqual(resolveProgressEvent(base), { kind: "running", progress: base });
  assert.deepEqual(resolveProgressEvent({ ...base, done: true }), { kind: "done" });
  assert.deepEqual(resolveProgressEvent({ ...base, cancelled: true, files_indexed: 42 }), {
    kind: "cancelled",
    indexed: 42,
  });
  // Cancelled wins if both flags ever arrive together: the bar must hide.
  assert.equal(
    resolveProgressEvent({ ...base, done: true, cancelled: true, files_indexed: 5 }).kind,
    "cancelled"
  );
});

test("#348: cancel button visibility follows the progress source, not status polling", () => {
  // A normal scan round is cancellable while running.
  assert.equal(canCancelProgress(base), true);
  // Plugin old-file re-extraction reuses scan_progress but has no cancel point.
  const reextract: Progress = { ...base, cancellable: false, files_total: 12 };
  assert.equal(canCancelProgress(reextract), false);
  assert.deepEqual(resolveProgressEvent(reextract), { kind: "running", progress: reextract });
  assert.deepEqual(resolveProgressEvent({ ...reextract, done: true }), { kind: "done" });
  // Terminal events never leave the button visible, whatever the source.
  assert.equal(canCancelProgress(null), false);
  assert.equal(canCancelProgress({ ...base, done: true }), false);
  assert.equal(canCancelProgress({ ...base, cancelled: true }), false);
  assert.equal(canCancelProgress({ ...reextract, done: true }), false);
  assert.equal(canCancelProgress({ ...reextract, cancelled: true }), false);
});

test("cancelled status hint and cancelling label render in zh and en", () => {
  assert.equal(CANCEL_NOTICE_MS, 8000);
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = { documentElement: { lang: "" } };
  try {
    setLang("zh");
    assert.equal(cancellingText(), "正在取消索引…");
    assert.equal(cancelNoticeText(42), "索引已取消 · 已入库 42 个文件，剩余文件下次扫描继续");
    setLang("en");
    assert.equal(cancellingText(), "Cancelling index…");
    assert.equal(
      cancelNoticeText(42),
      "Indexing cancelled · 42 files indexed; the rest will continue on the next scan"
    );
  } finally {
    setLang("zh");
    if (prevDoc === undefined) delete (globalThis as { document?: unknown }).document;
    else (globalThis as { document?: unknown }).document = prevDoc;
  }
});
