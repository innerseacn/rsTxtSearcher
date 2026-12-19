<template>
  <div v-if="loading" class="set-hint" style="padding: 16px;">{{ tr("loading") }}</div>
  <div v-else-if="errorText" class="set-hint" style="padding: 16px;">{{ errorText }}</div>
  <div v-else-if="scanning" class="set-hint" style="padding: 16px;">{{ tr("reparseBusy") }}</div>
  <template v-else>
    <div class="fail-head">
      <h1>{{ tr("unindexedTitle") }}</h1>
      <button id="failures-close" type="button" class="set-close" :aria-label="tr('close')" @click="emit('close')">✕</button>
    </div>
    <div class="fail-summary">{{ total === 0 ? tr("unindexedAllIndexed") : tr("unindexedSummaryTotal", { n: total }) }}</div>
    <div v-if="reparseSummary" id="reparse-result" class="fail-hint">{{ reparseSummary }}</div>
    <div v-if="exportNotice" id="export-result" class="fail-hint export-notice" :class="{ err: exportNotice.kind === 'err' }">
      <span>{{ exportNotice.text }}</span>
      <template v-if="exportNotice.path">
        <span class="export-path" :title="exportNotice.path" @click="revealPath(exportNotice.path)">{{ exportNotice.path }}</span>
        <button type="button" class="export-reveal" @click="revealPath(exportNotice.path)">{{ tr("openDir") }}</button>
      </template>
    </div>
    <div class="fail-groups" role="tablist">
      <button v-for="g in ordered" :key="g.key" type="button" class="fail-group-chip" :class="{ active: selected === g.key }" role="tab" :aria-selected="selected === g.key ? 'true' : 'false'" @click="selectGroup(g.key)">{{ groupLabel(g.key) }} {{ g.count }}</button>
    </div>
    <div class="group-detail">
      <div class="fail-section-head">
        <h2>{{ groupLabel(selected) }} · {{ tr("groupDrillCount", { n: selectedCount }) }}</h2>
        <button type="button" class="fail-export" :disabled="selectedCount === 0 || exporting" @click="exportGroupCsv">{{ exporting ? tr("csvExporting") : tr("csvExport") }}</button>
      </div>
      <template v-if="selected === 'parse' && selectedCount > 0">
        <div class="fail-action-bar">
          <span class="txt">{{ tr("hintParse") }}</span>
          <button type="button" class="cta" :disabled="reparsing" @click="runReparse">{{ reparsing ? tr("reparseWorking") : tr("reparseButton", { n: selectedCount }) }}</button>
        </div>
      </template>
      <div v-else-if="selected !== 'encrypted' || selectedCount > 0" class="fail-hint">{{ tr(GROUP_HINT[selected] ?? "hintOther") }}</div>
      <template v-if="selectedCount === 0">
        <div class="fail-empty">{{ tr("unsupportedEmpty") }}</div>
      </template>
      <template v-else>
        <div v-if="detailError" class="fail-hint">{{ detailError }}</div>
        <template v-else>
          <div class="fail-list">
            <div v-for="f in detailRows" :key="f.path + '|' + f.group" class="fail-row">
              <div class="fail-main">
                <strong class="fail-name" :title="f.path">{{ f.name }}</strong>
                <span class="fail-reason" :class="f.reason ? 'fail-reason-' + f.reason : 'fail-reason-unsupported'">{{ f.reason ? reasonLabel(f.reason) : groupLabel(f.group) }}</span>
                <span class="fail-when" :title="f.failed_at != null ? tr('failedAtTitle') : tr('mtimeTitle')">{{ fmtTime(f.failed_at ?? f.mtime) }}</span>
                <span class="fail-path">{{ f.path }}</span>
                <span class="fail-meta">{{ metaLine(f) }}</span>
                <span v-if="detailText(f)" class="fail-detail">{{ detailText(f) }}</span>
                <span v-if="isScannedPdfRow(f)" class="fail-detail">{{ tr("scannedPdfNote") }}</span>
              </div>
              <div class="fail-btns">
                <button v-if="f.group === 'encrypted'" type="button" class="fail-unlock" @click="openUnlock(f)">{{ tr("unlockButton") }}</button>
                <button type="button" @click="ignorePromise(openFile(f.path))">{{ tr("openFile") }}</button>
                <button type="button" @click="ignorePromise(revealDir(f.path))">{{ tr("openDir") }}</button>
              </div>
            </div>
          </div>
          <div class="fail-hint">{{ drillHint }}</div>
          <div class="cov-nav">
            <button type="button" :disabled="page === 0" @click="goPage(page - 1)">{{ tr("pagePrev") }}</button>
            <span class="cov-pageinfo">{{ tr("pageInfo", { page: page + 1, pages, n: detailRows.length, total: selectedCount }) }}</span>
            <button type="button" :disabled="page >= pages - 1" @click="goPage(page + 1)">{{ tr("pageNext") }}</button>
          </div>
        </template>
      </template>
    </div>
  </template>

  <Teleport to="body">
    <div v-if="unlockRow" class="unlock-overlay">
      <div class="unlock-dialog" role="dialog" aria-modal="true" :aria-label="tr('unlockTitle')">
        <h2 class="unlock-title">{{ tr("unlockTitle") }}</h2>
        <div class="unlock-file" :title="unlockRow.path">{{ unlockRow.name }}</div>
        <label class="unlock-label" for="unlock-password-input">{{ tr("unlockPasswordLabel") }}</label>
        <input ref="unlockInput" id="unlock-password-input" class="unlock-input" type="password" autocomplete="off" :placeholder="tr('unlockPasswordPlaceholder')" v-model="unlockPassword" @keydown="onUnlockKeydown" />
        <div class="unlock-error" :hidden="!unlockError">{{ unlockError }}</div>
        <div class="unlock-btns">
          <button type="button" :disabled="unlockBusy" @click="closeUnlock">{{ tr("unlockCancel") }}</button>
          <button type="button" class="unlock-confirm" :disabled="unlockBusy" @click="attemptUnlock">{{ unlockBusy ? tr("unlockWorking") : tr("unlockConfirm") }}</button>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, nextTick, ref } from "vue";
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
} from "../ipc";
import { csvDocument, ensureCsvExtension, unindexedExportFileName } from "../csv";
import type { TKey } from "../i18n";
import { tr } from "../i18n-reactive";

