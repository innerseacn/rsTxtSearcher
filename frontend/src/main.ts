import { invoke } from "@tauri-apps/api/core";
import {
  configGet,
  configSet,
  onLaunchRequest,
  onProgress,
  openFile,
  pendingLaunch,
  preview,
  previewTable,
  revealDir,
  serviceStatus,
  type Config,
  type LaunchMessage,
} from "./ipc";
import {
  applyChunk,
  applyTableWindow,
  beginLoad,
  canLoad,
  endLoad,
  fail,
  headerRowOf,
  nextMatchTarget,
  openPreview,
  planLoad,
  prevMatchTarget,
  previewLines,
  setHeaderRow,
  supersede,
  wrapMatch,
  type PreviewRender,
  type PreviewSession,
} from "./preview-session";
import { renderFailures, resetFailureNotices } from "./failures";
import { profileLog, profileStart } from "./search-profile";
import { applyStaticText, feedbackText, getLang, setLang, t, type TKey } from "./i18n";
import { openSettings, refreshSettingsStatus } from "./settings";
import {
  clearAllFilters,
  cycleSort,
  emptyMessage,
  patch,
  runSearch,
  setFilters,
  state,
  subscribe,
  type Mode,
  type SortKey,
  type StateChange,
} from "./state";
import { formatMeta } from "./result-view";
import {
  EXT_GROUP_KEYS,
  chipsOf,
  clearChip,
  countActive,
  extCounts,
  groupLabel,
  timeLabel,
  type ChipKey,
  type FilterState,
  type TimePreset,
} from "./filters";
import { VirtualTable } from "./table";
import { renderInline, renderLines, type Clause } from "./explain";
import {
  DIST_BUCKETS,
  bucketCounts,
  bucketOf,
  highlightHtml,
  previewHits,
  previewUnitLines,
  previewUnits,
  phraseLines,
  phrasePairs,
  type PreviewHit,
} from "./preview-tools";

let table: VirtualTable | null = null;

function el<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error(`missing #${id}`);
  return node as T;
}


function showTableEmpty(msg: string): void {
  const empty = document.getElementById("table-empty");
  if (!empty) return;
  empty.hidden = !msg;
  empty.textContent = msg;
}

function renderMeta(): void {
  const meta = el("result-meta");
  if (state.total === 0) {
    meta.textContent = "";
    if (!state.loading) showTableEmpty(emptyMessage());
    return;
  }
  // 命中非零但筛选后归零：结果行空、计数行说清是筛选干的。
  if (state.rows.length === 0 && !state.loading) showTableEmpty(emptyMessage());
  if (!state.meta) {
    meta.textContent = "";
    return;
  }
  // 计数口径由投影（result-view.ts）统一算好，这里只映射文案 + UI 后缀。
  let s = formatMeta(state.meta);
  if (!state.sort) {
    s += ` · ${t("relevanceNote")}`;
  }
  if (state.loading) s += ` · ${t("loading")}`;
  meta.textContent = s;
}

function renderModeButtons(): void {
  document.querySelectorAll<HTMLButtonElement>("#mode-switch button").forEach((b) => {
    b.classList.toggle("active", b.dataset.mode === state.mode);
  });
}

function renderSortHeads(): void {
  const sort = state.sort;
  document.querySelectorAll<HTMLElement>("#table-head [data-sort]").forEach((head) => {
    const key = head.dataset.sort;
    const active = Boolean(key && sort && sort.key === key);
    head.classList.toggle("sorted", active);
    head.classList.toggle("asc", active && sort !== null && sort.asc);
  });
}

// ---- 人话解释（票 #75 / #146 分支 A）----
//
// 查询串只在后端解析一次（rstxt_core::query::explain）：IPC 交回的是一份先序
// clause 列表，前端只负责渲染（explain.ts 的两个纯函数）。解析失败时搜索本身
// 就会报错，#30 的 5 个 parse:* 机器码继续走 feedbackText 既有分支，一个不碰。

/** 展开态是局部 UI 状态：整树重渲染要保住，换查询时复位。 */
let explainExpanded = false;
let explainForQuery: string | null = null;
/** 当前查询的解释行；null = 还没回来 / 后端不解释（空查询）。 */
let explainClauses: Clause[] | null = null;
/** 只让最新一次请求落地：连着改查询时旧响应不得盖掉新解释。 */
let explainSeq = 0;

function refreshExplain(): void {
  if (explainForQuery === state.query) return;
  explainForQuery = state.query;
  explainExpanded = false;
  explainClauses = null;
  const q = state.query;
  if (!q.trim()) return; // 空查询不发 IPC（后端也只会回 parse:empty）
  const my = ++explainSeq;
  void invoke<Clause[]>("explain", { query: q })
    .then((clauses) => {
      if (my !== explainSeq) return;
      explainClauses = clauses;
      renderFeedback();
    })
    .catch(() => {
      // 理论到不了这里（搜索已经解析成功）；真到了就不解释，parse:* 错误行
      // 仍由搜索侧照常承担。
      if (my === explainSeq) explainClauses = null;
    });
}

function renderFeedback(): void {
  const fb = el("query-feedback");
  const f = state.feedback;
  // 解析错误照旧走 #30 的机器码 i18n；只有成功的查询才做人话解释（#75）。
  const isError = f !== null && f.kind === "error";
  fb.classList.toggle("error", isError);
  fb.textContent = "";
  if (isError) {
    fb.hidden = false;
    fb.textContent = feedbackText(f);
    return;
  }
  refreshExplain();
  const clauses = explainClauses;
  if (clauses === null || clauses.length === 0) {
    // 解释还没回来 / 空查询 / 后端不解释：退回旧的「只显示 hint」行为。
    fb.hidden = f === null;
    if (f !== null) fb.textContent = feedbackText(f);
    return;
  }
  fb.hidden = false;

  const summary = document.createElement("span");
  summary.className = "fb-summary";
  summary.textContent = t("explainSummary") + renderInline(clauses, t);
  fb.appendChild(summary);

  if (f !== null) {
    // 模糊态短语轻提醒（phraseFuzzyNote）跟解释并排显示，不互相顶掉。
    const hint = document.createElement("span");
    hint.className = "fb-hint";
    hint.textContent = feedbackText(f);
    fb.appendChild(hint);
  }

  const lines = renderLines(clauses, t);
  if (lines.length <= 1) return; // 单原子没什么可展开的
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "fb-toggle";
  btn.textContent = explainExpanded ? t("explainCollapse") : t("explainExpand");
  btn.addEventListener("click", () => {
    explainExpanded = !explainExpanded;
    renderFeedback();
  });
  fb.appendChild(btn);

  const detail = document.createElement("div");
  detail.className = "fb-detail";
  detail.hidden = !explainExpanded;
  for (const line of lines) {
    const row = document.createElement("div");
    row.className = "fb-line";
    row.style.paddingLeft = `${line.depth * 14}px`;
    row.textContent = line.text;
    detail.appendChild(row);
  }
  fb.appendChild(detail);
}


// ---- 查询中遮罩（票 #94）----
//
// 提交搜索后等待期间：延迟 250ms 才显示半透明遮罩 + 居中 spinner（快查询全程
// 无感、不闪烁），响应落地（loading 转 false）立即消失。旧结果不清空，置灰保
// 留在遮罩下。遮罩只盖结果表区，查询反馈行（#30/#48 契约：只载解析错误与提示）
// 一个字不碰。
let searchOverlayTimer: number | undefined;
let searchOverlayShown = false;

function renderSearchOverlay(): void {
  const overlay = el2("search-overlay");
  const label = el2("search-overlay-text");
  if (!overlay || !label) return;
  if (state.loading) {
    label.textContent = t("searching"); // 每次渲染刷新：语言切换即时生效
    if (!searchOverlayShown && searchOverlayTimer === undefined) {
      searchOverlayTimer = window.setTimeout(() => {
        searchOverlayTimer = undefined;
        if (!state.loading) return; // 250ms 内已落地：遮罩从未出现
        searchOverlayShown = true;
        overlay.hidden = false;
      }, 250);
    }
    return;
  }
  // 响应落地：清掉未到期的定时器并立即收起（零延迟）。
  window.clearTimeout(searchOverlayTimer);
  searchOverlayTimer = undefined;
  if (searchOverlayShown) {
    searchOverlayShown = false;
    overlay.hidden = true;
  }
}

function renderAll(): void {
  const t = profileStart();
  table?.render();
  renderMeta();
  renderModeButtons();
  renderSortHeads();
  // keep the preview highlight in sync with the semantic terms of new results
  refreshPreviewHighlight();
  applyPreviewI18n();
  renderFeedback();
  renderSearchOverlay();
  renderFilterBar();
  renderFilterChips();
  if (filterOpen) renderFilterPanel();
  profileLog("render_all", t);
}

/** #293 follow-up: coalesce preview re-highlights and run them after the
 *  result list has painted. A newer search replaces the pending one; the
 *  deferred pass reads the latest `state.terms`. */
let previewRefreshTimer: number | undefined;
let previewIdleHandle: number | undefined;
function schedulePreviewRefresh(): void {
  const w = window as unknown as {
    requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
    cancelIdleCallback?: (h: number) => void;
  };
  if (previewIdleHandle !== undefined) {
    w.cancelIdleCallback?.(previewIdleHandle);
    previewIdleHandle = undefined;
  }
  window.clearTimeout(previewRefreshTimer);
  const run = (): void => {
    previewRefreshTimer = undefined;
    previewIdleHandle = undefined;
    const t = profileStart();
    refreshPreviewHighlight();
    applyPreviewI18n();
    profileLog("preview_deferred", t);
  };
  if (typeof w.requestIdleCallback === "function") {
    previewIdleHandle = w.requestIdleCallback(run, { timeout: 200 });
  } else {
    previewRefreshTimer = window.setTimeout(run, 0);
  }
}

/** #293 B: render only the groups whose inputs changed, instead of the full
 *  `renderAll` on every `patch`. `changed` comes from `state.patch`. */
function renderChanged(c: StateChange): void {
  const t = profileStart();
  const tableDataTouched =
    c.rows || c.hits || c.selectedIndex || c.meta || c.sort ||
    c.total || c.totalIsLowerBound || c.truncated || c.elapsedMs;
  if (tableDataTouched) {
    const tt = profileStart();
    table?.render();
    renderSortHeads();
    profileLog("render_table", tt);
  }
  // Loading only flips the meta suffix + overlay; the table keeps its rows.
  if (tableDataTouched || c.loading) renderMeta();
  if (c.terms || c.hits) {
    // Result list first: preview highlight is deferred off the critical path.
    schedulePreviewRefresh();
  }
  if (c.mode) renderModeButtons();
  if (c.feedback) renderFeedback();
  if (c.loading) renderSearchOverlay();
  if (c.filters) {
    renderFilterBar();
    renderFilterChips();
    if (filterOpen) renderFilterPanel();
  } else if (c.hits && filterOpen) {
    // The ext list/counts are derived from the result set, so a new search
    // must refresh the open panel even when the filter state did not change.
    renderFilterPanel();
  }
  profileLog("render_changed", t);
}

function wireSearchBar(): void {
  const q = el<HTMLInputElement>("q");
  // 查询是「提交制」：敲字只改输入框草稿，回车或点「搜索」按钮才把草稿
  // 提交为 state.query 并发一次搜索——不再每个字触发一次去抖查询。
  const commit = (): void => {
    state.query = q.value;
    void runSearch();
  };
  // 唯一的 input 分支：把草稿清空 = 立即清结果（runSearch 的空查询分支纯本地、
  // 不发 IPC），保住「清空即回到空态」的老行为；敲其他字一律不触发查询。
  q.addEventListener("input", () => {
    if (!q.value.trim() && state.query !== "") {
      state.query = "";
      void runSearch();
    }
  });
  q.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      commit();
    }
  });
  el<HTMLButtonElement>("q-go").addEventListener("click", commit);
  document.querySelectorAll<HTMLButtonElement>("#mode-switch button").forEach((btn) => {
    btn.addEventListener("click", () => {
      patch({ mode: btn.dataset.mode as Mode });
      commit(); // 换档也算一次显式查询：按输入框当前草稿重新提交
    });
  });
}

