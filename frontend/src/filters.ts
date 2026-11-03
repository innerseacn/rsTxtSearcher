// 结果筛选器（票 #73 / 决策票 #68 §5）——六个维度的**纯客户端谓词**。
//
// 边界（GLOSSARY.md「查询条件 vs 结果筛选」）：这里的一切都不发 IPC、不改后端
// 语义、不影响 `total`，只作用于已经取回的全量结果集。同一维度绝不再走后端
// 查询条件——`SearchReq.filters` / `SearchOptions.{mtime,categories,dir}` 已随本票
// 退役，两套机制表达同一维度就是 bug。
//
// 「类别」用的是 `Hit.ext_group`（后端按 `rstxt_core::ext_group_for_path` 打的
// 扩展名分组），**不是**索引里的 `category` 字段：前者是筛选分组（文档/表格/
// 图片/其他），后者是抽取派发键（text/code/word/…）。两个词不得混用。
import type { Hit } from "./ipc";
import { t } from "./i18n.ts";

export type ExtGroupKey = "document" | "sheet" | "image" | "other";

export const EXT_GROUP_KEYS: ExtGroupKey[] = ["document", "sheet", "image", "other"];

export type TimePreset = "" | "today" | "yesterday" | "60d";
export type SizePreset = "" | "lt10k" | "lt100k" | "lt1m" | "lt10m" | "gt100m";

/** All six dimensions. Every field defaults to "no condition". */
export interface FilterState {
  /** 文件名：子串包含，或 glob（当 `nameGlob` 为真）。 */
  name: string;
  /** 「区分大小写」开关，只作用于文件名维度。 */
  nameCase: boolean;
  /** 「glob 模式」开关：`*` / `?` 通配，其余字符按字面量。 */
  nameGlob: boolean;
  /** 路径包含（始终忽略大小写的子串）。 */
  path: string;
  /** 类别分组，OR 关系；空 = 不限。 */
  groups: ExtGroupKey[];
  /** 扩展名多选（无点、小写），OR 关系；空 = 不限。 */
  exts: string[];
  timePreset: TimePreset;
  /** 自定义起止日期，`YYYY-MM-DD`；空 = 不限。闭区间。 */
  timeFrom: string;
  timeTo: string;
  sizePreset: SizePreset;
  /** 自定义大小区间，单位 KB，闭区间；空 = 不限。 */
  sizeMin: string;
  sizeMax: string;
  /** 排除极性（票 #76）：维度**生效**时把该维度谓词整体取反；维度无条件时此开关不参与。 */
  nameExclude: boolean;
  pathExclude: boolean;
  groupsExclude: boolean;
  extsExclude: boolean;
  timeExclude: boolean;
  sizeExclude: boolean;
}

export function emptyFilters(): FilterState {
  return {
    name: "",
    nameCase: false,
    nameGlob: false,
    path: "",
    groups: [],
    exts: [],
    timePreset: "",
    timeFrom: "",
    timeTo: "",
    sizePreset: "",
    sizeMin: "",
    sizeMax: "",
    nameExclude: false,
    pathExclude: false,
    groupsExclude: false,
    extsExclude: false,
    timeExclude: false,
    sizeExclude: false,
  };
}

export function filtersAreEmpty(f: FilterState): boolean {
  return countActive(f) === 0;
}

/** Effective condition count for the 「筛选」button badge. One per live dimension;
 *  the two filename switches only count when they change a match (i.e. when a
 *  filename pattern is actually set). */
export function countActive(f: FilterState): number {
  let n = 0;
  if (f.name.trim()) n++;
  if (f.path.trim()) n++;
  if (f.groups.length > 0) n++;
  if (f.exts.length > 0) n++;
  if (timeRangeOf(f) !== null) n++;
  if (sizeRangeOf(f) !== null) n++;
  return n;
}

// ---- 时间维度（沿用 #32 的本地时区口径，逻辑从旧 state.ts 迁来）----

/** 本地时区午夜（unix 秒）——今天/昨天都锚在本地 00:00，绝不是 UTC 午夜。 */
export function startOfLocalDay(d: Date): number {
  const midnight = new Date(d.getFullYear(), d.getMonth(), d.getDate());
  return Math.floor(midnight.getTime() / 1000);
}

const DAY = 86400;
/** 无上界：未来时间的文件仍应命中「今天」（与旧后端 `i64::MAX` 同口径）。 */
const OPEN_END = Number.MAX_SAFE_INTEGER;

