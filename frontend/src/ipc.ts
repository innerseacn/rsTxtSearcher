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
}

export interface SearchOut {
  hits: Hit[];
  total: number;
  /** True when the backend cut the result set at its guard (#70): `hits.length`
   *  is then the cap, not the match count. The UI says so out loud. */
  truncated: boolean;
  /** True when `total` is only a lower bound, not an exact count: the precise-
   *  mode verification budget ran out (#92), so more matches may exist beyond
   *  `total`. The count row renders 「≥ N · 结果过多，请细化查询」 in this state. */
  total_is_lower_bound: boolean;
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
  state: "idle" | "scanning" | "watching" | "watchingOff";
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
  watch_enabled: boolean;
  theme: "system" | "light" | "dark";
  language: "zh" | "en";
  hotkey: string;
}

export const search = (req: SearchReq): Promise<SearchOut> =>
  invoke("search", { req });

/** Where the preview text came from (票 #89, ADR-0004): byte-chunked disk read,
 *  the indexed extraction of a container format (by design), or the index-time
 *  snapshot (disk unreadable / non-UTF-8 — see `reason`). */
export type PreviewSource = "disk" | "extract" | "snapshot";
export type PreviewReason = "unreadable" | "non_utf8";

export interface PreviewOut {
  /** Chunk text for `disk`; the whole body one-shot for `extract`/`snapshot`. */
  text: string | null;
  /** Byte offset to pass back for the next disk chunk; absent at eof. */
  next_offset?: number;
  eof: boolean;
  source: PreviewSource;
  /** Only when `source === "snapshot"`. */
  reason?: PreviewReason;
}

export const preview = (path: string, offset?: number): Promise<PreviewOut> =>
  invoke("preview", { path, offset: offset ?? null });

/** One window of the table preview (票 #90): `rows` is the grid
 *  `[offset, offset + rows.length)`. Same source/reason vocabulary as
 *  `PreviewOut`; every source windows, so scrolling past a `snapshot`
 *  fallback keeps advancing. */
export interface TablePreviewOut {
  rows: string[][];
  /** Row index to pass back for the next window; absent at eof. */
  next_offset?: number;
  eof: boolean;
  source: PreviewSource;
  /** Only when `source === "snapshot"`. */
  reason?: PreviewReason;
}

export const previewTable = (path: string, offset?: number): Promise<TablePreviewOut> =>
  invoke("preview_table", { path, offset: offset ?? null });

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
