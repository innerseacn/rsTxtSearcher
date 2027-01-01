<template>
  <header id="search-bar">
    <input id="q" ref="qInput" v-model="draft" type="text" autocomplete="off" spellcheck="false" :placeholder="tr('searchPlaceholder')" @keydown="onQueryKeydown" @input="onQueryInput" />
    <button id="q-go" ref="qGo" type="button" :title="tr('searchBtn')" :aria-label="tr('searchBtn')" @click="commitSearch">{{ tr("searchBtn") }}</button>
    <button id="q-help" ref="qHelpBtn" type="button" :title="tr('helpBtn')" :aria-label="tr('helpBtn')" :aria-expanded="helpOpen ? 'true' : 'false'" @click.stop="toggleHelp">?</button>
    <div id="mode-switch" role="tablist">
      <button v-for="m in modes" :key="m.id" type="button" :data-mode="m.id" :class="{ active: state.mode === m.id }" :disabled="m.disabled" :title="m.disabled ? tr('modeRegexTip') : undefined" @click="onModeClick(m)">{{ tr(m.key) }}</button>
    </div>
    <button id="nav-settings" type="button" title="settings" aria-label="settings" :aria-expanded="settingsOpen ? 'true' : 'false'" :class="{ active: settingsOpen }" @click="toggleSettings">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
        <circle cx="12" cy="12" r="3.2" />
        <path d="M19.1 14.6a1.5 1.5 0 0 0 .3 1.65l.06.06a1.82 1.82 0 1 1-2.57 2.57l-.06-.06a1.5 1.5 0 0 0-1.65-.3 1.5 1.5 0 0 0-.91 1.37v.17a1.82 1.82 0 1 1-3.64 0v-.09a1.5 1.5 0 0 0-.98-1.37 1.5 1.5 0 0 0-1.65.3l-.06.06A1.82 1.82 0 1 1 4.4 16.4l.06-.06a1.5 1.5 0 0 0 .3-1.65 1.5 1.5 0 0 0-1.37-.91h-.17a1.82 1.82 0 1 1 0-3.64h.09a1.5 1.5 0 0 0 1.37-.98 1.5 1.5 0 0 0-.3-1.65L4.4 7.45A1.82 1.82 0 1 1 6.97 4.88l.06.06a1.5 1.5 0 0 0 1.65.3h.07a1.5 1.5 0 0 0 .91-1.37v-.17a1.82 1.82 0 0 1 3.64 0v.09a1.5 1.5 0 0 0 .91 1.37 1.5 1.5 0 0 0 1.65-.3l.06-.06A1.82 1.82 0 1 1 19.6 7.4l-.06.06a1.5 1.5 0 0 0-.3 1.65v.07a1.5 1.5 0 0 0 1.37.91h.17a1.82 1.82 0 1 1 0 3.64h-.09a1.5 1.5 0 0 0-1.37.91z" />
      </svg>
    </button>
    <div id="syntax-help" ref="helpPop" :hidden="!helpOpen" :style="helpStyle">
      <div class="sh-title">{{ tr("helpTitle") }}</div>
      <div class="sh-sec">{{ tr("helpOpSec") }}</div>
      <ul class="sh-ops">
        <li v-for="op in helpOps" :key="op[0]"><span class="sh-op">{{ op[0] }}</span><span>{{ tr(op[1]) }}</span></li>
      </ul>
      <div v-for="k in helpNotes" :key="k" class="sh-note">{{ tr(k) }}</div>
      <div class="sh-sec">{{ tr("helpExamples") }}</div>
      <div class="sh-ex">
        <button v-for="ex in helpExamples" :key="ex[0]" type="button" @click="insertHelpExample(tr(ex[0]))">
          <span class="q">{{ tr(ex[0]) }}</span><span class="d">{{ tr(ex[1]) }}</span>
        </button>
      </div>
      <div v-for="k in helpEndNotes" :key="k" class="sh-note">{{ tr(k) }}</div>
    </div>
    <div id="query-feedback" role="status" aria-live="polite" :hidden="!feedbackVisible" :class="{ error: feedbackError }">
      <template v-if="feedbackError"><span>{{ feedbackErrorText }}</span></template>
      <template v-else>
        <template v-if="explainSummary">
          <span class="fb-summary">{{ explainSummary }}</span>
          <span v-if="feedbackHintText" class="fb-hint">{{ feedbackHintText }}</span>
          <template v-if="explainLines.length > 1">
            <button type="button" class="fb-toggle" @click="explainExpanded = !explainExpanded">{{ explainExpanded ? tr("explainCollapse") : tr("explainExpand") }}</button>
            <div class="fb-detail" :hidden="!explainExpanded">
              <div v-for="(line, i) in explainLines" :key="i" class="fb-line" :style="{ paddingLeft: (line.depth * 14) + 'px' }">{{ line.text }}</div>
            </div>
          </template>
        </template>
        <span v-else-if="feedbackHintText">{{ feedbackHintText }}</span>
      </template>
    </div>
  </header>

  <div id="progress-bar" :hidden="!progress">
    <div id="progress-fill" :class="progressFillClass" :style="{ width: progressWidth }"></div>
    <span id="progress-text">{{ progressText }}</span>
    <button v-if="canCancelProgress(progress)" id="progress-cancel" type="button" :disabled="cancellingScan" :title="tr('cancelScan')" :aria-label="tr('cancelScan')" @click="onCancelScan">{{ tr("cancelScan") }}</button>
  </div>

  <div id="content" ref="contentEl">
    <section id="main-view">
      <div id="filter-bar">
        <input id="f-name" ref="nameInput" type="text" autocomplete="off" spellcheck="false" v-model="nameDraft" :placeholder="tr('filterNamePlaceholder')" @input="onNameInput" />
        <input id="f-path" ref="pathInput" type="text" autocomplete="off" spellcheck="false" v-model="pathDraft" :placeholder="tr('filterPathPlaceholder')" @input="onPathInput" />
        <div class="fcap-wrap" id="filter-anchor" ref="filterWrap" @mouseenter="onFilterWrapEnter" @mouseleave="onFilterWrapLeave">
          <button id="f-toggle" ref="filterToggle" type="button" class="fcap" :class="{ on: filterCount > 0, pinned: pinned && filterOpen }" :aria-expanded="filterOpen ? 'true' : 'false'" aria-controls="filter-panel" @click="onFilterToggleClick">
            <span id="f-toggle-label">{{ tr("filterToggle") }}</span>
            <span class="fcap-sum" id="f-toggle-sum">{{ filterCount > 0 ? tr("fcapN", { n: filterCount }) : tr("fcapAll") }}</span>
            <span class="fcap-badge" id="f-badge" :hidden="filterCount === 0">{{ filterCount }}</span>
            <span class="fcap-caret" aria-hidden="true">▾</span>
          </button>
          <div id="filter-panel" ref="filterPanel" class="fp-pop" v-show="filterVisible" :class="{ closing: filterClosing }">
            <div class="ftabs" role="tablist">
              <button v-for="tab in tabs" :key="tab.id" :id="'f-tab-' + tab.id" class="ftab" :class="{ active: activeTab === tab.id }" type="button" role="tab" :aria-selected="activeTab === tab.id ? 'true' : 'false'" :aria-controls="'f-pane-' + tab.id" @mouseenter="switchFilterTab(tab.id)" @focus="switchFilterTab(tab.id)" @click="switchFilterTab(tab.id)">{{ tr(tab.key) }}</button>
            </div>
            <div class="ftabpane" id="f-pane-name" role="tabpanel" aria-labelledby="f-tab-name" v-show="activeTab === 'name'">
              <div class="fgroup">
                <h3 id="f-panel-groups">{{ tr("filterPanelGroups") }}</h3>
                <div class="fgroup-body">
                  <label class="frow"><input id="f-name-case" type="checkbox" :checked="state.filters.nameCase" @change="setFilterBool('nameCase', $event)" /><span id="f-label-case">{{ tr("filterCaseSensitive") }}</span></label>
                  <label class="frow"><input id="f-name-glob" type="checkbox" :checked="state.filters.nameGlob" @change="setFilterBool('nameGlob', $event)" /><span id="f-label-glob">{{ tr("filterGlob") }}</span></label>
                  <label class="frow"><input id="f-name-exclude" type="checkbox" :checked="state.filters.nameExclude" @change="setFilterBool('nameExclude', $event)" /><span id="f-label-name-exclude">{{ tr("filterExcludeName") }}</span></label>
                  <label class="frow"><input id="f-path-exclude" type="checkbox" :checked="state.filters.pathExclude" @change="setFilterBool('pathExclude', $event)" /><span id="f-label-path-exclude">{{ tr("filterExcludePath") }}</span></label>
                </div>
              </div>
            </div>
            <div class="ftabpane" id="f-pane-kind" role="tabpanel" aria-labelledby="f-tab-kind" v-show="activeTab === 'kind'">
              <div class="fgroup">
                <h3 id="f-panel-kind">{{ tr("filterPanelKind") }}</h3>
                <div class="fgroup-body">
                  <label class="frow"><input id="f-groups-exclude" type="checkbox" :checked="state.filters.groupsExclude" @change="setFilterBool('groupsExclude', $event)" /><span id="f-label-groups-exclude">{{ tr("filterExcludeGroups") }}</span></label>
                  <div class="fchecks" id="f-groups">
                    <label v-for="g in EXT_GROUP_KEYS" :key="g" class="fcheck"><input type="checkbox" :checked="state.filters.groups.includes(g)" @change="toggleGroup(g, $event)" /><span>{{ groupText(g) }}</span></label>
                  </div>
                  <div class="fext">
                    <label class="frow"><input id="f-exts-exclude" type="checkbox" :checked="state.filters.extsExclude" @change="setFilterBool('extsExclude', $event)" /><span id="f-label-exts-exclude">{{ tr("filterExcludeExts") }}</span></label>
                    <div class="fext-head">
                      <input id="f-ext-search" type="text" autocomplete="off" spellcheck="false" v-model="extSearchTerm" :placeholder="tr('filterExtSearch')" />
                      <button id="f-ext-all" type="button" @click="extSelectAll">{{ tr("filterExtAll") }}</button>
                      <button id="f-ext-none" type="button" @click="extClear">{{ tr("filterExtNone") }}</button>
                    </div>
                    <div class="fext-list" id="f-ext-list">
                      <span v-if="extCountsAll.length === 0" class="fext-empty">{{ tr("filterExtNoneInResults") }}</span>
                      <label v-for="e in extCountsShown" :key="e.ext" class="fcheck"><input type="checkbox" :checked="state.filters.exts.includes(e.ext)" @change="toggleExt(e.ext, $event)" /><span>.{{ e.ext }}</span><span class="fext-n">{{ tr("filterExtCount", { n: e.n }) }}</span></label>
                    </div>
                  </div>
                </div>
              </div>
            </div>
            <div class="ftabpane" id="f-pane-time" role="tabpanel" aria-labelledby="f-tab-time" v-show="activeTab === 'time'">
              <div class="fgroup">
                <h3 id="f-panel-time">{{ tr("filterPanelTime") }}</h3>
                <div class="fgroup-body">
                  <select id="f-time" class="f-select" :value="state.filters.timePreset" @change="onTimePreset">
                    <option v-for="v in timeOptions" :key="v" :value="v">{{ timeText(v) }}</option>
                  </select>
                  <div class="frow">
                    <span id="f-time-from-label">{{ tr("timeFrom") }}</span><input id="f-time-from" type="date" :value="state.filters.timeFrom" @change="onTimeFrom" />
                    <span id="f-time-to-label">{{ tr("timeTo") }}</span><input id="f-time-to" type="date" :value="state.filters.timeTo" @change="onTimeTo" />
                  </div>
                  <label class="frow"><input id="f-time-exclude" type="checkbox" :checked="state.filters.timeExclude" @change="setFilterBool('timeExclude', $event)" /><span id="f-label-time-exclude">{{ tr("filterExcludeTime") }}</span></label>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div id="fp-mask" :hidden="!(filterOpen && isDrawerWidth)" @click="setFilterOpen(false)"></div>

      <div id="filter-chips" :hidden="chips.length === 0">
        <span id="filter-chips-list">
          <button v-for="chip in chips" :key="chip.key" type="button" class="fchip" :title="tr('filterChipRemove')" @click="removeChip(chip.key)">{{ chip.label }} ✕</button>
        </span>
        <button id="f-clear-chips" type="button" @click="onClearChips">{{ tr("filterClearAll") }}</button>
      </div>

      <div id="results-area" :style="{ '--col-template': colTemplate, '--grid-min': gridMin + 'px' }">
        <div id="table-viewport">
          <div id="table-scroll">
            <div id="table-grid">
              <div id="table-head">
                <span v-for="col in columns" :key="col.key" :data-sort="col.key" :class="[col.cls, { sorted: state.sort?.key === col.key, asc: state.sort?.key === col.key && state.sort.asc }]" @click="onSort(col.key)"><span class="col-label">{{ tr(col.key) }}</span><span v-if="col.key !== 'size'" class="col-resizer" role="separator" aria-orientation="vertical" @pointerdown.stop.prevent="onColResizeStart($event, col.key)" @dblclick.stop.prevent="resetColWidth(col.key)" @click.stop></span></span>
              </div>
              <div id="table-spacer">
                <div id="table-rows"></div>
              </div>
            </div>
          </div>
          <div id="table-empty" hidden></div>
          <div id="search-overlay" :hidden="!overlayShown">
            <span class="so-spinner" aria-hidden="true"></span>
            <span id="search-overlay-text" role="status" aria-live="polite">{{ tr("searching") }}</span>
          </div>
        </div>
        <div id="col-width-bubble" ref="colBubbleEl" hidden aria-hidden="true"></div>
        <div id="result-action-err" role="alert" :hidden="!resultActionError">{{ resultActionError }}</div>
      </div>
      <div id="result-meta">{{ metaText }}</div>
    </section>

    <div id="splitter" ref="splitterEl" role="separator" tabindex="0" aria-orientation="vertical" aria-controls="main-view" :aria-label="tr('splitterLabel')" aria-valuemin="0" aria-valuemax="100" :aria-valuenow="splitAria"></div>

    <aside id="preview-view">
      <PreviewPane ref="previewRef" />
    </aside>

    <section id="settings-view" ref="settingsViewEl" :hidden="!settingsOpen" :class="{ closing: settingsClosing }">
      <div id="settings-body"><SettingsPanel ref="settingsRef" @saved="onSettingsSaved" @close="toggleSettings" /></div>
    </section>
    <section id="failures-view" ref="failuresViewEl" :hidden="!failuresOpen" :class="{ closing: failuresClosing }">
      <div id="failures-body"><FailuresPanel ref="failuresRef" @close="closeFailuresDrawer" /></div>
    </section>
  </div>

  <footer id="status-bar">
    <span id="status-state">{{ statusText }}</span>
    <button id="failed-badge" ref="failedBadgeEl" type="button" :hidden="!badgeVisible" :class="{ active: failuresOpen }" :aria-expanded="failuresOpen ? 'true' : 'false'" @click="toggleFailures">{{ badgeText }}</button>
    <button id="resume-scan" type="button" :hidden="cancelledCount === null" @click="onResumeScan">{{ tr("resumeScan") }}</button>
  </footer>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from "vue";
