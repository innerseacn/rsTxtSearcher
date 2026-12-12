import { save } from "@tauri-apps/plugin-dialog";
import { downloadDir, join } from "@tauri-apps/api/path";
import {
  exportCsv,
  isScannedPdfRow,
  openFile,
  revealDir,
  reparseGroup,
  serviceStatus,
  unindexedFiles,
  unindexedSummary,
  unlockFile,
  type UnindexedFileRow,
  type UnindexedGroupSummary,
} from "./ipc";
import { csvDocument, ensureCsvExtension, unindexedExportFileName } from "./csv";
import { t, type TKey } from "./i18n";

/** Drilldown page size — the backend default page. */
const DRILL_PAGE = 50;
/** Export asks for every row of a group in one shot. A limit this large is
 *  the backend's signal to use the coverage Module's unpaged export view, so
 *  the CSV is the exact set the drilldown pages over (#306/#312). */
const EXPORT_ALL_ROWS = Number.MAX_SAFE_INTEGER;
/** A unix-seconds timestamp we cannot place (pre-#98 failure rows). */
const UNKNOWN_TIME = "—";

/** Group machine keys in display order (mirrors `UNINDEXED_GROUPS` on the
 *  Rust side; the backend already ships the summary in this order). */
const GROUP_ORDER = ["parse", "encrypted", "archive", "image", "other"] as const;

const GROUP_KEY: Record<string, TKey> = {
  parse: "groupParse",
  encrypted: "groupEncrypted",
  archive: "groupArchive",
  image: "groupImage",
  other: "groupOther",
};

const GROUP_HINT: Record<string, TKey> = {
  parse: "hintParse",
  encrypted: "hintEncrypted",
  archive: "hintArchive",
  image: "hintImage",
  other: "hintOther",
};

/** #173: the one-line result of the most recent 「重新解析本组」 run. Kept at
 *  panel level (not inside the drilldown) so it survives `panelRefresh()` even
 *  when the parse group empties and its whole drilldown disappears. Cleared on
 *  the next reparse and when the panel closes. */
let reparseSummary: string | null = null;

/** #272: the export result is its own panel-level line, independent of the
 *  reparse result — both survive `panelRefresh()`, clear when the panel
 *  closes, and each is replaced by its next same-kind action. */
type ExportNotice = { kind: "ok" | "err" | "hint"; text: string; path?: string };
let exportNotice: ExportNotice | null = null;

/** #272/#173: drop the panel-level result lines so a reopened drawer never
 *  shows a path or a reparse count left over from an earlier session. */
export function resetFailureNotices(): void {
  reparseSummary = null;
  exportNotice = null;
}

const REASON_KEY: Record<string, TKey> = {
  too_large: "reasonTooLarge",
  timeout: "reasonTimeout",
  parse: "reasonParse",
  encrypted: "reasonEncrypted",
};

function reasonLabel(reason: string): string {
  const key = REASON_KEY[reason];
  return key ? t(key) : reason;
}

