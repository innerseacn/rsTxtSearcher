<template>
  <template v-if="session">
    <div id="preview-actions">
      <div class="preview-top">
        <div class="preview-meta">
          <strong id="preview-name" :title="currentPath">{{ pathParts.name }}</strong>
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
      <span id="preview-path" :title="currentPath"><span class="path-dir"><template v-if="pathParts.dir"><span class="path-prefix">{{ dirParts.prefix }}</span><span class="path-tail">{{ dirParts.tail }}</span></template><span v-else class="path-prefix">{{ tr("previewNoParentDir") }}</span></span></span>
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
          <button id="preview-tools-toggle" type="button" :class="{ active: toolOpen }" :aria-expanded="toolOpen ? 'true' : 'false'" aria-controls="preview-tool-panel" @click="toggleToolPanel">{{ tr("previewToolHits", { n: hitCount }) }}</button>
        </div>
      </div>
      <span id="preview-action-err">{{ actionsError }}</span>
    </div>

    <div id="preview-progress" :hidden="!progressView.visible"
         :class="progressView.indeterminate ? 'indeterminate' : 'determinate'"
         role="status" aria-live="polite">
      <span class="pv-progress-label">{{ progressStageLabel }}</span>
      <span class="pv-progress-bar">
        <span class="pv-progress-fill" :style="progressView.indeterminate ? {} : { width: (progressView.percent ?? 0) + '%' }"></span>
      </span>
      <span class="pv-progress-count">{{ progressCountLabel }}</span>
    </div>

    <div id="preview-tool-panel" :hidden="!toolOpen">
      <div class="f-head">
        <div class="f-left">
          <span class="panel-title">{{ tr("previewToolsTitle") }}</span>
          <span class="merged-sum" :title="panelSummary">{{ panelSummary }}</span>
        </div>
        <div class="f-right">
          <button id="preview-panel-default-open" type="button" class="pv-switch" role="switch" :class="{ on: previewPanelDefaultOpenPref }" :aria-checked="previewPanelDefaultOpenPref ? 'true' : 'false'" @click="toggleDefaultOpen">
            <span class="switch-track"><span class="switch-knob"></span></span>
            <span class="switch-label">{{ tr("previewPanelDefaultOpen") }}</span>
          </button>
          <button id="preview-tools-only-cooc" type="button" class="cooc-toggle" :class="{ active: onlyCooc }" :aria-pressed="onlyCooc ? 'true' : 'false'" :disabled="state.terms.length < 2" @click="toggleOnlyCooc">{{ tr("previewToolsOnlyCooc") }}</button>
        </div>
      </div>
      <div v-if="session.loading" class="tool-note">{{ tr("previewToolsLoading") }}</div>
      <div v-else-if="visibleHits.length === 0" class="tool-note">{{ tr(onlyCooc ? "previewToolsPhraseNone" : "previewToolsNoHits") }}</div>
      <template v-else>
        <div class="tool-list">
          <button v-for="h in hitList" :key="h.index" type="button" class="tool-row" :class="{ current: outerMatch === h.index }" @click="showMatch(h.index)">
            <span class="th-line">{{ tr("previewToolsLine", { n: h.line }) }}</span>
            <span v-if="coocTerms.has(h.line)" class="th-badge" :title="tr('previewToolsCoocBadgeTitle', { terms: coocTerms.get(h.line)!.join(' + ') })">{{ tr("previewToolsCoocBadge") }}</span>
            <span class="th-snip" v-html="highlightHtml(h.snippet, state.terms, innerTerm)"></span>
          </button>
        </div>
        <div v-if="visibleHits.length > hitList.length" class="tool-note">{{ tr("previewToolsMore", { n: visibleHits.length - hitList.length }) }}</div>
        <div v-if="session && !session.eof" class="tool-note">{{ tr("previewToolsPartial") }}</div>
      </template>
    </div>

    <div class="preview-main">
      <div id="preview-body" ref="bodyEl" tabindex="0" :class="{ 'pv-wrap': session.mode === 'text' && previewWrapPref }" @scroll="onBodyScroll" @keydown="onBodyKeydown">
      <template v-if="session.mode === 'text'">
        <template v-if="textLines.length > 0">
          <div class="pv-vspacer" :style="{ height: textTopSpacer + 'px' }"></div>
          <div v-for="(line, i) in visibleTextLines" :key="visibleStart + i"
               :data-pv-line="visibleStart + i + 1" class="pl"
               :class="{ 'row-hit': hitLines.has(visibleStart + i + 1), 'row-selected': selectedLine === visibleStart + i + 1 }"
               @click="selectLine(visibleStart + i + 1)">
            <span class="ln"><button type="button" class="ln-btn" @click.stop="jumpToLine(visibleStart + i + 1)">{{ visibleStart + i + 1 }}</button></span>
            <span class="lt" v-html="highlightHtml(line, state.terms, innerTerm)"></span>
          </div>
          <div class="pv-vspacer" :style="{ height: textBottomSpacer + 'px' }"></div>
        </template>
        <template v-else>{{ bodyMessage }}</template>
      </template>
      <template v-else>
        <table v-if="session.rows.length > 0" class="pv-table">
          <tbody>
            <tr v-if="tableSpacers.leadSpacer > 0" class="pv-vspacer" :style="{ height: tableSpacers.leadSpacer + 'px' }"><td :colspan="tableColSpan"></td></tr>
            <tr v-if="headerOutside" class="pv-header" :key="'hdr-' + headerRow"
                :class="{ 'row-hit': hitLines.has(headerRow + 1), 'row-selected': selectedLine === headerRow + 1 }"
                @click="selectLine(headerRow + 1)">
              <td class="pv-rowno"><button type="button" class="ln-btn" @click.stop="jumpToLine(headerRow + 1)">{{ headerRow + 1 }}</button></td>
              <td v-for="j in visibleCols" :key="j">
                <span class="pv-cell" :title="session.rows[headerRow][j] || null" v-html="highlightHtml(session.rows[headerRow][j] ?? '', state.terms, innerTerm)"></span>
              </td>
            </tr>
            <tr v-if="tableSpacers.headerLeadGap > 0" class="pv-vspacer" :style="{ height: tableSpacers.headerLeadGap + 'px' }"><td :colspan="tableColSpan"></td></tr>
            <tr v-if="tableSpacers.topGap > 0" class="pv-vspacer" :style="{ height: tableSpacers.topGap + 'px' }"><td :colspan="tableColSpan"></td></tr>
            <tr v-for="i in visibleRowIndices" :key="i"
                :class="{ 'pv-header': i === headerRow, 'row-hit': hitLines.has(i + 1), 'row-selected': selectedLine === i + 1 }"
                @click="selectLine(i + 1)">
              <td class="pv-rowno"><button type="button" class="ln-btn" @click.stop="jumpToLine(i + 1)">{{ i + 1 }}</button></td>
              <td v-for="j in visibleCols" :key="j">
                <span class="pv-cell" :title="session.rows[i][j] || null" v-html="highlightHtml(session.rows[i][j] ?? '', state.terms, innerTerm)"></span>
              </td>
            </tr>
            <tr v-if="tableSpacers.bottomGap > 0" class="pv-vspacer" :style="{ height: tableSpacers.bottomGap + 'px' }"><td :colspan="tableColSpan"></td></tr>
          </tbody>
        </table>
        <template v-else>{{ bodyMessage }}</template>
      </template>
      </div>
      <div v-if="minimapVisible" id="preview-minimap" class="pv-minimap" :aria-label="tr('previewMinimapLabel')">
        <div class="mm-track">
          <button v-for="s in miniSlices" :key="s.index" type="button" class="mm-seg" :class="{ current: s.index === miniCurrentIndex }" :data-slice="s.index" :disabled="s.loading || s.n === 0" :title="miniSliceTitle(s)" @click="jumpToSlice(s)">
            <span class="mm-bar" :style="{ width: miniBarWidth(s) }"></span>
          </button>
          <div class="mm-viewport" :style="miniViewportStyle"></div>
        </div>
      </div>
    </div>
  </template>
  <div v-else id="preview-empty">{{ tr("previewHint") }}</div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { configGet, configSet, openFile, preview, previewTable, revealDir, type PreviewOut, type TablePreviewOut } from "../ipc";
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
  setHeaderRow,
  supersede,
  wrapMatch,
  type PreviewSession,
} from "../preview-session";
import {
  OVERSCAN_ROWS,
  PreviewDeriver,
  TABLE_ROW_H,
  TEXT_ROW_H,
  minimapFallbackRowHeight,
  renderedMarkOrdinal,
  tableVirtualSpacers,
  virtualRange,
  virtualSpacers,
} from "../preview-derive";
import {
  PREVIEW_PROGRESS_DELAY_MS,
  derivePreviewProgress,
  formatProgressBytes,
  previewClassification,
  progressContext,
  type PreviewProgressStage,
} from "../preview-progress";
import {
  MINIMAP_LOADING_SLICES,
  coocByLine,
  filterCoocHits,
  highlightHtml,
  hitLinesOf,
  minimapSlices,
  stepSelectedLine,
  visibleColumns,
  windowRowsOf,
  type MinimapSlice,
  type PreviewHit,
} from "../preview-tools";
import { state } from "../state";
import { tr } from "../i18n-reactive";
import type { TKey } from "../i18n";
import { previewPanelDefaultOpenPref, previewWrapPref } from "../ui-prefs";
import { splitPreviewDir, splitPreviewPath } from "../preview-path";

