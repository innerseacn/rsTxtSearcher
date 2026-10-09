import { search, clearSnippetCache, type Hit, type SearchOut } from "./ipc";
import { applyFilters, emptyFilters, type FilterState } from "./filters";
import { t, type Feedback } from "./i18n";

export type Mode = "fuzzy" | "precise";
export type View = "search" | "settings";
export type SortKey = "name" | "dir" | "type" | "mtime" | "size";

export interface SortSpec {
  key: SortKey;
  asc: boolean;
}

export interface AppState {
  query: string;
  mode: Mode;
  /** 结果筛选器状态（票 #73）：纯客户端谓词，永不进 `SearchReq`、不持久化。
   *  维度与语义见 `filters.ts`，词条见 CONTEXT.md「结果筛选」。 */
  filters: FilterState;
  /** 后端返回的全量结果集，恒为引擎默认序（相关度主 + mtime 次）。永不原地改写——
   *  相关度态就是把这份数组原样交给 view。 */
  hits: Hit[];
  /** 视图数组 = hits 经结果筛选 + 本地排序后的结果（票 #71）。表格与行号一切
   *  下标都指向它；`hits` 只在相关度态与它同引用。 */
  rows: Hit[];
  /** 后端护栏截断了结果集（#70）：`hits.length` 是上限而非命中数。 */
  truncated: boolean;
  total: number;
  elapsedMs: number;
  terms: string[];
  /** null = 相关度（后端原始顺序）；非 null = 本地排序。排序永不发 IPC。 */
  sort: SortSpec | null;
  loading: boolean;
  selectedIndex: number;
  view: View;
  /** 查询反馈行 content; null = nothing to say */
  feedback: Feedback | null;
}

export const state: AppState = {
  query: "",
  mode: "precise",
  filters: emptyFilters(),
  hits: [],
  rows: [],
  truncated: false,
  total: 0,
  elapsedMs: 0,
  terms: [],
  sort: null,
  loading: false,
  selectedIndex: -1,
  view: "search",
  feedback: null,
};

type Listener = () => void;
const listeners: Listener[] = [];

export function subscribe(fn: Listener): void {
  listeners.push(fn);
}

function notify(): void {
  for (const fn of listeners) fn();
}

export function patch(p: Partial<AppState>): void {
  Object.assign(state, p);
  notify();
}

let seq = 0;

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

async function invokeSearch(): Promise<SearchOut> {
  return search({ query: state.query, mode: state.mode });
}

/** Fresh search (filters/mode/query change): replaces the whole result set. */
export async function runSearch(): Promise<void> {
  const my = ++seq;
  // Filters narrow a search, they never replace one: an empty query must not
  // reach the backend — a filter-only request browses the whole index (the
  // "typed nothing, the type dropdown lists files anyway" bug). seq bump first
  // drops any in-flight search for a query the user has since cleared.
  if (!state.query.trim()) {
    clearSnippetCache();
    patch({
      loading: false,
      hits: [],
      rows: [],
      truncated: false,
      total: 0,
      elapsedMs: 0,
      terms: [],
      selectedIndex: -1,
      feedback: null,
    });
    return;
  }
  patch({ loading: true });
  try {
    const res = await invokeSearch();
    if (my !== seq) return;
    // A fresh result set = new truth for the popup cache (#74): anything the
    // hover popup fetched under the previous index state is stale from here.
    clearSnippetCache();
    patch({
      hits: res.hits,
      rows: viewRows(res.hits, state.sort, state.filters),
      truncated: res.truncated,
      total: res.total,
      elapsedMs: res.elapsed_ms,
      terms: res.terms,
      loading: false,
      selectedIndex: -1,
      feedback: hintFor(state.query, state.mode),
    });
  } catch (e) {
    if (my !== seq) return;
    console.error("search failed", e);
    clearSnippetCache();
    patch({
      loading: false,
      hits: [],
      rows: [],
      truncated: false,
      total: 0,
      terms: [],
      feedback: { kind: "error", code: String(e) },
    });
    renderEmpty(String(e));
  }
}

/**
 * 表头三态循环：降序 → 升序 → 相关度（票 #28 的交互决策，#71 改为纯本地）。
 * 只重排已在手的结果集，不发 IPC；相关度态 = 后端原始顺序。
 */
export function cycleSort(key: SortKey): void {
  const cur = state.sort;
  const next: SortSpec | null =
    cur && cur.key === key ? (cur.asc ? null : { key, asc: true }) : { key, asc: false };
  patch({
    sort: next,
    rows: viewRows(state.hits, next, state.filters),
    selectedIndex: -1,
  });
}

/** 筛选条件唯一的写入口：改完立刻重算视图行，**不发 IPC**（票 #73）。 */
export function setFilters(next: FilterState): void {
  state.filters = next;
  patch({ rows: viewRows(state.hits, state.sort, next), selectedIndex: -1 });
}

/** 清空全部筛选条件。结果集本身不变，只是视图回到全量。 */
export function clearAllFilters(): void {
  setFilters(emptyFilters());
}

function renderEmpty(msg: string): void {
  const el = document.getElementById("table-empty");
  if (el) {
    el.hidden = false;
    el.textContent = msg;
  }
}

/** Fuzzy mode drops phrase adjacency, so a quoted query gets a quiet reminder.
 *  Runs only after a successful search — a query that failed to parse reports its
 *  error instead. */
function hintFor(query: string, mode: Mode): Feedback | null {
  const quoted = query.includes('"') || query.includes("“") || query.includes("”");
  return mode === "fuzzy" && quoted ? { kind: "hint", key: "phraseFuzzyNote" } : null;
}

/**
 * 表格空态文案。查询串为空 → 不发搜索（#59）：结果筛选只收窄已有结果、从不构成
 * 一次查询，所以「什么都没搜」永远是空态，不会列出文件。命中非零但筛选后归零时
 * 说「筛选后无匹配」，好和「根本没有命中」区分开。
 */
export function emptyMessage(): string {
  if (!state.query.trim()) return t("noQuery");
  if (state.rows.length === 0 && !state.loading) {
    return state.hits.length > 0 ? t("noFilterMatch") : t("noResults");
  }
  return "";
}