// ---- 语法速查面板（票 #75）----
//
// `?` 按钮 → 固定定位弹层：定位与 #40 片段弹层同构——下方放不下先翻上方，
// 再夹回视口内（pad 8 / gap 6）。内容在打开时按当前语言现搭，关开即切语言。

let helpOpen = false;

function buildHelpPanel(): void {
  const pop = el("syntax-help");
  pop.textContent = "";

  const title = document.createElement("div");
  title.className = "sh-title";
  title.textContent = t("helpTitle");
  pop.appendChild(title);

  const opSec = document.createElement("div");
  opSec.className = "sh-sec";
  opSec.textContent = t("helpOpSec");
  pop.appendChild(opSec);
  const ops: [string, string][] = [
    ["& ＆", t("helpAnd")],
    ["| ｜", t("helpOr")],
    ["! ！", t("helpNot")],
    ["( ) （）", t("helpParen")],
    ["“…” \"\"", t("helpPhrase")],
  ];
  const ul = document.createElement("ul");
  ul.className = "sh-ops";
  for (const [sym, desc] of ops) {
    const li = document.createElement("li");
    const s = document.createElement("span");
    s.className = "sh-op";
    s.textContent = sym;
    const d = document.createElement("span");
    d.textContent = desc;
    li.append(s, d);
    ul.appendChild(li);
  }
  pop.appendChild(ul);

  for (const key of ["helpPriority", "helpFullwidth", "helpSpace", "helpMatchScope"] as const) {
    const note = document.createElement("div");
    note.className = "sh-note";
    note.textContent = t(key);
    pop.appendChild(note);
  }

  const exSec = document.createElement("div");
  exSec.className = "sh-sec";
  exSec.textContent = t("helpExamples");
  pop.appendChild(exSec);
  const exBox = document.createElement("div");
  exBox.className = "sh-ex";
  const examples: [TKey, TKey][] = [
    ["exAndQ", "exAndD"],
    ["exOrQ", "exOrD"],
    ["exGroupQ", "exGroupD"],
  ];
  for (const [qKey, dKey] of examples) {
    const btn = document.createElement("button");
    btn.type = "button";
    const q = document.createElement("span");
    q.className = "q";
    q.textContent = t(qKey);
    const d = document.createElement("span");
    d.className = "d";
    d.textContent = t(dKey);
    btn.append(q, d);
    btn.addEventListener("click", () => insertHelpExample(t(qKey)));
    exBox.appendChild(btn);
  }
  pop.appendChild(exBox);

  // #68 §4：ext: 已移除 + 指路结果筛选器（面板不写字段条件，只指路）。
  for (const key of ["helpExtNote", "helpFilterHint"] as const) {
    const note = document.createElement("div");
    note.className = "sh-note";
    note.textContent = t(key);
    pop.appendChild(note);
  }
}

/** 与 #40 片段弹层同一套 viewport-clamp：下方放不下翻上方，再夹回视口内。 */
function positionHelp(): void {
  const pop = el<HTMLElement>("syntax-help");
  const btn = el<HTMLElement>("q-help");
  pop.hidden = false; // 必须先显示再量尺寸（hidden 时 offsetWidth/Height 为 0）
  const r = btn.getBoundingClientRect();
  const pad = 8;
  const gap = 6;
  const pw = pop.offsetWidth;
  const ph = pop.offsetHeight;
  const maxY = Math.max(pad, window.innerHeight - ph - pad);
  const maxX = Math.max(pad, window.innerWidth - pw - pad);
  let y = r.bottom + gap;
  if (y + ph + pad > window.innerHeight) y = r.top - ph - gap; // 翻上方
  y = Math.min(Math.max(pad, y), maxY);
  const x = Math.min(Math.max(pad, r.left), maxX);
  pop.style.left = `${x}px`;
  pop.style.top = `${y}px`;
}

function setHelpOpen(open: boolean): void {
  const pop = el<HTMLElement>("syntax-help");
  const btn = el<HTMLButtonElement>("q-help");
  helpOpen = open;
  btn.setAttribute("aria-expanded", String(open));
  if (open) {
    buildHelpPanel();
    positionHelp();
  } else {
    pop.hidden = true;
  }
}

/** 示例点击 = 插入查询串 + 立即提交（与回车/「搜索」同一条提交制路径）。 */
function insertHelpExample(q: string): void {
  const input = el<HTMLInputElement>("q");
  input.value = q;
  state.query = q;
  setHelpOpen(false);
  void runSearch();
}

function wireHelp(): void {
  const btn = el<HTMLButtonElement>("q-help");
  btn.addEventListener("click", (e) => {
    e.stopPropagation(); // 挡住 document 的外点关闭，否则开完立刻被自己关掉
    setHelpOpen(!helpOpen);
  });
  document.addEventListener("click", (e) => {
    if (!helpOpen) return;
    const target = e.target as Node | null;
    if (target && (el("syntax-help").contains(target) || btn.contains(target))) return;
    setHelpOpen(false);
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && helpOpen) setHelpOpen(false);
  });
}

// ---- 结果筛选器（票 #73）----
//
// 工具栏两个输入即时生效（去抖）；面板里的开关即时生效。**没有任何一条路径发 IPC**
// ——筛选只作用在已经取回的全量结果集上（#68 §5）。

let extSearchTerm = "";
// ---- 单一筛选入口开合（票 #137 → #199/#208 定案 A）----
// 名称/类型/时间三套入口收敛为唯一「筛选」按钮 + 唯一 .fp-pop：桌面弹浮层、
// ≤768px 同一容器切成底部抽屉（断点与 styles.css 媒体查询一字不差）。面板内三个
// 标签移入即切（focus/click 为键盘与触屏 fallback），只切 pane 可见性不重建控件；
// hover/pin/6px 桥接/移出宽限全挂到唯一入口；相邻胶囊即时切换分支已删除。
// 手感参数集中在此，不散落魔数。
const HOVER_INTENT_MS = 120;   // hover-intent 移入延迟：掠过不弹
const CLOSE_GRACE_MS = 200;    // 移出宽限：兜底桥接之外的斜向移动
const BRIDGE_PX = 6;           // 按钮与浮层间的几何缝隙，驱动 CSS 变量 --bridge-px
const BREAKPOINT_PX = 768;     // 桌面/窄屏断点，与 styles.css @media 一字不差
const EXIT_MS = 180;           // 退场动画兜底时长，与 fp-sheet-down 的 0.16s 对齐
type FilterTab = "name" | "kind" | "time";
const TABS: readonly FilterTab[] = ["name", "kind", "time"];
const TAB_PANE: Record<FilterTab, string> = {
  name: "f-pane-name",
  kind: "f-pane-kind",
  time: "f-pane-time",
};
/** 唯一开合状态：false = 全关。 */
let filterOpen = false;
/** 当前显示的标签分区（会话内状态，不写 config）。 */
let activeTab: FilterTab = "name";
const drawerMq = window.matchMedia(`(max-width: ${BREAKPOINT_PX}px)`);
const hoverMq = window.matchMedia("(hover: hover) and (pointer: fine)");
/** 仅桌面（>768px）且指针设备支持 hover 时启用 hover 打开；
 *  窄屏 / 触屏 / 键盘一律回退点击开抽屉与 toggle 路径。 */
function hoverMode(): boolean {
  return hoverMq.matches && !drawerMq.matches;
}
// 所有关闭路径都经 setFilterOpen(false) 统一清零这些状态，避免异步回弹。
let hoverIntentTimer: number | undefined;
let closeGraceTimer: number | undefined;
let pinned = false;   // 点击锁定：移出不关，须点外部 / Esc 才关
let closeSeq = 0;     // 退场动画代次：重开时作废旧回调，避免把刚打开的面板又藏掉
// #218: 设置 / 失败抽屉各自的退场代次（与 closeSeq 同构，但彼此独立——共用一个
// 会让一个抽屉的关闭作废另一个抽屉的收尾回调，留下半开卡住的抽屉）。
let settingsCloseSeq = 0;
let failuresCloseSeq = 0;
let nameTimer: number | undefined;
let pathTimer: number | undefined;

function el2<T extends HTMLElement>(id: string): T | null {
  return document.getElementById(id) as T | null;
}

/** 单一入口摘要 + 聚合徽章：口径 = countActive（数据面唯一事实源，六维生效条件数），
 *  与 #filter-chips 明细行一一对应；不再做三路分区小计。无筛选显示「全部」，
 *  有筛选显示「N 项」+ 数字徽章；清空全部条件的显隐仍随 #filter-chips。 */
function renderFilterBar(): void {
  const n = countActive(state.filters);
  const sum = el2("f-toggle-sum");
  if (sum) sum.textContent = n > 0 ? t("fcapN", { n }) : t("fcapAll");
  const badge = el2("f-badge");
  if (badge) {
    badge.hidden = n === 0;
    badge.textContent = String(n);
  }
  el2("f-toggle")?.classList.toggle("on", n > 0);
}

/** 生效条件 chips：每枚可单独删除，行尾一个「清空全部条件」。 */
function renderFilterChips(): void {
  const chips = chipsOf(state.filters);
  const row = el2("filter-chips");
  const list = el2("filter-chips-list");
  if (!row || !list) return;
  row.hidden = chips.length === 0;
  list.textContent = "";
  for (const chip of chips) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "fchip";
    btn.title = t("filterChipRemove");
    btn.textContent = `${chip.label} ✕`;
    btn.addEventListener("click", () => {
      const key = chip.key as ChipKey;
      setFilters(clearChip(state.filters, key));
    });
    list.appendChild(btn);
  }
}

/** 4 个类别 checkbox —— 「类别」是筛选分组名，不是索引里的 category 字段。 */
function renderGroupChecks(): void {
  const box = el2("f-groups");
  if (!box) return;
  box.textContent = "";
  for (const g of EXT_GROUP_KEYS) {
    const label = document.createElement("label");
    label.className = "fcheck";
    const input = document.createElement("input");
    input.type = "checkbox";
    input.checked = state.filters.groups.includes(g);
    input.addEventListener("change", () => {
      const cur = state.filters.groups;
      const next = input.checked ? [...cur, g] : cur.filter((x) => x !== g);
      setFilters({ ...state.filters, groups: next });
    });
    const span = document.createElement("span");
    span.textContent = groupLabel(g);
    label.append(input, span);
    box.appendChild(label);
  }
}

/** 扩展名多选：取值 = 当前结果集实际出现的 ext 去重 + 计数，带搜索框与全选/清空。 */
function renderExtList(): void {
  const list = el2("f-ext-list");
  if (!list) return;
  const term = extSearchTerm.trim().toLowerCase();
  const all = extCounts(state.hits);
  const shown = term === "" ? all : all.filter((e) => e.ext.includes(term));
  list.textContent = "";
  if (all.length === 0) {
    const empty = document.createElement("span");
    empty.className = "fext-empty";
    empty.textContent = t("filterExtNoneInResults");
    list.appendChild(empty);
    return;
  }
  for (const { ext, n } of shown) {
    const label = document.createElement("label");
    label.className = "fcheck";
    const input = document.createElement("input");
    input.type = "checkbox";
    input.checked = state.filters.exts.includes(ext);
    input.addEventListener("change", () => {
      const cur = state.filters.exts;
      const next = input.checked ? [...cur, ext] : cur.filter((x) => x !== ext);
      setFilters({ ...state.filters, exts: next });
    });
    const span = document.createElement("span");
    span.textContent = `.${ext}`;
    const count = document.createElement("span");
    count.className = "fext-n";
    count.textContent = t("filterExtCount", { n });
    label.append(input, span, count);
    list.appendChild(label);
  }
}

/** 档位下拉的选项随语言重建（i18n 表在 setLang 后才可信）。 */
function fillSelect(id: string, values: string[], label: (v: string) => string, current: string): void {
  const sel = el2<HTMLSelectElement>(id);
  if (!sel) return;
  const previous = current;
  sel.textContent = "";
  for (const v of values) sel.appendChild(new Option(label(v), v));
  sel.value = previous;
}

