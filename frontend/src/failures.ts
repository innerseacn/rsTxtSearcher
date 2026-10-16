import {
  failedFiles,
  openFile,
  revealDir,
  serviceStatus,
  unsupportedExts,
  unsupportedFiles,
  type FailedFile,
  type UnsupportedExt,
  type UnsupportedFile,
} from "./ipc";
import { downloadCsv } from "./csv";
import { categoryLabel, t, type TKey } from "./i18n";

/** Backend caps a single response at 500 rows; the count in the badge is exact. */
const PAGE = 500;
/** Drilldown page size — matches the backend default. */
const DRILL_PAGE = 50;
/** A unix-seconds timestamp we cannot place (pre-#98 failure rows). */
const UNKNOWN_TIME = "—";

const REASON_KEY: Record<string, TKey> = {
  too_large: "reasonTooLarge",
  timeout: "reasonTimeout",
  parse: "reasonParse",
};

function reasonLabel(reason: string): string {
  const key = REASON_KEY[reason];
  return key ? t(key) : reason;
}

function fmtSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v.toFixed(v >= 10 ? 0 : 1)} ${units[i]}`;
}

/** Unix seconds → the user's locale; unknown stays unknown. */
function fmtTime(secs: number | null): string {
  if (secs == null || secs <= 0) return UNKNOWN_TIME;
  return new Date(secs * 1000).toLocaleString();
}

/** Extension cell: an extensionless file has no dot to show, and `""` would
 * read like a rendering bug rather than a fact about the file. */
function extLabel(ext: string): string {
  return ext === "" ? t("extNone") : `.${ext}`;
}

function button(label: string, onClick: () => void, cls = ""): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = label;
  if (cls) b.className = cls;
  b.addEventListener("click", onClick);
  return b;
}

/** A section header: title, optional count, and an export button.
 *
 * The export is deliberately section-scoped: the two reports are separate
 * facts, so each ships its own file with its own localized headers. */
function sectionHead(
  titleKey: TKey,
  countText: string,
  onExport: () => void,
): { el: HTMLElement; title: HTMLElement } {
  const el = document.createElement("div");
  el.className = "fail-section-head";
  const title = document.createElement("h2");
  title.textContent = countText ? `${t(titleKey)} · ${countText}` : t(titleKey);
  el.append(title, button(t("csvExport"), onExport, "fail-export"));
  return { el, title };
}

// ---- section A: parse failures, per file ----

type SortKey = "path" | "time";

function failRow(f: FailedFile): HTMLElement {
  const el = document.createElement("div");
  el.className = "fail-row";

  const main = document.createElement("div");
  main.className = "fail-main";

  const name = document.createElement("strong");
  name.className = "fail-name";
  name.textContent = f.name;
  name.title = f.path;

  const badge = document.createElement("span");
  badge.className = `fail-reason fail-reason-${f.reason}`;
  badge.textContent = reasonLabel(f.reason);

  const when = document.createElement("span");
  when.className = "fail-when";
  when.textContent = fmtTime(f.failed_at);
  when.title = t("failedAtTitle");

  const path = document.createElement("span");
  path.className = "fail-path";
  path.textContent = f.path;

  const meta = document.createElement("span");
  meta.className = "fail-meta";
  meta.textContent = `${categoryLabel(f.category)} · ${fmtSize(f.size)}`;

  main.append(name, badge, when, path, meta);

  if (f.detail) {
    const detail = document.createElement("span");
    detail.className = "fail-detail";
    detail.textContent = f.detail;
    main.appendChild(detail);
  }

  const btns = document.createElement("div");
  btns.className = "fail-btns";
  btns.append(
    button(t("openFile"), () => void openFile(f.path).catch(() => undefined)),
    button(t("openDir"), () => void revealDir(f.path).catch(() => undefined)),
  );

  el.append(main, btns);
  return el;
}

/** Section A rows, sorted client-side: the panel already ships every row, and a
 * round trip to the backend for a re-order would freeze the list mid-read. */
function sortedFailures(rows: FailedFile[], key: SortKey, asc: boolean): FailedFile[] {
  const dir = asc ? 1 : -1;
  const at = (f: FailedFile): number | string =>
    key === "time" ? -(f.failed_at ?? 0) : f.path;
  return [...rows].sort((a, b) => {
    const av = at(a);
    const bv = at(b);
    if (av < bv) return -dir;
    if (av > bv) return dir;
    return 0;
  });
}

function exportFailuresCsv(rows: FailedFile[]): void {
  downloadCsv(
    "rstxt-failures.csv",
    [
      t("csvColPath"),
      t("csvColReason"),
      t("csvColDetail"),
      t("csvColFailedAt"),
      t("csvColCategory"),
      t("csvColSize"),
    ],
    rows.map((f) => [
      f.path,
      f.reason,
      f.detail ?? "",
      fmtTime(f.failed_at),
      categoryLabel(f.category),
      String(f.size),
    ]),
  );
}

// ---- section B: unsupported formats, rolled up per extension ----

interface DrillState {
  ext: string;
  page: number;
}

function extRow(e: UnsupportedExt, onOpen: (ext: string) => void): HTMLElement {
  const el = document.createElement("button");
  el.type = "button";
  el.className = "cov-ext-row";

  const name = document.createElement("span");
  name.className = "cov-ext";
  name.textContent = extLabel(e.ext);

  const count = document.createElement("span");
  count.className = "cov-count";
  count.textContent = String(e.count);

  const seen = document.createElement("span");
  seen.className = "cov-seen";
  seen.textContent = fmtTime(e.last_seen);

  const hint = document.createElement("span");
  hint.className = "cov-drill";
  hint.textContent = "›";

  el.append(name, count, seen, hint);
  el.addEventListener("click", () => onOpen(e.ext));
  return el;
}

function covRow(f: UnsupportedFile): HTMLElement {
  const el = document.createElement("div");
  el.className = "fail-row";

  const main = document.createElement("div");
  main.className = "fail-main";

  const name = document.createElement("strong");
  name.className = "fail-name";
  name.textContent = f.name;
  name.title = f.path;

  const badge = document.createElement("span");
  badge.className = "fail-reason fail-reason-unsupported";
  badge.textContent = t("unsupportedBadge");

  const when = document.createElement("span");
  when.className = "fail-when";
  when.textContent = fmtTime(f.mtime);
  when.title = t("mtimeTitle");

  const path = document.createElement("span");
  path.className = "fail-path";
  path.textContent = f.path;

  const meta = document.createElement("span");
  meta.className = "fail-meta";
  meta.textContent = `${extLabel(f.ext)} · ${fmtSize(f.size)} · ${t("seenAt", {
    s: fmtTime(f.seen_at),
  })}`;

  main.append(name, badge, when, path, meta);

  const btns = document.createElement("div");
  btns.className = "fail-btns";
  btns.append(
    button(t("openFile"), () => void openFile(f.path).catch(() => undefined)),
    button(t("openDir"), () => void revealDir(f.path).catch(() => undefined)),
  );

  el.append(main, btns);
  return el;
}

/** The drilldown list under a clicked extension: paged, with the page controls
 * derived from the extension's own count (the backend returns the full total,
 * not the window size, so the last page cannot lie). */
async function renderDrilldown(
  host: HTMLElement,
  drill: DrillState,
  total: number,
): Promise<void> {
  const pages = Math.max(1, Math.ceil(total / DRILL_PAGE));
  if (drill.page >= pages) drill.page = pages - 1;
  const offset = drill.page * DRILL_PAGE;

  const head = document.createElement("div");
  head.className = "fail-section-head";
  const title = document.createElement("h2");
  title.textContent = t("drillTitle", { ext: extLabel(drill.ext), n: total });
  const back = button(t("drillBack"), () => {
    host.dispatchEvent(new CustomEvent("rstxt-drill-back", { bubbles: true }));
  });
  back.className = "fail-export";
  head.append(title, back);
  host.appendChild(head);

  host.appendChild(
    line(t("drillHint", { offset: offset + 1, end: Math.min(offset + DRILL_PAGE, total), n: total })),
  );

  let rows: UnsupportedFile[] = [];
  try {
    rows = (await unsupportedFiles(drill.ext, offset, DRILL_PAGE)).rows;
  } catch (e) {
    host.appendChild(line(String(e)));
    return;
  }
  for (const f of rows) host.appendChild(covRow(f));

  const nav = document.createElement("div");
  nav.className = "cov-nav";
  const prev = button(t("pagePrev"), () => {
    drill.page -= 1;
    void refreshDrilldown();
  });
  prev.disabled = drill.page === 0;
  const info = document.createElement("span");
  info.className = "cov-pageinfo";
  info.textContent = t("pageInfo", {
    page: drill.page + 1,
    pages,
    n: rows.length,
    total,
  });
  const next = button(t("pageNext"), () => {
    drill.page += 1;
    void refreshDrilldown();
  });
  next.disabled = drill.page >= pages - 1;
  nav.append(prev, info, next, button(t("csvExport"), () => void exportDrillCsv(drill.ext)));
  host.appendChild(nav);

  async function refreshDrilldown(): Promise<void> {
    host.textContent = "";
    await renderDrilldown(host, drill, total);
  }
}

async function exportDrillCsv(ext: string): Promise<void> {
  let rows: UnsupportedFile[];
  try {
    // unpaged on purpose: the exported rows must equal the count in the row the
    // user clicked, or the CSV is a quieter lie than the panel.
    rows = (await unsupportedFiles(ext, 0, Number.MAX_SAFE_INTEGER)).rows;
  } catch (e) {
    console.error("coverage export failed", e);
    return;
  }
  downloadCsv(
    `rstxt-unsupported-${ext || "none"}.csv`,
    [
      t("csvColExt"),
      t("csvColPath"),
      t("csvColSize"),
      t("csvColMtime"),
      t("csvColSeenAt"),
    ],
    rows.map((f) => [
      extLabel(f.ext),
      f.path,
      String(f.size),
      fmtTime(f.mtime),
      fmtTime(f.seen_at),
    ]),
  );
}

function line(text: string, cls = "fail-hint"): HTMLElement {
  const el = document.createElement("div");
  el.className = cls;
  el.textContent = text;
  return el;
}

async function exportRollupCsv(exts: UnsupportedExt[]): Promise<void> {
  downloadCsv(
    "rstxt-unsupported-summary.csv",
    [t("csvColExt"), t("csvColCount"), t("csvColLastSeen")],
    exts.map((e) => [extLabel(e.ext), String(e.count), fmtTime(e.last_seen)]),
  );
}

/**
 * Render the failure + coverage report into `#failures-body`.
 *
 * Two sections that never mix (票 #98): 解析失败 is per file with a reason and
 * a timestamp, 不支持格式 is rolled up per extension and drills down to the
 * files behind each count. The two numbers in the summary line come from
 * meta.db, never from each other.
 *
 * `close` wires the drawer's ✕ button; called again on every open so the list
 * tracks files that healed after a re-scan.
 */
export async function renderFailures(close: () => void): Promise<void> {
  const body = document.getElementById("failures-body");
  if (!body) return;
  body.textContent = t("loading");

  let rows: FailedFile[];
  let exts: UnsupportedExt[];
  let totals = { failed: 0, unsupported: 0, exts: 0 };
  try {
    // one round trip per source; the status snapshot carries the exact totals
    // (the row lists are capped, the counts are not)
    const [f, e, st] = await Promise.all([failedFiles(PAGE), unsupportedExts(), serviceStatus()]);
    rows = f;
    exts = e;
    totals = {
      failed: st.failed_total,
      unsupported: st.unsupported_total,
      exts: st.unsupported_exts,
    };
  } catch (e) {
    body.textContent = String(e);
    return;
  }

  body.textContent = "";

  const head = document.createElement("div");
  head.className = "fail-head";
  const title = document.createElement("h1");
  title.textContent = t("failuresTitle");
  const btnClose = button("✕", close);
  btnClose.id = "failures-close";
  btnClose.className = "set-close";
  btnClose.setAttribute("aria-label", t("close"));
  head.append(title, btnClose);

  // 扫描完成汇总 — the scan's two verdicts in one line, from the registry's
  // own numbers. It stays visible after the progress bar is gone.
  const summary = document.createElement("div");
  summary.className = "fail-summary";
  summary.textContent = t("failSummary", totals);

  body.append(head, summary);

  renderFailedSection(body, rows, totals.failed);
  renderCoverageSection(body, exts);
}

/** Section A. `total` may exceed `rows.length` (backend cap) — say so. */
function renderFailedSection(body: HTMLElement, rows: FailedFile[], total: number): void {
  const sec = document.createElement("section");
  sec.className = "fail-section";
  const head = sectionHead(
    "failedSectionTitle",
    total > 0 ? t("failuresCount", { n: total }) : "",
    () => exportFailuresCsv(rows),
  );
  sec.append(head.el, line(t("failuresHint")));

  const sortBar = document.createElement("div");
  sortBar.className = "fail-sortbar";
  let sortKey: SortKey = "path";
  let asc = true;
  const sortBtns: HTMLButtonElement[] = [];
  for (const key of ["path", "time"] as SortKey[]) {
    const b = button(
      t(key === "path" ? "sortByPath" : "sortByTime"),
      () => {
        if (sortKey === key) asc = !asc;
        else {
          sortKey = key;
          asc = true;
        }
        void draw();
      },
      "fail-sort",
    );
    sortBtns.push(b);
    sortBar.appendChild(b);
  }
  sec.appendChild(sortBar);

  const list = document.createElement("div");
  list.className = "fail-list";
  sec.appendChild(list);

  async function draw(): Promise<void> {
    sortBtns.forEach((b, i) => {
      const key = (["path", "time"] as SortKey[])[i];
      b.classList.toggle("active", key === sortKey);
      b.setAttribute("aria-pressed", String(key === sortKey));
    });
    list.textContent = "";
    if (rows.length === 0) {
      list.appendChild(line(t("failuresEmpty"), "fail-empty"));
      return;
    }
    for (const f of sortedFailures(rows, sortKey, asc)) list.appendChild(failRow(f));
    // The head already carries the count; only the cap needs saying out loud.
    if (rows.length >= PAGE) {
      list.appendChild(line(t("failuresTruncated", { n: PAGE }), "fail-count"));
    }
  }

  void draw();
  body.appendChild(sec);
}

/** Section B: the rollup, or the drilldown of one extension. */
function renderCoverageSection(body: HTMLElement, exts: UnsupportedExt[]): void {
  // Rebuilt in place: drilling down and coming back must not stack a second
  // copy of the coverage section on the drawer.
  body.querySelectorAll(".fail-section-cov").forEach((el) => el.remove());
  const sec = document.createElement("section");
  sec.className = "fail-section fail-section-cov";
  body.appendChild(sec);

  const openDrill = async (ext: string, total: number): Promise<void> => {
    sec.textContent = "";
    await renderDrilldown(sec, { ext, page: 0 }, total);
  };
  sec.addEventListener("rstxt-drill-back", () => renderCoverageSection(body, exts));

  const files = exts.reduce((sum, e) => sum + e.count, 0);
  const head = sectionHead(
    "unsupportedSectionTitle",
    t("unsupportedCount", { files, exts: exts.length }),
    () => exportRollupCsv(exts),
  );
  sec.appendChild(head.el);

  if (exts.length === 0) {
    sec.appendChild(line(t("unsupportedEmpty"), "fail-empty"));
    return;
  }

  sec.appendChild(line(t("unsupportedHint")));

  const cols = document.createElement("div");
  cols.className = "cov-cols";
  for (const key of ["covColExt", "covColCount", "covColLastSeen", "covColDrill"] as TKey[]) {
    const c = document.createElement("span");
    c.textContent = t(key);
    cols.appendChild(c);
  }
  sec.appendChild(cols);

  for (const e of exts) {
    sec.appendChild(extRow(e, (ext) => void openDrill(ext, e.count)));
  }
}