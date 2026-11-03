/** Query explanation rendering (票 #75 人话解释, #146 分支 A).
 *
 *  The query string is parsed exactly once, in Rust (`rstxt_core::query::explain`);
 *  the IPC command hands back a flat pre-order clause list. This module turns
 *  that list into the two shapes the feedback row needs — a one-line summary and
 *  the expanded per-clause lines. No syntax, no tokenizer, no precedence table
 *  lives here: that duplication was the drift #146 removed.
 *
 *  DOM-free and dependency-free on purpose, so `frontend/test/explain.test.ts`
 *  can pin the rendering on plain node (like `preview-tools.ts`) — the caller
 *  passes `t` in. */

import type { TKey } from "./i18n";

/** Subset of `t` the renderers need; the caller passes the real one. */
export type Translate = (key: TKey, vars?: Record<string, string | number>) => string;

/** Clause kinds `query::explain` emits (`snake_case`, as serialized). */
export type ClauseKind = "term" | "phrase" | "and" | "or" | "not";

/** One row of `query::explain`: pre-order, `depth` 0 at the root. Operators
 *  carry no text; terms and phrases carry their atom text verbatim. */
export interface Clause {
  depth: number;
  kind: ClauseKind;
  text: string | null;
}

/** Index just past the subtree rooted at `start` (pre-order: every descendant
 *  sits at a strictly greater depth). */
function subtreeEnd(clauses: Clause[], start: number): number {
  const depth = clauses[start].depth;
  let j = start + 1;
  while (j < clauses.length && clauses[j].depth > depth) j++;
  return j;
}

/** Inline text of the subtree at `start`, plus the index just past it. */
function inlineAt(clauses: Clause[], start: number, t: Translate): [string, number] {
  const node = clauses[start];
  const end = subtreeEnd(clauses, start);
  switch (node.kind) {
    case "term":
      return [t("explainTerm", { w: node.text ?? "" }), end];
    case "phrase":
      return [t("explainPhrase", { w: node.text ?? "" }), end];
    case "not": {
      const [inner] = inlineAt(clauses, start + 1, t);
      return [t("explainNotInline", { x: inner }), end];
    }
    case "and":
    case "or": {
      const parts: string[] = [];
      for (let i = start + 1; i < end; ) {
        const [text, next] = inlineAt(clauses, i, t);
        parts.push(text);
        i = next;
      }
      const joiner = node.kind === "and" ? t("explainAnd") : t("explainOr");
      const body = parts.join(` ${joiner} `);
      // 嵌套的「或」加括号保优先级（「且」不需要：& 本就更紧）。
      const wrapped = node.kind === "or" && start > 0 ? `(${body})` : body;
      return [wrapped, end];
    }
  }
}

/** 一行人话摘要（嵌套 Or 用括号消歧义）。 */
export function renderInline(clauses: Clause[], t: Translate): string {
  if (clauses.length === 0) return "";
  return inlineAt(clauses, 0, t)[0];
}

/** 展开后的逐 clause 列表：组用标签行 + 缩进下钻（深度直接来自后端）。 */
export function renderLines(clauses: Clause[], t: Translate): { depth: number; text: string }[] {
  return clauses.map((c) => ({ depth: c.depth, text: labelOf(c, t) }));
}

function labelOf(c: Clause, t: Translate): string {
  switch (c.kind) {
    case "term":
      return t("explainTerm", { w: c.text ?? "" });
    case "phrase":
      return t("explainPhrase", { w: c.text ?? "" });
    case "and":
      return t("explainAndLabel");
    case "or":
      return t("explainOrLabel");
    case "not":
      return t("explainNotLabel");
  }
}