import {
  cancelScan,
  configGet,
  explain,
  onLaunchRequest,
  onProgress,
  openFile,
  pendingLaunch,
  revealDir,
  scanNow,
  serviceStatus,
  type LaunchMessage,
  type Progress,
  type Status,
} from "./ipc";
import {
  clearAllFilters,
  cycleSort,
  emptyMessage,
  patch,
  runSearch,
  setFilters,
  state,
} from "./state";
import { applyStaticText, feedbackText, setLang, t, type TKey } from "./i18n";
import { renderInline, renderLines, type Clause } from "./explain";
import { formatMeta } from "./result-view";
import {
  EXT_GROUP_KEYS,
  chipsOf,
  clearChip,
  countActive,
  extCounts,
  groupLabel,
  timeLabel,
  type ChipKey,
  type ExtGroupKey,
  type FilterState,
  type TimePreset,
} from "./filters";
import { VirtualTable } from "./table";
import SettingsPanel from "./components/SettingsPanel.vue";
import FailuresPanel from "./components/FailuresPanel.vue";
import PreviewPane from "./components/PreviewPane.vue";
import { previewPanelDefaultOpenPref, previewWrapPref } from "./ui-prefs";
import { traced } from "./search-profile";
import { CANCEL_NOTICE_MS, canCancelProgress, cancelNoticeText, cancellingText, resolveProgressEvent } from "./scan-cancel";
import { resultActionErrorText, type ResultAction } from "./result-actions";
import { COL_DEFAULT, clampColWidth, colGridMin, colTemplate as buildColTemplate, loadColWidths, saveColWidths, type ColKey, type ColOverrides } from "./col-widths";