const emit = defineEmits<{ (e: "close"): void }>();

const DRILL_PAGE = 50;
const EXPORT_ALL_ROWS = Number.MAX_SAFE_INTEGER;
const GROUP_ORDER = ["parse", "encrypted", "archive", "image", "other"] as const;
const GROUP_KEY: Record<string, TKey> = {
  parse: "groupParse", encrypted: "groupEncrypted", archive: "groupArchive", image: "groupImage", other: "groupOther",
};
const GROUP_HINT: Record<string, TKey> = {
  parse: "hintParse", encrypted: "hintEncrypted", archive: "hintArchive", image: "hintImage", other: "hintOther",
};
const REASON_KEY: Record<string, TKey> = {
  too_large: "reasonTooLarge", timeout: "reasonTimeout", parse: "reasonParse", encrypted: "reasonEncrypted",
};

type ExportNotice = { kind: "ok" | "err" | "hint"; text: string; path?: string };

const loading = ref(false);
const errorText = ref("");
const scanning = ref(false);
const ordered = ref<UnindexedGroupSummary[]>([]);
const selected = ref("parse");
const page = ref(0);
const detailRows = ref<UnindexedFileRow[]>([]);
const detailError = ref("");
const reparseSummary = ref<string | null>(null);
const reparseBusy = ref(false);
const exportNotice = ref<ExportNotice | null>(null);
const exporting = ref(false);
const unlockRow = ref<UnindexedFileRow | null>(null);
const unlockPassword = ref("");
const unlockError = ref("");
const unlockBusy = ref(false);
const unlockInput = ref<HTMLInputElement | null>(null);
let detailSeq = 0;