/** 档位 → 闭区间。日历档（今天/昨天）按本地时区切日，滚动档（近60天）与时区无关。 */
function presetTimeRange(preset: TimePreset, now: Date): [number, number] | null {
  const nowSec = Math.floor(now.getTime() / 1000);
  switch (preset) {
    case "today":
      return [startOfLocalDay(now), OPEN_END];
    case "yesterday":
      return [
        startOfLocalDay(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1)),
        startOfLocalDay(now) - 1,
      ];
    case "60d":
      return [nowSec - 60 * DAY, OPEN_END];
    default:
      return null;
  }
}

/** `YYYY-MM-DD` → 该日本地午夜的 unix 秒；解析不了返回 null。 */
function dayStart(iso: string): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso.trim());
  if (!m) return null;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  if (Number.isNaN(d.getTime())) return null;
  if (d.getMonth() !== Number(m[2]) - 1 || d.getDate() !== Number(m[3])) return null;
  return startOfLocalDay(d);
}

/**
 * 时间维度的生效区间。档位与自定义日期**同时生效、取交集**（各自的上界与下界
 * 合起来），不是二选一——两条路都开着时用户看到的就是两者共同允许的窗口。
 * 交集为空（自定义完全落在档位之外）返回 null，即该维度不参与过滤。
 */
export function timeRangeOf(f: FilterState, now: Date = new Date()): [number, number] | null {
  const preset = presetTimeRange(f.timePreset, now);
  const customFrom = dayStart(f.timeFrom);
  const customTo = dayStart(f.timeTo);
  if (customFrom === null && customTo === null) return preset;
  const from = Math.max(customFrom ?? -Infinity, preset ? preset[0] : -Infinity);
  const to = Math.min(customTo !== null ? customTo + DAY - 1 : Infinity, preset ? preset[1] : Infinity);
  if (from > to) return null;
  return [from, to];
}

// ---- 大小维度 ----

const KB = 1024;

export const SIZE_PRESET_BOUNDS: Record<Exclude<SizePreset, "">, [number, number]> = {
  lt10k: [0, 10 * KB - 1],
  lt100k: [0, 100 * KB - 1],
  lt1m: [0, 1024 * KB - 1],
  lt10m: [0, 10240 * KB - 1],
  gt100m: [100 * 1024 * KB, Infinity],
};

/** 自定义区间（KB → 字节），解析不了/缺一端就张开到 ±∞。 */
function customSizeRange(f: FilterState): [number, number] {
  const parse = (v: string): number | null => {
    const n = Number(v.trim());
    return v.trim() !== "" && Number.isFinite(n) && n >= 0 ? Math.floor(n * KB) : null;
  };
  const lo = parse(f.sizeMin);
  const hi = parse(f.sizeMax);
  return [lo ?? 0, hi ?? Infinity];
}

/** 档位与自定义区间同样取交集。 */
export function sizeRangeOf(f: FilterState): [number, number] | null {
  const preset = f.sizePreset ? SIZE_PRESET_BOUNDS[f.sizePreset] : null;
  const custom = f.sizeMin.trim() || f.sizeMax.trim() ? customSizeRange(f) : null;
  if (!preset && !custom) return null;
  const lo = Math.max(preset ? preset[0] : -Infinity, custom ? custom[0] : -Infinity);
  const hi = Math.min(preset ? preset[1] : Infinity, custom ? custom[1] : Infinity);
  if (lo > hi) return null;
  return [lo, hi];
}

// ---- 文件名：子串 / glob ----

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** glob → 正则源码：`*` = 任意长度、`?` = 单字符、其余按字面量。 */
function globToRegExpSource(glob: string): string {
  let out = "";
  for (const ch of glob) {
    if (ch === "*") out += ".*";
    else if (ch === "?") out += ".";
    else out += escapeRegExp(ch);
  }
  return out;
}

const regexCache = new Map<string, RegExp>();

/**
 * 编译后的文件名匹配器，带缓存。缓存键含大小写标志，所以两个开关的组合不会互相
 * 串味；结果集每次筛选都跑一遍全部命中，重复编译同一个 glob 是白烧 CPU。
 */
export function nameMatcher(f: FilterState): ((name: string) => boolean) | null {
  const raw = f.name.trim();
  if (raw === "") return null;
  const flags = f.nameCase ? "" : "i";
  const source = f.nameGlob ? `^${globToRegExpSource(raw)}$` : escapeRegExp(raw);
  const key = `${flags}|${source}`;
  let re = regexCache.get(key);
  if (!re) {
    try {
      re = new RegExp(source, flags);
    } catch {
      // 无效的 glob（理论上到不了）退化为字面量子串，绝不抛给 UI。
      re = new RegExp(escapeRegExp(raw), flags);
    }
    regexCache.set(key, re);
  }
  const test = re.test.bind(re);
  if (f.nameGlob) return (name: string) => test(name);
  // 子串语义：`re` 没有 `^`/`$` 锚点，test 即「包含」。
  return test;
}

