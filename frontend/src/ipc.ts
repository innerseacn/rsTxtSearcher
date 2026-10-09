import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";

export interface Hit {
  path: string;
  name: string;
  ext: string;
  category: string;
  mtime: number;
  size: number;
  /** Result-filter group (`document`/`sheet`/`image`/`other`, #68 §6) — NOT the
   *  index `category` field; the two vocabularies must not be mixed. */
  ext_group: string;
  /** The fragment lives on demand now (#74): ask `snippet(path, query, mode)`
   *  after 2s of hover instead of shipping one per row. */
}

export interface SearchOut {
  hits: Hit[];
  total: number;
  /** True when the backend cut the result set at its guard (#70): `hits.length`
   *  is then the cap, not the match count. The UI says so out loud. */
  truncated: boolean;
  elapsed_ms: number;
  terms: string[];
}

export interface SearchReq {
  query: string;
  mode: string;
}

export interface Progress {
  files_seen: number;
  files_indexed: number;
  files_skipped: number;
  files_removed: number;
  files_failed: number;
  elapsed_secs: number;
  eta_secs: number | null;
  done: boolean;
}

export interface Status {
  state: "idle" | "scanning" | "watching";
  progress: Progress | null;
  /** meta.db rows with status=failed — the failure report's headline number (#41) */
  failed_total: number;
}

export interface FailedFile {
  name: string;
  path: string;
  ext: string;
  category: string;
  /** stable machine token: "too_large" | "timeout" | "parse" */
  reason: string;
  detail: string | null;
  mtime: number;
  size: number;
}

export interface Config {
  include_roots: string[];
  exclude_dirs: string[];
  exclude_patterns: string[];
  skip_hidden: boolean;
  scan_interval: string;
  theme: "system" | "light" | "dark";
  language: "zh" | "en";
  hotkey: string;
}

export const search = (req: SearchReq): Promise<SearchOut> =>
  invoke("search", { req });

export interface PreviewOut {
  text: string | null;
  truncated: boolean;
}

export const preview = (path: string): Promise<PreviewOut> =>
  invoke("preview", { path });

/** On-demand hover-popup fragment (#74). `text` empty = nothing to show
 *  (file gone from the index, no matching shard, or fuzzy mode's known-empty
 *  fragment) → the popup stays closed, same as a failed preview. */
export interface SnippetOut {
  text: string;
  /** UTF-8 byte ranges inside `text`, in the query's preview-term vocabulary. */
  highlights: [number, number][];
}

export const snippet = (path: string, query: string, mode: string): Promise<SnippetOut> =>
  invoke("snippet", { path, query, mode });

// ---- snippet cache: in-flight dedup + "same path, same query, already have it" ----
//
// Keyed by query+mode+path: a different search is a different fragment (the
// marks come from that query's terms), the same search re-hovering the same
// row must not re-ask the backend (#74).
const inflight = new Map<string, Promise<SnippetOut>>();
const done = new Map<string, SnippetOut>();

/** Dropped when a fresh search response lands: the index may have moved under
 *  us (file changed → re-index), so a fragment cached for the same query+path
 *  is no longer trustworthy. Within one result set the cache stands — that's
 *  the "same path, don't ask twice" contract (#74). */
export function clearSnippetCache(): void {
  done.clear();
}

export function snippetCached(path: string, query: string, mode: string): Promise<SnippetOut> {
  const key = `${query}\u0000${mode}\u0000${path}`;
  const hit = done.get(key);
  if (hit) return Promise.resolve(hit);
  const pending = inflight.get(key);
  if (pending) return pending; // a hover already asked for this one
  const req = snippet(path, query, mode)
    .then((res) => {
      done.set(key, res);
      return res;
    })
    .finally(() => inflight.delete(key));
  inflight.set(key, req);
  return req;
}
export const configGet = (): Promise<Config> => invoke("config_get");

export const configSet = (cfg: Config): Promise<void> => invoke("config_set", { cfg });

export const serviceStatus = (): Promise<Status> => invoke("service_status");

export const scanNow = (): Promise<boolean> => invoke("scan_now");

/** Files whose extraction failed, path-ordered (backend caps at 500 per call). */
export const failedFiles = (limit?: number): Promise<FailedFile[]> =>
  invoke("failed_files", { limit: limit ?? null });

export const dataDir = (): Promise<string> => invoke("data_dir");

/** Pointer slots behind the storage rows (票 #52). Both null = no usable
 *  pointer (none yet, or unreadable) → the UI shows neither row. A `previous`
 *  with `previous_reachable: true` is a live fallback, not residue. */
export interface PointerStatus {
  current: string | null;
  previous: string | null;
  previous_reachable: boolean;
}

export const pointerStatus = (): Promise<PointerStatus> => invoke("pointer_status");

/** Drops the stale `previous=` slot only — "cleared" or "nothing". Never
 *  deletes a directory or the pointer file. */
export const clearPointerPrevious = (): Promise<string> =>
  invoke("clear_pointer_previous");

export const relocateStorage = (path: string): Promise<string> =>
  invoke("relocate_storage", { path });

// never resolves: the app restarts in place
export const restartApp = (): Promise<void> => invoke("restart_app");

export const onProgress = (cb: (p: Progress) => void): Promise<UnlistenFn> =>
  listen<Progress>("scan_progress", (e) => cb(e.payload));

export const openFile = (path: string): Promise<void> => openPath(path);

export const revealDir = (path: string): Promise<void> => revealItemInDir(path);