function renderFilterPanel(): void {
  const f = state.filters;
  renderGroupChecks();
  // 排除开关（票 #76）状态 → 控件镜像：chips 删除复位极性后，开着的面板不残留勾选。
  const syncChecked = (id: string, on: boolean): void => {
    const box = el2<HTMLInputElement>(id);
    if (box) box.checked = on;
  };
  syncChecked("f-name-exclude", f.nameExclude);
  syncChecked("f-path-exclude", f.pathExclude);
  syncChecked("f-groups-exclude", f.groupsExclude);
  syncChecked("f-exts-exclude", f.extsExclude);
  syncChecked("f-time-exclude", f.timeExclude);
  renderExtList();
  fillSelect("f-time", ["", "today", "yesterday", "60d"], (v) => timeLabel(v as TimePreset), f.timePreset);
}

/** 锁定态视觉（软环）跟随 pinned / filterOpen；与浮层内容刷新解耦。 */
function renderPin(): void {
  el2("f-toggle")?.classList.toggle("pinned", pinned && filterOpen);
}

/** 统一关闭助手（对称退场）：给浮层加 .closing，动画结束后才真正置 hidden。
 *  沿用「各抽屉收起无退场动画」票(#194)的统一助手契约——本票(#218)已把设置抽屉与失败抽屉
 *  收口到这个助手，连同窄屏筛选抽屉(#208)在内，三类抽屉共用同一套退场关闭逻辑。
 *  animate=false（桌面浮层本就无入场动画）时同步收起，不引入无谓延迟。 */
function closeWithExit(pop: HTMLElement | null, animate: boolean, done: () => void): void {
  if (!pop || !animate) {
    done();
    return;
  }
  pop.classList.add("closing");
  let finished = false;
  const finish = (e?: AnimationEvent): void => {
    if (finished || (e && e.target !== pop)) return;
    finished = true;
    pop.removeEventListener("animationend", finish);
    window.clearTimeout(timer);
    done();
  };
  pop.addEventListener("animationend", finish);
  const timer = window.setTimeout(finish, EXIT_MS);
}

/** 唯一开合状态：aria-expanded 跟随「筛选」按钮；窄屏给遮罩置位；关闭时清掉 hover
 *  待办与锁定态，并走 closeWithExit 做对称退场。打开时重放当前标签，保证 pane 可见性
 *  与 activeTab 一致（只切 hidden/类，不重建控件）。 */
function setFilterOpen(open: boolean): void {
  const pop = el2<HTMLElement>("filter-panel");
  if (open) {
    closeSeq++;                       // 作废未完成的退场回调
    filterOpen = true;
    if (pop) {
      pop.classList.remove("closing");
      pop.hidden = false;
    }
    el2("f-toggle")?.setAttribute("aria-expanded", "true");
    const mask = el2("fp-mask");
    if (mask) mask.hidden = !drawerMq.matches;
    renderFilterPanel();
    switchFilterTab(activeTab);
    renderPin();
    return;
  }
  if (!filterOpen && (!pop || pop.hidden)) return;
  filterOpen = false;
  el2("f-toggle")?.setAttribute("aria-expanded", "false");
  const mask = el2("fp-mask");
  if (mask) mask.hidden = true;
  cancelHoverIntent();
  cancelCloseGrace();
  pinned = false;
  renderPin();
  const seq = ++closeSeq;
  closeWithExit(pop, drawerMq.matches, () => {
    if (seq === closeSeq && !filterOpen) {
      if (pop) pop.hidden = true;
      pop?.classList.remove("closing");
    }
  });
}

/** 桌面浮层右缘出视口时左移夹回；窄屏抽屉整宽，不需要。 */
function clampFilterPopover(): void {
  if (drawerMq.matches) return;
  const pop = el2<HTMLElement>("filter-panel");
  if (!pop) return;
  pop.style.left = "0px";
  const overflow = pop.getBoundingClientRect().right - window.innerWidth + 8;
  if (overflow > 0) pop.style.left = `${-overflow}px`;
}

/** 标签切换只切 pane 的 hidden 与 active/aria-selected，不重建任何控件——避免
 *  「重渲染早于 change」导致勾选不粘。mouseenter（移入即切）/ focus（键盘 Tab 到达
 *  即切）/ click（触屏与窄屏抽屉 fallback）三种入口都走这里。 */
function switchFilterTab(tab: FilterTab): void {
  activeTab = tab;
  for (const t of TABS) {
    const btn = el2(`f-tab-${t}`);
    btn?.classList.toggle("active", t === tab);
    btn?.setAttribute("aria-selected", String(t === tab));
    const pane = el2(TAB_PANE[t]);
    if (pane) pane.hidden = t !== tab;
  }
}

// ---- hover 调度（判定域挂在唯一 .fcap-wrap：静态、不被 renderAll 重建）----
function cancelHoverIntent(): void {
  if (hoverIntentTimer !== undefined) window.clearTimeout(hoverIntentTimer);
  hoverIntentTimer = undefined;
}
function cancelCloseGrace(): void {
  if (closeGraceTimer !== undefined) window.clearTimeout(closeGraceTimer);
  closeGraceTimer = undefined;
}
/** 未锁定态打开唯一面板。没有「相邻入口」可切——单一入口下只存在开 / 关两种状态。 */
function openFilterHover(): void {
  pinned = false;
  setFilterOpen(true);
  clampFilterPopover();
}
function onFilterWrapEnter(): void {
  cancelCloseGrace();                            // 指针回到入口 / 浮层：撤销待关闭
  if (!hoverMode() || filterOpen) return;        // 门槛外 / 已开（含锁定）保持
  cancelHoverIntent();
  hoverIntentTimer = window.setTimeout(() => {
    hoverIntentTimer = undefined;
    if (!filterOpen && hoverMode()) openFilterHover();
  }, HOVER_INTENT_MS);
}
function onFilterWrapLeave(): void {
  cancelHoverIntent();                           // intent 期间离开 → 不打开
  if (!hoverMode() || !filterOpen || pinned || drawerMq.matches) return;  // 锁定态 / 抽屉移出不关
  cancelCloseGrace();
  closeGraceTimer = window.setTimeout(() => {
    closeGraceTimer = undefined;
    if (filterOpen && !pinned) setFilterOpen(false);
  }, CLOSE_GRACE_MS);
}

/** 唯一筛选入口的开合与标签事件。桌面 hover：hover 打开 + 点击锁定(pin)；点外部 /
 *  Esc / 遮罩 / 跨断点收起（锁定态同样收起）。窄屏 / 触屏 / 键盘（click 的
 *  detail===0）回退点击开抽屉与 toggle。勾选走 setFilters → renderChanged，不开合——
 *  「勾选立即生效且浮层不关」。外部点击用 composedPath（#174/#175：浮层内自摘节点
 *  重建 DOM 时不误关）。相邻胶囊即时切换分支已随三入口一并删除。 */
function wireFilterPanel(): void {
  // 具名常量 BRIDGE_PX 是唯一事实源：TS 侧经 CSS 变量驱动桥接高度与浮层缝隙。
  document.documentElement.style.setProperty("--bridge-px", `${BRIDGE_PX}px`);
  const wrap = el2("filter-anchor") ?? el2("f-toggle")?.closest(".fcap-wrap") ?? null;
  const btn = el2<HTMLButtonElement>("f-toggle");

  wrap?.addEventListener("mouseenter", onFilterWrapEnter);
  wrap?.addEventListener("mouseleave", onFilterWrapLeave);

  btn?.addEventListener("click", (e) => {
    const keyboard = e.detail === 0;   // 键盘 Enter / Space 触发的 click
    cancelHoverIntent();
    cancelCloseGrace();
    if (!hoverMode() || keyboard) {
      // 回退路径：点击 toggle，保留键盘与窄屏 / 触屏语义。
      pinned = false;
      setFilterOpen(!filterOpen);
      if (filterOpen) clampFilterPopover();
      return;
    }
    // hover 模式 + 指针点击 = 锁定 / 解锁（pin）：解锁只退视觉、保持打开。
    if (!filterOpen) {
      pinned = true;
      setFilterOpen(true);
      clampFilterPopover();
    } else {
      pinned = !pinned;
      renderPin();
    }
  });

  // 标签移入即切、无需点击；focus 供键盘 Tab 到达即切；click 作触屏 / 窄屏 fallback。
  for (const tab of TABS) {
    const tabBtn = el2<HTMLButtonElement>(`f-tab-${tab}`);
    tabBtn?.addEventListener("mouseenter", () => switchFilterTab(tab));
    tabBtn?.addEventListener("focus", () => switchFilterTab(tab));
    tabBtn?.addEventListener("click", () => switchFilterTab(tab));
  }

  document.addEventListener("click", (e) => {
    if (!filterOpen) return;
    // #174/#175：派发时捕获祖先链。浮层内控件若在 click 中重建并摘除自身节点，
    // 实时 contains(target) 会误判「外部」而收起；composedPath 不会。
    // .fp-pop 是 .fcap-wrap 的后代、桥接伪元素命中 wrap，故一次 wrap 判定即覆盖
    // 按钮 + 6px 缝隙 + 浮层 + 三个标签 / 分区。
    if (wrap && e.composedPath().includes(wrap)) return;
    setFilterOpen(false);
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && filterOpen) setFilterOpen(false);
  });
  el2("fp-mask")?.addEventListener("click", () => setFilterOpen(false));
  drawerMq.addEventListener("change", () => setFilterOpen(false));
}

function wireFilters(): void {
  const name = el2<HTMLInputElement>("f-name");
  if (name) {
    name.addEventListener("input", () => {
      window.clearTimeout(nameTimer);
      const value = name.value;
      nameTimer = window.setTimeout(() => setFilters({ ...state.filters, name: value }), 250);
    });
  }
  const path = el2<HTMLInputElement>("f-path");
  if (path) {
    path.addEventListener("input", () => {
      window.clearTimeout(pathTimer);
      const value = path.value;
      pathTimer = window.setTimeout(() => setFilters({ ...state.filters, path: value }), 350);
    });
  }

  el2("f-clear-chips")?.addEventListener("click", () => {
    clearAllFilters();
    syncFilterInputs();
  });

  wireFilterPanel();

  const bindCheck = (
    id: string,
    key:
      | "nameCase"
      | "nameGlob"
      | "nameExclude"
      | "pathExclude"
      | "groupsExclude"
      | "extsExclude"
      | "timeExclude",
  ): void => {
    const box = el2<HTMLInputElement>(id);
    box?.addEventListener("change", () => setFilters({ ...state.filters, [key]: box.checked }));
  };
  bindCheck("f-name-case", "nameCase");
  bindCheck("f-name-glob", "nameGlob");
  bindCheck("f-name-exclude", "nameExclude");
  bindCheck("f-path-exclude", "pathExclude");
  bindCheck("f-groups-exclude", "groupsExclude");
  bindCheck("f-exts-exclude", "extsExclude");
  bindCheck("f-time-exclude", "timeExclude");

  el2<HTMLSelectElement>("f-time")?.addEventListener("change", (e) => {
    const sel = e.target as HTMLSelectElement;
    setFilters({ ...state.filters, timePreset: sel.value as TimePreset });
  });
  el2<HTMLInputElement>("f-time-from")?.addEventListener("change", (e) => {
    const input = e.target as HTMLInputElement;
    setFilters({ ...state.filters, timeFrom: input.value });
  });
  el2<HTMLInputElement>("f-time-to")?.addEventListener("change", (e) => {
    const input = e.target as HTMLInputElement;
    setFilters({ ...state.filters, timeTo: input.value });
  });
  // 大小筛选 UI 已随 #137 移除（FilterState 的 size 字段与后端口径保留，
  // 将来补 UI 只需还原控件与这几条绑定）。

  el2("f-ext-search")?.addEventListener("input", (e) => {
    extSearchTerm = (e.target as HTMLInputElement).value;
    renderExtList();
  });
  el2("f-ext-all")?.addEventListener("click", () => {
    // 「全选」= 当前结果集里出现的全部扩展名（含搜索词过滤掉的，与搜索框语义一致：
    // 用户看到什么就选什么）。
    const shown = extCounts(state.hits)
      .filter((e) => extSearchTerm.trim() === "" || e.ext.includes(extSearchTerm.trim().toLowerCase()))
      .map((e) => e.ext);
    setFilters({ ...state.filters, exts: [...new Set([...state.filters.exts, ...shown])] });
  });
  el2("f-ext-none")?.addEventListener("click", () => setFilters({ ...state.filters, exts: [] }));
}

