<template>
  <template v-if="session">
    <div id="preview-actions">
      <div class="preview-top">
        <div class="preview-meta">
          <strong id="preview-name" :title="currentPath">{{ fileName }}</strong>
        </div>
        <div class="preview-modes" v-if="canTable">
          <button id="preview-mode-table" type="button" :class="{ active: session.mode === 'table' }" @click="switchMode('table')">{{ tr("previewModeTable") }}</button>
          <button id="preview-mode-text" type="button" :class="{ active: session.mode === 'text' }" @click="switchMode('text')">{{ tr("previewModeText") }}</button>
        </div>
        <div class="preview-nav">
          <button id="preview-nav-prev" type="button" :title="tr('previewNavPrev')" :aria-label="tr('previewNavPrev')" @click="prevMatch()">⌃</button>
          <span id="preview-nav-count">{{ navCountLabel }}</span>
          <button id="preview-nav-next" type="button" :title="tr('previewNavNext')" :aria-label="tr('previewNavNext')" @click="nextMatch()">⌄</button>
        </div>
        <div class="preview-btns">
          <button v-if="session.mode === 'text'" id="preview-wrap" type="button" class="switch" :class="{ on: previewWrapPref }" role="switch" :aria-checked="previewWrapPref ? 'true' : 'false'" @click="toggleWrap">
            <span class="switch-track"><span class="switch-knob"></span></span>
            <span class="switch-label">{{ tr("previewWrap") }}</span>
          </button>
          <button id="preview-open" type="button" @click="openCurrentFile">{{ tr("openFile") }}</button>
          <button id="preview-dir" type="button" @click="revealCurrentDir">{{ tr("openDir") }}</button>
        </div>
      </div>
      <span id="preview-path" :title="currentPath">{{ currentPath }}</span>
      <span v-if="isPdf" id="preview-text-note" class="preview-note">{{ tr("pdfTextLayerNote") }}</span>
      <span id="preview-source-note" class="preview-note" :hidden="!sourceNote">{{ sourceNote }}</span>

      <div class="preview-tools">
        <input id="preview-find" type="text" autocomplete="off" spellcheck="false" v-model="findDraft" :placeholder="tr('previewFindPlaceholder')" :aria-label="tr('previewFindPlaceholder')" @input="onFindInput" @keydown="onFindKeydown" />
        <button id="preview-find-prev" type="button" :title="tr('previewFindPrev')" :aria-label="tr('previewFindPrev')" @click="innerPrev()">⌃</button>
        <span id="preview-find-count">{{ findCountLabel }}</span>
        <button id="preview-find-next" type="button" :title="tr('previewFindNext')" :aria-label="tr('previewFindNext')" @click="innerNext()">⌄</button>
        <button id="preview-find-clear" type="button" :title="tr('previewFindClear')" :aria-label="tr('previewFindClear')" @click="clearFind">✕</button>
        <label id="preview-header-row-wrap" class="preview-header-row" :hidden="session.mode !== 'table'" :title="tr('previewHeaderRowTitle')">
          <span id="preview-header-row-label">{{ tr("previewHeaderRow") }}</span>
          <input id="preview-header-row" type="number" min="1" :max="Math.max(1, session.rows.length)" step="1" :value="headerRowValue" :aria-label="tr('previewHeaderRowTitle')" @change="onHeaderRowChange" @keydown.enter.prevent="onHeaderRowChange" />
        </label>
        <div class="preview-tool-tabs">
          <button type="button" data-tool="hits" :class="{ active: tool === 'hits' }" @click="toggleTool('hits')">{{ tr("previewToolHits", { n: hits.length }) }}</button>
          <button type="button" data-tool="dist" :class="{ active: tool === 'dist' }" @click="toggleTool('dist')">{{ tr("previewToolDist") }}</button>
          <button type="button" data-tool="phrase" :class="{ active: tool === 'phrase' }" @click="toggleTool('phrase')">{{ tr("previewToolPhrase") }}</button>
        </div>
      </div>
      <span id="preview-action-err">{{ actionsError }}</span>
    </div>

    <div id="preview-tool-panel" :hidden="tool === null">
      <template v-if="tool === 'hits'">
        <div v-if="hits.length === 0" class="tool-note">{{ tr("previewToolsNoHits") }}</div>
        <div v-else class="tool-list">
          <button v-for="h in hitList" :key="h.index" type="button" class="tool-row" :class="{ current: outerMatch === h.index }" @click="showMatch(h.index)">
            <span class="th-line">{{ tr("previewToolsLine", { n: h.line }) }}</span>
            <span class="th-snip" v-html="highlightHtml(h.snippet, state.terms, innerTerm)"></span>
          </button>
        </div>
        <div v-if="hits.length > hitList.length" class="tool-note">{{ tr("previewToolsMore", { n: hits.length - hitList.length }) }}</div>
        <div v-if="session && !session.eof" class="tool-note">{{ tr("previewToolsPartial") }}</div>
      </template>
      <template v-else-if="tool === 'dist'">
        <div v-if="hits.length === 0" class="tool-note">{{ tr("previewToolsNoHits") }}</div>
        <template v-else>
          <div class="tool-note">{{ tr("previewToolsDistSummary", { n: hits.length }) }}</div>
          <div class="tool-hist">
            <div class="hist-bars">
              <button v-for="(b, bi) in distBuckets" :key="bi" type="button" class="hist-col" :disabled="b.n === 0" :title="b.title" @click="jumpToBucket(bi)">
                <span class="hist-n">{{ b.n > 0 ? b.n : "" }}</span>
                <span class="hist-bar" :style="{ height: b.height }"></span>
              </button>
            </div>
          </div>
        </template>
        <div v-if="session && !session.eof" class="tool-note">{{ tr("previewToolsPartial") }}</div>
      </template>
      <template v-else-if="tool === 'phrase'">
        <div v-if="phraseModel.note" class="tool-note">{{ phraseModel.note }}</div>
        <div v-if="phraseModel.rows.length > 0" class="tool-list">
          <button v-for="row in phraseModel.list" :key="row.line" type="button" class="tool-row tool-phrase" @click="jumpToLine(row.line)">
            <span class="th-line">{{ tr("previewToolsLine", { n: row.line }) }}</span>
            <span class="th-terms">{{ row.terms.join(" + ") }}</span>
          </button>
        </div>
        <div v-if="phraseModel.rows.length > phraseModel.list.length" class="tool-note">{{ tr("previewToolsMore", { n: phraseModel.rows.length - phraseModel.list.length }) }}</div>
        <div v-if="phraseModel.rows.length > 0 && session && !session.eof" class="tool-note">{{ tr("previewToolsPartial") }}</div>
      </template>
    </div>

    <div id="preview-body" ref="bodyEl" :class="{ 'pv-wrap': session.mode === 'text' && previewWrapPref }" @scroll="onBodyScroll">
      <template v-if="session.mode === 'text'">
        <template v-if="textLines.length > 0">
          <div v-for="(line, i) in textLines" :key="i" class="pl">
            <span class="ln">{{ i + 1 }}</span>
            <span class="lt" v-html="highlightHtml(line, state.terms, innerTerm)"></span>
          </div>
        </template>
        <template v-else>{{ bodyMessage }}</template>
      </template>
      <template v-else>
        <table v-if="session.rows.length > 0" class="pv-table">
          <tbody>
            <tr v-for="(cells, i) in session.rows" :key="i" :class="{ 'pv-header': i === headerRow }">
              <td class="pv-rowno">{{ i + 1 }}</td>
              <td v-for="(cell, j) in cells" :key="j" v-html="highlightHtml(cell, state.terms, innerTerm)"></td>
              <td v-for="k in Math.max(0, session.cols - cells.length)" :key="'pad' + k" class="pv-pad"></td>
            </tr>
          </tbody>
        </table>
        <template v-else>{{ bodyMessage }}</template>
      </template>
    </div>
  </template>
  <div v-else id="preview-empty">{{ tr("previewHint") }}</div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { configGet, configSet, openFile, preview, previewTable, revealDir } from "../ipc";