type FilterTab = "name" | "kind" | "time";
const tabs: { id: FilterTab; key: TKey }[] = [
  { id: "name", key: "fcapName" },
  { id: "kind", key: "fcapKind" },
  { id: "time", key: "fcapTime" },
];
const modes: { id: "fuzzy" | "precise" | "regex"; key: TKey; disabled?: boolean }[] = [
  { id: "fuzzy", key: "modeFuzzy" },
  { id: "precise", key: "modePrecise" },
  { id: "regex", key: "modeRegex", disabled: true },
];
const columns: { key: ColKey; cls: string }[] = [
  { key: "name", cls: "col-name" },
  { key: "dir", cls: "col-dir" },
  { key: "type", cls: "col-type" },
  { key: "mtime", cls: "col-mtime" },
  { key: "size", cls: "col-size" },
];
const timeOptions: TimePreset[] = ["", "today", "yesterday", "60d"];
const helpOps: [string, TKey][] = [
  ["& ＆", "helpAnd"],
  ["| ｜", "helpOr"],
  ["! ！", "helpNot"],
  ["( ) （）", "helpParen"],
  ["“…” \"\"", "helpPhrase"],
];
const helpNotes: TKey[] = ["helpPriority", "helpFullwidth", "helpSpace", "helpMatchScope"];
const helpExamples: [TKey, TKey][] = [
  ["exAndQ", "exAndD"],
  ["exOrQ", "exOrD"],
  ["exGroupQ", "exGroupD"],
];
const helpEndNotes: TKey[] = ["helpExtNote", "helpFilterHint"];

