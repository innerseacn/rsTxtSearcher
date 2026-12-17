import { invoke } from "@tauri-apps/api/core";
import { ask, open as pickDirectory } from "@tauri-apps/plugin-dialog";
import {
  autostartGet,
  autostartSet,
  platform,
  configGet,
  hotkeyCheck,
  type HotkeyCheckStatus,
  dataDir,
  clearPointerPrevious,
  pointerStatus,
  relocateStorage,
  restartApp,
  revealDir,
  scanNow,
  pluginList,
  serviceStatus,
  type Config,
} from "./ipc";
import { applyStaticText, setLang, t, type TKey } from "./i18n";
import { savedTipKey, type ConsequencePlan } from "./config-transition";

const IV_KEYS: Record<string, TKey> = {
  "30min": "iv30m",
  "1h": "iv1h",
  "2h": "iv2h",
  "4h": "iv4h",
  daily: "ivDaily",
};

// #169: saveForm re-enters openSettings after every save, so a window-capture
// keydown listener added per form would stack. Keep one detach handle and drop
// the previous form's listener at the start of the next open.
let detachHotkeyKeydown: (() => void) | null = null;

// #170: 全局热键前置冲突检测（advisory）。唯一写入口 setHotkeyValue 与 #hk-in
// 的 blur / Enter 都汇到这里：按 status 走 i18n 出提示，绝不阻断保存（apply 兜底）。
// seq 防止慢 IPC 的旧结果覆盖用户后来输入的新值。
let hotkeyCheckSeq = 0;
const HOTKEY_CHECK_KEY: Record<HotkeyCheckStatus, TKey> = {
  ok: "hotkeyCheckOk",
  invalid: "hotkeyCheckInvalid",
  occupied: "hotkeyCheckOccupied",
  reserved: "hotkeyCheckReserved",
  unverified: "hotkeyCheckUnverified",
};
function runHotkeyCheck(value: string): void {
  // 设置页未开（无 #hk-check）就不发 IPC，避免无谓的试注册。
  if (!document.getElementById("hk-check")) return;
  const seq = ++hotkeyCheckSeq;
  const render = (status: HotkeyCheckStatus, detail?: string): void => {
    // 表单已关 / 期间又有更新的检测发出 → 丢弃这条过期结果。
    const el = document.getElementById("hk-check") as HTMLElement | null;
    if (!el || seq !== hotkeyCheckSeq) return;
    el.textContent = t(HOTKEY_CHECK_KEY[status]);
    el.className = `set-hint hk-check ${status}`;
    el.title = detail ?? ""; // 后端原始原因，仅悬停可见供排查
    el.hidden = false;
  };
  void hotkeyCheck(value)
    .then((outcome) => render(outcome.status, outcome.detail))
    .catch(() => render("unverified"));
}

/** #169: the single write entry point for the hotkey input. Recording results,
 *  the Clear button and any programmatic backfill write #hk-in only through
 *  here — #170 (W3, pre-save conflict detection) hooks its pre-check onto this
 *  seam. A bubbling `input` event drives the layout's input/change listener so
 *  a programmatic write still lights up the save button (markDirty only hears
 *  DOM input/change, not a raw value assignment). */
export function setHotkeyValue(next: string): void {
  const input = document.getElementById("hk-in") as HTMLInputElement | null;
  if (!input) return;
  input.value = next;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  runHotkeyCheck(next); // #170 唯一写入口挂一次预检（录制结果 / 清除）
}

function section(
  titleKey: TKey,
  id: string,
  registry: Record<string, () => void>,
): { sec: HTMLElement; inner: HTMLElement; h2: HTMLElement } {
  const sec = document.createElement("div");
  sec.className = "set-section";
  sec.id = id;
  const h2 = document.createElement("h2");
  h2.textContent = t(titleKey);
  // #88: every section collapses with the #57 exclude pattern — chevron,
  // role=button, aria-expanded, Enter/Space, default collapsed on every open.
  // Collapsed or not, the content stays in the DOM (hidden), so the global
  // buildNext() save path reads values unchanged (no draft, no localStorage:
  // #57 grilling Q2/Q6, kept in #88).
  h2.classList.add("set-collapsible");
  h2.setAttribute("role", "button");
  h2.setAttribute("aria-expanded", "false");
  h2.tabIndex = 0;
  const chevron = document.createElement("span");
  chevron.className = "set-chevron";
  chevron.setAttribute("aria-hidden", "true");
  h2.appendChild(chevron);
  const inner = document.createElement("div");
  inner.className = "set-inner";
  inner.hidden = true;
  const setOpen = (open: boolean): void => {
    h2.setAttribute("aria-expanded", String(open));
    inner.hidden = !open;
    // offsets shift on toggle without a scroll event — tell the TOC scrollspy
    // (#88) so the highlight never lags a collapse/expand
    sec.dispatchEvent(new CustomEvent("setsec-toggle", { bubbles: true }));
  };
  h2.addEventListener("click", () => setOpen(h2.getAttribute("aria-expanded") !== "true"));
  h2.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      setOpen(h2.getAttribute("aria-expanded") !== "true");
    }
  });
  sec.append(h2, inner);
  registry[id] = () => setOpen(true);
  return { sec, inner, h2 };
}