/** 控件值 → 状态（初始化 / 清空后回填）。state 是唯一事实源，DOM 只做镜像。 */
function syncFilterInputs(): void {
  const f: FilterState = state.filters;
  const setVal = (id: string, value: string): void => {
    const input = el2<HTMLInputElement>(id);
    if (input) input.value = value;
  };
  const setChecked = (id: string, on: boolean): void => {
    const box = el2<HTMLInputElement>(id);
    if (box) box.checked = on;
  };
  setVal("f-name", f.name);
  setVal("f-path", f.path);
  setChecked("f-name-case", f.nameCase);
  setChecked("f-name-glob", f.nameGlob);
  setVal("f-time-from", f.timeFrom);
  setVal("f-time-to", f.timeTo);
  renderFilterBar();
  renderFilterChips();
}

function wireSort(): void {
  document.querySelectorAll<HTMLElement>("#table-head [data-sort]").forEach((span) => {
    const key = span.dataset.sort;
    if (!key) return;
    span.addEventListener("click", () => {
      cycleSort(key as SortKey);
      // 换了序就得回到顶部：留在原来的滚动位置会落在一段不相干的行上。
      table?.scrollTopToTop();
    });
  });
}

/** 点击抽屉外部自动收起（#172）：谓词只排除「本抽屉」自身——两个抽屉可同开，
 *  点进其中一个时另一个仍被判为外部而关闭；触发按钮（齿轮 / badge）与 body 级
 *  .unlock-overlay 一并排除，前者与各自 toggle 属同一次点击，后者是 body 级节点、
 *  抽屉的 contains() 覆盖不到。 */
function isDrawerOutside(
  event: Event,
  target: Node,
  drawerId: string,
  triggers: readonly (HTMLElement | null)[],
): boolean {
  const drawer = el2(drawerId);
  // #174/#175: composedPath() is captured at dispatch time, so it still lists
  // the drawer among the ancestors even when a click handler removes the
  // clicked node from the DOM mid-bubble — e.g. the settings roots-list
  // re-render on "移除", the failures group-chip re-render on click, or the
  // settings "清除" button's row.remove(). A live drawer.contains(target)
  // check would wrongly report "outside" in those cases and collapse the
  // drawer; the dispatch-time path does not.
  if (drawer && event.composedPath().includes(drawer)) return false;
  for (const trigger of triggers) if (trigger?.contains(target)) return false;
  if (target instanceof Element && target.closest(".unlock-overlay")) return false;
  return true;
}

function wireNav(): void {
  const gear = el("nav-settings");
  const settings = el("settings-view");

  // 退场期间 hidden / .active / aria-expanded 一律保持「展开」，动画结束才收尾。
  const finalizeClose = (): void => {
    settings.hidden = true;
    settings.classList.remove("closing");
    gear.classList.remove("active");
    gear.setAttribute("aria-expanded", "false");
    patch({ view: "search" });
  };
  const openDrawer = (): void => {
    settingsCloseSeq++;                    // 作废未完成的退场回调
    settings.classList.remove("closing");  // 退场途中反向：清末态、重放入场
    settings.hidden = false;
    gear.classList.add("active");
    gear.setAttribute("aria-expanded", "true");
    patch({ view: "settings" });
    void openSettings(() => {
      renderAll();
      void renderStatus();
    });
  };
  const closeDrawer = (): void => {
    if (settings.hidden || settings.classList.contains("closing")) return;
    settings.classList.add("closing");
    const seq = ++settingsCloseSeq;
    closeWithExit(settings, true, () => {
      if (seq === settingsCloseSeq) finalizeClose();
    });
  };
  // hidden 要到动画结束才翻转，退场期间靠 .closing 判断同一开关的下一次点击是「反向重开」。
  const toggle = (): void => {
    if (settings.hidden || settings.classList.contains("closing")) openDrawer();
    else closeDrawer();
  };
  gear.addEventListener("click", toggle);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !settings.hidden) closeDrawer();
  });
  document.addEventListener("click", (e) => {
    if (settings.hidden) return;
    const target = e.target as Node | null;
    if (!target) return;
    if (
      isDrawerOutside(e, target, "settings-view", [
        el2("nav-settings"),
        el2("failed-badge"),
      ])
    )
      closeDrawer();
  });
}

function wireFailures(): void {
  const badge = el("failed-badge");
  const view = el("failures-view");

  // 与设置抽屉同构：退场期间保留 hidden / .active / aria-expanded，动画结束才收尾。
  const finalizeClose = (): void => {
    view.hidden = true;
    view.classList.remove("closing");
    badge.classList.remove("active");
    badge.setAttribute("aria-expanded", "false");
  };
  const close = (): void => {
    if (view.hidden || view.classList.contains("closing")) return;
    // #291: clear on every close path (✕ / Esc / outside click), not on open.
    resetFailureNotices();
    view.classList.add("closing");
    const seq = ++failuresCloseSeq;
    closeWithExit(view, true, () => {
      if (seq === failuresCloseSeq) finalizeClose();
    });
  };
  const open = (): void => {
    failuresCloseSeq++;                    // 作废未完成的退场回调
    view.classList.remove("closing");      // 退场途中反向：清末态、重放入场
    view.hidden = false;
    badge.classList.add("active");
    badge.setAttribute("aria-expanded", "true");
    void renderFailures(close);
  };
  badge.addEventListener("click", () => {
    if (view.hidden || view.classList.contains("closing")) open();
    else close();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !view.hidden) close();
  });
  document.addEventListener("click", (e) => {
    if (view.hidden) return;
    const target = e.target as Node | null;
    if (!target) return;
    if (
      isDrawerOutside(e, target, "failures-view", [
        el2("nav-settings"),
        el2("failed-badge"),
      ])
    )
      close();
  });
}

/** A line rendered with both highlight layers (票 #104): the outer query terms
 *  (`pv-hit`) and the in-preview find term (`pv-inner`); a run that both hit
 *  gets `pv-both`. The split is exact per character (see preview-tools.ts). */
function highlightLine(line: string, terms: string[]): string {
  return highlightHtml(line, terms, pvInnerTerm);
}

/** Extensions the table view lays out as a grid (票 #90); everything else
 *  opens straight in the text stream. */
const TABLE_EXTS = new Set(["csv", "tsv", "xlsx", "xls"]);

let pv: PreviewSession | null = null;
/** Index of the highlighted match among the pane's marks; -1 = none yet. */
let pvMatch = -1;
/** `state.terms` reference used for the last preview render (change = new results). */
let renderedTerms: string[] | null = null;
/** In-preview find term (票 #104 layer 2); empty = find off. */
let pvInnerTerm = "";
/** Index of the highlighted find match among `pvInnerMarks()`; -1 = none. */
let pvInnerMatch = -1;
/** Debounce handle for the find input. */
let pvFindTimer: number | undefined;
/** Language the preview chrome was last built with (drives the i18n refresh). */
let previewLang: string = getLang();
/** Which tool panel is open under the preview toolbar; null = none. */
type PreviewTool = "hits" | "dist" | "phrase";
let previewTool: PreviewTool | null = null;
/** Signature of the last tool-panel render — skips rebuilds on nav-only changes. */
let previewToolSig = "";
/** #293 A: signature of the last hit projection — skips O(units×terms) rescans. */
let previewI18nSig = "";
/** Hit-list buttons in render order, for the current-match ring. */
let previewHitButtons: HTMLButtonElement[] = [];
/** Cap the rendered hit / co-occurrence entries; every count stays whole. */
const PREVIEW_LIST_MAX = 200;
/** 自动换行 preference (票 #139): read once at boot from the config, flipped
 *  live by the preview toolbar toggle and written straight back through
 *  `config_set` (UI-only field — the backend saves without a restart). */
let previewWrapPref = true;
/** Serializes the configGet→configSet chain behind the toggle so two quick
 *  clicks can never interleave and leave a stale `preview_wrap` on disk. */
let previewWrapPersist: Promise<void> = Promise.resolve();

function pvBody(): HTMLElement | null {
  return document.getElementById("preview-body");
}

/** All outer `<mark class="pv-hit">`s of the loaded rows, in document order —
 *  the single hit set behind the `n/m` counter, the ⌃/⌄ walk, the hit list and
 *  the histogram (票 #89 C / #104). The find layer lives in `pvInnerMarks`. */
function pvMarks(): HTMLElement[] {
  const body = pvBody();
  return body ? Array.from(body.querySelectorAll<HTMLElement>("mark.pv-hit")) : [];
}

/** Find-layer marks (`mark.pv-inner`) — the domain of 预览内再搜索 (票 #104). */
function pvInnerMarks(): HTMLElement[] {
  const body = pvBody();
  return body ? Array.from(body.querySelectorAll<HTMLElement>("mark.pv-inner")) : [];
}

/** A mark's row line number plus its line text and the match offset inside it —
 *  shared by the hit list, the histogram and the co-occurrence jump. */
function markTextContext(
  mark: HTMLElement,
): { line: number; text: string; start: number; end: number } | null {
  const pl = mark.closest<HTMLElement>(".pl");
  if (pl) {
    const ln = pl.querySelector<HTMLElement>(".ln");
    const lt = pl.querySelector<HTMLElement>(".lt");
    if (!lt) return null;
    const range = document.createRange();
    range.selectNodeContents(lt);
    range.setEndBefore(mark);
    const start = range.toString().length;
    return {
      line: ln ? Number(ln.textContent) || 0 : 0,
      text: lt.textContent ?? "",
      start,
      end: start + (mark.textContent?.length ?? 0),
    };
  }
  const td = mark.closest<HTMLElement>("td");
  const tr = mark.closest<HTMLElement>("tr");
  if (!td || !tr) return null;
  const rn = tr.querySelector<HTMLElement>(".pv-rowno");
  const range = document.createRange();
  range.selectNodeContents(td);
  range.setEndBefore(mark);
  const start = range.toString().length;
  return {
    line: rn ? Number(rn.textContent) || 0 : 0,
    text: td.textContent ?? "",
    start,
    end: start + (mark.textContent?.length ?? 0),
  };
}

/** The hit projection, shared by the `n/m` counter, the hit list and the
 *  histogram. Pure: `previewUnits` derives the rendered units once and
 *  `preview-tools.ts` classifies their outer runs; the DOM here only scrolls /
 *  rings the matches (F3, `markCurrentMatch`). Table units stay per cell —
 *  never join(" "). */
function collectPreviewHits(): PreviewHit[] {
  const session = pv;
  if (!session) return [];
  const total = session.mode === "table" ? session.rows.length : session.rowCount;
  return previewHits(previewUnits(session), state.terms, pvInnerTerm, total);
}

/** Jumps to the first outer hit on `line` (co-occurrence rows are line-based). */
function pvJumpToLine(line: number): void {
  const marks = pvMarks();
  for (let i = 0; i < marks.length; i++) {
    const ctx = markTextContext(marks[i]);
    if (ctx && ctx.line === line) {
      pvShowMatch(i);
      return;
    }
  }
}

/** Loaded preview body as plain lines — text stream, or table rows joined.
 *  Rebuilt from the same `previewUnits` derivation the hit projection uses, so
 *  the phrase panel and the counter can never disagree on what a unit is. */
function previewToolLines(session: PreviewSession): string[] {
  return previewUnitLines(session);
}

function previewRowHtml(no: number, line: string): string {
  return `<div class="pl"><span class="ln">${no}</span><span class="lt">${highlightLine(line, state.terms)}</span></div>`;
}

/** #293 A: cached line split, keyed by session identity + text length + row count. */
let pvLinesCache: { session: PreviewSession; rowCount: number; textLen: number; lines: string[] } | null = null;

function previewLinesFor(session: PreviewSession): string[] {
  const c = pvLinesCache;
  if (c && c.session === session && c.rowCount === session.rowCount && c.textLen === session.text.length) {
    return c.lines;
  }
  const lines = previewLines(session.text);
  pvLinesCache = { session, rowCount: session.rowCount, textLen: session.text.length, lines };
  return lines;
}

