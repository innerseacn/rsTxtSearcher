import { test } from "node:test";
import assert from "node:assert/strict";

import {
  applyChunk,
  applyTableWindow,
  beginLoad,
  canLoad,
  detectHeaderOnce,
  endLoad,
  fail,
  headerRowManual,
  headerRowOf,
  nextMatchTarget,
  openPreview,
  planLoad,
  prevMatchTarget,
  previewLines,
  setHeaderRow,
  supersede,
  wrapMatch,
} from "../src/preview-session.ts";

test("openPreview starts empty and plans the first text chunk", () => {
  const s = openPreview("/a.txt", "text");
  assert.equal(s.path, "/a.txt");
  assert.equal(s.mode, "text");
  assert.equal(s.text, "");
  assert.equal(s.rowCount, 0);
  assert.equal(s.nextOffset, 0);
  assert.equal(s.eof, false);
  assert.equal(s.superseded, false);
  assert.deepEqual(planLoad(s), { kind: "text", offset: 0 });
});

test("disk chunks accumulate and carry next_offset", () => {
  const s = openPreview("/a.txt", "text");
  const first = applyChunk(s, { text: "one\ntwo", next_offset: 7, eof: false, source: "disk" });
  // The very first chunk replaces the placeholder row and starts at row 1.
  assert.deepEqual(first.render, { kind: "append-text", chunk: "one\ntwo", oldCount: 0, tail: "" });
  assert.equal(s.text, "one\ntwo");
  assert.equal(s.rowCount, 2);
  assert.equal(s.nextOffset, 7);
  assert.equal(s.eof, false);
  assert.deepEqual(planLoad(s), { kind: "text", offset: 7 });

  const second = applyChunk(s, { text: " more\nthree", eof: true, source: "disk" });
  // The previously-last incomplete line ("two") absorbs the chunk head.
  assert.deepEqual(second.render, { kind: "append-text", chunk: " more\nthree", oldCount: 2, tail: "two" });
  assert.equal(s.text, "one\ntwo more\nthree");
  assert.equal(s.rowCount, 3);
  assert.equal(s.nextOffset, null);
  assert.equal(s.eof, true);
  // eof ends the load loop.
  assert.deepEqual(planLoad(s), { kind: "idle" });
});

test("the tail handed to the renderer drops a trailing CR", () => {
  const s = openPreview("/a.txt", "text");
  applyChunk(s, { text: "old\r\nkept\r", next_offset: 9, eof: false, source: "disk" });
  const t = applyChunk(s, { text: "\nnext", eof: true, source: "disk" });
  assert.deepEqual(t.render, { kind: "append-text", chunk: "\nnext", oldCount: 2, tail: "kept" });
  assert.equal(s.rowCount, 3);
});

test("a non-disk body replaces whatever is on screen", () => {
  const s = openPreview("/a.pdf", "text");
  applyChunk(s, { text: "head", next_offset: 4, eof: false, source: "disk" });
  const t = applyChunk(s, {
    text: "whole\nbody",
    eof: true,
    source: "snapshot",
    reason: "non_utf8",
  });
  assert.deepEqual(t.render, { kind: "replace-text" });
  assert.equal(s.text, "whole\nbody");
  assert.equal(s.rowCount, 2);
  assert.equal(s.nextOffset, null);
  assert.equal(s.source, "snapshot");
  assert.equal(s.reason, "non_utf8");
  assert.equal(s.eof, true);
});

test("no text at all ends the session and only refreshes the source note", () => {
  const s = openPreview("/a.txt", "text");
  applyChunk(s, { text: "head", next_offset: 4, eof: false, source: "disk" });
  const t = applyChunk(s, { text: null, eof: true, source: "snapshot", reason: "unreadable" });
  assert.deepEqual(t.render, { kind: "eof-text" });
  assert.equal(s.text, "head");
  assert.equal(s.eof, true);
  assert.equal(s.nextOffset, null);
  assert.equal(s.source, "snapshot");
  assert.equal(s.reason, "unreadable");
});

