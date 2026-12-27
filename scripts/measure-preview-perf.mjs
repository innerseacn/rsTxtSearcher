
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const DIST = path.join(ROOT, "frontend", "dist");
const CHROME = process.env.CHROME_BIN || path.join(os.homedir(), ".cache/ms-playwright/chromium-1228/chrome-linux64/chrome");
const COLD_ROUNDS = 1;
const WARM_ROUNDS = Number(process.env.PREVIEW_ROUNDS || "3");
const IPC_DELAY_MS = Number(process.env.PREVIEW_IPC_DELAY_MS || "2");
const VIEWPORT = { width: 1440, height: 900 };

function freePort() {
  const s = http.createServer();
  return new Promise((resolve) => s.listen(0, "127.0.0.1", () => {
    const port = s.address().port;
    s.close(() => resolve(port));
  }));
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function mockHtml(inject) {
  const index = fs.readFileSync(path.join(DIST, "index.html"), "utf8");
  return index.replace("<head>", "<head>\n<script>\n" + inject + "\n</script>");
}

function startServer(port, html) {
  const srv = http.createServer((req, res) => {
    const url = (req.url || "/").split("?")[0];
    if (url === "/mock.html") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(html);
      return;
    }
    const file = path.join(DIST, url);
    if (!file.startsWith(DIST) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
      res.writeHead(404); res.end("not found"); return;
    }
    const ct = file.endsWith(".js") ? "text/javascript" : file.endsWith(".css") ? "text/css" : "application/octet-stream";
    res.writeHead(200, { "content-type": ct });
    res.end(fs.readFileSync(file));
  });
  return new Promise((resolve) => srv.listen(port, "127.0.0.1", () => resolve(srv)));
}

async function cdpConnect(wsUrl) {
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve, { once: true });
    ws.addEventListener("error", reject, { once: true });
  });
  let seq = 0;
  const pending = new Map();
  ws.addEventListener("message", (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) {
      const p = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) p.reject(new Error(msg.error.message));
      else p.resolve(msg.result);
    }
  });
  function send(method, params = {}) {
    const id = ++seq;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async function evalJs(expression) {
    const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error("JS exception: " + JSON.stringify(r.exceptionDetails));
    return r.result.value;
  }
  return { send, evalJs, close: () => ws.close() };
}

async function launchChrome(port, userDataDir) {
  const args = [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage",
    "--hide-scrollbars", "--window-size=" + VIEWPORT.width + "," + VIEWPORT.height,
    "--remote-debugging-port=" + port, "--user-data-dir=" + userDataDir,
    "about:blank",
  ];
  const proc = spawn(CHROME, args, { stdio: "ignore" });
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    try {
      const list = await new Promise((resolve, reject) => {
        http.get("http://127.0.0.1:" + port + "/json", (res) => {
          let body = ""; res.on("data", (c) => body += c); res.on("end", () => resolve(JSON.parse(body)));
        }).on("error", reject);
      });
      const page = list.find((t) => t.type === "page");
      if (page) return { proc, wsUrl: page.webSocketDebuggerUrl };
    } catch {}
    await sleep(150);
  }
  proc.kill("SIGKILL");
  throw new Error("Chromium CDP did not come up");
}

function stats(xs) {
  if (!xs.length) return { n: 0, min: null, mean: null, max: null, sd: null };
  const mean = xs.reduce((a, b) => a + b, 0) / xs.length;
  const sd = xs.length > 1 ? Math.sqrt(xs.reduce((a, b) => a + (b - mean) ** 2, 0) / (xs.length - 1)) : 0;
  return { n: xs.length, min: +Math.min(...xs).toFixed(2), mean: +mean.toFixed(2), max: +Math.max(...xs).toFixed(2), sd: +sd.toFixed(2) };
}