/** Re-renders every row from `session.text`; keeps the scroll position. */
function renderPreviewRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const scrollTop = body.scrollTop;
  const scrollLeft = body.scrollLeft;
  const lines = previewLinesFor(session);
  body.innerHTML = lines.map((line, i) => previewRowHtml(i + 1, line)).join("");
  renderedTerms = state.terms;
  body.scrollTop = scrollTop;
  body.scrollLeft = scrollLeft;
  markCurrentMatch();
}

/** Appends `chunk` to the rendered rows: the previously-last row absorbs the
 *  chunk's head (it was an incomplete line) and every following line becomes a
 *  new numbered row — so line numbers stay continuous across chunks (#89 D).
 *  `oldCount` / `tail` come from the session transition (票 #148): the module
 *  already grew `rowCount`, so the old height and the previous last line are
 *  handed over instead of re-derived from the appended text. */
function extendPreviewRows(chunk: string, oldCount: number, tail: string): void {
  const body = pvBody();
  if (!body) return;
  const lines = previewLines(chunk);
  let html = "";
  if (oldCount === 0) {
    body.textContent = ""; // drop the 「加载中…」 placeholder with the first chunk
    html += previewRowHtml(1, lines[0]);
  } else {
    const lt = body.children[oldCount - 1]?.querySelector(".lt");
    if (lt) lt.innerHTML = highlightLine(tail + lines[0], state.terms);
  }
  const base = oldCount === 0 ? 1 : oldCount;
  for (let i = 1; i < lines.length; i++) {
    html += previewRowHtml(base + i, lines[i]);
  }
  if (html) body.insertAdjacentHTML("beforeend", html);
  renderedTerms = state.terms;
  markCurrentMatch();
}

/** One table cell: same term marking as text lines, so the `n/m` counter and
 *  the ⌃/⌄ walk keep working inside cells (#90). */
function tableCellHtml(cell: string): string {
  return `<td>${highlightLine(cell, state.terms)}</td>`;
}

/** One table row: sticky row number + cells, padded to `cols` with real
 *  (empty) cells so missing values never collapse the grid (#87/#90). The
 *  detected/overridden header row carries `pv-header` so its cells stick to
 *  the top while scrolling (票 #216). */
function tableRowHtml(no: number, cells: string[], cols: number, isHeader: boolean): string {
  let html = `<tr${isHeader ? ' class="pv-header"' : ""}><td class="pv-rowno">${no}</td>`;
  for (const cell of cells) html += tableCellHtml(cell);
  for (let i = cells.length; i < cols; i++) html += `<td class="pv-pad"></td>`;
  return html + "</tr>";
}

/** Keeps the "表头=第 N 行" control in step with the active sheet's effective
 *  row (票 #216); don't overwrite the field while the user is typing in it. */
function syncHeaderRowControl(session: PreviewSession, force = false): void {
  const input = document.getElementById("preview-header-row");
  if (!(input instanceof HTMLInputElement)) return;
  input.max = String(Math.max(1, session.rows.length));
  if (force || document.activeElement !== input) input.value = String(headerRowOf(session) + 1);
}

/** Re-renders every table row from `session.rows`; keeps the scroll position. */
function renderTableRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const scrollTop = body.scrollTop;
  const scrollLeft = body.scrollLeft;
  const header = headerRowOf(session);
  const html = session.rows
    .map((cells, i) => tableRowHtml(i + 1, cells, session.cols, i === header))
    .join("");
  body.innerHTML = `<table class="pv-table"><tbody>${html}</tbody></table>`;
  renderedTerms = state.terms;
  body.scrollTop = scrollTop;
  body.scrollLeft = scrollLeft;
  markCurrentMatch();
  syncHeaderRowControl(session);
}

/** #293 A: terms changed but the row structure did not — rewrite only each
 *  text line's highlight span instead of rebuilding the whole pane. Falls back
 *  to a full render when the row count drifted. */
function rehighlightPreviewRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const lines = previewLinesFor(session);
  if (body.children.length !== lines.length) {
    renderPreviewRows(session);
    return;
  }
  const terms = state.terms;
  for (let i = 0; i < lines.length; i++) {
    const row = body.children[i] as HTMLElement | undefined;
    const lt = row?.children[1] as HTMLElement | undefined;
    if (lt) lt.innerHTML = highlightLine(lines[i], terms);
  }
  renderedTerms = terms;
  markCurrentMatch();
}

/** #293 A: table-mode counterpart — rewrite each data cell's highlight, keep
 *  the grid. Falls back to a full render when the row/column shape drifted. */
function rehighlightTableRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const table = body.querySelector<HTMLTableElement>(".pv-table");
  const tbody = table?.tBodies[0];
  if (!tbody || tbody.rows.length !== session.rows.length) {
    renderTableRows(session);
    return;
  }
  const terms = state.terms;
  for (let i = 0; i < session.rows.length; i++) {
    const cells = session.rows[i];
    const tr = tbody.rows[i];
    for (let j = 0; j < cells.length; j++) {
      const td = tr.cells[j + 1];
      if (td) td.innerHTML = highlightLine(cells[j], terms);
    }
  }
  renderedTerms = terms;
  markCurrentMatch();
  syncHeaderRowControl(session);
}

/** Appends a window of rows; widens earlier rows when this window is wider.
 *  `from` (rows before this window) and `widened` come from the session
 *  transition (票 #148) — the module already merged the rows and `cols`. */
function extendTableRows(
  session: PreviewSession,
  fresh: string[][],
  from: number,
  widened: boolean,
): void {
  const body = pvBody();
  if (!body) return;
  let tbody = body.querySelector<HTMLElement>(".pv-table tbody");
  if (!tbody) {
    body.innerHTML = `<table class="pv-table"><tbody></tbody></table>`;
    tbody = body.querySelector<HTMLElement>(".pv-table tbody");
  }
  if (!tbody) return;
  let html = "";
  const header = headerRowOf(session);
  fresh.forEach((cells, i) => {
    html += tableRowHtml(from + i + 1, cells, session.cols, from + i === header);
  });
  tbody.insertAdjacentHTML("beforeend", html);
  if (widened) {
    // A later window revealed wider rows: every earlier row gains placeholder
    // cells so all rows keep the same column count.
    const need = 1 + session.cols;
    for (const tr of Array.from(tbody.children)) {
      for (let pad = tr.children.length; pad < need; pad++) {
        tr.insertAdjacentHTML("beforeend", `<td class="pv-pad"></td>`);
      }
    }
  }
  renderedTerms = state.terms;
  markCurrentMatch();
  syncHeaderRowControl(session);
}

/** Applies the tool-row header override (票 #216): value is the 1-based row
 *  number, the session stores a 0-based index. A full re-render keeps the
 *  scroll offset, so setting the header never jumps the view. */
function applyHeaderRow(value: number): void {
  const session = pv;
  if (!session || session.mode !== "table") return;
  setHeaderRow(session, value - 1);
  if (session.rows.length > 0) renderTableRows(session);
  // the typed value may have been clamped — show the effective row even while
  // the field is still focused (Enter path).
  syncHeaderRowControl(session, true);
}

/** Re-applies the current-match class after rows were (re)rendered. */
function markCurrentMatch(): void {
  const marks = pvMarks();
  if (pvMatch >= marks.length) pvMatch = marks.length - 1;
  marks.forEach((m, i) => m.classList.toggle("pv-current", i === pvMatch));
  const inner = pvInnerMarks();
  if (pvInnerMatch >= inner.length) pvInnerMatch = inner.length - 1;
  inner.forEach((m, i) => m.classList.toggle("pv-inner-current", i === pvInnerMatch));
  renderPreviewNav();
}

/** Highlights match #idx (0-based) and scrolls it to the middle of the pane. */
function pvShowMatch(idx: number): void {
  const marks = pvMarks();
  if (marks.length === 0) {
    pvMatch = -1;
    renderPreviewNav();
    return;
  }
  pvMatch = Math.min(Math.max(idx, 0), marks.length - 1);
  marks.forEach((m, i) => m.classList.toggle("pv-current", i === pvMatch));
  marks[pvMatch].scrollIntoView({ block: "center", inline: "nearest" });
  renderPreviewNav();
}

function renderPreviewNav(): void {
  const hits = collectPreviewHits();
  const count = document.getElementById("preview-nav-count");
  if (count) {
    const total = hits.length;
    const cur = pvMatch >= 0 && pvMatch < total ? pvMatch + 1 : 0;
    count.textContent = `${cur}/${total}`;
  }
  renderPreviewFindNav();
  refreshPreviewTool(hits);
}

function renderPreviewFindNav(): void {
  const count = document.getElementById("preview-find-count");
  if (!count) return;
  const total = pvInnerMarks().length;
  const cur = pvInnerMatch >= 0 && pvInnerMatch < total ? pvInnerMatch + 1 : 0;
  count.textContent = `${cur}/${total}`;
}

/** Applies a new find term: re-renders rows so the `pv-inner` marks appear or
 *  disappear, then jumps to the first one. */
function applyInnerTerm(term: string): void {
  if (term === pvInnerTerm) return;
  pvInnerTerm = term;
  pvInnerMatch = -1;
  previewToolSig = "";
  const session = pv;
  if (!session) return;
  if (session.mode === "table") {
    if (session.rows.length > 0) renderTableRows(session);
  } else if (session.text !== "") {
    renderPreviewRows(session);
  }
  if (pvInnerMarks().length > 0) pvShowInnerMatch(0);
  else renderPreviewFindNav();
}

function pvShowInnerMatch(idx: number): void {
  const marks = pvInnerMarks();
  if (marks.length === 0) {
    pvInnerMatch = -1;
    renderPreviewFindNav();
    return;
  }
  pvInnerMatch = Math.min(Math.max(idx, 0), marks.length - 1);
  marks.forEach((m, i) => m.classList.toggle("pv-inner-current", i === pvInnerMatch));
  marks[pvInnerMatch].scrollIntoView({ block: "center", inline: "nearest" });
  renderPreviewFindNav();
}

function pvInnerPrev(): void {
  const marks = pvInnerMarks();
  if (marks.length === 0) return;
  pvShowInnerMatch(pvInnerMatch <= 0 ? marks.length - 1 : pvInnerMatch - 1);
}

/** Next find match, growing the loaded text first when the current one is the
 *  last loaded — parity with the outer ⌄ walk (#89 C). */
async function pvInnerNext(): Promise<void> {
  const session = pv;
  if (!session) return;
  let marks = pvInnerMarks();
  const next = pvInnerMatch < 0 ? 0 : pvInnerMatch + 1;
  while (next >= marks.length && canLoad(session)) {
    await pvLoadMore(session);
    marks = pvInnerMarks();
  }
  if (marks.length === 0) return;
  pvShowInnerMatch(next >= marks.length ? 0 : next);
}

function toolNote(text: string): HTMLElement {
  const div = document.createElement("div");
  div.className = "tool-note";
  div.textContent = text;
  return div;
}

/** Rebuilds (or, when nothing changed, just re-rings) the open tool panel. The
 *  signature folds in the hit count and terms, so chunk loads and language
 *  switches rebuild while plain ⌃/⌄ navigation only moves the ring. */
function refreshPreviewTool(hits: PreviewHit[]): void {
  const panel = document.getElementById("preview-tool-panel");
  if (!panel) return;
  const hitCount = hits.length;
  const tabs = document.querySelector(".preview-tool-tabs");
  if (tabs) {
    tabs.querySelectorAll<HTMLButtonElement>("[data-tool]").forEach((b) => {
      const tool = b.dataset.tool as PreviewTool;
      b.classList.toggle("active", previewTool === tool);
      if (tool === "hits") b.textContent = t("previewToolHits", { n: hitCount });
      else b.textContent = t(tool === "dist" ? "previewToolDist" : "previewToolPhrase");
    });
  }
  if (previewTool === null) {
    panel.hidden = true;
    panel.textContent = "";
    previewToolSig = "";
    previewHitButtons = [];
    return;
  }
  const sig = [
    pv?.path ?? "",
    hitCount,
    previewTool,
    pvInnerTerm,
    state.terms.join("\u0001"),
    pv?.eof ? "e" : "",
    pv?.mode ?? "",
  ].join("|");
  if (sig === previewToolSig) {
    syncPreviewHitRing();
    return;
  }
  previewToolSig = sig;
  panel.hidden = false;
  panel.textContent = "";
  if (previewTool === "hits") renderHitsPanel(panel, hits);
  else if (previewTool === "dist") renderDistPanel(panel, hits);
  else renderPhrasePanel(panel);
  syncPreviewHitRing();
}

