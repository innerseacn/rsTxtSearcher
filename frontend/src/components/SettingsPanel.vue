<template>
  <div v-if="loading" class="set-hint" style="padding: 16px;">{{ tr("loading") }}</div>
  <div v-else-if="errorText" class="set-hint" style="padding: 16px;">{{ errorText }}</div>
  <template v-else-if="cfg">
    <div class="set-head">
      <h1>{{ tr("settingsTitle") }}</h1>
      <button type="button" class="set-close" :title="tr('closeBtn')" @click="emit('close')">✕</button>
    </div>
    <div class="set-layout">
      <div class="set-side">
        <div id="set-savebar">
          <button type="button" class="set-btn primary" :class="{ dirty: dirty }" :disabled="relocLocked" @click="onSaveClick">{{ tr("saveSettings") }}</button>
          <span id="set-saved">{{ savedMsg }}</span>
          <span id="set-err">{{ saveErr }}</span>
        </div>
        <nav class="set-toc" :aria-label="tr('settingsTitle')">
          <button v-for="s in sections" :key="s.id" type="button" class="set-toc-item" :class="{ active: activeToc === s.id }" @click="jumpToSection(s.id)">{{ tr(s.key) }}</button>
        </nav>
      </div>
      <div class="set-main" ref="mainEl" @scroll.passive="updateSpy">
        <div class="set-section" id="sec-roots" :ref="(el) => setSectionEl('sec-roots', el)">
          <h2 class="set-collapsible" role="button" :aria-expanded="openSections['sec-roots'] ? 'true' : 'false'" tabindex="0" @click="toggleSection('sec-roots')" @keydown="onSectionKey($event, 'sec-roots')"><span class="set-chevron" aria-hidden="true"></span>{{ tr("secRoots") }}</h2>
          <div class="set-inner" :hidden="!openSections['sec-roots']">
            <ul id="roots-list">
              <li v-if="roots.length === 0" class="set-hint">{{ tr("noRoots") }}</li>
              <li v-for="(r, i) in roots" :key="r">
                <span class="root-path" :title="r">{{ r }}</span>
                <span class="local-toggle-label">{{ tr("localIndexToggle") }}</span>
                <button type="button" class="set-toggle" role="switch" :aria-label="tr('localIndexToggle')" :title="tr('localIndexToggle')" :aria-checked="localRoots.includes(r) ? 'true' : 'false'" @click="toggleLocalRoot(r)"></button>
                <button type="button" class="set-btn small" @click="removeRoot(i)">{{ tr("removeRoot") }}</button>
              </li>
            </ul>
            <button type="button" class="set-btn" @click="addRoot">{{ tr("addRoot") }}</button>
            <div class="set-hint">{{ tr("rootsHint") }}</div>
            <div class="set-hint">{{ tr("localIndexHint") }}</div>
          </div>
        </div>

        <div class="set-section" id="sec-exclude" :ref="(el) => setSectionEl('sec-exclude', el)">
          <h2 class="set-collapsible" role="button" :aria-expanded="openSections['sec-exclude'] ? 'true' : 'false'" tabindex="0" @click="toggleSection('sec-exclude')" @keydown="onSectionKey($event, 'sec-exclude')"><span class="set-chevron" aria-hidden="true"></span>{{ tr("secExclude") }}</h2>
          <div class="set-inner" :hidden="!openSections['sec-exclude']">
            <label class="lbl" for="ex-dirs">{{ tr("excludeDirsLabel") }}</label>
            <textarea class="set-textarea" id="ex-dirs" v-model="exDirs"></textarea>
            <label class="lbl" for="ex-pat">{{ tr("excludePatternsLabel") }}</label>
            <textarea class="set-textarea" id="ex-pat" v-model="exPat"></textarea>
          </div>
          <div class="set-row">
            <input type="checkbox" id="skip-hidden" v-model="skipHidden" />
            <label class="lbl" for="skip-hidden">{{ tr("labelSkipHidden") }}</label>
          </div>
        </div>

        <div class="set-section" id="sec-storage" :ref="(el) => setSectionEl('sec-storage', el)">
          <h2 class="set-collapsible" role="button" :aria-expanded="openSections['sec-storage'] ? 'true' : 'false'" tabindex="0" @click="toggleSection('sec-storage')" @keydown="onSectionKey($event, 'sec-storage')"><span class="set-chevron" aria-hidden="true"></span>{{ tr("secStorage") }}</h2>
          <div class="set-inner" :hidden="!openSections['sec-storage']">
            <div class="set-row">
              <span class="root-path" :title="dataDirValue">{{ dataDirValue }}</span>
              <button type="button" class="set-btn" @click="openStorageDir">{{ tr("openStorage") }}</button>
              <button type="button" class="set-btn" :disabled="relocLocked" @click="changeStoragePath">{{ tr("changeStorage") }}</button>
            </div>
            <div v-if="pointer && pointer.previous" class="set-row">
              <label class="lbl">{{ tr(pointer.previous_reachable ? "labelOldDataDir" : "labelPointerResidue") }}</label>
              <span class="root-path" :title="pointer.previous">{{ pointer.previous }}</span>
              <button v-if="pointer.previous_reachable" type="button" class="set-btn" @click="revealOldDir(pointer.previous)">{{ tr("revealOldDir") }}</button>
              <button v-else type="button" class="set-btn" @click="clearPointer(pointer.previous)">{{ tr("clearPointer") }}</button>
            </div>
            <div class="set-hint">{{ residueMsg }}</div>
            <div class="set-hint">{{ relocMsg }}</div>
          </div>
        </div>

        <div class="set-section" id="sec-appearance" :ref="(el) => setSectionEl('sec-appearance', el)">
          <h2 class="set-collapsible" role="button" :aria-expanded="openSections['sec-appearance'] ? 'true' : 'false'" tabindex="0" @click="toggleSection('sec-appearance')" @keydown="onSectionKey($event, 'sec-appearance')"><span class="set-chevron" aria-hidden="true"></span>{{ tr("secAppearance") }}</h2>
          <div class="set-inner" :hidden="!openSections['sec-appearance']">
            <div class="set-row">
              <label class="lbl" for="theme-sel">{{ tr("labelTheme") }}</label>
              <select class="set-select" id="theme-sel" v-model="theme">
                <option value="system">{{ tr("themeSystem") }}</option>
                <option value="light">{{ tr("themeLight") }}</option>
                <option value="dark">{{ tr("themeDark") }}</option>
              </select>
            </div>
            <div class="set-row">
              <label class="lbl" for="lang-sel">{{ tr("labelLanguage") }}</label>
              <select class="set-select" id="lang-sel" v-model="language">
                <option value="zh">中文</option>
                <option value="en">English</option>
              </select>
            </div>
            <div class="set-row">
              <label class="lbl" for="hk-in">{{ tr("labelHotkey") }}</label>
              <input class="set-input" id="hk-in" type="text" autocomplete="off" spellcheck="false" :class="{ recording }" :placeholder="recording ? tr('hotkeyRecording') : 'CommandOrControl+Shift+Space'" v-model="hotkey" @blur="runHotkeyCheck(hotkey)" @keydown="onHotkeyKeydown" />
              <button type="button" class="set-btn small" :class="{ recording }" @click="onRecordClick">{{ recording ? tr("cancelBtn") : tr("hotkeyRecord") }}</button>
              <button type="button" class="set-btn small" @click="clearHotkey">{{ tr("hotkeyClear") }}</button>
            </div>
            <div class="set-hint hk-status" :class="{ recording: hkMsgKind === 'recording', invalid: hkMsgKind === 'invalid' }" :hidden="!hkMsg">{{ hkMsg }}</div>
            <div class="set-hint hk-check" :class="hkCheckStatus" :title="hkCheckTitle" :hidden="!hkCheckVisible">{{ hkCheckText }}</div>
            <div class="set-hint">{{ tr("hotkeyHint") }}</div>
          </div>
        </div>

        <div class="set-section" id="sec-service" :ref="(el) => setSectionEl('sec-service', el)">
          <h2 class="set-collapsible" role="button" :aria-expanded="openSections['sec-service'] ? 'true' : 'false'" tabindex="0" @click="toggleSection('sec-service')" @keydown="onSectionKey($event, 'sec-service')"><span class="set-chevron" aria-hidden="true"></span>{{ tr("secService") }}</h2>
          <div class="set-inner" :hidden="!openSections['sec-service']">
            <div class="set-row">
              <input type="checkbox" id="watch-enabled" v-model="watchEnabled" />
              <label class="lbl" for="watch-enabled">{{ tr("labelWatchEnabled") }}</label>
            </div>
            <div class="set-row">
              <label class="lbl" for="iv-sel">{{ tr("secInterval") }}</label>
              <select class="set-select" id="iv-sel" v-model="scanInterval">
                <option v-for="(labelKey, intervalValue) in IV_KEYS" :key="intervalValue" :value="intervalValue">{{ tr(labelKey) }}</option>
              </select>
            </div>
            <div class="set-hint">{{ tr("watchHint") }}</div>
            <div class="set-row">
              <input type="checkbox" id="context-menu-enabled" v-model="contextMenu" />
              <label class="lbl" for="context-menu-enabled">{{ tr("labelContextMenu") }}</label>
            </div>
            <div class="set-hint">{{ tr("contextMenuHint") }}</div>
            <div class="set-row">
              <span id="set-status">{{ statusText }}</span>
              <button type="button" class="set-btn" @click="scanNowClick">{{ tr("scanNowBtn") }}</button>
            </div>
            <template v-if="!hideAutostart">
              <div class="set-row">
                <input type="checkbox" id="autostart-enabled" :disabled="autostartBusy" :checked="autostartChecked" @change="onAutostartChange" />
                <label class="lbl" for="autostart-enabled">{{ tr("labelAutostart") }}</label>
              </div>
              <div class="set-hint">{{ tr("autostartHint") }}</div>
              <div class="set-hint" :hidden="!autostartErr">{{ autostartErr }}</div>
            </template>
          </div>
        </div>

      <div class="set-section" id="sec-plugins" :ref="(el) => setSectionEl('sec-plugins', el)">
        <h2 class="set-collapsible" role="button" :aria-expanded="openSections['sec-plugins'] ? 'true' : 'false'" tabindex="0" @click="toggleSection('sec-plugins')" @keydown="onSectionKey($event, 'sec-plugins')"><span class="set-chevron" aria-hidden="true"></span>{{ tr("secPlugins") }}</h2>
        <div class="set-inner" :hidden="!openSections['sec-plugins']">
          <div class="set-hint">{{ tr("pluginsHint") }}</div>
          <div v-if="pluginForms.length === 0" class="set-hint">{{ tr("pluginsNone") }}</div>
          <div v-for="p in pluginForms" :key="p.id" class="plugin-card">
            <div class="pc-head">
              <input type="checkbox" :id="'plugin-' + p.id + '-enabled'" :checked="p.enabled" :disabled="p.busy" @change="onPluginEnableChange(p, $event)" />
              <span class="pc-title"><label :for="'plugin-' + p.id + '-enabled'">{{ pluginTitle(p) }}</label></span>
              <span class="pc-ver">{{ p.id }} v{{ p.version }}</span>
              <span class="pc-state" :class="pluginStateClass(p)">{{ pluginStateText(p) }}</span>
            </div>
            <div v-if="p.runtime.ready && (p.enabled || p.stats.files > 0 || p.stats.failed > 0)" class="pc-metrics">
              <span class="m">{{ tr("pluginMetricsSinceStart") }}</span>
              <span class="m">{{ tr("pluginMetricsFiles", { n: p.stats.files }) }}</span>
              <span class="m">{{ tr("pluginMetricsOk", { n: p.stats.ok }) }}</span>
              <span class="m">{{ tr("pluginMetricsFailed", { n: p.stats.failed }) }}</span>
              <span class="m">{{ tr("pluginMetricsElapsed", { secs: (p.stats.elapsed_ms / 1000).toFixed(1) }) }}</span>
            </div>
            <div v-if="p.enabled && p.pendingReextract" class="pc-banner reindex">
              <span>{{ tr("pluginReindexHint") }}</span>
              <span class="spacer"></span>
              <button type="button" class="set-btn small" :disabled="scanning || p.reindexing" @click="onReindexClick(p)">{{ p.reindexing ? tr("pluginReindexing") : tr("pluginReindexBtn") }}</button>
            </div>
            <div v-if="p.recentErrors.length > 0" class="pc-banner error">
              <div>
                <div>{{ tr("pluginRecentErrors", { n: p.recentErrors.length }) }}</div>
                <div v-for="(line, idx) in p.recentErrors" :key="idx" class="err-line">{{ line }}</div>
              </div>
              <span class="spacer"></span>
              <button type="button" class="set-btn small" @click="openPluginLog(p)">{{ tr("pluginOpenLogBtn") }}</button>
            </div>
            <div class="pc-actions">
              <button v-if="p.runtime.ready && p.recentErrors.length === 0 && p.logPath" type="button" class="set-btn small" @click="openPluginLog(p)">{{ tr("pluginOpenLogBtn") }}</button>
              <button v-if="p.runtime.total > 0 && !p.runtime.ready" type="button"
                class="set-btn small plugin-bootstrap-btn"
                :class="{ progressing: p.busy && bootstrapViews[p.id]?.active, indeterminate: p.busy && bootstrapViews[p.id]?.indeterminate, stalled: p.busy && bootstrapViews[p.id]?.stalled }"
                :disabled="p.busy || !p.runtime.bootstrap_available" @click="onBootstrapClick(p)">
                <template v-if="p.busy && bootstrapViews[p.id]?.active">
                  <span class="fill" :class="{ indeterminate: bootstrapViews[p.id].indeterminate }"
                    :style="bootstrapViews[p.id].indeterminate ? undefined : { width: (bootstrapViews[p.id].percent ?? 0) + '%' }"></span>
                  <span class="txt">{{ bootstrapButtonText(p) }}</span>
                  <span class="meta">{{ bootstrapCount(p) }} · {{ formatBootstrapDuration(bootstrapViews[p.id].elapsedMs) }}</span>
                </template>
                <template v-else>{{ p.busy ? tr("pluginBootstrapping") : tr("pluginBootstrapBtn") }}</template>
              </button>
              <button v-if="p.bootstrapFailed && !p.busy" type="button" class="set-btn small" @click="onBootstrapClick(p)">{{ tr("pluginBootstrapRetryBtn") }}</button>
              <button v-if="!hideOfflineImport && p.runtime.total > 0 && !p.runtime.ready" type="button" class="set-btn small" :disabled="p.busy" @click="onImportOfflineClick(p)">{{ tr("pluginImportOfflineBtn") }}</button>
              <button v-if="p.runtime.licenses_dir" type="button" class="set-btn small" @click="openPluginLicenses(p)">{{ tr("pluginLicensesBtn") }}</button>
              <button type="button" class="set-btn small plugin-uninstall-btn" :disabled="p.busy" @click="onUninstallClick(p)">{{ p.busy && uninstalling[p.id] ? tr("pluginUninstalling") : tr("pluginUninstallBtn") }}</button>
            </div>
            <div v-if="p.error" class="set-hint plugin-error">{{ p.error }}</div>
            <details class="pc-details">
              <summary>{{ tr("pluginDetailsSummary") }}</summary>
              <dl class="pc-grid">
                <dt>{{ tr("pluginScopeLabel") }}</dt>
                <dd>{{ pluginScopeText(p) }}</dd>
                <dt>{{ tr("pluginLimitsLabel") }}</dt>
                <dd>{{ pluginLimitsText(p) }}</dd>
                <dt>{{ tr("pluginRuntimeLabel") }}</dt>
                <dd v-if="p.runtime.total === 0">{{ tr("pluginNoRuntime") }}</dd>
                <dd v-else-if="p.runtime.ready">{{ tr("pluginRuntimeReady", { total: p.runtime.total }) }}</dd>
                <dd v-else>{{ tr("pluginRuntimeMissing", { n: p.runtime.missing.length, total: p.runtime.total }) }}</dd>
              </dl>
              <div v-if="p.envOsMismatch || p.envArchMismatch || p.envSystemPdfRendererRequired" class="pc-sub">
                <div v-if="p.envOsMismatch">{{ tr("pluginEnvOs", { os: p.envOs ?? "?" }) }}</div>
                <div v-if="p.envArchMismatch">{{ tr("pluginEnvArch", { arch: p.envArch ?? "?" }) }}</div>
                <div v-if="p.envSystemPdfRendererRequired">{{ tr("pluginEnvPdfRenderer") }}</div>
              </div>
              <div class="pc-opt" v-for="opt in p.options" :key="p.id + '-' + opt.key">
                <label :for="'plugin-' + p.id + '-' + opt.key">{{ opt.key }}</label>
                <input v-if="isBoolOption(opt)" type="checkbox" :id="'plugin-' + p.id + '-' + opt.key" :checked="opt.value === 'true'" @change="opt.value = ($event.target as HTMLInputElement).checked ? 'true' : 'false'" />
                <input v-else :type="isNumberOption(opt) ? 'number' : 'text'" :id="'plugin-' + p.id + '-' + opt.key" :value="opt.value" @input="opt.value = ($event.target as HTMLInputElement).value" />
              </div>
              <details v-if="p.runtime.components.length > 0" class="pc-sub">
                <summary>{{ tr("pluginComponentsSummary", { n: p.runtime.components.length }) }}</summary>
                <ul>
                  <li v-for="c in p.runtime.components" :key="c.filename">{{ c.name }} {{ c.version }} — {{ c.license }} — {{ tr(c.installed ? "pluginCompInstalled" : "pluginCompMissing") }}</li>
                </ul>
                <div>{{ tr("pluginModelLicenseHint") }}</div>
              </details>
            </details>
          </div>
        </div>
      </div>
    </div>
  </div>

  <div v-if="uninstallTarget" class="pu-overlay" @click.self="onUninstallCancel">
    <div class="pu-dialog" role="dialog" aria-modal="true">
      <h2 class="pu-title">{{ tr("pluginUninstallTitle", { name: pluginTitle(uninstallTarget) }) }}</h2>
      <div class="pu-body">{{ tr("pluginUninstallBody") }}</div>
      <div v-if="uninstallTarget.enabled && uninstallTarget.pendingReextract" class="pu-warn">
        {{ tr("pluginUninstallPendingWarn") }}
      </div>
      <label class="pu-ack">
        <input type="checkbox" :checked="uninstallAck" @change="onUninstallAckChange" />
        <span>{{ tr("pluginUninstallAck") }}</span>
      </label>
      <div class="pu-actions">
        <button type="button" class="set-btn" @click="onUninstallCancel">{{ tr("cancelBtn") }}</button>
        <button type="button" class="set-btn pu-danger" :disabled="!uninstallAck" @click="onUninstallConfirm">{{ tr("pluginUninstallOk") }}</button>
      </div>
    </div>
  </div>
  </template>