const langTick = ref(0);
function tr(k: TKey, vars?: Record<string, string | number>): string {
  langTick.value;
  return t(k, vars);
}

const draft = ref(state.query);
const qInput = ref<HTMLInputElement | null>(null);
const qGo = ref<HTMLButtonElement | null>(null);
const qHelpBtn = ref<HTMLButtonElement | null>(null);
const helpPop = ref<HTMLElement | null>(null);
const helpOpen = ref(false);
const helpStyle = ref<Record<string, string>>({ left: "0px", top: "0px" });

const nameInput = ref<HTMLInputElement | null>(null);
const pathInput = ref<HTMLInputElement | null>(null);
const nameDraft = ref(state.filters.name);
const pathDraft = ref(state.filters.path);
const extSearchTerm = ref("");
const filterWrap = ref<HTMLElement | null>(null);
const filterToggle = ref<HTMLButtonElement | null>(null);
const filterPanel = ref<HTMLElement | null>(null);
const filterOpen = ref(false);
const filterVisible = ref(false);
const filterClosing = ref(false);
const pinned = ref(false);
const activeTab = ref<FilterTab>("name");
const isDrawerWidth = ref(false);

const contentEl = ref<HTMLElement | null>(null);
const splitterEl = ref<HTMLElement | null>(null);
const settingsViewEl = ref<HTMLElement | null>(null);
const failuresViewEl = ref<HTMLElement | null>(null);
const failedBadgeEl = ref<HTMLButtonElement | null>(null);

const settingsOpen = ref(false);
const settingsClosing = ref(false);
const failuresOpen = ref(false);
const failuresClosing = ref(false);

const progress = ref<Progress | null>(null);
const cancellingScan = ref(false);
const cancelledCount = ref<number | null>(null);
let cancelNoticeTimer: number | undefined;
const statusState = ref<Status["state"] | "">("");
const statusFailed = ref(0);
const statusUnsupported = ref(0);

const explainClauses = ref<Clause[] | null>(null);
const explainForQuery = ref<string | null>(null);
const explainExpanded = ref(false);
let explainSeq = 0;

const overlayShown = ref(false);
let overlayTimer: number | undefined;

const resultActionError = ref("");
async function onResultAction(action: ResultAction, path: string): Promise<void> {
  resultActionError.value = "";
  try {
    if (action === "openFile") await openFile(path);
    else await revealDir(path);
  } catch (e) {
    resultActionError.value = resultActionErrorText(action, e);
  }
}

let table: VirtualTable | null = null;
const previewRef = ref<{ open: (path: string, ext: string, mode?: "text" | "table") => Promise<void> } | null>(null);
const settingsRef = ref<{ load: () => Promise<void>; refreshStatus: () => void } | null>(null);
const failuresRef = ref<{ open: () => Promise<void>; resetNotices: () => void } | null>(null);

const drawerMq = window.matchMedia("(max-width: 768px)");
const hoverMq = window.matchMedia("(hover: hover) and (pointer: fine)");
isDrawerWidth.value = drawerMq.matches;
const hoverMode = (): boolean => hoverMq.matches && !drawerMq.matches;
const HOVER_INTENT_MS = 120;
const CLOSE_GRACE_MS = 200;
const BRIDGE_PX = 6;
const EXIT_MS = 180;
let hoverIntentTimer: number | undefined;
let closeGraceTimer: number | undefined;
let closeSeq = 0;
let nameTimer: number | undefined;
let pathTimer: number | undefined;
let settingsCloseSeq = 0;
let failuresCloseSeq = 0;

const filterCount = computed(() => countActive(state.filters));
const chips = computed(() => {
  langTick.value;
  return chipsOf(state.filters);
});
const extCountsAll = computed(() => {
  langTick.value;
  return extCounts(state.hits);
});
const extCountsShown = computed(() => {
  const term = extSearchTerm.value.trim().toLowerCase();
  return term === "" ? extCountsAll.value : extCountsAll.value.filter((e) => e.ext.includes(term));
});
function groupText(g: ExtGroupKey): string {
  langTick.value;
  return groupLabel(g);
}
function timeText(p: TimePreset): string {
  langTick.value;
  return timeLabel(p);
}
function setFilterBool(key: keyof FilterState, e: Event): void {
  const checked = (e.target as HTMLInputElement).checked;
  setFilters({ ...state.filters, [key]: checked });
}
function toggleGroup(g: ExtGroupKey, e: Event): void {
  const checked = (e.target as HTMLInputElement).checked;
  const cur = state.filters.groups;
  setFilters({ ...state.filters, groups: checked ? [...cur, g] : cur.filter((x) => x !== g) });
}
function toggleExt(ext: string, e: Event): void {
  const checked = (e.target as HTMLInputElement).checked;
  const cur = state.filters.exts;
  setFilters({ ...state.filters, exts: checked ? [...cur, ext] : cur.filter((x) => x !== ext) });
}
function onTimePreset(e: Event): void {
  setFilters({ ...state.filters, timePreset: (e.target as HTMLSelectElement).value as TimePreset });
}
function onTimeFrom(e: Event): void {
  setFilters({ ...state.filters, timeFrom: (e.target as HTMLInputElement).value });
}
function onTimeTo(e: Event): void {
  setFilters({ ...state.filters, timeTo: (e.target as HTMLInputElement).value });
}
function removeChip(key: ChipKey): void {
  setFilters(clearChip(state.filters, key));
}
function onClearChips(): void {
  clearAllFilters();
}
function extSelectAll(): void {
  const term = extSearchTerm.value.trim().toLowerCase();
  const shown = extCountsAll.value
    .filter((e) => term === "" || e.ext.includes(term))
    .map((e) => e.ext);
  setFilters({ ...state.filters, exts: [...new Set([...state.filters.exts, ...shown])] });
}
function extClear(): void {
  setFilters({ ...state.filters, exts: [] });
}

