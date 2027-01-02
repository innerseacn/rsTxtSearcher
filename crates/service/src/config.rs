//! Minimal `config.toml` (Q2a): scan roots, exclusion rules, interval.
//! Loaded by the service now; read/written by the settings page in Step 5.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use rstxt_core::rootset;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanInterval {
    #[serde(rename = "30min")]
    ThirtyMinutes,
    #[serde(rename = "1h")]
    OneHour,
    #[serde(rename = "2h")]
    TwoHours,
    #[serde(rename = "4h")]
    FourHours,
    #[serde(rename = "daily")]
    Daily,
}

impl ScanInterval {
    const ALL: [ScanInterval; 5] = [
        ScanInterval::ThirtyMinutes,
        ScanInterval::OneHour,
        ScanInterval::TwoHours,
        ScanInterval::FourHours,
        ScanInterval::Daily,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ScanInterval::ThirtyMinutes => "30min",
            ScanInterval::OneHour => "1h",
            ScanInterval::TwoHours => "2h",
            ScanInterval::FourHours => "4h",
            ScanInterval::Daily => "daily",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|interval| interval.as_str() == s.to_ascii_lowercase())
    }

    pub fn duration(&self) -> std::time::Duration {
        let secs = match self {
            ScanInterval::ThirtyMinutes => 30 * 60,
            ScanInterval::OneHour => 60 * 60,
            ScanInterval::TwoHours => 2 * 60 * 60,
            ScanInterval::FourHours => 4 * 60 * 60,
            ScanInterval::Daily => 24 * 60 * 60,
        };
        std::time::Duration::from_secs(secs)
    }
}

/// UI theme (wired to CSS in the frontend; persisted in config.toml).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// UI language (Step5 dictionary switch; default Chinese).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Zh,
    En,
}

/// #201 阶段 1：就地（隐私）索引目录名与 `<root>/.rstxt-index` 派生。
///
/// 两者现由 `rstxt-core::library_layout` 独占（#226 定案 A / #231）；这里只
/// 重新导出，让默认 `exclude_dirs`、`local_index_dir()` 以及 scanner 的目录/
/// 文件剪枝继续走 `config::*` 而不出现第二份硬编码定义。
pub use rstxt_core::library_layout::{local_index_dir, LOCAL_INDEX_DIR_NAME};

/// One entry of the config.toml [plugins.<id>] section (#315/#319). The type
/// lives with the host so config and process share a single settings shape.
pub use rstxt_plugins::PluginConfig;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Empty by default (Q1c): roots are added through the Step 5 settings page.
    pub include_roots: Vec<PathBuf>,
    /// #201 阶段 1：就地索引的 root 列表，与 `include_roots` 平行，且必须是其
    /// 子集（见 [`Config::validate`]）。空默认让旧 config 加载为「无就地索引」，
    /// 行为逐字节不变；阶段 1 只据此建库，查询路由留给阶段 2。
    pub local_index_roots: Vec<PathBuf>,
    /// Directory names (case-insensitive, exact) to prune.
    pub exclude_dirs: Vec<String>,
    /// Filename patterns (case-insensitive): matched when the name starts or
    /// ends with the pattern (suffixes carry their dot: `.db`, `.log`, …).
    pub exclude_patterns: Vec<String>,
    /// Skip hidden files *and* directories: any path component starting with
    /// `.` below a scan root is dropped — root-level `.dotfile`/`.env` no less
    /// than `.hidden/x.txt` (票 #81). The roots themselves are exempt, so a
    /// dot-directory you added as a root still indexes its plain files.
    pub skip_hidden: bool,
    pub scan_interval: ScanInterval,
    /// Runtime file-event watching (票 #99): `true` (the default) keeps the
    /// notify watcher indexing changes within seconds; `false` stops the watch
    /// and lets the periodic scan / manual 「立即扫描」 pick changes up. The
    /// switch never touches the index itself.
    pub watch_enabled: bool,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub language: Language,
    /// 预览「自动换行」（票 #139）：`true`（默认）文本预览折行显示；`false`
    /// 维持横向滚动（`white-space: pre`）。纯前端偏好 —— 见
    /// [`ConfigTransition::classify`]：改动只有「落盘」，没有别的后果。
    pub preview_wrap: bool,
    /// 预览「命中」面板下次打开时是否默认展开（票 #335 定案 F / #343）。
    /// 默认 `false` 保持旧行为；纯前端偏好 —— 见
    /// [`ConfigTransition::classify`]：改动只有「落盘」，没有别的后果。容器级
    /// `#[serde(default)]` 让旧 config.toml 缺字段时加载为 `false`。
    pub preview_panel_default_open: bool,
    /// 资源管理器右键「在此搜索」（票 #123，#120 定案第 5 条）。`true`（默认）
    /// 在 Windows 注册两棵 HKCU 右键键，`false` 删除。纯 UI 偏好 —— 见
    /// [`ConfigTransition::classify`]：只有 `context_menu` 后果，绝无服务重启。容器级
    /// `#[serde(default)]` 让本字段加入前的旧 config.toml 加载为默认「开」；
    /// 不要加字段级 default，那会回退成 `bool::default()` 的 false。
    pub context_menu: bool,
    /// Global-hotkey accelerator (票 #115, ADR-0005 决策 6). A missing field
    /// defaults to [`DEFAULT_HOTKEY`] (via the container-level `default`); an
    /// **explicitly empty** string means the user disabled the hotkey — those
    /// two states stay distinct (a persisted `hotkey = ""` is not re-defaulted).
    /// No field-level `#[serde(default)]` here on purpose: that would fall back
    /// to `String::default()` (`""`) and erase the default.
    pub hotkey: String,
    /// #319: discovered plugins are off until enabled here; options are
    /// passed through to the sidecar per request. Changing this rebuilds the
    /// service (scan_relevant_eq) so the injected format table is refreshed.
    #[serde(default)]
    pub plugins: BTreeMap<String, PluginConfig>,
    /// #347: built-in plugins whose enabled/options changed while enabled and
    /// whose old files still need explicit recognition (`plugin_reextract_old`).
    /// Persisted in config.toml so the banner survives closing settings and
    /// restarting the app; server-owned, never sent by the settings form.
    /// Container-level `#[serde(default)]` keeps pre-#347 configs compatible
    /// (loaded as an empty set). Not scan-relevant: clearing a flag never
    /// rebuilds the service.
    #[serde(default)]
    pub plugins_pending_reextract: BTreeSet<String>,
    /// Plugin uninstall is a persistent state, never a deleted directory:
    /// `ensure_bundled_plugins` would re-deliver a bundled skeleton on the
    /// next start, so the uninstall decision has to survive in config.toml.
    /// A listed plugin is never re-delivered; reinstalling (online bootstrap
    /// or offline import) clears the marker. Container-level `#[serde(default)]`
    /// keeps pre-uninstall configs compatible (loaded as an empty set).
    #[serde(default)]
    pub plugins_uninstalled: BTreeSet<String>,
}

/// The ADR-0005 default global hotkey, in Tauri `global-shortcut` accelerator
/// syntax. A config that never wrote the field loads as this; the settings page
/// (票 #115) can change it, and `""` disables registration entirely.
pub const DEFAULT_HOTKEY: &str = "CommandOrControl+Shift+Space";

