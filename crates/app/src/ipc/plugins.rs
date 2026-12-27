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
use std::path::{Path, PathBuf};
use std::process::Command;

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
    if comp.kind == ComponentKind::PythonEmbed {
        runtime.join("python.exe").is_file()
    } else {
        runtime.join("Lib").join("site-packages").is_dir()
    }
}

/// Inspect a plugin directory's pinned components and installed markers. A
/// plugin without `components.json` (e.g. a generic external sidecar) has no
/// managed runtime and reports ready with zero components.
pub fn plugin_runtime(plugin_dir: &Path) -> PluginRuntimeOut {
    let manifest_path = plugin_dir.join("components.json");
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

/// Deliver every bundled first-party plugin skeleton into the data dir.
/// Failures are non-fatal diagnostics (the app still starts without plugins).
pub fn ensure_bundled_plugins(app: &AppHandle, data_dir: &Path) {
    let dest_root = data_dir.join("plugins");
    for root in bundled_roots(app) {
        let Ok(entries) = fs::read_dir(&root) else {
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
            let dest = dest_root.join(name);
            if let Err(err) = sync_plugin_tree(&src, &dest, false) {
                eprintln!("bundled plugin {} delivery failed: {err}", src.display());
            }
        }
        // The first root that contains any plugin is authoritative; the dev
        // fallback should not overwrite a packaged resource copy.
        if had_plugin {
            break;
        }
    }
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

/// Run the pinned online bootstrap for one plugin after explicit confirmation.
/// `windows` is injectable so the command selection is unit-testable.
pub fn bootstrap_plugin(
    data_dir: &Path,
    id: &str,
    confirm: bool,
    windows: bool,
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
    let output = if windows {
        let script = plugin_dir.join("bootstrap.ps1");
        if !script.is_file() {
            return Err(format!("bootstrap script missing: {}", script.display()));
        }
        Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .args(["-Install", "-Confirm"])
            .current_dir(&plugin_dir)
            .output()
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
            .output()
            .map_err(|e| format!("run bootstrap.py: {e}"))?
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
        return Err(detail);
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
    state: State<'_, AppState>,
    id: String,
    confirm: bool,
) -> Result<BootstrapOut, String> {
    let data_dir = state
        .config_path
        .parent()
        .ok_or("config has no parent")?
        .to_path_buf();
    let windows = cfg!(windows);
    tauri::async_runtime::spawn_blocking(move || bootstrap_plugin(&data_dir, &id, confirm, windows))
        .await
        .map_err(|e| e.to_string())?
}

fn read_components(dir: &Path) -> Result<ComponentsFile, String> {
    let raw = fs::read_to_string(dir.join("components.json"))
        .map_err(|e| format!("read components.json: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("parse components.json: {e}"))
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
    if !src.join("manifest.toml").is_file() || !src.join("components.json").is_file() {
        return Err(
            "selected folder is not a complete plugin bundle (missing manifest.toml or components.json)"
                .to_string(),
        );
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
    let installed_components = if dest.join("components.json").is_file() {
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
    let data_dir = state
        .config_path
        .parent()
        .ok_or("config has no parent")?
        .to_path_buf();
    tauri::async_runtime::spawn_blocking(move || import_offline_bundle(&data_dir, &id, &path))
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
    let data_dir = state
        .config_path
        .parent()
        .ok_or("config has no parent")?
        .to_path_buf();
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

/// #347: clear one plugin's pending-reextract flag after a successful
/// `reextract_plugin`; the other plugins' flags are left untouched.
fn clear_pending_reextract(config_path: &Path, id: &str) -> Result<(), String> {
    let mut cfg = rstxt_service::config::load(config_path).map_err(|e| e.to_string())?;
    if !cfg.clear_pending_reextract(id) {
        return Ok(());
    }
    rstxt_service::config::save(&cfg, config_path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::test_support::scratch;

    fn write_components(dir: &Path) {
        fs::create_dir_all(dir.join("LICENSES")).unwrap();
        fs::write(dir.join("LICENSES/COMPONENTS.md"), "# components\n").unwrap();
        fs::write(
            dir.join("components.json"),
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
        // Marker without python.exe is still missing.
        assert!(!plugin_runtime(&dir).ready);
        fs::create_dir_all(dir.join("runtime/python")).unwrap();
        fs::write(dir.join("runtime/python/python.exe"), b"stub").unwrap();
        mark(&dir, "rapidocr.whl", "bbb");
        fs::create_dir_all(dir.join("runtime/python/Lib/site-packages")).unwrap();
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
        let err = bootstrap_plugin(&root, "ocr-rapidocr", false, cfg!(windows)).unwrap_err();
        assert!(err.contains("explicit user confirmation"), "{err}");
        assert!(!plugin.join("runtime").exists());
        assert!(bootstrap_plugin(&root, "../escape", false, cfg!(windows)).is_err());
    }

    #[test]
    fn offline_import_copies_bundle_runtime_and_rejects_mismatch() {
        let root = scratch("plugin-import");
        let bundle = root.join("bundle");
        write_components(&bundle);
        mark(&bundle, "python.zip", "aaa");
        fs::create_dir_all(bundle.join("runtime/python/Lib/site-packages")).unwrap();
        fs::write(bundle.join("runtime/python/python.exe"), b"stub").unwrap();
        fs::write(bundle.join("runtime/python/Lib/site-packages/engine.txt"), b"engine").unwrap();
        mark(&bundle, "rapidocr.whl", "bbb");

        let data_dir = root.join("data");
        let out = import_offline_bundle(&data_dir, "ocr-rapidocr", bundle.to_str().unwrap()).unwrap();
        assert!(out.ok);
        assert_eq!(out.runtime.installed, 2);
        let dest = data_dir.join("plugins/ocr-rapidocr");
        assert!(dest.join("runtime/python/python.exe").is_file());
        assert!(dest.join("runtime/.installed/python.zip.sha256").is_file());
        assert!(dest.join("runtime/python/Lib/site-packages/engine.txt").is_file());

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

    #[test]
    fn bootstrap_report_parses_last_json_line() {
        let report = parse_bootstrap_report("noise\n{\"ok\":true,\"installed\":2,\"missing\":[]}\n").unwrap();
        assert!(report.ok);
        assert_eq!(report.installed, 2);
        assert!(parse_bootstrap_report("plain text").is_none());
        let err = parse_bootstrap_report("{\"ok\":false,\"error\":\"sha256 mismatch\"}").unwrap();
        assert_eq!(err.error.as_deref(), Some("sha256 mismatch"));
    }
}