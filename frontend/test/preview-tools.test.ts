import { test } from "node:test";
import assert from "node:assert/strict";

import {
  bucketCounts,
  bucketOf,
  classifyLine,
  detectHeaderRow,
  escapeRegExp,
  highlightHtml,
  phraseLines,
  phrasePairs,
  snippet,
} from "../src/preview-tools.ts";

test("matchRanges is literal and case-folded", () => {
  const segs = classifyLine("Hello hello HELLO", ["hello"], "");
  assert.deepEqual(
    segs.map((s) => [s.text, s.hit]),
    [["Hello", true], [" ", false], ["hello", true], [" ", false], ["HELLO", true]],
  );
});

test("outer and inner runs are classified independently", () => {
  const segs = classifyLine("abcdef", ["bc"], "de");
  assert.deepEqual(
    segs.map((s) => [s.text, s.hit, s.inner]),
    [["a", false, false], ["bc", true, false], ["de", false, true], ["f", false, false]],
  );
});

test("overlapping outer and inner matches never bleed (exact per-char split)", () => {
  // outer "abcd" [0,4), inner "cdef" [2,6) → shared region [2,4) is both.
  const segs = classifyLine("abcdef", ["abcd"], "cdef");
  assert.deepEqual(
    segs.map((s) => [s.text, s.hit, s.inner]),
    [["ab", true, false], ["cd", true, true], ["ef", false, true]],
  );
});

test("highlightHtml escapes and tags the three states", () => {
  const html = highlightHtml("a<b>&c", ["b"], "c");
  assert.equal(html, "a&lt;<mark class=\"pv-hit\">b</mark>&gt;&amp;<mark class=\"pv-inner\">c</mark>");
  const both = highlightHtml("xy", ["xy"], "xy");
  assert.equal(both, "<mark class=\"pv-hit pv-inner pv-both\">xy</mark>");
});

test("escapeRegExp neutralizes regex metacharacters", () => {
  const parts = classifyLine("a.b.aXb", [".b"], "");
  assert.deepEqual(
    parts.map((s) => [s.text, s.hit]),
    [["a", false], [".b", true], [".aXb", false]],
  );
  assert.equal(escapeRegExp("a+b*c"), "a\\+b\\*c");
});

test("bucketOf clamps and is NaN-safe; bucketCounts tallies", () => {
  assert.equal(bucketOf(0), 0);
  assert.equal(bucketOf(0.999), 9);
  assert.equal(bucketOf(1), 9);
  assert.equal(bucketOf(-1), 0);
  assert.equal(bucketOf(NaN), 0);
  assert.deepEqual(bucketCounts([0.05, 0.15, 0.95, 0.99]), [1, 1, 0, 0, 0, 0, 0, 0, 0, 2]);
});

test("phraseLines keeps only lines with two or more distinct terms", () => {
  const rows = phraseLines(
    ["报告 A", "报告 备忘 B", "备忘 C", "报告 备忘 报告"],
    ["报告", "备忘"],
  );
  assert.deepEqual(rows, [
    { line: 2, terms: ["报告", "备忘"] },
    { line: 4, terms: ["报告", "备忘"] },
  ]);
  assert.deepEqual(phraseLines(["报告"], ["报告"]), []);
});

test("phrasePairs tallies distinct pairs, biggest first", () => {
  const rows = phraseLines(["a b c", "a b", "b c"], ["a", "b", "c"]);
  assert.deepEqual(phrasePairs(rows), [
    { pair: "a + b", n: 2 },
    { pair: "b + c", n: 2 },
    { pair: "a + c", n: 1 },
  ]);
});

test("snippet windows around the match with ellipses", () => {
  const text = "0123456789abcdefghij";
  assert.equal(snippet(text, 4, 6, 2), "…234567…");
  assert.equal(snippet("abcXYZdef", 3, 6, 20), "abcXYZdef");
});

test("detectHeaderRow finds a text header followed by numeric data", () => {
  assert.equal(
    detectHeaderRow([
      ["姓名", "年龄"],
      ["张三", "30"],
      ["李四", "25"],
    ]),
    0,
  );
  // text / numeric mixed in the header row still counts as text
  assert.equal(
    detectHeaderRow([
      ["报告", "2026"],
      ["", "12"],
    ]),
    0,
  );
  // thousands separators / percent / sign are numeric
  assert.equal(
    detectHeaderRow([
      ["Item", "Qty"],
      ["a", "1,234"],
      ["b", "+12%"],
    ]),
    0,
  );
});

test("detectHeaderRow skips leading title/blank rows", () => {
  assert.equal(
    detectHeaderRow([
      ["季度报表"],
      ["", ""],
      ["名称", "数量"],
      ["甲", "3"],
    ]),
    2,
  );
});

test("detectHeaderRow falls back to row 0 without numeric evidence", () => {
  assert.equal(detectHeaderRow([]), 0);
  assert.equal(detectHeaderRow([[]]), 0);
  assert.equal(detectHeaderRow([["", ""]]), 0);
  // all numeric: no label to treat as a header
  assert.equal(
    detectHeaderRow([
      ["1", "2"],
      ["3", "4"],
    ]),
    0,
  );
  // all text: no data row to confirm a header
  assert.equal(
    detectHeaderRow([
      ["a", "b"],
      ["c", "d"],
    ]),
    0,
  );
});