test("a failed read stalls the session and is never retried", () => {
  const s = openPreview("/a.txt", "text");
  applyChunk(s, { text: "a", next_offset: 1, eof: false, source: "disk" });
  const t = fail(s, new Error("boom"));
  assert.deepEqual(t.render, { kind: "none" });
  assert.equal(s.stalled, true);
  assert.equal(s.error, "Error: boom");
  assert.equal(canLoad(s), false);
  assert.deepEqual(planLoad(s), { kind: "idle" });
});

test("an in-flight read blocks a second one until it ends", () => {
  const s = openPreview("/a.txt", "text");
  beginLoad(s);
  assert.equal(canLoad(s), false);
  assert.deepEqual(planLoad(s), { kind: "idle" });
  endLoad(s);
  assert.equal(canLoad(s), true);
  assert.deepEqual(planLoad(s), { kind: "text", offset: 0 });
});

test("table windows advance by row and report the widest row", () => {
  const s = openPreview("/x.xlsx", "table");
  assert.deepEqual(planLoad(s), { kind: "table", row: 0 });

  const first = applyTableWindow(s, { rows: [["a", "b"]], next_offset: 1, eof: false, source: "disk" });
  assert.deepEqual(first.render, {
    kind: "append-table",
    rows: [["a", "b"]],
    from: 0,
    widened: true,
  });
  assert.equal(s.cols, 2);
  assert.equal(s.nextRow, 1);
  assert.equal(s.rows.length, 1);

  const second = applyTableWindow(s, { rows: [["c"]], next_offset: 2, eof: false, source: "disk" });
  assert.deepEqual(second.render, { kind: "append-table", rows: [["c"]], from: 1, widened: false });
  assert.equal(s.cols, 2);
  assert.equal(s.rows.length, 2);
  assert.equal(s.nextRow, 2);

  const last = applyTableWindow(s, { rows: [], eof: true, source: "disk" });
  assert.deepEqual(last.render, { kind: "empty-table" });
  assert.equal(s.eof, true);
  assert.equal(s.nextRow, null);
  assert.deepEqual(planLoad(s), { kind: "idle" });
});

test("the header row is detected once from the first table window", () => {
  const s = openPreview("/x.xlsx", "table");
  assert.equal(headerRowOf(s), 0);
  applyTableWindow(s, {
    rows: [
      ["季度报表"],
      ["名称", "数量"],
      ["甲", "3"],
    ],
    next_offset: 3,
    eof: false,
    source: "disk",
  });
  assert.equal(headerRowOf(s), 1);
  assert.equal(headerRowManual(s), false);
  // later windows never re-detect, so the sticky row cannot jump mid-scroll
  applyTableWindow(s, { rows: [["乙", "4"]], next_offset: 4, eof: true, source: "disk" });
  assert.equal(headerRowOf(s), 1);
});

test("a manual header override is clamped and kept per sheet", () => {
  const s = openPreview("/x.xlsx", "table");
  applyTableWindow(s, {
    rows: [
      ["名称", "数量"],
      ["甲", "3"],
      ["乙", "4"],
    ],
    next_offset: 3,
    eof: false,
    source: "disk",
  });
  assert.equal(headerRowOf(s), 0);
  setHeaderRow(s, 2); // 1-based row 3 via the tool control stores index 2
  assert.equal(headerRowOf(s), 2);
  assert.equal(headerRowManual(s), true);
  setHeaderRow(s, 99); // clamped to the last loaded row
  assert.equal(headerRowOf(s), 2);
  setHeaderRow(s, -5); // clamped to row 0
  assert.equal(headerRowOf(s), 0);

  // another sheet (multi-sheet forward path) keeps its own state
  s.sheet = "Sheet2";
  assert.equal(headerRowOf(s), 0);
  setHeaderRow(s, 1);
  assert.equal(headerRowOf(s), 1);
  s.sheet = "";
  assert.equal(headerRowOf(s), 0); // sheet 1's override still 0
});

test("detectHeaderOnce is idempotent and session-scoped", () => {
  const s = openPreview("/x.xlsx", "table");
  s.rows.push(["a", "b"], ["1", "2"]);
  detectHeaderOnce(s);
  assert.equal(headerRowOf(s), 0);
  s.rows.length = 0;
  s.rows.push(["标题"], ["名称", "数量"], ["x", "9"]);
  detectHeaderOnce(s);
  assert.equal(headerRowOf(s), 0); // first detection stands
});

