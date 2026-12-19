/**
 * #299 — UI 判定口径：扫描件说明只由 IPC 的 source 标记驱动。
 *
 * FailuresPanel.vue 不得再用 group/ext 启发式：无 extractor 的 jpg/png 同样落在
 * image 组，却不是扫描件。这里用纯函数钉死三种来源的判定，不需要 WebView。
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { isScannedPdfRow, type UnindexedFileRow } from "../src/ipc.ts";

function row(source: string): UnindexedFileRow {
  return {
    name: "x",
    path: "/x",
    ext: "pdf",
    group: "image",
    source,
    size: 1,
    mtime: 0,
    reason: null,
    detail: null,
    failed_at: null,
    seen_at: null,
  };
}

test("只有 no_text_layer 来源才判为扫描件", () => {
  assert.equal(isScannedPdfRow(row("no_text_layer")), true);
  assert.equal(isScannedPdfRow(row("coverage")), false);
  assert.equal(isScannedPdfRow(row("failed")), false);
  // 即便 ext 是 pdf、group 是 image，coverage/failed 也不加扫描件说明。
  assert.equal(isScannedPdfRow({ ...row("coverage"), ext: "pdf" }), false);
});
