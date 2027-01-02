//! First-party plugin delivery + runtime component status (#323).
//!
//! The plugin source (manifest, sidecar script, pinned components.json and
//! LICENSES/) ships as a Tauri resource under `plugins/<id>/`; setup (and the
//! settings page's `plugin_list`) copies it idempotently into
//! `<RSTXT_HOME>/plugins/<id>/` without touching an installed `runtime/`.
//! Runtime components are the pinned archives in `components.json`: online
//! bootstrap runs the plugin-local script only after explicit user
//! confirmation, offline bundles arrive with the same SHA-256 markers.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use super::AppState;

#[derive(Debug, Clone, Deserialize)]
struct ComponentsFile {
    components: Vec<ComponentDecl>,
}

#[derive(Debug, Clone, Deserialize)]
struct ComponentDecl {
    name: String,
    version: String,
    filename: String,
    sha256: String,
    kind: ComponentKind,
    #[serde(default)]
    license: String,
}

/// The two shapes a pinned component can take in components.json. The wire
/// spelling is unchanged (python_embed / wheel); modelling it avoids a
/// handful of string comparisons silently drifting apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    PythonEmbed,
    Wheel,
}

/// One pinned runtime component for the settings page (#323).
#[derive(Debug, Clone, Serialize)]
pub struct PluginComponentOut {
    pub name: String,
    pub version: String,
    pub filename: String,
    pub kind: ComponentKind,
    pub license: String,
    pub installed: bool,
}

/// Runtime readiness summary: the settings page uses it to decide whether
/// enabling the plugin must offer an explicit online bootstrap.
#[derive(Debug, Clone, Serialize)]
pub struct PluginRuntimeOut {
    pub ready: bool,
    pub installed: usize,
    pub total: usize,
    pub missing: Vec<String>,
    pub components: Vec<PluginComponentOut>,
    pub licenses_dir: String,
    pub bootstrap_available: bool,
}

impl PluginRuntimeOut {
    fn empty() -> Self {
        Self {
            ready: true,
            installed: 0,
            total: 0,
            missing: Vec::new(),
            components: Vec::new(),
            licenses_dir: String::new(),
            bootstrap_available: false,
        }
    }
}

/// Platform-pinned component manifest. macOS/arm64 ships its own archive set;
/// every other platform keeps the original Windows `components.json`.
fn components_file(plugin_dir: &Path) -> PathBuf {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        plugin_dir.join("components-macos-arm64.json")
    } else {
        plugin_dir.join("components.json")
    }
}

fn marker_path(plugin_dir: &Path, filename: &str) -> PathBuf {
    plugin_dir
        .join("runtime")
        .join(".installed")
        .join(format!("{filename}.sha256"))
}

fn component_installed(plugin_dir: &Path, comp: &ComponentDecl) -> bool {
    let marker = marker_path(plugin_dir, &comp.filename);
    let Ok(text) = fs::read_to_string(&marker) else {
        return false;
    };
    if !text.trim().eq_ignore_ascii_case(comp.sha256.trim()) {
        return false;
    }
    let runtime = plugin_dir.join("runtime").join("python");
    if cfg!(windows) {
        if comp.kind == ComponentKind::PythonEmbed {
            runtime.join("python.exe").is_file()
        } else {
            runtime.join("Lib").join("site-packages").is_dir()
        }
    } else if comp.kind == ComponentKind::PythonEmbed {
        runtime.join("bin").join("python3.12").is_file()
    } else {
        runtime
            .join("lib")
            .join("python3.12")
            .join("site-packages")
            .is_dir()
    }
}

/// Inspect a plugin directory's pinned components and installed markers. A
/// plugin without `components.json` (e.g. a generic external sidecar) has no
/// managed runtime and reports ready with zero components.
pub fn plugin_runtime(plugin_dir: &Path) -> PluginRuntimeOut {
    let manifest_path = components_file(plugin_dir);
    let Ok(raw) = fs::read_to_string(&manifest_path) else {
        return PluginRuntimeOut::empty();
    };
    let Ok(manifest) = serde_json::from_str::<ComponentsFile>(&raw) else {
        return PluginRuntimeOut::empty();
    };
    let mut components = Vec::with_capacity(manifest.components.len());
    let mut missing = Vec::new();
    for comp in &manifest.components {
        let installed = component_installed(plugin_dir, comp);
        if !installed {
            missing.push(comp.name.clone());
        }
        components.push(PluginComponentOut {
            name: comp.name.clone(),
            version: comp.version.clone(),
            filename: comp.filename.clone(),
            kind: comp.kind,
            license: comp.license.clone(),
            installed,
        });
    }
    let total = components.len();
    let installed = total.saturating_sub(missing.len());
    let licenses_dir = plugin_dir.join("LICENSES");
    let script = if cfg!(windows) {
        plugin_dir.join("bootstrap.ps1")
    } else {
        plugin_dir.join("bootstrap.py")
    };
    PluginRuntimeOut {
        ready: total == 0 || missing.is_empty(),
        installed,
        total,
        missing,
        components,
        licenses_dir: if licenses_dir.is_dir() {
            licenses_dir.display().to_string()
        } else {
            String::new()
        },
        bootstrap_available: script.is_file(),
    }
}

/// Copy one bundled plugin tree into the data directory. Existing files in
/// `runtime/` are never touched (installed components are authoritative), and
/// source files are only rewritten when their bytes differ so repeated starts
/// are a no-op.
pub fn sync_plugin_tree(src: &Path, dest: &Path, overwrite_runtime: bool) -> Result<(), String> {
    if src == dest || !src.is_dir() {
        return Ok(());
    }
    let skip_runtime = !overwrite_runtime && dest.join("runtime").exists();
    sync_dir(src, dest, skip_runtime)
}

fn sync_dir(src: &Path, dest: &Path, skip_runtime: bool) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    let entries = fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str == "__pycache__" || name_str.starts_with(".venv") {
            continue;
        }
        if skip_runtime && name_str == "runtime" {
            continue;
        }
        let from = entry.path();
        let to = dest.join(&name);
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_dir() {
            let nested_skip = skip_runtime && name_str == "runtime";
            sync_dir(&from, &to, nested_skip)?;
        } else if file_type.is_file() {
            let same = match (fs::read(&from), fs::read(&to)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
            if !same {
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                fs::copy(&from, &to)
                    .map_err(|e| format!("copy {} -> {}: {e}", from.display(), to.display()))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Ok(meta) = fs::metadata(&from) {
                        let _ = fs::set_permissions(&to, fs::Permissions::from_mode(meta.permissions().mode()));
                    }
                }
            }
        }
    }
    Ok(())
}