const PREVIEW_LIST_MAX = 200;
const STAGE_KEYS: Record<PreviewProgressStage, TKey> = {
  reading: "previewProgressReading",
  "parsing-table": "previewProgressParsingTable",
  "next-window": "previewProgressNextWindow",
  locating: "previewProgressLocating",
  extract: "previewProgressExtract",
};

const session = ref<PreviewSession | null>(null);
const version = ref(0);
const currentPath = ref("");
const ext = ref("");
/** Backend category_for_path name on the selected search Hit. */
const category = ref("");
const canTable = ref(false);
const bodyEl = ref<HTMLElement | null>(null);
const actionsError = ref("");
const findDraft = ref("");
const innerTerm = ref("");
const innerMatch = ref(-1);
const outerMatch = ref(-1);
/** #340: 1-based independently selected row; null = none. Survives chunk /
 *  window appends and is cleared only when the preview file changes. */
const selectedLine = ref<number | null>(null);
/** #343: unified panel open state; initialised from previewPanelDefaultOpenPref on open(). */
const toolOpen = ref(previewPanelDefaultOpenPref.value);
/** #343: co-occurrence-only filter, reset per preview. */
const onlyCooc = ref(false);
/** Bumped after layout changes so the minimap re-measures window rows. */
const minimapTick = ref(0);
const scrollTop = ref(0);
const viewportHeight = ref(600);
const wrapRowHeight = ref(TEXT_ROW_H);
const locating = ref(false);
const progressShown = ref(false);
const priorPercent = ref<number | null>(null);
let pvFindTimer: number | undefined;
let uiPrefsPersist: Promise<void> = Promise.resolve();
let bodyResizeObserver: ResizeObserver | undefined;
let loadSeq = 0;
let progressTimer: number | undefined;
let progressHideTimer: number | undefined;
const deriver = new PreviewDeriver();