const total = computed(() => ordered.value.reduce((sum, g) => sum + g.count, 0));
const selectedCount = computed(() => ordered.value.find((g) => g.key === selected.value)?.count ?? 0);
const pages = computed(() => Math.max(1, Math.ceil(selectedCount.value / DRILL_PAGE)));
const drillHint = computed(() => {
  const offset = page.value * DRILL_PAGE;
  return tr("drillHint", {
    offset: offset + 1,
    end: Math.min(offset + DRILL_PAGE, selectedCount.value),
    n: selectedCount.value,
  });
});

function reasonLabel(reason: string): string {
  const key = REASON_KEY[reason];
  return key ? tr(key) : reason;
}
function groupLabel(group: string): string {
  const key = GROUP_KEY[group];
  return key ? tr(key) : group;
}
function fmtSize(bytes: number): string {
  if (bytes < 1024) return bytes + " B";
  const units = ["KB", "MB", "GB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return v.toFixed(v >= 10 ? 0 : 1) + " " + units[i];
}
function fmtTime(secs: number | null): string {
  if (secs == null || secs <= 0) return "—";
  return new Date(secs * 1000).toLocaleString();
}
function extLabel(ext: string): string {
  return ext === "" ? tr("extNone") : "." + ext;
}
function metaLine(f: UnindexedFileRow): string {
  let meta = extLabel(f.ext) + " · " + fmtSize(f.size);
  if (f.seen_at != null) meta += " · " + tr("seenAt", { s: fmtTime(f.seen_at) });
  return meta;
}
function detailText(f: UnindexedFileRow): string | null {
  return f.reason === "too_large" ? tr("hintTooLarge") : f.detail;
}
function exportErrorText(e: unknown): string {
  const code = String(e);
  const key: TKey | undefined =
    code === "export_not_csv" ? "csvErrNotCsv" :
    code === "export_too_large" ? "csvErrTooLarge" :
    code === "export_parent_missing" ? "csvErrParent" :
    code === "export_reserved_path" ? "csvErrReserved" : undefined;
  return tr("csvExportFailed") + (key ? tr(key) : code);
}
function ignorePromise(p: Promise<unknown>): void {
  void p.catch(() => undefined);
}
function revealPath(path: string): void {
  void revealDir(path).catch(() => undefined);
}

async function loadDetail(): Promise<void> {
  const my = ++detailSeq;
  detailError.value = "";
  const count = selectedCount.value;
  const pagesN = Math.max(1, Math.ceil(count / DRILL_PAGE));
  if (page.value >= pagesN) page.value = pagesN - 1;
  if (count === 0) {
    detailRows.value = [];
    return;
  }
  const offset = page.value * DRILL_PAGE;
  try {
    const rows = await unindexedFiles(selected.value, offset, DRILL_PAGE);
    if (my !== detailSeq) return;
    detailRows.value = rows;
  } catch (e) {
    if (my !== detailSeq) return;
    detailRows.value = [];
    detailError.value = String(e);
  }
}

async function open(): Promise<void> {
  loading.value = true;
  errorText.value = "";
  scanning.value = false;
  detailError.value = "";
  try {
    const status = await serviceStatus();
    if (status.state === "scanning") {
      scanning.value = true;
      loading.value = false;
      return;
    }
  } catch {
    // fall through
  }
  try {
    const summary = await unindexedSummary();
    ordered.value = GROUP_ORDER.map((key) => summary.find((g) => g.key === key) ?? { key, count: 0 });
    selected.value = ordered.value.find((g) => g.count > 0)?.key ?? "parse";
    page.value = 0;
    loading.value = false;
    await loadDetail();
  } catch (e) {
    errorText.value = String(e);
    loading.value = false;
  }
}

function selectGroup(key: string): void {
  if (selected.value === key) return;
  selected.value = key;
  page.value = 0;
  void loadDetail();
}
function goPage(next: number): void {
  const pagesN = Math.max(1, Math.ceil(selectedCount.value / DRILL_PAGE));
  page.value = Math.min(Math.max(0, next), pagesN - 1);
  void loadDetail();
}
async function refreshAll(): Promise<void> {
  await open();
}

async function exportGroupCsv(): Promise<void> {
  exportNotice.value = null;
  const group = selected.value;
  let picked: string | null;
  try {
    const name = unindexedExportFileName(group, new Date());
    let defaultPath: string | undefined;
    try {
      defaultPath = await join(await downloadDir(), name);
    } catch {
      // ignore
    }
    picked = await save({
      title: tr("csvSaveTitle"),
      defaultPath,
      filters: [{ name: "CSV", extensions: ["csv"] }],
    });
  } catch (e) {
    exportNotice.value = { kind: "err", text: exportErrorText(e) };
    await refreshAll();
    return;
  }
  if (!picked) {
    await refreshAll();
    return;
  }
  const path = ensureCsvExtension(picked);
  exporting.value = true;
  try {
    const rows = await unindexedFiles(group, 0, EXPORT_ALL_ROWS);
    if (rows.length === 0) {
      exportNotice.value = { kind: "hint", text: tr("csvExportEmpty") };
      return;
    }
    await exportCsv(
      path,
      csvDocument(
        [
          tr("csvColPath"), tr("csvColExt"), tr("csvColReason"), tr("csvColDetail"),
          tr("csvColFailedAt"), tr("csvColMtime"), tr("csvColSize"), tr("csvColSeenAt"),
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
    exportNotice.value = { kind: "ok", text: tr("csvExported", { n: rows.length }), path };
  } catch (e) {
    exportNotice.value = { kind: "err", text: exportErrorText(e) };
  } finally {
    exporting.value = false;
    await refreshAll();
  }
}

async function runReparse(): Promise<void> {
  const group = selected.value;
  const count = selectedCount.value;
  reparseSummary.value = null;
  reparseBusy.value = true;
  try {
    const out = await reparseGroup(group);
    reparseSummary.value = tr("reparseDone", { indexed: out.indexed, failed: out.still_failed, gone: out.gone });
  } catch (e) {
    const code = String(e);
    reparseSummary.value = code === "scan_in_progress" ? tr("reparseBusy") : tr("reparseError") + code;
  } finally {
    reparseBusy.value = false;
    await refreshAll();
    void count;
  }
}

function openUnlock(f: UnindexedFileRow): void {
  unlockRow.value = f;
  unlockPassword.value = "";
  unlockError.value = "";
  unlockBusy.value = false;
  nextTick(() => unlockInput.value?.focus());
}
function closeUnlock(): void {
  unlockRow.value = null;
  unlockPassword.value = "";
  unlockError.value = "";
  unlockBusy.value = false;
}
function onUnlockKeydown(e: KeyboardEvent): void {
  if (e.key === "Enter") {
    e.preventDefault();
    void attemptUnlock();
  } else if (e.key === "Escape") {
    closeUnlock();
  }
}
async function attemptUnlock(): Promise<void> {
  const row = unlockRow.value;
  if (!row) return;
  const password = unlockPassword.value;
  if (password.length === 0) return;
  unlockError.value = "";
  unlockBusy.value = true;
  try {
    const out = await unlockFile(row.path, password);
    if (out.indexed) {
      closeUnlock();
      await refreshAll();
      return;
    }
    unlockError.value = out.outcome === "ignored" ? tr("unlockGone") : tr("unlockFailed");
  } catch (e) {
    const code = String(e);
    if (code === "wrong_password") {
      unlockError.value = tr("unlockWrongPassword");
      unlockInput.value?.select();
    } else if (code === "scan_in_progress") {
      unlockError.value = tr("unlockBusy");
    } else {
      unlockError.value = tr("unlockError") + code;
    }
  } finally {
    unlockBusy.value = false;
  }
}

function resetNotices(): void {
  reparseSummary.value = null;
  exportNotice.value = null;
}

defineExpose({ open, resetNotices });
</script>
