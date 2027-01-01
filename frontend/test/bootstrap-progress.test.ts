import { test } from "node:test";
import assert from "node:assert/strict";

import {
  BOOTSTRAP_STALL_MS,
  deriveBootstrapProgressView,
  formatBootstrapCount,
  formatBootstrapDuration,
  mergeBootstrapProgress,
  type BootstrapProgressEvent,
  type BootstrapProgressState,
} from "../src/bootstrap-progress.ts";
import { setLang, t } from "../src/i18n.ts";

const ev = (over: Partial<BootstrapProgressEvent> = {}): BootstrapProgressEvent => ({
  id: "ocr-rapidocr",
  phase: "download",
  index: 1,
  total: 22,
  component: "onnxruntime.dll",
  bytes: 1024,
  total_bytes: 4096,
  percent: 1,
  elapsed_ms: 1200,
  ...over,
});

const viewInput = (
  state: BootstrapProgressState | null,
  nowMs: number,
  over: Partial<Parameters<typeof deriveBootstrapProgressView>[0]> = {},
) => ({
  running: true,
  state,
  startedAtMs: 0,
  nowMs,
  ...over,
});

test("merges only events for the active plugin id", () => {
  const first = mergeBootstrapProgress(null, ev({ id: "other-plugin", percent: 40 }), 100, "ocr-rapidocr");
  assert.equal(first, null);
  const state = mergeBootstrapProgress(null, ev({ percent: 10 }), 100, "ocr-rapidocr");
  assert.ok(state);
  const foreign = mergeBootstrapProgress(state, ev({ id: "other-plugin", percent: 99 }), 200, "ocr-rapidocr");
  assert.deepEqual(foreign, state);
  assert.equal(foreign?.percent, 10);
});

test("index and percent stay monotonic and clamped within a run", () => {
  let state = mergeBootstrapProgress(null, ev({ index: 3, percent: 18 }), 100, "ocr-rapidocr");
  state = mergeBootstrapProgress(state, ev({ index: 5, percent: 42, phase: "verify" }), 300, "ocr-rapidocr");
  assert.ok(state);
  assert.equal(state.index, 5);
  assert.equal(state.percent, 42);
  assert.equal(state.phase, "verify");
  state = mergeBootstrapProgress(state, ev({ index: 2, percent: 9 }), 400, "ocr-rapidocr");
  assert.equal(state?.index, 5);
  assert.equal(state?.percent, 42);
  state = mergeBootstrapProgress(state, ev({ index: 99, percent: 999 }), 500, "ocr-rapidocr");
  assert.equal(state?.index, 22);
  assert.equal(state?.percent, 100);
  assert.equal(state?.elapsedMs, 1200);
});

test("no progress events turns into stalled warn after the timeout", () => {
  assert.equal(BOOTSTRAP_STALL_MS, 20_000);
  const running = deriveBootstrapProgressView(viewInput(null, 19_999, { startedAtMs: 0 }));
  assert.equal(running.active, true);
  assert.equal(running.stalled, false);
  assert.equal(running.indeterminate, true);
  assert.equal(running.percent, null);
  assert.equal(running.waitedMs, 19_999);

  const stalled = deriveBootstrapProgressView(viewInput(null, 25_000, { startedAtMs: 0 }));
  assert.equal(stalled.active, true);
  assert.equal(stalled.stalled, true);
  assert.equal(stalled.indeterminate, false); // frozen fill, no marquee
  assert.equal(stalled.waitedMs, 25_000);
  assert.equal(stalled.elapsedMs, 25_000);
});

test("a fresh event recovers from stalled and freezes fill while stalled", () => {
  const state = mergeBootstrapProgress(null, ev({ index: 7, percent: 31, elapsed_ms: 8000 }), 1000, "ocr-rapidocr");
  const active = deriveBootstrapProgressView(viewInput(state, 5000));
  assert.equal(active.stalled, false);
  assert.equal(active.indeterminate, false);
  assert.equal(active.percent, 31);
  assert.equal(active.index, 7);
  assert.equal(active.elapsedMs, 8000);
  assert.equal(active.waitedMs, 4000);

  const stalled = deriveBootstrapProgressView(viewInput(state, 25_000));
  assert.equal(stalled.stalled, true);
  assert.equal(stalled.percent, 31); // frozen at last reported percent
  assert.equal(stalled.waitedMs, 24_000);

  const recovered = mergeBootstrapProgress(state, ev({ index: 8, percent: 36, elapsed_ms: 9000 }), 25_100, "ocr-rapidocr");
  const view = deriveBootstrapProgressView(viewInput(recovered, 25_200));
  assert.equal(view.stalled, false);
  assert.equal(view.percent, 36);
  assert.equal(view.waitedMs, 100);
});

test("done and error are terminal and clear progress state", () => {
  const state = mergeBootstrapProgress(null, ev({ percent: 55 }), 100, "ocr-rapidocr");
  assert.ok(state);
  assert.equal(mergeBootstrapProgress(state, ev({ phase: "done", percent: 100 }), 200, "ocr-rapidocr"), null);
  assert.equal(mergeBootstrapProgress(state, ev({ phase: "error" }), 200, "ocr-rapidocr"), null);
  const view = deriveBootstrapProgressView(viewInput(null, 200, { running: false }));
  assert.equal(view.active, false);
  assert.equal(view.stalled, false);
  assert.equal(view.indeterminate, false);
  assert.equal(view.percent, null);
});

test("count and duration formatting", () => {
  assert.equal(formatBootstrapCount(0, 22), "0/22");
  assert.equal(formatBootstrapCount(12, 22), "12/22");
  assert.equal(formatBootstrapCount(99, 22), "22/22");
  assert.equal(formatBootstrapDuration(0), "0.0s");
  assert.equal(formatBootstrapDuration(1240), "1.2s");
  assert.equal(formatBootstrapDuration(65_400), "1m05s");
});

test("inline progress strings exist in zh and en", () => {
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = { documentElement: { lang: "" } };
  try {
    setLang("zh");
    assert.equal(t("pluginBootstrapBtn"), "在线补齐…");
    assert.equal(t("pluginBootstrapping"), "正在下载并校验…");
    assert.equal(t("pluginBootstrapStageDownload"), "下载");
    assert.equal(t("pluginBootstrapStalled", { secs: "20.0s" }), "等待响应 · 已等待 20.0s");
    assert.equal(t("pluginBootstrapRetryBtn"), "重试");
    setLang("en");
    assert.equal(t("pluginBootstrapBtn"), "Complete online…");
    assert.equal(t("pluginBootstrapStageVerify"), "Verifying");
    assert.equal(t("pluginBootstrapStalled", { secs: "20.0s" }), "Waiting for response · waited 20.0s");
    assert.equal(t("pluginBootstrapRetryBtn"), "Retry");
    for (const key of ["pluginBootstrapStageExtract", "pluginBootstrapStageMark"] as const) {
      assert.ok(t(key).length > 0);
    }
  } finally {
    setLang("zh");
    if (prevDoc === undefined) delete (globalThis as { document?: unknown }).document;
    else (globalThis as { document?: unknown }).document = prevDoc;
  }
});
