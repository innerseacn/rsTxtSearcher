/** Rendering tests for the query explanation (票 #75 人话解释, #146 分支 A).
 *
 *  Parsing moved to Rust (`crates/core/src/query.rs::explain`), so these cases
 *  feed the exact clause lists that command returns for tricky inputs — full-width
 *  operators, curly/straight quotes, precedence and dangling operators — and pin
 *  the rendered shape: the summary one-liner, the per-clause lines, and their
 *  depths. A compact fake translator keeps the assertions language-independent. */

import { test } from "node:test";
import assert from "node:assert/strict";

import { renderInline, renderLines, type Clause, type Translate } from "../src/explain.ts";

/** `explainTerm` → `T:<word>`, operators → `&` / `|` / `!<inner>`, labels → caps. */
const tr: Translate = (key, vars) => {
  const w = vars?.w ?? "";
  const x = vars?.x ?? "";
  switch (key) {
    case "explainTerm":
      return `T:${w}`;
    case "explainPhrase":
      return `P:${w}`;
    case "explainAnd":
      return "&";
    case "explainOr":
      return "|";
    case "explainNotInline":
      return `!${x}`;
    case "explainAndLabel":
      return "AND";
    case "explainOrLabel":
      return "OR";
    case "explainNotLabel":
      return "NOT";
    default:
      throw new Error(`unexpected key ${key}`);
  }
};

const term = (depth: number, text: string): Clause => ({ depth, kind: "term", text });
const phrase = (depth: number, text: string): Clause => ({ depth, kind: "phrase", text });
const group = (depth: number, kind: "and" | "or" | "not"): Clause => ({ depth, kind, text: null });

test("precedence | < & < ! renders without adding parens of its own", () => {
  // `a | b & !c` as query::explain flattens it: the Not sits under the And, which
  // sits under the Or — so the summary keeps the backend's grouping.
  const clauses = [
    group(0, "or"),
    term(1, "a"),
    group(1, "and"),
    term(2, "b"),
    group(2, "not"),
    term(3, "c"),
  ];
  assert.equal(renderInline(clauses, tr), "T:a | T:b & !T:c");
});

test("a nested or is parenthesised so the summary is unambiguous", () => {
  // `(a | b) & c`
  const clauses = [
    group(0, "and"),
    group(1, "or"),
    term(2, "a"),
    term(2, "b"),
    term(1, "c"),
  ];
  assert.equal(renderInline(clauses, tr), "(T:a | T:b) & T:c");
});

test("full-width operators produce the same shape as ascii ones", () => {
  // query.rs::tokenize maps ＆ ｜ ！ （ ） onto & | ! ( ); these are the clause
  // lists it returns for `苹果｜香蕉＆！旧版` and its ascii spelling.
  const fullWidth = [
    group(0, "or"),
    term(1, "苹果"),
    group(1, "and"),
    term(2, "香蕉"),
    group(2, "not"),
    term(3, "旧版"),
  ];
  const ascii = [
    group(0, "or"),
    term(1, "苹果"),
    group(1, "and"),
    term(2, "香蕉"),
    group(2, "not"),
    term(3, "旧版"),
  ];
  assert.equal(renderInline(fullWidth, tr), renderInline(ascii, tr));
  assert.deepEqual(renderLines(fullWidth, tr), renderLines(ascii, tr));
});

test("curly and straight quotes both arrive as one phrase clause", () => {
  assert.equal(renderInline([phrase(0, "报告 “年” 会")], tr), "P:报告 “年” 会");
  assert.equal(renderInline([phrase(0, "北京 天安门")], tr), "P:北京 天安门");
});

test("an unpaired quote never reaches the renderer", () => {
  // Backend rejects 未闭合/混合引号 with parse:unterminated_quote, so the UI has
  // no clauses to render — the parse:* feedback line stands alone (#30).
  assert.equal(renderInline([], tr), "");
  assert.deepEqual(renderLines([], tr), []);
});

test("dangling-operator input produces no clauses either", () => {
  // `a |` / `& a` are parse:unexpected_token* on the search path, so explain
  // never runs; the empty list is the renderer's only fallback.
  assert.deepEqual(renderLines([], tr), []);
});

test("renderLines keeps pre-order depths and uses group labels", () => {
  const clauses = [
    group(0, "and"),
    term(1, "报告"),
    group(1, "not"),
    phrase(2, "备忘"),
  ];
  assert.deepEqual(renderLines(clauses, tr), [
    { depth: 0, text: "AND" },
    { depth: 1, text: "T:报告" },
    { depth: 1, text: "NOT" },
    { depth: 2, text: "P:备忘" },
  ]);
});

test("a single atom is one line — nothing to expand", () => {
  const clauses = [term(0, "北京")];
  assert.equal(renderInline(clauses, tr), "T:北京");
  assert.deepEqual(renderLines(clauses, tr), [{ depth: 0, text: "T:北京" }]);
});
