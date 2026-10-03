import { search, type Filters, type Hit, type SearchOut } from "./ipc";
import { t } from "./i18n";

export type Mode = "fuzzy" | "precise" | "syntax";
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

async function invokeSearch(limit: number): Promise<SearchOut> {
  return search({
    query: state.query,
    mode: state.mode,
    filters: state.filters,
    limit,
  });
}

/** Fresh search (filters/mode/query change): resets hits. */
export async function runSearch(): Promise<void> {
  const my = ++seq;
  patch({ loading: true });
  try {
    const res = await invokeSearch(PAGE);
    if (my !== seq) return;
    patch({
      hits: sortHits(res.hits, state.sort),
      total: res.total,
      elapsedMs: res.elapsed_ms,
      terms: res.terms,
      loading: false,
      selectedIndex: -1,
    });
  } catch (e) {
    if (my !== seq) return;
    console.error("search failed", e);
    patch({ loading: false, hits: [], total: 0, terms: [] });
    renderEmpty(String(e));
  }
}

/** Infinite scroll: fetch the next window (or a big batch when sorting). */
export async function loadMore(): Promise<void> {
  if (state.loading || state.hits.length >= state.total) return;
  const my = seq;
  patch({ loading: true });
  try {
    const wantSort = state.sort !== null;
    const limit = wantSort
      ? Math.min(state.total, SORT_CAP)
      : state.hits.length + PAGE;
    const res = await invokeSearch(limit);
    if (my !== seq) return;
    const fresh = wantSort ? res.hits : res.hits.slice(state.hits.length);
    patch({
      hits: sortHits([...state.hits, ...fresh], state.sort),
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