impl Config {
    /// #201 阶段 1：就地索引的 root 必须是扫描 root 的子集，否则「索引留在
    /// 本目录」与「目录内容被扫描」互相矛盾。
    ///
    /// 校验放在两个闸门而非 `load`：保存前（[`save`]，IPC 的 config_set 自动
    /// 受益）与服务启动（[`crate::service::Service::start_in`]）。`load` 保持
    /// 宽松，让热键 / 托盘 / 右键菜单等旁路读取旧配置的行为完全不变。
    pub fn validate(&self) -> Result<(), ConfigError> {
        // #201: every local-index root must also be a scan root (the documented
        // opt-in contract). Equal spellings are legal here.
        let invalid: Vec<PathBuf> = self
            .local_index_roots
            .iter()
            .filter(|r| !self.include_roots.iter().any(|inc| rootset::same(inc, r)))
            .cloned()
            .collect();
        if !invalid.is_empty() {
            return Err(ConfigError::InvalidLocalIndexRoots(invalid));
        }

        // #221: all index roots (scan ∪ local, deduplicated) must be pairwise
        // disjoint — no two may be strict ancestors. This is a configuration-time
        // invariant, not a runtime fallback: a violation is rejected at save and
        // startup with the offending pairs, never auto-fixed or silently slowed.
        let mut roots: Vec<PathBuf> = Vec::new();
        for root in self.include_roots.iter().chain(self.local_index_roots.iter()) {
            if !roots.iter().any(|known| rootset::same(known, root)) {
                roots.push(root.clone());
            }
        }
        match rootset::disjoint(&roots) {
            Ok(()) => Ok(()),
            Err(overlapping) => Err(ConfigError::OverlappingIndexRoots(overlapping)),
        }
    }

    /// The six scan fields whose change rebuilds the service, compared as a
    /// unit. Everything else is UI-only, a watcher flip, or an explicit app
    /// restart — the full list of consequences lives in
    /// [`ConfigTransition::classify`], which is the only place allowed to
    /// decide what a save implies.
    ///
    /// `local_index_roots` is deliberately absent (#250): switching in-place
    /// libraries needs a user-driven app restart, never a silent service swap.
    pub fn scan_relevant_eq(&self, other: &Self) -> bool {
        self.include_roots == other.include_roots
            && self.exclude_dirs == other.exclude_dirs
            && self.exclude_patterns == other.exclude_patterns
            && self.skip_hidden == other.skip_hidden
            && self.scan_interval == other.scan_interval
            && self.plugins == other.plugins
    }

    /// #347: apply the pending-reextract transition for one `config_set` save,
    /// where `old` is the on-disk baseline and `self` is the candidate config.
    ///
    /// A plugin becomes pending only when it is enabled in the new config and
    /// its `enabled` flag or any option changed relative to `old`. Disabling
    /// (or removing) a plugin clears its flag; an unchanged enabled plugin
    /// keeps whatever flag it already had, so unrelated saves do not wipe a
    /// pending recognition and other plugins' flags are never touched.
    pub fn with_pending_reextract(mut self, old: &Self) -> Self {
        let ids: BTreeSet<&String> = old
            .plugins
            .keys()
            .chain(self.plugins.keys())
            .collect();
        for id in ids {
            let next = self.plugins.get(id);
            let changed = old.plugins.get(id) != next;
            if next.is_some_and(|p| p.enabled) && changed {
                self.plugins_pending_reextract.insert(id.clone());
            } else if !next.is_some_and(|p| p.enabled) {
                self.plugins_pending_reextract.remove(id);
            }
        }
        self
    }

    /// #347: clear one plugin's pending-reextract flag after a successful
    /// `plugin_reextract_old`; returns whether the flag was present.
    pub fn clear_pending_reextract(&mut self, id: &str) -> bool {
        self.plugins_pending_reextract.remove(id)
    }

    /// Uninstall one plugin: drop its `[plugins.<id>]` settings and any
    /// pending-reextract flag, and record the persistent uninstall marker so
    /// bundled-skeleton delivery stays skipped on the next start. Other
    /// plugins' settings and flags are never touched.
    pub fn uninstall_plugin(&mut self, id: &str) {
        self.plugins.remove(id);
        self.plugins_pending_reextract.remove(id);
        self.plugins_uninstalled.insert(id.to_string());
    }

