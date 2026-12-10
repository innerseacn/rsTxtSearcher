import { invoke } from "@tauri-apps/api/core";
import { search, type Hit, type SearchOut } from "./ipc";
import { emptyFilters, type FilterState } from "./filters";
import { t, type Feedback } from "./i18n";
import { emptyMessageKey, project, type ResultMeta } from "./result-view";
import { floorProbeFirst, profileLog, profileStart, searchProfileOn } from "./search-profile";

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
   *  维度与语义见 `filters.ts`，词条见 GLOSSARY.md「结果筛选」。 */
  filters: FilterState;
  /** 后端返回的全量结果集，恒为引擎默认序（相关度主 + mtime 次）。永不原地改写——
   *  相关度态就是把这份数组原样交给 view。 */
  hits: Hit[];
  /** 视图数组 = hits 经结果筛选 + 本地排序后的结果（票 #71）。表格与行号一切
   *  下标都指向它；`hits` 只在相关度态与它同引用。 */
  rows: Hit[];
  /** 计数行形态（票 #260）：与 `rows` 同一次投影产出，`main.ts::renderMeta` 只
   *  按 kind 映射文案，不再自行数 rows/hits/total。null = 还没有结果。 */
  meta: ResultMeta | null;
  /** 后端护栏截断了结果集（#70）：`hits.length` 是上限而非命中数。 */
  truncated: boolean;
  /** `total` 是下界而非精确命中数（#92 验证预算耗尽）：计数行渲染「≥ N」形态。 */
  totalIsLowerBound: boolean;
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
  meta: null,
  truncated: false,
  totalIsLowerBound: false,
  total: 0,
  elapsedMs: 0,
  terms: [],
  sort: null,
  loading: false,
  selectedIndex: -1,
  view: "search",
  feedback: null,
};

/** Which `AppState` keys a `patch` actually changed (reference/value inequality). */
export type StateChange = Partial<Record<keyof AppState, true>>;

type Listener = (changed: StateChange) => void;
const listeners: Listener[] = [];

export function subscribe(fn: Listener): void {
  listeners.push(fn);
}

function notify(changed: StateChange): void {
  for (const fn of listeners) fn(changed);
}

export function patch(p: Partial<AppState>): void {
  const changed: StateChange = {};
  for (const k of Object.keys(p) as (keyof AppState)[]) {
    if (state[k] !== p[k]) changed[k] = true;
  }
  Object.assign(state, p);
  notify(changed);
}

let seq = 0;
/** #295: alternates the transport-floor probe before / after the search. */
let pingTurn = 0;

/** 当前结果集投影的输入（`SearchOut` 形状，供 `project` 在排序/筛选重算时复用）。 */
function searchOut(): SearchOut {
  return {
    hits: state.hits,
    total: state.total,
    truncated: state.truncated,
    total_is_lower_bound: state.totalIsLowerBound,
    elapsed_ms: state.elapsedMs,
    terms: state.terms,
  };
}

async function invokeSearch(): Promise<SearchOut> {
  return search({ query: state.query, mode: state.mode });
}

/** #295: the zero-work command used as the IPC transport floor probe. */
const ping = (): Promise<string> => invoke("ping");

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
      meta: null,
      truncated: false,
      totalIsLowerBound: false,
      total: 0,
      elapsedMs: 0,
      terms: [],
      selectedIndex: -1,
      feedback: null,
    });
    return;
  }
  // #295 transport floor: a zero-work ping round trip, sampled alternately
  // before / after the search so "first message after idle" cannot bias it.
  const gate = searchProfileOn();
  const pingFirst = gate && floorProbeFirst(++pingTurn);
  if (pingFirst) {
    const tFloor = profileStart();
    await ping();
    profileLog("ipc_floor", tFloor);
  }

  const tSubmit = profileStart();
  patch({ loading: true });
  // dispatch = loading-state render; ipc_roundtrip = the invoke itself.
  // submit_to_ipc stays the total: dispatch + ipc_roundtrip.
  profileLog("dispatch", tSubmit);
  try {
    const tInvoke = profileStart();
    const res = await invokeSearch();
    profileLog("ipc_roundtrip", tInvoke);
    if (my !== seq) return;
    profileLog("submit_to_ipc", tSubmit, ` hits=${res.hits.length} total=${res.total}`);
    const tLand = profileStart();
    const view = project(res, state.filters, state.sort);
    patch({
      hits: res.hits,
      rows: view.rows,
      meta: view.meta,
      truncated: res.truncated,
      totalIsLowerBound: res.total_is_lower_bound,
      total: res.total,
      elapsedMs: res.elapsed_ms,
      terms: res.terms,
      loading: false,
      selectedIndex: -1,
      feedback: hintFor(state.query, state.mode),
    });
    profileLog("project_and_patch", tLand);
    if (tSubmit && typeof requestAnimationFrame !== "undefined") {
      // rAF runs just before the next paint: this is the frame the result
      // list is committed to, not a post-paint timestamp.
      requestAnimationFrame(() => profileLog("result_painted", tSubmit));
    }
    if (gate && !pingFirst) {
      const tFloor = profileStart();
      await ping();
      profileLog("ipc_floor", tFloor);
    }
  } catch (e) {
    if (my !== seq) return;
    console.error("search failed", e);
    patch({
      loading: false,
      hits: [],
      rows: [],
      meta: null,
      truncated: false,
      totalIsLowerBound: false,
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
  const view = project(searchOut(), state.filters, next);
  patch({
    sort: next,
    rows: view.rows,
    meta: view.meta,
    selectedIndex: -1,
  });
}

/** 筛选条件唯一的写入口：改完立刻重算视图行，**不发 IPC**（票 #73）。 */
export function setFilters(next: FilterState): void {
  const view = project(searchOut(), next, state.sort);
  patch({ filters: next, rows: view.rows, meta: view.meta, selectedIndex: -1 });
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
  const key = emptyMessageKey(state.query.trim() !== "", state.loading, state.hits, state.rows);
  return key === "" ? "" : t(key);
}

