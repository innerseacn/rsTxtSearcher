// 票 #98: CSV row counts and quoting for the two report sections.
//
// Plain `node --test` (Node ≥ 23 strips the types): the repo deliberately has no
// browser test runner, and the CSV rules are pure functions — this is the
// cheapest place they can be pinned without adding a framework.
//   npm run test:csv
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  csvDocument,
  csvField,
  csvText,
  ensureCsvExtension,
  unindexedExportFileName,
} from "../src/csv.ts";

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
  assert.ok(!doc.startsWith("﻿"), "the BOM is added by csvDocument, not here");
});
test("an exported document carries the BOM once, ahead of the header", () => {
  const doc = csvDocument(["路径"], [["/a/b.csv"]]);
  assert.equal(doc.charCodeAt(0), 0xfeff);
  assert.equal(doc, "\uFEFF路径\r\n/a/b.csv");
});

test("the export file name is timestamped and path-safe", () => {
  const at = new Date(2026, 0, 2, 3, 4, 5);
  assert.equal(unindexedExportFileName("parse", at), "rstxt-unindexed-parse-20260102-030405.csv");
  assert.equal(unindexedExportFileName("a/b c", at), "rstxt-unindexed-a_b_c-20260102-030405.csv");
});

test("a missing extension is appended, an existing one is left alone", () => {
  assert.equal(ensureCsvExtension("/tmp/清单"), "/tmp/清单.csv");
  assert.equal(ensureCsvExtension("C:\\Users\\me\\导出"), "C:\\Users\\me\\导出.csv");
  assert.equal(ensureCsvExtension("/tmp/x.csv"), "/tmp/x.csv");
  assert.equal(ensureCsvExtension("/tmp/x.CSV"), "/tmp/x.CSV");
});
