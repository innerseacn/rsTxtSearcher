import { test } from "node:test";
import assert from "node:assert/strict";

import {
  bucketCounts,
  coocByLine,
  filterCoocHits,
  minimapSlices,
  MINIMAP_LOADING_SLICES,
  windowRowsOf,
  bucketOf,
  classifyLine,
  detectHeaderRow,
  escapeRegExp,
  highlightHtml,
  hitLinesOf,
  markNonEmptyColumns,
  previewHits,
  previewUnitLines,
  previewUnits,
  phraseLines,
  phrasePairs,
  snippet,
  stepSelectedLine,
  visibleColumns,
  type PreviewHitUnit,
  type PreviewUnitSource,
} from "../src/preview-tools.ts";
import { previewLines } from "../src/preview-session.ts";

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

// DOM baselines for #234. Captured from the pre-migration DOM path
// (`mark.pv-hit` + `document.createRange` offsets) by a throwaway oracle that
// renders with the real highlightHtml and derives ratio/snippet with the same
// formulas as collectPreviewHits. These literals are the migration contract.
// 票 #262: the units now come from `previewUnits`, so the same literals also
// pin the shared derivation the hit projection and the phrase panel consume.

test("previewHits reproduces the CRLF text-line DOM baseline", () => {
  // The raw CRLF body goes through the real previewLines (via previewUnits) —
  // the exact seam main.ts uses for text-mode units — so a CRLF split
  // regression fails here.
  const source: PreviewUnitSource = { mode: "text", text: "报告 A\r\nB 报告 报告\r\nend", rows: [] };
  const hits = previewHits(previewUnits(source), ["报告"], "", previewLines(source.text).length);
  assert.deepEqual(hits, [
    { index: 0, line: 1, ratio: 0.16666666666666666, snippet: "报告 A" },
    { index: 1, line: 2, ratio: 0.5, snippet: "B 报告 报告" },
    { index: 2, line: 2, ratio: 0.5, snippet: "B 报告 报告" },
  ]);
});

test("previewHits pins table hits per cell, not per joined row", () => {
  const source: PreviewUnitSource = {
    mode: "table",
    text: "",
    rows: [
      ["alpha 报告 beta", "gamma 报告"],
      ["报告", "x 报告 y"],
    ],
  };
  const hits = previewHits(previewUnits(source), ["报告"], "", source.rows.length);
  assert.deepEqual(hits, [
    { index: 0, line: 1, ratio: 0.25, snippet: "alpha 报告 beta" },
    { index: 1, line: 1, ratio: 0.25, snippet: "gamma 报告" },
    { index: 2, line: 2, ratio: 0.75, snippet: "报告" },
    { index: 3, line: 2, ratio: 0.75, snippet: "x 报告 y" },
  ]);
  // A previewToolLines-style join(" ") would widen the first snippet — the
  // per-cell seam must never do that.
  assert.ok(!hits.some((h) => h.snippet.includes("alpha 报告 beta gamma")));
});

test("previewHits keeps line numbers across continued chunks", () => {
  // Assemble the raw two-chunk string exactly as session.text does: the hit
  // straddles the chunk boundary inside row 2, and rowCount tracks previewLines'
  // length (3).
  const source: PreviewUnitSource = {
    mode: "text",
    text: "one\r\ntwo 报" + "告 three\r\nfour",
    rows: [],
  };
  const hits = previewHits(previewUnits(source), ["报告"], "", previewLines(source.text).length);
  assert.deepEqual(hits, [{ index: 0, line: 2, ratio: 0.5, snippet: "two 报告 three" }]);
});

test("previewHits passes innerTerm explicitly: find splits outer marks", () => {
  // inner "告" overlaps the outer "报告": classifyLine splits the run into
  // pv-hit + pv-both, so the DOM has two pv-hit marks (not one).
  const withInner = previewHits([{ line: 1, text: "报告 A" }], ["报告"], "告", 1);
  assert.deepEqual(withInner, [
    { index: 0, line: 1, ratio: 0.5, snippet: "报告 A" },
    { index: 1, line: 1, ratio: 0.5, snippet: "报告 A" },
  ]);
  // find off → one mark; the two layers never share state.
  assert.equal(previewHits([{ line: 1, text: "报告 A" }], ["报告"], "", 1).length, 1);
});

test("previewHits clamps with an empty term set or zero total", () => {
  assert.deepEqual(previewHits([{ line: 1, text: "报告" }], [], "", 1), []);
  assert.deepEqual(previewHits([], ["报告"], "", 0), []);
  const zero = previewHits([{ line: 1, text: "报告" }], ["报告"], "", 0);
  assert.equal(zero.length, 1);
  assert.equal(zero[0].ratio, 0);
});

// 票 #262: the two consumers (hit projection / phrase panel) share one unit
// derivation, and the projection must stay byte-for-byte consistent with the
// `mark.pv-hit` set the DOM renders (the navigation / `n/m` index source).