function syncPreviewHitRing(): void {
  previewHitButtons.forEach((btn, i) => btn.classList.toggle("current", i === pvMatch));
}

function renderHitsPanel(panel: HTMLElement, hits: PreviewHit[]): void {
  previewHitButtons = [];
  if (hits.length === 0) {
    panel.appendChild(toolNote(t("previewToolsNoHits")));
    return;
  }
  const list = document.createElement("div");
  list.className = "tool-list";
  const shown = Math.min(hits.length, PREVIEW_LIST_MAX);
  for (let i = 0; i < shown; i++) {
    const h = hits[i];
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "tool-row";
    const ln = document.createElement("span");
    ln.className = "th-line";
    ln.textContent = t("previewToolsLine", { n: h.line });
    const sn = document.createElement("span");
    sn.className = "th-snip";
    sn.innerHTML = highlightHtml(h.snippet, state.terms, pvInnerTerm);
    btn.append(ln, sn);
    btn.addEventListener("click", () => pvShowMatch(h.index));
    list.appendChild(btn);
    previewHitButtons.push(btn);
  }
  panel.appendChild(list);
  if (hits.length > shown) panel.appendChild(toolNote(t("previewToolsMore", { n: hits.length - shown })));
  if (pv && !pv.eof) panel.appendChild(toolNote(t("previewToolsPartial")));
}

function renderDistPanel(panel: HTMLElement, hits: PreviewHit[]): void {
  if (hits.length === 0) {
    panel.appendChild(toolNote(t("previewToolsNoHits")));
    return;
  }
  const counts = bucketCounts(
    hits.map((h) => h.ratio),
    DIST_BUCKETS,
  );
  const peak = Math.max(...counts, 1);
  panel.appendChild(toolNote(t("previewToolsDistSummary", { n: hits.length })));
  const hist = document.createElement("div");
  hist.className = "tool-hist";
  const bars = document.createElement("div");
  bars.className = "hist-bars";
  for (let b = 0; b < DIST_BUCKETS; b++) {
    const col = document.createElement("button");
    col.type = "button";
    col.className = "hist-col";
    col.disabled = counts[b] === 0;
    const from = Math.round((b * 100) / DIST_BUCKETS);
    const to = Math.round(((b + 1) * 100) / DIST_BUCKETS);
    col.title = t("previewToolsBucket", { from, to, n: counts[b] });
    const val = document.createElement("span");
    val.className = "hist-n";
    val.textContent = counts[b] > 0 ? String(counts[b]) : "";
    const bar = document.createElement("span");
    bar.className = "hist-bar";
    bar.style.height = `${Math.max(counts[b] > 0 ? 6 : 0, Math.round((counts[b] / peak) * 100))}%`;
    col.append(val, bar);
    const first = hits.find((h) => bucketOf(h.ratio, DIST_BUCKETS) === b);
    col.addEventListener("click", () => {
      if (first) pvShowMatch(first.index);
    });
    bars.appendChild(col);
  }
  hist.appendChild(bars);
  panel.appendChild(hist);
  if (pv && !pv.eof) panel.appendChild(toolNote(t("previewToolsPartial")));
}

function renderPhrasePanel(panel: HTMLElement): void {
  const session = pv;
  if (!session) return;
  if (state.terms.length < 2) {
    panel.appendChild(toolNote(t("previewToolsPhraseSingle")));
    return;
  }
  const rows = phraseLines(previewToolLines(session), state.terms);
  if (rows.length === 0) {
    panel.appendChild(toolNote(t("previewToolsPhraseNone")));
    return;
  }
  const pairs = phrasePairs(rows);
  const summary = t("previewToolsPhraseSummary", { n: rows.length });
  panel.appendChild(
    toolNote(pairs.length > 0 ? `${summary} · ${pairs.map((p) => `${p.pair} ×${p.n}`).join("、")}` : summary),
  );
  const list = document.createElement("div");
  list.className = "tool-list";
  const shown = Math.min(rows.length, PREVIEW_LIST_MAX);
  for (let i = 0; i < shown; i++) {
    const row = rows[i];
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "tool-row tool-phrase";
    const ln = document.createElement("span");
    ln.className = "th-line";
    ln.textContent = t("previewToolsLine", { n: row.line });
    const tm = document.createElement("span");
    tm.className = "th-terms";
    tm.textContent = row.terms.join(" + ");
    btn.append(ln, tm);
    btn.addEventListener("click", () => pvJumpToLine(row.line));
    list.appendChild(btn);
  }
  panel.appendChild(list);
  if (rows.length > shown) panel.appendChild(toolNote(t("previewToolsMore", { n: rows.length - shown })));
  if (!session.eof) panel.appendChild(toolNote(t("previewToolsPartial")));
}

/** Installs the second toolbar row: in-preview find + the three tool tabs,
 *  plus the table-only "表头=第 N 行" override (票 #216). */
function buildPreviewTools(view: "text" | "table"): HTMLElement {
  const tools = document.createElement("div");
  tools.className = "preview-tools";

  const find = document.createElement("input");
  find.id = "preview-find";
  find.type = "text";
  find.autocomplete = "off";
  find.spellcheck = false;
  find.value = pvInnerTerm;
  find.placeholder = t("previewFindPlaceholder");
  find.setAttribute("aria-label", t("previewFindPlaceholder"));
  find.addEventListener("input", () => {
    window.clearTimeout(pvFindTimer);
    const value = find.value;
    pvFindTimer = window.setTimeout(() => applyInnerTerm(value.trim()), 180);
  });
  find.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      window.clearTimeout(pvFindTimer);
      applyInnerTerm(find.value.trim());
      if (e.shiftKey) pvInnerPrev();
      else void pvInnerNext();
    } else if (e.key === "Escape") {
      find.value = "";
      applyInnerTerm("");
    }
  });

  const prev = document.createElement("button");
  prev.id = "preview-find-prev";
  prev.type = "button";
  prev.textContent = "⌃";
  prev.title = t("previewFindPrev");
  prev.setAttribute("aria-label", t("previewFindPrev"));
  prev.addEventListener("click", () => pvInnerPrev());

  const count = document.createElement("span");
  count.id = "preview-find-count";
  count.textContent = "0/0";

  const next = document.createElement("button");
  next.id = "preview-find-next";
  next.type = "button";
  next.textContent = "⌄";
  next.title = t("previewFindNext");
  next.setAttribute("aria-label", t("previewFindNext"));
  next.addEventListener("click", () => void pvInnerNext());

  const clear = document.createElement("button");
  clear.id = "preview-find-clear";
  clear.type = "button";
  clear.textContent = "✕";
  clear.title = t("previewFindClear");
  clear.setAttribute("aria-label", t("previewFindClear"));
  clear.addEventListener("click", () => {
    find.value = "";
    applyInnerTerm("");
  });

  const tabs = document.createElement("div");
  tabs.className = "preview-tool-tabs";
  const mkTab = (tool: PreviewTool, key: TKey): void => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.dataset.tool = tool;
    btn.textContent = t(key, { n: 0 });
    btn.addEventListener("click", () => {
      previewTool = previewTool === tool ? null : tool;
      previewToolSig = "";
      refreshPreviewTool(collectPreviewHits());
    });
    tabs.appendChild(btn);
  };
  mkTab("hits", "previewToolHits");
  mkTab("dist", "previewToolDist");
  mkTab("phrase", "previewToolPhrase");

  // 表头行覆盖（票 #216）：只在表格模式出现，会话内有效（不写 config）。
  const headerWrap = document.createElement("label");
  headerWrap.id = "preview-header-row-wrap";
  headerWrap.className = "preview-header-row";
  headerWrap.hidden = view !== "table";
  headerWrap.title = t("previewHeaderRowTitle");
  const headerLabel = document.createElement("span");
  headerLabel.id = "preview-header-row-label";
  headerLabel.textContent = t("previewHeaderRow");
  const headerInput = document.createElement("input");
  headerInput.id = "preview-header-row";
  headerInput.type = "number";
  headerInput.min = "1";
  headerInput.max = "1";
  headerInput.step = "1";
  headerInput.value = "1";
  headerInput.setAttribute("aria-label", t("previewHeaderRowTitle"));
  headerInput.addEventListener("change", () => applyHeaderRow(Number(headerInput.value)));
  headerInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      applyHeaderRow(Number(headerInput.value));
    }
  });
  headerWrap.append(headerLabel, headerInput);

  tools.append(find, prev, count, next, clear, headerWrap, tabs);
  return tools;
}

/** Button label of the wrap toggle (票 #139): the text names the action the
 *  click performs, so a plain two-state button needs no extra state marker. */
/** Syncs the toolbar wrap switch's visual/aria state with `previewWrapPref`. */
function syncPreviewWrapButton(): void {
  const btn = document.getElementById("preview-wrap");
  if (!btn) return;
  btn.classList.toggle("on", previewWrapPref);
  btn.setAttribute("aria-checked", String(previewWrapPref));
}

/** Writes the wrap preference back through the settings config path (票 #139):
 *  `config_set` persists and — because `preview_wrap` is not scan-relevant —
 *  never restarts the service. The chain is serialized so rapid clicks can't
 *  interleave two read-modify-write rounds on a stale config. */
function persistPreviewWrap(): void {
  previewWrapPersist = previewWrapPersist
    .then(async () => {
      const cfg = await configGet();
      cfg.preview_wrap = previewWrapPref;
      await configSet(cfg);
    })
    .catch((e) => console.error("preview wrap persist failed", e));
}

/** 自动换行 toggle (票 #139): flips the `pv-wrap` class on the live preview
 *  body — no DOM rebuild, no animation. Wrapping changes every row's height
 *  while row identity is unchanged, so the vertical position is restored on
 *  the first visible row as an anchor; the horizontal offset is dropped
 *  (wrap mode has no horizontal runway) instead of restored. */
function togglePreviewWrap(): void {
  const body = pvBody();
  if (!body || !pv || pv.mode !== "text") return;
  const bodyTop = body.getBoundingClientRect().top;
  let anchor: HTMLElement | null = null;
  for (const pl of Array.from(body.querySelectorAll<HTMLElement>(".pl"))) {
    if (pl.getBoundingClientRect().bottom > bodyTop) {
      anchor = pl;
      break;
    }
  }
  previewWrapPref = !previewWrapPref;
  body.classList.toggle("pv-wrap", previewWrapPref);
  syncPreviewWrapButton();
  body.scrollLeft = 0;
  if (anchor) body.scrollTop += anchor.getBoundingClientRect().top - bodyTop;
  persistPreviewWrap();
}

/** Re-applies the preview chrome's zh/en strings on the live pane, rebuilding
 *  the tool panel only when the language actually changed (票 #104 i18n). */
