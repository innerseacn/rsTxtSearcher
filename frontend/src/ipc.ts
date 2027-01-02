import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import type { BootstrapProgressEvent } from "./bootstrap-progress.ts";
import type { ConsequencePlan } from "./config-transition";
import type { Clause } from "./explain";
import type { ResultInput } from "./result-view.ts";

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

/** Tauri search 命令的 wire 形状（serde snake_case），仅供 IPC adapter 内部使用。
 *  领域侧一律只看 ResultInput；两者之间的转换只发生在 search() 一次。 */
interface SearchOutWire {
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
  /** 候选文件总数（#209）：null = 并行预扫描未定/已取消（保持跑马灯），
   *  数字 = 候选数（含 unchanged，可能高估）；0 = 空目录（按 100% 完成处理）。 */
  files_total: number | null;
  files_indexed: number;
  files_skipped: number;
  files_removed: number;
  files_failed: number;
  /** Files met this pass with no extractor (票 #98) — never part of
   *  `files_failed`. */
  files_unsupported: number;
  unsupported_exts: number;
  files_unsupported_removed: number;
  elapsed_secs: number;
  eta_secs: number | null;
  done: boolean;
  /** #345: pass ended through a cancel point; hides the bar and shows the status hint. */
  cancelled: boolean;
  /** #348: true for a cancellable full scan round, false for plugin old-file
   *  re-extraction progress that reuses the same scan_progress event. */
  cancellable: boolean;
}

export interface Status {
  state: "idle" | "scanning" | "watching" | "watchingOff";
  progress: Progress | null;
  /** meta.db rows with status=failed — the failure report's headline number (#41) */
  failed_total: number;
  /** Files with no extractor, and how many extensions that covers (票 #98). A
   *  separate ledger: this is never folded into `failed_total`. */
  unsupported_total: number;
  unsupported_exts: number;
}

/** One group of the 未索引文件 panel (#129). `key` doubles as the i18n key
 *  suffix (groupParse/groupEncrypted/…) and the `unindexedFiles` argument. */
export interface UnindexedGroupSummary {
  /** "parse" | "encrypted" | "archive" | "image" | "other". */
  key: string;
  count: number;
}

/** One file behind a panel group, unified across the two ledgers (#129): a
 *  failure row fills `reason`/`detail`/`failed_at`, a coverage row fills
 *  `seen_at`. Never both — the two ledgers stay disjoint. */
export interface UnindexedFileRow {
  name: string;
  path: string;
  ext: string;
  /** The group the row was asked for, echoed back. */
  group: string;
  size: number;
  mtime: number;
  reason: string | null;
  detail: string | null;
  failed_at: number | null;
  seen_at: number | null;
  /** #299: which ledger produced the row — "failed" | "coverage" |
   *  "no_text_layer". Only "no_text_layer" is an indexed scanned PDF; an
   *  image with no extractor is "coverage" and is a different kind of file. */
  source: string;
}

/** #299: UI 判定口径 —— 只有 no_text_layer 来源才显示「扫描件 / 无文本层」
 *  说明；image 组里无 extractor 的 coverage 行不算。 */
export function isScannedPdfRow(row: Pick<UnindexedFileRow, "source">): boolean {
  return row.source === "no_text_layer";
}

export interface Config {
  include_roots: string[];
  /** #250: scan roots whose index + meta.db live in `<root>/.rstxt-index/`.
   *  Always sent by the settings form (derived from the per-root toggles) and
   *  by the preview-wrap round-trip; the backend still treats a missing field
   *  as "keep the stored list" and an explicit `[]` as a real clear. */
  local_index_roots: string[];
  exclude_dirs: string[];
  exclude_patterns: string[];
  skip_hidden: boolean;
  scan_interval: string;
  watch_enabled: boolean;
  theme: "system" | "light" | "dark";
  language: "zh" | "en";
  /** Global-hotkey accelerator (票 #115). Empty string = hotkey disabled. */
  hotkey: string;
  /** Preview soft-wrap preference (票 #139). Text-only; table mode ignores it. */
  preview_wrap: boolean;
  /** Preview tool panel default-open preference (票 #335 定案 F / #343).
   *  Applied on the next preview open; pure UI preference. */
  preview_panel_default_open: boolean;
  /** Explorer right-click "Search here" entry (票 #123, Windows-only). */
  context_menu: boolean;
  /** #319: discovered plugins are off until enabled here. One flat object per
   *  plugin id mirrors config.toml `[plugins.<id>]`: `enabled` is the host
   *  switch, every other key is an opaque option value passed to the sidecar. */
  plugins?: Record<string, PluginConfigWire>;
}

