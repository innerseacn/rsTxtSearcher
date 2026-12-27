import { test } from "node:test";
import assert from "node:assert/strict";

import { readFileSync } from "node:fs";
import { TABLE_ROW_H, TEXT_ROW_H, firstNumberAtLeast, minimapFallbackRowHeight } from "../src/preview-derive.ts";
import { previewClassification, progressContext } from "../src/preview-progress.ts";
import { windowRowsOf } from "../src/preview-tools.ts";
import { setLang, t } from "../src/i18n.ts";

/** Backend PreviewSource values (PreviewOut.source / TablePreviewOut.source).
 *  They come from rstxt_core::preview::serves_disk_text / preview_table_of. */
test("progress stage follows backend source instead of a frontend extension list (#349)", () => {
  assert.deepEqual(progressContext("text", "extract", false, false), { stage: "extract", unit: "bytes" });
  assert.deepEqual(progressContext("text", "disk", false, false), { stage: "reading", unit: "bytes" });
  assert.deepEqual(progressContext("text", "snapshot", false, false), { stage: "extract", unit: "bytes" });
  assert.deepEqual(progressContext("text", "disk", true, true), { stage: "locating", unit: "bytes" });
  assert.deepEqual(progressContext("table", "extract", false, false), { stage: "parsing-table", unit: "rows" });
  assert.deepEqual(progressContext("table", "disk", true, false), { stage: "next-window", unit: "rows" });
});

test("row heights match CSS and #343 minimap fallback 20px/25px (#349)", () => {
  assert.equal(TEXT_ROW_H, 20);
  assert.equal(TABLE_ROW_H, 25);
});

test("no-parent-directory label is translated in zh and en (#349)", () => {
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = { documentElement: { lang: "" } };
  try {
    setLang("zh");
    assert.equal(t("previewNoParentDir"), "（无父目录）");
    setLang("en");
    assert.equal(t("previewNoParentDir"), "(no parent directory)");
  } finally {
    setLang("zh");
    if (prevDoc === undefined) delete (globalThis as { document?: unknown }).document;
    else (globalThis as { document?: unknown }).document = prevDoc;
  }
});

test("firstNumberAtLeast keeps its sorted-array binary-search contract (#349)", () => {
  assert.equal(firstNumberAtLeast([], 1), 0);
  assert.equal(firstNumberAtLeast([1, 3, 5], 0), 0);
  assert.equal(firstNumberAtLeast([1, 3, 5], 3), 1);
  assert.equal(firstNumberAtLeast([1, 3, 5], 4), 2);
  assert.equal(firstNumberAtLeast([1, 3, 5], 9), 3);
});

/** Backend Category::as_str() names on Hit.category, produced by
 *  rstxt_core::category::category_for_path. This fixture pins the frontend
 *  contract against the backend vocabulary; the production frontend has no
 *  extension list of its own. */
const backendCategories: Record<string, string> = {
  et: "sheet", xls: "sheet", xlsx: "sheet", csv: "sheet", tsv: "sheet",
  pdf: "pdf", docx: "word", doc: "word", pptx: "slides", txt: "text", md: "text", rs: "code",
};

/** Backend PreviewOut.source / TablePreviewOut.source for each fixture, per
 *  rstxt_core::preview::serves_disk_text and preview_table_of. */
const backendSources: Record<string, "disk" | "extract"> = {
  et: "extract", xls: "extract", xlsx: "extract", csv: "disk", tsv: "disk",
  pdf: "extract", docx: "extract", doc: "extract", pptx: "extract",
  txt: "disk", md: "disk", rs: "disk",
};

test("classification uses backend Hit.category with no frontend extension whitelist (#349)", () => {
  assert.deepEqual(previewClassification("sheet"), { canTable: true, defaultMode: "table", initialSource: "disk" });
  for (const cat of ["pdf", "word", "slides"]) {
    assert.deepEqual(previewClassification(cat), { canTable: false, defaultMode: "text", initialSource: "extract" });
  }
  for (const cat of ["text", "code", "email", "archive", "other", undefined]) {
    assert.deepEqual(previewClassification(cat), { canTable: false, defaultMode: "text", initialSource: "disk" });
  }
});

test(".et/.xls/.xlsx/.csv/.tsv/.pdf/.docx/.txt agree with core category and source (#349)", () => {
  for (const [ext, cat] of Object.entries(backendCategories)) {
    const hint = previewClassification(cat);
    const source = backendSources[ext];
    const initialStage = progressContext(hint.defaultMode, source, false, false).stage;
    if (["et", "xls", "xlsx", "csv", "tsv"].includes(ext)) {
      assert.equal(hint.canTable, true, ext);
      assert.equal(hint.defaultMode, "table", ext);
      assert.equal(initialStage, "parsing-table", ext);
    } else {
      assert.equal(hint.canTable, false, ext);
      assert.equal(hint.defaultMode, "text", ext);
      assert.equal(initialStage, source === "extract" ? "extract" : "reading", ext);
    }
  }
  // .et is a binary workbook: text mode must report the one-shot extract stage
  // (core serves_disk_text = false), while csv/tsv stay on the disk path.
  assert.equal(progressContext("text", "extract", false, false).stage, "extract");
  assert.equal(progressContext("text", "disk", false, false).stage, "reading");
});

test("backend core declares .et as SheetFormat::Xls and Category::Sheet (#349)", () => {
  const src = readFileSync(new URL("../../crates/core/src/category.rs", import.meta.url), "utf8");
  assert.match(src, /Some\("xls" \| "et"\) => Some\(SheetFormat::Xls\)/);
  assert.match(src, /assert_eq!\(declared_sheet\(Path::new\("\/t\/a.et"\)\), Some\(SheetFormat::Xls\)\)/);
  assert.match(src, /assert_eq!\(cat\("\/a\/b.et"\), Category::Sheet\)/);
});

test("row-height constants and minimap fallback pin styles.css geometry (#349)", () => {
  const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8");
  assert.match(css, /\.pl \{ display: flex; line-height: 20px;/);
  assert.match(css, /\.pv-table td \{[\s\S]*?padding: 2px 8px; line-height: 20px;/);
  // Headless Chromium measurement: .pl = 20px, .pv-table tbody tr = 25px.
  // Table row = 20px line-height + 2px*2 padding + 1px collapsed border.
  assert.equal(20 + 2 * 2 + 1, TABLE_ROW_H);
  assert.equal(minimapFallbackRowHeight("text"), 20);
  assert.equal(minimapFallbackRowHeight("table"), 25);
  assert.equal(windowRowsOf(600, minimapFallbackRowHeight("text"), 100), 29);
  assert.equal(windowRowsOf(600, minimapFallbackRowHeight("table"), 100), 23);
});
