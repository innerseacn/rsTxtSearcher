import { test } from "node:test";
import assert from "node:assert/strict";

import {
  COL_DEFAULT,
  COL_MAX,
  COL_MIN,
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

test("colTemplate emits minmax(min, width) tracks in column order", () => {
  const tpl = colTemplate({ name: 300, dir: 200, type: 70, mtime: 160, size: 100 });
  assert.equal(
    tpl,
    `minmax(${COL_MIN.name}px, 300px) minmax(${COL_MIN.dir}px, 200px) minmax(${COL_MIN.type}px, 70px) minmax(${COL_MIN.mtime}px, 160px) minmax(${COL_MIN.size}px, 100px)`,
  );
  assert.ok(colTemplate({ ...COL_DEFAULT, name: 1 }).startsWith(`minmax(${COL_MIN.name}px, ${COL_MIN.name}px)`));
});
