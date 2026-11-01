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
  type PreviewReason,
  type PreviewSource,
} from "./ipc";
import { renderFailures } from "./failures";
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
} from "./state";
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
import {
  DIST_BUCKETS,
  bucketCounts,
  bucketOf,
  highlightHtml,
  phraseLines,
  phrasePairs,
  snippet,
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
  // 四种计数形态（票 #71/#93）：下界口径 > 后端护栏截断 > 有结果筛选 > 纯命中数。
  let s: string;
  if (state.totalIsLowerBound) {
    // 验证预算耗尽（#92）：`total` 是下界，绝不能冒充精确数（#70）。
    s = t("hitsLowerBoundMeta", { n: state.total });
  } else if (state.truncated) {
    // Never a silent cut (#70): say what came back vs what matched.
    s = t("hitsTruncatedMeta", { n: state.rows.length, m: state.total });
  } else if (state.rows.length < state.hits.length) {
    s = t("hitsFilteredMeta", { n: state.rows.length, m: state.hits.length });
  } else {
    s = t("hitsMeta", { n: state.total, ms: state.elapsedMs });
  }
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

// ---- 人话解释（票 #75）----
//
// 查询串在后端（crates/core/src/query.rs）已成功解析过一次；这里用一份同构的
// 前端迷你解析器把结构翻译成人话（简短摘要 + 展开后逐 clause）。前端解析失败
// （理论不该发生——后端已经成功）就静默不解释：#30 的 5 个 parse:* 机器码继续
// 走 feedbackText 既有分支，一个都不碰。

type ExplainNode =
  | { kind: "term"; text: string }
  | { kind: "phrase"; text: string }
  | { kind: "and"; items: ExplainNode[] }
  | { kind: "or"; items: ExplainNode[] }
  | { kind: "not"; inner: ExplainNode };

type ExplainTok =
  | { t: "and" | "or" | "not" | "lparen" | "rparen" }
  | { t: "word" | "phrase"; s: string };

/** 算符字符 → 记号（与 query.rs 的 is_op/全角等价表一致）。 */
const EXPLAIN_OPS: Record<string, "and" | "or" | "not" | "lparen" | "rparen"> = {
  "&": "and", "＆": "and",
  "|": "or", "｜": "or",
  "!": "not", "！": "not",
  "(": "lparen", "（": "lparen",
  ")": "rparen", "）": "rparen",
};

/** 与 query.rs::tokenize 同构；失败（未闭合引号等）返回 null → 不解释。 */
function explainTokenize(input: string): ExplainTok[] | null {
  const chars = [...input];
  const out: ExplainTok[] = [];
  let i = 0;
  while (i < chars.length) {
    const c = chars[i];
    if (/\s/.test(c)) {
      i++;
      continue;
    }
    const op = EXPLAIN_OPS[c];
    if (op) {
      out.push({ t: op });
      i++;
      continue;
    }
    if (c === '"' || c === "\u201C") {
      const close = c === "\u201C" ? "\u201D" : '"'; // `“` 只配 `”`，混用算未闭合
      const start = ++i;
      while (i < chars.length && chars[i] !== close) i++;
      if (i >= chars.length) return null; // unterminated：后端已报错，无需解释
      out.push({ t: "phrase", s: chars.slice(start, i).join("") });
      i++;
      continue;
    }
    const start = i;
    while (
      i < chars.length &&
      !/\s/.test(chars[i]) &&
      !EXPLAIN_OPS[chars[i]] &&
      chars[i] !== '"' &&
      chars[i] !== "\u201C"
    ) {
      i++;
    }
    out.push({ t: "word", s: chars.slice(start, i).join("") });
  }
  return out;
}

/** 递归下降，与 query.rs 同优先级：`|` < `&`/并列 < `!` < 原子。失败返回 null。 */
function explainParse(input: string): ExplainNode | null {
  const parsed = explainTokenize(input);
  if (!parsed || parsed.length === 0) return null;
  const toks = parsed; // const：闭包里保留非空收窄
  let pos = 0;
  const peek = (): ExplainTok | undefined => toks[pos];
  const startsUnary = (tk?: ExplainTok): boolean =>
    tk !== undefined && (tk.t === "word" || tk.t === "phrase" || tk.t === "not" || tk.t === "lparen");

  function parsePrimary(): ExplainNode | null {
    const tk = peek();
    if (!tk) return null;
    if (tk.t === "lparen") {
      pos++;
      const inner = parseOr();
      if (!inner || peek()?.t !== "rparen") return null;
      pos++;
      return inner;
    }
    if (tk.t === "word" || tk.t === "phrase") {
      pos++;
      return tk.t === "word"
        ? { kind: "term", text: tk.s }
        : { kind: "phrase", text: tk.s };
    }
    return null;
  }
  function parseUnary(): ExplainNode | null {
    if (peek()?.t === "not") {
      pos++;
      const inner = parseUnary();
      return inner ? { kind: "not", inner } : null;
    }
    return parsePrimary();
  }
  function parseAnd(): ExplainNode | null {
    const items: ExplainNode[] = [];
    for (;;) {
      if (startsUnary(peek())) {
        const n = parseUnary();
        if (!n) return null;
        items.push(n);
      } else if (peek()?.t === "and") {
        // 悬空 `&`（前后没东西可与）→ 后端会报 UnexpectedToken("&")，这里同样失败
        if (items.length === 0 || !startsUnary(toks[pos + 1])) return null;
        pos++;
      } else {
        break;
      }
    }
    if (items.length === 0) return null;
    return items.length === 1 ? items[0] : { kind: "and", items };
  }
  function parseOr(): ExplainNode | null {
    const first = parseAnd();
    if (!first) return null;
    const items = [first];
    while (peek()?.t === "or") {
      pos++;
      const n = parseAnd();
      if (!n) return null;
      items.push(n);
    }
    return items.length === 1 ? items[0] : { kind: "or", items };
  }

  const root = parseOr();
  if (!root || pos !== toks.length) return null;
  return root;
}

/** 一行人话摘要（嵌套 Or 用括号消歧义）。 */
function explainInline(n: ExplainNode, nested: boolean): string {
  switch (n.kind) {
    case "term":
      return t("explainTerm", { w: n.text });
    case "phrase":
      return t("explainPhrase", { w: n.text });
    case "and":
      return n.items.map((x) => explainInline(x, true)).join(` ${t("explainAnd")} `);
    case "or": {
      const body = n.items.map((x) => explainInline(x, true)).join(` ${t("explainOr")} `);
      return nested ? `(${body})` : body;
    }
    case "not":
      return t("explainNotInline", { x: explainInline(n.inner, true) });
  }
}

/** 展开后的逐 clause 列表：组用标签行 + 缩进下钻（嵌套靠缩进/括号呈现）。 */
function explainLines(
  n: ExplainNode,
  depth: number,
  out: { depth: number; text: string }[],
): void {
  switch (n.kind) {
    case "term":
    case "phrase":
      out.push({ depth, text: explainInline(n, false) });
      return;
    case "and":
      out.push({ depth, text: t("explainAndLabel") });
      for (const x of n.items) explainLines(x, depth + 1, out);
      return;
    case "or":
      out.push({ depth, text: t("explainOrLabel") });
      for (const x of n.items) explainLines(x, depth + 1, out);
      return;
    case "not":
      out.push({ depth, text: t("explainNotLabel") });
      explainLines(n.inner, depth + 1, out);
      return;
  }
}

/** 展开态是局部 UI 状态：整树重渲染要保住，换查询时复位。 */
let explainExpanded = false;
let explainForQuery: string | null = null;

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
  const root = explainParse(state.query);
  if (root === null) {
    // 空查询 / 前端解析跟不上：退回旧的「只显示 hint」行为。
    fb.hidden = f === null;
    if (f !== null) fb.textContent = feedbackText(f);
    return;
  }
  if (explainForQuery !== state.query) {
    explainForQuery = state.query;
    explainExpanded = false;
  }
  fb.hidden = false;

  const summary = document.createElement("span");
  summary.className = "fb-summary";
  summary.textContent = t("explainSummary") + explainInline(root, false);
  fb.appendChild(summary);

  if (f !== null) {
    // 模糊态短语轻提醒（phraseFuzzyNote）跟解释并排显示，不互相顶掉。
    const hint = document.createElement("span");
    hint.className = "fb-hint";
    hint.textContent = feedbackText(f);
    fb.appendChild(hint);
  }

  const lines: { depth: number; text: string }[] = [];
  explainLines(root, 0, lines);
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
  if (openCap !== null) renderFilterPanel();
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

  for (const key of ["helpPriority", "helpFullwidth"] as const) {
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
// ---- 三胶囊开合（票 #137）----
// 名称/类型/时间三个胶囊，浮层容器一次只开一个；≤768px 时同一容器由 CSS
// 切成底部抽屉（断点与 styles.css 的媒体查询保持一字不差）。
type FilterCapsule = "name" | "kind" | "time";
const CAPS: readonly FilterCapsule[] = ["name", "kind", "time"];
const CAP_BUTTON: Record<FilterCapsule, string> = {
  name: "f-toggle",
  kind: "f-cap-kind",
  time: "f-cap-time",
};
const CAP_POPOVER: Record<FilterCapsule, string> = {
  name: "filter-panel",
  kind: "filter-panel-kind",
  time: "filter-panel-time",
};
/** 当前展开的胶囊；null = 全关。展开时每次渲染都要刷新浮层内容（取值来自当前结果集）。 */
let openCap: FilterCapsule | null = null;
const drawerMq = window.matchMedia("(max-width: 768px)");
let nameTimer: number | undefined;
let pathTimer: number | undefined;

function el2<T extends HTMLElement>(id: string): T | null {
  return document.getElementById(id) as T | null;
}

/** 名称胶囊摘要的计数口径（原型 filter-panel-c）：4 个开关各自计 1，镜像
 *  浮层里的勾选数（开关自身构成「已设置」，即使当前维度尚无条件）。 */
function nameCapCount(f: FilterState): number {
  return (f.nameCase ? 1 : 0) + (f.nameGlob ? 1 : 0) + (f.nameExclude ? 1 : 0) + (f.pathExclude ? 1 : 0);
}

/** 类型胶囊摘要的计数口径：极性开关 + 已选类别/扩展名个数。 */
function kindCapCount(f: FilterState): number {
  return (f.groupsExclude ? 1 : 0) + f.groups.length + (f.extsExclude ? 1 : 0) + f.exts.length;
}

/** 三胶囊的摘要 + 数字徽章 + 清空按钮的可用态（#137）。
 *  名称/类型：无筛选「全部」，有筛选「N 项」+ 徽章；时间：预设名 / 自定义 /
 *  「全部」，单条件维度不挂数字徽章。明细仍由 #filter-chips 承担。 */
function renderFilterBar(): void {
  const f = state.filters;
  const clear = el2<HTMLButtonElement>("f-clear");
  if (clear) clear.disabled = countActive(state.filters) === 0;

  const counts: Record<"name" | "kind", number> = { name: nameCapCount(f), kind: kindCapCount(f) };
  const sumIds = { name: "f-toggle-sum", kind: "f-cap-kind-sum" };
  const badgeIds = { name: "f-badge", kind: "f-cap-kind-badge" };
  for (const cap of ["name", "kind"] as const) {
    const sum = el2(sumIds[cap]);
    if (sum) sum.textContent = counts[cap] > 0 ? t("fcapN", { n: counts[cap] }) : t("fcapAll");
    const badge = el2(badgeIds[cap]);
    if (badge) {
      badge.hidden = counts[cap] === 0;
      badge.textContent = String(counts[cap]);
    }
    el2(CAP_BUTTON[cap])?.classList.toggle("on", counts[cap] > 0);
  }
  const timeSum = el2("f-cap-time-sum");
  if (timeSum) {
    // 与原型一致：自定义起止日期在场时优先显示「自定义」，否则显示预设名。
    timeSum.textContent =
      f.timeFrom.trim() || f.timeTo.trim()
        ? t("filterCustom")
        : f.timePreset
          ? timeLabel(f.timePreset)
          : t("fcapAll");
  }
  el2(CAP_BUTTON.time)?.classList.toggle(
    "on",
    f.timePreset !== "" || f.timeFrom.trim() !== "" || f.timeTo.trim() !== "",
  );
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

/** 开关三胶囊（#137）：一次只开一个；aria-expanded 跟随各自胶囊（#f-toggle
 *  的开合语义原样保留在「名称」胶囊上）；≤768px 时给遮罩置位。 */
function setCapsuleOpen(cap: FilterCapsule | null): void {
  openCap = cap;
  for (const c of CAPS) {
    const btn = el2<HTMLElement>(CAP_BUTTON[c]);
    const pop = el2<HTMLElement>(CAP_POPOVER[c]);
    if (btn) btn.setAttribute("aria-expanded", String(c === cap));
    if (pop) pop.hidden = c !== cap;
  }
  const mask = el2("fp-mask");
  if (mask) mask.hidden = cap === null || !drawerMq.matches;
  if (cap !== null) renderFilterPanel();
}

/** 桌面浮层右缘出视口时左移夹回（原型 filter-panel-c 的 place()）；
 *  窄屏抽屉整宽，不需要。 */
function clampPopover(cap: FilterCapsule): void {
  if (drawerMq.matches) return;
  const pop = el2<HTMLElement>(CAP_POPOVER[cap]);
  if (!pop) return;
  pop.style.left = "0px";
  const overflow = pop.getBoundingClientRect().right - window.innerWidth + 8;
  if (overflow > 0) pop.style.left = `${-overflow}px`;
}

/** 三胶囊的开合事件（#137）：点胶囊开/关（一次只开一个）；点胶囊与浮层之外
 *  关闭；Esc 关闭；≤768px 点遮罩收起；跨断点变化时直接收起。勾选走
 *  setFilters → renderAll，不开合——「勾选立即生效且浮层不关」。 */
function wireCapsules(): void {
  for (const cap of CAPS) {
    el2<HTMLButtonElement>(CAP_BUTTON[cap])?.addEventListener("click", () => {
      const next = openCap === cap ? null : cap;
      setCapsuleOpen(next);
      if (next !== null) clampPopover(next);
    });
  }
  document.addEventListener("click", (e) => {
    if (openCap === null) return;
    const target = e.target as Node | null;
    if (!target) return;
    for (const cap of CAPS) {
      if (el2(CAP_BUTTON[cap])?.contains(target)) return;
      if (el2(CAP_POPOVER[cap])?.contains(target)) return;
    }
    setCapsuleOpen(null);
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && openCap !== null) setCapsuleOpen(null);
  });
  el2("fp-mask")?.addEventListener("click", () => setCapsuleOpen(null));
  drawerMq.addEventListener("change", () => setCapsuleOpen(null));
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

  el2("f-clear")?.addEventListener("click", () => {
    clearAllFilters();
    syncFilterInputs();
  });
  el2("f-clear-chips")?.addEventListener("click", () => {
    clearAllFilters();
    syncFilterInputs();
  });

  wireCapsules();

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

function wireNav(): void {
  const gear = el("nav-settings");
  const toggle = (): void => {
    const settings = el("settings-view");
    const goingSettings = settings.hidden === true;
    settings.hidden = !goingSettings;
    gear.classList.toggle("active", goingSettings);
    gear.setAttribute("aria-expanded", String(goingSettings));
    patch({ view: goingSettings ? "settings" : "search" });
    if (goingSettings)
      void openSettings(() => {
        renderAll();
        void renderStatus();
      });
  };
  gear.addEventListener("click", toggle);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !el("settings-view").hidden) toggle();
  });
}