function bump(): void {
  version.value++;
}

function syncDeriver(): void {
  version.value;
  const s = session.value;
  if (s) deriver.sync(s, state.terms, innerTerm.value);
}

const pathParts = computed(() => splitPreviewPath(currentPath.value));
const dirParts = computed(() => splitPreviewDir(pathParts.value.dir));
const isPdf = computed(() => category.value === "pdf");

const textLines = computed(() => {
  syncDeriver();
  return session.value?.mode === "text" ? deriver.textLines : [];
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

/** Fast count from the incremental index; the full projected hit list is only
 *  materialised when the hits / distribution panel is actually open. */
const hitCount = computed(() => {
  syncDeriver();
  return deriver.hits.length;
});
const hits = computed<PreviewHit[]>(() => {
  syncDeriver();
  const s = session.value;
  if (!s) return [];
  const total = s.mode === "table" ? s.rows.length : deriver.textLines.length;
  return deriver.projectHits(total);
});
const phraseRows = computed(() => {
  syncDeriver();
  return state.terms.length >= 2 ? Array.from(deriver.phrases) : [];
});
const coocTerms = computed(() => coocByLine(phraseRows.value));
const visibleHits = computed(() =>
  onlyCooc.value && state.terms.length >= 2
    ? filterCoocHits(hits.value, phraseRows.value)
    : hits.value,
);
const panelSummary = computed(() => {
  if (state.terms.length < 2) return tr("previewToolsNeedTwoTerms");
  return tr("previewToolsSummary", { n: hitCount.value, m: phraseRows.value.length });
});
const innerTotal = computed(() => {
  syncDeriver();
  return deriver.innerTotal;
});
const navCountLabel = computed(() => {
  const total = hitCount.value;
  const cur = outerMatch.value >= 0 && outerMatch.value < total ? outerMatch.value + 1 : 0;
  return cur + "/" + total;
});
const findCountLabel = computed(() => {
  const total = innerTotal.value;
  const cur = innerMatch.value >= 0 && innerMatch.value < total ? innerMatch.value + 1 : 0;
  return cur + "/" + total;
});
const hitList = computed(() => visibleHits.value.slice(0, PREVIEW_LIST_MAX));

// ---- virtual windowing: DOM bounded by viewport + overscan --------------
const rowHeight = computed(() =>
  session.value?.mode === "table" ? TABLE_ROW_H : previewWrapPref.value ? wrapRowHeight.value : TEXT_ROW_H,
);
const totalRows = computed(() => {
  syncDeriver();
  const s = session.value;
  return s ? (s.mode === "table" ? s.rows.length : deriver.textLines.length) : 0;
});
const visRange = computed(() =>
  virtualRange(totalRows.value, scrollTop.value, viewportHeight.value, rowHeight.value, OVERSCAN_ROWS),
);
const visibleStart = computed(() => visRange.value.start);
const visibleTextLines = computed(() => {
  syncDeriver();
  if (session.value?.mode !== "text") return [];
  return deriver.textLines.slice(visRange.value.start, visRange.value.end);
});
const visibleRowIndices = computed(() => {
  const s = session.value;
  if (!s || s.mode !== "table") return [];
  const out: number[] = [];
  for (let i = visRange.value.start; i < visRange.value.end; i++) out.push(i);
  return out;
});
const textSpacers = computed(() => virtualSpacers(totalRows.value, visRange.value, rowHeight.value));
const textTopSpacer = computed(() => textSpacers.value.top);
const textBottomSpacer = computed(() => textSpacers.value.bottom);
const tableSpacers = computed(() =>
  tableVirtualSpacers(totalRows.value, visRange.value, headerRow.value, TABLE_ROW_H),
);
const headerOutside = computed(() => session.value?.mode === "table" && tableSpacers.value.headerOutside);
/** #340: every logical line holding an outer hit, derived from deriver.hits. */
const hitLines = computed(() => {
  syncDeriver();
  return hitLinesOf(deriver.hits);
});
/** #341: data columns to render; all-empty columns are folded away. */
const visibleCols = computed(() => {
  version.value;
  const s = session.value;
  return s && s.mode === "table" ? visibleColumns(s.cols, s.nonEmptyCols) : [];
});
const tableColSpan = computed(() => Math.max(1, visibleCols.value.length + 1));

// ---- minimap: window-sized slices along the body's right edge (#343) ------
function bumpMinimap(): void {
  minimapTick.value++;
}
const minimapVisible = computed(() => {
  version.value;
  const s = session.value;
  return !!s && (s.loading || hits.value.length > 0);
});
const minimapWindowRows = computed(() => {
  version.value;
  minimapTick.value;
  const s = session.value;
  const total = totalRows.value;
  const body = bodyEl.value;
  if (!s || total <= 0 || !body) return 0;
  const probe = s.mode === "table"
    ? body.querySelector<HTMLElement>(".pv-table tbody tr:not(.pv-vspacer)")
    : body.querySelector<HTMLElement>(".pl");
  const measured = probe?.getBoundingClientRect().height ?? 0;
  const fallback = minimapFallbackRowHeight(s.mode);
  return windowRowsOf(body.clientHeight, measured > 0 ? measured : fallback, total);
});
const miniSlices = computed<MinimapSlice[]>(() => {
  version.value;
  const s = session.value;
  return minimapSlices(s?.loading ? 0 : totalRows.value, minimapWindowRows.value, hits.value);
});
const miniPeak = computed(() => Math.max(...miniSlices.value.map((x) => x.n), 1));
const miniCurrentIndex = computed(() => {
  const h = outerMatch.value >= 0 ? hits.value[outerMatch.value] : undefined;
  const wr = minimapWindowRows.value;
  if (!h || wr <= 0 || miniSlices.value.length === 0 || miniSlices.value[0].loading) return -1;
  return Math.min(miniSlices.value.length - 1, Math.max(0, Math.floor((h.line - 1) / wr)));
});
const miniViewportStyle = computed(() => {
  scrollTop.value;
  viewportHeight.value;
  minimapTick.value;
  const body = bodyEl.value;
  const sh = body?.scrollHeight ?? 0;
  const ch = body?.clientHeight ?? viewportHeight.value;
  const frac = sh > 0 ? Math.min(1, ch / sh) : 1;
  const max = Math.max(0, sh - ch);
  const ratio = max > 0 ? Math.min(1, Math.max(0, scrollTop.value / max)) : 0;
  return {
    top: (ratio * (1 - frac) * 100) + "%",
    height: (Math.max(frac, 0.04) * 100) + "%",
  };
});
function miniBarWidth(slice: MinimapSlice): string {
  return Math.round((slice.n / miniPeak.value) * 100) + "%";
}
function miniSliceTitle(slice: MinimapSlice): string {
  return slice.loading
    ? tr("previewMinimapLoading")
    : tr("previewToolsSliceTitle", {
        from: slice.fromLine,
        to: slice.toLine,
        step: minimapWindowRows.value,
        n: slice.n,
      });
}
function jumpToSlice(slice: MinimapSlice): void {
  const first = hits.value.find((h) => h.line >= slice.fromLine && h.line <= slice.toLine);
  if (first) showMatch(first.index);
}

// ---- progress strip (derived from session state, no event stream) -------
function progressStage(): PreviewProgressStage {
  const s = session.value;
  if (!s) return "reading";
  const hasContent = s.mode === "table" ? s.rows.length > 0 : s.text !== "";
  return progressContext(s.mode, s.source, hasContent, locating.value).stage;
}
function progressLoaded(): number {
  const s = session.value;
  if (!s) return 0;
  return s.mode === "table" ? s.rows.length : s.source === "disk" ? (s.nextOffset ?? s.totalBytes ?? 0) : 0;
}
function progressTotal(): number | null {
  const s = session.value;
  if (!s) return null;
  return s.mode === "table" ? s.totalRows : s.source === "disk" ? s.totalBytes : null;
}
const progressView = computed(() => {
  version.value; // session state is mutated in place; each load bump refreshes it
  const s = session.value;
  return derivePreviewProgress({
    active: !!s?.loading,
    shown: progressShown.value,
    stage: progressStage(),
    unit: s?.mode === "table" ? "rows" : "bytes",
    loaded: progressLoaded(),
    total: progressTotal(),
    previousPercent: priorPercent.value,
  });
});
watch(progressView, (v) => {
  if (v.percent != null) priorPercent.value = v.percent;
});
const progressStageLabel = computed(() => tr(STAGE_KEYS[progressView.value.stage]));
const progressCountLabel = computed(() => {
  const v = progressView.value;
  if (!v.visible) return "";
  if (v.unit === "rows") {
    return v.percent !== null && v.total !== null
      ? tr("previewProgressRows", { loaded: v.loaded.toLocaleString(), total: v.total.toLocaleString(), pct: v.percent })
      : v.loaded > 0 ? tr("previewProgressLoadedRows", { loaded: v.loaded.toLocaleString() }) : "";
  }
  return v.percent !== null && v.total !== null
    ? tr("previewProgressBytes", { loaded: formatProgressBytes(v.loaded), total: formatProgressBytes(v.total), pct: v.percent })
    : v.loaded > 0 ? tr("previewProgressLoadedBytes", { loaded: formatProgressBytes(v.loaded) }) : "";
});

function beginProgressActivity(): void {
  window.clearTimeout(progressHideTimer);
  progressHideTimer = undefined;
  if (progressShown.value || progressTimer !== undefined) return;
  progressTimer = window.setTimeout(() => {
    progressTimer = undefined;
    progressShown.value = true;
  }, PREVIEW_PROGRESS_DELAY_MS);
}
/** Short debounce keeps the strip stable across consecutive loadMore calls
 *  (e.g. locate / nextMatch) instead of flickering between windows. */
function endProgressActivity(): void {
  window.clearTimeout(progressHideTimer);
  progressHideTimer = window.setTimeout(() => {
    progressHideTimer = undefined;
    window.clearTimeout(progressTimer);
    progressTimer = undefined;
    progressShown.value = false;
    priorPercent.value = null;
  }, 80);
}
function cancelProgress(): void {
  window.clearTimeout(progressTimer);
  window.clearTimeout(progressHideTimer);
  progressTimer = undefined;
  progressHideTimer = undefined;
  progressShown.value = false;
  priorPercent.value = null;
}

// ---- hit / find navigation over the full incrementally-derived index -----
function bodyMarks(selector: string): HTMLElement[] {
  const body = bodyEl.value;
  return body ? Array.from(body.querySelectorAll<HTMLElement>(selector)) : [];
}
function ringMarks(): void {
  syncDeriver();
  const outside = headerOutside.value;
  const hdrLine = headerRow.value + 1;
  const headerHitCount = outside
    ? deriver.firstHitAtLine(hdrLine + 1) - deriver.firstHitAtLine(hdrLine)
    : 0;
  const firstHitAtHeader = deriver.firstHitAtLine(hdrLine);
  const firstHitAtVisible = deriver.firstHitAtLine(visRange.value.start + 1);
  const marks = bodyMarks("mark.pv-hit");
  if (outerMatch.value >= deriver.hits.length) outerMatch.value = deriver.hits.length - 1;
  marks.forEach((m, i) =>
    m.classList.toggle(
      "pv-current",
      renderedMarkOrdinal(i, headerHitCount, firstHitAtHeader, firstHitAtVisible) === outerMatch.value,
    ),
  );

  const headerInnerCount = outside
    ? deriver.firstInnerAtLine(hdrLine + 1) - deriver.firstInnerAtLine(hdrLine)
    : 0;
  const firstInnerAtHeader = deriver.firstInnerAtLine(hdrLine);
  const firstInnerAtVisible = deriver.firstInnerAtLine(visRange.value.start + 1);
  const inner = bodyMarks("mark.pv-inner");
  if (innerMatch.value >= deriver.innerTotal) innerMatch.value = deriver.innerTotal - 1;
  inner.forEach((m, i) =>
    m.classList.toggle(
      "pv-inner-current",
      renderedMarkOrdinal(i, headerInnerCount, firstInnerAtHeader, firstInnerAtVisible) === innerMatch.value,
    ),
  );
}
function scrollToLine(line: number): void {
  const body = bodyEl.value;
  if (!body) return;
  const h = rowHeight.value;
  // The external sticky header reserves one extra TABLE_ROW_H (25px) band above the
  // visible rows, so line offsets shift by TABLE_ROW_H whenever it is pinned.
  const headerOffset = session.value?.mode === "table" && headerOutside.value ? TABLE_ROW_H : 0;
  body.scrollTop = Math.max(0, (line - 1) * h - body.clientHeight / 2 + h / 2 + headerOffset);
  scrollTop.value = body.scrollTop;
}
function showMatch(idx: number): void {
  syncDeriver();
  const list = deriver.hits;
  if (list.length === 0) {
    outerMatch.value = -1;
    return;
  }
  outerMatch.value = Math.min(Math.max(idx, 0), list.length - 1);
  scrollToLine(list[outerMatch.value].line);
  nextTick(() => ringMarks());
}
function showInnerMatch(idx: number): void {
  syncDeriver();
  const lines = deriver.innerHitLines;
  if (lines.length === 0) {
    innerMatch.value = -1;
    return;
  }
  innerMatch.value = Math.min(Math.max(idx, 0), lines.length - 1);
  scrollToLine(lines[innerMatch.value]);
  nextTick(() => ringMarks());
}
function jumpToLine(line: number): void {
  syncDeriver();
  const hit = deriver.hits.find((h) => h.line === line);
  if (hit) showMatch(hit.index);
}
/** #340: select a logical line on click and focus the body for ↑/↓. */
function selectLine(line: number): void {
  selectedLine.value = line;
  bodyEl.value?.focus({ preventScroll: true });
}
function onBodyKeydown(e: KeyboardEvent): void {
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
  const target = e.target;
  if (target instanceof HTMLElement && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName))) return;
  const total = totalRows.value;
  if (total === 0) return;
  e.preventDefault();
  const next = stepSelectedLine(selectedLine.value, e.key === "ArrowDown" ? 1 : -1, total);
  selectedLine.value = next;
  if (next !== null) scrollToLine(next);
}
function toggleToolPanel(): void {
  toolOpen.value = !toolOpen.value;
  nextTick(bumpMinimap);
}
function toggleOnlyCooc(): void {
  onlyCooc.value = !onlyCooc.value;
}
function toggleDefaultOpen(): void {
  previewPanelDefaultOpenPref.value = !previewPanelDefaultOpenPref.value;
  persistUiPrefs();
}