fn bundled_roots(app: &AppHandle) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(resource_dir) = app.path().resource_dir() {
        roots.push(resource_dir.join("plugins"));
        roots.push(resource_dir.join("_up_").join("plugins"));
    }
    // Dev checkout (`cargo tauri dev` / tests): repository `plugins/`.
    roots.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("plugins"),
    );
    roots
}

/// Test-facing skeleton delivery: same skip-uninstalled rule as
/// [`ensure_bundled_plugins`], but over an explicit list of bundled roots
/// instead of Tauri resource dirs (unit tests run without an AppHandle).
pub fn deliver_bundled_plugins(roots: &[PathBuf], dest_root: &Path, cfg: &rstxt_service::config::Config) {
    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        let mut had_plugin = false;
        for entry in entries.flatten() {
            let src = entry.path();
            if !src.is_dir() || !src.join("manifest.toml").is_file() {
                continue;
            }
            had_plugin = true;
            let Some(name) = src.file_name() else {
                continue;
            };
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if cfg.is_uninstalled(name_str) {
                continue;
            }
            let dest = dest_root.join(name);
            if let Err(err) = sync_plugin_tree(&src, &dest, false) {
                eprintln!("bundled plugin {} delivery failed: {err}", src.display());
            }
        }
        if had_plugin {
            break;
        }
    }
}

/// Deliver every bundled first-party plugin skeleton into the data dir.
/// Failures are non-fatal diagnostics (the app still starts without plugins).
/// A plugin listed in `cfg.plugins_uninstalled` is skipped: uninstall is a
/// persistent state, and re-delivering the skeleton would resurrect a plugin
/// the user removed.
pub fn ensure_bundled_plugins(app: &AppHandle, data_dir: &Path, cfg: &rstxt_service::config::Config) {
    deliver_bundled_plugins(&bundled_roots(app), &data_dir.join("plugins"), cfg);
}

#[derive(Debug, Clone, Serialize)]
pub struct BootstrapOut {
    pub ok: bool,
    pub installed: usize,
    pub missing: Vec<String>,
    pub runtime: PluginRuntimeOut,
}

#[derive(Debug, Deserialize)]
struct BootstrapReport {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    installed: usize,
    #[serde(default)]
    missing: Vec<String>,
    #[serde(default)]
    error: Option<String>,
}

/// #347: one validator for every plugin id used as a `<RSTXT_HOME>/plugins/`
/// directory component. Rejects empty ids, separators and traversal names.
fn validate_plugin_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains(['/', '\\']) || id == "." || id == ".." {
        return Err(format!("invalid plugin id: {id}"));
    }
    Ok(())
}

fn parse_bootstrap_report(stdout: &str) -> Option<BootstrapReport> {
    stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| serde_json::from_str(line.trim()).ok())
}

const PROGRESS_LINE_PREFIX: &str = "RSTXT_PROGRESS ";
const PROGRESS_THROTTLE_MS: u64 = 200;

/// One `RSTXT_PROGRESS <json>` line emitted by bootstrap.py / bootstrap.ps1.
/// All fields default so a partial line still produces a usable event.
#[derive(Debug, Deserialize)]
struct RawProgressLine {
    #[serde(default)]
    phase: String,
    #[serde(default)]
    index: usize,
    #[serde(default)]
    total: usize,
    #[serde(default)]
    component: String,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    total_bytes: u64,
    #[serde(default)]
    percent: Option<i64>,
    #[serde(default)]
    message: Option<String>,
}

/// Payload of the `plugin_bootstrap_progress` Tauri event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BootstrapProgress {
    pub id: String,
    pub phase: String,
    pub index: usize,
    pub total: usize,
    pub component: String,
    pub bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn clamp_percent(value: i64) -> u8 {
    value.clamp(0, 100) as u8
}