</template>

<style>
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
/* #347: fourth card state — a single accent-colored tag, no extra icons. */
.pc-state.pending { background: var(--accent-soft); color: var(--accent); }
/* A 变体：主按钮自身变进度条，卡片结构不变；未收到事件跑马灯，卡住冻结填充并转 warn。 */
.plugin-card .plugin-bootstrap-btn.progressing {
  position: relative; display: inline-flex; align-items: center; gap: var(--sp-2);
  width: 320px; max-width: 100%; height: 30px; padding: 0 10px;
  border: 1px solid var(--accent); border-radius: var(--r-sm);
  background: var(--accent-soft); color: var(--accent);
  font-size: var(--fs-xs); font-weight: 600; text-align: left; opacity: 1;
  overflow: hidden;
}
.plugin-card .plugin-bootstrap-btn .fill {
  position: absolute; inset: 0 auto 0 0; width: 0;
  background: var(--accent); opacity: 0.25; transition: width 180ms linear;
}
.plugin-card .plugin-bootstrap-btn .fill.indeterminate {
  width: 30%; animation: indeterminate 1.4s ease-in-out infinite;
}
.plugin-card .plugin-bootstrap-btn.stalled {
  border-color: var(--warn); background: var(--warn-soft); color: var(--warn);
}
.plugin-card .plugin-bootstrap-btn.stalled .fill {
  background: var(--warn); opacity: 0.35; transition: none;
}
.plugin-card .plugin-bootstrap-btn .txt {
  position: relative; z-index: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.plugin-card .plugin-bootstrap-btn .meta {
  position: relative; z-index: 1; margin-left: auto;
  font-family: var(--mono); font-variant-numeric: tabular-nums; white-space: nowrap;
}
/* Uninstall entry: muted danger tone, same size as the other card actions. */
.plugin-card .plugin-uninstall-btn { color: var(--danger); border-color: var(--danger); opacity: 0.75; }
.plugin-card .plugin-uninstall-btn:hover { opacity: 1; background: var(--danger-soft); }
/* In-app uninstall confirm dialog (方案 A: explicit acknowledgment gate). */
.pu-overlay {
  position: fixed; inset: 0; z-index: 60; display: flex;
  align-items: center; justify-content: center;
  background: rgba(0, 0, 0, 0.35);
}
.pu-dialog {
  width: 480px; max-width: calc(100vw - 48px); max-height: calc(100vh - 48px);
  overflow: auto; padding: var(--sp-4);
  background: var(--panel); border: 1px solid var(--border); border-radius: var(--r-md);
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.18);
}
.pu-title { margin: 0 0 var(--sp-3); font-size: var(--fs-lg); }
.pu-body {
  white-space: pre-line; font-size: var(--fs-sm); line-height: 1.6;
  color: var(--fg); margin-bottom: var(--sp-3);
}
.pu-warn {
  background: var(--warn-soft); border-left: 3px solid var(--warn);
  padding: var(--sp-2) var(--sp-3); border-radius: var(--r-sm);
  font-size: var(--fs-sm); color: var(--warn); margin-bottom: var(--sp-3);
}
.pu-ack {
  display: flex; align-items: flex-start; gap: var(--sp-2);
  font-size: var(--fs-sm); cursor: pointer; margin-bottom: var(--sp-3);
}
.pu-ack input { margin-top: 2px; }
.pu-actions { display: flex; justify-content: flex-end; gap: var(--sp-2); }
.set-btn.pu-danger { background: var(--danger); border-color: var(--danger); color: #fff; }
.set-btn.pu-danger:hover { filter: brightness(1.08); color: #fff; }
.set-btn.pu-danger:disabled { opacity: 0.45; cursor: not-allowed; filter: none; }
</style>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref } from "vue";
import { ask, open as pickDirectory } from "@tauri-apps/plugin-dialog";
import type { UnlistenFn } from "@tauri-apps/api/event";
import {
  deriveBootstrapProgressView,
  formatBootstrapCount,
  formatBootstrapDuration,
  mergeBootstrapProgress,
  type BootstrapProgressState,
  type BootstrapProgressView,
} from "../bootstrap-progress";
import {
  arch,
  autostartGet,
  autostartSet,
  clearPointerPrevious,
  configGet,
  configSet,
  dataDir,
  hotkeyCheck,
  openFile,
  onBootstrapProgress,
  platform,
  pluginBootstrap,
  pluginImportOffline,
  pluginList,
  pluginReextractOld,
  pluginUninstall,
  pointerStatus as fetchPointerStatus,
  relocateStorage,
  restartApp,
  revealDir,
  scanNow,
  serviceStatus,
  type Config,
  type HotkeyCheckStatus,
  type PluginInfo,
  type PluginLimits,
  type PluginRuntimeInfo,
  type PluginStats,
  type PointerStatus,
  type Status,
} from "../ipc";
import { applyStaticText, setLang, type TKey } from "../i18n";
import { tr } from "../i18n-reactive";
import { savedTipKey, type ConsequencePlan } from "../config-transition";

const emit = defineEmits<{ (e: "close"): void; (e: "saved"): void }>();

const IV_KEYS: Record<string, TKey> = {
  "30min": "iv30m",
  "1h": "iv1h",
  "2h": "iv2h",
  "4h": "iv4h",
  daily: "ivDaily",
};
const HOTKEY_CHECK_KEY: Record<HotkeyCheckStatus, TKey> = {
  ok: "hotkeyCheckOk",
  invalid: "hotkeyCheckInvalid",
  occupied: "hotkeyCheckOccupied",
  reserved: "hotkeyCheckReserved",
  unverified: "hotkeyCheckUnverified",
};
const sections: { id: string; key: TKey }[] = [
  { id: "sec-roots", key: "secRoots" },
  { id: "sec-exclude", key: "secExclude" },
  { id: "sec-storage", key: "secStorage" },
  { id: "sec-appearance", key: "secAppearance" },
  { id: "sec-service", key: "secService" },
  { id: "sec-plugins", key: "secPlugins" },
];
const sectionIds = sections.map((s) => s.id);

type PluginOptionForm = { key: string; kind: string; default: string | null; value: string };
type PluginForm = {
  id: string; version: string; enabled: boolean; options: PluginOptionForm[];
  runtime: PluginRuntimeInfo; busy: boolean; error: string;
  bootstrapFailed: boolean;
  progress: BootstrapProgressState | null; progressStartedAt: number;
  extensions: string[]; noTextLayer: boolean;
  limits: PluginLimits; stats: PluginStats; recentErrors: string[]; logPath: string;
  envOs: string | null; envArch: string | null;
  envOsMismatch: boolean; envArchMismatch: boolean; envSystemPdfRendererRequired: boolean;
  pendingReextract: boolean; reindexing: boolean;
};

/** Per-plugin uninstall in-flight flag (drives the button label). */
const uninstalling = reactive<Record<string, boolean>>({});

const loading = ref(true);
const errorText = ref("");
const cfg = ref<Config | null>(null);
const os = ref("");
const cpuArch = ref("");
const savedMsg = ref("");
const saveErr = ref("");
const relocMsg = ref("");
const residueMsg = ref("");
const relocLocked = ref(false);
const dataDirValue = ref("");
const pointer = ref<PointerStatus | null>(null);
const roots = ref<string[]>([]);
const localRoots = ref<string[]>([]);
const exDirs = ref("");
const exPat = ref("");
const skipHidden = ref(true);
const theme = ref<Config["theme"]>("system");
const language = ref<Config["language"]>("zh");
const hotkey = ref("");
const watchEnabled = ref(true);
const scanInterval = ref<string>("1h");
const contextMenu = ref(false);
const pluginForms = ref<PluginForm[]>([]);
const nowTick = ref(0);
const scanning = ref(false);
const statusText = ref("");
const autostartChecked = ref(false);
const autostartBusy = ref(false);
const autostartErr = ref("");

const openSections = reactive<Record<string, boolean>>({});
const activeToc = ref("sec-roots");
const mainEl = ref<HTMLElement | null>(null);
const sectionEls: Record<string, HTMLElement> = {};

const recording = ref(false);
const hkMsg = ref("");
const hkMsgKind = ref<"" | "recording" | "invalid">("");
const hkCheckVisible = ref(false);
const hkCheckText = ref("");
const hkCheckStatus = ref("");
const hkCheckTitle = ref("");
let hotkeyCheckSeq = 0;

const hideAutostart = computed(() => os.value !== "" && os.value !== "windows" && os.value !== "macos");
// Intel Mac 没有对应的 OCR 离线包，隐藏「导入离线包」入口；Windows 与 Apple Silicon 保持可见。
const hideOfflineImport = computed(() => os.value === "macos" && cpuArch.value === "x86_64");
const initialJson = ref("");
const dirty = computed(() => {
  if (!cfg.value) return false;
  return JSON.stringify(buildNext()) !== initialJson.value;
});
const bootstrapViews = computed<Record<string, BootstrapProgressView>>(() => {
  const out: Record<string, BootstrapProgressView> = {};
  for (const p of pluginForms.value) {
    out[p.id] = deriveBootstrapProgressView({
      running: p.busy && p.progressStartedAt > 0,
      state: p.progress,
      startedAtMs: p.progressStartedAt,
      nowMs: nowTick.value,
    });
  }
  return out;
});
const BOOTSTRAP_STAGE_KEY: Record<string, TKey> = {
  download: "pluginBootstrapStageDownload",
  verify: "pluginBootstrapStageVerify",
  extract: "pluginBootstrapStageExtract",
  mark: "pluginBootstrapStageMark",
};

function setSectionEl(id: string, el: unknown): void {
  if (el instanceof HTMLElement) sectionEls[id] = el;
}
function toggleSection(id: string): void {
  openSections[id] = !openSections[id];
  nextTick(updateSpy);
}
function onSectionKey(e: KeyboardEvent, id: string): void {
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    toggleSection(id);
  }
}
function jumpToSection(id: string): void {
  openSections[id] = true;
  nextTick(() => {
    const sec = sectionEls[id];
    const main = mainEl.value;
    if (!sec || !main) return;
    const top = sec.offsetTop;
    if (Math.abs(main.scrollTop - top) < 1) activeToc.value = id;
    else main.scrollTo({ top, behavior: "smooth" });
  });
}
function updateSpy(): void {
  const main = mainEl.value;
  if (!main) return;
  let idx = 0;
  const els = sectionIds.map((id) => sectionEls[id]).filter(Boolean);
  for (let i = 0; i < els.length; i++) {
    if (els[i].offsetTop <= main.scrollTop + 8) idx = i;
  }
  if (main.scrollHeight - main.clientHeight > 2 && main.scrollTop + main.clientHeight >= main.scrollHeight - 2) {
    idx = els.length - 1;
  }
  if (sectionIds[idx]) activeToc.value = sectionIds[idx];
}