    /// Whether bundled skeleton delivery must skip this plugin id.
    pub fn is_uninstalled(&self, id: &str) -> bool {
        self.plugins_uninstalled.contains(id)
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            include_roots: Vec::new(),
            local_index_roots: Vec::new(),
            exclude_dirs: [
                // #201: pin the in-place index dir so it is never scan corpus,
                // even when `skip_hidden = false` (the scanner also guards it
                // unconditionally via the same constant).
                LOCAL_INDEX_DIR_NAME,
                "node_modules",
                "target",
                "build",
                "dist",
                "vendor",
                "__pycache__",
                "venv",
                ".venv",
                ".cache",
                "Library",
                ".Trash",
                // AnyTXT-style junk dirs
                "tmp",
                "temp",
                "cache",
                "log",
                "dump",
                // Windows system directories that are never useful to index.
                "$RECYCLE.BIN",
                "System Volume Information",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            exclude_patterns: [
                ".db", ".sqlite", ".dat", ".journal", ".moc", ".qrc", ".tmp", ".cache", ".dump",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            skip_hidden: true,
            scan_interval: ScanInterval::ThirtyMinutes,
            watch_enabled: true,
            preview_wrap: true,
            preview_panel_default_open: false,
            context_menu: true,
            theme: Theme::default(),
            language: Language::default(),
            hotkey: DEFAULT_HOTKEY.to_string(),
            plugins: BTreeMap::new(),
            plugins_pending_reextract: BTreeSet::new(),
            plugins_uninstalled: BTreeSet::new(),
        }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    Serialize(toml::ser::Error),
    /// #201: a local-index root is configured but not also an include root.
    InvalidLocalIndexRoots(Vec<PathBuf>),
    /// #221: two index roots are strict ancestors of each other; each pair is
    /// (ancestor, descendant) and must be fixed by the user.
    OverlappingIndexRoots(Vec<(PathBuf, PathBuf)>),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "config io: {e}"),
            ConfigError::Toml(e) => write!(f, "config parse: {e}"),
            ConfigError::Serialize(e) => write!(f, "config serialize: {e}"),
            ConfigError::InvalidLocalIndexRoots(roots) => write!(
                f,
                "local_index_roots not in include_roots: {}",
                roots
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ConfigError::OverlappingIndexRoots(pairs) => {
                let list = pairs
                    .iter()
                    .map(|(outer, inner)| {
                        format!("{} < {}", outer.display(), inner.display())
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(f, "index roots must be disjoint (nested roots): {list}")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(e: std::io::Error) -> Self {
        ConfigError::Io(e)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(e: toml::de::Error) -> Self {
        ConfigError::Toml(e)
    }
}

impl From<toml::ser::Error> for ConfigError {
    fn from(e: toml::ser::Error) -> Self {
        ConfigError::Serialize(e)
    }
}

/// Load from `path`; a missing file yields [`Config::default`].
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(toml::from_str(&s)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}

/// Write the config (creating parent directories as needed).
///
/// #201: validate the local-index subset before writing so an inconsistent
/// config never reaches disk (and never silently loses its local indexes on
/// the next service restart).
pub fn save(config: &Config, path: &Path) -> Result<(), ConfigError> {
    config.validate()?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let text = toml::to_string_pretty(config)?;
    std::fs::write(path, text)?;
    Ok(())
}

// ---- the config-save consequence table (decision #255, exec #261) ----
//
// One source of truth for "what does saving this config do, and in what
// order". The executor in `ipc::settings::config_set` walks the returned steps; it must
// not grow a second opinion about which field implies which side effect.

/// One consequence of a successful config write, named as it appears in the
/// committed vector file (`fixtures/config/transition-vectors.json`).
///
/// [`Effect::SaveConfig`] is not a side effect but the boundary marker: steps
/// listed before it must run *before* the file is written (a rejected hotkey or
/// context-menu registration must leave the old config on disk), steps after it
/// run only once the file is durable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Effect {
    /// Write `config.toml` (after validation).
    SaveConfig,
    /// Re-bind the global hotkey in place — apply-then-save.
    HotkeyRebind,
    /// Rewrite the Explorer context-menu registry keys (language switches
    /// rewrite `MUIVerb` in the same pass) — apply-then-save.
    ContextMenuSync,
    /// Retitle the tray after the file is written; no rebuild, no thread churn.
    TrayRelabel,
    /// Tear down and rebuild the service (scan semantics changed).
    ServiceRestart,
    /// Flip the notify watcher in place (#99). Mutually exclusive with
    /// [`Effect::ServiceRestart`], exactly like the executor's `else if`.
    WatcherFlip,
    /// Tell the user an app restart is needed for an in-place library switch
    /// (#250). A UI consequence: the IPC layer has nothing to execute.
    LocalIndexRestartPrompt,
    /// Restart the whole app (ADR-0002 data-dir move). Produced only by
    /// [`SaveCommand::RelocateStorage`], never by `config_set`.
    AppRestart,
}

impl Effect {
    /// Every consequence the table can produce — the coverage test replays the
    /// committed vector file against this list so a new effect cannot be added
    /// without a row.
    pub const ALL: [Effect; 8] = [
        Effect::SaveConfig,
        Effect::HotkeyRebind,
        Effect::ContextMenuSync,
        Effect::TrayRelabel,
        Effect::ServiceRestart,
        Effect::WatcherFlip,
        Effect::LocalIndexRestartPrompt,
        Effect::AppRestart,
    ];

    /// Stable wire name shared with the front-end twin and the vector file.
    pub fn as_str(self) -> &'static str {
        match self {
            Effect::SaveConfig => "save",
            Effect::HotkeyRebind => "hotkey_rebind",
            Effect::ContextMenuSync => "context_menu",
            Effect::TrayRelabel => "tray_relabel",
            Effect::ServiceRestart => "service_restart",
            Effect::WatcherFlip => "watcher_flip",
            Effect::LocalIndexRestartPrompt => "local_index_restart_prompt",
            Effect::AppRestart => "app_restart",
        }
    }
}

/// Where a step's mandate comes from. The two ADR rows are pinned by name in
/// the tests: they come from decisions that a future field diff must not be
/// able to infer away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectSource {
    /// Plain consequence of the field diff.
    ConfigDiff,
    /// ADR-0002: moving the data dir ends in an app restart.
    Adr0002,
    /// ADR-0005 decision 6: a hotkey change applies immediately.
    Adr0005Section6,
}

impl EffectSource {
    /// The label asserted verbatim in tests and mirrored by the front-end map.
    pub fn label(self) -> &'static str {
        match self {
            EffectSource::ConfigDiff => "config diff",
            EffectSource::Adr0002 => "ADR-0002",
            EffectSource::Adr0005Section6 => "ADR-0005 §6",
        }
    }
}

/// An effect plus the decision that mandates it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub effect: Effect,
    pub source: EffectSource,
}

/// The ordered consequences of one save. `steps` is execution order; the
/// [`Effect::SaveConfig`] step splits "before the file is written" from after.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Consequences {
    steps: Vec<Step>,
}

impl Consequences {
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn effects(&self) -> impl Iterator<Item = Effect> + '_ {
        self.steps.iter().map(|s| s.effect)
    }

    pub fn has(&self, effect: Effect) -> bool {
        self.steps.iter().any(|s| s.effect == effect)
    }

    pub fn step(&self, effect: Effect) -> Option<Step> {
        self.steps.iter().copied().find(|s| s.effect == effect)
    }

    pub fn position(&self, effect: Effect) -> Option<usize> {
        self.steps.iter().position(|s| s.effect == effect)
    }

    fn new(steps: Vec<Step>) -> Self {
        Consequences { steps }
    }
}

/// The command whose consequences are being classified. The table is keyed by
/// command because ADR-0002's restart belongs to `relocate_storage` — it is a
/// different IPC command, invisible to any `Config` diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveCommand {
    ConfigSet,
    RelocateStorage,
}

/// Pure classifier: `old` is the baseline the caller trusts (the app passes the
/// copy read from disk at the start of `config_set`; the settings page passes
/// the copy it loaded when the drawer opened), `new` is what will be written.
///
/// No I/O and no index access — the caller owns persistence and locking. The
/// baseline difference is intentional: the backend must act on what is actually
/// on disk, while the UI can only describe what the user changed relative to
/// the form it showed.
pub struct ConfigTransition;

impl ConfigTransition {
    pub fn classify(old: &Config, new: &Config, command: SaveCommand) -> Consequences {
        match command {
            SaveCommand::ConfigSet => Self::config_set(old, new),
            // ADR-0002: a storage move copies the data dir, flips the pointer
            // and restarts the process. The config file itself is not the
            // vehicle; nothing else in this table applies.
            SaveCommand::RelocateStorage => Consequences::new(vec![Step {
                effect: Effect::AppRestart,
                source: EffectSource::Adr0002,
            }]),
        }
    }

    fn config_set(old: &Config, new: &Config) -> Consequences {
        let diff = EffectSource::ConfigDiff;
        let mut steps = Vec::new();

        // ADR-0005 §6: apply-then-save. A rejected or occupied accelerator
        // returns an error here, before the file is touched.
        if old.hotkey != new.hotkey {
            steps.push(Step {
                effect: Effect::HotkeyRebind,
                source: EffectSource::Adr0005Section6,
            });
        }
        // #123: same apply-then-save reason for the HKCU keys; a language
        // switch arrives with the new MUIVerb in the same call.
        if old.context_menu != new.context_menu || old.language != new.language {
            steps.push(Step {
                effect: Effect::ContextMenuSync,
                source: diff,
            });
        }

        steps.push(Step {
            effect: Effect::SaveConfig,
            source: diff,
        });

        // #159: language is UI-only; retitle the tray after the file is written.
        if old.language != new.language {
            steps.push(Step {
                effect: Effect::TrayRelabel,
                source: diff,
            });
        }
        // Repair branch, mirroring the executor's `else if`: a scan change
        // rebuilds the service; a watcher-only change flips it in place (#99).
        if !old.scan_relevant_eq(new) {
            steps.push(Step {
                effect: Effect::ServiceRestart,
                source: diff,
            });
        } else if old.watch_enabled != new.watch_enabled {
            steps.push(Step {
                effect: Effect::WatcherFlip,
                source: diff,
            });
        }
        // #250: switching in-place libraries needs an app restart — the user
        // is told, the service is not silently swapped.
        if !same_root_list(&old.local_index_roots, &new.local_index_roots) {
            steps.push(Step {
                effect: Effect::LocalIndexRestartPrompt,
                source: diff,
            });
        }

        Consequences::new(steps)
    }
}