function setEmpty(msg: string): void {
  const empty = document.getElementById("table-empty");
  if (!empty) return;
  empty.hidden = !msg;
  empty.textContent = msg;
}
function updateEmpty(): void {
  if (state.total === 0) {
    if (!state.loading) setEmpty(emptyMessage());
    return;
  }
  if (state.rows.length === 0 && !state.loading) setEmpty(emptyMessage());
}
const metaText = computed(() => {
  langTick.value;
  if (state.total === 0 || !state.meta) return "";
  let s = formatMeta(state.meta);
  if (!state.sort) s += " · " + t("relevanceNote");
  if (state.loading) s += " · " + t("loading");
  return s;
});

watch(() => state.query, (v) => {
  if (v !== draft.value) draft.value = v;
  resultActionError.value = "";
});
watch(() => state.filters.name, (v) => {
  if (v !== nameDraft.value) nameDraft.value = v;
});
watch(() => state.filters.path, (v) => {
  if (v !== pathDraft.value) pathDraft.value = v;
});
watch(() => [state.rows, state.selectedIndex, state.loading], () => {
  traced("render_table", () => {
    table?.render();
    updateEmpty();
  });
}, { flush: "post" });
watch(() => state.loading, (loading) => {
  if (loading) {
    if (!overlayShown.value && overlayTimer === undefined) {
      overlayTimer = window.setTimeout(() => {
        overlayTimer = undefined;
        if (state.loading) overlayShown.value = true;
      }, 250);
    }
    return;
  }
  window.clearTimeout(overlayTimer);
  overlayTimer = undefined;
  overlayShown.value = false;
});
watch(() => [state.query, state.feedback], () => {
  if (state.feedback?.kind === "error") {
    explainClauses.value = null;
    return;
  }
  refreshExplain();
});

const feedbackError = computed(() => state.feedback?.kind === "error");
const feedbackErrorText = computed(() => {
  langTick.value;
  return state.feedback && state.feedback.kind === "error" ? feedbackText(state.feedback) : "";
});
const feedbackHintText = computed(() => {
  langTick.value;
  return state.feedback ? feedbackText(state.feedback) : "";
});
const explainSummary = computed(() => {
  langTick.value;
  const c = explainClauses.value;
  if (!c || c.length === 0) return "";
  return t("explainSummary") + renderInline(c, (k, vars) => tr(k, vars));
});
const explainLines = computed(() => {
  langTick.value;
  const c = explainClauses.value;
  return c ? renderLines(c, (k, vars) => tr(k, vars)) : [];
});
const feedbackVisible = computed(() => {
  if (feedbackError.value) return true;
  if (explainSummary.value) return true;
  return state.feedback !== null;
});

const statusText = computed(() => {
  langTick.value;
  if (cancelledCount.value !== null) return cancelNoticeText(cancelledCount.value);
  if (statusState.value === "") return "";
  if (statusState.value === "scanning") return t("stateScanning");
  if (statusState.value === "watching") return t("stateWatching");
  if (statusState.value === "watchingOff") return t("stateWatchingOff");
  return t("stateIdle");
});
const badgeVisible = computed(() => statusFailed.value > 0 || statusUnsupported.value > 0);
const badgeText = computed(() => {
  langTick.value;
  if (statusFailed.value > 0 && statusUnsupported.value > 0) return t("failedBadgeMixed", { failed: statusFailed.value, unsupported: statusUnsupported.value });
  if (statusFailed.value > 0) return t("failedBadge", { n: statusFailed.value });
  return t("unsupportedBadgeShort", { n: statusUnsupported.value });
});
const progressFillClass = computed(() => (progress.value && progress.value.files_total != null ? "determinate" : "indeterminate"));
const progressWidth = computed(() => {
  const p = progress.value;
  if (!p || p.files_total == null) return "";
  const total = p.files_total;
  const ratio = total > 0 ? Math.min(1, Math.max(0, p.files_seen / total)) : 1;
  return (ratio * 100).toFixed(1) + "%";
});
const progressText = computed(() => {
  langTick.value;
  if (cancellingScan.value) return cancellingText();
  const p = progress.value;
  if (!p) return "";
  const eta = p.eta_secs != null ? t("etaSuffix", { s: Math.ceil(p.eta_secs) }) : "—";
  const base = { seen: p.files_seen, indexed: p.files_indexed, failed: p.files_failed, unsupported: p.files_unsupported, eta };
  if (p.files_total == null) return t("scanLine", base);
  const total = p.files_total;
  const ratio = total > 0 ? Math.min(1, Math.max(0, p.files_seen / total)) : 1;
  return t("scanLineTotal", { ...base, total, pct: Math.round(ratio * 100) });
});

function refreshExplain(): void {
  if (explainForQuery.value === state.query) return;
  explainForQuery.value = state.query;
  explainExpanded.value = false;
  explainClauses.value = null;
  const q = state.query;
  if (!q.trim()) return;
  if (state.feedback?.kind === "error") return;
  const my = ++explainSeq;
  void explain(q)
    .then((clauses) => {
      if (my !== explainSeq) return;
      explainClauses.value = clauses;
    })
    .catch(() => {
      if (my === explainSeq) explainClauses.value = null;
    });
}