function applyPreviewI18n(): void {
  if (!pvBody()) return;
  const setTitle = (id: string, key: TKey): void => {
    const node = document.getElementById(id);
    if (!node) return;
    node.title = t(key);
    node.setAttribute("aria-label", t(key));
  };
  setTitle("preview-nav-prev", "previewNavPrev");
  setTitle("preview-nav-next", "previewNavNext");
  setTitle("preview-find-prev", "previewFindPrev");
  setTitle("preview-find-next", "previewFindNext");
  setTitle("preview-find-clear", "previewFindClear");
  setTitle("preview-header-row", "previewHeaderRowTitle");
  const headerLabel = document.getElementById("preview-header-row-label");
  if (headerLabel) headerLabel.textContent = t("previewHeaderRow");
  const find = document.getElementById("preview-find");
  if (find instanceof HTMLInputElement) {
    find.placeholder = t("previewFindPlaceholder");
    find.setAttribute("aria-label", t("previewFindPlaceholder"));
  }
  const open = document.getElementById("preview-open");
  if (open) open.textContent = t("openFile");
  const dir = document.getElementById("preview-dir");
  if (dir) dir.textContent = t("openDir");
  const modeTable = document.getElementById("preview-mode-table");
  if (modeTable) modeTable.textContent = t("previewModeTable");
  const modeText = document.getElementById("preview-mode-text");
  if (modeText) modeText.textContent = t("previewModeText");
  syncPreviewWrapButton();
  if (pv) updatePreviewSourceNote(pv);
  const lang = getLang();
  if (lang !== previewLang) {
    previewLang = lang;
    previewToolSig = "";
  }
  // #293 A: the hit projection is O(units×terms); only recompute when the
  // language, terms or loaded preview content actually changed.
  const sig = [
    lang,
    state.terms.join("\u0001"),
    pv?.path ?? "",
    pv?.eof ? "e" : "",
    pv?.mode ?? "",
    pv?.rowCount ?? 0,
    pv?.rows.length ?? 0,
  ].join("|");
  if (sig === previewI18nSig) return;
  previewI18nSig = sig;
  refreshPreviewTool(collectPreviewHits());
}

/** Source label on top of the pane (#89 A): disk needs none; extract carries
 *  the format's own note; snapshot says why the index copy is on screen. */
function updatePreviewSourceNote(session: PreviewSession): void {
  const note = document.getElementById("preview-source-note");
  if (!note) return;
  if (session.source !== "snapshot") {
    note.hidden = true;
    return;
  }
  note.textContent =
    session.reason === "non_utf8" ? t("previewSourceNonUtf8") : t("previewSourceUnavailable");
  note.hidden = false;
}

/** Applies one transition's DOM work (票 #148: the module owns every state
 *  decision, this only paints). Returns true when new rows arrived. */
function applyPreviewTransition(session: PreviewSession, render: PreviewRender): boolean {
  switch (render.kind) {
    case "append-text":
      extendPreviewRows(render.chunk, render.oldCount, render.tail);
      return true;
    case "replace-text":
      updatePreviewSourceNote(session);
      pvMatch = -1;
      renderPreviewRows(session);
      return true;
    case "eof-text":
      updatePreviewSourceNote(session);
      return false;
    case "append-table":
      updatePreviewSourceNote(session);
      extendTableRows(session, render.rows, render.from, render.widened);
      return true;
    case "empty-table":
      updatePreviewSourceNote(session);
      if (session.rows.length === 0) {
        const body = pvBody();
        if (body) body.textContent = t("previewEmpty");
      }
      renderPreviewNav();
      return false;
    case "none":
      return false;
  }
}

/** Runs one read for `session`: the session module decides whether a read may
 *  start and what to ask for, this only performs the IPC call and the render.
 *  Returns false when nothing new arrived (idle, eof, failure, superseded). */
async function pvLoadMore(session: PreviewSession): Promise<boolean> {
  const req = planLoad(session);
  if (req.kind === "idle") return false;
  beginLoad(session);
  try {
    const transition =
      req.kind === "table"
        ? applyTableWindow(session, await previewTable(session.path, req.row))
        : applyChunk(session, await preview(session.path, req.offset));
    return applyPreviewTransition(session, transition.render);
  } catch (e) {
    fail(session, e);
    return false;
  } finally {
    endLoad(session);
  }
}

function pvPrevMatch(): void {
  const marks = pvMarks();
  if (marks.length === 0) return;
  pvShowMatch(prevMatchTarget(pvMatch, marks.length));
}

/** Next match: when the current one is the last loaded, continues the file
 *  first (#89 C); wraps to the first after eof, like the counter reset. */
async function pvNextMatch(): Promise<void> {
  const session = pv;
  if (!session) return;
  const next = nextMatchTarget(pvMatch);
  let marks = pvMarks();
  while (next >= marks.length && canLoad(session)) {
    await pvLoadMore(session);
    marks = pvMarks();
  }
  if (marks.length === 0) return;
  pvShowMatch(wrapMatch(next, marks.length));
}

/** Open-preview auto-locate (#89 C): keep reading until the first match shows
 *  up or the file ends; no match at all → stay at the top. */
async function pvLocateFirstMatch(session: PreviewSession): Promise<void> {
  let marks = pvMarks();
  while (marks.length === 0 && canLoad(session)) {
    await pvLoadMore(session);
    marks = pvMarks();
  }
  if (session.superseded) return;
  if (marks.length > 0) pvShowMatch(0);
  else renderPreviewNav();
}

/** Re-highlight the open preview when a new search response carries new terms;
 *  the highlight restarts at the first loaded hit. */
function refreshPreviewHighlight(): void {
  if (!pv || renderedTerms === state.terms) return;
  if (pv.mode === "table") {
    if (pv.rows.length === 0) return;
    pvMatch = -1;
    rehighlightTableRows(pv);
  } else {
    if (pv.text === "") return;
    pvMatch = -1;
    rehighlightPreviewRows(pv);
  }
  if (pvMarks().length > 0) pvShowMatch(0);
  else renderPreviewNav();
}

async function showPreview(path: string, ext: string, mode?: "text" | "table"): Promise<void> {
  // a new preview takes over; marking the old session superseded drops any
  // in-flight response from it (票 #148)
  if (pv) supersede(pv);
  pv = null;
  pvMatch = -1;
  renderedTerms = null;
  pvInnerTerm = "";
  pvInnerMatch = -1;
  window.clearTimeout(pvFindTimer);
  previewTool = null;
  previewToolSig = "";
  previewI18nSig = "";
  pvLinesCache = null;
  previewHitButtons = [];
  const canTable = TABLE_EXTS.has(ext.toLowerCase());
  const view: "text" | "table" = mode ?? (canTable ? "table" : "text");
  const pane = el("preview-view");
  document.getElementById("preview-actions")?.remove();
  document.getElementById("preview-tool-panel")?.remove();
  document.getElementById("preview-body")?.remove();
  const hint = document.getElementById("preview-empty");
  if (hint) hint.hidden = true;

  const actions = document.createElement("div");
  actions.id = "preview-actions";
  const top = document.createElement("div");
  top.className = "preview-top";
  const meta = document.createElement("div");
  meta.className = "preview-meta";
  const nameEl = document.createElement("strong");
  nameEl.id = "preview-name";
  nameEl.title = path;
  nameEl.textContent = path.split("/").pop() || path;
  meta.appendChild(nameEl);

  // #268 定案 A：目录与两条说明占满按钮下方的整行，作为 .preview-top 的兄弟
  // 节点构建（窄屏的 .preview-top{flex-wrap:wrap} 因此只作用于第一行按钮组）。
  const pathEl = document.createElement("span");
  pathEl.id = "preview-path";
  pathEl.title = path;
  pathEl.textContent = path;
  const secondRow: HTMLElement[] = [pathEl];
  if (ext === "pdf") {
    const note = document.createElement("span");
    note.id = "preview-text-note";
    note.className = "preview-note";
    note.textContent = t("pdfTextLayerNote");
    secondRow.push(note);
  }
  const sourceNote = document.createElement("span");
  sourceNote.id = "preview-source-note";
  sourceNote.className = "preview-note";
  sourceNote.hidden = true;
  secondRow.push(sourceNote);

  // hit navigation (票 #89 C): ⌃ / n/m / ⌄ — F3 and Shift+F3 mirror the buttons.
  const nav = document.createElement("div");
  nav.className = "preview-nav";
  const prevBtn = document.createElement("button");
  prevBtn.id = "preview-nav-prev";
  prevBtn.type = "button";
  prevBtn.textContent = "⌃";
  prevBtn.title = t("previewNavPrev");
  prevBtn.setAttribute("aria-label", t("previewNavPrev"));
  prevBtn.addEventListener("click", () => pvPrevMatch());
  const countEl = document.createElement("span");
  countEl.id = "preview-nav-count";
  countEl.textContent = "0/0";
  const nextBtn = document.createElement("button");
  nextBtn.id = "preview-nav-next";
  nextBtn.type = "button";
  nextBtn.textContent = "⌄";
  nextBtn.title = t("previewNavNext");
  nextBtn.setAttribute("aria-label", t("previewNavNext"));
  nextBtn.addEventListener("click", () => void pvNextMatch());
  nav.append(prevBtn, countEl, nextBtn);

  const report = document.createElement("span");
  report.id = "preview-action-err";
  const openBtn = document.createElement("button");
  openBtn.id = "preview-open";
  openBtn.type = "button";
  openBtn.textContent = t("openFile");
  openBtn.addEventListener("click", () => {
    openFile(path).catch((e) => {
      report.textContent = t("openFailed") + JSON.stringify(e);
    });
  });
  const dirBtn = document.createElement("button");
  dirBtn.id = "preview-dir";
  dirBtn.type = "button";
  dirBtn.textContent = t("openDir");
  dirBtn.addEventListener("click", () => {
    revealDir(path).catch((e) => {
      report.textContent = t("revealFailed") + JSON.stringify(e);
    });
  });
  const btns = document.createElement("div");
  btns.className = "preview-btns";
  // 自动换行 toggle (票 #139): text mode only — the table grid keeps its own
  // `white-space: pre` cells, so the button is simply absent there.
  if (view === "text") {
    const wrapBtn = document.createElement("button");
    wrapBtn.id = "preview-wrap";
    wrapBtn.type = "button";
    wrapBtn.className = "switch";
    wrapBtn.setAttribute("role", "switch");
    wrapBtn.setAttribute("aria-checked", String(previewWrapPref));
    wrapBtn.innerHTML =
      `<span class="switch-track"><span class="switch-knob"></span></span>` +
      `<span class="switch-label">${t("previewWrap")}</span>`;
    if (previewWrapPref) wrapBtn.classList.add("on");
    wrapBtn.addEventListener("click", togglePreviewWrap);
    btns.append(wrapBtn);
  }
  btns.append(openBtn, dirBtn);

  // 表格/原文 toggle (票 #90): sheet formats open as a grid by default; the
  // text view stays the chunked stream ("原文"), extract-backed for xlsx/xls.
  let viewToggle: HTMLElement | null = null;
  if (canTable) {
    viewToggle = document.createElement("div");
    viewToggle.className = "preview-modes";
    const mkBtn = (m: "table" | "text", key: TKey): void => {
      const btn = document.createElement("button");
      btn.id = m === "table" ? "preview-mode-table" : "preview-mode-text";
      btn.type = "button";
      btn.textContent = t(key);
      btn.classList.toggle("active", view === m);
      btn.addEventListener("click", () => {
        if (view !== m) void showPreview(path, ext, m);
      });
      viewToggle?.appendChild(btn);
    };
    mkBtn("table", "previewModeTable");
    mkBtn("text", "previewModeText");
  }
  top.append(meta, ...(viewToggle ? [viewToggle] : []), nav, btns);
  actions.append(top, ...secondRow, buildPreviewTools(view), report);
  pane.appendChild(actions);

  const toolPanel = document.createElement("div");
  toolPanel.id = "preview-tool-panel";
  toolPanel.hidden = true;
  pane.appendChild(toolPanel);

  const body = document.createElement("div");
  body.id = "preview-body";
  if (view === "text" && previewWrapPref) body.classList.add("pv-wrap");
  body.textContent = t("loading");
  pane.appendChild(body);

  const session = openPreview(path, view);
  pv = session;
  // bottom of the pane = keep reading (#89 D); fires again as the text grows.
  body.addEventListener("scroll", () => {
    if (session.superseded) return;
    if (body.scrollTop + body.clientHeight >= body.scrollHeight - 48) void pvLoadMore(session);
  });

  await pvLoadMore(session);
  if (session.superseded) return; // a newer preview superseded this one
  if (session.mode === "table" ? session.rows.length === 0 : session.text === "") {
    body.textContent = session.error ?? t("previewEmpty");
    renderPreviewNav();
    return;
  }
  void pvLocateFirstMatch(session);
}

/** F3 / Shift+F3 walk the open preview's hits (#89 C), mirroring the title-bar
 *  buttons; preventDefault keeps the webview's find affordance away. */