import {
  applyChunk,
  applyTableWindow,
  beginLoad,
  canLoad,
  endLoad,
  fail,
  headerRowOf,
  nextMatchTarget,
  openPreview,
  planLoad,
  prevMatchTarget,
  previewLines,
  setHeaderRow,
  supersede,
  wrapMatch,
  type PreviewSession,
} from "../preview-session";
import {
  DIST_BUCKETS,
  bucketCounts,
  bucketOf,
  highlightHtml,
  phraseLines,
  phrasePairs,
  previewHits,
  previewUnitLines,
  previewUnits,
  type PreviewHit,
} from "../preview-tools";
import { state } from "../state";
import { tr } from "../i18n-reactive";
import { previewWrapPref } from "../ui-prefs";

const TABLE_EXTS = new Set(["csv", "tsv", "xlsx", "xls"]);
const PREVIEW_LIST_MAX = 200;

const session = ref<PreviewSession | null>(null);
const version = ref(0);
const currentPath = ref("");
const ext = ref("");
const canTable = ref(false);
const bodyEl = ref<HTMLElement | null>(null);
const actionsError = ref("");
const findDraft = ref("");
const innerTerm = ref("");
const innerMatch = ref(-1);
const outerMatch = ref(-1);
const tool = ref<"hits" | "dist" | "phrase" | null>(null);
let pvFindTimer: number | undefined;
let wrapPersist: Promise<void> = Promise.resolve();
let loadSeq = 0;