function commitSearch(): void {
  state.query = draft.value;
  void runSearch();
}
function onQueryInput(): void {
  if (!draft.value.trim() && state.query !== "") {
    state.query = "";
    void runSearch();
  }
}
function onQueryKeydown(e: KeyboardEvent): void {
  if (e.key === "Enter") {
    e.preventDefault();
    commitSearch();
  }
}
function onModeClick(m: { id: "fuzzy" | "precise" | "regex"; disabled?: boolean }): void {
  if (m.disabled) return;
  patch({ mode: m.id as "fuzzy" | "precise" });
  commitSearch();
}
const colWidths = ref<ColOverrides>(loadColWidths());
const colTemplate = computed(() => buildColTemplate(colWidths.value));
const gridMin = computed(() => colGridMin(colWidths.value));
const colBubbleEl = ref<HTMLDivElement | null>(null);
const COL_TITLE_KEY: Record<ColKey, TKey> = {
  name: "colName", dir: "colDir", type: "colType", mtime: "colMtime", size: "colSize",
};

function onColResizeStart(e: PointerEvent, key: ColKey): void {
  if (e.button !== 0) return;
  const startX = e.clientX;
  // 自适应列没有固定宽度，从表头单元格实测当前列宽作为拖动起点
  const cell = (e.currentTarget as HTMLElement | null)?.closest("[data-sort]") as HTMLElement | null;
  const startW = cell ? cell.getBoundingClientRect().width : (colWidths.value[key] ?? COL_DEFAULT[key]);
  let moved = false;
  const bubble = colBubbleEl.value;
  const showBubble = (x: number, y: number, width: number): void => {
    if (!bubble) return;
    bubble.textContent = `${tr(COL_TITLE_KEY[key])} · ${width}px`;
    bubble.hidden = false;
    const bw = bubble.offsetWidth;
    const bh = bubble.offsetHeight;
    const left = Math.max(8, Math.min(window.innerWidth - bw - 8, x + 12));
    const top = Math.max(8, Math.min(window.innerHeight - bh - 8, y - 34));
    bubble.style.left = `${left}px`;
    bubble.style.top = `${top}px`;
  };
  showBubble(e.clientX, e.clientY, Math.round(startW));
  const move = (ev: PointerEvent): void => {
    if (ev.clientX !== startX) moved = true;
    const width = clampColWidth(key, startW + ev.clientX - startX);
    colWidths.value = { ...colWidths.value, [key]: width };
    showBubble(ev.clientX, ev.clientY, width);
  };
  const end = (): void => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", end);
    window.removeEventListener("pointercancel", end);
    document.body.classList.remove("col-resizing");
    if (bubble) bubble.hidden = true;
    if (moved) saveColWidths(colWidths.value);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", end);
  window.addEventListener("pointercancel", end);
  document.body.classList.add("col-resizing");
}
function resetColWidth(key: ColKey): void {
  const next: ColOverrides = { ...colWidths.value };
  delete next[key];
  colWidths.value = next;
  saveColWidths(next);
}

function onSort(key: ColKey): void {
  cycleSort(key);
  table?.scrollTopToTop();
}

function positionHelp(): void {
  const pop = helpPop.value;
  const btn = qHelpBtn.value;
  if (!pop || !btn) return;
  const r = btn.getBoundingClientRect();
  const pad = 8;
  const gap = 6;
  const pw = pop.offsetWidth;
  const ph = pop.offsetHeight;
  const maxY = Math.max(pad, window.innerHeight - ph - pad);
  const maxX = Math.max(pad, window.innerWidth - pw - pad);
  let y = r.bottom + gap;
  if (y + ph + pad > window.innerHeight) y = r.top - ph - gap;
  y = Math.min(Math.max(pad, y), maxY);
  const x = Math.min(Math.max(pad, r.left), maxX);
  helpStyle.value = { left: x + "px", top: y + "px" };
}
function toggleHelp(): void {
  helpOpen.value = !helpOpen.value;
  if (helpOpen.value) nextTick(positionHelp);
}
function insertHelpExample(q: string): void {
  draft.value = q;
  state.query = q;
  helpOpen.value = false;
  void runSearch();
}

function cancelHoverIntent(): void {
  window.clearTimeout(hoverIntentTimer);
  hoverIntentTimer = undefined;
}
function cancelCloseGrace(): void {
  window.clearTimeout(closeGraceTimer);
  closeGraceTimer = undefined;
}
function clampFilterPopover(): void {
  const pop = filterPanel.value;
  if (!pop) return;
  pop.style.left = "0px";
  const overflow = pop.getBoundingClientRect().right - window.innerWidth + 8;
  if (overflow > 0) pop.style.left = -overflow + "px";
}
function switchFilterTab(tab: FilterTab): void {
  activeTab.value = tab;
}
function runExitAnimation(el: HTMLElement | null, done: () => void): void {
  if (!el) { done(); return; }
  let finished = false;
  const finish = (e?: AnimationEvent): void => {
    if (finished || (e && e.target !== el)) return;
    finished = true;
    el.removeEventListener("animationend", finish);
    window.clearTimeout(timer);
    done();
  };
  const timer = window.setTimeout(finish, EXIT_MS);
  el.addEventListener("animationend", finish);
}
function setFilterOpen(open: boolean): void {
  if (open) {
    closeSeq++;
    filterOpen.value = true;
    filterVisible.value = true;
    filterClosing.value = false;
    nextTick(() => { clampFilterPopover(); });
    return;
  }
  if (!filterOpen.value) return;
  filterOpen.value = false;
  pinned.value = false;
  cancelHoverIntent();
  cancelCloseGrace();
  const seq = ++closeSeq;
  if (drawerMq.matches) {
    filterClosing.value = true;
    runExitAnimation(filterPanel.value, () => {
      if (seq === closeSeq && !filterOpen.value) {
        filterVisible.value = false;
        filterClosing.value = false;
      }
    });
  } else {
    filterVisible.value = false;
    filterClosing.value = false;
  }
}
function openFilterHover(): void {
  pinned.value = false;
  setFilterOpen(true);
  nextTick(clampFilterPopover);
}
function onFilterWrapEnter(): void {
  cancelCloseGrace();
  if (!hoverMode() || filterOpen.value) return;
  cancelHoverIntent();
  hoverIntentTimer = window.setTimeout(() => {
    hoverIntentTimer = undefined;
    if (!filterOpen.value && hoverMode()) openFilterHover();
  }, HOVER_INTENT_MS);
}
function onFilterWrapLeave(): void {
  cancelHoverIntent();
  if (!hoverMode() || !filterOpen.value || pinned.value || drawerMq.matches) return;
  cancelCloseGrace();
  closeGraceTimer = window.setTimeout(() => {
    closeGraceTimer = undefined;
    if (filterOpen.value && !pinned.value) setFilterOpen(false);
  }, CLOSE_GRACE_MS);
}
function onFilterToggleClick(e: MouseEvent): void {
  const keyboard = e.detail === 0;
  cancelHoverIntent();
  cancelCloseGrace();
  if (!hoverMode() || keyboard) {
    pinned.value = false;
    setFilterOpen(!filterOpen.value);
    if (filterOpen.value) nextTick(clampFilterPopover);
    return;
  }
  if (!filterOpen.value) {
    pinned.value = true;
    setFilterOpen(true);
    nextTick(clampFilterPopover);
  } else {
    pinned.value = !pinned.value;
  }
}
function onNameInput(): void {
  window.clearTimeout(nameTimer);
  const value = nameDraft.value;
  nameTimer = window.setTimeout(() => setFilters({ ...state.filters, name: value }), 250);
}
function onPathInput(): void {
  window.clearTimeout(pathTimer);
  const value = pathDraft.value;
  pathTimer = window.setTimeout(() => setFilters({ ...state.filters, path: value }), 350);
}

