//! Plugin manifest: the declarative half of the sidecar contract (#315/#319).
//! No plugin is third-party; the manifest is installed data, not a trust boundary.

use std::path::{Path, PathBuf};

use rstxt_core::category::Category;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub version: String,
    pub protocol_version: u32,
    /// Executable relative to the plugin directory.
    pub executable: String,
    #[serde(default)]
    pub claims: Claims,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub options: Vec<OptionDecl>,
    #[serde(default)]
    pub error_codes: Vec<ErrorCodeDecl>,
    #[serde(default)]
    pub resources_dir: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub requires_system_pdf_renderer: bool,
}

/// Path-level claim. `extensions` and `categories` are pure-path admission
/// inputs; categories use the nine `Category::as_str()` names (`other`, `pdf`,
/// …) and never widen the category table. `no_text_layer` is the declared
/// condition for PDF claims: the scanner evaluates it against the runtime
/// `Extracted.no_text_layer` after built-in extraction (#324 A2), never inside
/// the pure-path `handles()` predicate. Image claims ignore it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub no_text_layer: bool,
}

/// Self-reported ceilings. The host passes them through and never enforces
/// them as its own gates (charting ruling: pure plugin self-report).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub max_input_bytes: u64,
    pub max_output_chars: usize,
    pub timeout_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 10 * 1024 * 1024,
            max_output_chars: 20_000_000,
            timeout_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionDecl {
    pub key: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub default: Option<String>,
}

fn default_kind() -> String {
    "string".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorCodeDecl {
    pub code: String,
    /// One of the four FailReason ledger keys: too_large / timeout / parse /
    /// encrypted. Unknown codes conservatively fall back to parse (#324).
    pub fail_reason: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct Discovered {
    pub dir: PathBuf,
    pub manifest: PluginManifest,
}

/// Enumerate plugin directories; a directory without a readable manifest is
/// skipped with a diagnostic (never a #98 ledger entry - a bad plugin is not a
/// file). Sorted by id for deterministic claim order.
pub fn discover(root: &Path, log_path: &Path) -> Vec<Discovered> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        match load(&dir) {
            Ok(manifest) => out.push(Discovered { dir, manifest }),
            Err(err) => log_line(log_path, &format!("skip plugin {}: {}", dir.display(), err)),
        }
    }
    out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    out
}

/// Best-effort diagnostic sink for plugin problems (#319 复核修正 9). Plugin
/// diagnostics are never charged to a file or a coverage row.
pub fn log_line(log_path: &Path, message: &str) {
    use std::io::Write as _;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = writeln!(file, "[{stamp}] {message}");
    }
}

/// Last `limit` error summaries for one plugin from `plugins.log` (#329).
/// Lines use the existing `[ts] plugin <id> ...` shape written by `log_line`;
/// both startup/transport faults (`faulted:`) and declared engine errors
/// (`engine_error:`) count. Read from the tail only, bounded so a large log
/// never stalls the settings page, and returned oldest-first for display.
pub fn recent_errors(log_path: &Path, id: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(raw) = std::fs::read(log_path) else {
        return Vec::new();
    };
    const TAIL_BYTES: usize = 128 * 1024;
    let tail = if raw.len() > TAIL_BYTES {
        &raw[raw.len() - TAIL_BYTES..]
    } else {
        &raw[..]
    };
    let text = String::from_utf8_lossy(tail);
    let prefix = format!("plugin {id} ");
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(body) = line.split_once("] ").map(|(_, rest)| rest) else {
            continue;
        };
        if !body.starts_with(&prefix) {
            continue;
        }
        let summary = &body[prefix.len()..];
        if !(summary.starts_with("faulted:") || summary.starts_with("engine_error:")) {
            continue;
        }
        let excerpt: String = summary.chars().take(160).collect();
        out.push(excerpt);
        if out.len() > limit {
            out.remove(0);
        }
    }
    out
}

pub fn load(dir: &Path) -> Result<PluginManifest, String> {
    let text = std::fs::read_to_string(dir.join("manifest.toml"))
        .map_err(|e| format!("manifest.toml: {e}"))?;
    let manifest: PluginManifest = toml::from_str(&text).map_err(|e| format!("manifest.toml: {e}"))?;
    validate(&manifest).map_err(|e| format!("manifest.toml: {e}"))?;
    Ok(manifest)
}

/// Contract checks that must fail at discovery (logged and skipped) instead of
/// producing a half-working plugin later:
/// - `enabled` is the host switch in `[plugins.<id>]`; an option with that
///   key would either overwrite the switch (settings payload spread) or break
///   the flattened `PluginConfig` deserialization.
/// - `claims.categories` must name one of the nine `Category::as_str()`
///   values; an unknown name would otherwise silently claim nothing.
pub fn validate(manifest: &PluginManifest) -> Result<(), String> {
    if manifest.options.iter().any(|o| o.key == "enabled") {
        return Err("option key `enabled` is reserved for the host switch".to_string());
    }
    let valid_categories = [
        Category::Text,
        Category::Code,
        Category::Word,
        Category::Sheet,
        Category::Slides,
        Category::Pdf,
        Category::Email,
        Category::Archive,
        Category::Other,
    ]
    .map(|c| c.as_str());
    for category in &manifest.claims.categories {
        let normalized = category.trim().to_ascii_lowercase();
        if !valid_categories.contains(&normalized.as_str()) {
            return Err(format!("unknown claimed category `{category}`"));
        }
    }
    Ok(())
}