async function loadMore(s: PreviewSession): Promise<boolean> {
  const my = loadSeq;
  const req = planLoad(s);
  if (req.kind === "idle") return false;
  beginLoad(s);
  beginProgressActivity();
  bump();
  try {
    const res =
      req.kind === "table"
        ? await previewTable(s.path, req.row)
        : await preview(s.path, req.offset);
    if (s.superseded || my !== loadSeq) return false;
    const trans =
      req.kind === "table"
        ? applyTableWindow(s, res as TablePreviewOut)
        : applyChunk(s, res as PreviewOut);
    if (trans.render.kind === "replace-text") outerMatch.value = -1;
    bump();
    await nextTick();
    if (!s.superseded) ringMarks();
    return trans.render.kind === "append-text" || trans.render.kind === "replace-text" || trans.render.kind === "append-table";
  } catch (e) {
    if (s.superseded || my !== loadSeq) return false;
    console.error("preview load failed", e);
    fail(s, e);
    bump();
    return false;
  } finally {
    endLoad(s);
    if (!s.superseded && my === loadSeq) {
      bump();
      endProgressActivity();
    } else {
      cancelProgress();
    }
  }
}

/** Background match location: never awaited by open(), so the first window
 *  paints immediately even when the match is near the end of a huge file. */
async function locateFirstMatch(s: PreviewSession): Promise<void> {
  const my = loadSeq;
  try {
    syncDeriver();
    while (deriver.hits.length === 0 && canLoad(s)) {
      await loadMore(s);
      if (s.superseded || my !== loadSeq) return;
      syncDeriver();
    }
    if (s.superseded || my !== loadSeq) return;
    if (deriver.hits.length > 0) showMatch(0);
  } finally {
    if (!s.superseded && my === loadSeq) locating.value = false;
  }
}
function prevMatch(): void {
  syncDeriver();
  const count = deriver.hits.length;
  if (count === 0) return;
  showMatch(prevMatchTarget(outerMatch.value, count));
}
async function nextMatch(): Promise<void> {
  const s = session.value;
  if (!s) return;
  const my = loadSeq;
  syncDeriver();
  const next = nextMatchTarget(outerMatch.value);
  while (next >= deriver.hits.length && canLoad(s)) {
    await loadMore(s);
    if (s.superseded || my !== loadSeq) return;
    syncDeriver();
  }
  const count = deriver.hits.length;
  if (count === 0) return;
  showMatch(wrapMatch(next, count));
}
function innerPrev(): void {
  syncDeriver();
  const count = deriver.innerTotal;
  if (count === 0) return;
  showInnerMatch(innerMatch.value <= 0 ? count - 1 : innerMatch.value - 1);
}
async function innerNext(): Promise<void> {
  const s = session.value;
  if (!s) return;
  const my = loadSeq;
  syncDeriver();
  const next = innerMatch.value < 0 ? 0 : innerMatch.value + 1;
  while (next >= deriver.innerTotal && canLoad(s)) {
    await loadMore(s);
    if (s.superseded || my !== loadSeq) return;
    syncDeriver();
  }
  const count = deriver.innerTotal;
  if (count === 0) return;
  showInnerMatch(next >= count ? 0 : next);
}
function applyInnerTerm(term: string): void {
  if (term === innerTerm.value) return;
  innerTerm.value = term;
  innerMatch.value = -1;
  bump();
  nextTick(() => {
    syncDeriver();
    if (deriver.innerTotal > 0) showInnerMatch(0);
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
function measureWrapHeight(): void {
  if (!previewWrapPref.value || session.value?.mode !== "text") return;
  const body = bodyEl.value;
  if (!body) return;
  const rows = Array.from(body.querySelectorAll<HTMLElement>(".pl"));
  if (rows.length === 0) return;
  let sum = 0;
  for (const r of rows) sum += r.getBoundingClientRect().height;
  const avg = sum / rows.length;
  if (Number.isFinite(avg) && avg > 0 && Math.abs(avg - wrapRowHeight.value) > 2) {
    wrapRowHeight.value = Math.min(400, Math.max(TEXT_ROW_H, avg));
  }
}
function maybePrefetch(s: PreviewSession): void {
  if (!canLoad(s)) return;
  const total = totalRows.value;
  if (total === 0) return;
  const prefetch = Math.max(60, Math.ceil(viewportHeight.value / rowHeight.value));
  if (visRange.value.end >= total - prefetch) void loadMore(s);
}
function onBodyScroll(): void {
  const s = session.value;
  const body = bodyEl.value;
  if (!s || !body || s.superseded) return;
  scrollTop.value = body.scrollTop;
  maybePrefetch(s);
}
function onResize(): void {
  if (bodyEl.value) viewportHeight.value = bodyEl.value.clientHeight;
  bumpMinimap();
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
/** Serial config queue for pure preview UI preferences (#139 / #343): both
 *  fields are written together so concurrent toggles never clobber each other. */
function persistUiPrefs(): void {
  uiPrefsPersist = uiPrefsPersist
    .then(async () => {
      const cfg = await configGet();
      cfg.preview_wrap = previewWrapPref.value;
      cfg.preview_panel_default_open = previewPanelDefaultOpenPref.value;
      await configSet(cfg);
    })
    .catch((e) => console.error("preview prefs persist failed", e));
}
function toggleWrap(): void {
  const s = session.value;
  const body = bodyEl.value;
  if (!s || s.mode !== "text" || !body) return;
  const bodyTop = body.getBoundingClientRect().top;
  const els = Array.from(body.querySelectorAll<HTMLElement>(".pl"));
  const idx = els.findIndex((pl) => pl.getBoundingClientRect().bottom > bodyTop);
  const anchor = idx >= 0 ? els[idx] : null;
  const anchorLine = anchor ? Number(anchor.dataset.pvLine) : 0;
  const anchorTop = anchor ? anchor.getBoundingClientRect().top - bodyTop : 0;
  previewWrapPref.value = !previewWrapPref.value;
  nextTick(() => {
    body.scrollLeft = 0;
    if (anchorLine) {
      const nextAnchor = Array.from(body.querySelectorAll<HTMLElement>(".pl"))
        .find((pl) => Number(pl.dataset.pvLine) === anchorLine);
      if (nextAnchor) body.scrollTop += nextAnchor.getBoundingClientRect().top - bodyTop - anchorTop;
    }
    scrollTop.value = body.scrollTop;
    measureWrapHeight();
  });
  persistUiPrefs();
  nextTick(bumpMinimap);
}
function switchMode(mode: "text" | "table"): void {
  const s = session.value;
  if (!s || s.mode === mode) return;
  void open(currentPath.value, ext.value, mode);
}

/** Backend category_for_path value carried on the selected search Hit; the
 *  frontend never maintains its own extension->format table. */
function categoryForPath(path: string): string | undefined {
  const selected = state.rows[state.selectedIndex];
  if (selected && selected.path === path) return selected.category;
  return state.rows.find((r) => r.path === path)?.category
    ?? state.hits.find((r) => r.path === path)?.category;
}

/** extName is kept for the App.vue open(path, ext, mode?) signature; preview
 *  classification comes from the backend category_for_path value on Hit. */
async function open(path: string, extName: string, mode?: "text" | "table"): Promise<void> {
  const old = session.value;
  if (old) supersede(old);
  const my = ++loadSeq;
  cancelProgress();
  locating.value = false;
  const cat = categoryForPath(path) ?? "";
  const hint = previewClassification(cat);
  const view = mode ?? hint.defaultMode;
  currentPath.value = path;
  ext.value = extName;
  category.value = cat;
  canTable.value = hint.canTable;
  actionsError.value = "";
  findDraft.value = "";
  innerTerm.value = "";
  innerMatch.value = -1;
  outerMatch.value = -1;
  selectedLine.value = null;
  toolOpen.value = previewPanelDefaultOpenPref.value;
  onlyCooc.value = false;
  scrollTop.value = 0;
  wrapRowHeight.value = TEXT_ROW_H;
  window.clearTimeout(pvFindTimer);
  const s = openPreview(path, view);
  s.source = hint.initialSource;
  session.value = s;
  deriver.sync(s, state.terms, innerTerm.value);
  bump();
  await nextTick();
  if (my !== loadSeq) return;
  if (bodyEl.value) bodyEl.value.scrollTop = 0;
  nextTick(bumpMinimap);
  await loadMore(s);
  nextTick(bumpMinimap);
  if (my !== loadSeq || s.superseded) return;
  // First window is on screen; match location streams in the background.
  locating.value = true;
  void locateFirstMatch(s);
}

watch(
  () => [state.terms, innerTerm.value],
  () => {
    if (!session.value) return;
    bump();
    nextTick(() => {
      syncDeriver();
      ringMarks();
      if (outerMatch.value < 0 && deriver.hits.length > 0) showMatch(0);
    });
  },
);
watch(version, () => {
  nextTick(() => {
    ringMarks();
    measureWrapHeight();
    bumpMinimap();
  });
});
/** Virtual window re-renders on scroll; re-apply the blue ring to the newly
 *  rendered marks so long jumps (hit list / minimap / F3) keep it visible. */
watch(visRange, () => {
  nextTick(() => ringMarks());
});
watch(bodyEl, (el) => {
  bodyResizeObserver?.disconnect();
  bodyResizeObserver = undefined;
  if (el && typeof ResizeObserver !== "undefined") {
    bodyResizeObserver = new ResizeObserver(() => onResize());
    bodyResizeObserver.observe(el);
    onResize();
  }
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
  onResize();
  window.addEventListener("resize", onResize);
  document.addEventListener("keydown", onF3);
});
onBeforeUnmount(() => {
  bodyResizeObserver?.disconnect();
  bodyResizeObserver = undefined;
  window.removeEventListener("resize", onResize);
  document.removeEventListener("keydown", onF3);
  cancelProgress();
  window.clearTimeout(pvFindTimer);
});

defineExpose({ open });
</script>