async function renderStatus(): Promise<void> {
  try {
    const st = await serviceStatus();
    statusState.value = st.state;
    statusFailed.value = st.failed_total;
    statusUnsupported.value = st.unsupported_total;
  } catch (e) {
    console.error("status failed", e);
  }
}
function showCancelNotice(indexed: number): void {
  cancelledCount.value = indexed;
  window.clearTimeout(cancelNoticeTimer);
  cancelNoticeTimer = window.setTimeout(() => {
    cancelNoticeTimer = undefined;
    cancelledCount.value = null;
  }, CANCEL_NOTICE_MS);
}
function onProgressEvent(p: Progress): void {
  const outcome = resolveProgressEvent(p);
  if (outcome.kind === "running") {
    progress.value = outcome.progress;
    return;
  }
  progress.value = null;
  cancellingScan.value = false;
  if (outcome.kind === "cancelled") showCancelNotice(outcome.indexed);
}
async function onCancelScan(): Promise<void> {
  if (cancellingScan.value || !canCancelProgress(progress.value)) return;
  cancellingScan.value = true;
  try {
    if (!await cancelScan()) cancellingScan.value = false;
  } catch (e) {
    cancellingScan.value = false;
    console.error("cancel scan failed", e);
  }
}
async function onResumeScan(): Promise<void> {
  cancelledCount.value = null;
  window.clearTimeout(cancelNoticeTimer);
  cancelNoticeTimer = undefined;
  try {
    await scanNow();
  } catch (e) {
    console.error("resume scan failed", e);
  }
}
function applyLaunchMessage(message: LaunchMessage): void {
  if (message.kind === "search") {
    if (message.query) draft.value = message.query;
    state.query = draft.value;
    const filters = { ...state.filters };
    if (message.path) filters.path = message.path;
    if (message.ext) filters.exts = [message.ext];
    setFilters(filters);
    if (message.path) pathDraft.value = message.path;
    if (state.query.trim()) void runSearch();
    return;
  }
  const code = message.detail ? message.code + ":" + message.detail : message.code;
  patch({ feedback: { kind: "error", code } });
}

function onSettingsSaved(): void {
  applyStaticText();
  table?.render();
  updateEmpty();
  void renderStatus();
}
function openSettingsDrawer(): void {
  settingsCloseSeq++;
  settingsClosing.value = false;
  settingsOpen.value = true;
  patch({ view: "settings" });
  void settingsRef.value?.load();
}
function closeSettingsDrawer(): void {
  if (!settingsOpen.value || settingsClosing.value) return;
  settingsClosing.value = true;
  const seq = ++settingsCloseSeq;
  runExitAnimation(settingsViewEl.value, () => {
    if (seq === settingsCloseSeq) {
      settingsOpen.value = false;
      settingsClosing.value = false;
      patch({ view: "search" });
    }
  });
}
function toggleSettings(): void {
  if (!settingsOpen.value || settingsClosing.value) openSettingsDrawer();
  else closeSettingsDrawer();
}
function openFailuresDrawer(): void {
  failuresCloseSeq++;
  failuresClosing.value = false;
  failuresOpen.value = true;
  void failuresRef.value?.open();
}
function closeFailuresDrawer(): void {
  if (!failuresOpen.value || failuresClosing.value) return;
  failuresRef.value?.resetNotices();
  failuresClosing.value = true;
  const seq = ++failuresCloseSeq;
  runExitAnimation(failuresViewEl.value, () => {
    if (seq === failuresCloseSeq) {
      failuresOpen.value = false;
      failuresClosing.value = false;
    }
  });
}
function toggleFailures(): void {
  if (!failuresOpen.value || failuresClosing.value) openFailuresDrawer();
  else closeFailuresDrawer();
}
function isDrawerOutside(e: Event, target: Node, drawer: HTMLElement | null, triggers: (HTMLElement | null)[]): boolean {
  if (drawer && e.composedPath().includes(drawer)) return false;
  for (const trig of triggers) if (trig && trig.contains(target)) return false;
  if (target instanceof Element && target.closest(".unlock-overlay")) return false;
  return true;
}
function onDocumentClick(e: MouseEvent): void {
  const target = e.target as Node | null;
  if (!target) return;
  if (helpOpen.value) {
    const pop = helpPop.value;
    const btn = qHelpBtn.value;
    if (!(pop && (pop.contains(target) || btn?.contains(target)))) helpOpen.value = false;
  }
  if (filterOpen.value) {
    const wrap = filterWrap.value;
    if (!wrap || !e.composedPath().includes(wrap)) setFilterOpen(false);
  }
  if (settingsOpen.value && !settingsClosing.value) {
    if (isDrawerOutside(e, target, settingsViewEl.value, [document.getElementById("nav-settings"), document.getElementById("failed-badge")])) closeSettingsDrawer();
  }
  if (failuresOpen.value && !failuresClosing.value) {
    if (isDrawerOutside(e, target, failuresViewEl.value, [document.getElementById("nav-settings"), document.getElementById("failed-badge")])) closeFailuresDrawer();
  }
}
function onDocumentKeydown(e: KeyboardEvent): void {
  if (e.key === "Escape") {
    if (helpOpen.value) helpOpen.value = false;
    if (filterOpen.value) setFilterOpen(false);
    if (settingsOpen.value && !settingsClosing.value) closeSettingsDrawer();
    if (failuresOpen.value && !failuresClosing.value) closeFailuresDrawer();
  }
}

