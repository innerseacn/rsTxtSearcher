// 票 #98: CSV row counts and quoting for the two report sections.
//
// Plain `node --test` (Node ≥ 23 strips the types): the repo deliberately has no
// browser test runner, and the CSV rules are pure functions — this is the
// cheapest place they can be pinned without adding a framework.
//   npm run test:csv
import assert from "node:assert/strict";
import { test } from "node:test";

import { csvField, csvText } from "../src/csv.ts";

test("a field is quoted only when it has to be", () => {
  assert.equal(csvField("plain"), "plain");
  assert.equal(csvField("带中文的路径"), "带中文的路径");
  assert.equal(csvField("with space "), "with space ", "spaces are kept verbatim");
  assert.equal(csvField("a,b"), '"a,b"');
  assert.equal(csvField('say "hi"'), '"say ""hi"""');
  assert.equal(csvField("line\r\nbreak"), '"line\r\nbreak"');
  assert.equal(csvField(""), "");
});

test("the document is one CRLF row per record, header included", () => {
  const doc = csvText(["路径", "原因"], [["/a/b.rtf", "parse"], ["/c,d.eml", 'say "no"']]);
  assert.equal(doc, '路径,原因\r\n/a/b.rtf,parse\r\n"/c,d.eml","say ""no"""');
  assert.equal(doc.split("\r\n").length, 3, "header + two rows, no trailing newline");
});

test("row count equals header plus rows — the CSV must not drop or invent rows", () => {
  // the two shapes the panel exports
  const failures = csvText(
    ["路径", "原因"],
    Array.from({ length: 7 }, (_, i) => [`/x/${i}.pdf`, "parse"]),
  );
  assert.equal(failures.split("\r\n").length, 8, "7 failure rows + header");

  const coverage = csvText(
    ["扩展名", "数量", "最近出现"],
    [
      [".rtf", "3", "2026/10/16"],
      [".zip", "2", "2026/10/16"],
      [".eml", "1", "2026/10/15"],
    ],
  );
  assert.equal(coverage.split("\r\n").length, 4, "3 extension rows + header");

  // an empty section still ships its header, so the file is a valid CSV
  assert.equal(csvText(["路径"], []), "路径");
});

test("a header-only export keeps the BOM out of the data", () => {
  const doc = csvText(["列"], []);
  assert.ok(!doc.startsWith("﻿"), "the BOM is added by csvBlob, not here");
});