/** #319: one `[plugins.<id>]` entry on the wire (flat, no nested options). */
export interface PluginConfigWire {
  enabled: boolean;
  [option: string]: string | boolean;
}

/** #323: one pinned runtime component of a plugin. */
export interface PluginComponentInfo {
  name: string;
  version: string;
  filename: string;
  kind: string;
  license: string;
  installed: boolean;
}

/** #323: runtime readiness for a plugin with pinned `components.json`. */
export interface PluginRuntimeInfo {
  ready: boolean;
  installed: number;
  total: number;
  missing: string[];
  components: PluginComponentInfo[];
  licenses_dir: string;
  bootstrap_available: boolean;
}

/** #329: per-plugin in-memory counters since the app process started. */
export interface PluginStats {
  files: number;
  ok: number;
  failed: number;
  elapsed_ms: number;
}

/** #329: self-reported per-file ceilings from manifest.toml. */
export interface PluginLimits {
  max_input_bytes: number;
  max_output_chars: number;
  timeout_ms: number;
}

/** #319: one first-party plugin as seen by the settings page. */
export interface PluginInfo {
  id: string;
  version: string;
  protocol_version: number;
  extensions: string[];
  no_text_layer: boolean;
  options: { key: string; kind: string; default: string | null }[];
  enabled: boolean;
  values: Record<string, string>;
  runtime: PluginRuntimeInfo;
  /** #329: display data for the plugin management card. */
  limits: PluginLimits;
  stats: PluginStats;
  recent_errors: string[];
  log_path: string;
  env_os: string | null;
  env_arch: string | null;
  env_os_mismatch: boolean;
  env_arch_mismatch: boolean;
  env_system_pdf_renderer_required: boolean;
  /** #347: persisted "old files need recognition" flag from config.toml. */
  pending_reextract: boolean;
}

/** #323: result of one confirmed online bootstrap run. */
export interface PluginBootstrapResult {
  ok: boolean;
  installed: number;
  missing: string[];
  runtime: PluginRuntimeInfo;
}

export const pluginList = (): Promise<PluginInfo[]> => invoke("plugin_list");

/** #323: download only pinned component URLs after explicit confirmation. */
export const pluginBootstrap = (
  id: string,
  confirm: boolean,
): Promise<PluginBootstrapResult> => invoke("plugin_bootstrap", { id, confirm });

/** #329: counts returned by one precise old-file recognition run. */
export interface PluginReextractOut {
  indexed: number;
  still_failed: number;
  gone: number;
}

/** #329: recognize old files declared by one plugin after explicit user click. */
export const pluginReextractOld = (id: string): Promise<PluginReextractOut> =>
  invoke("plugin_reextract_old", { id });

/** #323: import a prebuilt offline bundle — no network access involved. */
export const pluginImportOffline = (
  id: string,
  path: string,
): Promise<PluginBootstrapResult> => invoke("plugin_import_offline", { id, path });

/** Bytes freed by `pluginUninstall` (deleted plugin tree). */
export interface PluginUninstallOut {
  freed_bytes: number;
}

/** Uninstall one plugin: persistent marker + config cleanup + directory
 *  delete. The index is untouched; reinstalling restores the plugin. */
export const pluginUninstall = (id: string): Promise<PluginUninstallOut> =>
  invoke("plugin_uninstall", { id });

