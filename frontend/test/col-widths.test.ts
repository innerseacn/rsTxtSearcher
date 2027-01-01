import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import {
  COL_DEFAULT,
  COL_GAP,
  COL_MAX,
  COL_MIN,
  COL_PAD_X,
  colGridMin,
  colTemplate,
  clampColWidth,
  normalizeColWidths,
} from "../src/col-widths.ts";

test("column widths clamp to per-column min/max and round", () => {
  assert.equal(clampColWidth("name", 10), COL_MIN.name);
  assert.equal(clampColWidth("name", 99999), COL_MAX);
  assert.equal(clampColWidth("size", 100.4), 100);
  assert.equal(clampColWidth("mtime", Number.NaN), COL_DEFAULT.mtime);
  assert.equal(clampColWidth("type", Number.POSITIVE_INFINITY), COL_DEFAULT.type);
});

test("normalizeColWidths falls back for missing or invalid entries", () => {
  const out = normalizeColWidths({ name: 320, dir: 10, type: "wide", bogus: 999 });
  assert.deepEqual(out, {
    name: 320,
    dir: COL_MIN.dir,
    type: COL_DEFAULT.type,
    mtime: COL_DEFAULT.mtime,
    size: COL_DEFAULT.size,
  });
  assert.deepEqual(normalizeColWidths(null), COL_DEFAULT);
  assert.deepEqual(normalizeColWidths("bad"), COL_DEFAULT);
});

test("colTemplate emits fixed px tracks in column order", () => {
  const tpl = colTemplate({ name: 300, dir: 200, type: 70, mtime: 160, size: 100 });
  assert.equal(tpl, "300px 200px 70px 160px 100px");
  assert.ok(colTemplate({ ...COL_DEFAULT, name: 1 }).startsWith(`${COL_MIN.name}px `));
  assert.equal(colTemplate(COL_DEFAULT), "240px 260px 64px 140px 90px");
});

test("colGridMin covers fixed columns plus gap and horizontal padding", () => {
  assert.equal(COL_GAP, 6);
  assert.equal(COL_PAD_X, 12);
  assert.equal(colGridMin(COL_DEFAULT), 794 + 6 * 4 + 12 * 2);
  assert.equal(colGridMin({ ...COL_DEFAULT, name: 400 }), 954 + 6 * 4 + 12 * 2);
});

test("COL_GAP / COL_PAD_X 与 styles.css 的网格间距和 --grid-min 回退值一致", () => {
  const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8");
  assert.match(css, /--sp-3:\s*12px;/);
  assert.match(css, /#table-head, \.row \{[\s\S]*?gap: 6px; padding: 0 var\(--sp-3\);/);
  assert.match(css, /#table-grid \{ min-width: var\(--grid-min, 842px\); \}/);
  assert.equal(COL_GAP, 6);
  assert.equal(COL_PAD_X, 12);
  assert.equal(colGridMin(COL_DEFAULT), 842);
});
