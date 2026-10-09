import {
  configGet,
  onProgress,
  openFile,
  preview,
  revealDir,
  serviceStatus,
  type Config,
} from "./ipc";
import { renderFailures } from "./failures";
import { applyStaticText, feedbackText, setLang, t } from "./i18n";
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
  sizeLabel,
  timeLabel,
  type ChipKey,
  type FilterState,
  type SizePreset,
  type TimePreset,
} from "./filters";
import { VirtualTable } from "./table";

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
  // 三种计数形态（票 #71）：后端护栏截断 > 有结果筛选 > 纯命中数。
  let s: string;
  if (state.truncated) {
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

function renderFeedback(): void {
  const fb = el("query-feedback");
  const f = state.feedback;
  fb.hidden = f === null;
  fb.classList.toggle("error", f !== null && f.kind === "error");
  fb.textContent = f ? feedbackText(f) : "";
}

function renderAll(): void {
  table?.render();
  renderMeta();
  renderModeButtons();
  renderSortHeads();
  // keep the preview highlight in sync with the semantic terms of new results
  refreshPreviewHighlight();
  renderFeedback();
  renderFilterBar();
  renderFilterChips();
  if (filterPanelOpen) renderFilterPanel();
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

// ---- 结果筛选器（票 #73）----
//
// 工具栏两个输入即时生效（去抖）；面板里的开关即时生效。**没有任何一条路径发 IPC**
// ——筛选只作用在已经取回的全量结果集上（#68 §5）。

let extSearchTerm = "";
/** 面板是否展开——展开时每次渲染都要刷新扩展名多选（取值来自当前结果集）。 */
let filterPanelOpen = false;
let nameTimer: number | undefined;
let pathTimer: number | undefined;

function el2<T extends HTMLElement>(id: string): T | null {
  return document.getElementById(id) as T | null;
}

/** 「筛选」按钮的生效条件数角标 + 清空按钮的可用态。 */
function renderFilterBar(): void {
  const n = countActive(state.filters);
  const badge = el2("f-badge");
  if (badge) {
    badge.hidden = n === 0;
    badge.textContent = String(n);
  }
  const clear = el2<HTMLButtonElement>("f-clear");
  if (clear) clear.disabled = n === 0;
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
  renderExtList();
  fillSelect("f-time", ["", "today", "yesterday", "60d"], (v) => timeLabel(v as TimePreset), f.timePreset);
  fillSelect(
    "f-size",
    ["", "lt10k", "lt100k", "lt1m", "lt10m", "gt100m"],
    (v) => sizeLabel(v as SizePreset),
    f.sizePreset,
  );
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

  const toggle = el2<HTMLButtonElement>("f-toggle");
  const panel = el2("filter-panel");
  toggle?.addEventListener("click", () => {
    if (!panel) return;
    const open = panel.hidden === true;
    panel.hidden = !open;
    filterPanelOpen = open;
    toggle.setAttribute("aria-expanded", String(open));
    if (open) renderFilterPanel();
  });

  el2("f-clear")?.addEventListener("click", () => {
    clearAllFilters();
    syncFilterInputs();
  });
  el2("f-clear-chips")?.addEventListener("click", () => {
    clearAllFilters();
    syncFilterInputs();
  });

  const bindCheck = (id: string, key: "nameCase" | "nameGlob"): void => {
    const box = el2<HTMLInputElement>(id);
    box?.addEventListener("change", () => setFilters({ ...state.filters, [key]: box.checked }));
  };
  bindCheck("f-name-case", "nameCase");
  bindCheck("f-name-glob", "nameGlob");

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
  el2<HTMLSelectElement>("f-size")?.addEventListener("change", (e) => {
    const sel = e.target as HTMLSelectElement;
    setFilters({ ...state.filters, sizePreset: sel.value as SizePreset });
  });
  const numChange = (id: string, key: "sizeMin" | "sizeMax"): void => {
    const input = el2<HTMLInputElement>(id);
    input?.addEventListener("change", () => {
      setFilters({ ...state.filters, [key]: input.value });
    });
  };
  numChange("f-size-min", "sizeMin");
  numChange("f-size-max", "sizeMax");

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
  setVal("f-size-min", f.sizeMin);
  setVal("f-size-max", f.sizeMax);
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

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function highlightLine(line: string, terms: string[]): string {
  let html = line
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
  if (terms.length === 0) return html;
  const re = new RegExp(`(${terms.map(escapeRegExp).join("|")})`, "gi");
  return html.replace(re, "<mark>$1</mark>");
}

/** Full text shown in the preview; null when there is nothing to re-render. */
let previewText: string | null = null;
/** `state.terms` reference used for the last preview render (change = new results). */
let renderedTerms: string[] | null = null;

function renderPreviewBody(text: string): void {
  const body = document.getElementById("preview-body");
  if (!body) return;
  const terms = state.terms;
  if (text === "") {
    body.textContent = t("previewEmpty");
    renderedTerms = terms;
    return;
  }
  body.innerHTML = text
    .split(/\r?\n/)
    .map(
      (line, i) =>
        `<div class="pl"><span class="ln">${i + 1}</span><span class="lt">${highlightLine(line, terms)}</span></div>`,
    )
    .join("");
  renderedTerms = terms;
}

/** Re-highlight the open preview when a new search response carries new terms. */
function refreshPreviewHighlight(): void {
  if (previewText !== null && renderedTerms !== state.terms) {
    renderPreviewBody(previewText);
  }
}

async function showPreview(path: string, ext: string): Promise<void> {
  // a new preview takes over: drop the re-render cache until it resolves
  previewText = null;
  renderedTerms = null;
  const pane = el("preview-view");
  document.getElementById("preview-actions")?.remove();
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
  const report = document.createElement("span");
  report.id = "preview-action-err";
  const openBtn = document.createElement("button");
  openBtn.type = "button";
  openBtn.textContent = t("openFile");
  openBtn.addEventListener("click", () => {
    openFile(path).catch((e) => {
      report.textContent = t("openFailed") + JSON.stringify(e);
    });
  });
  const dirBtn = document.createElement("button");
  dirBtn.type = "button";
  dirBtn.textContent = t("openDir");
  dirBtn.addEventListener("click", () => {
    revealDir(path).catch((e) => {
      report.textContent = t("revealFailed") + JSON.stringify(e);
    });
  });
  const btns = document.createElement("div");
  btns.className = "preview-btns";
  btns.append(openBtn, dirBtn);
  top.append(meta, btns);
  actions.append(top, report);
  pane.appendChild(actions);

  const body = document.createElement("div");
  body.id = "preview-body";
  body.textContent = t("loading");
  pane.appendChild(body);
  try {
    const res = await preview(path);
    if (document.getElementById("preview-body") !== body) return; // a newer preview superseded this one
    if (res.truncated) {
      const note = document.createElement("span");
      note.className = "preview-note";
      note.textContent = t("previewTruncated");
      meta.appendChild(note);
    }
    if (res.text == null) {
      body.textContent = t("previewEmpty");
      return;
    }
    previewText = res.text;
    renderPreviewBody(res.text);
  } catch (e) {
    body.textContent = String(e);
  }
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
    text.textContent = t("scanLine", {
      seen: p.files_seen,
      indexed: p.files_indexed,
      eta,
    });
  });
}

async function renderStatus(): Promise<void> {
  try {
    const st = await serviceStatus();
    el("status-state").textContent =
      st.state === "scanning"
        ? t("stateScanning")
        : st.state === "watching"
          ? t("stateWatching")
          : t("stateIdle");
    const badge = el("failed-badge");
    if (st.failed_total > 0) {
      badge.hidden = false;
      badge.setAttribute("aria-expanded", String(!el("failures-view").hidden));
      badge.textContent = t("failedBadge", { n: st.failed_total });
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
      if (cfg.theme !== "system") {
        document.documentElement.dataset.theme = cfg.theme;
      }
    } catch (e) {
      console.error("config load failed", e);
    }
    applyStaticText();
    wireSearchBar();
    wireFilters();
    syncFilterInputs();
    wireSort();
    wireNav();
    wireFailures();
    wireTable();
    wireProgress();
    await renderStatus();
    renderAll();
    // keep status indicators fresh (service states change without events)
    setInterval(() => {
      void renderStatus();
      if (!document.getElementById("settings-view")?.hidden) refreshSettingsStatus();
    }, 3000);
  })();
});