/** wire 转 domain 的唯一发生点：投影与 state 都不再接触 snake_case DTO。 */
export async function search(req: SearchReq): Promise<ResultInput> {
  const wire = await invoke<SearchOutWire>("search", { req });
  return {
    hits: wire.hits,
    total: wire.total,
    truncated: wire.truncated,
    totalIsLowerBound: wire.total_is_lower_bound,
    elapsedMs: wire.elapsed_ms,
    terms: wire.terms,
  };
}

/** Where the preview text came from (票 #89, ADR-0004): byte-chunked disk read,
 *  the indexed extraction of a container format (by design), or the index-time
 *  snapshot (disk unreadable / non-UTF-8 — see `reason`). */
export type PreviewSource = "disk" | "extract" | "snapshot";
export type PreviewReason = "unreadable" | "non_utf8";

/** #349: additive backend hint from core `preview_hint` (category_for_path +
 *  serves_disk_text) so the UI knows the initial source, table capability and
 *  PDF note before the first preview response arrives. */
export interface PreviewHintOut {
  /** `Category::as_str()` registry key. */
  category: string;
  can_table: boolean;
  /** True = disk bytes are the preview text (`source: disk`); false = one-shot
   *  indexed extraction (`source: extract`, e.g. pdf/docx/xls/xlsx/`.et`). */
  disk_text: boolean;
  is_pdf: boolean;
}

export const previewHint = (path: string): Promise<PreviewHintOut> =>
  invoke("preview_hint", { path });

export interface PreviewOut {
  /** Chunk text for `disk`; the whole body one-shot for `extract`/`snapshot`. */
  text: string | null;
  /** Byte offset to pass back for the next disk chunk; absent at eof. */
  next_offset?: number;
  eof: boolean;
  source: PreviewSource;
  /** Only when `source === "snapshot"`. */
  reason?: PreviewReason;
  /** #339: total file bytes when known (disk mode); absent = indeterminate. */
  total_bytes?: number;
  /** #349 additive core `serves_disk_text` hint; independent of `source`. */
  disk_text: boolean;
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
  /** #339: total row count when known; absent = indeterminate. */
  total_rows?: number;
  /** #349 additive core `serves_disk_text` hint (see `PreviewOut`). */
  disk_text: boolean;
}

export const previewTable = (path: string, offset?: number): Promise<TablePreviewOut> =>
  invoke("preview_table", { path, offset: offset ?? null });

export const configGet = (): Promise<Config> => invoke("config_get");

export const configSet = (cfg: Config): Promise<ConsequencePlan> =>
  invoke("config_set", { cfg });

/** Round-trip probe used by the search profiler (#302). */
export const ping = (): Promise<string> => invoke("ping");

/** Parse the query once in Rust and return the pre-order clause rows (#146). */
export const explain = (query: string): Promise<Clause[]> =>
  invoke("explain", { query });

/** #170 全局热键前置冲突检测的返回状态，SettingsPanel.vue 按此走 i18n 出提示。 */
export type HotkeyCheckStatus =
  | "ok"
  | "invalid"
  | "occupied"
  | "reserved"
  | "unverified";

/** #170 advisory 预检结果：`detail` 只带后端原始原因供排查（悬停可见）。 */
export interface HotkeyCheckOutcome {
  status: HotkeyCheckStatus;
  /** 后端原始原因，仅 `invalid` / `occupied` / `unverified` 时有值。 */
  detail?: string;
}

/** #170 查询一条 accelerator 的前置冲突检测（advisory，不阻断保存；最终裁决
 *  仍是 config_set → hotkey::apply）。空串 = 禁用，返回 ok。 */
export const hotkeyCheck = (accelerator: string): Promise<HotkeyCheckOutcome> =>
  invoke("hotkey_check", { accelerator });

/** Live OS autostart state (票 #115) — read back from the system, not a cached flag. */
export const autostartGet = (): Promise<boolean> => invoke("autostart_get");

/** Turn OS autostart on/off immediately (票 #115). */
export const autostartSet = (enabled: boolean): Promise<void> =>
  invoke("autostart_set", { enabled });

/** 后端编译目标平台（票 #122，`std::env::consts::OS`）："windows" / "macos" /
 *  "linux" …。设置页据此决定「开机自启」开关显隐，替代 navigator.userAgent 嗅探。 */
