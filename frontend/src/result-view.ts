// 结果视图投影（票 #260 / 决策 #254）：一次算出 `rows` 与计数行 `meta`，让
// 「视图行」和「计数口径」永远出自同一次计算。
//
// 背景：旧 `state.ts::viewRows` 只产出 rows，`App.vue` 的 meta 计算属性 再各自数
// `rows.length` / `hits.length` / `total`，两处口径漂移——护栏截断 + 结果筛选
// 同开时计数行把「筛选后行数」当成「取回数」（`已取 3 / 命中 20000`）。
//
// 本模块只做数据投影与文案映射，不碰 DOM、不发 IPC：
//   n 一律是「已取回」数（truncated 形态的 n = hits.length）
//   m 一律是「后端说命中」数（truncated 形态的 m = total）
//   rows.length 是「筛选 + 排序后」的显示行数，三者互不串用。
import { applyFilters, type FilterState } from "./filters.ts";
import type { Hit } from "./ipc.ts";
import { t } from "./i18n.ts";
import type { SortSpec } from "./state.ts";

/**
 * 计数行形态。优先级固定 lowerBound > truncated > filtered > total：
 * - `lowerBound`：验证预算耗尽（#92），`total` 只是下界，绝不冒充精确数；
 * - `truncated`：后端护栏截断（#70），说清取回多少 vs 命中多少；
 * - `filtered`：本地结果筛选把视图行收窄了；
 * - `total`：普通命中计数。
 */
export type ResultMeta =
  | { kind: "lowerBound"; n: number }
  | { kind: "truncated"; n: number; m: number }
  | { kind: "filtered"; n: number; m: number }
  | { kind: "total"; n: number; ms: number };

/** 投影的领域结果输入（接线缝的形状，由「结果」这个概念决定，而非由 wire 决定）。
 *  与 IPC 传输 DTO 解耦：wire 转 domain 只发生在 ipc.ts 的 search() 一处。
 *  AppState 与 IPC adapter 返回的 ResultInput 都结构化满足本接口，
 *  所以重算视图时直接把 state 交给 project，不再从领域态重建传输 DTO。 */
export interface ResultInput {
  hits: Hit[];
  total: number;
  truncated: boolean;
  totalIsLowerBound: boolean;
  elapsedMs: number;
  terms: string[];
}

export interface Projection {
  rows: Hit[];
  meta: ResultMeta;
}

/**
 * 结果视图 = 全量 `hits` 经**客户端谓词筛选**（票 #73）再本地排序（票 #71）。
 * 相关度态（`sort === null`）且无筛选条件时直接返回原数组——后端一次给全、按
 * 引擎默认序返回，没有第二次请求。
 */
function viewRows(hits: Hit[], sort: SortSpec | null, filters: FilterState): Hit[] {
  const filtered = applyFilters(hits, filters);
  if (!sort) return filtered;
  const dir = sort.asc ? 1 : -1;
  const out = filtered.map((h, i) => ({ h, i }));
  out.sort((a, b) => {
    let c = 0;
    switch (sort.key) {
      case "name":
        c = a.h.name.localeCompare(b.h.name);
        break;
      case "dir":
        c = a.h.path.localeCompare(b.h.path);
        break;
      case "type":
        c = a.h.category.localeCompare(b.h.category);
        break;
      case "mtime":
        c = a.h.mtime - b.h.mtime;
        break;
      case "size":
        c = a.h.size - b.h.size;
        break;
    }
    // 平分时退回后端（相关度）顺序：本地排序不得重排同分行的相对位置。
    return c !== 0 ? dir * c : a.i - b.i;
  });
  return out.map((r) => r.h);
}

/** 一次投影：后端结果 + 筛选 + 排序 → 视图行与计数形态。 */
export function project(res: ResultInput, filters: FilterState, sort: SortSpec | null): Projection {
  const rows = viewRows(res.hits, sort, filters);
  let meta: ResultMeta;
  if (res.totalIsLowerBound) {
    meta = { kind: "lowerBound", n: res.total };
  } else if (res.truncated) {
    // 取回数是 hits.length，不是筛选后的 rows.length（票 #260 错标修复）。
    meta = { kind: "truncated", n: res.hits.length, m: res.total };
  } else if (rows.length < res.hits.length) {
    meta = { kind: "filtered", n: rows.length, m: res.hits.length };
  } else {
    meta = { kind: "total", n: res.total, ms: res.elapsedMs };
  }
  return { rows, meta };
}

/** 计数行文案；「· 按相关度排序 / · 加载中」是 UI 后缀，不在这里。 */
export function formatMeta(meta: ResultMeta): string {
  switch (meta.kind) {
    case "lowerBound":
      return t("hitsLowerBoundMeta", { n: meta.n });
    case "truncated":
      return t("hitsTruncatedMeta", { n: meta.n, m: meta.m });
    case "filtered":
      return t("hitsFilteredMeta", { n: meta.n, m: meta.m });
    case "total":
      return t("hitsMeta", { n: meta.n, ms: meta.ms });
  }
}

/**
 * 表格空态文案键（纯函数，口径与投影一致：看 rows 与 hits 的关系）。
 * 空查询 → 不发搜索；有命中但视图被筛空 → 与「根本没有命中」区分开。
 */
export function emptyMessageKey(
  hasQuery: boolean,
  loading: boolean,
  hits: readonly Hit[],
  rows: readonly Hit[],
): "noQuery" | "noFilterMatch" | "noResults" | "" {
  if (!hasQuery) return "noQuery";
  if (rows.length === 0 && !loading) return hits.length > 0 ? "noFilterMatch" : "noResults";
  return "";
}