async function runScenario(cdp, httpPort, kind, hit) {
  const url = "http://127.0.0.1:" + httpPort + "/mock.html?kind=" + kind + "&hit=" + hit + "&ipc=" + IPC_DELAY_MS;
  await cdp.send("Page.enable");
  await cdp.send("Runtime.enable");
  await cdp.send("Page.navigate", { url });
  const bootExpr = "!!document.getElementById('table-rows') && !!document.getElementById('q-go') && !!window.__perf && window.__perf.ready";
  const deadline = Date.now() + 15000;
  while (Date.now() < deadline) {
    if (await cdp.evalJs(bootExpr)) break;
    await sleep(100);
  }
  // Drive the real search entry to populate one result row.
  await cdp.evalJs("(() => { const q = document.getElementById('q'); q.value = '报告'; q.dispatchEvent(new Event('input', { bubbles: true })); document.getElementById('q-go').click(); return true; })()");
  const rowDeadline = Date.now() + 15000;
  while (Date.now() < rowDeadline) {
    if (await cdp.evalJs("!!document.querySelector('#table-rows .row[data-idx=\"0\"]')")) break;
    await sleep(50);
  }
  const boot = await cdp.evalJs("({rows: document.querySelectorAll('#table-rows .row').length, errors: window.__perf.errors.slice(), setupMs: window.__perf.setupMs})");
  if (boot.rows === 0) {
    const diag = await cdp.evalJs("({href: location.href, appLen: document.getElementById('app')?.innerHTML.length, perf: !!window.__perf, tauri: !!window.__TAURI_INTERNALS__, hasTable: !!document.getElementById('table-rows'), title: document.title})");
    throw new Error("app did not boot: " + JSON.stringify(boot) + " diag=" + JSON.stringify(diag));
  }

  // Real user entry: click the first search result row -> PreviewPane.open().
  await cdp.evalJs("(() => { window.__perf.clickAt = performance.now(); document.querySelector('#table-rows .row[data-idx=\"0\"]').click(); return true; })()");
  const waitDeadline = Date.now() + 15000;
  let first = null;
  const firstExpr = "(() => { const b = document.getElementById('preview-body'); const n = b ? b.querySelectorAll('.pl, .pv-table tbody tr:not(.pv-vspacer)').length : 0; return { n, arrived: window.__perf.firstArrivalAt, domCommit: window.__perf.domCommitAt, paint: window.__perf.paintAt, clickAt: window.__perf.clickAt }; })()";
  while (Date.now() < waitDeadline) {
    first = await cdp.evalJs(firstExpr);
    if (first.n > 0 && first.paint !== null) break;
    await sleep(20);
  }
  if (!first || first.n === 0 || first.paint === null) throw new Error("first window did not paint");
  const firstPhase = await cdp.evalJs("window.__perf.take()");
  const firstWindow = {
    domRows: first.n,
    arrivalToDomCommitMs: +(first.domCommit - first.arrived).toFixed(2),
    arrivalToPaintMs: +(first.paint - first.arrived).toFixed(2),
    clickToPaintMs: +(first.paint - first.clickAt).toFixed(2),
    arrivals: firstPhase.arrivalCount,
    appendDurations: firstPhase.appendDurations,
    longtasks: firstPhase.longtasks,
    eventDurations: firstPhase.events.filter((e) => e.name === "scroll").map((e) => e.duration),
    errors: firstPhase.errors,
  };

  // Scroll phase: step through the body, measuring 2-frame cadence and long tasks.
  const steps = 60;
  const scrollExpr = "(async () => { const b = document.getElementById('preview-body'); const out = []; const maxTop = Math.max(0, b.scrollHeight - b.clientHeight); for (let i = 1; i <= " + steps + "; i++) { const target = Math.round((maxTop * i) / " + steps + "); const t0 = performance.now(); b.scrollTop = target; await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))); out.push({ step: i, target, scrollTop: b.scrollTop, elapsed: +(performance.now() - t0).toFixed(2), domRows: b.querySelectorAll('.pl, .pv-table tbody tr:not(.pv-vspacer)').length }); } return { clientHeight: b.clientHeight, scrollHeight: b.scrollHeight, steps: out }; })()";
  const scrollSeries = await cdp.evalJs(scrollExpr);
  const scrollPhase = await cdp.evalJs("window.__perf.take()");

  // Append phase: jump to the loaded end repeatedly to force every window/chunk load.
  const appendCap = kind === "table" ? 105 : 30;
  const appendExpr = "(async () => { const b = document.getElementById('preview-body'); const out = []; for (let i = 0; i < " + appendCap + "; i++) { const before = window.__perf.arrivalTimes.length; b.scrollTop = Math.max(0, b.scrollHeight - b.clientHeight); const deadline = performance.now() + 800; while (window.__perf.arrivalTimes.length === before && performance.now() < deadline) { await new Promise((r) => requestAnimationFrame(r)); } await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))); out.push({ iter: i, arrivals: window.__perf.arrivalTimes.length, scrollHeight: b.scrollHeight, domRows: b.querySelectorAll('.pl, .pv-table tbody tr:not(.pv-vspacer)').length }); if (window.__perf.arrivalTimes.length === before) break; } return out; })()";
  const appendSeries = await cdp.evalJs(appendExpr);
  const appendPhase = await cdp.evalJs("window.__perf.take()");
  const allLong = [...firstPhase.longtasks, ...scrollPhase.longtasks, ...appendPhase.longtasks];
  const allEvents = [...firstPhase.events, ...scrollPhase.events, ...appendPhase.events];

  return {
    scenario: kind + "-" + hit,
    mockSetupMs: boot.setupMs,
    mockSetupMs: boot.setupMs,
    firstWindow,
    scroll: {
      clientHeight: scrollSeries.clientHeight,
      scrollHeight: scrollSeries.scrollHeight,
      maxDomRows: Math.max(...scrollSeries.steps.map((s) => s.domRows)),
      twoFrameElapsed: stats(scrollSeries.steps.map((s) => s.elapsed)),
      longtasks: scrollPhase.longtasks,
      eventDurations: scrollPhase.events.filter((e) => e.name === "scroll").map((e) => e.duration),
      errors: scrollPhase.errors,
    },
    append: {
      iterations: appendSeries.length,
      arrivals: appendSeries.length ? appendSeries[appendSeries.length - 1].arrivals : 0,
      maxDomRows: Math.max(0, ...appendSeries.map((s) => s.domRows)),
      finalScrollHeight: appendSeries.length ? appendSeries[appendSeries.length - 1].scrollHeight : 0,
      domCommitDurations: appendPhase.appendDurations,
      longtasks: appendPhase.longtasks,
      errors: appendPhase.errors,
    },
    totals: {
      arrivals: firstPhase.arrivalCount + scrollPhase.arrivalCount + appendPhase.arrivalCount,
      longtasksAll: allLong,
      longtasksOver100: allLong.filter((e) => e.duration > 100),
      longtasksOver50: allLong.filter((e) => e.duration > 50),
      eventDurationsAll: allEvents.filter((e) => e.name === "scroll").map((e) => e.duration),
      errors: [...firstPhase.errors, ...scrollPhase.errors, ...appendPhase.errors],
    },
  };
}