test("a snapshot table window keeps advancing like a disk one", () => {
  const s = openPreview("/x.xlsx", "table");
  applyTableWindow(s, { rows: [["a"]], next_offset: 1, eof: false, source: "disk" });
  applyTableWindow(s, { rows: [["b"]], next_offset: 2, eof: false, source: "snapshot", reason: "unreadable" });
  assert.equal(s.source, "snapshot");
  assert.equal(s.reason, "unreadable");
  assert.equal(s.nextRow, 2);
  assert.deepEqual(planLoad(s), { kind: "table", row: 2 });
});

test("a superseded session ignores late responses", () => {
  const s = openPreview("/a.txt", "text");
  applyChunk(s, { text: "first", next_offset: 5, eof: false, source: "disk" });
  supersede(s);
  assert.equal(canLoad(s), false);
  assert.deepEqual(planLoad(s), { kind: "idle" });
  const late = applyChunk(s, { text: "late", eof: true, source: "disk" });
  assert.deepEqual(late.render, { kind: "none" });
  assert.equal(s.text, "first");
});

test("a superseded table session ignores late windows", () => {
  const s = openPreview("/x.xlsx", "table");
  supersede(s);
  const late = applyTableWindow(s, { rows: [["a"]], next_offset: 1, eof: true, source: "disk" });
  assert.deepEqual(late.render, { kind: "none" });
  assert.equal(s.rows.length, 0);
  assert.equal(s.eof, false);
});

test("F3 walks forward and wraps back to the first hit", () => {
  assert.equal(nextMatchTarget(-1), 0);
  assert.equal(nextMatchTarget(2), 3);
  assert.equal(wrapMatch(3, 5), 3);
  assert.equal(wrapMatch(5, 5), 0);
});

test("Shift+F3 walks backward and wraps to the last hit", () => {
  assert.equal(prevMatchTarget(3, 5), 2);
  assert.equal(prevMatchTarget(0, 5), 4);
  assert.equal(prevMatchTarget(-1, 5), 4);
});

test("F3 past the loaded hits keeps reading, then wraps at eof", () => {
  const s = openPreview("/a.txt", "text");
  // Loaded content so far holds two hits; the walk asks for a third.
  let marks = 2;
  const next = nextMatchTarget(1);
  assert.equal(next, 2);
  assert.equal(canLoad(s), true);
  applyChunk(s, { text: "a\nb\nc", eof: true, source: "disk" });
  marks = 2; // no new hit in the tail
  while (next >= marks && canLoad(s)) {
    // eof reached → the loop must stop instead of spinning.
    applyChunk(s, { text: "", eof: true, source: "disk" });
  }
  assert.equal(canLoad(s), false);
  assert.equal(wrapMatch(next, marks), 0);
});

test("F3 stops at the last chunk when the next read failed", () => {
  const s = openPreview("/a.txt", "text");
  applyChunk(s, { text: "a", next_offset: 1, eof: false, source: "disk" });
  const next = nextMatchTarget(0);
  fail(s, "timeout");
  assert.equal(canLoad(s), false);
  assert.equal(next, 1);
  assert.equal(wrapMatch(next, 1), 0);
});

test("previewLines splits on newlines and drops the CR of a CRLF", () => {
  assert.deepEqual(previewLines("a\r\nb\nd"), ["a", "b", "d"]);
  assert.deepEqual(previewLines("a\rb"), ["a\rb"]); // lone CR is not a break (old render)
  assert.deepEqual(previewLines(""), [""]);
});

test("applyTableWindow tracks non-empty columns across appended windows (#341)", () => {
  const s = openPreview("/a.csv", "table");
  assert.equal(s.nonEmptyCols.size, 0);
  applyTableWindow(s, { source: "disk", rows: [["名称", "", "  "], ["甲", "", ""]], next_offset: 2, eof: false });
  assert.deepEqual(Array.from(s.nonEmptyCols), [0]);
  assert.equal(s.cols, 3);
  applyTableWindow(s, { source: "disk", rows: [["乙", "出现"], ["丙", ""]], next_offset: 4, eof: true });
  assert.deepEqual(Array.from(s.nonEmptyCols).sort((a, b) => a - b), [0, 1]);
  assert.equal(s.cols, 3); // max column count stays monotonic
});