/// Overall 0..=100 estimate from completed components plus the current
/// component's byte fraction and phase weight. Mirrors `progress_percent` in
/// `ocr_bootstrap_common.py` and `Percent-Progress` in `bootstrap.ps1`.
fn estimate_percent(index: usize, total: usize, phase: &str, bytes: u64, total_bytes: u64) -> u8 {
    if total == 0 {
        return if phase == "done" { 100 } else { 0 };
    }
    if phase == "done" {
        return 100;
    }
    let (base, span) = match phase {
        "download" => (0.0, 0.60),
        "verify" => (0.60, 0.15),
        "extract" => (0.75, 0.20),
        "mark" => (0.95, 0.05),
        _ => (0.0, 0.0),
    };
    let ratio = if total_bytes > 0 {
        (bytes.min(total_bytes) as f64 / total_bytes as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let done = index.saturating_sub(1).min(total) as f64;
    let pct = ((done + base + span * ratio) / total as f64 * 100.0).floor();
    clamp_percent(pct as i64)
}

fn parse_progress_line(line: &str) -> Option<BootstrapProgress> {
    let body = line.strip_prefix(PROGRESS_LINE_PREFIX)?;
    let raw: RawProgressLine = serde_json::from_str(body.trim()).ok()?;
    if !matches!(
        raw.phase.as_str(),
        "download" | "verify" | "extract" | "mark" | "done" | "error"
    ) {
        return None;
    }
    let percent = if raw.total == 0 {
        estimate_percent(raw.index, raw.total, &raw.phase, raw.bytes, raw.total_bytes)
    } else {
        raw.percent.map(clamp_percent).unwrap_or_else(|| {
            estimate_percent(raw.index, raw.total, &raw.phase, raw.bytes, raw.total_bytes)
        })
    };
    Some(BootstrapProgress {
        id: String::new(),
        phase: raw.phase,
        index: raw.index,
        total: raw.total,
        component: raw.component,
        bytes: raw.bytes,
        total_bytes: raw.total_bytes,
        percent,
        elapsed_ms: 0,
        message: raw.message,
    })
}

/// ~200ms throttle; phase switches and terminal phases always pass through.
#[derive(Default)]
struct ProgressThrottle {
    last_emit: Option<Instant>,
    last_phase: Option<String>,
}

impl ProgressThrottle {
    fn should_emit(&mut self, progress: &BootstrapProgress, now: Instant) -> bool {
        let terminal = matches!(progress.phase.as_str(), "done" | "error");
        let phase_changed = self.last_phase.as_deref() != Some(progress.phase.as_str());
        let due = self.last_emit.is_none_or(|last| {
            now.saturating_duration_since(last) >= Duration::from_millis(PROGRESS_THROTTLE_MS)
        });
        if terminal || phase_changed || due {
            self.last_emit = Some(now);
            self.last_phase = Some(progress.phase.clone());
            true
        } else {
            false
        }
    }
}

/// One terminal progress event; shared by the fallback paths so the payload
/// shape never drifts between scripted and Rust-detected outcomes.
fn terminal_progress(
    id: &str,
    phase: &str,
    percent: u8,
    message: Option<String>,
) -> BootstrapProgress {
    BootstrapProgress {
        id: id.to_string(),
        phase: phase.into(),
        index: 0,
        total: 0,
        component: String::new(),
        bytes: 0,
        total_bytes: 0,
        percent,
        elapsed_ms: 0,
        message,
    }
}

fn stderr_tail(stderr: &str) -> String {
    stderr
        .trim()
        .chars()
        .rev()
        .take(500)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// Holds the throttled emitter together with the terminal-phase flags so
/// `bootstrap_plugin` does not need `Cell` flags or a wrapped closure.
struct ProgressSink<'a> {
    id: String,
    emit: Option<&'a dyn Fn(BootstrapProgress)>,
    throttle: ProgressThrottle,
    started: Instant,
    saw_done: bool,
    saw_error: bool,
}

impl<'a> ProgressSink<'a> {
    fn new(id: &str, emit: Option<&'a dyn Fn(BootstrapProgress)>) -> Self {
        Self {
            id: id.to_string(),
            emit,
            throttle: ProgressThrottle::default(),
            started: Instant::now(),
            saw_done: false,
            saw_error: false,
        }
    }

    fn push(&mut self, mut progress: BootstrapProgress) {
        match progress.phase.as_str() {
            "done" => self.saw_done = true,
            "error" => self.saw_error = true,
            _ => {}
        }
        if let Some(emit) = self.emit {
            progress.id = self.id.clone();
            progress.elapsed_ms = self.started.elapsed().as_millis() as u64;
            if self.throttle.should_emit(&progress, Instant::now()) {
                emit(progress);
            }
        }
    }

    fn emit_terminal(&self, phase: &str, percent: u8, message: Option<String>) {
        if let Some(emit) = self.emit {
            emit(terminal_progress(&self.id, phase, percent, message));
        }
    }
}

/// Drain stdout line by line (emitting progress events) while stderr is read
/// on a separate thread so neither pipe can deadlock a chatty script. On a
/// stdout read error the child is killed/reaped and stderr is still joined so
/// its diagnostics are not lost.
fn stream_bootstrap_output(
    mut child: Child,
    sink: &mut ProgressSink<'_>,
) -> Result<Output, String> {
    let stderr_thread = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = BufReader::new(stderr).read_to_string(&mut buf);
            buf
        })
    });
    let mut stdout_text = String::new();
    let mut read_err = None;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines() {
            let line = match line {
                Ok(line) => line,
                Err(e) => {
                    read_err = Some(format!("read bootstrap output: {e}"));
                    break;
                }
            };
            if let Some(progress) = parse_progress_line(&line) {
                sink.push(progress);
                continue;
            }
            stdout_text.push_str(&line);
            stdout_text.push('\n');
        }
    }
    if read_err.is_some() {
        let _ = child.kill();
    }
    let status = child.wait();
    let stderr = stderr_thread
        .map(|t| t.join().unwrap_or_default())
        .unwrap_or_default();
    let status = status.map_err(|e| format!("wait for bootstrap: {e}"))?;
    if let Some(err) = read_err {
        let mut detail = err;
        let tail = stderr_tail(&stderr);
        if !tail.is_empty() {
            detail.push_str("; stderr: ");
            detail.push_str(&tail);
        }
        return Err(detail);
    }
    Ok(Output {
        status,
        stdout: stdout_text.into_bytes(),
        stderr: stderr.into_bytes(),
    })
}