/** Line numbers of every `mark.pv-hit` highlightHtml would paint, in document
 *  order — exactly the ring `pvMarks()` sees, without needing a DOM. Anchored
 *  on `<mark class="` so literal text (escapeHtml leaves quotes alone) cannot
 *  fake a mark; `pv-both` carries `pv-hit` too, like `querySelectorAll`. */
function renderedMarkLines(units: PreviewHitUnit[], terms: string[], inner: string): number[] {
  const out: number[] = [];
  for (const u of units) {
    const n = (highlightHtml(u.text, terms, inner).match(/<mark class="[^"]*\bpv-hit\b/g) ?? []).length;
    for (let k = 0; k < n; k++) out.push(u.line);
  }
  return out;
}

/** Projection ↔ render contract: the `n/m` denominator (`hits.length`) equals
 *  the DOM ring length (`mark.pv-hit` count), and each projected hit lands on
 *  the same mark, in the same order. */
function assertProjectionMatchesRender(source: PreviewUnitSource, terms: string[], inner: string): void {
  const total = source.mode === "table" ? source.rows.length : previewLines(source.text).length;
  const units = previewUnits(source);
  const hits = previewHits(units, terms, inner, total);
  const marks = renderedMarkLines(units, terms, inner);
  assert.equal(marks.length, hits.length, "projection count == rendered pv-hit count");
  assert.deepEqual(
    marks,
    hits.map((h) => h.line),
    "rendered mark lines == projected hit lines, in order",
  );
}

test("previewUnits numbers text lines 1-based and mirrors previewLines", () => {
  const text = "a\r\nb\nc";
  const units = previewUnits({ mode: "text", text, rows: [] });
  assert.deepEqual(
    units,
    previewLines(text).map((t, i) => ({ line: i + 1, text: t })),
  );
  assert.deepEqual(
    units.map((u) => u.line),
    [1, 2, 3],
  );
});

test("previewUnits emits one unit per table cell sharing the row number", () => {
  const units = previewUnits({
    mode: "table",
    text: "",
    rows: [
      ["a", "b"],
      ["c"],
    ],
  });
  assert.deepEqual(units, [
    { line: 1, text: "a" },
    { line: 1, text: "b" },
    { line: 2, text: "c" },
  ]);
});

test("previewUnitLines rebuilds the phrase panel's per-row view from the same units", () => {
  // text mode: previewLines verbatim.
  const text = "报告 A\r\nB 报告";
  assert.deepEqual(previewUnitLines({ mode: "text", text, rows: [] }), previewLines(text));

  // table mode: the historical join(" ") per row, including an empty first
  // cell and an empty row — both keep their line slot so line numbers stay 1:1.
  const rows: string[][] = [["", "x 报告"], [], ["报告", "y"]];
  const expected = rows.map((cells) => cells.join(" "));
  assert.deepEqual(previewUnitLines({ mode: "table", text: "", rows }), expected);

  // The phrase panel fed through the shared lines matches the old derivation.
  const terms = ["报告", "x"];
  assert.deepEqual(
    phraseLines(previewUnitLines({ mode: "table", text: "", rows }), terms),
    phraseLines(expected, terms),
  );
});

test("projection matches rendered pv-hit marks: count, order, line", () => {
  const crlf: PreviewUnitSource = { mode: "text", text: "报告 A\r\nB 报告 报告\r\nend", rows: [] };
  const grid: PreviewUnitSource = {
    mode: "table",
    text: "",
    rows: [
      ["alpha 报告 beta", "gamma 报告"],
      ["报告", "x 报告 y"],
    ],
  };
  const chunk: PreviewUnitSource = {
    mode: "text",
    text: "one\r\ntwo 报" + "告 three\r\nfour",
    rows: [],
  };
  for (const src of [crlf, grid, chunk]) {
    assertProjectionMatchesRender(src, ["报告"], ""); // find off
    assertProjectionMatchesRender(src, ["报告"], "告"); // find on: splitting runs stays in sync
  }
});

test("innerTerm toggles projection and rendered marks together", () => {
  const source: PreviewUnitSource = { mode: "text", text: "报告 A", rows: [] };
  const units = previewUnits(source);
  const offHits = previewHits(units, ["报告"], "", 1);
  const onHits = previewHits(units, ["报告"], "告", 1);
  assert.equal(renderedMarkLines(units, ["报告"], "").length, offHits.length);
  assert.equal(renderedMarkLines(units, ["报告"], "告").length, onHits.length);
  // the overlapping find term splits the single outer run into two marks.
  assert.equal(offHits.length, 1);
  assert.equal(onHits.length, 2);
});

test("hitLinesOf deduplicates projected hits into 1-based logical lines (#340)", () => {
  const hits = [{ line: 2 }, { line: 2 }, { line: 5 }, { line: 9 }];
  assert.deepEqual(Array.from(hitLinesOf(hits)).sort((a, b) => a - b), [2, 5, 9]);
  assert.equal(hitLinesOf([]).size, 0);
});