function groupLabel(group: string): string {
  const key = GROUP_KEY[group];
  return key ? t(key) : group;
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

function line(text: string, cls = "fail-hint"): HTMLElement {
  const el = document.createElement("div");
  el.className = cls;
  el.textContent = text;
  return el;
}

/** #272: one export result line. The path is the answer the user asked for;
 *  both the path chip and the explicit button reveal the saved file. */
function exportErrorText(e: unknown): string {
  const code = String(e);
  const key: TKey | undefined =
    code === "export_not_csv"
      ? "csvErrNotCsv"
      : code === "export_too_large"
        ? "csvErrTooLarge"
        : code === "export_parent_missing"
          ? "csvErrParent"
          : code === "export_reserved_path"
            ? "csvErrReserved"
            : undefined;
  return t("csvExportFailed") + (key ? t(key) : code);
}

function exportNoticeRow(n: ExportNotice): HTMLElement {
  const row = document.createElement("div");
  row.id = "export-result";
  row.className = n.kind === "err" ? "fail-hint export-notice err" : "fail-hint export-notice";
  const label = document.createElement("span");
  label.textContent = n.text;
  row.appendChild(label);
  if (n.path) {
    const path = n.path;
    const reveal = (): void => void revealDir(path).catch(() => undefined);
    const chip = document.createElement("span");
    chip.className = "export-path";
    chip.textContent = path;
    chip.title = path;
    chip.addEventListener("click", reveal);
    row.appendChild(chip);
    row.appendChild(button(t("openDir"), reveal, "export-reveal"));
  }
  return row;
}

/** One row of a group's drilldown. The two ledgers share the layout but keep
 *  their own facts: a failure row badges its exact `reason` and carries the
 *  parser's detail; a coverage row badges its group and carries the sighting
 *  time. Counted apart on the backend, never merged here.
 *
 *  `refresh` re-renders the whole panel — the unlock flow calls it after a
 *  successful password so the row leaves the 加密 group (票 #130). */
function unindexedRow(f: UnindexedFileRow, refresh: () => void): HTMLElement {
  const el = document.createElement("div");
  el.className = "fail-row";

  const main = document.createElement("div");
  main.className = "fail-main";

  const name = document.createElement("strong");
  name.className = "fail-name";
  name.textContent = f.name;
  name.title = f.path;

  const badge = document.createElement("span");
  badge.className = `fail-reason ${f.reason ? `fail-reason-${f.reason}` : "fail-reason-unsupported"}`;
  badge.textContent = f.reason ? reasonLabel(f.reason) : groupLabel(f.group);

  const when = document.createElement("span");
  when.className = "fail-when";
  when.textContent = fmtTime(f.failed_at ?? f.mtime);
  when.title = f.failed_at != null ? t("failedAtTitle") : t("mtimeTitle");

  const path = document.createElement("span");
  path.className = "fail-path";
  path.textContent = f.path;

  let meta = `${extLabel(f.ext)} · ${fmtSize(f.size)}`;
  if (f.seen_at != null) meta += ` · ${t("seenAt", { s: fmtTime(f.seen_at) })}`;
  const metaEl = document.createElement("span");
  metaEl.className = "fail-meta";
  metaEl.textContent = meta;

  main.append(name, badge, when, path, metaEl);

  // #217: 超限行的后端 detail 是英文诊断（"too large"，仍原样写进 meta.db
  // 与 CSV 导出，两本账不串），界面改用本地化提示 + WPS 压缩建议，不把英文
  // 裸词塞进 .fail-detail。其它原因维持后端诊断文本不变。
  const detailText = f.reason === "too_large" ? t("hintTooLarge") : f.detail;
  if (detailText) {
    const detail = document.createElement("span");
    detail.className = "fail-detail";
    detail.textContent = detailText;
    main.appendChild(detail);
  }

  // #299: a scanned PDF is in the image group through a read-time derivation
  // from files.no_text_layer, not because the format has no extractor. The
  // backend's source marker is the single source of truth here — a group/ext
  // guess would also tag coverage images (jpg/png with no extractor) and hide
  // the fact that a scan's file name is still searchable.
  if (isScannedPdfRow(f)) {
    const note = document.createElement("span");
    note.className = "fail-detail";
    note.textContent = t("scannedPdfNote");
    main.appendChild(note);
  }

  const btns = document.createElement("div");
  btns.className = "fail-btns";
  if (f.group === "encrypted") {
    // #130: the 加密 group is actionable — a password unlocks and re-indexes
    // the file, so the button leads the row's actions.
    btns.append(
      button(t("unlockButton"), () => openUnlockModal(f, refresh), "fail-unlock"),
    );
  }
  btns.append(
    button(t("openFile"), () => void openFile(f.path).catch(() => undefined)),
    button(t("openDir"), () => void revealDir(f.path).catch(() => undefined)),
  );

  el.append(main, btns);
  return el;
}

// ---- unlock modal (#130) ----

/** The password dialog behind 加密 rows. The password lives only in this
 *  closure and the one IPC call — nothing stores it. Wrong passwords show the
 *  dedicated 密码错误 line and keep the dialog open (the file's recorded
 *  加密 state is untouched by the backend too). */
function openUnlockModal(f: UnindexedFileRow, refresh: () => void): void {
  const overlay = document.createElement("div");
  overlay.className = "unlock-overlay";
  const dialog = document.createElement("div");
  dialog.className = "unlock-dialog";
  dialog.setAttribute("role", "dialog");
  dialog.setAttribute("aria-modal", "true");
  dialog.setAttribute("aria-label", t("unlockTitle"));

  const title = document.createElement("h2");
  title.className = "unlock-title";
  title.textContent = t("unlockTitle");

  const file = document.createElement("div");
  file.className = "unlock-file";
  file.textContent = f.name;
  file.title = f.path;

  const label = document.createElement("label");
  label.className = "unlock-label";
  label.textContent = t("unlockPasswordLabel");
  label.htmlFor = "unlock-password-input";

  const input = document.createElement("input");
  input.id = "unlock-password-input";
  input.className = "unlock-input";
  input.type = "password";
  input.placeholder = t("unlockPasswordPlaceholder");
  input.autocomplete = "off";

  const err = document.createElement("div");
  err.className = "unlock-error";
  err.hidden = true;

  const btns = document.createElement("div");
  btns.className = "unlock-btns";
  const cancel = button(t("unlockCancel"), close);
  const confirm = button(t("unlockConfirm"), () => void attempt(), "unlock-confirm");

  btns.append(cancel, confirm);

  function close(): void {
    overlay.remove();
  }

  async function attempt(): Promise<void> {
    const password = input.value;
    if (password.length === 0) return;
    err.hidden = true;
    confirm.disabled = true;
    cancel.disabled = true;
    confirm.textContent = t("unlockWorking");
    try {
      const out = await unlockFile(f.path, password);
      if (out.indexed) {
        close();
        refresh();
        return;
      }
      // e.g. an unsupported encryption scheme or a file that failed again:
      // the recorded state already reflects it, the user can retry
      err.textContent = out.outcome === "ignored" ? t("unlockGone") : t("unlockFailed");
    } catch (e) {
      const code = String(e);
      if (code === "wrong_password") {
        err.textContent = t("unlockWrongPassword");
        input.select();
      } else if (code === "scan_in_progress") {
        err.textContent = t("unlockBusy");
      } else {
        err.textContent = `${t("unlockError")}${code}`;
      }
    } finally {
      confirm.disabled = false;
      cancel.disabled = false;
      confirm.textContent = t("unlockConfirm");
      err.hidden = false;
    }
  }

  input.addEventListener("keydown", (ev) => {
    if (ev.key === "Enter") {
      ev.preventDefault();
      void attempt();
    } else if (ev.key === "Escape") {
      close();
    }
  });

  dialog.append(title, file, label, input, err, btns);
  overlay.append(dialog);
  document.body.appendChild(overlay);
  input.focus();
}

/** Per-group CSV (#272): the save dialog comes first, so a cancelled export
 *  has zero side effects. Only after a path is chosen do we fetch the full
 *  group — one unpaged read, so exported rows equal the count on the chip (#98). */
async function exportGroupCsv(
  group: string,
  btn: HTMLButtonElement,
  refresh: () => void,
): Promise<void> {
  // #291: clear the previous result when this action starts, not only after
  // the dialog resolves — a cancelled export must still retire the old line.
  exportNotice = null;
  let picked: string | null;
  try {
    const name = unindexedExportFileName(group, new Date());
    let defaultPath: string | undefined;
    try {
      defaultPath = await join(await downloadDir(), name);
    } catch {
      // No resolvable Downloads dir — leave it unset (the dialog picks).
    }
    picked = await save({
      title: t("csvSaveTitle"),
      defaultPath,
      filters: [{ name: "CSV", extensions: ["csv"] }],
    });
  } catch (e) {
    exportNotice = { kind: "err", text: exportErrorText(e) };
    refresh();
    return;
  }
  if (!picked) {
    refresh(); // cancelled: no fetch, no file — but the old result line is gone
    return;
  }

  const path = ensureCsvExtension(picked);
  const label = btn.textContent;
  btn.disabled = true;
  btn.textContent = t("csvExporting");
  try {
    const rows = await unindexedFiles(group, 0, EXPORT_ALL_ROWS);
    if (rows.length === 0) {
      exportNotice = { kind: "hint", text: t("csvExportEmpty") };
      return;
    }
    await exportCsv(
      path,
      csvDocument(
        [
          t("csvColPath"),
          t("csvColExt"),
          t("csvColReason"),
          t("csvColDetail"),
          t("csvColFailedAt"),
          t("csvColMtime"),
          t("csvColSize"),
          t("csvColSeenAt"),
        ],
        rows.map((f) => [
          f.path,
          extLabel(f.ext),
          f.reason ?? "",
          f.detail ?? "",
          fmtTime(f.failed_at),
          fmtTime(f.mtime),
          String(f.size),
          fmtTime(f.seen_at),
        ]),
      ),
    );
    exportNotice = { kind: "ok", text: t("csvExported", { n: rows.length }), path };
  } catch (e) {
    exportNotice = { kind: "err", text: exportErrorText(e) };
  } finally {
    btn.disabled = false;
    btn.textContent = label ?? t("csvExport");
    refresh();
  }
}

/** #173: force-re-extract the whole parse group. The button disables itself
 *  and shows 「处理中…」 while the async IPC runs (the command itself is async
 *  so the window never freezes); on completion a panel-level summary line is
 *  set and the whole panel is refreshed so counts / the selected group update.
 *  Busy is reported as a clear line, never as an empty list or silent failure. */
async function runReparse(
  group: string,
  count: number,
  btn: HTMLButtonElement,
  panelRefresh: () => void,
): Promise<void> {
  // Clear any previous result (and its DOM line) before the new run.
  reparseSummary = null;
  document.getElementById("reparse-result")?.remove();
  const label = btn.textContent;
  btn.disabled = true;
  btn.textContent = t("reparseWorking");
  try {
    const out = await reparseGroup(group);
    reparseSummary = t("reparseDone", {
      indexed: out.indexed,
      failed: out.still_failed,
      gone: out.gone,
    });
  } catch (e) {
    const code = String(e);
    reparseSummary =
      code === "scan_in_progress" ? t("reparseBusy") : `${t("reparseError")}${code}`;
  } finally {
    btn.disabled = false;
    btn.textContent = label ?? t("reparseButton", { n: count });
    panelRefresh();
  }
}

/** The paged drilldown under one selected group. `panelRefresh` re-renders
 *  the whole panel (the unlock flow hands it to each row). */
async function renderGroupDetail(
  host: HTMLElement,
  group: string,
  count: number,
  page: number,
  panelRefresh: () => void,
): Promise<void> {
  host.textContent = "";
  const pages = Math.max(1, Math.ceil(count / DRILL_PAGE));
  if (page >= pages) page = pages - 1;
  const offset = page * DRILL_PAGE;

  const head = document.createElement("div");
  head.className = "fail-section-head";
  const title = document.createElement("h2");
  title.textContent = `${groupLabel(group)} · ${t("groupDrillCount", { n: count })}`;
  const exportBtn = button(
    t("csvExport"),
    () => void exportGroupCsv(group, exportBtn, panelRefresh),
    "fail-export",
  );
  exportBtn.disabled = count === 0;
  head.append(title, exportBtn);
  host.appendChild(head);

  if (group === "parse" && count > 0) {
    // #189 定案 B：说明 + 按钮合成一条行动条，整条随按钮一起显隐（parse 且
    // count>0 才出现）。真的不渲染旧的 .fail-hint 单行与 .fail-btns 容器 ——
    // 隐藏节点仍会进 a11y 树，正是「看不到按钮」最容易复发的形态。
    // 仅 parse 组有强制重抽入口：encrypted 逐行解锁，archive/image/other 在
    // admit 时就判为 Unsupported，强制重抽必是 no-op（#168 定案不破）。
    const actionBar = document.createElement("div");
    actionBar.className = "fail-action-bar";
    const txt = document.createElement("span");
    txt.className = "txt";
    txt.textContent = t("hintParse");
    const reparseBtn = button(
      t("reparseButton", { n: count }),
      () => void runReparse(group, count, reparseBtn, panelRefresh),
      "cta",
    );
    actionBar.append(txt, reparseBtn);
    host.appendChild(actionBar);
  } else if (group !== "encrypted" || count > 0) {
    // #197: encrypted 组 count===0 时不渲染「点『解锁并重试索引』」指路行 ——
    // 此时没有解锁按钮可点，指路落空；「空」语义由下面的 unsupportedEmpty 承载。
    // 其余四组与 encrypted count>0 维持现状（parse count===0 的 hint 口径归 #188，
    // 本票不动）。
    host.appendChild(line(t(GROUP_HINT[group] ?? "hintOther")));
  }

  if (count === 0) {
    host.appendChild(line(t("unsupportedEmpty"), "fail-empty"));
    return;
  }

  let rows: UnindexedFileRow[];
  try {
    rows = await unindexedFiles(group, offset, DRILL_PAGE);
  } catch (e) {
    host.appendChild(line(String(e)));
    return;
  }
  const list = document.createElement("div");
  list.className = "fail-list";
  for (const f of rows) list.appendChild(unindexedRow(f, panelRefresh));
  host.appendChild(list);
  host.appendChild(
    line(
      t("drillHint", {
        offset: offset + 1,
        end: Math.min(offset + DRILL_PAGE, count),
        n: count,
      }),
    ),
  );

  const nav = document.createElement("div");
  nav.className = "cov-nav";
  const prev = button(t("pagePrev"), () => void renderGroupDetail(host, group, count, page - 1, panelRefresh));
  prev.disabled = page === 0;
  const info = document.createElement("span");
  info.className = "cov-pageinfo";
  info.textContent = t("pageInfo", { page: page + 1, pages, n: rows.length, total: count });
  const next = button(t("pageNext"), () => void renderGroupDetail(host, group, count, page + 1, panelRefresh));
  next.disabled = page >= pages - 1;
  nav.append(prev, info, next);
  host.appendChild(nav);

}

/**
 * Render the 未索引文件 panel into `#failures-body` (#129).
 *
 * Five groups side by side — 解析失败 / 加密 / 压缩包 / 图片 / 其它不支持 —
 * each a chip with its own exact count; clicking a chip drills into that
 * group below. The counts come from two ledgers that never merge (failure
 * rows in `files`, no-extractor rows in `unsupported_file`), so no chip can
 * borrow another's number.
 *
 * `close` wires the drawer's ✕ button; called again on every open so the
 * counts track files that healed after a re-scan.
 */
export async function renderFailures(close: () => void): Promise<void> {
  const body = document.getElementById("failures-body");
  if (!body) return;
  body.textContent = t("loading");

  // #197: 扫描中输入的是部分索引，此时五个 0 的 chip 与「所有文件都已进入
  // 索引」是假象；整面板换成一行 Busy 文案。serviceStatus 是只读命令、零写入；
  // 查询失败不应挡住面板，故吞掉错误按原路径继续。
  try {
    const status = await serviceStatus();
    if (status.state === "scanning") {
      body.textContent = t("reparseBusy");
      return;
    }
  } catch {
    // 状态查询失败：不阻断，按原路径渲染
  }

  let summary: UnindexedGroupSummary[];
  try {
    summary = await unindexedSummary();
  } catch (e) {
    body.textContent = String(e);
    return;
  }
  body.textContent = "";

  const head = document.createElement("div");
  head.className = "fail-head";
  const title = document.createElement("h1");
  title.textContent = t("unindexedTitle");
  const btnClose = button("✕", () => close());
  btnClose.id = "failures-close";
  btnClose.className = "set-close";
  btnClose.setAttribute("aria-label", t("close"));
  head.append(title, btnClose);

  const total = summary.reduce((sum, g) => sum + g.count, 0);
  const summaryLine = document.createElement("div");
  summaryLine.className = "fail-summary";
  summaryLine.textContent =
    total > 0 ? t("unindexedSummaryTotal", { n: total }) : t("unindexedAllIndexed");

  // the five chips, display order, each with its own count
  const chips = document.createElement("div");
  chips.className = "fail-groups";
  chips.setAttribute("role", "tablist");
  const ordered: UnindexedGroupSummary[] = GROUP_ORDER.map(
    (key) =>
      summary.find((g) => g.key === key) ?? {
        key,
        count: 0,
      },
  );
  const detail = document.createElement("div");
  detail.className = "group-detail";

  let selected: string = ordered.find((g) => g.count > 0)?.key ?? "parse";
  let page = 0;

  const drawChips = (): void => {
    chips.textContent = "";
    for (const g of ordered) {
      const chip = button(`${groupLabel(g.key)} ${g.count}`, () => {
        if (selected === g.key) return;
        selected = g.key;
        page = 0;
        drawChips();
        void renderGroupDetail(detail, selected, g.count, page, panelRefresh);
      }, "fail-group-chip");
      chip.classList.toggle("active", selected === g.key);
      chip.setAttribute("role", "tab");
      chip.setAttribute("aria-selected", String(selected === g.key));
      chips.appendChild(chip);
    }
  };

  const panelRefresh = (): void => void renderFailures(close);

  body.append(head, summaryLine);
  // #173: the reparse result lives at panel level, below the summary line —
  // renderGroupDetail (the drilldown) is rebuilt by panelRefresh, so a result
  // placed inside it would vanish the moment the parse group empties.
  if (reparseSummary) {
    const resultLine = line(reparseSummary, "fail-hint");
    resultLine.id = "reparse-result";
    body.appendChild(resultLine);
  }
  if (exportNotice) body.appendChild(exportNoticeRow(exportNotice));
  body.append(chips, detail);
  drawChips();
  const first = ordered.find((g) => g.key === selected);
  void renderGroupDetail(detail, selected, first?.count ?? 0, 0, panelRefresh);
}