// ---- 谓词组装 ----

export interface CompiledFilters {
  name: ((name: string) => boolean) | null;
  path: string; // 已 lower 的子串
  groups: Set<string>;
  exts: Set<string>;
  time: [number, number] | null;
  size: [number, number] | null;
  /** 排除极性，与 `FilterState` 同名字段同义（维度生效时谓词取反）。 */
  nameExclude: boolean;
  pathExclude: boolean;
  groupsExclude: boolean;
  extsExclude: boolean;
  timeExclude: boolean;
  sizeExclude: boolean;
}

/** 把筛选状态编译成一次遍历可复用的谓词组。`now` 可注入，便于边界手测复现。 */
export function compile(f: FilterState, now: Date = new Date()): CompiledFilters {
  return {
    name: nameMatcher(f),
    path: f.path.trim().toLowerCase(),
    groups: new Set(f.groups),
    exts: new Set(f.exts),
    time: timeRangeOf(f, now),
    size: sizeRangeOf(f),
    nameExclude: f.nameExclude,
    pathExclude: f.pathExclude,
    groupsExclude: f.groupsExclude,
    extsExclude: f.extsExclude,
    timeExclude: f.timeExclude,
    sizeExclude: f.sizeExclude,
  };
}

export function keep(h: Hit, c: CompiledFilters): boolean {
  // 每维一个极性（票 #76）：`match === exclude` 即谓词为假 → 淘汰（include 态淘汰
  // 未命中、exclude 态淘汰命中）。维度不生效时（name 为空 / path 为空 / 集合空 /
  // 区间为 null）极性不参与——排除开关挂在维度上，本身不构成「过滤掉一切」的条件。
  if (c.name !== null && c.name(h.name) === c.nameExclude) return false;
  if (c.path !== "" && h.path.toLowerCase().includes(c.path) === c.pathExclude) return false;
  if (c.groups.size > 0 && c.groups.has(h.ext_group) === c.groupsExclude) return false;
  if (c.exts.size > 0 && c.exts.has(h.ext.toLowerCase()) === c.extsExclude) return false;
  if (c.time !== null && (h.mtime >= c.time[0] && h.mtime <= c.time[1]) === c.timeExclude) return false;
  if (c.size !== null && (h.size >= c.size[0] && h.size <= c.size[1]) === c.sizeExclude) return false;
  return true;
}

/** 一次全量结果集 → 筛选后的视图数组。无条件时原样返回（零拷贝）。 */
export function applyFilters(hits: Hit[], f: FilterState, now: Date = new Date()): Hit[] {
  if (filtersAreEmpty(f)) return hits;
  const c = compile(f, now);
  return hits.filter((h) => keep(h, c));
}

/** 当前结果集里实际出现的扩展名 → 出现次数（扩展名多选的可选值来源）。 */
export function extCounts(hits: Hit[]): { ext: string; n: number }[] {
  const counts = new Map<string, number>();
  for (const h of hits) {
    const ext = h.ext.toLowerCase();
    if (ext === "") continue; // 无扩展名文件只走「其他」类别维度
    counts.set(ext, (counts.get(ext) ?? 0) + 1);
  }
  return [...counts.entries()]
    .map(([ext, n]) => ({ ext, n }))
    .sort((a, b) => b.n - a.n || a.ext.localeCompare(b.ext));
}

// ---- 生效条件 chips ----

export type ChipKey =
  | "name"
  | "path"
  | "groups"
  | "exts"
  | "timePreset"
  | "timeFrom"
  | "timeTo"
  | "sizePreset"
  | "sizeMin"
  | "sizeMax";

export interface Chip {
  key: ChipKey;
  label: string;
}