function localRootKey(path: string, osName: string): string {
  const win = osName === "windows";
  const absolute = win ? /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\") : path.startsWith("/");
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
function splitLines(v: string): string[] {
  return v.split("\n").map((x) => x.trim()).filter((x) => x.length > 0);
}
function isBoolOption(opt: PluginOptionForm): boolean {
  return opt.kind === "bool" || opt.kind === "boolean";
}
function isNumberOption(opt: PluginOptionForm): boolean {
  return opt.kind === "number" || opt.kind === "int" || opt.kind === "float";
}

function bootstrapButtonText(p: PluginForm): string {
  const view = bootstrapViews.value[p.id];
  if (!view || !view.active) return tr("pluginBootstrapBtn");
  if (view.stalled) {
    return tr("pluginBootstrapStalled", {
      component: view.component || view.message || "…",
      secs: formatBootstrapDuration(view.waitedMs),
    });
  }
  const stageKey = BOOTSTRAP_STAGE_KEY[view.phase];
  return stageKey ? tr("pluginBootstrapping") + " " + tr(stageKey) : tr("pluginBootstrapping");
}
function bootstrapCount(p: PluginForm): string {
  const view = bootstrapViews.value[p.id];
  const total = view?.total || p.runtime.total;
  return view?.percent === null ? `—/${total}` : formatBootstrapCount(view?.index ?? 0, total);
}
async function bootstrapPlugin(p: PluginForm): Promise<boolean> {
  p.busy = true;
  p.error = "";
  p.bootstrapFailed = false;
  p.progress = null;
  p.progressStartedAt = performance.now();
  nowTick.value = p.progressStartedAt;
  try {
    const res = await pluginBootstrap(p.id, true);
    p.runtime = res.runtime;
    return p.runtime.ready;
  } catch (e) {
    p.error = tr("pluginBootstrapFailed") + String(e);
    p.bootstrapFailed = true;
    return false;
  } finally {
    p.busy = false;
    p.progress = null;
    p.progressStartedAt = 0;
  }
}
async function confirmAndBootstrap(p: PluginForm): Promise<boolean> {
  if (p.busy) return false;
  const ok = await ask(tr("pluginBootstrapConfirm", { n: p.runtime.missing.length, total: p.runtime.total }), {
    title: tr("pluginBootstrapTitle"),
    kind: "warning",
    okLabel: tr("pluginBootstrapOk"),
    cancelLabel: tr("cancelBtn"),
  });
  if (!ok) return false;
  return bootstrapPlugin(p);
}
async function onPluginEnableChange(p: PluginForm, e: Event): Promise<void> {
  const input = e.target as HTMLInputElement;
  if (!input.checked) {
    p.enabled = false;
    return;
  }
  if (p.runtime.total === 0 || p.runtime.ready) {
    p.enabled = true;
    return;
  }
  input.checked = false;
  if (await confirmAndBootstrap(p)) {
    p.enabled = true;
    input.checked = true;
  }
}
async function onBootstrapClick(p: PluginForm): Promise<void> {
  if (p.busy) return;
  await confirmAndBootstrap(p);
}
async function onImportOfflineClick(p: PluginForm): Promise<void> {
  if (p.busy) return;
  const picked = await pickDirectory({ directory: true, multiple: false });
  if (typeof picked !== "string") return;
  p.busy = true;
  p.error = "";
  p.bootstrapFailed = false;
  p.progress = null;
  p.progressStartedAt = 0;
  try {
    const res = await pluginImportOffline(p.id, picked);
    p.runtime = res.runtime;
  } catch (e) {
    p.error = tr("pluginImportOfflineFailed") + String(e);
  } finally {
    p.busy = false;
  }
}
function pluginTitle(p: PluginForm): string {
  return p.id === "ocr-rapidocr" ? tr("pluginTitleOcr") : p.id;
}
// #347: one priority ladder — missing runtime > recent errors > pending
// recognition > ready/idle; class and text both derive from this single state.
type PluginCardState = "missing" | "error" | "pending" | "ok" | "idle";
const PLUGIN_STATE_CLASS: Record<PluginCardState, string> = {
  missing: "warn", error: "danger", pending: "pending", ok: "ok", idle: "idle",
};
const PLUGIN_STATE_KEY: Record<Exclude<PluginCardState, "missing">, string> = {
  error: "pluginStateError", pending: "pluginStatePending",
  ok: "pluginStateOk", idle: "pluginStateIdle",
};
function pluginCardState(p: PluginForm): PluginCardState {
  if (p.runtime.total > 0 && !p.runtime.ready) return "missing";
  if (p.recentErrors.length > 0) return "error";
  if (p.enabled && p.pendingReextract) return "pending";
  return p.enabled ? "ok" : "idle";
}
function pluginStateClass(p: PluginForm): string {
  return PLUGIN_STATE_CLASS[pluginCardState(p)];
}
function pluginStateText(p: PluginForm): string {
  const state = pluginCardState(p);
  return state === "missing"
    ? tr("pluginStateMissing", { installed: p.runtime.installed, total: p.runtime.total })
    : tr(PLUGIN_STATE_KEY[state]);
}
function pluginScopeText(p: PluginForm): string {
  const parts: string[] = [];
  if (p.extensions.length > 0) parts.push(tr("pluginScopeImages", { exts: p.extensions.join("/") }));
  if (p.noTextLayer) parts.push(tr("pluginScopeScanPdf"));
  return parts.join(tr("pluginScopeSep"));
}
function pluginLimitsText(p: PluginForm): string {
  const mb = Math.round(p.limits.max_input_bytes / 1048576);
  const wan = Math.round(p.limits.max_output_chars / 10000);
  const secs = Math.round(p.limits.timeout_ms / 1000);
  return [
    tr("pluginMaxInput", { mb }),
    tr("pluginMaxOutput", { wan }),
    tr("pluginTimeout", { secs }),
  ].join(" · ");
}
async function openPluginLog(p: PluginForm): Promise<void> {
  if (!p.logPath) return;
  try {
    await openFile(p.logPath);
  } catch {
    // ignore
  }
}
async function onReindexClick(p: PluginForm): Promise<void> {
  if (scanning.value || p.reindexing) return;
  p.reindexing = true;
  p.error = "";
  try {
    await pluginReextractOld(p.id);
    // #347: the backend clears the persisted flag only after a successful
    // run; read it back instead of clearing a local transient flag.
    const fresh = await pluginList();
    const found = fresh.find((x) => x.id === p.id);
    if (found) {
      p.pendingReextract = found.pending_reextract;
      p.stats = found.stats;
      p.recentErrors = found.recent_errors;
      p.runtime = found.runtime;
    }
  } catch (e) {
    p.error = tr("pluginReindexFailed") + String(e);
  } finally {
    p.reindexing = false;
  }
}
async function openPluginLicenses(p: PluginForm): Promise<void> {
  if (!p.runtime.licenses_dir) return;
  try {
    await revealDir(p.runtime.licenses_dir);
  } catch {
    // ignore
  }
}
// Uninstall (方案 A): an in-app confirm dialog that spells out what is
// deleted and what is kept, with an explicit acknowledgment gate — the
// confirm button stays disabled until the user ticks it. Pending recognition
// is warned about inside the same dialog. After success the card is removed,
// the settings reload so the backend-saved state (marker + dropped entry) is
// reflected, and the freed-bytes banner shows.
const uninstallAck = ref(false);
const uninstallTarget = ref<PluginForm | null>(null);

function onUninstallClick(p: PluginForm): void {
  if (p.busy || uninstalling[p.id]) return;
  uninstallTarget.value = p;
  uninstallAck.value = false;
}

function onUninstallAckChange(e: Event): void {
  uninstallAck.value = (e.target as HTMLInputElement).checked;
}

function onUninstallCancel(): void {
  uninstallTarget.value = null;
  uninstallAck.value = false;
}

async function onUninstallConfirm(): Promise<void> {
  const p = uninstallTarget.value;
  if (!p || !uninstallAck.value) return;
  const name = pluginTitle(p);
  uninstallTarget.value = null;
  uninstallAck.value = false;
  uninstalling[p.id] = true;
  p.busy = true;
  p.error = "";
  try {
    const res = await pluginUninstall(p.id);
    await load({
      savedMsg: tr("pluginUninstallDone", { name, size: formatBytes(res.freed_bytes) }),
    });
  } catch (e) {
    p.error = tr("pluginUninstallFailed") + String(e);
  } finally {
    uninstalling[p.id] = false;
  }
}

function formatBytes(bytes: number): string {
  if (bytes >= 1048576) return (bytes / 1048576).toFixed(1) + " MB";
  if (bytes >= 1024) return (bytes / 1024).toFixed(0) + " KB";
  return bytes + " B";
}

function buildNext(): Config {
  const base = cfg.value;
  const out = {
    include_roots: [...roots.value],
    local_index_roots: [...localRoots.value],
    exclude_dirs: splitLines(exDirs.value),
    exclude_patterns: splitLines(exPat.value),
    skip_hidden: skipHidden.value,
    scan_interval: scanInterval.value,
    watch_enabled: watchEnabled.value,
    context_menu: contextMenu.value,
    theme: theme.value,
    language: language.value,
    hotkey: hotkey.value.trim(),
    preview_wrap: base ? base.preview_wrap : true,
    preview_panel_default_open: base ? base.preview_panel_default_open : false,
    ...(pluginForms.value.length > 0
      ? {
          plugins: Object.fromEntries(
            pluginForms.value.map((row) => [
              row.id,
              {
                enabled: row.enabled,
                ...Object.fromEntries(row.options.map((o) => [o.key, o.value])),
              },
            ]),
          ),
        }
      : {}),
  };
  return out as Config;
}

async function loadStatus(): Promise<void> {
  try {
    const st: Status = await serviceStatus();
    scanning.value = st.state === "scanning";
    const key = ("state" + st.state.charAt(0).toUpperCase() + st.state.slice(1)) as TKey;
    statusText.value = tr(key);
  } catch {
    scanning.value = false;
    statusText.value = tr("statusUnknown");
  }
}
function refreshStatus(): void {
  void loadStatus();
}

async function runHotkeyCheck(value: string): Promise<void> {
  if (!cfg.value) return;
  const view = document.getElementById("settings-view");
  if (view && view.hidden) return;
  const seq = ++hotkeyCheckSeq;
  const render = (status: HotkeyCheckStatus, detail?: string): void => {
    if (seq !== hotkeyCheckSeq || !cfg.value) return;
    hkCheckText.value = tr(HOTKEY_CHECK_KEY[status]);
    hkCheckStatus.value = status;
    hkCheckTitle.value = detail ?? "";
    hkCheckVisible.value = true;
  };
  try {
    const outcome = await hotkeyCheck(value);
    render(outcome.status, outcome.detail);
  } catch {
    render("unverified");
  }
}
function setHotkeyValue(next: string): void {
  hotkey.value = next;
  void runHotkeyCheck(next);
}
function startRecording(): void {
  if (recording.value) return;
  recording.value = true;
  hkMsg.value = tr("hotkeyRecording");
  hkMsgKind.value = "recording";
}
function finishRecording(invalidHint?: string): void {
  recording.value = false;
  if (invalidHint) {
    hkMsg.value = invalidHint;
    hkMsgKind.value = "invalid";
  } else {
    hkMsg.value = "";
    hkMsgKind.value = "";
  }
}
function onRecordClick(): void {
  if (recording.value) finishRecording();
  else startRecording();
}
function onHotkeyKeydown(e: KeyboardEvent): void {
  if (e.key === "Enter") {
    e.preventDefault();
    void runHotkeyCheck(hotkey.value);
  }
}
function clearHotkey(): void {
  if (recording.value) finishRecording();
  setHotkeyValue("");
}
const MODIFIER_CODES = new Set([
  "ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight",
  "AltLeft", "AltRight", "MetaLeft", "MetaRight",
]);
function isStandaloneMainKey(code: string): boolean {
  return /^F([1-9]|1[0-9]|2[0-4])$/.test(code) || code.startsWith("Numpad") || /^(Media|AudioVolume)/.test(code);
}
function onRecordKeydown(e: KeyboardEvent): void {
  if (!recording.value) return;
  e.preventDefault();
  e.stopPropagation();
  if (e.code === "Escape" || e.key === "Escape") {
    finishRecording();
    return;
  }
  if (MODIFIER_CODES.has(e.code) || !e.code || e.code === "Unidentified") return;
  const mods: string[] = [];
  if (e.metaKey) mods.push("Command");
  if (e.ctrlKey) mods.push("Control");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  const hasNonShiftMod = e.metaKey || e.ctrlKey || e.altKey;
  if (!hasNonShiftMod && !isStandaloneMainKey(e.code)) {
    finishRecording(tr("hotkeyInvalid"));
    return;
  }
  setHotkeyValue([...mods, e.code].join("+"));
  finishRecording();
}

async function toggleLocalRoot(r: string): Promise<void> {
  const next = !localRoots.value.includes(r);
  const ok = await ask(tr(next ? "localIndexConfirmOn" : "localIndexConfirmOff"), {
    title: tr("localIndexConfirmTitle"),
    kind: "warning",
    okLabel: tr("confirmBtn"),
    cancelLabel: tr("cancelBtn"),
  });
  if (!ok) return;
  if (next) localRoots.value = [...localRoots.value, r];
  else localRoots.value = localRoots.value.filter((x) => x !== r);
}
function removeRoot(i: number): void {
  const r = roots.value[i];
  roots.value = roots.value.filter((_, idx) => idx !== i);
  localRoots.value = localRoots.value.filter((x) => x !== r);
}
async function addRoot(): Promise<void> {
  const picked = await pickDirectory({ directory: true, multiple: false });
  if (typeof picked === "string" && !roots.value.includes(picked)) {
    roots.value = [...roots.value, picked];
  }
}
async function openStorageDir(): Promise<void> {
  try {
    const d = await dataDir();
    await revealDir(d);
  } catch {
    // ignore
  }
}
async function revealOldDir(path: string): Promise<void> {
  try {
    await revealDir(path);
  } catch {
    residueMsg.value = tr("revealFailed") + path;
  }
}
async function clearPointer(path: string): Promise<void> {
  const ok = await ask(tr("clearPointerConfirm"), {
    title: tr("clearPointerConfirmTitle"),
    kind: "info",
    okLabel: tr("clearPointer"),
    cancelLabel: tr("cancelBtn"),
  });
  if (!ok) return;
  try {
    await clearPointerPrevious();
    pointer.value = null;
    residueMsg.value = tr("clearPointerDone");
  } catch (e) {
    residueMsg.value = tr("clearPointerFailed") + String(e);
  }
}
async function scanNowClick(): Promise<void> {
  try {
    await scanNow();
  } finally {
    await loadStatus();
  }
}
async function onAutostartChange(e: Event): Promise<void> {
  const input = e.target as HTMLInputElement;
  autostartErr.value = "";
  autostartBusy.value = true;
  try {
    await autostartSet(input.checked);
    autostartChecked.value = await autostartGet();
  } catch (err) {
    autostartErr.value = tr("autostartFailed") + String(err);
    input.checked = !input.checked;
    autostartChecked.value = input.checked;
  } finally {
    autostartBusy.value = false;
  }
}

function applyUi(next: Config): void {
  setLang(next.language);
  if (next.theme !== "system") document.documentElement.dataset.theme = next.theme;
  else delete document.documentElement.dataset.theme;
  applyStaticText();
}
async function saveForm(): Promise<ConsequencePlan> {
  saveErr.value = "";
  savedMsg.value = "";
  const next = buildNext();
  const plan = await configSet(next);
  savedMsg.value = tr(savedTipKey(plan));
  applyUi(next);
  emit("saved");
  return plan;
}
async function onSaveClick(): Promise<void> {
  try {
    const plan = await saveForm();
    // #347: the backend decides which plugins are pending from the on-disk
    // baseline and persists it; load() reads the flags back from plugin_list.
    await load({ saved: true, plan, focusPlugins: true });
  } catch (e) {
    saveErr.value = tr("saveFailed") + String(e);
  }
}
async function changeStoragePath(): Promise<void> {
  relocMsg.value = tr("storageRelocHint");
  try {
    const cur = await dataDir();
    const picked = await pickDirectory({ directory: true, multiple: false, defaultPath: cur });
    if (typeof picked !== "string" || picked.length === 0) return;
    const norm = (p: string): string => p.replace(/\/+$/, "");
    if (norm(picked) === norm(cur)) {
      relocMsg.value = tr("relocNoop");
      return;
    }
    try {
      await saveForm();
    } catch (e) {
      relocMsg.value = tr("saveFailed") + String(e);
      return;
    }
    const outcome = await relocateStorage(picked);
    if (outcome === "already") {
      relocMsg.value = tr("relocNoop");
      return;
    }
    const restart = await ask(tr("relocConfirm"), {
      title: tr("relocConfirmTitle"),
      kind: "warning",
      okLabel: tr("relocRestartNow"),
      cancelLabel: tr("relocRestartLater"),
    });
    if (restart) {
      await restartApp();
    } else {
      relocMsg.value = tr("relocDeferred");
      relocLocked.value = true;
    }
  } catch (e) {
    relocMsg.value = tr("relocFailed") + String(e);
  }
}

async function load(opts?: { saved?: boolean; plan?: ConsequencePlan; focusPlugins?: boolean; savedMsg?: string }): Promise<void> {
  loading.value = true;
  errorText.value = "";
  savedMsg.value = "";
  saveErr.value = "";
  relocMsg.value = "";
  residueMsg.value = "";
  relocLocked.value = false;
  pointer.value = null;
  recording.value = false;
  hkMsg.value = "";
  hkMsgKind.value = "";
  hkCheckVisible.value = false;
  try {
    const c = await configGet();
    const [plat, hostArch, pl] = await Promise.all([
      platform().catch(() => ""),
      arch().catch(() => ""),
      pluginList().catch(() => [] as PluginInfo[]),
    ]);
    os.value = plat;
    cpuArch.value = hostArch;
    cfg.value = c;
    roots.value = [...c.include_roots];
    localRoots.value = c.local_index_roots.filter((r) =>
      c.include_roots.some((root) => localRootKey(root, plat) === localRootKey(r, plat)),
    );
    exDirs.value = c.exclude_dirs.join("\n");
    exPat.value = c.exclude_patterns.join("\n");
    skipHidden.value = c.skip_hidden;
    theme.value = c.theme;
    language.value = c.language;
    hotkey.value = c.hotkey;
    watchEnabled.value = c.watch_enabled;
    scanInterval.value = c.scan_interval;
    contextMenu.value = c.context_menu;
    pluginForms.value = pl.map((p) => ({
      id: p.id,
      version: p.version,
      enabled: p.enabled,
      options: p.options.map((o) => ({
        key: o.key,
        kind: o.kind,
        default: o.default,
        value: p.values[o.key] ?? o.default ?? (o.kind === "bool" || o.kind === "boolean" ? "false" : ""),
      })),
      runtime: p.runtime,
      busy: false,
      error: "",
      bootstrapFailed: false,
      progress: null,
      progressStartedAt: 0,
      extensions: p.extensions,
      noTextLayer: p.no_text_layer,
      limits: p.limits,
      stats: p.stats,
      recentErrors: p.recent_errors,
      logPath: p.log_path,
      envOs: p.env_os,
      envArch: p.env_arch,
      envOsMismatch: p.env_os_mismatch,
      envArchMismatch: p.env_arch_mismatch,
      envSystemPdfRendererRequired: p.env_system_pdf_renderer_required,
      pendingReextract: p.pending_reextract,
      reindexing: false,
    }));
    sectionIds.forEach((id) => { openSections[id] = false; });
    activeToc.value = "sec-roots";
    // #347: the persisted flag keeps the banner + button visible on every
    // open, but the section focus jump is reserved for the save that produced
    // the pending state — reopening settings keeps the default section.
    if (opts?.focusPlugins && pluginForms.value.some((p) => p.enabled && p.pendingReextract)) {
      openSections["sec-plugins"] = true;
      activeToc.value = "sec-plugins";
      void nextTick(() => jumpToSection("sec-plugins"));
    }
    initialJson.value = JSON.stringify(buildNext());
    // Uninstall confirmation wins over the save tip: the reload is driven by
    // the uninstall itself, not by a settings save.
    if (opts?.savedMsg) savedMsg.value = opts.savedMsg;
    else if (opts?.saved) savedMsg.value = tr(savedTipKey(opts.plan));
    loading.value = false;
    void nextTick(updateSpy);
    void dataDir().then((d) => { dataDirValue.value = d; }).catch(() => { dataDirValue.value = "?"; });
    void fetchPointerStatus().then((st) => { pointer.value = st; }).catch(() => undefined);
    void loadStatus();
    if (hideAutostart.value) {
      // autostart row hidden on Linux
    } else {
      void autostartGet().then((v) => { autostartChecked.value = v; }).catch((e) => { autostartErr.value = tr("autostartFailed") + String(e); });
    }
  } catch (e) {
    errorText.value = String(e);
    loading.value = false;
  }
}

let unlistenProgress: UnlistenFn | null = null;
let disposed = false;
let tickTimer: number | null = null;

onMounted(() => {
  // Register synchronously at mount start so early progress events are not lost to an await gap.
  void onBootstrapProgress((event) => {
    const now = performance.now();
    const p = pluginForms.value.find((x) => x.id === event.id && x.busy && x.progressStartedAt > 0);
    if (!p) return;
    p.progress = mergeBootstrapProgress(p.progress, event, now, p.id);
    nowTick.value = now;
  }).then((unlisten) => {
    if (disposed) unlisten();
    else unlistenProgress = unlisten;
  });
  window.addEventListener("keydown", onRecordKeydown, true);
  tickTimer = window.setInterval(() => {
    if (pluginForms.value.some((p) => p.busy && p.progressStartedAt > 0)) {
      nowTick.value = performance.now();
    }
  }, 250);
});
onBeforeUnmount(() => {
  disposed = true;
  window.removeEventListener("keydown", onRecordKeydown, true);
  if (tickTimer !== null) window.clearInterval(tickTimer);
  if (unlistenProgress) unlistenProgress();
});

defineExpose({ load, refreshStatus });
</script>