function rowLabel(key: TKey): HTMLLabelElement {
  const lbl = document.createElement("label");
  lbl.className = "lbl";
  lbl.textContent = t(key);
  return lbl;
}

function select(options: [string, string][], value: string): HTMLSelectElement {
  const sel = document.createElement("select");
  sel.className = "set-select";
  for (const [val, text] of options) {
    const o = document.createElement("option");
    o.value = val;
    o.textContent = text;
    if (val === value) o.selected = true;
    sel.appendChild(o);
  }
  return sel;
}

function textarea(value: string[]): HTMLTextAreaElement {
  const ta = document.createElement("textarea");
  ta.className = "set-textarea";
  ta.value = value.join("\n");
  return ta;
}

function splitLines(v: string): string[] {
  return v
    .split("\n")
    .map((x) => x.trim())
    .filter((x) => x.length > 0);
}

/** #250: per-root toggle styling for the settings drawer. The ticket's file
 *  boundary deliberately excludes `styles.css`, so the rules live here, scoped
 *  under `#roots-list` (the preview toolbar already has its own `.switch`).
 *  Track 36×20 / knob 14 / accent solid when on, no extra check or lock icon —
 *  exactly the ruled prototype block 4. */
function ensureLocalToggleStyles(): void {
  if (document.getElementById("rstxt-local-toggle-style")) return;
  const style = document.createElement("style");
  style.id = "rstxt-local-toggle-style";
  style.textContent = `
#roots-list .local-toggle-label {
  color: var(--muted); font-size: var(--fs-sm); white-space: nowrap;
}
#roots-list button.set-toggle {
  position: relative; display: inline-flex; flex: none;
  width: 36px; height: 20px; padding: 0;
  border: 1px solid var(--border); border-radius: 10px;
  background: var(--input); cursor: pointer;
}
#roots-list button.set-toggle::after {
  content: ""; position: absolute; left: 2px; top: 2px;
  width: 14px; height: 14px; border-radius: 50%;
  background: var(--muted);
  transition: left 120ms ease, background 120ms ease;
}
#roots-list button.set-toggle[aria-checked="true"] {
  background: var(--accent); border-color: var(--accent);
}
#roots-list button.set-toggle[aria-checked="true"]::after {
  left: 18px; background: #fff;
}
`;
  document.head.appendChild(style);
}

async function loadStatus(span: HTMLElement): Promise<void> {
  try {
    const st = await serviceStatus();
    const key = ("state" + st.state.charAt(0).toUpperCase() + st.state.slice(1)) as TKey;
    span.textContent = t(key);
  } catch {
    span.textContent = t("statusUnknown");
  }
}

export function refreshSettingsStatus(): void {
  const span = document.getElementById("set-status");
  if (span) void loadStatus(span);
}

/** Display-only key for a scan root: fold separators / `.`, and case on
 *  Windows, so a stored local root that was merely respelled still lights its
 *  toggle. This is a presentation affordance, *not* the consequence root rule
 *  — that is `rootset::same` on the backend, and its decision (whether to
 *  raise the restart notice) now arrives in the executed plan. */
function localRootKey(path: string, os: string): string {
  const win = os === "windows";
  const absolute = win
    ? /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\")
    : path.startsWith("/");
  const pieces = path.split(win ? /[\\/]+/ : /\/+/).filter((s) => s !== "");
  const parts: string[] = [];
  pieces.forEach((piece, i) => {
    if (piece === ".") {
      if (!absolute && i === 0) parts.push(".");
      return;
    }
    parts.push(win ? piece.toLowerCase() : piece);
  });
  return (absolute ? "/" : "") + parts.join("/");
}