function wireFailures(): void {
  const badge = el("failed-badge");
  const view = el("failures-view");
  const close = (): void => {
    view.hidden = true;
    badge.classList.remove("active");
    badge.setAttribute("aria-expanded", "false");
  };
  const open = (): void => {
    view.hidden = false;
    badge.classList.add("active");
    badge.setAttribute("aria-expanded", "true");
    void renderFailures(close);
  };
  badge.addEventListener("click", () => (view.hidden ? open() : close()));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !view.hidden) close();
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

/** One open preview pane. In `text` mode rows mirror `text` 1:1 and grow
 *  chunk by chunk (#89); in `table` mode rows are the sheet grid and grow
 *  window by window (#90). */
interface PreviewSession {
  path: string;
  mode: "text" | "table";
  /** All text loaded so far (chunks concatenated, or a one-shot body). */
  text: string;
  /** Rows currently rendered; the last one may still grow with the next chunk. */
  rowCount: number;
  /** Byte offset for the next disk chunk; null at eof and for one-shots. */
  nextOffset: number | null;
  /** Every table row loaded so far (mode `table`, 票 #90). */
  rows: string[][];
  /** Row index for the next table window; null at eof. */
  nextRow: number | null;
  /** Widest row loaded so far; pad cells keep every column visible (#87/#90). */
  cols: number;
  eof: boolean;
  source: PreviewSource;
  reason: PreviewReason | null;
  loading: boolean;
  /** A failed continuation request ends the auto-load loop (no retry storm). */
  stalled: boolean;
  error: string | null;
}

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

