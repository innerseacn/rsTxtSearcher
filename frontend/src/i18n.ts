export type Lang = "zh" | "en";

const zh = {
  searchPlaceholder: "搜索文件内容…",
  modeFuzzy: "模糊",
  modePrecise: "精准",
  modeSyntax: "语法",
  categoryAll: "全部类型",
  dirPlaceholder: "目录前缀，如 /Users/me/docs",
  timeAll: "全部时间",
  timeToday: "今天",
  time7d: "近 7 天",
  time30d: "近 30 天",
  time365d: "近一年",
  resetFilters: "重置",
  colName: "名称",
  colDir: "目录",
  colType: "类型",
  colMtime: "修改时间",
  colSize: "大小",
  noQuery: "输入关键词开始搜索（支持 & | ! ( ) 与“短语”）",
  noResults: "没有匹配的结果",
  previewHint: "点击左侧结果查看内容预览",
  settingsTitle: "设置",
  stateIdle: "就绪",
  stateWatching: "监控中",
  stateScanning: "索引中",
  hitsMeta: "共 {n} 条 · {ms} ms",
  scanLine: "已见 {seen} · 已入库 {indexed} · {eta}",
  etaSuffix: "预计 {s}s",
  sortedCapNote: "排序在已加载的 {n} 条内生效",
  loading: "加载中…",
  openFile: "打开文件",
  openDir: "打开所在目录",
  previewLines: "{n} 行",
} as const;

export type TKey = keyof typeof zh;

const en: Record<TKey, string> = {
  searchPlaceholder: "Search file contents…",
  modeFuzzy: "Fuzzy",
  modePrecise: "Precise",
  modeSyntax: "Syntax",
  categoryAll: "All types",
  dirPlaceholder: "Directory prefix, e.g. /Users/me/docs",
  timeAll: "Any time",
  timeToday: "Today",
  time7d: "Last 7 days",
  time30d: "Last 30 days",
  time365d: "Last year",
  resetFilters: "Reset",
  colName: "Name",
  colDir: "Directory",
  colType: "Type",
  colMtime: "Modified",
  colSize: "Size",
  noQuery: "Type a query to search (supports & | ! ( ) and \"phrase\")",
  noResults: "No matching results",
  previewHint: "Click a result to preview its content",
  settingsTitle: "Settings",
  stateIdle: "Ready",
  stateWatching: "Watching",
  stateScanning: "Indexing",
  hitsMeta: "{n} hits · {ms} ms",
  scanLine: "Seen {seen} · Indexed {indexed} · {eta}",
  etaSuffix: "~{s}s left",
  sortedCapNote: "Sorting applies to the loaded {n} results",
  loading: "Loading…",
  openFile: "Open file",
  openDir: "Open containing folder",
  previewLines: "{n} lines",
};

let lang: Lang = "zh";

export function setLang(l: Lang): void {
  lang = l;
  document.documentElement.lang = l === "zh" ? "zh-CN" : "en";
}

export function getLang(): Lang {
  return lang;
}

export function t(k: TKey, vars?: Record<string, string | number>): string {
  let s = lang === "zh" ? zh[k] : en[k];
  if (vars) {
    for (const [key, val] of Object.entries(vars)) {
      s = s.replace(`{${key}}`, String(val));
    }
  }
  return s;
}

export function applyStaticText(): void {
  const q = document.getElementById("q") as HTMLInputElement | null;
  if (q) q.placeholder = t("searchPlaceholder");
  const btn = (mode: string, key: TKey): void => {
    const el = document.querySelector<HTMLButtonElement>(`[data-mode="${mode}"]`);
    if (el) el.textContent = t(key);
  };
  btn("fuzzy", "modeFuzzy");
  btn("precise", "modePrecise");
  btn("syntax", "modeSyntax");
  const cat = document.getElementById("f-category");
  if (cat && cat.firstElementChild) cat.firstElementChild.textContent = t("categoryAll");
  const dir = document.getElementById("f-dir") as HTMLInputElement | null;
  if (dir) dir.placeholder = t("dirPlaceholder");
  const time = document.getElementById("f-time");
  if (time) {
    const opts = time.querySelectorAll("option");
    const keys: TKey[] = ["timeAll", "timeToday", "time7d", "time30d", "time365d"];
    opts.forEach((o, i) => (o.textContent = t(keys[i] ?? "timeAll")));
  }
  const reset = document.getElementById("f-reset");
  if (reset) reset.textContent = t("resetFilters");
  const head = (sel: string, key: TKey): void => {
    const el = document.querySelector(sel);
    if (el) el.textContent = t(key);
  };
  head(".col-name", "colName");
  head(".col-dir", "colDir");
  head(".col-type", "colType");
  head(".col-mtime", "colMtime");
  head(".col-size", "colSize");
  const pe = document.getElementById("preview-empty");
  if (pe) pe.textContent = t("previewHint");
  const st = document.getElementById("settings-body");
  if (st) st.textContent = t("settingsTitle");
}