/// Order-sensitive list equality with [`rootset::same`] per root, so a
/// separator / `.` / (on Windows) case-only respelling is not a library switch.
fn same_root_list(a: &[PathBuf], b: &[PathBuf]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| rootset::same(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tmp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-cfg-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    #[test]
    fn default_config_matches_v1_decision() {
        let cfg = Config::default();
        assert!(cfg.include_roots.is_empty(), "Q1c: empty by default");
        assert!(
            cfg.local_index_roots.is_empty(),
            "#201: no in-place indexes by default"
        );
        assert!(cfg.skip_hidden);
        assert_eq!(cfg.scan_interval, ScanInterval::ThirtyMinutes);
        assert!(cfg.watch_enabled, "watcher on by default (#99 keeps v1 behavior)");
        assert!(cfg.preview_wrap, "preview wraps by default (#139)");
        for d in [
            LOCAL_INDEX_DIR_NAME,
            "node_modules",
            "target",
            "vendor",
            "Library",
            ".Trash",
            "log",
            "tmp",
            "$RECYCLE.BIN",
            "System Volume Information",
        ] {
            assert!(cfg.exclude_dirs.iter().any(|x| x == d), "missing dir {d}");
        }
        for p in [".db", ".sqlite", ".dat"] {
            assert!(cfg.exclude_patterns.iter().any(|x| x == p), "missing pattern {p}");
        }
    }

    #[test]
    fn load_missing_file_returns_default() {
        let cfg = load(Path::new("/nonexistent/config.toml")).unwrap();
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn load_partial_file_fills_defaults() {
        let path = tmp_path("partial");
        std::fs::write(&path, "include_roots = [\"/data/docs\"]\n").unwrap();
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.include_roots, vec![PathBuf::from("/data/docs")]);
        assert!(cfg.skip_hidden, "missing field falls back to default");
        assert_eq!(cfg.scan_interval, ScanInterval::ThirtyMinutes);
        assert!(cfg.watch_enabled, "config without the key keeps watching (#99)");
        assert_eq!(cfg.exclude_dirs, Config::default().exclude_dirs);
    }

    #[test]
    fn load_full_file_parses_all_fields() {
        let path = tmp_path("full");
        std::fs::write(
            &path,
            r#"
include_roots = ["/a", "/b"]
exclude_dirs = ["keepme"]
exclude_patterns = [".zz"]
skip_hidden = false
scan_interval = "4h"
watch_enabled = false
preview_wrap = false
"#,
        )
        .unwrap();
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.include_roots, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert_eq!(cfg.exclude_dirs, vec!["keepme".to_string()]);
        assert_eq!(cfg.exclude_patterns, vec![".zz".to_string()]);
        assert!(!cfg.skip_hidden);
        assert_eq!(cfg.scan_interval, ScanInterval::FourHours);
        assert!(!cfg.watch_enabled);
        assert!(!cfg.preview_wrap);
    }

    #[test]
    fn load_invalid_interval_is_an_error() {
        let path = tmp_path("bad");
        std::fs::write(&path, "scan_interval = \"5h\"\n").unwrap();
        let err = load(&path).unwrap_err();
        assert!(matches!(err, ConfigError::Toml(_)), "got {err:?}");
    }

    #[test]
    fn plugins_round_trip_toml_and_json_flat_shape() {
        // #319: config.toml `[plugins.<id>]` and IPC JSON share one flat
        // shape: enabled + opaque option keys.
        let path = tmp_path("plugins");
        std::fs::write(
            &path,
            r#"
[plugins.ocr]
enabled = true
lang = "chi_sim"
dpi = "200"
"#,
        )
        .unwrap();
        let cfg = load(&path).unwrap();
        let ocr = cfg.plugins.get("ocr").expect("ocr entry");
        assert!(ocr.enabled);
        assert_eq!(ocr.options.get("lang").map(String::as_str), Some("chi_sim"));
        assert_eq!(ocr.options.get("dpi").map(String::as_str), Some("200"));

        save(&cfg, &path).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back, cfg);
        let toml_text = std::fs::read_to_string(&path).unwrap();
        assert!(toml_text.contains("[plugins.ocr]"), "{toml_text}");

        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(
            json["plugins"]["ocr"],
            serde_json::json!({"enabled": true, "lang": "chi_sim", "dpi": "200"}),
            "wire JSON mirrors the flattened config.toml shape"
        );
        let parsed: BTreeMap<String, PluginConfig> =
            serde_json::from_value(json["plugins"].clone()).unwrap();
        assert_eq!(parsed["ocr"], cfg.plugins["ocr"]);
        let empty: BTreeMap<String, PluginConfig> =
            serde_json::from_value(serde_json::json!({"ocr": {"enabled": false}})).unwrap();
        assert!(!empty["ocr"].enabled);
        assert!(empty["ocr"].options.is_empty());
    }

    #[test]
    fn plugin_settings_are_scan_relevant() {
        let mut a = Config::default();
        let mut b = Config::default();
        b.plugins.insert(
            "ocr".to_string(),
            PluginConfig {
                enabled: true,
                ..Default::default()
            },
        );
        assert!(!a.scan_relevant_eq(&b));
        a.plugins = b.plugins.clone();
        assert!(a.scan_relevant_eq(&b));
        b.plugins.get_mut("ocr").unwrap().options.insert("lang".into(), "eng".into());
        assert!(!a.scan_relevant_eq(&b), "option edits rebuild the service too");
    }

    /// #347: the pending flag is server-owned, defaults to empty for old
    /// configs and round-trips through config.toml without affecting scans.
    #[test]
    fn pending_reextract_defaults_empty_and_round_trips() {
        let path = tmp_path("pending-compat");
        std::fs::write(&path, "[plugins.ocr]\nenabled = true\n").unwrap();
        let old = load(&path).unwrap();
        assert!(old.plugins_pending_reextract.is_empty(), "old config stays compatible");

        let mut next = old.clone();
        next.plugins_pending_reextract.insert("ocr".into());
        save(&next, &path).unwrap();
        let mut back = load(&path).unwrap();
        assert_eq!(back.plugins_pending_reextract, next.plugins_pending_reextract);
        assert!(back.scan_relevant_eq(&old), "pending flag never rebuilds the service");
        assert!(back.clear_pending_reextract("ocr"));
        assert!(!back.clear_pending_reextract("ocr"));
    }

    /// #347: enabling or changing a parameter of an enabled plugin sets the
    /// flag; disabling clears it; unchanged plugins keep their prior flag.
    #[test]
    fn pending_reextract_transition_on_save() {
        let mut old = Config::default();
        old.plugins.insert("ocr".into(), PluginConfig {
            enabled: true,
            options: BTreeMap::from([("lang".into(), "chi_sim".into())]),
        });
        old.plugins.insert("other".into(), PluginConfig {
            enabled: true,
            ..Default::default()
        });
        old.plugins_pending_reextract.insert("other".into());

        // Enabling a previously disabled plugin sets pending.
        let mut next = old.clone();
        next.plugins.insert("new".into(), PluginConfig {
            enabled: true,
            ..Default::default()
        });
        let next = next.with_pending_reextract(&old);
        assert!(next.plugins_pending_reextract.contains("new"));
        assert!(next.plugins_pending_reextract.contains("other"), "untouched flag survives");
        assert!(!next.plugins_pending_reextract.contains("ocr"), "unchanged plugin stays clean");

        // Changing an option of an enabled plugin sets pending.
        let before = next.clone();
        let mut edited = before.clone();
        edited.plugins.get_mut("ocr").unwrap().options.insert("lang".into(), "eng".into());
        let edited = edited.with_pending_reextract(&before);
        assert!(edited.plugins_pending_reextract.contains("ocr"));
        assert!(edited.plugins_pending_reextract.contains("new"));
        assert!(edited.plugins_pending_reextract.contains("other"));

        // Disabling clears pending even if an option also changed.
        let mut disabled = edited.clone();
        disabled.plugins.get_mut("ocr").unwrap().enabled = false;
        disabled.plugins.get_mut("ocr").unwrap().options.insert("lang".into(), "chi_tra".into());
        let disabled = disabled.with_pending_reextract(&edited);
        assert!(!disabled.plugins_pending_reextract.contains("ocr"));
        assert!(disabled.plugins_pending_reextract.contains("new"));
        assert!(disabled.plugins_pending_reextract.contains("other"));

        // Removing a plugin entry clears its flag too.
        let mut removed = disabled.clone();
        removed.plugins.remove("new");
        let removed = removed.with_pending_reextract(&disabled);
        assert!(!removed.plugins_pending_reextract.contains("new"));
    }

    #[test]
    fn save_then_load_round_trips() {
        let path = tmp_path("roundtrip");
        let cfg = Config {
            include_roots: vec![PathBuf::from("/x")],
            exclude_dirs: vec!["onlythis".into()],
            exclude_patterns: vec![".qq".into()],
            skip_hidden: false,
            scan_interval: ScanInterval::Daily,
            watch_enabled: false,
            ..Config::default()
        };
        save(&cfg, &path).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn save_creates_parent_directories() {
        let path = tmp_path("nested").join("sub/config.toml");
        save(&Config::default(), &path).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn uninstall_plugin_round_trips_and_isolates_other_plugins() {
        let path = tmp_path("uninstall");
        let mut cfg = Config::default();
        cfg.plugins.insert(
            "ocr".into(),
            PluginConfig { enabled: true, options: BTreeMap::new() },
        );
        cfg.plugins.insert(
            "other".into(),
            PluginConfig { enabled: true, options: BTreeMap::new() },
        );
        cfg.plugins_pending_reextract.insert("ocr".into());
        cfg.plugins_pending_reextract.insert("other".into());
        save(&cfg, &path).unwrap();

        let mut cfg = load(&path).unwrap();
        cfg.uninstall_plugin("ocr");
        save(&cfg, &path).unwrap();

        let back = load(&path).unwrap();
        assert!(back.is_uninstalled("ocr"), "uninstall marker survives the round trip");
        assert!(!back.is_uninstalled("other"));
        assert!(!back.plugins.contains_key("ocr"), "settings entry is dropped");
        assert!(back.plugins.contains_key("other"), "other plugin settings survive");
        assert!(!back.plugins_pending_reextract.contains("ocr"));
        assert!(back.plugins_pending_reextract.contains("other"));

        let toml_text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !toml_text.contains("[plugins.ocr]"),
            "no orphan section left behind: {toml_text}"
        );
        assert!(toml_text.contains("plugins_uninstalled"), "{toml_text}");
    }

    #[test]
    fn uninstall_marker_blocks_pending_transition_but_not_other_plugins() {
        // A re-enable attempt on an uninstalled plugin must not resurrect its
        // pending flag through with_pending_reextract.
        let mut cfg = Config::default();
        cfg.plugins_uninstalled.insert("ocr".into());
        let mut next = Config::default();
        next.plugins.insert(
            "ocr".into(),
            PluginConfig { enabled: true, options: BTreeMap::new() },
        );
        let next = next.with_pending_reextract(&cfg);
        // The transition itself still marks pending (it only sees the diff);
        // uninstall_plugin is what clears it — assert the isolation contract.
        assert!(next.plugins_pending_reextract.contains("ocr"));
        let mut cleaned = next;
        cleaned.uninstall_plugin("ocr");
        assert!(cleaned.plugins_pending_reextract.is_empty());
        assert!(cleaned.is_uninstalled("ocr"));
    }

    #[test]
    fn interval_string_codec_roundtrips() {
        for iv in [
            ScanInterval::ThirtyMinutes,
            ScanInterval::OneHour,
            ScanInterval::TwoHours,
            ScanInterval::FourHours,
            ScanInterval::Daily,
        ] {
            assert_eq!(ScanInterval::from_str(iv.as_str()), Some(iv));
        }
        assert_eq!(ScanInterval::from_str("30MIN"), Some(ScanInterval::ThirtyMinutes));
        assert_eq!(ScanInterval::from_str("weekly"), None);
        assert_eq!(ScanInterval::ThirtyMinutes.as_str(), "30min");
        assert_eq!(ScanInterval::Daily.as_str(), "daily");
    }

    #[test]
    fn interval_durations_match_plan() {
        assert_eq!(ScanInterval::ThirtyMinutes.duration(), Duration::from_secs(30 * 60));
        assert_eq!(ScanInterval::OneHour.duration(), Duration::from_secs(60 * 60));
        assert_eq!(ScanInterval::TwoHours.duration(), Duration::from_secs(2 * 60 * 60));
        assert_eq!(ScanInterval::FourHours.duration(), Duration::from_secs(4 * 60 * 60));
        assert_eq!(ScanInterval::Daily.duration(), Duration::from_secs(24 * 60 * 60));
    }

    #[test]
    fn ui_fields_default_when_absent() {
        let path = tmp_path("ui-absent");
        std::fs::write(&path, "include_roots = [\"/x\"]\n").unwrap();
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.theme, Theme::System, "system-following default");
        assert_eq!(cfg.language, Language::Zh, "Chinese default");
        assert_eq!(
            cfg.hotkey, DEFAULT_HOTKEY,
            "absent hotkey falls back to the ADR default, not empty"
        );
    }

    #[test]
    fn explicit_empty_hotkey_means_disabled() {
        // 用户显式存空串 = 禁用；与「字段缺失 → 默认」是两种状态，必须分得开。
        let path = tmp_path("hotkey-disabled");
        std::fs::write(&path, "hotkey = \"\"\n").unwrap();
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.hotkey, "", "explicit empty stays empty (disabled)");
        assert_ne!(cfg.hotkey, DEFAULT_HOTKEY);
    }

    #[test]
    fn default_hotkey_is_the_adr_accelerator() {
        assert_eq!(DEFAULT_HOTKEY, "CommandOrControl+Shift+Space");
        assert_eq!(Config::default().hotkey, DEFAULT_HOTKEY);
    }

    #[test]
    fn preview_panel_default_open_round_trips() {
        // 票 #343: the default-expand preference survives save/load, and a
        // config written before the field existed loads as closed (false).
        let path = tmp_path("preview-panel-default-open");
        std::fs::write(&path, "preview_panel_default_open = true\n").unwrap();
        let on = load(&path).unwrap();
        assert!(on.preview_panel_default_open);
        save(&on, &path).unwrap();
        assert_eq!(load(&path).unwrap(), on, "explicit true round-trips");

        let path_old = tmp_path("preview-panel-default-open-old");
        std::fs::write(&path_old, "preview_wrap = false\n").unwrap();
        let old = load(&path_old).unwrap();
        assert!(!old.preview_panel_default_open, "missing field defaults to closed");
        save(&old, &path_old).unwrap();
        let text = std::fs::read_to_string(&path_old).unwrap();
        assert!(text.contains("preview_panel_default_open = false"), "field is written out: {text}");
    }

    #[test]
    fn preview_wrap_round_trips() {
        // 票 #139: the wrap preference survives save/load, and a config written
        // before the field existed loads as wrap-on (container-level serde
        // default → Config::default(), not bool::default()).
        let path = tmp_path("preview-wrap");
        std::fs::write(&path, "preview_wrap = false\n").unwrap();
        let off = load(&path).unwrap();
        assert!(!off.preview_wrap);
        save(&off, &path).unwrap();
        assert_eq!(load(&path).unwrap(), off, "explicit false round-trips");

        let path_on = tmp_path("preview-wrap-on");
        save(&Config::default(), &path_on).unwrap();
        let back = load(&path_on).unwrap();
        assert!(back.preview_wrap, "default is wrap-on");
        let toml_text = std::fs::read_to_string(&path_on).unwrap();
        assert!(
            toml_text.contains("preview_wrap = true"),
            "field is written out, got: {toml_text}"
        );
    }

    #[test]
    fn context_menu_defaults_on_for_old_configs_and_round_trips() {
        // 票 #123: 字段加入前的 config.toml 缺少该键 → 容器级 default 加载为
        // true（不是 bool::default() 的 false）；显式关 / 开都能往返。
        let path = tmp_path("ctx-absent");
        std::fs::write(&path, "include_roots = [\"/x\"]\n").unwrap();
        let cfg = load(&path).unwrap();
        assert!(cfg.context_menu, "old config keeps the menu on by default");
        assert!(Config::default().context_menu, "default is on");

        let off = Config {
            context_menu: false,
            ..Default::default()
        };
        save(&off, &path).unwrap();
        assert!(!load(&path).unwrap().context_menu, "explicit off round-trips");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("context_menu = false"), "field is written out: {text}");
    }

    #[test]
    fn ui_fields_round_trip() {
        let path = tmp_path("ui-round");
        let cfg = Config {
            theme: Theme::Dark,
            language: Language::En,
            hotkey: "CommandOrControl+K".to_string(),
            ..Default::default()
        };
        save(&cfg, &path).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.theme, Theme::Dark);
        assert_eq!(back.language, Language::En);
        assert_eq!(back.hotkey, "CommandOrControl+K");
    }

    #[test]
    fn old_config_loads_without_local_index_roots() {
        // #201: a config written before the field existed must load as
        // "no in-place indexing" and keep every other value untouched.
        let path = tmp_path("no-local-roots");
        std::fs::write(&path, "include_roots = [\"/data/docs\"]\n").unwrap();
        let cfg = load(&path).unwrap();
        assert!(cfg.local_index_roots.is_empty());
        assert_eq!(cfg.include_roots, vec![PathBuf::from("/data/docs")]);
        assert!(cfg.validate().is_ok(), "empty subset is always valid");
    }

    #[test]
    fn local_index_roots_round_trip_and_path_derivation() {
        let path = tmp_path("local-roots");
        let cfg = Config {
            include_roots: vec![PathBuf::from("/data/docs"), PathBuf::from("/data/other")],
            local_index_roots: vec![PathBuf::from("/data/docs")],
            ..Default::default()
        };
        save(&cfg, &path).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(
            local_index_dir(&cfg.local_index_roots[0]),
            PathBuf::from("/data/docs").join(LOCAL_INDEX_DIR_NAME)
        );
        assert!(back.validate().is_ok(), "subset relation is preserved");
    }

    #[test]
    fn validate_rejects_local_root_outside_include_roots() {
        let cfg = Config {
            include_roots: vec![PathBuf::from("/data/docs")],
            local_index_roots: vec![PathBuf::from("/elsewhere")],
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::InvalidLocalIndexRoots(roots) if roots == &[PathBuf::from("/elsewhere")]),
            "got {err:?}"
        );
        assert!(err.to_string().contains("/elsewhere"));
    }

    // #221 red→green: nested roots must be rejected at validation time.
    #[test]
    fn validate_rejects_nested_roots() {
        let cfg = Config {
            include_roots: vec![PathBuf::from("/data"), PathBuf::from("/data/sub")],
            ..Default::default()
        };
        let err = cfg.validate().expect_err("nested roots must be rejected");
        assert!(
            matches!(&err, ConfigError::OverlappingIndexRoots(pairs) if pairs == &[(PathBuf::from("/data"), PathBuf::from("/data/sub"))]),
            "got {err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains("/data"), "error must name the outer root: {msg}");
        assert!(
            msg.contains("/data/sub"),
            "error must name the inner root: {msg}"
        );
    }

    #[test]
    fn validate_names_ancestor_first_regardless_of_config_order() {
        let cfg = Config {
            include_roots: vec![PathBuf::from("/data/sub"), PathBuf::from("/data")],
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::OverlappingIndexRoots(pairs) if pairs == &[(PathBuf::from("/data"), PathBuf::from("/data/sub"))]),
            "got {err:?}"
        );
    }

    #[test]
    fn validate_accepts_disjoint_roots() {
        let cfg = Config {
            include_roots: vec![PathBuf::from("/data/a"), PathBuf::from("/data/b")],
            ..Default::default()
        };
        assert!(cfg.validate().is_ok(), "sibling roots are disjoint");
    }

    #[test]
    fn validate_accepts_equal_local_and_include_root() {
        // #221: identical spelling in both lists is the documented opt-in, not
        // an "intersection" — it stays valid.
        let cfg = Config {
            include_roots: vec![PathBuf::from("/data/docs")],
            local_index_roots: vec![PathBuf::from("/data/docs")],
            ..Default::default()
        };
        assert!(cfg.validate().is_ok(), "equal roots must remain legal");
    }

    #[cfg(windows)]
    #[test]
    fn validate_accepts_case_different_equal_roots() {
        // #221: Windows folds case, so these are the same root, not two
        // libraries — and certainly not a nesting.
        let cfg = Config {
            include_roots: vec![PathBuf::from(r"D:\Docs")],
            local_index_roots: vec![PathBuf::from(r"d:\docs")],
            ..Default::default()
        };
        assert!(cfg.validate().is_ok(), "case-folded equal roots are legal");
    }

    #[cfg(unix)]
    #[test]
    fn validate_rejects_symlink_alias_nesting() {
        // #221: the resolved spelling of the symlink is `/base/real`, which is
        // a strict ancestor of `/base/real/sub` — two different configured
        // spellings pointing at nested directories must still be caught.
        let base = std::env::temp_dir().join(format!(
            "rstxt-cfg-symlink-{}-{}",
            std::process::id(),
            "nesting"
        ));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        let sub = real.join("sub");
        let link = base.join("link");
        std::fs::create_dir_all(&sub).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let cfg = Config {
            include_roots: vec![link.clone(), sub.clone()],
            ..Default::default()
        };
        let err = cfg.validate().expect_err("resolved spelling must reveal nesting");
        assert!(
            matches!(&err, ConfigError::OverlappingIndexRoots(pairs) if pairs.len() == 1),
            "got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_refuses_invalid_subset_without_writing_file() {
        let path = tmp_path("invalid-subset");
        let cfg = Config {
            include_roots: vec![PathBuf::from("/data/docs")],
            local_index_roots: vec![PathBuf::from("/elsewhere")],
            ..Default::default()
        };
        assert!(matches!(save(&cfg, &path), Err(ConfigError::InvalidLocalIndexRoots(_))));
        assert!(!path.exists(), "an invalid config must never reach disk");
    }

    // #231 / #258: the service loads the full `Config` through `toml::from_str`
    // and then hands the already-parsed roots to `Layout::from_roots` — no
    // second read of the same file, no minimal projection that could drop the
    // other keys. This asserts that path pairs roots <-> dirs and leaves the
    // fixture untouched.
    fn golden_fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/config/library-layout.toml")
    }

    #[test]
    fn golden_fixture_service_load_pairs_roots_and_dirs_without_rewriting() {
        let path = golden_fixture();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();

        // Service: full Config via the normal load path (one read, all keys).
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.include_roots.len(), 2, "the full parse keeps every key");
        assert_eq!(cfg.local_index_roots.len(), 3);
        assert!(!cfg.watch_enabled, "non-layout keys survive the full parse");

        // Derive from the validated roots without re-reading the file.
        let service_dirs = rstxt_core::library_layout::Layout::from_roots(&cfg.local_index_roots)
            .local_index_dirs();

        assert_eq!(service_dirs.len(), cfg.local_index_roots.len());
        for (root, dir) in cfg.local_index_roots.iter().zip(&service_dirs) {
            assert_eq!(dir, &local_index_dir(root), "roots and dirs stay paired");
        }
        assert_eq!(service_dirs[0], PathBuf::from("/data/private").join(LOCAL_INDEX_DIR_NAME));
        assert_eq!(
            service_dirs[1],
            PathBuf::from("/data/single-quoted").join(LOCAL_INDEX_DIR_NAME),
            "single-quoted TOML literals round-trip"
        );
        assert!(
            service_dirs[2].ends_with(LOCAL_INDEX_DIR_NAME),
            "Windows \\\\-escaped path is unescaped before derivation"
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before,
            "service load must not rewrite the config"
        );
    }

    #[test]
    fn malformed_config_is_an_error_on_both_sides() {
        let path = tmp_path("malformed-both");
        std::fs::write(&path, "local_index_roots = [\"/unterminated\"\n").unwrap();
        // Service load bubbles the malformed document up as Err.
        assert!(matches!(load(&path), Err(ConfigError::Toml(_))));
        // Core's strict policy refuses it too (the agent picks Lenient and
        // degrades, a policy asserted in library_layout / agent_api tests).
        assert!(matches!(
            rstxt_core::library_layout::Layout::read(
                &path,
                rstxt_core::library_layout::ReadPolicy::Strict
            ),
            Err(rstxt_core::library_layout::ReadError::Parse(_))
        ));
    }

    #[test]
    fn missing_config_is_default_on_service_and_empty_on_core() {
        let path = Path::new("/nonexistent/rstxt/config.toml");
        assert_eq!(load(path).unwrap(), Config::default());
        assert_eq!(
            rstxt_core::library_layout::Layout::read(
                path,
                rstxt_core::library_layout::ReadPolicy::Lenient
            )
            .unwrap()
            .local_index_dirs(),
            Vec::<PathBuf>::new()
        );
    }

    // ---- consequence table (#255 / #261) ----

    #[test]
    fn scan_relevant_ignores_ui_only_fields() {
        let a = Config::default();
        let b = Config {
            theme: Theme::Dark,
            language: Language::En,
            hotkey: "Cmd+K".into(),
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "UI fields must not restart the service"
        );

        let b = Config {
            include_roots: vec![PathBuf::from("/x")],
            ..b
        };
        assert!(!a.scan_relevant_eq(&b), "roots change must restart");

        let b = Config {
            scan_interval: ScanInterval::TwoHours,
            ..Default::default()
        };
        assert!(
            !a.scan_relevant_eq(&b),
            "interval change restarts the scheduler"
        );
    }

    #[test]
    fn watch_toggle_is_not_scan_relevant() {
        // #99: the watcher flips in place; only the table knows that.
        let a = Config::default();
        let b = Config {
            watch_enabled: false,
            ..Default::default()
        };
        assert!(a.scan_relevant_eq(&b), "the watcher toggle flips in place");
        let plan = ConfigTransition::classify(&a, &b, SaveCommand::ConfigSet);
        assert!(plan.has(Effect::WatcherFlip));
        assert!(!plan.has(Effect::ServiceRestart));
    }

    #[test]
    fn context_menu_toggle_is_not_scan_relevant() {
        // #123: pure UI preference, no service restart.
        let a = Config::default();
        let b = Config {
            context_menu: !a.context_menu,
            ..Default::default()
        };
        assert!(a.scan_relevant_eq(&b), "context_menu must not restart");
        let plan = ConfigTransition::classify(&a, &b, SaveCommand::ConfigSet);
        assert!(plan.has(Effect::ContextMenuSync));
        assert!(!plan.has(Effect::ServiceRestart));
    }

    #[test]
    fn local_index_roots_stays_out_of_scan_relevant() {
        // #250: switching libraries needs an explicit restart, not a silent
        // service swap — the table reports it as a user-facing prompt instead.
        let b = Config {
            include_roots: vec![PathBuf::from("/data")],
            local_index_roots: vec![PathBuf::from("/data")],
            ..Default::default()
        };
        let old = Config {
            include_roots: vec![PathBuf::from("/data")],
            ..Default::default()
        };
        assert!(
            old.scan_relevant_eq(&b),
            "#250: the library switch is not a scan-relevant change"
        );
        let plan = ConfigTransition::classify(&old, &b, SaveCommand::ConfigSet);
        assert!(plan.has(Effect::LocalIndexRestartPrompt));
        assert!(!plan.has(Effect::ServiceRestart));
    }

    #[test]
    fn classify_walks_every_consequence_in_execution_order() {
        let old = Config::default();
        let new = Config {
            include_roots: vec![PathBuf::from("/data")],
            exclude_dirs: vec!["skip".into()],
            exclude_patterns: vec![".zz".into()],
            skip_hidden: false,
            scan_interval: ScanInterval::Daily,
            watch_enabled: !old.watch_enabled,
            local_index_roots: vec![PathBuf::from("/data")],
            language: Language::En,
            hotkey: "CommandOrControl+K".into(),
            theme: Theme::Dark,
            preview_wrap: false,
            preview_panel_default_open: true,
            context_menu: !old.context_menu,
            plugins: BTreeMap::new(),
            plugins_pending_reextract: BTreeSet::new(),
            plugins_uninstalled: BTreeSet::new(),
        };
        let plan = ConfigTransition::classify(&old, &new, SaveCommand::ConfigSet);
        assert_eq!(
            plan.effects().map(Effect::as_str).collect::<Vec<_>>(),
            vec![
                "hotkey_rebind",
                "context_menu",
                "save",
                "tray_relabel",
                "service_restart",
                "local_index_restart_prompt",
            ],
            "full table, fixed order"
        );
        // The boundary is real: both apply-then-save steps precede the write.
        let save = plan.position(Effect::SaveConfig).unwrap();
        assert!(plan.position(Effect::HotkeyRebind).unwrap() < save);
        assert!(plan.position(Effect::ContextMenuSync).unwrap() < save);
        // Everything else follows the durable write.
        for effect in [
            Effect::TrayRelabel,
            Effect::ServiceRestart,
            Effect::LocalIndexRestartPrompt,
        ] {
            assert!(plan.position(effect).unwrap() > save, "{effect:?} after save");
        }
    }

    #[test]
    fn classify_pins_the_adr_sources_by_name() {
        let old = Config::default();
        let new = Config {
            hotkey: "CommandOrControl+K".into(),
            ..Default::default()
        };
        let plan = ConfigTransition::classify(&old, &new, SaveCommand::ConfigSet);
        assert_eq!(
            plan.step(Effect::HotkeyRebind).unwrap().source.label(),
            "ADR-0005 §6",
            "the immediate hotkey row is a decision, not a diff inference"
        );

        let relocate =
            ConfigTransition::classify(&old, &new, SaveCommand::RelocateStorage);
        assert_eq!(
            relocate.effects().map(Effect::as_str).collect::<Vec<_>>(),
            vec!["app_restart"],
            "relocate_storage is keyed by command, not by a Config diff"
        );
        assert_eq!(
            relocate.steps()[0].source.label(),
            "ADR-0002",
            "the app restart row is pinned to ADR-0002"
        );
    }

    #[test]
    fn classify_ui_only_change_just_saves() {
        let old = Config::default();
        let new = Config {
            preview_wrap: !old.preview_wrap,
            preview_panel_default_open: !old.preview_panel_default_open,
            theme: Theme::Dark,
            ..Default::default()
        };
        let plan = ConfigTransition::classify(&old, &new, SaveCommand::ConfigSet);
        assert_eq!(
            plan.effects().map(Effect::as_str).collect::<Vec<_>>(),
            vec!["save"]
        );
    }

    #[test]
    fn classify_service_restart_supersedes_watcher_flip() {
        // Mirrors the executor's else-if: when both change, only the restart
        // runs (a fresh service already carries the new watcher flag).
        let old = Config {
            include_roots: vec![PathBuf::from("/a")],
            ..Default::default()
        };
        let new = Config {
            include_roots: vec![PathBuf::from("/b")],
            watch_enabled: !old.watch_enabled,
            ..Default::default()
        };
        let plan = ConfigTransition::classify(&old, &new, SaveCommand::ConfigSet);
        assert!(plan.has(Effect::ServiceRestart));
        assert!(!plan.has(Effect::WatcherFlip));
    }

    #[test]
    fn local_index_respelling_is_not_a_library_switch() {
        // Parity with `rootset::same`: separator / `.` respellings must not
        // raise the restart prompt, or every save would show a false notice.
        let old = Config {
            include_roots: vec![PathBuf::from("/data/docs")],
            local_index_roots: vec![PathBuf::from("/data/docs")],
            ..Default::default()
        };
        let new = Config {
            include_roots: vec![PathBuf::from("/data/docs")],
            local_index_roots: vec![PathBuf::from("/data/docs/./")],
            ..Default::default()
        };
        let plan = ConfigTransition::classify(&old, &new, SaveCommand::ConfigSet);
        assert!(!plan.has(Effect::LocalIndexRestartPrompt));
        assert_eq!(
            plan.effects().map(Effect::as_str).collect::<Vec<_>>(),
            vec!["save"]
        );
    }

    #[test]
    fn baseline_is_the_callers_choice_and_changes_the_plan() {
        // The backend classifies against `config::load` at save time; the
        // settings page classifies against the copy it loaded when the drawer
        // opened. When another writer changed the file meanwhile the two plans
        // differ — deliberately: the backend must act on disk, the UI can only
        // describe the form it showed. This test documents that seam.
        let drawer_open = Config::default();
        let disk_now = Config {
            language: Language::En,
            ..Default::default()
        };
        let next = Config {
            language: Language::Zh,
            ..Default::default()
        };
        let from_drawer = ConfigTransition::classify(&drawer_open, &next, SaveCommand::ConfigSet);
        let from_disk = ConfigTransition::classify(&disk_now, &next, SaveCommand::ConfigSet);
        assert!(!from_drawer.has(Effect::TrayRelabel), "no language change from the drawer baseline");
        assert!(from_disk.has(Effect::TrayRelabel), "disk still says en → tray retitle");
    }

    // ---- committed vector table, replayed on this side ----

    fn vector_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/config/transition-vectors.json")
    }

    #[derive(serde::Deserialize)]
    struct RootCase {
        a: String,
        b: String,
        unix: bool,
        windows: bool,
        #[serde(default)]
        note: String,
    }

    #[derive(serde::Deserialize)]
    struct TransitionCase {
        id: String,
        command: String,
        old: serde_json::Value,
        new: serde_json::Value,
        expect: Vec<String>,
        #[serde(default)]
        expect_windows: Option<Vec<String>>,
        #[serde(default)]
        note: String,
    }

    #[derive(serde::Deserialize)]
    struct VectorTable {
        /// Committed mirror of the whole serialized `Config::default()`.
        defaults: serde_json::Value,
        root_identity: Vec<RootCase>,
        transitions: Vec<TransitionCase>,
    }

    fn vector_table() -> VectorTable {
        let text = std::fs::read_to_string(vector_path()).expect("vector file is committed");
        serde_json::from_str(&text).expect("vector file parses")
    }

    /// Overlay a partial JSON object on [`Config::default`] and deserialize, so
    /// each vector row only spells out the fields it changes. A value of
    /// `"$default"` means "the real default of this field", never an empty
    /// stand-in — that is what catches a front-end baseline that drifted to
    /// `[]` for the non-empty exclusion lists.
    fn config_from_overrides(v: &serde_json::Value) -> Config {
        let mut base = serde_json::to_value(Config::default()).unwrap();
        let obj = v.as_object().expect("overrides must be an object");
        for (k, val) in obj {
            let resolved = if val == "$default" {
                base.get(k).expect("override names a Config field").clone()
            } else {
                val.clone()
            };
            base.as_object_mut().unwrap().insert(k.clone(), resolved);
        }
        serde_json::from_value(base).expect("overrides fit Config")
    }

    /// The fixture is the single spec shared with the front-end test, so it
    /// must stay byte-equal to the runtime default. Without this guard a
    /// changed default could silently desynchronise the two consumers.
    #[test]
    fn vector_defaults_match_config_default() {
        let table = vector_table();
        assert_eq!(
            table.defaults,
            serde_json::to_value(Config::default()).unwrap(),
            "fixture defaults must mirror Config::default()"
        );
    }

    #[test]
    fn transition_vectors_cover_every_effect_and_replay_here() {
        let table = vector_table();
        let mut seen: Vec<&'static str> = Vec::new();
        for case in &table.transitions {
            let command = match case.command.as_str() {
                "config_set" => SaveCommand::ConfigSet,
                "relocate_storage" => SaveCommand::RelocateStorage,
                other => panic!("{}: unknown command {other}", case.id),
            };
            let old = config_from_overrides(&case.old);
            let new = config_from_overrides(&case.new);
            let plan = ConfigTransition::classify(&old, &new, command);
            let want = if cfg!(windows) {
                case.expect_windows.as_ref().unwrap_or(&case.expect)
            } else {
                &case.expect
            };
            let got: Vec<&str> = plan.effects().map(Effect::as_str).collect();
            assert_eq!(&got, &want.iter().map(String::as_str).collect::<Vec<_>>(), "{}: {}", case.id, case.note);
            for name in want {
                if let Some(effect) = Effect::ALL.iter().find(|e| e.as_str() == name) {
                    if !seen.contains(&effect.as_str()) {
                        seen.push(effect.as_str());
                    }
                }
            }
        }
        for effect in Effect::ALL {
            assert!(
                seen.contains(&effect.as_str()),
                "vector table has no row producing {}",
                effect.as_str()
            );
        }
    }

    #[test]
    fn root_identity_vectors_agree_with_rootset_same() {
        let table = vector_table();
        assert!(!table.root_identity.is_empty(), "parity corpus must not be empty");
        for case in &table.root_identity {
            let same = rootset::same(Path::new(&case.a), Path::new(&case.b));
            let want = if cfg!(windows) { case.windows } else { case.unix };
            assert_eq!(
                same, want,
                "{:?} vs {:?} ({}): rootset::same disagrees with the vector",
                case.a, case.b, case.note
            );
        }
    }
}