function bump(): void {
  version.value++;
}

const fileName = computed(() => currentPath.value.split("/").pop() || currentPath.value);
const isPdf = computed(() => ext.value === "pdf");

const textLines = computed(() => {
  version.value;
  const s = session.value;
  if (!s || s.mode !== "text" || s.text === "") return [];
  return previewLines(s.text);
});
const bodyMessage = computed(() => {
  version.value;
  const s = session.value;
  if (!s) return "";
  if (s.mode === "table" ? s.rows.length > 0 : s.text !== "") return "";
  if (s.error) return s.error;
  if (s.loading) return tr("loading");
  return tr("previewEmpty");
});
const headerRow = computed(() => {
  version.value;
  const s = session.value;
  return s && s.mode === "table" ? headerRowOf(s) : 0;
});
const headerRowValue = computed(() => String(headerRow.value + 1));
const sourceNote = computed(() => {
  version.value;
  const s = session.value;
  if (!s || s.source !== "snapshot") return "";
  return s.reason === "non_utf8" ? tr("previewSourceNonUtf8") : tr("previewSourceUnavailable");
});
const hits = computed<PreviewHit[]>(() => {
  version.value;
  const s = session.value;
  if (!s) return [];
  const total = s.mode === "table" ? s.rows.length : s.rowCount;
  return previewHits(previewUnits(s), state.terms, innerTerm.value, total);
});
const innerTotal = computed(() => {
  version.value;
  const s = session.value;
  if (!s || !innerTerm.value) return 0;
  let n = 0;
  for (const line of previewUnitLines(s)) {
    const re = new RegExp(innerTerm.value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "gi");
    let m: RegExpExecArray | null;
    while ((m = re.exec(line)) !== null) {
      n++;
      if (m.index === re.lastIndex) re.lastIndex++;
    }
  }
  return n;
});
const navCountLabel = computed(() => {
  const total = hits.value.length;
  const cur = outerMatch.value >= 0 && outerMatch.value < total ? outerMatch.value + 1 : 0;
  return cur + "/" + total;
});
const findCountLabel = computed(() => {
  const total = innerTotal.value;
  const cur = innerMatch.value >= 0 && innerMatch.value < total ? innerMatch.value + 1 : 0;
  return cur + "/" + total;
});
const hitList = computed(() => hits.value.slice(0, PREVIEW_LIST_MAX));
const distBuckets = computed(() => {
  const hs = hits.value;
  if (hs.length === 0) return [];
  const counts = bucketCounts(hs.map((h) => h.ratio), DIST_BUCKETS);
  const peak = Math.max(...counts, 1);
  return counts.map((n, b) => {
    const from = Math.round((b * 100) / DIST_BUCKETS);
    const to = Math.round(((b + 1) * 100) / DIST_BUCKETS);
    return {
      n,
      title: tr("previewToolsBucket", { from, to, n }),
      height: Math.max(n > 0 ? 6 : 0, Math.round((n / peak) * 100)) + "%",
    };
  });
});
const phraseModel = computed(() => {
  version.value;
  const s = session.value;
  if (!s) return { note: "", rows: [] as ReturnType<typeof phraseLines>, list: [] as ReturnType<typeof phraseLines> };
  if (state.terms.length < 2) return { note: tr("previewToolsPhraseSingle"), rows: [] as ReturnType<typeof phraseLines>, list: [] as ReturnType<typeof phraseLines> };
  const rows = phraseLines(previewUnitLines(s), state.terms);
  if (rows.length === 0) return { note: tr("previewToolsPhraseNone"), rows, list: rows };
  const pairs = phrasePairs(rows);
  const summary = tr("previewToolsPhraseSummary", { n: rows.length });
  const note = pairs.length > 0 ? summary + " · " + pairs.map((p) => p.pair + " ×" + p.n).join("、") : summary;
  return { note, rows, list: rows.slice(0, PREVIEW_LIST_MAX) };
});

