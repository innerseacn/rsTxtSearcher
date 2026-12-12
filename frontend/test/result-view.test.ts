/** 结果视图投影（票 #260 / 决策 #254）：计数口径的回归测试。
 *
 * 核心不变量：n = 取回数、m = 命中数、rows.length = 筛选后数，三者不串用。
 * 旧实现把 rows.length 塞进 truncated 的 {n}，筛选 + 截断同开时显示
 * 「已取 3 / 命中 20000」——这里用同一组数字钉死。
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { emptyFilters, type FilterState } from "../src/filters.ts";
import type { Hit } from "../src/ipc.ts";
import { emptyMessageKey, formatMeta, project, type ResultInput } from "../src/result-view.ts";
import { setLang } from "../src/i18n.ts";

function hit(name: string, over: Partial<Hit> = {}): Hit {
  return {
    path: `/docs/${name}`,
    name,
    ext: "txt",
    category: "text",
    mtime: 1_700_000_000,
    size: 100,
    ext_group: "document",
    ...over,
  };
}

/** 直接构造领域结果输入（不再伪造 wire DTO）。 */
function input(
  hits: Hit[],
  total: number,
  { truncated = false, lower = false, ms = 5 }: { truncated?: boolean; lower?: boolean; ms?: number } = {},
): ResultInput {
  return { hits, total, truncated, totalIsLowerBound: lower, elapsedMs: ms, terms: [] };
}

function nameFilter(pattern: string): FilterState {
  return { ...emptyFilters(), name: pattern };
}

test("truncated + filter: 取回数 / 命中数 / 筛选后行数互不串用", () => {
  const hits = Array.from({ length: 500 }, (_, i) => hit(`${i < 3 ? "keep" : "drop"}-${i}`));
  const view = project(input(hits, 20000, { truncated: true }), nameFilter("keep"), {
    key: "name",
    asc: true,
  });
  assert.equal(view.rows.length, 3, "rows = 筛选后行数");
  assert.deepEqual(view.meta, { kind: "truncated", n: 500, m: 20000 });
  assert.notEqual((view.meta as { n: number }).n, view.rows.length, "n 必须是取回数");
});

test("lowerBound 压过 truncated：total 是下界时不冒充精确数", () => {
  const hits = [hit("a"), hit("b")];
  const view = project(input(hits, 42, { truncated: true, lower: true }), emptyFilters(), null);
  assert.deepEqual(view.meta, { kind: "lowerBound", n: 42 });
});

test("truncated 优先于 filtered", () => {
  const hits = [hit("keep-a"), hit("drop-b")];
  const view = project(input(hits, 900, { truncated: true }), nameFilter("keep"), null);
  assert.equal(view.rows.length, 1);
  assert.deepEqual(view.meta, { kind: "truncated", n: 2, m: 900 });
});

test("filtered：n = 筛选后行数，m = 取回数", () => {
  const hits = Array.from({ length: 10 }, (_, i) => hit(`${i % 2 === 0 ? "keep" : "drop"}-${i}`));
  const view = project(input(hits, 10), nameFilter("keep"), null);
  assert.equal(view.rows.length, 5);
  assert.deepEqual(view.meta, { kind: "filtered", n: 5, m: 10 });
});

test("filtered 归零仍报筛选形态（不是 0 命中）", () => {
  const hits = [hit("a"), hit("b")];
  const view = project(input(hits, 2), nameFilter("zzz"), null);
  assert.equal(view.rows.length, 0);
  assert.deepEqual(view.meta, { kind: "filtered", n: 0, m: 2 });
});

test("total：普通命中数 + 耗时", () => {
  const hits = [hit("a"), hit("b")];
  const view = project(input(hits, 2, { ms: 37 }), emptyFilters(), null);
  assert.deepEqual(view.meta, { kind: "total", n: 2, ms: 37 });
});

test("本地排序方向与平分兜底（同分不退后端顺序）", () => {
  const hits = [hit("b"), hit("a"), hit("c", { name: "a", path: "/docs/a-2" })];
  const asc = project(input(hits, 3), emptyFilters(), { key: "name", asc: true });
  assert.deepEqual(asc.rows.map((h) => h.path), ["/docs/a", "/docs/a-2", "/docs/b"]);
  const desc = project(input(hits, 3), emptyFilters(), { key: "name", asc: false });
  assert.deepEqual(desc.rows.map((h) => h.path), ["/docs/b", "/docs/a", "/docs/a-2"]);
});

test("zh/en 两套 truncated 文案都走同一个投影结果", () => {
  const meta = { kind: "truncated" as const, n: 500, m: 20000 };
  assert.equal(formatMeta(meta), "已取 500 / 命中 20000 条");
  // setLang 会写 document.documentElement.lang；Node 里补一个最小 stub。
  (globalThis as { document?: unknown }).document = { documentElement: {} };
  try {
    setLang("en");
    assert.equal(formatMeta(meta), "Showing 500 of 20000 matches");
  } finally {
    setLang("zh");
  }
});

test("空态文案键与筛选口径一致", () => {
  const hits = [hit("a")];
  assert.equal(emptyMessageKey(false, false, [], []), "noQuery");
  assert.equal(emptyMessageKey(true, false, [], []), "noResults");
  assert.equal(emptyMessageKey(true, false, hits, []), "noFilterMatch");
  assert.equal(emptyMessageKey(true, false, hits, hits), "");
  assert.equal(emptyMessageKey(true, true, [], []), "", "加载中不报空态");
});
