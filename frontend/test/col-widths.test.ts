import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import {
  COL_DEFAULT,
  COL_DEFAULT_TEMPLATE,
  COL_GAP,
  COL_MAX,
  COL_MIN,
  COL_PAD_X,
  colGridMin,
  colTemplate,
  clampColWidth,
  normalizeColWidths,
} from "../src/col-widths.ts";

const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8");

test("column widths clamp to per-column min/max and round", () => {
  assert.equal(clampColWidth("name", 10), COL_MIN.name);
  assert.equal(clampColWidth("name", 99999), COL_MAX);
  assert.equal(clampColWidth("size", 100.4), 100);
  assert.equal(clampColWidth("mtime", Number.NaN), COL_DEFAULT.mtime);
  assert.equal(clampColWidth("type", Number.POSITIVE_INFINITY), COL_DEFAULT.type);
});

test("normalizeColWidths keeps only overridden columns", () => {
  assert.deepEqual(
    normalizeColWidths({ name: 320, dir: 10, type: "wide", bogus: 999 }),
    { name: 320, dir: COL_MIN.dir },
  );
  assert.deepEqual(normalizeColWidths(null), {});
  assert.deepEqual(normalizeColWidths("bad"), {});
  // 兼容旧版全列固定 px 持久化：未拖动的默认列回落自适应
  assert.deepEqual(normalizeColWidths(COL_DEFAULT), {});
});

test("colTemplate defaults to pre-drag adaptive fr template and only fixes dragged columns", () => {
  assert.equal(COL_DEFAULT_TEMPLATE, "minmax(110px, 2.2fr) minmax(90px, 2.4fr) 56px 124px 76px");
  assert.equal(colTemplate({}), COL_DEFAULT_TEMPLATE);
  assert.equal(colTemplate({ name: 300 }), "300px minmax(90px, 2.4fr) 56px 124px 76px");
  assert.equal(
    colTemplate({ name: 300, size: 100 }),
    "300px minmax(90px, 2.4fr) 56px 124px 100px",
  );
  assert.ok(colTemplate({ name: 1 }).startsWith(`${COL_MIN.name}px `));
  // 重置（删除覆盖键）回到自适应默认
  assert.equal(colTemplate({ name: undefined }), COL_DEFAULT_TEMPLATE);
});

test("colGridMin stays at minimum content width until columns are dragged wider", () => {
  assert.equal(COL_GAP, 6);
  assert.equal(COL_PAD_X, 12);
  assert.equal(colGridMin({}), 110 + 90 + 56 + 124 + 76 + 6 * 4 + 12 * 2);
  assert.equal(colGridMin({}), 504);
  assert.equal(colGridMin({ name: 400 }), 504 + (400 - 110));
});

test("CSS pin: 默认模板、--grid-min 回退、常驻 accent 把手与表头不裁切一致", () => {
  assert.match(css, /--sp-3:\s*12px;/);
  assert.match(css, /#table-head, \.row \{[\s\S]*?grid-template-columns: var\(--col-template, minmax\(110px, 2\.2fr\) minmax\(90px, 2\.4fr\) 56px 124px 76px\);\s*gap: 6px; padding: 0 var\(--sp-3\);/);
  assert.match(css, /#table-grid \{ min-width: var\(--grid-min, 504px\); \}/);
  assert.equal(colGridMin({}), 504);
  assert.equal(COL_GAP, 6);
  assert.equal(COL_PAD_X, 12);

  // 极简 B 把手：6px 间隙中央常驻 2px --accent 细条，静态即 accent、hover 不变色
  assert.match(css, /#table-head \.col-resizer \{[^}]*right: -8px; width: 10px;[^}]*\}/);
  const resizerAfter = css.match(/#table-head \.col-resizer::after \{([^}]*)\}/)?.[1] ?? "";
  assert.match(resizerAfter, /left:\s*4px;/);
  assert.match(resizerAfter, /width:\s*2px;/);
  assert.match(resizerAfter, /background:\s*var\(--accent\);/);
  assert.doesNotMatch(resizerAfter, /\b(?:opacity|transition)\s*:/);
  assert.doesNotMatch(css, /\.col-resizer::after[^{]*\{[^}]*\b(?:opacity|transition)\s*:/);
  assert.doesNotMatch(css, /\.col-resizer:hover[^{]*\{[^}]*(?:opacity|background|color|border-color)\s*:/);
  assert.doesNotMatch(css, /opacity:\s*0;\s*transition:\s*opacity/);

  // 表头 [data-sort] 不裁切把手，overflow:hidden 仅作用于行单元格
  assert.match(css, /#table-head \[data-sort\] \{[^}]*overflow: visible;/);
  assert.match(css, /#table-head \.col-name, #table-head \.col-dir \{[^}]*display:\s*flex;[^}]*align-items:\s*center;[^}]*gap:\s*2px;[^}]*min-width:\s*0;[^}]*overflow:\s*visible;/);
  assert.match(css, /\.row \.col-name, \.row \.col-dir \{[^}]*overflow: hidden;/);
  assert.doesNotMatch(css, /\.col-name,\s*\.col-dir \{[^}]*overflow:\s*hidden/);
  assert.match(css, /#table-head \.col-label \{[^}]*text-overflow: ellipsis;/);
});