test("stepSelectedLine clamps to loaded rows without wrapping (#340)", () => {
  assert.equal(stepSelectedLine(null, 1, 0), null);
  assert.equal(stepSelectedLine(null, -1, 0), null);
  assert.equal(stepSelectedLine(null, 1, 7), 1);
  assert.equal(stepSelectedLine(null, -1, 7), 1);
  assert.equal(stepSelectedLine(1, -1, 7), 1);
  assert.equal(stepSelectedLine(7, 1, 7), 7);
  assert.equal(stepSelectedLine(3, 1, 7), 4);
  assert.equal(stepSelectedLine(3, -1, 7), 2);
  // switching the selected row is a bounded walk, never a cycle
  let sel: number | null = 3;
  sel = stepSelectedLine(sel, 1, 4);
  assert.equal(sel, 4);
  sel = stepSelectedLine(sel, 1, 4);
  assert.equal(sel, 4);
  sel = stepSelectedLine(sel, -1, 4);
  assert.equal(sel, 3);
});

test("markNonEmptyColumns / visibleColumns fold all-empty columns monotonically (#341)", () => {
  const first = markNonEmptyColumns(new Set(), [
    ["名称", "", "  "],
    ["甲", "", ""],
  ]);
  assert.deepEqual(visibleColumns(3, first), [0]);
  // A later window reveals a previously empty column; folded columns never come back.
  const second = markNonEmptyColumns(first, [
    ["乙", "出现", ""],
    ["丙", "", ""],
  ]);
  assert.deepEqual(visibleColumns(3, second), [0, 1]);
  const third = markNonEmptyColumns(second, [["丁", "", ""]]);
  assert.deepEqual(visibleColumns(4, third), [0, 1]);
  // Blank-only follow-up never hides a column that has had content.
  const fourth = markNonEmptyColumns(third, [["", "", "新列"], ["", "", "  "]]);
  assert.deepEqual(visibleColumns(4, fourth), [0, 1, 2]);
  // Ragged rows are padded by missing indices and contribute no non-empty column.
  const fifth = markNonEmptyColumns(fourth, [["x", "y"]]);
  assert.deepEqual(visibleColumns(4, fifth), [0, 1, 2]);
  assert.deepEqual(visibleColumns(0, fifth), []);
});
test("windowRowsOf measures whole visible body rows and clamps to total (#343)", () => {
  assert.equal(windowRowsOf(532, 20, 100), 26); // (532 - 12) / 20
  assert.equal(windowRowsOf(232, 20, 100), 11);
  assert.equal(windowRowsOf(1000, 20, 10), 10); // never more slices than lines
  assert.equal(windowRowsOf(100, 20, 0), 0);
  assert.equal(windowRowsOf(100, 0, 10), 0);
  assert.equal(windowRowsOf(5, 20, 10), 1); // at least 1 row
});

test("minimapSlices slices by window rows with 1-based line intervals (#343)", () => {
  // 26 lines with an 11-line window -> 3 slices [1..11], [12..22], [23..26].
  const hits = [
    { line: 1 }, { line: 11 }, { line: 12 }, { line: 22 }, { line: 23 }, { line: 26 },
  ];
  const slices = minimapSlices(26, 11, hits);
  assert.equal(slices.length, 3);
  assert.deepEqual(slices.map((s) => [s.fromLine, s.toLine, s.n]), [
    [1, 11, 2], [12, 22, 2], [23, 26, 2],
  ]);
  assert.equal(slices[0].fromPct, 0);
  assert.equal(slices[2].toPct, 100);
  assert.ok(slices.every((s) => !s.loading));
  // First hit of a clicked slice is the earliest hit inside its interval.
  assert.equal(hits.find((h) => h.line >= slices[1].fromLine && h.line <= slices[1].toLine)?.line, 12);
});

test("minimapSlices handles single-slice, empty and loading states (#343)", () => {
  const one = minimapSlices(10, 50, [{ line: 3 }, { line: 10 }]);
  assert.equal(one.length, 1);
  assert.deepEqual([one[0].fromLine, one[0].toLine, one[0].n], [1, 10, 2]);
  const load = minimapSlices(0, 0, []);
  assert.equal(load.length, MINIMAP_LOADING_SLICES);
  assert.ok(load.every((s) => s.loading && s.n === 0));
});

test("filterCoocHits keeps original hit order and indices (#343)", () => {
  const hits = [
    { index: 0, line: 1, ratio: 0.1, snippet: "a" },
    { index: 1, line: 2, ratio: 0.2, snippet: "ab" },
    { index: 2, line: 3, ratio: 0.3, snippet: "b" },
    { index: 3, line: 4, ratio: 0.4, snippet: "ab" },
  ];
  const phrases = [
    { line: 2, terms: ["a", "b"] },
    { line: 4, terms: ["a", "b"] },
  ];
  const out = filterCoocHits(hits, phrases);
  assert.deepEqual(out.map((h) => [h.index, h.line]), [[1, 2], [3, 4]]);
  assert.deepEqual(coocByLine(phrases).get(2), ["a", "b"]);
  assert.equal(filterCoocHits(hits, []).length, 0);
});