interface PreviewHit {
  /** Index in `pvMarks()` order — what `pvShowMatch` takes. */
  index: number;
  line: number;
  /** 0..1 position in the loaded content — drives the histogram buckets. */
  ratio: number;
  snippet: string;
}

/** The hit set the `n/m` counter also uses (`pvMarks`), enriched with position.
 *  Single source of truth: hit list, histogram and nav all read this. */
function collectPreviewHits(): PreviewHit[] {
  const marks = pvMarks();
  const total = pv?.mode === "table" ? pv.rows.length : (pv?.rowCount ?? 0);
  const out: PreviewHit[] = [];
  marks.forEach((mark, index) => {
    const ctx = markTextContext(mark);
    if (!ctx) return;
    const ratio = total > 0 ? (ctx.line - 0.5) / total : 0;
    out.push({
      index,
      line: ctx.line,
      ratio: Math.max(0, Math.min(1, ratio)),
      snippet: snippet(ctx.text, ctx.start, ctx.end),
    });
  });
  return out;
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

/** Loaded preview body as plain lines — text stream, or table rows joined. */
function previewToolLines(session: PreviewSession): string[] {
  return session.mode === "table"
    ? session.rows.map((cells) => cells.join(" "))
    : previewLines(session.text);
}

/** Lines of `text` for row rendering; CRLF and lone CR end a line (old render). */
function previewLines(text: string): string[] {
  return text.split(/\r?\n/).map((s) => (s.endsWith("\r") ? s.slice(0, -1) : s));
}

function previewRowHtml(no: number, line: string): string {
  return `<div class="pl"><span class="ln">${no}</span><span class="lt">${highlightLine(line, state.terms)}</span></div>`;
}

/** Re-renders every row from `session.text`; keeps the scroll position. */
function renderPreviewRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const scrollTop = body.scrollTop;
  const scrollLeft = body.scrollLeft;
  const lines = previewLines(session.text);
  body.innerHTML = lines.map((line, i) => previewRowHtml(i + 1, line)).join("");
  session.rowCount = lines.length;
  renderedTerms = state.terms;
  body.scrollTop = scrollTop;
  body.scrollLeft = scrollLeft;
  markCurrentMatch();
}