function bodyMarks(selector: string): HTMLElement[] {
  const body = bodyEl.value;
  return body ? Array.from(body.querySelectorAll<HTMLElement>(selector)) : [];
}
function ringMarks(): void {
  const marks = bodyMarks("mark.pv-hit");
  if (outerMatch.value >= marks.length) outerMatch.value = marks.length - 1;
  marks.forEach((m, i) => m.classList.toggle("pv-current", i === outerMatch.value));
  const inner = bodyMarks("mark.pv-inner");
  if (innerMatch.value >= inner.length) innerMatch.value = inner.length - 1;
  inner.forEach((m, i) => m.classList.toggle("pv-inner-current", i === innerMatch.value));
}
function showMatch(idx: number): void {
  const marks = bodyMarks("mark.pv-hit");
  if (marks.length === 0) {
    outerMatch.value = -1;
    return;
  }
  outerMatch.value = Math.min(Math.max(idx, 0), marks.length - 1);
  marks.forEach((m, i) => m.classList.toggle("pv-current", i === outerMatch.value));
  marks[outerMatch.value].scrollIntoView({ block: "center", inline: "nearest" });
}
function showInnerMatch(idx: number): void {
  const marks = bodyMarks("mark.pv-inner");
  if (marks.length === 0) {
    innerMatch.value = -1;
    return;
  }
  innerMatch.value = Math.min(Math.max(idx, 0), marks.length - 1);
  marks.forEach((m, i) => m.classList.toggle("pv-inner-current", i === innerMatch.value));
  marks[innerMatch.value].scrollIntoView({ block: "center", inline: "nearest" });
}
function jumpToLine(line: number): void {
  const hit = hits.value.find((h) => h.line === line);
  if (hit) showMatch(hit.index);
}
function jumpToBucket(b: number): void {
  const first = hits.value.find((h) => bucketOf(h.ratio, DIST_BUCKETS) === b);
  if (first) showMatch(first.index);
}
function toggleTool(t: "hits" | "dist" | "phrase"): void {
  tool.value = tool.value === t ? null : t;
}