export async function openSettings(
  onSaved: () => void,
  opts?: { saved?: boolean; plan?: ConsequencePlan },
): Promise<void> {
  // #169: a save re-enters openSettings; drop the previous form's capture
  // listener before any await so it can never stack or keep swallowing keys.
  detachHotkeyKeydown?.();
  detachHotkeyKeydown = null;
  const body = document.getElementById("settings-body");
  if (!body) return;
  body.textContent = t("loading");
  let cfg: Config;
  try {
    cfg = await configGet();
  } catch (e) {
    body.textContent = String(e);
    return;
  }
  body.textContent = "";

  // 票 #122: 平台一次取回，既供开机自启显隐，也供 #250 就地根的拼写比较。
  // 取不到时回落为空串 = 按不区分大小写之外的严格比较处理，绝不因拿不到
  // 平台把开关藏掉。
  const os = await platform().catch(() => "");

  const head = document.createElement("div");
  head.className = "set-head";
  const h1 = document.createElement("h1");
  h1.textContent = t("settingsTitle");
  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "set-close";
  closeBtn.textContent = "✕";
  closeBtn.title = t("closeBtn");
  closeBtn.addEventListener("click", () => document.getElementById("nav-settings")?.click());
  head.append(h1, closeBtn);
  body.appendChild(head);

  // ---- two-column layout (#56): fixed side (save + TOC), scrolling main ----
  const layout = document.createElement("div");
  layout.className = "set-layout";
  const side = document.createElement("div");
  side.className = "set-side";
  const main = document.createElement("div");
  main.className = "set-main";
  const saveBar = document.createElement("div");
  saveBar.id = "set-savebar";
  const saveBtn = document.createElement("button");
  saveBtn.type = "button";
  saveBtn.className = "set-btn primary";
  saveBtn.textContent = t("saveSettings");
  const savedSpan = document.createElement("span");
  savedSpan.id = "set-saved";
  // #250: a save that switched libraries must keep the restart notice across
  // the post-save form rebuild — a plain 「已保存」 would hide the one action
  // that makes the switch take effect.
  if (opts?.saved) savedSpan.textContent = t(savedTipKey(opts.plan));
  const errSpan = document.createElement("span");
  errSpan.id = "set-err";
  saveBar.append(saveBtn, savedSpan, errSpan);
  const toc = document.createElement("nav");
  toc.className = "set-toc";
  toc.setAttribute("aria-label", t("settingsTitle"));
  side.append(saveBar, toc);
  layout.append(side, main);
  body.appendChild(layout);

  // #88: section() registers an expand-target per id; TOC clicks run it first
  const expanders: Record<string, () => void> = {};

  // ---- roots ----
  const { sec: secRoots, inner: innerRoots } = section("secRoots", "sec-roots", expanders);
  ensureLocalToggleStyles();
  const roots = [...cfg.include_roots];
  // #250: the toggles are the single source of truth for the list sent back.
  // A stored local root that is not (any longer) a scan root cannot be
  // represented by a toggle, so drop it instead of silently persisting an
  // invalid subset on save.
  const localRoots = new Set(
    cfg.local_index_roots.filter((r) =>
      roots.some((root) => localRootKey(root, os) === localRootKey(r, os)),
    ),
  );
  const list = document.createElement("ul");
  list.id = "roots-list";
  const hint = document.createElement("div");
  hint.className = "set-hint";
  hint.textContent = t("rootsHint");
  const localHint = document.createElement("div");
  localHint.className = "set-hint";
  localHint.textContent = t("localIndexHint");
  const renderRoots = (): void => {
    list.textContent = "";
    if (roots.length === 0) {
      const li = document.createElement("li");
      li.className = "set-hint";
      li.textContent = t("noRoots");
      list.appendChild(li);
      return;
    }
    roots.forEach((r, i) => {
      const li = document.createElement("li");
      const span = document.createElement("span");
      span.className = "root-path";
      span.textContent = r;
      span.title = r;
      const toggleLbl = document.createElement("span");
      toggleLbl.className = "local-toggle-label";
      toggleLbl.textContent = t("localIndexToggle");
      const toggle = document.createElement("button");
      toggle.type = "button";
      toggle.className = "set-toggle";
      toggle.setAttribute("role", "switch");
      toggle.setAttribute("aria-label", t("localIndexToggle"));
      toggle.title = t("localIndexToggle");
      const syncToggle = (): void => {
        toggle.setAttribute("aria-checked", String(localRoots.has(r)));
      };
      syncToggle();
      // #250: every switch is an explicit library swap + rebuild, not a
      // one-way lock. Confirm spells out the asymmetric data handling, and
      // both directions carry the restart notice.
      toggle.addEventListener("click", () => {
        const next = !localRoots.has(r);
        void (async () => {
          const ok = await ask(t(next ? "localIndexConfirmOn" : "localIndexConfirmOff"), {
            title: t("localIndexConfirmTitle"),
            kind: "warning",
            okLabel: t("confirmBtn"),
            cancelLabel: t("cancelBtn"),
          });
          if (!ok) return;
          if (next) localRoots.add(r);
          else localRoots.delete(r);
          syncToggle();
          markDirty();
        })();
      });
      const rm = document.createElement("button");
      rm.type = "button";
      rm.className = "set-btn small";
      rm.textContent = t("removeRoot");
      rm.addEventListener("click", () => {
        roots.splice(i, 1);
        localRoots.delete(r); // a removed root must not survive as a local root
        renderRoots();
        markDirty();
      });
      li.append(span, toggleLbl, toggle, rm);
      list.appendChild(li);
    });
  };
  renderRoots();
  const addBtn = document.createElement("button");
  addBtn.type = "button";
  addBtn.className = "set-btn";
  addBtn.textContent = t("addRoot");
  addBtn.addEventListener("click", () => {
    void (async () => {
      const picked = await pickDirectory({ directory: true, multiple: false });
      if (typeof picked === "string" && !roots.includes(picked)) {
        roots.push(picked);
        renderRoots();
        markDirty();
      }
    })();
  });
  innerRoots.append(list, addBtn, hint, localHint);
  main.appendChild(secRoots);

  // ---- excludes ----
  // 票 #57: only the two textareas (with their labels) collapse into .set-inner;
  // skip_hidden stays on the section's first level (#34 discoverability).
  // Collapsed or not, both textareas stay in the DOM — the global buildNext()
  // save path reads their values unchanged (no draft state, no persistence:
  // grilling Q2/Q6 — every settings open starts collapsed, no localStorage).
  const { sec: secEx, inner: innerEx } = section("secExclude", "sec-exclude", expanders);
  const exDirs = textarea(cfg.exclude_dirs);
  const lblDirs = rowLabel("excludeDirsLabel");
  lblDirs.htmlFor = "ex-dirs";
  exDirs.id = "ex-dirs";
  const exPat = textarea(cfg.exclude_patterns);
  const lblPat = rowLabel("excludePatternsLabel");
  lblPat.htmlFor = "ex-pat";
  exPat.id = "ex-pat";
  const skipRow = document.createElement("div");
  skipRow.className = "set-row";
  const skipChk = document.createElement("input");
  skipChk.type = "checkbox";
  skipChk.id = "skip-hidden";
  skipChk.checked = cfg.skip_hidden;
  const skipLbl = rowLabel("labelSkipHidden");
  skipLbl.htmlFor = "skip-hidden";
  skipRow.append(skipChk, skipLbl);
  innerEx.append(lblDirs, exDirs, lblPat, exPat);
  secEx.appendChild(skipRow); // Q1: skip_hidden stays at the section's first level
  main.appendChild(secEx);

  // ---- storage ----
  const { sec: secSt, inner: innerSt } = section("secStorage", "sec-storage", expanders);
  const dirRow = document.createElement("div");
  dirRow.className = "set-row";
  const dirSpan = document.createElement("span");
  dirSpan.className = "root-path";
  dirSpan.textContent = t("loading");
  void dataDir()
    .then((d) => {
      dirSpan.textContent = d;
      dirSpan.title = d;
    })
    .catch(() => (dirSpan.textContent = "?"));
  const openDirBtn = document.createElement("button");
  openDirBtn.type = "button";
  openDirBtn.className = "set-btn";
  openDirBtn.textContent = t("openStorage");
  openDirBtn.addEventListener("click", () => {
    void dataDir()
      .then((d) => revealDir(d))
      .catch(() => undefined);
  });
  const changeBtn = document.createElement("button");
  changeBtn.type = "button";
  changeBtn.className = "set-btn";
  changeBtn.textContent = t("changeStorage");
  const relocMsg = document.createElement("div");
  relocMsg.className = "set-hint";
  relocMsg.textContent = t("storageRelocHint");
  dirRow.append(dirSpan, openDirBtn, changeBtn);
  innerSt.append(dirRow, relocMsg);
  // ---- old data dir / pointer residue (票 #52, #50 decision a) ----
  // Two concepts, deliberately two rows (GLOSSARY.md "旧目录清理"): the old
  // data dir is the abandoned home (its index is garbage), while pointer
  // `previous` is ADR-0002's fallback slot (a lifeline). Merge them and users
  // delete the straw they may need; hide the pointer and it becomes state
  // nobody can explain. So: the old-dir row appears only while `previous` is
  // reachable, the residue row only once it is not.
  //
  // Reveal only — the app has no code path that deletes a user directory, and
  // nothing here computes a size. Judging what may disappear from a directory
  // the app never validated belongs to the user, in the Finder.
  const residueMsg = document.createElement("div");
  residueMsg.className = "set-hint";
  innerSt.insertBefore(residueMsg, relocMsg);
  void pointerStatus()
    .then((st) => {
      if (!st.previous) return; // no pointer yet, or unreadable → neither row
      const oldPath = st.previous;
      const row = document.createElement("div");
      row.className = "set-row";
      const lbl = rowLabel(
        st.previous_reachable ? "labelOldDataDir" : "labelPointerResidue",
      );
      const pathSpan = document.createElement("span");
      pathSpan.className = "root-path";
      pathSpan.textContent = oldPath;
      pathSpan.title = oldPath;

      if (st.previous_reachable) {
        const revealBtn = document.createElement("button");
        revealBtn.type = "button";
        revealBtn.className = "set-btn";
        revealBtn.textContent = t("revealOldDir");
        revealBtn.addEventListener("click", () => {
          void revealDir(oldPath).catch(() => {
            residueMsg.textContent = t("revealFailed") + oldPath;
          });
        });
        row.append(lbl, pathSpan, revealBtn);
      } else {
        const clearBtn = document.createElement("button");
        clearBtn.type = "button";
        clearBtn.className = "set-btn";
        clearBtn.textContent = t("clearPointer");
        clearBtn.addEventListener("click", () => {
          void (async () => {
            // Plain info confirm, not a warning: this forgets one slot that is
            // already dead, deletes nothing, and needs no restart (pointers
            // are read once at startup, so the next start reads the new value).
            const ok = await ask(t("clearPointerConfirm"), {
              title: t("clearPointerConfirmTitle"),
              kind: "info",
              okLabel: t("clearPointer"),
              cancelLabel: t("cancelBtn"),
            });
            if (!ok) return;
            try {
              await clearPointerPrevious();
              row.remove();
              residueMsg.textContent = t("clearPointerDone");
            } catch (e) {
              residueMsg.textContent = t("clearPointerFailed") + String(e);
            }
          })();
        });
        row.append(lbl, pathSpan, clearBtn);
      }
      innerSt.insertBefore(row, relocMsg);
    })
    .catch(() => undefined);
  main.appendChild(secSt);

  // ---- appearance ----
  const { sec: secAp, inner: innerAp } = section("secAppearance", "sec-appearance", expanders);
  const themeRow = document.createElement("div");
  themeRow.className = "set-row";
  const themeLbl = rowLabel("labelTheme");
  themeLbl.htmlFor = "theme-sel";
  const themeSel = select(
    [
      ["system", t("themeSystem")],
      ["light", t("themeLight")],
      ["dark", t("themeDark")],
    ],
    cfg.theme,
  );
  themeSel.id = "theme-sel";
  themeRow.append(themeLbl, themeSel);
  const langRow = document.createElement("div");
  langRow.className = "set-row";
  const langLbl = rowLabel("labelLanguage");
  langLbl.htmlFor = "lang-sel";
  const langSel = select(
    [
      ["zh", "中文"],
      ["en", "English"],
    ],
    cfg.language,
  );
  langSel.id = "lang-sel";
  langRow.append(langLbl, langSel);
  const hkRow = document.createElement("div");
  hkRow.className = "set-row";
  const hkLbl = rowLabel("labelHotkey");
  hkLbl.htmlFor = "hk-in";
  // 票 #115 / #169: 全局热键 —— 文本框仍可编辑可粘贴，新增「录制 / 清除」
  // 两个入口；空串 = 禁用。冲突 / 非法组合在保存时经 config_set
  // （内部 hotkey::apply）报错，不会静默失败。
  const HK_PLACEHOLDER = "CommandOrControl+Shift+Space";
  const hkIn = document.createElement("input");
  hkIn.className = "set-input";
  hkIn.id = "hk-in";
  hkIn.type = "text";
  hkIn.autocomplete = "off";
  hkIn.spellcheck = false;
  hkIn.placeholder = HK_PLACEHOLDER;
  // 初值回填是表单初始化（此刻 dirty 监听未挂、#hk-in 尚未入 DOM），刻意
  // 不走 setHotkeyValue；录制结果 / 清除 / #170 预检才经那个唯一写入口。
  hkIn.value = cfg.hotkey;
  const recordBtn = document.createElement("button");
  recordBtn.type = "button";
  recordBtn.className = "set-btn small";
  recordBtn.textContent = t("hotkeyRecord");
  const clearBtn = document.createElement("button");
  clearBtn.type = "button";
  clearBtn.className = "set-btn small";
  clearBtn.textContent = t("hotkeyClear");
  hkRow.append(hkLbl, hkIn, recordBtn, clearBtn);
  // 录制态提示：录制中显示「按下组合键…」，非法组合显示行内提示。
  const hkMsg = document.createElement("div");
  hkMsg.className = "set-hint hk-status";
  hkMsg.hidden = true;
  // #170 预检提示（独立于录制态 hkMsg）：录制完成 / 清除 / blur / Enter 后
  // 按后端 status 显示提示，advisory，不阻断保存（hotkey::apply 兜底）。
  const hkCheck = document.createElement("div");
  hkCheck.id = "hk-check";
  hkCheck.className = "set-hint hk-check";
  hkCheck.hidden = true;
  const hkHint = document.createElement("div");
  hkHint.className = "set-hint";
  hkHint.textContent = t("hotkeyHint");
  innerAp.append(themeRow, langRow, hkRow, hkMsg, hkCheck, hkHint);
  main.appendChild(secAp);

  // #170：手动编辑的 #hk-in 在 blur / Enter 各触发一次预检；不做每次 input
  // 调用（每次按键一次 IPC + 一次 RegisterHotKey 太重）。
  hkIn.addEventListener("blur", () => runHotkeyCheck(hkIn.value));
  hkIn.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      runHotkeyCheck(hkIn.value);
    }
  });

  // ---- #169 按键录制 ----
  // accelerator token 就是 W3C KeyboardEvent.code 的名字（大小写不敏感，
  // 见 vendor/global-hotkey/src/hotkey.rs::parse_key）：e.code 直接作主键，
  // 不手写映射表、不用 e.key（受输入法与 Shift 影响）。修饰键固定顺序
  // Command,Control,Alt,Shift —— hotkey::apply 用字符串比较去重，串须稳定。
  const MODIFIER_CODES = new Set([
    "ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight",
    "AltLeft", "AltRight", "MetaLeft", "MetaRight",
  ]);
  // 无修饰键也合法的主键：F1–F24 / 小键盘 / 媒体键（票 #163 定案第 4 条）。
  const isStandaloneMainKey = (code: string): boolean =>
    /^F([1-9]|1[0-9]|2[0-4])$/.test(code) ||
    code.startsWith("Numpad") ||
    /^(Media|AudioVolume)/.test(code);

  let recording = false;
  const finishRecording = (invalidHint?: string): void => {
    recording = false;
    hkIn.classList.remove("recording");
    hkIn.placeholder = HK_PLACEHOLDER;
    recordBtn.classList.remove("recording");
    recordBtn.textContent = t("hotkeyRecord");
    if (invalidHint) {
      hkMsg.textContent = invalidHint;
      hkMsg.classList.remove("recording");
      hkMsg.classList.add("invalid");
      hkMsg.hidden = false;
    } else {
      hkMsg.hidden = true;
      hkMsg.textContent = "";
      hkMsg.classList.remove("recording", "invalid");
    }
  };
  const startRecording = (): void => {
    if (recording) return;
    recording = true;
    hkIn.classList.add("recording");
    hkIn.placeholder = t("hotkeyRecording");
    hkMsg.textContent = t("hotkeyRecording");
    hkMsg.classList.remove("invalid");
    hkMsg.classList.add("recording");
    hkMsg.hidden = false;
    recordBtn.classList.add("recording");
    recordBtn.textContent = t("cancelBtn");
    hkIn.focus();
  };
  const onRecordKeydown = (e: KeyboardEvent): void => {
    if (!recording) return;
    // window capture + stopPropagation 压住 main.ts 的 4 个 document 级 Esc
    // handler 与 F3 预览导航；preventDefault 阻止字符落进输入框。
    e.preventDefault();
    e.stopPropagation();
    if (e.code === "Escape" || e.key === "Escape") {
      finishRecording(); // Esc 只取消录制，设置页保持打开
      return;
    }
    // 修饰键本身是组合的一部分，等真正的主键 keydown 再一次性收尾。
    if (MODIFIER_CODES.has(e.code) || !e.code || e.code === "Unidentified") return;
    const mods: string[] = [];
    if (e.metaKey) mods.push("Command");
    if (e.ctrlKey) mods.push("Control");
    if (e.altKey) mods.push("Alt");
    if (e.shiftKey) mods.push("Shift");
    const hasNonShiftMod = e.metaKey || e.ctrlKey || e.altKey;
    if (!hasNonShiftMod && !isStandaloneMainKey(e.code)) {
      finishRecording(t("hotkeyInvalid")); // 裸字母等：行内提示、不写入
      return;
    }
    setHotkeyValue([...mods, e.code].join("+")); // 唯一写入口
    finishRecording();
  };
  window.addEventListener("keydown", onRecordKeydown, true);
  detachHotkeyKeydown = () => window.removeEventListener("keydown", onRecordKeydown, true);
  recordBtn.addEventListener("click", () => {
    if (recording) finishRecording();
    else startRecording();
  });
  clearBtn.addEventListener("click", () => {
    if (recording) finishRecording();
    setHotkeyValue(""); // 空串 = 禁用（config.rs 显式空串语义，不回退默认）
  });

  // ---- service ----
  const { sec: secSvc, inner: innerSvc } = section("secService", "sec-service", expanders);
  // #99: watcher on/off — applied in place on save (no service restart), so
  // the scan interval below stays the periodic-scan knob, independent of this.
  const watchRow = document.createElement("div");
  watchRow.className = "set-row";
  const watchChk = document.createElement("input");
  watchChk.type = "checkbox";
  watchChk.id = "watch-enabled";
  watchChk.checked = cfg.watch_enabled;
  const watchLbl = rowLabel("labelWatchEnabled");
  watchLbl.htmlFor = "watch-enabled";
  watchRow.append(watchChk, watchLbl);
  // #171: 扫描间隔并入本分区（原独立分区已删）；两个扫描节奏相邻，
  // watchHint 置于两行之后，一句同时解释实时监控与周期补扫。
  const ivRow = document.createElement("div");
  ivRow.className = "set-row";
  const ivLbl = rowLabel("secInterval");
  ivLbl.htmlFor = "iv-sel";
  const ivSel = select(
    Object.entries(IV_KEYS).map(([v, k]) => [v, t(k)] as [string, string]),
    cfg.scan_interval,
  );
  ivSel.id = "iv-sel";
  ivRow.append(ivLbl, ivSel);
  const watchHint = document.createElement("div");
  watchHint.className = "set-hint";
  watchHint.textContent = t("watchHint");
  // 票 #123: 资源管理器右键「在此搜索」开关（服务分区，新 DOM id，既有 ~25 个
  // id 一个不改）。值随 config_set 的 apply-then-save 写入注册表；切语言保存时
  // 后端按新语言重写菜单文案。
  const ctxRow = document.createElement("div");
  ctxRow.className = "set-row";
  const ctxChk = document.createElement("input");
  ctxChk.type = "checkbox";
  ctxChk.id = "context-menu-enabled";
  ctxChk.checked = cfg.context_menu;
  const ctxLbl = rowLabel("labelContextMenu");
  ctxLbl.htmlFor = "context-menu-enabled";
  ctxRow.append(ctxChk, ctxLbl);
  const ctxHint = document.createElement("div");
  ctxHint.className = "set-hint";
  ctxHint.textContent = t("contextMenuHint");
  // #319: first-party plugins are auto-discovered but default off. The
  // settings page owns the enable switch and the manifest-declared options;
  // the host never interprets option values.
  const pluginRows: {
    id: string;
    enabled: HTMLInputElement;
    values: Map<string, HTMLInputElement>;
  }[] = [];
  void pluginList()
    .then((plugins) => {
      const hint = document.createElement("div");
      hint.className = "set-hint";
      hint.textContent = t("pluginsHint");
      innerSvc.appendChild(hint);
      if (plugins.length === 0) {
        const none = document.createElement("div");
        none.className = "set-hint";
        none.textContent = t("pluginsNone");
        innerSvc.appendChild(none);
        return;
      }
      for (const p of plugins) {
        const card = document.createElement("div");
        card.className = "set-row";
        const chk = document.createElement("input");
        chk.type = "checkbox";
        chk.id = "plugin-" + p.id + "-enabled";
        chk.checked = p.enabled;
        const lbl = document.createElement("label");
        lbl.htmlFor = chk.id;
        lbl.textContent = p.id + " v" + p.version;
        card.append(chk, lbl);
        innerSvc.appendChild(card);
        const vals = new Map<string, HTMLInputElement>();
        for (const decl of p.options) {
          const row = document.createElement("div");
          row.className = "set-row";
          const input = document.createElement("input");
          input.type =
            decl.kind === "bool" || decl.kind === "boolean"
              ? "checkbox"
              : decl.kind === "number" || decl.kind === "int" || decl.kind === "float"
                ? "number"
                : "text";
          input.id = "plugin-" + p.id + "-" + decl.key;
          if (input.type === "checkbox") {
            input.checked = (p.values[decl.key] ?? decl.default ?? "false") === "true";
          } else {
            input.value = p.values[decl.key] ?? decl.default ?? "";
          }
          const lab = document.createElement("label");
          lab.htmlFor = input.id;
          lab.textContent = decl.key;
          row.append(lab, input);
          innerSvc.appendChild(row);
          vals.set(decl.key, input);
        }
        pluginRows.push({ id: p.id, enabled: chk, values: vals });
      }
    })
    .catch(() => {
      // Discovery failure must not disable the rest of the settings form.
    });
  const svcRow = document.createElement("div");
  svcRow.className = "set-row";
  const statusSpan = document.createElement("span");
  statusSpan.id = "set-status";
  svcRow.appendChild(statusSpan);
  const scanBtn = document.createElement("button");
  scanBtn.type = "button";
  scanBtn.className = "set-btn";
  scanBtn.textContent = t("scanNowBtn");
  scanBtn.addEventListener("click", () => {
    void scanNow().then(() => loadStatus(statusSpan));
  });
  svcRow.appendChild(scanBtn);
  // 票 #115: 开机自启 —— 系统状态（不进 config.toml）：切换即时生效，随后读回
  // 系统真实状态（用户手改系统登录项也如实反映），失败时报错不静默。
  // 票 #122: Windows 自启已启用，开关照常出现；显隐依据改为后端 platform()
  // （std::env::consts::OS，异步取），替代不可靠的 navigator.userAgent 嗅探。
  // Windows 与 macOS 都提供自启 → 显示；其余平台（Linux 无 release，ADR-0006）
  // 隐藏。`os` 已在表单开头取回（#250 的拼写比较也用它）。
  const hideAutostart = os !== "" && os !== "windows" && os !== "macos";
  const autoRow = document.createElement("div");
  autoRow.className = "set-row";
  const autoChk = document.createElement("input");
  autoChk.type = "checkbox";
  autoChk.id = "autostart-enabled";
  const autoLbl = rowLabel("labelAutostart");
  autoLbl.htmlFor = "autostart-enabled";
  autoRow.append(autoChk, autoLbl);
  const autoHint = document.createElement("div");
  autoHint.className = "set-hint";
  autoHint.textContent = t("autostartHint");
  const autoErr = document.createElement("div");
  autoErr.className = "set-hint";
  autoErr.hidden = true;
  const applyAutostart = async (): Promise<void> => {
    autoErr.hidden = true;
    autoChk.disabled = true;
    try {
      await autostartSet(autoChk.checked);
      autoChk.checked = await autostartGet(); // 以系统读回的状态为准
    } catch (e) {
      autoErr.textContent = t("autostartFailed") + String(e);
      autoErr.hidden = false;
      autoChk.checked = !autoChk.checked;
    } finally {
      autoChk.disabled = false;
    }
  };
  autoChk.addEventListener("change", () => void applyAutostart());
  void autostartGet()
    .then((v) => {
      autoChk.checked = v;
    })
    .catch((e) => {
      autoErr.textContent = t("autostartFailed") + String(e);
      autoErr.hidden = false;
    });
  if (hideAutostart) {
    innerSvc.append(watchRow, ivRow, watchHint, ctxRow, ctxHint, svcRow);
  } else {
    innerSvc.append(watchRow, ivRow, watchHint, ctxRow, ctxHint, svcRow, autoRow, autoHint, autoErr);
  }
  main.appendChild(secSvc);
  void loadStatus(statusSpan);

  // ---- TOC + scrollspy (#56) ----
  const SEC_KEYS: [TKey, string][] = [
    ["secRoots", "sec-roots"],
    ["secExclude", "sec-exclude"],
    ["secStorage", "sec-storage"],
    ["secAppearance", "sec-appearance"],
    ["secService", "sec-service"],
  ];
  const tocBtns: HTMLButtonElement[] = [];
  const sectionEls: HTMLElement[] = [];
  let activeToc: HTMLButtonElement | null = null;
  const setActiveToc = (btn: HTMLButtonElement): void => {
    if (btn === activeToc) return;
    activeToc?.classList.remove("active");
    btn.classList.add("active");
    activeToc = btn;
  };
  SEC_KEYS.forEach(([key, id]) => {
    const sec = main.querySelector<HTMLElement>(`#${id}`);
    if (!sec) return;
    const item = document.createElement("button");
    item.type = "button";
    item.className = "set-toc-item";
    item.textContent = t(key);
    item.addEventListener("click", () => {
      // #88: expand the target first, then re-measure — expansion shifts the
      // offsets, so the offsetTop read must come after it
      expanders[id]?.();
      const top = sec.offsetTop;
      if (Math.abs(main.scrollTop - top) < 1) setActiveToc(item);
      else main.scrollTo({ top, behavior: "smooth" });
    });
    tocBtns.push(item);
    sectionEls.push(sec);
    toc.appendChild(item);
  });
  if (tocBtns[0]) setActiveToc(tocBtns[0]);
  const updateSpy = (): void => {
    let idx = 0;
    for (let i = 0; i < sectionEls.length; i++) {
      if (sectionEls[i].offsetTop <= main.scrollTop + 8) idx = i;
    }
    // Collapsed layout may fit the viewport without scrolling (#88): only honor
    // the bottom override when the column actually overflows, else the last
    // section would light up at scrollTop 0.
    if (
      main.scrollHeight - main.clientHeight > 2 &&
      main.scrollTop + main.clientHeight >= main.scrollHeight - 2
    )
      idx = sectionEls.length - 1;
    const btn = tocBtns[idx];
    if (btn) setActiveToc(btn);
  };
  main.addEventListener("scroll", updateSpy, { passive: true });
  // collapse/expand shifts offsets without a scroll event — re-evaluate now (#88)
  main.addEventListener("setsec-toggle", updateSpy);

  const buildNext = (): Config => ({
    include_roots: [...roots],
    // #250: always send the field — absence is a legacy fallback on the
    // backend, not the way this form asks for a clear. Unchecking every
    // toggle produces [] here and really clears the stored list.
    local_index_roots: [...localRoots],
    exclude_dirs: splitLines(exDirs.value),
    exclude_patterns: splitLines(exPat.value),
    skip_hidden: skipChk.checked,
    scan_interval: ivSel.value,
    watch_enabled: watchChk.checked,
    context_menu: ctxChk.checked,
    theme: themeSel.value as Config["theme"],
    language: langSel.value as Config["language"],
    hotkey: hkIn.value.trim(),
    // 票 #139: the wrap toggle lives in the preview toolbar, not this form —
    // carry the value loaded at open through untouched so saving here never
    // resets it.
    preview_wrap: cfg.preview_wrap,
    // #319: absent means "keep stored plugin settings"; an explicit map is a
    // real replacement, built only when discovery actually produced rows.
    ...(pluginRows.length > 0
      ? {
          plugins: Object.fromEntries(
            pluginRows.map((row) => [
              row.id,
              {
                enabled: row.enabled.checked,
                options: Object.fromEntries(
                  [...row.values].map(([k, input]) => [
                    k,
                    input.type === "checkbox" ? String(input.checked) : input.value,
                  ]),
                ),
              },
            ]),
          ),
        }
      : {}),
  });

  const initialJson = JSON.stringify(buildNext());
  const markDirty = (): void => {
    const dirty = JSON.stringify(buildNext()) !== initialJson;
    saveBtn.classList.toggle("dirty", dirty);
    if (dirty) savedSpan.textContent = "";
  };
  layout.addEventListener("input", markDirty);
  layout.addEventListener("change", markDirty);

  const applyUi = (next: Config): void => {
    // apply language/theme immediately, then rebuild with new strings
    setLang(next.language);
    if (next.theme !== "system") {
      document.documentElement.dataset.theme = next.theme;
    } else {
      delete document.documentElement.dataset.theme;
    }
    applyStaticText();
  };

  const saveForm = async (): Promise<ConsequencePlan> => {
    errSpan.textContent = "";
    savedSpan.textContent = "";
    const next = buildNext();
    // #304: config_set returns the exact plan the backend just executed —
    // ordered effects, wire names and ADR sources included. The notice comes
    // from that plan; this page no longer re-derives consequences from the
    // form (which could not see the on-disk baseline anyway).
    const plan = await invoke<ConsequencePlan>("config_set", { cfg: next });
    savedSpan.textContent = t(savedTipKey(plan));
    applyUi(next);
    onSaved();
    return plan;
  };

  saveBtn.addEventListener("click", () => {
    void (async () => {
      try {
        const plan = await saveForm();
        await openSettings(onSaved, { saved: true, plan });
      } catch (e) {
        errSpan.textContent = t("saveFailed") + String(e);
      }
    })();
  });

  // ---- change storage path (ADR-0002: preflight → copy → flip → restart) ----
  changeBtn.addEventListener("click", () => {
    void (async () => {
      relocMsg.textContent = t("storageRelocHint");
      try {
        const cur = await dataDir();
        const picked = await pickDirectory({
          directory: true,
          multiple: false,
          defaultPath: cur,
        });
        if (typeof picked !== "string" || picked.length === 0) return;
        const norm = (p: string): string => p.replace(/\/+$/, "");
        if (norm(picked) === norm(cur)) {
          relocMsg.textContent = t("relocNoop");
          return;
        }
        try {
          await saveForm(); // pending edits ride the config.toml copy
        } catch (e) {
          relocMsg.textContent = t("saveFailed") + String(e);
          return;
        }
        const outcome = await relocateStorage(picked);
        if (outcome === "already") {
          relocMsg.textContent = t("relocNoop");
          return;
        }
        const restart = await ask(t("relocConfirm"), {
          title: t("relocConfirmTitle"),
          kind: "warning",
          okLabel: t("relocRestartNow"),
          cancelLabel: t("relocRestartLater"),
        });
        if (restart) {
          await restartApp(); // never resolves; the process restarts in place
        } else {
          // config_path still points at the old dir — further saves would be lost
          relocMsg.textContent = t("relocDeferred");
          saveBtn.disabled = true;
          changeBtn.disabled = true;
        }
      } catch (e) {
        relocMsg.textContent = t("relocFailed") + String(e);
      }
    })();
  });
}