function wirePreviewNav(): void {
  document.addEventListener("keydown", (e) => {
    if (e.key !== "F3" || e.altKey || e.ctrlKey || e.metaKey) return;
    if (!pv || !pvBody()) return;
    if (!el("settings-view").hidden || !el("failures-view").hidden) return;
    e.preventDefault();
    if (e.shiftKey) pvPrevMatch();
    else void pvNextMatch();
  });
}

// ---- 搜索结果区 / 预览区可拖动分隔条（#162，#164 定案 A）----
// 位置存 0–1 比例（会话内有效，重启回 0.5，不进 config / 不用 localStorage）。
// 拖动时只写 #content 上的 --split（结果区百分比），两列由 flex 自动重排、
// 零表格重渲（table.ts 无 ResizeObserver）。可调旋钮集中在此，便于手测微调。
const SPLITTER_PX = 6;        // 与 styles.css 的 --splitter-w 保持一致
const MIN_MAIN_PX = 520;      // #table-head 网格硬下限 504px + 余量
const MIN_PREVIEW_PX = 320;   // 起点值，按预览工具条实测合计微调
const SNAP_PX = 8;            // 拖到 50% ±8px 磁吸到正中
const KEY_STEP = 0.02;        // ←/→ 每按 2%
// 只存「用户意图比例」（拖动 / 键盘 / 双击写入），永不按窗宽夹紧（#187 / #186 定案 A）。
// 夹紧后的实际显示比例由 commit() 局部计算并写 DOM——两者分离，窄窗夹紧值不再污染意图，
// 兜底重算 / resize / 跨断点都按用户拖过的意图重新落位，默认 50/50 不会被固化成 76:24。
let intentRatio = 0.5;

function wireSplitter(): void {
  const content = el("content");
  const splitter = el("splitter");
  const settingsView = el("settings-view");
  const failuresView = el("failures-view");

  // 抽屉（设置 / 失败报告）打开时禁拖禁键盘；预览空态不在此列，照常可拖。
  const drawersOpen = (): boolean => !settingsView.hidden || !failuresView.hidden;

  /** 按窗口宽 W 把比例夹到两侧 px 下限内，写 --split 并同步 aria-valuenow。
   *  W 由调用方给：拖动用 pointerdown 缓存值（pointermove 不读 DOM），
   *  resize / 键盘 / 双击读实时值。结果区下限优先：窗口过窄时预览只拿剩余。
   *  ratio 是用户意图，不写回模块变量；shown 是夹紧后实际比例，仅用于 DOM。 */
  const commit = (ratio: number, W: number): void => {
    const usable = W - SPLITTER_PX;
    if (usable <= 0) return;
    const maxMain = Math.max(MIN_MAIN_PX, usable - MIN_PREVIEW_PX);
    const mainPx = Math.min(Math.max(ratio * usable, MIN_MAIN_PX), maxMain);
    const shown = mainPx / usable;
    // --split 是结果区占 #content 的百分比；扣除半条宽后 main 与 preview 等宽。
    const pct = ((mainPx + SPLITTER_PX / 2) / W) * 100;
    content.style.setProperty("--split", `${pct}%`);
    splitter.setAttribute("aria-valuenow", String(Math.round(shown * 100)));
  };
  const currentWidth = (): number => content.clientWidth;

  const applySplit = (): void => commit(intentRatio, currentWidth());
  applySplit(); // 默认 50/50（CSS 初值已是 50%，这里按真窗口夹一次）

  // #176 / #187: Tauri webview 在 DOMContentLoaded 时未必已拿到最终窗宽——若此时按
  // 偏小的「中间宽度」算出 --split，且之后不再发 resize 事件，默认比例就会
  // 偏离 50%。在下一帧与 window 'load' 时各按最终布局重算一次兜底；重算读的是
  // 意图比例，不会再被夹紧值污染。wireSplitter 在 await configGet() 之后才挂 load，
  // 此时 load 可能已触发（监听永不回调），故 readyState 已 complete 时立即补算一次。
  requestAnimationFrame(applySplit);
  window.addEventListener("load", applySplit);
  if (document.readyState === "complete") applySplit();

  let dragW = 0;
  let dragLeft = 0;
  splitter.addEventListener("pointerdown", (e) => {
    if (drawersOpen() || e.button !== 0) return;
    const rect = content.getBoundingClientRect();
    dragW = rect.width;
    dragLeft = rect.left;
    splitter.setPointerCapture(e.pointerId);
    document.body.classList.add("splitting");
    splitter.focus();
  });

  splitter.addEventListener("pointermove", (e) => {
    if (!splitter.hasPointerCapture(e.pointerId)) return;
    if (drawersOpen()) return;
    const usable = dragW - SPLITTER_PX;
    if (usable <= 0) return;
    let mainPx = e.clientX - dragLeft - SPLITTER_PX / 2;
    const centerPx = usable / 2;
    if (Math.abs(mainPx - centerPx) <= SNAP_PX) mainPx = centerPx; // 50% 磁吸
    intentRatio = mainPx / usable;
    commit(intentRatio, dragW);
  });

  const endDrag = (e: PointerEvent): void => {
    if (splitter.hasPointerCapture(e.pointerId)) splitter.releasePointerCapture(e.pointerId);
    document.body.classList.remove("splitting");
  };
  splitter.addEventListener("pointerup", endDrag);
  splitter.addEventListener("pointercancel", endDrag);

  splitter.addEventListener("dblclick", () => {
    if (drawersOpen()) return;
    intentRatio = 0.5;
    commit(intentRatio, currentWidth());
  });

  splitter.addEventListener("keydown", (e) => {
    if (drawersOpen()) return;
    let r = intentRatio;
    switch (e.key) {
      case "ArrowLeft": r -= KEY_STEP; break;
      case "ArrowRight": r += KEY_STEP; break;
      case "Home": r = 0; break;
      case "End": r = 1; break;
      default: return;
    }
    e.preventDefault();
    intentRatio = r;
    commit(intentRatio, currentWidth());
  });

  // 窗口 resize 按比例重算再被下限夹住；跨 768px 断点（复用 drawerMq）
  // 时预览工具条折行，布局重新落位一次。均读意图比例，不被夹紧结果固化。
  window.addEventListener("resize", () => commit(intentRatio, currentWidth()));
  drawerMq.addEventListener("change", () => commit(intentRatio, currentWidth()));
}

function wireTable(): void {
  table = new VirtualTable((idx) => {
    patch({ selectedIndex: idx });
    table?.render();
    const hit = state.rows[idx];
    void showPreview(hit?.path ?? "", hit?.ext ?? "");
  });
}

function wireProgress(): void {
  void onProgress((p) => {
    const bar = el("progress-bar");
    const fill = el("progress-fill");
    const text = el("progress-text");
    if (p.done) {
      // 票 #209: 主扫描先完成时预扫描可能仍未定 —— done 无条件隐藏进度条。
      bar.hidden = true;
      fill.style.width = "0%";
      return;
    }
    bar.hidden = false;
    const eta = p.eta_secs != null ? t("etaSuffix", { s: Math.ceil(p.eta_secs) }) : "—";
    // 票 #98: the two verdicts are visible while the scan runs, in the same
    // line as the counters — 不支持 must never look like a failure.
    const base = {
      seen: p.files_seen,
      indexed: p.files_indexed,
      failed: p.files_failed,
      unsupported: p.files_unsupported,
      eta,
    };
    // 票 #209: files_total == null 表示预扫描未定/已取消 —— 保留原样的
    // indeterminate 跑马灯与原计数文字，不设宽度（== null 也兼容空值）。
    if (p.files_total == null) {
      fill.classList.remove("determinate");
      fill.classList.add("indeterminate");
      fill.style.width = "";
      text.textContent = t("scanLine", base);
      return;
    }
    // 已定：比例 clamp 0–100%（候选数因扫描期间文件增删可能与实际
    // files_seen 略有出入，不倒退、不冲过 100%）；空目录 Some(0) 视为 100%。
    const total = p.files_total;
    const ratio = total > 0 ? Math.min(1, Math.max(0, p.files_seen / total)) : 1;
    fill.classList.remove("indeterminate");
    fill.classList.add("determinate");
    fill.style.width = `${(ratio * 100).toFixed(1)}%`;
    text.textContent = t("scanLineTotal", { ...base, total, pct: Math.round(ratio * 100) });
  });
}

// ---- 外部唤起（票 #116）----
//
// 命令行参数与 `rstxt://` URL 在 Rust 侧已经归一成同一个请求，这里只负责把它落
// 到既有的 UI 上：查询进 `#q`，`path`/`ext` 进结果筛选器的两个既有维度（票
// #73，不另造一套过滤 UI），然后跑一次搜索。没有关键词时不发搜索 —— 筛选只收窄
// 已有结果、从不构成一次查询（票 #59）。

function applyLaunchSearch(req: {
  query: string | null;
  path: string | null;
  ext: string | null;
}): void {
  const q = el<HTMLInputElement>("q");
  if (req.query) q.value = req.query;
  state.query = q.value;
  const filters = { ...state.filters };
  if (req.path) filters.path = req.path;
  if (req.ext) filters.exts = [req.ext];
  setFilters(filters);
  syncFilterInputs();
  if (state.query.trim()) void runSearch();
}

function applyLaunchMessage(message: LaunchMessage): void {
  if (message.kind === "search") {
    applyLaunchSearch(message);
    return;
  }
  // 认不出来的 URL 不能静默吞掉：走查询反馈行（既有 UI），机器码由
  // feedbackText 翻成双语文案。
  const code = message.detail ? `${message.code}:${message.detail}` : message.code;
  patch({ feedback: { kind: "error", code } });
}

async function wireLaunch(): Promise<void> {
  // 先挂监听再取冷启动请求：取走即标记前端就绪，之后的唤起 Rust 侧直接 emit。
  await onLaunchRequest(applyLaunchMessage);
  try {
    const pending = await pendingLaunch();
    if (pending) applyLaunchMessage(pending);
  } catch (e) {
    console.error("pending launch failed", e);
  }
}

async function renderStatus(): Promise<void> {
  try {
    const st = await serviceStatus();
    el("status-state").textContent =
      st.state === "scanning"
        ? t("stateScanning")
        : st.state === "watching"
          ? t("stateWatching")
          : st.state === "watchingOff"
            ? t("stateWatchingOff")
            : t("stateIdle");
    // 票 #98: the badge is the door to both sections, so a corpus with only
    // unsupported formats still opens the report. Two ledgers, one badge, and
    // the numbers stay separate.
    const badge = el("failed-badge");
    const { failed_total: failedTotal, unsupported_total: unsupportedTotal } = st;
    if (failedTotal > 0 || unsupportedTotal > 0) {
      badge.hidden = false;
      badge.setAttribute("aria-expanded", String(!el("failures-view").hidden));
      badge.textContent =
        failedTotal > 0 && unsupportedTotal > 0
          ? t("failedBadgeMixed", { failed: failedTotal, unsupported: unsupportedTotal })
          : failedTotal > 0
            ? t("failedBadge", { n: failedTotal })
            : t("unsupportedBadgeShort", { n: unsupportedTotal });
    } else {
      badge.hidden = true;
    }
  } catch (e) {
    console.error("status failed", e);
  }
}

window.addEventListener("DOMContentLoaded", () => {
  subscribe(renderChanged);
  void (async () => {
    try {
      const cfg: Config = await configGet();
      setLang(cfg.language);
      previewWrapPref = cfg.preview_wrap;
      if (cfg.theme !== "system") {
        document.documentElement.dataset.theme = cfg.theme;
      }
    } catch (e) {
      console.error("config load failed", e);
    }
    applyStaticText();
    wireSearchBar();
    wireHelp();
    wireFilters();
    syncFilterInputs();
    wireSort();
    wireNav();
    wireFailures();
    wireTable();
    wirePreviewNav();
    wireSplitter();
    wireProgress();
    await wireLaunch();
    await renderStatus();
    renderAll();
    // keep status indicators fresh (service states change without events)
    setInterval(() => {
      void renderStatus();
      if (!document.getElementById("settings-view")?.hidden) refreshSettingsStatus();
    }, 3000);
  })();
});
