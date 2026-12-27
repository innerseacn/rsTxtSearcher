import { test } from "node:test";
import assert from "node:assert/strict";

import { readFileSync } from "node:fs";
import { TABLE_ROW_H, TEXT_ROW_H, firstNumberAtLeast, minimapFallbackRowHeight } from "../src/preview-derive.ts";
import { initialSourceFromHint, previewClassification, progressContext } from "../src/preview-progress.ts";
import type { PreviewHintOut } from "../src/ipc.ts";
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

/** The backend's own core::preview::preview_hint test table is the single
 *  source of truth for category + serves_disk_text per extension; the frontend
 *  test consumes it instead of duplicating an extension->source whitelist. */
interface BackendHintCase {
  name: string;
  category: string;
  canTable: boolean;
  diskText: boolean;
  isPdf: boolean;
}
function backendHintCases(): BackendHintCase[] {
  const src = readFileSync(new URL("../../crates/core/src/preview.rs", import.meta.url), "utf8");
  const body = src.split("fn preview_hint_is_the_single_source_of_truth_for_disk_text_and_extract()")[1];
  assert.ok(body, "core preview_hint test exists");
  const rows = [...body.matchAll(/\("([^"]+)",\s*"([^"]+)",\s*(true|false),\s*(true|false),\s*(true|false)\)/g)];
  assert.ok(rows.length >= 10, "core declares the hint cases");
  return rows.map(([, name, category, canTable, diskText, isPdf]) => ({
    name, category, canTable: canTable === "true", diskText: diskText === "true", isPdf: isPdf === "true",
  }));
}
function hintOut(c: BackendHintCase): PreviewHintOut {
  return { category: c.category, can_table: c.canTable, disk_text: c.diskText, is_pdf: c.isPdf };
}

test("classification maps backend Category without an initialSource guess table (#349)", () => {
  assert.deepEqual(previewClassification("sheet"), { canTable: true, defaultMode: "table" });
  for (const cat of ["text", "code", "word", "slides", "pdf", "email", "archive", "other", undefined]) {
    assert.deepEqual(previewClassification(cat), { canTable: false, defaultMode: "text" });
  }
});

test("initial source and progress stage come from backend preview_hint cases (#349)", () => {
  const cases = backendHintCases();
  const byName = new Map(cases.map((c) => [c.name, c]));
  for (const required of ["a.et", "a.xls", "a.xlsx", "a.csv", "a.tsv", "a.pdf", "a.docx", "a.txt"]) {
    assert.ok(byName.has(required), `core declares ${required}`);
  }
  // Assert the real backend classification/source verdicts (.et/.xls/.xlsx ->
  // extract, csv/tsv -> disk, pdf/docx -> extract, txt -> reading).
  const expectedDiskText: Record<string, boolean> = {
    "a.et": false, "a.xls": false, "a.xlsx": false,
    "a.csv": true, "a.tsv": true,
    "a.pdf": false, "a.docx": false,
    "a.txt": true,
  };
  for (const c of cases) {
    const hint = hintOut(c);
    const classification = previewClassification(hint.category);
    const initialSource = initialSourceFromHint(hint);
    assert.equal(classification.canTable, hint.can_table, c.name);
    assert.equal(classification.defaultMode, hint.can_table ? "table" : "text", c.name);
    assert.equal(initialSource, c.diskText ? "disk" : "extract", c.name);
    // Text mode progress (including switching away from the default table mode
    // on a binary workbook) follows the backend hint, never the sheet category.
    assert.equal(
      progressContext("text", initialSource, false, false).stage,
      c.diskText ? "reading" : "extract",
      c.name,
    );
    if (c.canTable) {
      assert.equal(progressContext(classification.defaultMode, initialSource, false, false).stage, "parsing-table", c.name);
    }
    if (c.name in expectedDiskText) assert.equal(c.diskText, expectedDiskText[c.name], c.name);
  }
  // .et is a binary workbook: text mode must report the one-shot extract stage
  // via the backend hint, while csv/tsv stay on the disk path.
  const et = hintOut(byName.get("a.et")!);
  assert.equal(previewClassification(et.category).defaultMode, "table");
  assert.equal(progressContext("text", initialSourceFromHint(et), false, false).stage, "extract");
  assert.equal(progressContext("text", initialSourceFromHint(hintOut(byName.get("a.csv")!)), false, false).stage, "reading");
});

test("backend core declares serves_disk_text as the single disk/extract rule (#349)", () => {
  const src = readFileSync(new URL("../../crates/core/src/preview.rs", import.meta.url), "utf8");
  assert.match(src, /pub fn serves_disk_text\(path: &str\) -> bool/);
  assert.match(src, /Category::Word \| Category::Slides \| Category::Pdf => false/);
  assert.match(src, /Category::Sheet => is_delimited_sheet\(path\)/);
  const cat = readFileSync(new URL("../../crates/core/src/category.rs", import.meta.url), "utf8");
  assert.match(cat, /Some\("xls" \| "et"\) => Some\(SheetFormat::Xls\)/);
  assert.match(cat, /assert_eq!\(declared_sheet\(Path::new\("\/t\/a.et"\)\), Some\(SheetFormat::Xls\)\)/);
  assert.match(cat, /assert_eq!\(cat\("\/a\/b.et"\), Category::Sheet\)/);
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