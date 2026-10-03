import { failedFiles, openFile, revealDir, type FailedFile } from "./ipc";
import { categoryLabel, t, type TKey } from "./i18n";

/** Backend caps a single response at 500 rows; the count in the badge is exact. */
const PAGE = 500;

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

function row(f: FailedFile): HTMLElement {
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

  const path = document.createElement("span");
  path.className = "fail-path";
  path.textContent = f.path;

  const meta = document.createElement("span");
  meta.className = "fail-meta";
  meta.textContent = `${categoryLabel(f.category)} · ${fmtSize(f.size)}`;

  main.append(name, badge, path, meta);

  if (f.detail) {
    const detail = document.createElement("span");
    detail.className = "fail-detail";
    detail.textContent = f.detail;
    main.appendChild(detail);
  }

  const btns = document.createElement("div");
  btns.className = "fail-btns";
  const open = document.createElement("button");
  open.type = "button";
  open.textContent = t("openFile");
  open.addEventListener("click", () => void openFile(f.path).catch(() => undefined));
  const reveal = document.createElement("button");
  reveal.type = "button";
  reveal.textContent = t("openDir");
  reveal.addEventListener("click", () => void revealDir(f.path).catch(() => undefined));
  btns.append(open, reveal);

  el.append(main, btns);
  return el;
}

/**
 * Render the extraction-failure report into `#failures-body`.
 * `close` wires the drawer's ✕ button; called again on every open so the
 * list tracks files that healed after a re-scan.
 */
export async function renderFailures(close: () => void): Promise<void> {
  const body = document.getElementById("failures-body");
  if (!body) return;
  body.textContent = t("loading");

  let rows: FailedFile[];
  try {
    rows = await failedFiles(PAGE);
  } catch (e) {
    body.textContent = String(e);
    return;
  }

  body.textContent = "";

  const head = document.createElement("div");
  head.className = "fail-head";
  const title = document.createElement("h1");
  title.textContent = t("failuresTitle");
  const btnClose = document.createElement("button");
  btnClose.id = "failures-close";
  btnClose.type = "button";
  btnClose.className = "set-close";
  btnClose.setAttribute("aria-label", t("close"));
  btnClose.textContent = "✕";
  btnClose.addEventListener("click", close);
  head.append(title, btnClose);

  const hint = document.createElement("div");
  hint.className = "fail-hint";
  hint.textContent = t("failuresHint");

  const count = document.createElement("div");
  count.className = "fail-count";
  // 只在真的撞到后端上限时才提示截断，否则 3 个失败也会显示"只列出前 500 条"。
  count.textContent =
    rows.length === 0
      ? ""
      : rows.length >= PAGE
        ? `${t("failuresCount", { n: rows.length })} · ${t("failuresTruncated", { n: PAGE })}`
        : t("failuresCount", { n: rows.length });

  body.append(head, hint, count);

  if (rows.length === 0) {
    const empty = document.createElement("div");
    empty.className = "fail-empty";
    empty.textContent = t("failuresEmpty");
    body.appendChild(empty);
    return;
  }
  for (const f of rows) body.appendChild(row(f));
}