async function loadMore(s: PreviewSession): Promise<boolean> {
  const req = planLoad(s);
  if (req.kind === "idle") return false;
  beginLoad(s);
  bump();
  try {
    const trans =
      req.kind === "table"
        ? applyTableWindow(s, await previewTable(s.path, req.row))
        : applyChunk(s, await preview(s.path, req.offset));
    if (s.superseded) return false;
    if (trans.render.kind === "replace-text") outerMatch.value = -1;
    bump();
    await nextTick();
    if (session.value === s) ringMarks();
    return trans.render.kind === "append-text" || trans.render.kind === "replace-text" || trans.render.kind === "append-table";
  } catch (e) {
    fail(s, e);
    bump();
    return false;
  } finally {
    endLoad(s);
    if (session.value === s) bump();
  }
}

async function locateFirstMatch(s: PreviewSession): Promise<void> {
  let marks = bodyMarks("mark.pv-hit");
  while (marks.length === 0 && canLoad(s)) {
    await loadMore(s);
    if (s.superseded) return;
    marks = bodyMarks("mark.pv-hit");
  }
  if (s.superseded) return;
  if (marks.length > 0) showMatch(0);
}
function prevMatch(): void {
  const marks = bodyMarks("mark.pv-hit");
  if (marks.length === 0) return;
  showMatch(prevMatchTarget(outerMatch.value, marks.length));
}
async function nextMatch(): Promise<void> {
  const s = session.value;
  if (!s) return;
  const next = nextMatchTarget(outerMatch.value);
  let marks = bodyMarks("mark.pv-hit");
  while (next >= marks.length && canLoad(s)) {
    await loadMore(s);
    if (s.superseded) return;
    marks = bodyMarks("mark.pv-hit");
  }
  if (marks.length === 0) return;
  showMatch(wrapMatch(next, marks.length));
}
function innerPrev(): void {
  const marks = bodyMarks("mark.pv-inner");
  if (marks.length === 0) return;
  showInnerMatch(innerMatch.value <= 0 ? marks.length - 1 : innerMatch.value - 1);
}
async function innerNext(): Promise<void> {
  const s = session.value;
  if (!s) return;
  let marks = bodyMarks("mark.pv-inner");
  const next = innerMatch.value < 0 ? 0 : innerMatch.value + 1;
  while (next >= marks.length && canLoad(s)) {
    await loadMore(s);
    if (s.superseded) return;
    marks = bodyMarks("mark.pv-inner");
  }
  if (marks.length === 0) return;
  showInnerMatch(next >= marks.length ? 0 : next);
}
function applyInnerTerm(term: string): void {
  if (term === innerTerm.value) return;
  innerTerm.value = term;
  innerMatch.value = -1;
  bump();
  nextTick(() => {
    if (bodyMarks("mark.pv-inner").length > 0) showInnerMatch(0);
  });
}
function onFindInput(): void {
  window.clearTimeout(pvFindTimer);
  pvFindTimer = window.setTimeout(() => applyInnerTerm(findDraft.value.trim()), 180);
}
function onFindKeydown(e: KeyboardEvent): void {
  if (e.key === "Enter") {
    e.preventDefault();
    window.clearTimeout(pvFindTimer);
    applyInnerTerm(findDraft.value.trim());
    if (e.shiftKey) innerPrev();
    else void innerNext();
  } else if (e.key === "Escape") {
    findDraft.value = "";
    applyInnerTerm("");
  }
}
function clearFind(): void {
  findDraft.value = "";
  applyInnerTerm("");
}
function onHeaderRowChange(e: Event): void {
  const s = session.value;
  if (!s || s.mode !== "table") return;
  const value = Number((e.target as HTMLInputElement).value);
  setHeaderRow(s, value - 1);
  bump();
  nextTick(() => ringMarks());
}
function onBodyScroll(): void {
  const s = session.value;
  const body = bodyEl.value;
  if (!s || !body || s.superseded) return;
  if (body.scrollTop + body.clientHeight >= body.scrollHeight - 48) void loadMore(s);
}
async function openCurrentFile(): Promise<void> {
  try {
    actionsError.value = "";
    await openFile(currentPath.value);
  } catch (e) {
    actionsError.value = tr("openFailed") + JSON.stringify(e);
  }
}
async function revealCurrentDir(): Promise<void> {
  try {
    actionsError.value = "";
    await revealDir(currentPath.value);
  } catch (e) {
    actionsError.value = tr("revealFailed") + JSON.stringify(e);
  }
}
function persistWrap(): void {
  wrapPersist = wrapPersist
    .then(async () => {
      const cfg = await configGet();
      cfg.preview_wrap = previewWrapPref.value;
      await configSet(cfg);
    })
    .catch((e) => console.error("preview wrap persist failed", e));
}
function toggleWrap(): void {
  const s = session.value;
  const body = bodyEl.value;
  if (!s || s.mode !== "text" || !body) return;
  const bodyTop = body.getBoundingClientRect().top;
  let anchor: HTMLElement | null = null;
  for (const pl of Array.from(body.querySelectorAll<HTMLElement>(".pl"))) {
    if (pl.getBoundingClientRect().bottom > bodyTop) {
      anchor = pl;
      break;
    }
  }
  previewWrapPref.value = !previewWrapPref.value;
  nextTick(() => {
    body.scrollLeft = 0;
    if (anchor) body.scrollTop += anchor.getBoundingClientRect().top - bodyTop;
  });
  persistWrap();
}
function switchMode(mode: "text" | "table"): void {
  const s = session.value;
  if (!s || s.mode === mode) return;
  void open(currentPath.value, ext.value, mode);
}

