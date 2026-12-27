
// ---- Setup instrumentation before app module loads ----
window.__perf = {
  arrivalTimes: [], lastArrivalAt: null, firstArrivalAt: null,
  domCommitAt: null, paintAt: null,
  appendDurations: [], longtasks: [], events: [], errors: [],
  seenArrival: -1,
  measureStart: 0,
};
window.addEventListener("error", (e) => window.__perf.errors.push(String(e.message || e)));
window.addEventListener("unhandledrejection", (e) => window.__perf.errors.push(String(e.reason)));
try {
  new PerformanceObserver((list) => {
    for (const e of list.getEntries()) {
      if (e.startTime < window.__perf.measureStart) return;
      window.__perf.longtasks.push({ duration: +e.duration.toFixed(2), startTime: +e.startTime.toFixed(2), name: e.name });
    }
  }).observe({ entryTypes: ["longtask"] });
} catch (e) { window.__perf.errors.push("longtask observer: " + e); }
try {
  new PerformanceObserver((list) => {
    for (const e of list.getEntries()) {
      if (e.startTime < window.__perf.measureStart) return;
      if (e.duration >= 16) window.__perf.events.push({ name: e.name, duration: +e.duration.toFixed(2), startTime: +e.startTime.toFixed(2) });
    }
  }).observe({ type: "event", durationThreshold: 16 });
} catch (e) { window.__perf.errors.push("event observer: " + e); }

window.__perf.markArrival = function () {
  const now = performance.now();
  window.__perf.lastArrivalAt = now;
  window.__perf.arrivalTimes.push(now);
  if (window.__perf.firstArrivalAt === null) window.__perf.firstArrivalAt = now;
};
window.__perf.take = function () {
  const p = window.__perf;
  return {
    longtasks: p.longtasks.splice(0), events: p.events.splice(0),
    appendDurations: p.appendDurations.splice(0), errors: p.errors.splice(0),
    arrivalCount: p.arrivalTimes.length, lastArrivalAt: p.lastArrivalAt,
    firstArrivalAt: p.firstArrivalAt, domCommitAt: p.domCommitAt, paintAt: p.paintAt,
  };
};
new MutationObserver((mutations) => {
  const p = window.__perf;
  const body = document.getElementById("preview-body");
  if (!body || !mutations.some((m) => body === m.target || body.contains(m.target))) return;
  const n = body.querySelectorAll(".pl, .pv-table tbody tr:not(.pv-vspacer)").length;
  if (n === 0) return;
  if (p.firstArrivalAt !== null && p.domCommitAt === null) {
    p.domCommitAt = performance.now();
    requestAnimationFrame(() => { if (p.paintAt === null) p.paintAt = performance.now(); });
  }
  if (p.lastArrivalAt !== null && p.lastArrivalAt !== p.seenArrival) {
    p.seenArrival = p.lastArrivalAt;
    p.appendDurations.push(+(performance.now() - p.lastArrivalAt).toFixed(2));
  }
}).observe(document.documentElement, { childList: true, subtree: true, characterData: true, attributes: true });

// ---- Deterministic in-browser datasets (no large fixture files committed) ----
// Pre-generated once at page boot, before any measured phase, so mock data
// generation never contaminates the frontend hot-path / long-task numbers.
const QS = new URLSearchParams(location.search);
const KIND = QS.get("kind") || "table";
const HIT = QS.get("hit") || "near";
const IPC_DELAY_MS = Number(QS.get("ipc") || "__IPC_DELAY__");

const TABLE_ROWS = 50000;
const TABLE_WINDOW = 500;
const TEXT_LINES = 60000;
const PREVIEW_CHUNK_BYTES = 256 * 1024;
const TERM = "报告";
const enc = new TextEncoder();