/// Run the pinned online bootstrap for one plugin after explicit confirmation.
/// `windows` is injectable so the command selection is unit-testable; `emit`
/// receives throttled `plugin_bootstrap_progress` payloads when supplied.
pub fn bootstrap_plugin(
    data_dir: &Path,
    id: &str,
    confirm: bool,
    windows: bool,
    emit: Option<&dyn Fn(BootstrapProgress)>,
) -> Result<BootstrapOut, String> {
    validate_plugin_id(id)?;
    let plugin_dir = data_dir.join("plugins").join(id);
    let manifest = rstxt_plugins::manifest::load(&plugin_dir)
        .map_err(|e| format!("plugin {id} is not installed: {e}"))?;
    if manifest.id != id {
        return Err(format!("plugin manifest id mismatch: expected {id}, got {}", manifest.id));
    }
    if !confirm {
        return Err("online component download requires explicit user confirmation".to_string());
    }
    let mut sink = ProgressSink::new(id, emit);
    let child = if windows {
        let script = plugin_dir.join("bootstrap.ps1");
        if !script.is_file() {
            return Err(format!("bootstrap script missing: {}", script.display()));
        }
        Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .args(["-Install", "-Confirm"])
            .current_dir(&plugin_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("run bootstrap.ps1: {e}"))?
    } else {
        let script = plugin_dir.join("bootstrap.py");
        if !script.is_file() {
            return Err(format!("bootstrap script missing: {}", script.display()));
        }
        Command::new("python3")
            .arg(&script)
            .args(["--install", "--confirm"])
            .current_dir(&plugin_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("run bootstrap.py: {e}"))?
    };
    let output = match stream_bootstrap_output(child, &mut sink) {
        Ok(output) => output,
        Err(detail) => {
            sink.emit_terminal("error", 0, Some(detail.clone()));
            return Err(detail);
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let report = parse_bootstrap_report(&stdout);
    if !output.status.success() {
        let detail = report
            .and_then(|r| r.error)
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| {
                let tail = if stderr.trim().is_empty() {
                    stdout.trim()
                } else {
                    stderr.trim()
                };
                if tail.is_empty() {
                    format!("bootstrap exited with {}", output.status)
                } else {
                    tail.chars().take(500).collect()
                }
            });
        if !sink.saw_error {
            sink.emit_terminal("error", 0, Some(detail.clone()));
        }
        return Err(detail);
    }
    if !sink.saw_done {
        sink.emit_terminal("done", 100, None);
    }
    let runtime = plugin_runtime(&plugin_dir);
    let Some(report) = report else {
        return Err("bootstrap returned no JSON report".to_string());
    };
    if !report.ok || !runtime.ready {
        let missing = if report.missing.is_empty() {
            runtime.missing.clone()
        } else {
            report.missing
        };
        return Err(format!(
            "bootstrap incomplete; missing components: {}",
            missing.join(", ")
        ));
    }
    Ok(BootstrapOut {
        ok: true,
        installed: report.installed,
        missing: report.missing,
        runtime,
    })
}

/// #323: settings-page action after the user confirms temporary networking.
#[tauri::command]
pub async fn plugin_bootstrap(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    confirm: bool,
) -> Result<BootstrapOut, String> {
    let data_dir = state.data_dir()?;
    let config_path = state.config_path.clone();
    let windows = cfg!(windows);
    tauri::async_runtime::spawn_blocking(move || {
        let out = bootstrap_plugin(&data_dir, &id, confirm, windows, Some(&|progress| {
            let _ = app.emit("plugin_bootstrap_progress", progress);
        }))?;
        // A successful bootstrap clears the uninstall marker.
        clear_uninstalled_marker(&config_path, &id)?;
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn read_components(dir: &Path) -> Result<ComponentsFile, String> {
    let path = components_file(dir);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let raw = fs::read_to_string(&path).map_err(|e| format!("read {name}: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("parse {name}: {e}"))
}

/// Copy a complete offline bundle (built by scripts/package-ocr-offline.py)
/// into the data dir. Unlike the bundled skeleton, the bundle's runtime/ is
/// authoritative and is copied even when a partial runtime already exists.
/// The bundle must declare the same id and the same pinned component set as the
/// installed plugin, and must already contain every installed marker.
pub fn import_offline_bundle(
    data_dir: &Path,
    id: &str,
    src_str: &str,
) -> Result<BootstrapOut, String> {
    validate_plugin_id(id)?;
    let src = Path::new(src_str);
    if !src.is_dir() {
        return Err(format!("offline bundle is not a directory: {src_str}"));
    }
    let components_path = components_file(src);
    if !src.join("manifest.toml").is_file() || !components_path.is_file() {
        let name = components_path.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!(
            "selected folder is not a complete plugin bundle (missing manifest.toml or {name})"
        ));
    }
    let manifest = rstxt_plugins::manifest::load(src)
        .map_err(|e| format!("invalid offline bundle manifest: {e}"))?;
    if manifest.id != id {
        return Err(format!(
            "offline bundle manifest id mismatch: expected {id}, got {}",
            manifest.id
        ));
    }
    let bundle_components = read_components(src)?;
    let dest = data_dir.join("plugins").join(id);
    let installed_components = if components_file(&dest).is_file() {
        read_components(&dest)?
    } else {
        bundle_components.clone()
    };
    let key = |c: &ComponentDecl| (c.filename.clone(), c.sha256.clone(), c.version.clone());
    let mut bundle: Vec<_> = bundle_components.components.iter().map(key).collect();
    let mut installed: Vec<_> = installed_components.components.iter().map(key).collect();
    bundle.sort();
    installed.sort();
    if bundle != installed {
        return Err("offline bundle components do not match the installed plugin".to_string());
    }
    let bundle_runtime = plugin_runtime(src);
    if bundle_runtime.total == 0 || !bundle_runtime.ready {
        return Err(format!(
            "offline bundle is incomplete; missing: {}",
            bundle_runtime.missing.join(", ")
        ));
    }
    sync_plugin_tree(src, &dest, true)?;
    let runtime = plugin_runtime(&dest);
    if !runtime.ready {
        return Err(format!(
            "offline import incomplete; missing: {}",
            runtime.missing.join(", ")
        ));
    }
    Ok(BootstrapOut {
        ok: true,
        installed: runtime.installed,
        missing: runtime.missing.clone(),
        runtime,
    })
}

/// #323: settings-page action for importing a prebuilt offline bundle.
#[tauri::command]
pub async fn plugin_import_offline(
    state: State<'_, AppState>,
    id: String,
    path: String,
) -> Result<BootstrapOut, String> {
    let data_dir = state.data_dir()?;
    let config_path = state.config_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let out = import_offline_bundle(&data_dir, &id, &path)?;
        // A successful reinstall clears the uninstall marker.
        clear_uninstalled_marker(&config_path, &id)?;
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// #329: result of recognizing old files declared by one plugin. Counts come
/// straight from the scanner's UpdateOutcome buckets.
#[derive(Debug, Clone, Serialize)]
pub struct PluginReextractOut {
    pub indexed: usize,
    pub still_failed: usize,
    pub gone: usize,
}

/// Result of `plugin_uninstall`: the bytes freed by the deleted plugin tree.
#[derive(Debug, Clone, Serialize)]
pub struct PluginUninstallOut {
    pub freed_bytes: u64,
}

/// #329: precise old-file recognition for one built-in plugin, launched only
/// by an explicit user click after saving an enabled/parameter change. Only
/// files matching the manifest claim (unsupported images, scanned PDFs with
/// no text layer, and previously failed claimed paths) are force-extracted;
/// progress flows through the existing scan_progress event.
#[tauri::command]
pub async fn plugin_reextract_old(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<PluginReextractOut, String> {
    validate_plugin_id(&id)?;
    let data_dir = state.data_dir()?;
    let manifest = rstxt_plugins::manifest::load(&data_dir.join("plugins").join(&id))
        .map_err(|e| format!("plugin {id} is not installed: {e}"))?;
    let emit = |p: &rstxt_service::scanner::ScanProgress| {
        let _ = app.emit("scan_progress", super::system::ProgressOut::from(p));
    };
    let outcome = {
        let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
        let Some(s) = slot.as_ref() else {
            return Err("service_unavailable".into());
        };
        s.reextract_plugin(&manifest, emit)
    };
    match outcome {
        Ok(c) => {
            // #347: only a completed recognition clears the persisted flag;
            // a failure or Busy above leaves it intact for a later retry.
            clear_pending_reextract(&state.config_path, &id)?;
            Ok(PluginReextractOut {
                indexed: c.indexed,
                still_failed: c.still_failed,
                gone: c.gone,
            })
        }
        Err(e) => Err(match e {
            rstxt_service::service::ReparseError::Busy => "scan_in_progress".into(),
            rstxt_service::service::ReparseError::Service(se) => se.to_string(),
        }),
    }
}

/// Uninstall one plugin from the settings page: persistent marker + config
/// cleanup first, then the directory delete (see [`uninstall_plugin`]). The
/// caller restarts the service afterwards so the running host drops the
/// plugin processes and the injected format table; the index is untouched.
#[tauri::command]
pub async fn plugin_uninstall(
    state: State<'_, AppState>,
    id: String,
) -> Result<PluginUninstallOut, String> {
    let data_dir = state.data_dir()?;
    let config_path = state.config_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let freed = uninstall_plugin(&data_dir, &config_path, &id)?;
        Ok(PluginUninstallOut { freed_bytes: freed })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// #347: clear one plugin's pending-reextract flag after a successful
/// `reextract_plugin`; the other plugins' flags are left untouched.
fn clear_pending_reextract(config_path: &Path, id: &str) -> Result<(), String> {
    let mut cfg = rstxt_service::config::load(config_path).map_err(|e| e.to_string())?;
    if !cfg.clear_pending_reextract(id) {
        return Ok(());
    }
    rstxt_service::config::save(&cfg, config_path).map_err(|e| e.to_string())
}

/// Delete one plugin's directory tree. Returns the freed byte count (best
/// effort — a file that cannot be stat'd just counts as 0). Directory
/// deletion failures surface as errors: on Windows a still-running sidecar
/// holds file handles, and a half-deleted tree must be reported, never
/// silently accepted.
pub fn remove_plugin_tree(plugin_dir: &Path) -> Result<u64, String> {
    if !plugin_dir.exists() {
        return Ok(0);
    }
    let mut freed: u64 = 0;
    // Post-order walk with an explicit "delete me" marker: a directory is
    // pushed for deletion only after its own entries have been queued, so
    // every `remove_dir` sees an empty directory. Files are unlinked right
    // away (their size feeds the freed-bytes report). Symlinks to directories
    // are unlinked, never followed.
    let mut stack: Vec<(PathBuf, bool)> = vec![(plugin_dir.to_path_buf(), false)];
    while let Some((path, delete)) = stack.pop() {
        if delete {
            fs::remove_dir(&path).map_err(|e| format!("delete {}: {e}", path.display()))?;
            continue;
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("stat {}: {e}", path.display()))?;
        if !meta.is_dir() {
            freed += meta.len();
            fs::remove_file(&path)
                .map_err(|e| format!("delete {}: {e}", path.display()))?;
            continue;
        }
        let entries =
            fs::read_dir(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        stack.push((path, true));
        for entry in entries.flatten() {
            stack.push((entry.path(), false));
        }
    }
    Ok(freed)
}

/// #323 follow-up: uninstall one plugin completely.
///
/// Order: record the persistent marker and drop the config entries first, so
/// a crash between the steps can never resurrect a half-uninstalled plugin
/// (skeleton delivery skips marked ids, and the service no longer loads the
/// entry); then delete the plugin directory. The index is deliberately
/// untouched — derived text stays searchable and re-recognition is available
/// after a reinstall (`plugin_reextract_old` / pending-reextract flow).
/// Returns the freed bytes of the deleted tree.
pub fn uninstall_plugin(
    data_dir: &Path,
    config_path: &Path,
    id: &str,
) -> Result<u64, String> {
    validate_plugin_id(id)?;
    let plugin_dir = data_dir.join("plugins").join(id);
    let mut cfg = rstxt_service::config::load(config_path).map_err(|e| e.to_string())?;
    if !plugin_dir.exists() && !cfg.is_uninstalled(id) {
        return Err(format!("plugin {id} is not installed"));
    }
    cfg.uninstall_plugin(id);
    rstxt_service::config::save(&cfg, config_path).map_err(|e| e.to_string())?;
    remove_plugin_tree(&plugin_dir)
}

/// Reinstalling (online bootstrap or offline import) clears the persistent
/// uninstall marker so future skeleton deliveries are allowed again.
fn clear_uninstalled_marker(config_path: &Path, id: &str) -> Result<(), String> {
    let mut cfg = rstxt_service::config::load(config_path).map_err(|e| e.to_string())?;
    if !cfg.plugins_uninstalled.remove(id) {
        return Ok(());
    }
    rstxt_service::config::save(&cfg, config_path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::test_support::scratch;
    use std::collections::BTreeMap;

    fn write_components(dir: &Path) {
        fs::create_dir_all(dir.join("LICENSES")).unwrap();
        fs::write(dir.join("LICENSES/COMPONENTS.md"), "# components\n").unwrap();
        fs::write(
            components_file(dir),
            r#"{
              "schema": 1,
              "components": [
                {"name":"python-embed","version":"3.12.10","filename":"python.zip","sha256":"aaa","kind":"python_embed","license":"PSF-2.0"},
                {"name":"rapidocr","version":"3.10.1","filename":"rapidocr.whl","sha256":"bbb","kind":"wheel","license":"Apache-2.0"}
              ]
            }"#,
        )
        .unwrap();
        fs::write(
            dir.join("manifest.toml"),
            "id = \"ocr-rapidocr\"\nversion = \"0.1.0\"\nprotocol_version = 1\nexecutable = \"ocr-rapidocr.py\"\n",
        )
        .unwrap();
        #[cfg(windows)]
        fs::write(dir.join("bootstrap.ps1"), "").unwrap();
        #[cfg(not(windows))]
        fs::write(dir.join("bootstrap.py"), "").unwrap();
    }

    fn mark(dir: &Path, filename: &str, sha: &str) {
        let markers = dir.join("runtime/.installed");
        fs::create_dir_all(&markers).unwrap();
        fs::write(markers.join(format!("{filename}.sha256")), format!("{sha}\n")).unwrap();
    }

    /// Platform-specific runtime files that `component_installed` checks.
    fn core_runtime_files(dir: &Path) -> (PathBuf, PathBuf) {
        if cfg!(windows) {
            (
                dir.join("runtime/python/python.exe"),
                dir.join("runtime/python/Lib/site-packages"),
            )
        } else {
            (
                dir.join("runtime/python/bin/python3.12"),
                dir.join("runtime/python/lib/python3.12/site-packages"),
            )
        }
    }

    #[test]
    fn runtime_status_tracks_markers_and_core_files() {
        let dir = scratch("plugin-runtime");
        write_components(&dir);
        let missing = plugin_runtime(&dir);
        assert!(!missing.ready);
        assert_eq!(missing.total, 2);
        assert_eq!(missing.installed, 0);
        assert_eq!(missing.missing, vec!["python-embed", "rapidocr"]);
        assert!(missing.bootstrap_available);
        assert_eq!(missing.components[1].license, "Apache-2.0");

        mark(&dir, "python.zip", "aaa");
        // Marker without the platform python executable is still missing.
        assert!(!plugin_runtime(&dir).ready);
        let (python_exe, site_packages) = core_runtime_files(&dir);
        fs::create_dir_all(python_exe.parent().unwrap()).unwrap();
        fs::write(&python_exe, b"stub").unwrap();
        mark(&dir, "rapidocr.whl", "bbb");
        fs::create_dir_all(&site_packages).unwrap();
        let ready = plugin_runtime(&dir);
        assert!(ready.ready);
        assert_eq!(ready.installed, 2);
        assert!(ready.missing.is_empty());

        // A marker for another hash is not accepted.
        mark(&dir, "rapidocr.whl", "wrong");
        assert!(!plugin_runtime(&dir).ready);
    }

    #[test]
    fn sync_plugin_tree_copies_sources_and_preserves_installed_runtime() {
        let root = scratch("plugin-sync");
        let src = root.join("src");
        let dest = root.join("dest");
        fs::create_dir_all(src.join("LICENSES/sub")).unwrap();
        fs::create_dir_all(src.join("runtime/.installed")).unwrap();
        fs::write(src.join("manifest.toml"), "v1").unwrap();
        fs::write(src.join("LICENSES/sub/a.txt"), "license").unwrap();
        fs::write(src.join("runtime/.installed/x.sha256"), "new").unwrap();
        fs::create_dir_all(dest.join("runtime")).unwrap();
        fs::write(dest.join("runtime/keep"), "installed").unwrap();

        sync_plugin_tree(&src, &dest, false).unwrap();
        assert_eq!(fs::read_to_string(dest.join("manifest.toml")).unwrap(), "v1");
        assert_eq!(
            fs::read_to_string(dest.join("LICENSES/sub/a.txt")).unwrap(),
            "license"
        );
        assert_eq!(
            fs::read_to_string(dest.join("runtime/keep")).unwrap(),
            "installed",
            "existing runtime is authoritative"
        );
        assert!(!dest.join("runtime/.installed/x.sha256").exists());

        // Updated source file replaces only changed bytes; no runtime copy.
        fs::write(src.join("manifest.toml"), "v2").unwrap();
        sync_plugin_tree(&src, &dest, false).unwrap();
        assert_eq!(fs::read_to_string(dest.join("manifest.toml")).unwrap(), "v2");
        assert_eq!(
            fs::read_to_string(dest.join("runtime/keep")).unwrap(),
            "installed"
        );
    }

    #[test]
    fn bootstrap_requires_confirmation_before_running_any_script() {
        let root = scratch("plugin-bootstrap");
        let plugin = root.join("plugins/ocr-rapidocr");
        write_components(&plugin);
        let err = bootstrap_plugin(&root, "ocr-rapidocr", false, cfg!(windows), None).unwrap_err();
        assert!(err.contains("explicit user confirmation"), "{err}");
        assert!(!plugin.join("runtime").exists());
        assert!(bootstrap_plugin(&root, "../escape", false, cfg!(windows), None).is_err());
    }

    #[test]
    fn offline_import_copies_bundle_runtime_and_rejects_mismatch() {
        let root = scratch("plugin-import");
        let bundle = root.join("bundle");
        write_components(&bundle);
        mark(&bundle, "python.zip", "aaa");
        let (python_exe, site_packages) = core_runtime_files(&bundle);
        fs::create_dir_all(&site_packages).unwrap();
        fs::create_dir_all(python_exe.parent().unwrap()).unwrap();
        fs::write(&python_exe, b"stub").unwrap();
        fs::write(site_packages.join("engine.txt"), b"engine").unwrap();
        mark(&bundle, "rapidocr.whl", "bbb");

        let data_dir = root.join("data");
        let out = import_offline_bundle(&data_dir, "ocr-rapidocr", bundle.to_str().unwrap()).unwrap();
        assert!(out.ok);
        assert_eq!(out.runtime.installed, 2);
        let dest = data_dir.join("plugins/ocr-rapidocr");
        let (dest_python, dest_site) = core_runtime_files(&dest);
        assert!(dest_python.is_file());
        assert!(dest.join("runtime/.installed/python.zip.sha256").is_file());
        assert!(dest_site.join("engine.txt").is_file());

        // The bundle's declared id must match the requested plugin.
        assert!(import_offline_bundle(&data_dir, "other", bundle.to_str().unwrap()).is_err());
        // A source skeleton without a complete runtime is not an offline bundle.
        let partial = root.join("partial");
        write_components(&partial);
        assert!(import_offline_bundle(&data_dir, "ocr-rapidocr", partial.to_str().unwrap()).is_err());
        // Directory traversal in the plugin id is rejected.
        assert!(import_offline_bundle(&data_dir, "../escape", bundle.to_str().unwrap()).is_err());
    }

    /// #347: the three id-taking commands share one validator and one error.
    #[test]
    fn validate_plugin_id_rejects_traversal_and_keeps_the_error_text() {
        for bad in ["", ".", "..", "../escape", "a/b", "a\\b"] {
            assert_eq!(validate_plugin_id(bad).unwrap_err(), format!("invalid plugin id: {bad}"));
        }
        assert!(validate_plugin_id("ocr-rapidocr").is_ok());
    }

    /// #347: clearing pending touches only the requested plugin and survives
    /// a reload (failure / Busy never calls this helper).
    #[test]
    fn clear_pending_reextract_only_clears_the_requested_plugin() {
        let path = scratch("plugin-pending-clear").join("config.toml");
        let mut cfg = rstxt_service::config::Config::default();
        cfg.plugins_pending_reextract.insert("ocr-rapidocr".into());
        cfg.plugins_pending_reextract.insert("other".into());
        rstxt_service::config::save(&cfg, &path).unwrap();

        clear_pending_reextract(&path, "ocr-rapidocr").unwrap();
        let back = rstxt_service::config::load(&path).unwrap();
        assert!(!back.plugins_pending_reextract.contains("ocr-rapidocr"));
        assert!(back.plugins_pending_reextract.contains("other"));
    }

    /// Uninstall deletes the whole plugin tree (skeleton + runtime), records
    /// the persistent marker, drops the config entry and the pending flag,
    /// and leaves other plugins untouched.
    #[test]
    fn uninstall_plugin_removes_tree_and_records_marker() {
        let root = scratch("plugin-uninstall");
        let data_dir = root.join("data");
        let config_path = root.join("config.toml");
        let plugin = data_dir.join("plugins/ocr-rapidocr");
        write_components(&plugin);
        fs::create_dir_all(plugin.join("runtime/python/Lib/site-packages")).unwrap();
        fs::write(plugin.join("runtime/python/Lib/site-packages/x.py"), "x").unwrap();
        let mut cfg = rstxt_service::config::Config::default();
        cfg.plugins.insert(
            "ocr-rapidocr".into(),
            rstxt_plugins::PluginConfig { enabled: true, options: BTreeMap::new() },
        );
        cfg.plugins.insert(
            "other".into(),
            rstxt_plugins::PluginConfig { enabled: true, options: BTreeMap::new() },
        );
        cfg.plugins_pending_reextract.insert("ocr-rapidocr".into());
        rstxt_service::config::save(&cfg, &config_path).unwrap();

        let freed = uninstall_plugin(&data_dir, &config_path, "ocr-rapidocr").unwrap();
        assert!(freed > 0, "deleted tree bytes are reported: {freed}");
        assert!(!plugin.exists(), "the whole plugin tree is gone");

        let back = rstxt_service::config::load(&config_path).unwrap();
        assert!(back.is_uninstalled("ocr-rapidocr"));
        assert!(!back.plugins.contains_key("ocr-rapidocr"));
        assert!(back.plugins.contains_key("other"));
        assert!(!back.plugins_pending_reextract.contains("ocr-rapidocr"));
    }

    /// Uninstalling an id that is neither installed nor marked is an error;
    /// uninstalling twice (marker present, tree already gone) is idempotent.
    #[test]
    fn uninstall_plugin_rejects_unknown_and_is_idempotent() {
        let root = scratch("plugin-uninstall-idem");
        let data_dir = root.join("data");
        let config_path = root.join("config.toml");
        rstxt_service::config::save(&rstxt_service::config::Config::default(), &config_path).unwrap();

        let err = uninstall_plugin(&data_dir, &config_path, "ghost").unwrap_err();
        assert_eq!(err, "plugin ghost is not installed");

        fs::create_dir_all(data_dir.join("plugins/ocr-rapidocr")).unwrap();
        uninstall_plugin(&data_dir, &config_path, "ocr-rapidocr").unwrap();
        // Second call: marker present, tree gone — must not error.
        let freed = uninstall_plugin(&data_dir, &config_path, "ocr-rapidocr").unwrap();
        assert_eq!(freed, 0);
    }

    /// A marked plugin is skipped by skeleton delivery and re-delivered only
    /// after the marker is cleared (the reinstall path).
    #[test]
    fn bundled_delivery_skips_uninstalled_until_marker_cleared() {
        let root = scratch("plugin-delivery-skip");
        let bundled = root.join("bundled");
        let src = bundled.join("ocr-rapidocr");
        write_components(&src);
        let other_src = bundled.join("other-plugin");
        write_components(&other_src);
        let dest_root = root.join("data/plugins");

        let mut cfg = rstxt_service::config::Config::default();
        cfg.plugins_uninstalled.insert("ocr-rapidocr".into());
        deliver_bundled_plugins(std::slice::from_ref(&bundled), &dest_root, &cfg);
        assert!(!dest_root.join("ocr-rapidocr").exists(), "marked plugin is not re-delivered");
        assert!(dest_root.join("other-plugin").exists(), "unmarked plugin still delivered");

        clear_uninstalled_marker(
            &root.join("config.toml"),
            "ocr-rapidocr",
        )
        .unwrap();
        // clear_uninstalled_marker on a config that never had the marker is a
        // no-op; write the marker-cleared config explicitly for the delivery.
        let mut cleared = cfg;
        cleared.plugins_uninstalled.remove("ocr-rapidocr");
        deliver_bundled_plugins(&[bundled], &dest_root, &cleared);
        assert!(dest_root.join("ocr-rapidocr").exists(), "delivery resumes after clearing");
    }

    /// A successful reinstall clears the uninstall marker.
    #[test]
    fn reinstall_clears_uninstalled_marker() {
        let path = scratch("plugin-marker-clear").join("config.toml");
        let mut cfg = rstxt_service::config::Config::default();
        cfg.plugins_uninstalled.insert("ocr-rapidocr".into());
        cfg.plugins_uninstalled.insert("other".into());
        rstxt_service::config::save(&cfg, &path).unwrap();

        clear_uninstalled_marker(&path, "ocr-rapidocr").unwrap();
        let back = rstxt_service::config::load(&path).unwrap();
        assert!(!back.is_uninstalled("ocr-rapidocr"));
        assert!(back.is_uninstalled("other"), "other markers untouched");
        // Clearing an absent marker is a no-op.
        clear_uninstalled_marker(&path, "ocr-rapidocr").unwrap();
    }

    #[test]
    fn bootstrap_report_parses_last_json_line() {
        let report = parse_bootstrap_report("noise\n{\"ok\":true,\"installed\":2,\"missing\":[]}\n").unwrap();
        assert!(report.ok);
        assert_eq!(report.installed, 2);
        assert!(parse_bootstrap_report("plain text").is_none());
        let err = parse_bootstrap_report("{\"ok\":false,\"error\":\"sha256 mismatch\"}").unwrap();
        assert_eq!(err.error.as_deref(), Some("sha256 mismatch"));
    }

    #[test]
    fn parse_progress_line_reads_valid_lines_and_rejects_noise() {
        let line = r#"RSTXT_PROGRESS {"phase":"download","index":10,"total":22,"component":"opencv.whl","bytes":12345678,"total_bytes":47800000,"percent":42,"message":"下载中"}"#;
        let p = parse_progress_line(line).unwrap();
        assert_eq!(p.phase, "download");
        assert_eq!(p.index, 10);
        assert_eq!(p.total, 22);
        assert_eq!(p.component, "opencv.whl");
        assert_eq!(p.bytes, 12345678);
        assert_eq!(p.total_bytes, 47800000);
        assert_eq!(p.percent, 42);
        assert_eq!(p.message.as_deref(), Some("下载中"));

        assert!(parse_progress_line("{\"ok\":true,\"installed\":22}").is_none());
        assert!(parse_progress_line("RSTXT_PROGRESS {not json").is_none());
        assert!(parse_progress_line(r#"RSTXT_PROGRESS {"phase":"bogus","index":1,"total":2}"#).is_none());
    }

    #[test]
    fn parse_progress_line_handles_zero_total_and_clamps_percent() {
        let zero = parse_progress_line(r#"RSTXT_PROGRESS {"phase":"download","index":1,"total":0,"component":"a","percent":30}"#).unwrap();
        assert_eq!(zero.percent, 0);
        let zero_done = parse_progress_line(r#"RSTXT_PROGRESS {"phase":"done","index":0,"total":0,"percent":500}"#).unwrap();
        assert_eq!(zero_done.percent, 100);

        let low = parse_progress_line(r#"RSTXT_PROGRESS {"phase":"verify","index":1,"total":22,"percent":-5}"#).unwrap();
        assert_eq!(low.percent, 0);
        let high = parse_progress_line(r#"RSTXT_PROGRESS {"phase":"verify","index":1,"total":22,"percent":150}"#).unwrap();
        assert_eq!(high.percent, 100);
        let missing = parse_progress_line(r#"RSTXT_PROGRESS {"phase":"download","index":1,"total":22,"bytes":23900000,"total_bytes":47800000}"#).unwrap();
        assert_eq!(missing.percent, estimate_percent(1, 22, "download", 23900000, 47800000));
    }

    #[test]
    fn estimate_percent_grows_with_phase_and_bytes() {
        assert_eq!(estimate_percent(1, 22, "download", 0, 47800000), 0);
        assert_eq!(estimate_percent(1, 22, "download", 23900000, 47800000), 1);
        assert!(estimate_percent(1, 22, "verify", 47800000, 47800000)
            > estimate_percent(1, 22, "download", 47800000, 47800000));
        assert!(estimate_percent(1, 22, "extract", 47800000, 47800000)
            > estimate_percent(1, 22, "verify", 47800000, 47800000));
        assert!(estimate_percent(1, 22, "mark", 47800000, 47800000)
            >= estimate_percent(1, 22, "extract", 47800000, 47800000));
        assert!(estimate_percent(1, 100, "mark", 100, 100)
            > estimate_percent(1, 100, "extract", 100, 100));
        assert_eq!(estimate_percent(22, 22, "mark", 100, 100), 100);
        assert_eq!(estimate_percent(1, 22, "done", 0, 0), 100);
        assert_eq!(estimate_percent(1, 0, "download", 10, 10), 0);
    }

    #[test]
    fn progress_throttle_allows_phase_changes_and_terminals() {
        let mut throttle = ProgressThrottle::default();
        let base = std::time::Instant::now();
        let mk = |phase: &str| BootstrapProgress {
            id: "ocr-rapidocr".into(),
            phase: phase.into(),
            index: 1,
            total: 22,
            component: "a.whl".into(),
            bytes: 0,
            total_bytes: 100,
            percent: 10,
            elapsed_ms: 0,
            message: None,
        };
        assert!(throttle.should_emit(&mk("download"), base));
        assert!(!throttle.should_emit(&mk("download"), base + std::time::Duration::from_millis(50)));
        assert!(throttle.should_emit(&mk("verify"), base + std::time::Duration::from_millis(60)));
        assert!(throttle.should_emit(&mk("download"), base + std::time::Duration::from_millis(70)));
        assert!(!throttle.should_emit(&mk("download"), base + std::time::Duration::from_millis(100)));
        assert!(throttle.should_emit(&mk("download"), base + std::time::Duration::from_millis(300)));
        assert!(throttle.should_emit(&mk("done"), base + std::time::Duration::from_millis(301)));
        assert!(throttle.should_emit(&mk("error"), base + std::time::Duration::from_millis(302)));
    }

    /// Stub bootstrap script: exercises streaming stdout parsing without any
    /// network access. Progress lines must not pollute the final JSON report.
    #[cfg(not(windows))]
    #[test]
    fn bootstrap_streams_progress_events_and_keeps_final_report() {
        let root = scratch("plugin-progress-stream");
        let plugin = root.join("plugins/ocr-rapidocr");
        write_components(&plugin);
        fs::write(
            plugin.join("bootstrap.py"),
            r#"import json, sys
for phase, pct in [("download", 10), ("verify", 20), ("extract", 30), ("mark", 40)]:
    print("RSTXT_PROGRESS " + json.dumps({"phase": phase, "index": 1, "total": 2,
        "component": "python.zip", "bytes": 50, "total_bytes": 100,
        "percent": pct, "message": "进度 " + phase}), flush=True)
print("RSTXT_PROGRESS " + json.dumps({"phase": "error", "index": 1, "total": 2,
    "component": "python.zip", "percent": 150, "message": "sha256 mismatch"}), flush=True)
print(json.dumps({"ok": False, "error": "sha256 mismatch for python.zip"}), flush=True)
sys.exit(1)
"#,
        )
        .unwrap();
        let events = std::cell::RefCell::new(Vec::new());
        let err = bootstrap_plugin(&root, "ocr-rapidocr", true, false, Some(&|p| {
            events.borrow_mut().push(p);
        }))
        .unwrap_err();
        assert_eq!(err, "sha256 mismatch for python.zip");
        let events = events.into_inner();
        let phases: Vec<_> = events.iter().map(|e| e.phase.as_str()).collect();
        assert_eq!(phases, vec!["download", "verify", "extract", "mark", "error"]);
        assert!(events.iter().all(|e| e.id == "ocr-rapidocr" && e.elapsed_ms < 60_000));
        assert_eq!(events[0].percent, 10);
        assert_eq!(events[4].percent, 100, "out-of-range percent is clamped");
    }

    /// A chatty stderr must not deadlock stdout draining: the stderr reader
    /// thread runs concurrently and its tail survives into the error detail.
    #[cfg(not(windows))]
    #[test]
    fn bootstrap_stderr_flood_does_not_deadlock() {
        let root = scratch("plugin-stderr-flood");
        let plugin = root.join("plugins/ocr-rapidocr");
        write_components(&plugin);
        fs::write(
            plugin.join("bootstrap.py"),
            r#"import json, sys
for i in range(200):
    sys.stderr.write("stderr-line-%03d-" % i + "x" * 4096 + "\n")
    sys.stderr.flush()
print("RSTXT_PROGRESS " + json.dumps({"phase": "download", "index": 1, "total": 2,
    "component": "python.zip", "percent": 20}), flush=True)
print(json.dumps({"ok": False, "error": "flooded stderr"}), flush=True)
sys.exit(1)
"#,
        )
        .unwrap();
        let events = std::cell::RefCell::new(Vec::new());
        let err = bootstrap_plugin(&root, "ocr-rapidocr", true, false, Some(&|p| {
            events.borrow_mut().push(p);
        }))
        .unwrap_err();
        assert_eq!(err, "flooded stderr");
        let events = events.into_inner();
        let phases: Vec<_> = events.iter().map(|e| e.phase.as_str()).collect();
        assert_eq!(phases, vec!["download", "error"]);
        assert_eq!(events[1].message.as_deref(), Some("flooded stderr"));
    }

    /// Invalid UTF-8 on stdout (script crash mid-line) must kill/reap the
    /// child, preserve stderr diagnostics and still emit a terminal error.
    #[cfg(not(windows))]
    #[test]
    fn bootstrap_crash_emits_fallback_error_with_stderr_tail() {
        let root = scratch("plugin-crash-fallback");
        let plugin = root.join("plugins/ocr-rapidocr");
        write_components(&plugin);
        fs::write(
            plugin.join("bootstrap.py"),
            r#"import json, sys
print("RSTXT_PROGRESS " + json.dumps({"phase": "download", "index": 1, "total": 2,
    "component": "python.zip", "percent": 10}), flush=True)
sys.stderr.write("fatal traceback tail\n")
sys.stderr.flush()
sys.stdout.buffer.write(b"\xff\xfe\n")
sys.stdout.buffer.flush()
"#,
        )
        .unwrap();
        let events = std::cell::RefCell::new(Vec::new());
        let err = bootstrap_plugin(&root, "ocr-rapidocr", true, false, Some(&|p| {
            events.borrow_mut().push(p);
        }))
        .unwrap_err();
        assert!(err.contains("read bootstrap output"), "{err}");
        assert!(err.contains("fatal traceback tail"), "{err}");
        let events = events.into_inner();
        assert_eq!(events[0].phase, "download");
        let terminal = events.last().unwrap();
        assert_eq!(terminal.phase, "error");
        assert_eq!(terminal.id, "ocr-rapidocr");
        assert_eq!(terminal.message.as_deref(), Some(err.as_str()));
    }
}