/** 每个可单独删除的条件一枚 chip。顺序 = 维度顺序，与面板分组一致；排除极性用 `≠ ` 前缀显示。 */
export function chipsOf(f: FilterState): Chip[] {
  const chips: Chip[] = [];
  // 排除极性用 `≠ ` 前缀标记（票 #76）：chip 仍是一枚「维度条件」，前缀只改极性
  // 展示；维度内多枚 chip（时间/大小）共用同一极性，故全部带同一前缀。
  const mark = (excl: boolean): string => (excl ? "≠ " : "");
  if (f.name.trim()) {
    chips.push({
      key: "name",
      label: `${mark(f.nameExclude)}${f.nameGlob ? "glob" : t("filterDimName")}: ${f.name}${
        f.nameCase ? " (Aa)" : ""
      }`,
    });
  }
  if (f.path.trim()) chips.push({ key: "path", label: `${mark(f.pathExclude)}${t("filterDimPath")}: ${f.path}` });
  if (f.groups.length > 0) {
    chips.push({
      key: "groups",
      label: `${mark(f.groupsExclude)}${t("filterDimGroup")}: ${f.groups.map(groupLabel).join(", ")}`,
    });
  }
  if (f.exts.length > 0) {
    chips.push({
      key: "exts",
      label: `${mark(f.extsExclude)}${t("filterDimExt")}: ${f.exts.map((e) => `.${e}`).join(" ")}`,
    });
  }
  if (f.timePreset) chips.push({ key: "timePreset", label: `${mark(f.timeExclude)}${t("filterDimTime")}: ${timeLabel(f.timePreset)}` });
  if (f.timeFrom.trim()) chips.push({ key: "timeFrom", label: `${mark(f.timeExclude)}${t("timeFrom")}: ${f.timeFrom}` });
  if (f.timeTo.trim()) chips.push({ key: "timeTo", label: `${mark(f.timeExclude)}${t("timeTo")}: ${f.timeTo}` });
  if (f.sizePreset) chips.push({ key: "sizePreset", label: `${mark(f.sizeExclude)}${t("filterDimSize")}: ${sizeLabel(f.sizePreset)}` });
  if (f.sizeMin.trim()) chips.push({ key: "sizeMin", label: `${mark(f.sizeExclude)}${t("sizeMin")}: ${f.sizeMin} KB` });
  if (f.sizeMax.trim()) chips.push({ key: "sizeMax", label: `${mark(f.sizeExclude)}${t("sizeMax")}: ${f.sizeMax} KB` });
  return chips;
}

/** 删除一枚 chip 对应的条件。开关类字段（nameCase/nameGlob）随 name 一起清掉。 */
export function clearChip(f: FilterState, key: ChipKey): FilterState {
  const next = { ...f };
  switch (key) {
    case "name":
      next.name = "";
      next.nameCase = false;
      next.nameGlob = false;
      break;
    case "path":
      next.path = "";
      break;
    case "groups":
      next.groups = [];
      break;
    case "exts":
      next.exts = [];
      break;
    case "timePreset":
      next.timePreset = "";
      break;
    case "timeFrom":
      next.timeFrom = "";
      break;
    case "timeTo":
      next.timeTo = "";
      break;
    case "sizePreset":
      next.sizePreset = "";
      break;
    case "sizeMin":
      next.sizeMin = "";
      break;
    case "sizeMax":
      next.sizeMax = "";
      break;
  }
  // 排除极性随维度走（票 #76）：维度的最后一枚 chip 被删（条件清空）时，该维的
  // 排除开关一并复位——否则下次重新输入条件会静默继承旧极性。维度还有条件时极性
  // 保留（如删掉自定义起止日期，档位 + 排除的意图不丢）。
  if (!next.name.trim()) {
    next.nameExclude = false;
    next.nameCase = false;
    next.nameGlob = false;
  }
  if (!next.path.trim()) next.pathExclude = false;
  if (next.groups.length === 0) next.groupsExclude = false;
  if (next.exts.length === 0) next.extsExclude = false;
  if (!next.timePreset && !next.timeFrom.trim() && !next.timeTo.trim()) next.timeExclude = false;
  if (!next.sizePreset && !next.sizeMin.trim() && !next.sizeMax.trim()) next.sizeExclude = false;
  return next;
}

export function groupLabel(g: ExtGroupKey): string {
  return t(
    g === "document"
      ? "filterGroupDocument"
      : g === "sheet"
        ? "filterGroupSheet"
        : g === "image"
          ? "filterGroupImage"
          : "filterGroupOther",
  );
}

export function timeLabel(p: TimePreset): string {
  return t(
    p === "today"
      ? "timeToday"
      : p === "yesterday"
        ? "timeYesterday"
        : p === "60d"
          ? "time60d"
          : "timeAll",
  );
}

export function sizeLabel(p: SizePreset): string {
  return t(
    p === "lt10k"
      ? "sizeLt10k"
      : p === "lt100k"
        ? "sizeLt100k"
        : p === "lt1m"
          ? "sizeLt1m"
          : p === "lt10m"
            ? "sizeLt10m"
            : p === "gt100m"
              ? "sizeGt100m"
              : "sizeAny",
  );
}