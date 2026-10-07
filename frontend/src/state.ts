import { search, type Filters, type Hit, type SearchOut } from "./ipc";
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
  filters: Filters;
  category: string; // "" = all (mirrors filters.categories)
  timeRange: ""; // marker union for select value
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
  filters: {},
  category: "",
  timeRange: "",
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
 * 结果视图 = 全量 `hits` 经本地排序（票 #71）。相关度态（`sort === null`）
 * 直接返回原数组——后端一次给全、按引擎默认序返回，没有第二次请求。
 * T6 的结果筛选器会在排序前插一道客户端谓词。
 */
function localSort(hits: Hit[], sort: SortSpec | null): Hit[] {
  if (!sort) return hits;
  const dir = sort.asc ? 1 : -1;
  const out = hits.map((h, i) => ({ h, i }));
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
  return search({
    query: state.query,
    mode: state.mode,
    filters: state.filters,
  });
}

/** Fresh search (filters/mode/query change): replaces the whole result set. */
export async function runSearch(): Promise<void> {
  const my = ++seq;
  // Filters narrow a search, they never replace one: an empty query must not
  // reach the backend — a filter-only request browses the whole index (the
  // "typed nothing, the type dropdown lists files anyway" bug). seq bump first
  // drops any in-flight search for a query the user has since cleared.
  if (!state.query.trim()) {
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
    patch({
      hits: res.hits,
      rows: localSort(res.hits, state.sort),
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
  patch({ sort: next, rows: localSort(state.hits, next), selectedIndex: -1 });
}

export function setCategory(cat: string): void {
  state.category = cat;
  state.filters = { ...state.filters, categories: cat ? [cat] : null };
  void runSearch();
}

export function setDir(dir: string): void {
  state.filters = { ...state.filters, dir: dir || null };
  void runSearch();
}

/** Local-timezone midnight (unix seconds) of the calendar day containing `d`. */
function startOfLocalDay(d: Date): number {
  const midnight = new Date(d.getFullYear(), d.getMonth(), d.getDate());
  return Math.floor(midnight.getTime() / 1000);
}

/** Preset ranges → time_from/time_to (unix seconds).
 *
 * Calendar presets (today/yesterday) anchor to local-timezone midnights — NOT
 * UTC — so "today" is correct during 0:00–8:00 in UTC+8. "yesterday" is the
 * closed interval [昨日00:00, 今日00:00−1s], the first preset that makes
 * `time_to` reachable in the UI. "60d" is a rolling anchor (timezone-free). */
export function setTimeRange(preset: string): void {
  const now = Math.floor(Date.now() / 1000);
  const day = 86400;
  const nowDate = new Date();
  let from: number | null = null;
  let to: number | null = null;
  switch (preset) {
    case "today":
      from = startOfLocalDay(nowDate);
      break;
    case "yesterday":
      from = startOfLocalDay(
        new Date(nowDate.getFullYear(), nowDate.getMonth(), nowDate.getDate() - 1),
      );
      to = startOfLocalDay(nowDate) - 1; // closed end: exactly yesterday, all day
      break;
    case "60d":
      from = now - 60 * day; // rolling: now−60d .. now
      break;
    default:
      from = null;
  }
  state.filters = { ...state.filters, time_from: from, time_to: to };
  void runSearch();
}

export function resetFilters(): void {
  state.category = "";
  state.filters = {};
  const cat = document.getElementById("f-category") as HTMLSelectElement | null;
  if (cat) cat.value = "";
  const dir = document.getElementById("f-dir") as HTMLInputElement | null;
  if (dir) dir.value = "";
  const time = document.getElementById("f-time") as HTMLSelectElement | null;
  if (time) time.value = "";
  void runSearch();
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

export function emptyMessage(): string {
  if (!state.query.trim()) return t("noQuery"); // filters narrow a search, never replace it (see the runSearch gate)
  if (state.rows.length === 0 && !state.loading) return t("noResults");
  return "";
}

