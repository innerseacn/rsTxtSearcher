import { test } from "node:test";
import assert from "node:assert/strict";

import {
  OVERSCAN_ROWS,
  PreviewDeriver,
  TABLE_ROW_H,
  TEXT_ROW_H,
  firstIndexAtLeastLine,
  virtualRange,
  virtualSpacers,
  type DeriveSource,
} from "../src/preview-derive.ts";
import {
  phraseLines,
  phrasePairs,
  previewHits,
  previewLines,
  previewUnitLines,
  previewUnits,
} from "../src/preview-tools.ts";

/** Compares every derived index against the original full-recompute path. */
function assertEquivalent(
  source: DeriveSource,
  terms: string[],
  innerTerm: string,
  deriver = new PreviewDeriver(),
): PreviewDeriver {
  deriver.sync(source, terms, innerTerm);
  const expectedText = source.mode === "text" ? previewLines(source.text) : [];
  assert.deepEqual(Array.from(deriver.textLines), expectedText);
  const expectedHits = previewHits(previewUnits(source), terms, innerTerm, expectedText.length || source.rows.length);
  assert.deepEqual(deriver.projectHits(expectedText.length || source.rows.length), expectedHits);
  const lines = previewUnitLines(source);
  assert.deepEqual(Array.from(deriver.phrases), phraseLines(lines, terms));
  let expectedInner = 0;
  for (const u of previewUnits(source)) {
    const re = new RegExp(innerTerm.replace(/[.*+?^$()|[\]\\]/g, "\\$&"), "gi");
    let m: RegExpExecArray | null;
    while ((m = re.exec(u.text)) !== null) {
      expectedInner++;
      if (m.index === re.lastIndex) re.lastIndex++;
    }
  }
  assert.equal(deriver.innerTotal, expectedInner);
  return deriver;
}

test("text deriver matches full recompute across CRLF chunk boundaries", () => {
  const d = new PreviewDeriver();
  const terms = ["报告", "备忘"];
  const inner = "告";
  const chunks = ["报告 A\r\nB 报", "告 备忘\r\nend 报告 备忘", "\r\n尾部"];
  let text = "";
  for (let i = 0; i < chunks.length; i++) {
    text += chunks[i];
    assert.equal(d.sync({ mode: "text", text, rows: [] }, terms, inner), i === 0);
    assert.deepEqual(Array.from(d.textLines), previewLines(text));
    const hits = d.projectHits(previewLines(text).length);
    assert.deepEqual(hits, previewHits(previewUnits({ mode: "text", text, rows: [] }), terms, inner, previewLines(text).length));
  }
  assertEquivalent({ mode: "text", text, rows: [] }, terms, inner, d);
  assert.deepEqual(phrasePairs(Array.from(d.phrases)), phrasePairs(phraseLines(previewLines(text), terms)));
});

test("table deriver matches full recompute across appended windows", () => {
  const d = new PreviewDeriver();
  const terms = ["报告", "备忘"];
  const inner = "备";
  const rows = [
    ["报告 备忘", "甲"],
    ["备忘", "乙 报告"],
    ["丙", "报告 备忘 报告"],
    ["丁", "无"],
  ];
  for (let upto = 1; upto <= rows.length; upto++) {
    const slice = rows.slice(0, upto);
    assert.equal(d.sync({ mode: "table", text: "", rows: slice }, terms, inner), upto === 1);
    assert.deepEqual(d.projectHits(slice.length), previewHits(previewUnits({ mode: "table", text: "", rows: slice }), terms, inner, slice.length));
    assert.deepEqual(Array.from(d.phrases), phraseLines(slice.map((cells) => cells.join(" ")), terms));
  }
  assertEquivalent({ mode: "table", text: "", rows }, terms, inner, d);
});

test("one-shot replace resets the incremental prefix", () => {
  const d = new PreviewDeriver();
  d.sync({ mode: "text", text: "old 报告\nline2", rows: [] }, ["报告"], "");
  d.sync({ mode: "text", text: "new 备忘\nonly", rows: [] }, ["报告"], "");
  assert.deepEqual(Array.from(d.textLines), ["new 备忘", "only"]);
  assert.deepEqual(d.projectHits(2), previewHits(previewUnits({ mode: "text", text: "new 备忘\nonly", rows: [] }), ["报告"], "", 2));
});

test("term change triggers one full pass and keeps inner/outer semantics", () => {
  const d = new PreviewDeriver();
  const src: DeriveSource = { mode: "text", text: "报告 A\n备忘 B\n报告 备忘 C", rows: [] };
  assert.equal(d.sync(src, ["报告", "备忘"], ""), true);
  assert.equal(d.sync(src, ["报告", "备忘"], "告"), true);
  assert.deepEqual(d.projectHits(3), previewHits(previewUnits(src), ["报告", "备忘"], "告", 3));
  assert.equal(d.innerTotal, 2);
  assert.equal(d.firstHitAtLine(2), 2);
  assert.equal(d.firstInnerAtLine(2), 1);
});

test("firstIndexAtLeastLine binary-searches sorted line arrays", () => {
  const entries = [{ line: 1 }, { line: 1 }, { line: 3 }, { line: 5 }];
  assert.equal(firstIndexAtLeastLine(entries, 0), 0);
  assert.equal(firstIndexAtLeastLine(entries, 2), 2);
  assert.equal(firstIndexAtLeastLine(entries, 5), 3);
  assert.equal(firstIndexAtLeastLine(entries, 9), 4);
});

test("virtualRange and spacers stay bounded and preserve total scroll height", () => {
  const total = 50_000;
  const range = virtualRange(total, 20_000 * TABLE_ROW_H, 600, TABLE_ROW_H);
  assert.equal(range.end - range.start, Math.ceil(600 / TABLE_ROW_H) + 2 * OVERSCAN_ROWS);
  const spacers = virtualSpacers(total, range, TABLE_ROW_H);
  assert.equal(spacers.top + (range.end - range.start) * TABLE_ROW_H + spacers.bottom, total * TABLE_ROW_H);
  assert.deepEqual(virtualRange(0, 0, 600, TEXT_ROW_H), { start: 0, end: 0 });
  assert.equal(virtualRange(total, 10 ** 9, 600, TEXT_ROW_H).end, total);
});

test("50k-row incremental derivation keeps per-window work far below 100ms", () => {
  const d = new PreviewDeriver();
  const terms = ["报告", "备忘", "汇总"];
  const rows: string[][] = [];
  let slowest = 0;
  const windows = 100;
  const perWindow = 500;
  for (let w = 0; w < windows; w++) {
    for (let i = 0; i < perWindow; i++) {
      const n = w * perWindow + i;
      rows.push(["编号" + n, n % 10 === 0 ? "报告 备忘 汇总 甲" : "普通内容 乙", "2026-01-01", "100"]);
    }
    const t0 = performance.now();
    d.sync({ mode: "table", text: "", rows }, terms, "");
    slowest = Math.max(slowest, performance.now() - t0);
  }
  assert.equal(d.hits.length, 5000 * 3);
  assert.equal(d.phrases.length, 5000);
  assert.ok(slowest < 100, "slowest 500-row window = " + slowest.toFixed(2) + "ms");
  console.log("50k-row incremental derivation: slowest 500-row window " + slowest.toFixed(2) + "ms, hits " + d.hits.length + ", phrases " + d.phrases.length);
  const t0 = performance.now();
  d.sync({ mode: "table", text: "", rows }, terms, "备忘");
  const rebuild = performance.now() - t0;
  console.log("50k-row term-change rebuild (inner find): " + rebuild.toFixed(2) + "ms");
});
