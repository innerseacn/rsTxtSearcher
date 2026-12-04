//! Minimal `config.toml` (Q2a): scan roots, exclusion rules, interval.
//! Loaded by the service now; read/written by the settings page in Step 5.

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
        match s.to_ascii_lowercase().as_str() {
            "30min" => Some(ScanInterval::ThirtyMinutes),
            "1h" => Some(ScanInterval::OneHour),
            "2h" => Some(ScanInterval::TwoHours),
            "4h" => Some(ScanInterval::FourHours),
            "daily" => Some(ScanInterval::Daily),
            _ => None,
        }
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
    /// 维持横向滚动（`white-space: pre`）。纯前端偏好，不属于
    /// `scan_relevant` —— 改动只落盘，绝不触发服务重启。
    pub preview_wrap: bool,
    /// 资源管理器右键「在此搜索」（票 #123，#120 定案第 5 条）。`true`（默认）
    /// 在 Windows 注册两棵 HKCU 右键键，`false` 删除。纯 UI 偏好，不进
    /// `scan_relevant` —— 切换只落盘、绝不触发服务重启。容器级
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
                // PLAN:27 AnyTXT-style junk dirs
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
            context_menu: true,
            theme: Theme::default(),
            language: Language::default(),
            hotkey: DEFAULT_HOTKEY.to_string(),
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
}
