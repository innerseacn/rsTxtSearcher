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
import { applyStaticText, categoryLabel, feedbackText, setLang, t } from "./i18n";
import { openSettings, refreshSettingsStatus } from "./settings";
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
  type SortKey,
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
    if (!state.loading) showTableEmpty(state.query.trim() || hasFilters() ? t("noResults") : t("noQuery"));
    return;
  }
  let s = t("hitsMeta", { n: state.total, ms: state.elapsedMs });
  if (!state.sort) {
    s += ` · ${t("relevanceNote")}`;
  } else if (
    state.sort.key !== "mtime" &&
    state.sort.key !== "size" &&
    state.total > state.hits.length
  ) {
    // backend orders page past 2000; only client-side window sorts cap out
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
  for (const c of CATEGORIES) cat.appendChild(new Option(categoryLabel(c), c));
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
      const k = key as SortKey;
      const cur = state.sort;
      // three-state cycle: desc → asc → back to relevance (sort = null)
      const next =
        cur && cur.key === k ? (cur.asc ? null : { key: k, asc: true }) : { key: k, asc: false };
      patch({ sort: next });
      void runSearch(); // re-fetch: mtime/size go to the backend; name/dir/type re-sort the window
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
  table = new VirtualTable(
    (idx) => {
      patch({ selectedIndex: idx });
      table?.render();
      const hit = state.hits[idx];
      void showPreview(hit?.path ?? "", hit?.ext ?? "");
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
