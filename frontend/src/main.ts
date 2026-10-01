import {
  configGet,
  onProgress,
  scanNow,
  serviceStatus,
  preview,
  type Config,
} from "./ipc";
import { applyStaticText, setLang, t } from "./i18n";
import {
  loadMore,
  patch,
  resetFilters,
  runSearch,
  setCategory,
  setDir,
  setTimeRange,
  state,
  subscribe,
  type Mode,
} from "./state";
import { VirtualTable } from "./table";

const CATEGORIES = [
  "text",
  "code",
  "word",
  "sheet",
  "slides",
  "pdf",
  "email",
  "archive",
  "other",
];

let table: VirtualTable | null = null;
let debounceTimer: number | undefined;

function el<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error(`missing #${id}`);
  return node as T;
}

function hasFilters(): boolean {
  const f = state.filters;
  return Boolean((f.categories && f.categories.length) || f.dir || f.time_from != null);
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
    if (!state.loading && (state.query.trim() || hasFilters())) {
      showTableEmpty(t("noResults"));
    }
    return;
  }
  let s = t("hitsMeta", { n: state.total, ms: state.elapsedMs });
  if (state.sort && state.total > state.hits.length) {
    s += ` · ${t("sortedCapNote", { n: state.hits.length })}`;
  }
  if (state.loading) s += ` · ${t("loading")}`;
  meta.textContent = s;
}

function renderModeButtons(): void {
  document.querySelectorAll<HTMLButtonElement>("#mode-switch button").forEach((b) => {
    b.classList.toggle("active", b.dataset.mode === state.mode);
  });
}

function renderAll(): void {
  table?.render();
  renderMeta();
  renderModeButtons();
}

function wireSearchBar(): void {
  const q = el<HTMLInputElement>("q");
  q.addEventListener("input", () => {
    state.query = q.value;
    window.clearTimeout(debounceTimer);
    debounceTimer = window.setTimeout(() => void runSearch(), 300);
  });
  q.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      state.query = q.value;
      window.clearTimeout(debounceTimer);
      void runSearch();
    }
  });
  document.querySelectorAll<HTMLButtonElement>("#mode-switch button").forEach((btn) => {
    btn.addEventListener("click", () => {
      patch({ mode: btn.dataset.mode as Mode });
      void runSearch();
    });
  });
}

function wireFilters(): void {
  const cat = el<HTMLSelectElement>("f-category");
  cat.appendChild(new Option(t("categoryAll"), ""));
  for (const c of CATEGORIES) cat.appendChild(new Option(c, c));
  cat.addEventListener("change", () => setCategory(cat.value));
  const dir = el<HTMLInputElement>("f-dir");
  let dirTimer: number | undefined;
  dir.addEventListener("input", () => {
    window.clearTimeout(dirTimer);
    dirTimer = window.setTimeout(() => setDir(dir.value.trim()), 350);
  });
  const time = el<HTMLSelectElement>("f-time");
  time.addEventListener("change", () => setTimeRange(time.value));
  el("f-reset").addEventListener("click", () => resetFilters());
}

function wireSort(): void {
  document.querySelectorAll<HTMLElement>("#table-head [data-sort]").forEach((span) => {
    const key = span.dataset.sort;
    if (!key) return;
    span.addEventListener("click", () => {
      const k = key as "name" | "mtime" | "size";
      const cur = state.sort;
      patch({
        sort: cur && cur.key === k ? { key: k, asc: !cur.asc } : { key: k, asc: false },
      });
      void runSearch(); // re-fetch: sorting applies to a capped batch client-side
    });
  });
}

function wireNav(): void {
  el("nav-settings").addEventListener("click", () => {
    const settings = el("settings-view");
    const main = el("main-view");
    const previewPane = el("preview-view");
    const goingSettings = settings.hidden;
    settings.hidden = !goingSettings;
    main.hidden = goingSettings;
    previewPane.hidden = goingSettings;
    patch({ view: goingSettings ? "settings" : "search" });
  });
}

async function showPreview(path: string): Promise<void> {
  const pane = el("preview-view");
  document.getElementById("preview-body")?.remove();
  const body = document.createElement("div");
  body.id = "preview-body";
  body.textContent = t("loading");
  pane.appendChild(body);
  try {
    const text = await preview(path);
    body.textContent = text ?? t("noResults");
  } catch (e) {
    body.textContent = String(e);
  }
}

function wireTable(): void {
  table = new VirtualTable(
    (idx) => {
      patch({ selectedIndex: idx });
      table?.render();
      void showPreview(state.hits[idx]?.path ?? "");
    },
    () => void loadMore(),
  );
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
    wireSort();
    wireNav();
    wireTable();
    wireProgress();
    await renderStatus();
    renderAll();
  })();
});

// referenced by the T21 settings page (scan-now button) — keep the API hot
void scanNow;
