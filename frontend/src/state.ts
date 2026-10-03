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
  hits: Hit[];
  total: number;
  elapsedMs: number;
  terms: string[];
  sort: SortSpec | null;
  loading: boolean;
  selectedIndex: number;
  view: View;
  /** 查询反馈行 content; null = nothing to say */
  feedback: Feedback | null;
}

const PAGE = 200;
const SORT_CAP = 2000;

export const state: AppState = {
  query: "",
  mode: "precise",
  filters: {},
  category: "",
  timeRange: "",
  hits: [],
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

function sortHits(hits: Hit[], sort: SortSpec | null): Hit[] {
  if (!sort) return hits;
  const dir = sort.asc ? 1 : -1;
  const out = [...hits];
  out.sort((a, b) => {
    switch (sort.key) {
      case "name":
        return dir * a.name.localeCompare(b.name);
      case "dir":
        return dir * a.path.localeCompare(b.path);
      case "type":
        return dir * a.category.localeCompare(b.category);
      case "mtime":
        return dir * (a.mtime - b.mtime);
      case "size":
        return dir * (a.size - b.size);
    }
  });
  return out;
}

async function invokeSearch(
  limit: number,
  opts?: { sort?: "mtime" | "size"; asc?: boolean; offset?: number },
): Promise<SearchOut> {
  return search({
    query: state.query,
    mode: state.mode,
    filters: state.filters,
    limit,
    ...opts,
  });
}

/** mtime/size ride down to the backend (fast fields); name/dir/type stay client-side. */
function backendSortParam(): { sort?: "mtime" | "size"; asc?: boolean } | undefined {
  const s = state.sort;
  if (s && (s.key === "mtime" || s.key === "size")) return { sort: s.key, asc: s.asc };
  return undefined;
}

/** Fresh search (filters/mode/query change): resets hits. */
export async function runSearch(): Promise<void> {
  const my = ++seq;
  patch({ loading: true });
  try {
    const res = await invokeSearch(PAGE, backendSortParam());
    if (my !== seq) return;
    patch({
      hits: sortHits(res.hits, state.sort),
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
      total: 0,
      terms: [],
      feedback: { kind: "error", code: String(e) },
    });
    renderEmpty(String(e));
  }
}

/** Infinite scroll: fetch the next window (or a big batch when sorting). */
export async function loadMore(): Promise<void> {
  if (state.loading) return;
  const my = seq;
  const sort = state.sort;
  const backend = Boolean(sort && (sort.key === "mtime" || sort.key === "size"));
  // string columns (name/dir/type) sort one capped window client-side (ADR-0001)
  const clientWindow = sort && !backend ? Math.min(state.total, SORT_CAP) : 0;
  if (state.hits.length >= state.total) return;
  if (clientWindow > 0 && state.hits.length >= clientWindow) return;
  patch({ loading: true });
  try {
    let res: SearchOut;
    let next: Hit[];
    if (backend) {
      // mtime/size: backend global order — append the next page at its offset
      res = await invokeSearch(PAGE, { ...backendSortParam(), offset: state.hits.length });
      const seen = new Set(state.hits.map((h) => h.path));
      next = [...state.hits, ...res.hits.filter((h) => !seen.has(h.path))];
    } else if (sort) {
      // replace with the whole capped window — the old append duplicated rows
      res = await invokeSearch(clientWindow);
      next = sortHits(res.hits, sort);
    } else {
      // relevance: backend offset paging (uncapped) — deduped against index shifts
      res = await invokeSearch(PAGE, { offset: state.hits.length });
      const seen = new Set(state.hits.map((h) => h.path));
      next = [...state.hits, ...res.hits.filter((h) => !seen.has(h.path))];
    }
    if (my !== seq) return;
    patch({
      hits: next,
      total: res.total,
      elapsedMs: res.elapsed_ms,
      loading: false,
    });
  } catch (e) {
    if (my !== seq) return;
    console.error("loadMore failed", e);
    patch({ loading: false });
  }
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

/** Preset ranges → time_from/time_to (unix seconds). */
export function setTimeRange(preset: string): void {
  const now = Math.floor(Date.now() / 1000);
  let from: number | null = null;
  const day = 86400;
  const startOfToday = now - (now % day); // UTC-ish, fine for filtering
  switch (preset) {
    case "today":
      from = startOfToday;
      break;
    case "7d":
      from = now - 7 * day;
      break;
    case "30d":
      from = now - 30 * day;
      break;
    case "365d":
      from = now - 365 * day;
      break;
    default:
      from = null;
  }
  state.filters = { ...state.filters, time_from: from, time_to: null };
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
  if (!state.query.trim() && !hasActiveFilters()) return t("noQuery");
  if (state.hits.length === 0 && !state.loading) return t("noResults");
  return "";
}

export function hasActiveFilters(): boolean {
  const f = state.filters;
  return Boolean(
    (f.categories && f.categories.length) || f.dir || f.time_from != null,
  );
}
