import { test } from "node:test";
import assert from "node:assert/strict";

import {
  PREVIEW_PROGRESS_DELAY_MS,
  derivePreviewProgress,
  formatProgressBytes,
  progressContext,
} from "../src/preview-progress.ts";
import { setLang, t } from "../src/i18n.ts";

const base = {
  active: true,
  shown: true,
  stage: "reading" as const,
  unit: "bytes" as const,
  loaded: 0,
  total: null,
};

test("250ms delay suppresses the strip for short loads", () => {
  assert.equal(PREVIEW_PROGRESS_DELAY_MS, 250);
  const hidden = derivePreviewProgress({ ...base, shown: false, loaded: 1024, total: 4096 });
  assert.equal(hidden.visible, false);
  assert.equal(hidden.percent, null);
  const done = derivePreviewProgress({ ...base, active: false, loaded: 4096, total: 4096 });
  assert.equal(done.visible, false);
});

test("unknown total stays indeterminate with no percentage or ETA", () => {
  const p = derivePreviewProgress({ ...base, loaded: 2048, total: null });
  assert.equal(p.visible, true);
  assert.equal(p.indeterminate, true);
  assert.equal(p.percent, null);
  assert.equal(p.loaded, 2048);
});

test("known totals give monotonic clamped 0..100 percentages", () => {
  const a = derivePreviewProgress({ ...base, loaded: 100, total: 1000 });
  assert.equal(a.indeterminate, false);
  assert.equal(a.percent, 10);
  const b = derivePreviewProgress({ ...base, loaded: 500, total: 1000, previousPercent: a.percent });
  assert.equal(b.percent, 50);
  const c = derivePreviewProgress({ ...base, loaded: 9999, total: 1000, previousPercent: b.percent });
  assert.equal(c.percent, 100);
  assert.equal(c.loaded, 1000);
  const d = derivePreviewProgress({ ...base, loaded: 10, total: 1000, previousPercent: 80 });
  assert.equal(d.percent, 80); // monotonic, never regresses
  const z = derivePreviewProgress({ ...base, loaded: 10, total: 0 });
  assert.equal(z.indeterminate, true);
  assert.equal(z.percent, null);
});

test("stage and unit derive from mode, backend source, content and locating (#349)", () => {
  assert.deepEqual(progressContext("table", "extract", false, false), { stage: "parsing-table", unit: "rows" });
  assert.deepEqual(progressContext("table", "disk", true, false), { stage: "next-window", unit: "rows" });
  assert.deepEqual(progressContext("table", "disk", true, true), { stage: "locating", unit: "rows" });
  assert.deepEqual(progressContext("text", "extract", false, false), { stage: "extract", unit: "bytes" });
  assert.deepEqual(progressContext("text", "disk", false, false), { stage: "reading", unit: "bytes" });
  assert.deepEqual(progressContext("text", "disk", true, true), { stage: "locating", unit: "bytes" });
});

test("formatProgressBytes formats B/KB/MB/GB", () => {
  assert.equal(formatProgressBytes(500), "500 B");
  assert.equal(formatProgressBytes(2048), "2.0 KB");
  assert.equal(formatProgressBytes(5 * 1024 * 1024), "5.0 MB");
  assert.equal(formatProgressBytes(2 * 1024 ** 3), "2.00 GB");
});

test("all progress stage and count strings exist in zh and en", () => {
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = { documentElement: { lang: "" } };
  try {
    setLang("zh");
    assert.equal(t("previewProgressReading"), "正在读取文件…");
    assert.equal(t("previewProgressExtract"), "正在读取索引正文…");
    assert.equal(t("previewProgressRows", { loaded: "1", total: "2", pct: 50 }), "1 / 2 行 · 50%");
    setLang("en");
    assert.equal(t("previewProgressReading"), "Reading file…");
    assert.equal(t("previewProgressExtract"), "Reading indexed text…");
    assert.equal(t("previewProgressRows", { loaded: "1", total: "2", pct: 50 }), "1 / 2 rows · 50%");
    assert.ok(t("previewProgressParsingTable").length > 0);
    assert.ok(t("previewProgressNextWindow").length > 0);
    assert.ok(t("previewProgressLocating").length > 0);
    assert.ok(t("previewProgressLoadedBytes", { loaded: "1 KB" }).length > 0);
    assert.ok(t("previewProgressLoadedRows", { loaded: "1" }).length > 0);
    assert.ok(t("previewProgressBytes", { loaded: "1 KB", total: "2 KB", pct: 50 }).length > 0);
  } finally {
    setLang("zh");
    if (prevDoc === undefined) delete (globalThis as { document?: unknown }).document;
    else (globalThis as { document?: unknown }).document = prevDoc;
  }
});