async function open(path: string, extName: string, mode?: "text" | "table"): Promise<void> {
  const old = session.value;
  if (old) supersede(old);
  const my = ++loadSeq;
  const can = TABLE_EXTS.has(extName.toLowerCase());
  const view = mode ?? (can ? "table" : "text");
  currentPath.value = path;
  ext.value = extName;
  canTable.value = can;
  actionsError.value = "";
  findDraft.value = "";
  innerTerm.value = "";
  innerMatch.value = -1;
  outerMatch.value = -1;
  tool.value = null;
  window.clearTimeout(pvFindTimer);
  const s = openPreview(path, view);
  session.value = s;
  bump();
  await nextTick();
  if (my !== loadSeq) return;
  await loadMore(s);
  if (my !== loadSeq || s.superseded) return;
  if (s.mode === "table" ? s.rows.length === 0 : s.text === "") return;
  await locateFirstMatch(s);
}

watch(
  () => [state.terms, innerTerm.value],
  () => {
    if (!session.value) return;
    bump();
    nextTick(() => {
      ringMarks();
      if (outerMatch.value < 0 && bodyMarks("mark.pv-hit").length > 0) showMatch(0);
    });
  },
);
watch(version, () => {
  nextTick(() => ringMarks());
});

function onF3(e: KeyboardEvent): void {
  if (e.key !== "F3" || e.altKey || e.ctrlKey || e.metaKey) return;
  if (!session.value || !bodyEl.value) return;
  const settings = document.getElementById("settings-view") as HTMLElement | null;
  const failures = document.getElementById("failures-view") as HTMLElement | null;
  if ((settings && !settings.hidden) || (failures && !failures.hidden)) return;
  e.preventDefault();
  if (e.shiftKey) prevMatch();
  else void nextMatch();
}
onMounted(() => {
  document.addEventListener("keydown", onF3);
});
onBeforeUnmount(() => {
  document.removeEventListener("keydown", onF3);
});

defineExpose({ open });
</script>