async function main() {
  if (!fs.existsSync(path.join(DIST, "index.html"))) throw new Error("run npm run build first");
  if (!fs.existsSync(CHROME)) throw new Error("Chromium not found: " + CHROME);
  const httpPort = await freePort();
  const cdpPort = await freePort();
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rstxt-preview-perf-"));
  const inject = fs.readFileSync(path.join(ROOT, "scripts", "preview-perf-harness.js"), "utf8")
    .replace("__IPC_DELAY__", String(IPC_DELAY_MS));
  const srv = await startServer(httpPort, mockHtml(inject));
  const { proc, wsUrl } = await launchChrome(cdpPort, path.join(tmp, "profile"));
  const cdp = await cdpConnect(wsUrl);
  const scenarios = [["table", "far"], ["table", "near"], ["text", "far"], ["text", "near"]];
  const raw = { env: {
      chrome: CHROME, viewport: VIEWPORT, ipcDelayMs: IPC_DELAY_MS,
      coldRounds: COLD_ROUNDS, warmRounds: WARM_ROUNDS,
      node: process.version, date: new Date().toISOString(), loadAvgStart: os.loadavg(),
      dataset: { tableRows: 50000, tableCols: 6, tableWindowRows: 500, textLines: 60000, textChunkBytes: 256 * 1024, terms: ["报告"] },
    }, rounds: [] };
  try {
    for (let r = 0; r < COLD_ROUNDS + WARM_ROUNDS; r++) {
      for (const [kind, hit] of scenarios) {
        const rec = await runScenario(cdp, httpPort, kind, hit);
        rec.round = r + 1;
        rec.warm = r >= COLD_ROUNDS;
        raw.rounds.push(rec);
        console.error("round " + rec.round + " " + rec.scenario +
          " hot=" + rec.firstWindow.arrivalToPaintMs + "ms" +
          " maxTask=" + (rec.totals.longtasksAll.length ? Math.max(...rec.totals.longtasksAll.map((e) => e.duration)) : 0) + "ms" +
          " >100ms=" + rec.totals.longtasksOver100.length +
          " arrivals=" + rec.totals.arrivals);
      }
    }
    const warm = raw.rounds.filter((r) => r.warm);
    const summary = {};
    for (const [kind, hit] of scenarios) {
      const rs = warm.filter((r) => r.scenario === kind + "-" + hit);
      const hot = rs.map((r) => r.firstWindow.arrivalToPaintMs);
      const commit = rs.map((r) => r.firstWindow.arrivalToDomCommitMs);
      const click = rs.map((r) => r.firstWindow.clickToPaintMs);
      const appendMax = rs.map((r) => r.append.domCommitDurations.length ? Math.max(...r.append.domCommitDurations) : 0);
      const stepMax = rs.map((r) => r.scroll.twoFrameElapsed.max);
      const taskMax = rs.map((r) => r.totals.longtasksAll.length ? Math.max(...r.totals.longtasksAll.map((e) => e.duration)) : 0);
      summary[kind + "-" + hit] = {
        rounds: rs.length,
        firstWindowArrivalToPaintMs: stats(hot),
        firstWindowArrivalToDomCommitMs: stats(commit),
        clickToFirstPaintMs: stats(click),
        maxWindowDomCommitMs: stats(appendMax),
        maxTwoFrameScrollStepMs: stats(stepMax),
        maxLongTaskMs: stats(taskMax),
        longTasksOver100: rs.reduce((a, r) => a + r.totals.longtasksOver100.length, 0),
        longTasksOver50: rs.reduce((a, r) => a + r.totals.longtasksOver50.length, 0),
        maxDomRows: Math.max(...rs.map((r) => Math.max(r.scroll.maxDomRows, r.append.maxDomRows))),
        mockSetupMs: stats(rs.map((r) => r.mockSetupMs)),
        totalArrivals: stats(rs.map((r) => r.totals.arrivals)),
        errors: rs.flatMap((r) => r.totals.errors),
      };
    }
    raw.loadAvgEnd = os.loadavg();
    raw.summary = summary;
    const out = process.env.PREVIEW_OUT || "/tmp/rstxt-preview-perf-results.json";
    fs.writeFileSync(out, JSON.stringify(raw, null, 2));
    console.log(JSON.stringify(summary, null, 2));
    console.log("RAW_RESULTS " + out);
  } finally {
    cdp.close();
    proc.kill("SIGTERM");
    srv.close();
  }
}
main().catch((e) => { console.error(e); process.exitCode = 1; });