/** Appends `chunk` to the rendered rows: the previously-last row absorbs the
 *  chunk's head (it was an incomplete line) and every following line becomes a
 *  new numbered row — so line numbers stay continuous across chunks (#89 D). */
function extendPreviewRows(session: PreviewSession, chunk: string): void {
  const body = pvBody();
  if (!body) return;
  const lines = previewLines(chunk);
  const oldCount = session.rowCount;
  let html = "";
  if (oldCount === 0) {
    body.textContent = ""; // drop the 「加载中…」 placeholder with the first chunk
    html += previewRowHtml(1, lines[0]);
    session.rowCount = 1;
  } else {
    const rawTail = session.text.slice(session.text.lastIndexOf("\n") + 1);
    const tail = rawTail.endsWith("\r") ? rawTail.slice(0, -1) : rawTail;
    const lt = body.children[oldCount - 1]?.querySelector(".lt");
    if (lt) lt.innerHTML = highlightLine(tail + lines[0], state.terms);
  }
  for (let i = 1; i < lines.length; i++) {
    html += previewRowHtml(session.rowCount + i, lines[i]);
  }
  session.rowCount += lines.length - 1;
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
 *  (empty) cells so missing values never collapse the grid (#87/#90). */
function tableRowHtml(no: number, cells: string[], cols: number): string {
  let html = `<tr><td class="pv-rowno">${no}</td>`;
  for (const cell of cells) html += tableCellHtml(cell);
  for (let i = cells.length; i < cols; i++) html += `<td class="pv-pad"></td>`;
  return html + "</tr>";
}

/** Re-renders every table row from `session.rows`; keeps the scroll position. */
function renderTableRows(session: PreviewSession): void {
  const body = pvBody();
  if (!body) return;
  const scrollTop = body.scrollTop;
  const scrollLeft = body.scrollLeft;
  const html = session.rows.map((cells, i) => tableRowHtml(i + 1, cells, session.cols)).join("");
  body.innerHTML = `<table class="pv-table"><tbody>${html}</tbody></table>`;
  renderedTerms = state.terms;
  body.scrollTop = scrollTop;
  body.scrollLeft = scrollLeft;
  markCurrentMatch();
}

/** Appends a window of rows; widens earlier rows when this window is wider. */
function extendTableRows(session: PreviewSession, fresh: string[][]): void {
  const body = pvBody();
  if (!body) return;
  let tbody = body.querySelector<HTMLElement>(".pv-table tbody");
  if (!tbody) {
    body.innerHTML = `<table class="pv-table"><tbody></tbody></table>`;
    tbody = body.querySelector<HTMLElement>(".pv-table tbody");
  }
  if (!tbody) return;
  const oldCols = session.cols;
  const firstRow = session.rows.length;
  for (const cells of fresh) session.rows.push(cells);
  for (const cells of fresh) session.cols = Math.max(session.cols, cells.length);
  let html = "";
  fresh.forEach((cells, i) => {
    html += tableRowHtml(firstRow + i + 1, cells, session.cols);
  });
  tbody.insertAdjacentHTML("beforeend", html);
  if (session.cols > oldCols) {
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
  const count = document.getElementById("preview-nav-count");
  if (count) {
    const total = pvMarks().length;
    const cur = pvMatch >= 0 && pvMatch < total ? pvMatch + 1 : 0;
    count.textContent = `${cur}/${total}`;
  }
  renderPreviewFindNav();
  refreshPreviewTool();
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
  while (next >= marks.length && pv === session && !session.eof && !session.stalled) {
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
function refreshPreviewTool(): void {
  const panel = document.getElementById("preview-tool-panel");
  if (!panel) return;
  const tabs = document.querySelector(".preview-tool-tabs");
  if (tabs) {
    tabs.querySelectorAll<HTMLButtonElement>("[data-tool]").forEach((b) => {
      const tool = b.dataset.tool as PreviewTool;
      b.classList.toggle("active", previewTool === tool);
      if (tool === "hits") b.textContent = t("previewToolHits", { n: pvMarks().length });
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
    pvMarks().length,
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
  if (previewTool === "hits") renderHitsPanel(panel);
  else if (previewTool === "dist") renderDistPanel(panel);
  else renderPhrasePanel(panel);
  syncPreviewHitRing();
}

function syncPreviewHitRing(): void {
  previewHitButtons.forEach((btn, i) => btn.classList.toggle("current", i === pvMatch));
}

function renderHitsPanel(panel: HTMLElement): void {
  const hits = collectPreviewHits();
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

function renderDistPanel(panel: HTMLElement): void {
  const hits = collectPreviewHits();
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

/** Installs the second toolbar row: in-preview find + the three tool tabs. */
function buildPreviewTools(): HTMLElement {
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
      refreshPreviewTool();
    });
    tabs.appendChild(btn);
  };
  mkTab("hits", "previewToolHits");
  mkTab("dist", "previewToolDist");
  mkTab("phrase", "previewToolPhrase");

  tools.append(find, prev, count, next, clear, tabs);
  return tools;
}

/** Button label of the wrap toggle (票 #139): the text names the action the
 *  click performs, so a plain two-state button needs no extra state marker. */
function previewWrapLabel(): string {
  return previewWrapPref ? t("previewWrapOff") : t("previewWrapOn");
}

/** Syncs the toolbar toggle's label/aria state with `previewWrapPref`. */
function syncPreviewWrapButton(): void {
  const btn = document.getElementById("preview-wrap");
  if (!btn) return;
  btn.textContent = previewWrapLabel();
  btn.setAttribute("aria-pressed", String(previewWrapPref));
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
  refreshPreviewTool();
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

/** Loads the next disk chunk (or a whole one-shot response) into `session`.
 *  Returns false when nothing new arrived (eof, failure, superseded). */
async function pvLoadMore(session: PreviewSession): Promise<boolean> {
  if (session.loading || session.eof || session.stalled || pv !== session) return false;
  session.loading = true;
  try {
    if (session.mode === "table") return await pvLoadTableWindow(session);
    const res = await preview(session.path, session.nextOffset ?? 0);
    if (pv !== session) return false;
    if (res.text == null) {
      session.eof = true;
      session.nextOffset = null;
      session.source = res.source;
      session.reason = res.reason ?? null;
      updatePreviewSourceNote(session);
      return false;
    }
    if (res.source !== "disk") {
      // extract / snapshot one-shot (first load, or a mid-stream fallback):
      // the whole body replaces whatever was on screen.
      session.text = res.text;
      session.nextOffset = null;
      session.eof = res.eof;
      session.source = res.source;
      session.reason = res.reason ?? null;
      updatePreviewSourceNote(session);
      pvMatch = -1;
      renderPreviewRows(session);
      return true;
    }
    extendPreviewRows(session, res.text);
    session.text += res.text;
    session.nextOffset = res.next_offset ?? null;
    session.eof = res.eof;
    return true;
  } catch (e) {
    session.stalled = true;
    session.error = String(e);
    return false;
  } finally {
    session.loading = false;
  }
}

/** Next row window of a table preview (#90): the source/reason vocabulary is
 *  the text path's, but the payload is a grid and `next_offset` is a row
 *  index. Every source windows, so a `snapshot` fallback keeps advancing. */
async function pvLoadTableWindow(session: PreviewSession): Promise<boolean> {
  const res = await previewTable(session.path, session.nextRow ?? 0);
  if (pv !== session) return false;
  session.source = res.source;
  session.reason = res.reason ?? null;
  session.eof = res.eof;
  session.nextRow = res.next_offset ?? null;
  updatePreviewSourceNote(session);
  if (res.rows.length === 0) {
    if (session.rows.length === 0) {
      const body = pvBody();
      if (body) body.textContent = t("previewEmpty");
    }
    renderPreviewNav();
    return false;
  }
  extendTableRows(session, res.rows);
  return true;
}

function pvPrevMatch(): void {
  const marks = pvMarks();
  if (marks.length === 0) return;
  pvShowMatch(pvMatch <= 0 ? marks.length - 1 : pvMatch - 1);
}

/** Next match: when the current one is the last loaded, continues the file
 *  first (#89 C); wraps to the first after eof, like the counter reset. */
async function pvNextMatch(): Promise<void> {
  const session = pv;
  if (!session) return;
  let marks = pvMarks();
  const next = pvMatch < 0 ? 0 : pvMatch + 1;
  while (next >= marks.length && pv === session && !session.eof && !session.stalled) {
    await pvLoadMore(session);
    marks = pvMarks();
  }
  if (marks.length === 0) return;
  pvShowMatch(next >= marks.length ? 0 : next);
}

/** Open-preview auto-locate (#89 C): keep reading until the first match shows
 *  up or the file ends; no match at all → stay at the top. */
async function pvLocateFirstMatch(session: PreviewSession): Promise<void> {
  let marks = pvMarks();
  while (marks.length === 0 && pv === session && !session.eof && !session.stalled) {
    await pvLoadMore(session);
    marks = pvMarks();
  }
  if (pv !== session) return;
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
    renderTableRows(pv);
  } else {
    if (pv.text === "") return;
    pvMatch = -1;
    renderPreviewRows(pv);
  }
  if (pvMarks().length > 0) pvShowMatch(0);
  else renderPreviewNav();
}

async function showPreview(path: string, ext: string, mode?: "text" | "table"): Promise<void> {
  // a new preview takes over; the old session stops emitting via `pv !== session`
  pv = null;
  pvMatch = -1;
  renderedTerms = null;
  pvInnerTerm = "";
  pvInnerMatch = -1;
  window.clearTimeout(pvFindTimer);
  previewTool = null;
  previewToolSig = "";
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
  const pathEl = document.createElement("span");
  pathEl.id = "preview-path";
  pathEl.title = path;
  pathEl.textContent = path;
  meta.append(nameEl, pathEl);
  if (ext === "pdf") {
    const note = document.createElement("span");
    note.className = "preview-note";
    note.textContent = t("pdfTextLayerNote");
    meta.appendChild(note);
  }
  const sourceNote = document.createElement("span");
  sourceNote.id = "preview-source-note";
  sourceNote.className = "preview-note";
  sourceNote.hidden = true;
  meta.appendChild(sourceNote);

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
    wrapBtn.textContent = previewWrapLabel();
    wrapBtn.setAttribute("aria-pressed", String(previewWrapPref));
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
  actions.append(top, buildPreviewTools(), report);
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

  const session: PreviewSession = {
    path,
    mode: view,
    text: "",
    rowCount: 0,
    nextOffset: 0,
    rows: [],
    nextRow: 0,
    cols: 0,
    eof: false,
    source: "disk",
    reason: null,
    loading: false,
    stalled: false,
    error: null,
  };
  pv = session;
  // bottom of the pane = keep reading (#89 D); fires again as the text grows.
  body.addEventListener("scroll", () => {
    if (pv !== session) return;
    if (body.scrollTop + body.clientHeight >= body.scrollHeight - 48) void pvLoadMore(session);
  });

  await pvLoadMore(session);
  if (pv !== session) return; // a newer preview superseded this one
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
      bar.hidden = true;
      fill.style.width = "0%";
      return;
    }
    bar.hidden = false;
    const eta = p.eta_secs != null ? t("etaSuffix", { s: Math.ceil(p.eta_secs) }) : "—";
    // 票 #98: the two verdicts are visible while the scan runs, in the same
    // line as the counters — 不支持 must never look like a failure.
    text.textContent = t("scanLine", {
      seen: p.files_seen,
      indexed: p.files_indexed,
      failed: p.files_failed,
      unsupported: p.files_unsupported,
      eta,
    });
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
  subscribe(renderAll);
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