const splitAria = ref(50);
const SPLITTER_PX = 6;
const MIN_MAIN_PX = 520;
const MIN_PREVIEW_PX = 320;
const SNAP_PX = 8;
const KEY_STEP = 0.02;
let intentRatio = 0.5;
function wireSplitter(): void {
  const content = contentEl.value;
  const splitter = splitterEl.value;
  if (!content || !splitter) return;
  const drawersOpen = (): boolean => settingsOpen.value || failuresOpen.value;
  const commit = (ratio: number, W: number): void => {
    const usable = W - SPLITTER_PX;
    if (usable <= 0) return;
    const maxMain = Math.max(MIN_MAIN_PX, usable - MIN_PREVIEW_PX);
    const mainPx = Math.min(Math.max(ratio * usable, MIN_MAIN_PX), maxMain);
    const shown = mainPx / usable;
    const pct = ((mainPx + SPLITTER_PX / 2) / W) * 100;
    content.style.setProperty("--split", pct + "%");
    splitAria.value = Math.round(shown * 100);
  };
  const currentWidth = (): number => content.clientWidth;
  const applySplit = (): void => { commit(intentRatio, currentWidth()); };
  applySplit();
  requestAnimationFrame(applySplit);
  window.addEventListener("load", applySplit);
  if (document.readyState === "complete") applySplit();
  let dragW = 0;
  let dragLeft = 0;
  splitter.addEventListener("pointerdown", (e) => {
    if (drawersOpen() || e.button !== 0) return;
    const rect = content.getBoundingClientRect();
    dragW = rect.width;
    dragLeft = rect.left;
    splitter.setPointerCapture(e.pointerId);
    document.body.classList.add("splitting");
    splitter.focus();
  });
  splitter.addEventListener("pointermove", (e) => {
    if (!splitter.hasPointerCapture(e.pointerId)) return;
    if (drawersOpen()) return;
    const usable = dragW - SPLITTER_PX;
    if (usable <= 0) return;
    let mainPx = e.clientX - dragLeft - SPLITTER_PX / 2;
    const centerPx = usable / 2;
    if (Math.abs(mainPx - centerPx) <= SNAP_PX) mainPx = centerPx;
    intentRatio = mainPx / usable;
    commit(intentRatio, dragW);
  });
  const endDrag = (e: PointerEvent): void => {
    if (splitter.hasPointerCapture(e.pointerId)) splitter.releasePointerCapture(e.pointerId);
    document.body.classList.remove("splitting");
  };
  splitter.addEventListener("pointerup", endDrag);
  splitter.addEventListener("pointercancel", endDrag);
  splitter.addEventListener("dblclick", () => {
    if (drawersOpen()) return;
    intentRatio = 0.5;
    commit(intentRatio, currentWidth());
  });
  splitter.addEventListener("keydown", (e) => {
    if (drawersOpen()) return;
    let r = intentRatio;
    switch (e.key) {
      case "ArrowLeft": r -= KEY_STEP; break;
      case "ArrowRight": r += KEY_STEP; break;
      case "Home": r = 0; break;
      case "End": r = 1; break;
      default: return;
    }
    e.preventDefault();
    intentRatio = r;
    commit(intentRatio, currentWidth());
  });
  window.addEventListener("resize", () => commit(intentRatio, currentWidth()));
  drawerMq.addEventListener("change", () => commit(intentRatio, currentWidth()));
}

function onLangEvent(): void {
  langTick.value++;
  table?.render();
  updateEmpty();
}
function onDrawerMqChange(e: MediaQueryListEvent): void {
  isDrawerWidth.value = e.matches;
  setFilterOpen(false);
}

onMounted(async () => {
  document.documentElement.style.setProperty("--bridge-px", BRIDGE_PX + "px");
  window.addEventListener("rstxt-lang", onLangEvent);
  drawerMq.addEventListener("change", onDrawerMqChange);
  document.addEventListener("click", onDocumentClick);
  document.addEventListener("keydown", onDocumentKeydown);
  document.addEventListener("click", (e) => {
    if (filterWrap.value && filterOpen.value && !e.composedPath().includes(filterWrap.value)) setFilterOpen(false);
  });
  try {
    const cfg = await configGet();
    setLang(cfg.language);
    previewWrapPref.value = cfg.preview_wrap;
    previewPanelDefaultOpenPref.value = cfg.preview_panel_default_open;
    if (cfg.theme !== "system") document.documentElement.dataset.theme = cfg.theme;
  } catch (e) {
    console.error("config load failed", e);
  }
  applyStaticText();
  table = new VirtualTable(
    (idx) => {
      patch({ selectedIndex: idx });
      table?.render();
      updateEmpty();
      const hit = state.rows[idx];
      void previewRef.value?.open(hit?.path ?? "", hit?.ext ?? "");
    },
    (action, path) => {
      void onResultAction(action, path);
    },
  );
  table.render();
  updateEmpty();
  wireSplitter();
  void onProgress(onProgressEvent);
  await onLaunchRequest(applyLaunchMessage);
  try {
    const pending = await pendingLaunch();
    if (pending) applyLaunchMessage(pending);
  } catch (e) {
    console.error("pending launch failed", e);
  }
  await renderStatus();
  setInterval(() => {
    void renderStatus();
    if (settingsOpen.value) settingsRef.value?.refreshStatus();
  }, 3000);
});
</script>