export const platform = (): Promise<string> => invoke("platform");

/** 后端编译目标 CPU 架构（`std::env::consts::ARCH`）："aarch64" / "x86_64" …。 */
export const arch = (): Promise<string> => invoke("arch");

export const serviceStatus = (): Promise<Status> => invoke("service_status");

export const scanNow = (): Promise<boolean> => invoke("scan_now");

/** #345: cancel only the current scan round; returns whether a scan was running. */
export const cancelScan = (): Promise<boolean> => invoke("cancel_scan");

/** One unlock attempt's result (#130): `indexed` is what the UI keys on
 *  (the file is searchable now); `outcome` is the scanner's raw verdict. */
export interface UnlockOut {
  indexed: boolean;
  /** "indexed" | "failed" | "ignored" | "removed" | "unsupported" | … */
  outcome: string;
}

/** Unlock one encrypted file with a password and re-index it (#130). The
 *  password lives in process memory only — never persisted. Errors come back
 *  as strings: the stable code `wrong_password` (keep the 加密 state),
 *  `scan_in_progress`, or the raw service error text. */
export const unlockFile = (path: string, password: string): Promise<UnlockOut> =>
  invoke("unlock_file", { path, password });

/** #173: the one-line result of re-parsing a whole 未索引文件 group. Counts
 *  come straight from the backend's `UpdateOutcome` buckets. */
export interface ReparseGroupOut {
  indexed: number;
  still_failed: number;
  gone: number;
}

/** #173: force-re-extract every file in the `parse` group (across all pages)
 *  with one index commit. Errors come back as strings: `scan_in_progress`
 *  (Busy — never a silent empty list), `service_unavailable`,
 *  `reparse_group_not_parse`, or the raw service error text. */
export const reparseGroup = (group: string): Promise<ReparseGroupOut> =>
  invoke("reparse_group", { group });

/** The 未索引文件 panel's five headline counts (#129), always all five groups
 *  in display order — a zero count is a real fact, not an omission. */
export const unindexedSummary = (): Promise<UnindexedGroupSummary[]> =>
  invoke("unindexed_summary");

/** One window of the files behind a clicked group. The group's exact total is
 *  the `count` the summary already shipped. */
export const unindexedFiles = (
  group: string,
  offset = 0,
  limit?: number,
): Promise<UnindexedFileRow[]> =>
  invoke("unindexed_files", { group, offset, limit: limit ?? null });

/** #272: write the CSV the save dialog returned. The frontend owns the text
 *  (headers, quoting, BOM); the backend only validates and writes atomically. */
export const exportCsv = (path: string, content: string): Promise<void> =>
  invoke("export_csv", { path, content });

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

/** Per-component online bootstrap progress emitted by `plugin_bootstrap`. */
export const onBootstrapProgress = (cb: (p: BootstrapProgressEvent) => void): Promise<UnlistenFn> =>
  listen<BootstrapProgressEvent>("plugin_bootstrap_progress", (e) => cb(e.payload));

/** 一次外部唤起（票 #116）：命令行参数 `--search/--ext/--path` 与
 *  `rstxt://search?q=…&path=…&ext=…` 归一成同一个请求；认不出来的 URL 是
 *  `error`，机器码走 `feedbackText` 的双语分支。 */
export type LaunchMessage =
  | { kind: "search"; query: string | null; path: string | null; ext: string | null }
  | { kind: "error"; code: string; detail: string };

/** 冷启动的那一次唤起：Rust 侧在前端就绪前先存着，boot 时由这里取走（取走即
 *  标记就绪，之后的唤起走 `launch_request` 事件）。没有则返回 null。 */
export const pendingLaunch = (): Promise<LaunchMessage | null> => invoke("pending_launch");

export const onLaunchRequest = (cb: (m: LaunchMessage) => void): Promise<UnlistenFn> =>
  listen<LaunchMessage>("launch_request", (e) => cb(e.payload));

export const openFile = (path: string): Promise<void> => openPath(path);

export const revealDir = (path: string): Promise<void> => revealItemInDir(path);