window.__perf.ready = false;
window.__perf.setupMs = 0;
const setupT0 = performance.now();
const tableData = [];
const textLines = [];
const textOffsets = [];
let textBytes = 0;
let textCache = null;
if (KIND === "table") {
  for (let r = 0; r < TABLE_ROWS; r++) {
    const id = String(r).padStart(6, "0");
    const hit = HIT === "far" ? (r === 49800 || (r > 100 && r % 4000 === 7)) : (r === 7 || r % 4000 === 7);
    tableData.push([
      "编号" + id,
      hit ? "季度工作报告 备忘 汇总 甲" : "普通内容 乙 " + (r % 97),
      "2026-01-" + String(1 + (r % 28)).padStart(2, "0"),
      String((r * 13) % 10000),
      "部门-" + (r % 12),
      "备注" + (r % 53) + " 状态" + (r % 5),
    ]);
  }
} else {
  for (let i = 0; i < TEXT_LINES; i++) {
    const id = String(i).padStart(6, "0");
    const hit = HIT === "far" ? (i === 59990 || (i > 100 && i % 4000 === 7)) : (i === 5 || i % 4000 === 7);
    const line = hit
      ? "第" + id + "行 季度工作报告 备忘 汇总 甲 归档编号 " + (i % 997) + " 校验 " + (i * 7 % 1000) + "\n"
      : "第" + id + "行 普通内容 乙 归档编号 " + (i % 997) + " 校验 " + (i * 7 % 1000) + "\n";
    textOffsets.push(textBytes);
    textBytes += enc.encode(line).length;
    textLines.push(line);
  }
  textCache = { lines: textLines, offsets: textOffsets, bytes: textBytes };
}
window.__perf.setupMs = +(performance.now() - setupT0).toFixed(2);
window.__perf.measureStart = performance.now();
window.__perf.longtasks.length = 0;
window.__perf.events.length = 0;
window.__perf.errors.length = 0;
window.__perf.ready = true;

function tableWindow(offset) {
  const start = Math.max(0, Math.min(TABLE_ROWS, offset || 0));
  return tableData.slice(start, Math.min(TABLE_ROWS, start + TABLE_WINDOW));
}
function textChunk(offset) {
  const c = textCache;
  const startByte = Math.max(0, Math.min(c.bytes, offset || 0));
  let first = 0;
  while (first + 1 < c.offsets.length && c.offsets[first + 1] <= startByte) first++;
  let last = first;
  let size = 0;
  while (last < c.lines.length && (last === first || size + enc.encode(c.lines[last]).length <= PREVIEW_CHUNK_BYTES)) {
    size += enc.encode(c.lines[last]).length;
    last++;
  }
  const text = c.lines.slice(first, last).join("");
  const nextOffset = last < c.lines.length ? c.offsets[last] : null;
  return { text, next_offset: nextOffset, eof: nextOffset === null, total_bytes: c.bytes };
}

const DEFAULT_CONFIG = {
  include_roots: ["/benchmark"], local_index_roots: [], exclude_dirs: [], exclude_patterns: [],
  skip_hidden: true, scan_interval: "300", watch_enabled: true, theme: "light", language: "zh",
  hotkey: "", preview_wrap: false, preview_panel_default_open: false, context_menu: false,
};
const HIT_PATH = KIND === "table" ? "/benchmark/50k-rows.xlsx" : "/benchmark/large-text.txt";
const HIT_EXT = KIND === "table" ? "xlsx" : "txt";
const SEARCH_HIT = {
  path: HIT_PATH, name: HIT_PATH.split("/").pop(), ext: HIT_EXT, category: KIND === "table" ? "sheet" : "text",
  mtime: 1760000000, size: KIND === "table" ? 12 * 1024 * 1024 : 5 * 1024 * 1024, ext_group: KIND === "table" ? "sheet" : "document",
};

let cbSeq = 0;
window.__TAURI_INTERNALS__ = {
  transformCallback(cb, once) {
    const id = ++cbSeq;
    return id;
  },
  unregisterCallback(id) {},
  convertFileSrc(p) { return p; },
  async invoke(cmd, args) {
    let out;
    switch (cmd) {
      case "config_get": out = { ...DEFAULT_CONFIG }; break;
      case "ping": out = "pong"; break;
      case "plugin:event|listen": out = ++cbSeq; break;
      case "plugin:event|unlisten": out = null; break;
      case "pending_launch": out = null; break;
      case "service_status":
        out = { state: "watching", progress: null, failed_total: 0, unsupported_total: 0, unsupported_exts: 0 };
        break;
      case "search": out = { hits: [SEARCH_HIT], total: 1, truncated: false, total_is_lower_bound: false, elapsed_ms: 1, terms: [TERM] }; break;
      case "explain": out = [{ kind: "term", text: TERM, field: "all" }]; break;
      case "preview_table": {
        const rows = tableWindow(args && args.offset);
        const next = (args && args.offset || 0) + rows.length;
        out = { rows, next_offset: next < TABLE_ROWS ? next : undefined, eof: next >= TABLE_ROWS, source: "extract", total_rows: TABLE_ROWS };
        break;
      }
      case "preview": out = textChunk(args && args.offset || 0); out.source = "disk"; break;
      case "platform": out = "linux"; break;
      case "autostart_get": out = false; break;
      case "hotkey_check": out = { status: "ok" }; break;
      default: out = null;
    }
    if (IPC_DELAY_MS > 0) await new Promise((r) => setTimeout(r, IPC_DELAY_MS));
    if (cmd === "preview" || cmd === "preview_table") window.__perf.markArrival();
    return out;
  },
};