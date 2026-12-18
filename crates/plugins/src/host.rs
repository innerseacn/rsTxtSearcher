//! PluginHost: lazy sidecar processes and the derived-text seam.
//!
//! Protocol (one JSON line per message, stdin/stdout):
//!   handshake <- {"protocol_version":N,"limits":{"max_input_bytes":…,
//!                                                "max_output_chars":…,
//!                                                "timeout_ms":…}}
//!   request   -> {"path":"...","options":{...}}
//!   response  <- {"segments":[{"text":"...","label":"...","confidence":…,
//!                             "bbox":[…]}]}
//!                or {"error":{"code":"...","detail":"..."}}
//!
//! Startup/transport problems are diagnostics: the plugin is faulted and
//! logged to plugins.log, never charged to a file or the coverage ledger
//! (#98 stays clean). Only a declared engine error becomes an `ExtractError`
//! and lands in the failure ledger. The host never imposes a wall-clock
//! timeout of its own: limits are the plugin's self-report (#315).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use rstxt_core::registry::FailReason;
use rstxt_parsers::ExtractError;

use crate::claim::PluginClaim;
use crate::manifest::{self, Discovered, Limits, PluginManifest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedSegment {
    pub text: String,
    /// Source label is always the plugin id (#324 A1.2); response `label` is
    /// diagnostic only and never trusted into the index.
    pub label: String,
}

/// One entry of the config.toml `[plugins.<id>]` section (#315/#319).
///
/// The TOML and IPC JSON shapes are the same flat object:
///
/// ```toml
/// [plugins.ocr]
/// enabled = true
/// lang = "chi_sim"
/// ```
///
/// ```json
/// { "ocr": { "enabled": true, "lang": "chi_sim" } }
/// ```
///
/// `enabled` is the reserved host switch; every other key is an opaque option
/// value declared by the plugin manifest and forwarded verbatim on each
/// request. The host never interprets option values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(flatten)]
    pub options: BTreeMap<String, String>,
}

#[derive(Debug)]
enum PluginCallError {
    /// Spawn, handshake, closed stdout: plugin faulted, logged, no file failure.
    Transport(String),
    /// Plugin reported a declared error code: maps to a FailReason ledger row.
    Engine { code: String, detail: String },
}

#[derive(Debug, Clone)]
struct Handshake {
    protocol_version: u32,
    limits: Limits,
}

#[derive(Debug)]
struct PluginProcess {
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    stdout: BufReader<ChildStdout>,
}

impl PluginProcess {
    fn start(dir: &Path, manifest: &PluginManifest) -> Result<(Self, Handshake), String> {
        let exe = std::path::absolute(dir.join(&manifest.executable))
            .map_err(|e| format!("executable path: {e}"))?;
        let mut child = Command::new(&exe)
            // Resources declared relative to the manifest resolve against the
            // plugin's own directory, never the host's cwd.
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn {}: {e}", exe.display()))?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("plugin has no stdin".to_string());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("plugin has no stdout".to_string());
        };
        let mut proc = Self {
            child,
            stdin: Some(BufWriter::new(stdin)),
            stdout: BufReader::new(stdout),
        };
        let mut line = String::new();
        let n = match proc.stdout.read_line(&mut line) {
            Ok(n) => n,
            Err(e) => {
                proc.terminate();
                return Err(format!("handshake read: {e}"));
            }
        };
        if n == 0 {
            proc.terminate();
            return Err("plugin exited before handshake".to_string());
        }
        let wire: serde_json::Value = match serde_json::from_str(line.trim()) {
            Ok(wire) => wire,
            Err(e) => {
                proc.terminate();
                return Err(format!("handshake json: {e}"));
            }
        };
        let got = wire.get("protocol_version").and_then(|v| v.as_u64());
        if got != Some(manifest.protocol_version as u64) {
            proc.terminate();
            let got = got
                .map(|v| v.to_string())
                .unwrap_or_else(|| "<missing>".to_string());
            return Err(format!(
                "protocol mismatch: plugin {} reported protocol {}, host expects {}",
                manifest.id, got, manifest.protocol_version
            ));
        }
        let limits = match wire.get("limits") {
            Some(value) => match serde_json::from_value::<Limits>(value.clone()) {
                Ok(limits) => limits,
                Err(e) => {
                    proc.terminate();
                    return Err(format!("handshake limits: {e}"));
                }
            },
            // The manifest already declares the self-reported ceilings; a
            // handshake that only negotiates the version keeps them.
            None => manifest.limits.clone(),
        };
        let handshake = Handshake {
            protocol_version: manifest.protocol_version,
            limits,
        };
        Ok((proc, handshake))
    }

    fn call(&mut self, request: &serde_json::Value) -> Result<serde_json::Value, String> {
        let mut line = serde_json::to_string(request).map_err(|e| format!("request json: {e}"))?;
        line.push('\n');
        let stdin = self.stdin.as_mut().ok_or("no stdin")?;
        stdin.write_all(line.as_bytes()).map_err(|e| format!("request write: {e}"))?;
        stdin.flush().map_err(|e| format!("request flush: {e}"))?;
        let mut response = String::new();
        let n = self.stdout.read_line(&mut response).map_err(|e| format!("response read: {e}"))?;
        if n == 0 {
            return Err("plugin closed stdout".to_string());
        }
        serde_json::from_str(response.trim()).map_err(|e| format!("response json: {e}"))
    }

    /// Drop stdin, then make sure the child is gone. No wall-clock wait:
    /// a plugin that ignores EOF cannot hold the batch boundary open.
    fn stop(&mut self) {
        self.stdin.take();
        self.terminate();
    }

    /// Kill + reap (fault path and failed handshake cleanup).
    fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
struct Loaded {
    manifest: PluginManifest,
    dir: PathBuf,
    claim: PluginClaim,
    settings: PluginConfig,
    process: Option<PluginProcess>,
    faulted: bool,
}

#[derive(Debug, Default)]
struct HostState {
    plugins: Vec<Loaded>,
    in_batch: bool,
}

#[derive(Debug)]
pub struct PluginHost {
    state: Mutex<HostState>,
    log_path: PathBuf,
}

impl PluginHost {
    /// Build from discovered manifests plus the settings of enabled plugins.
    /// Plugin ids absent from settings are discovered but stay disabled, and
    /// disabled plugins never appear here (no claim, no process).
    pub fn new(
        discovered: Vec<Discovered>,
        settings: &BTreeMap<String, PluginConfig>,
        log_path: PathBuf,
    ) -> Self {
        let mut plugins = Vec::new();
        for d in discovered {
            let Some(cfg) = settings.get(&d.manifest.id) else { continue };
            if !cfg.enabled {
                continue;
            }
            let claim = PluginClaim::new(&d.manifest);
            plugins.push(Loaded {
                manifest: d.manifest,
                dir: d.dir,
                claim,
                settings: cfg.clone(),
                process: None,
                faulted: false,
            });
        }
        Self { state: Mutex::new(HostState { plugins, in_batch: false }), log_path }
    }

    /// Path claims of every enabled plugin, for the injected format table.
    /// Claims are static for the service lifetime; faulting disables the
    /// process, not the admission fact (a claimed path must never fall back
    /// into the unsupported coverage ledger).
    pub fn path_claims(&self) -> Vec<PluginClaim> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.plugins.iter().map(|p| p.claim.clone()).collect()
    }

    fn diagnostics(&self, message: &str) {
        manifest::log_line(&self.log_path, message);
    }

    /// Does any enabled plugin declare this path, even one already faulted?
    /// Used to keep plugin-owned paths out of `unsupported_file` (#98/#324).
    pub fn declares(&self, path: &Path) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.plugins.iter().any(|p| p.claim.claims(path))
    }

    /// True when at least one enabled, healthy plugin claims this path.
    pub fn claims(&self, path: &Path) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.plugins.iter().any(|p| !p.faulted && p.claim.claims(path))
    }

    /// True when at least one enabled plugin is configured (faulted or not).
    pub fn has_plugins(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        !state.plugins.is_empty()
    }

    pub fn begin_batch(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.in_batch = true;
    }

    /// Stop every plugin process at the real batch boundary (#324: not on
    /// Scanner::commit, which the watcher and the periodic gate also call).
    pub fn end_batch(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.in_batch = false;
        for p in &mut state.plugins {
            if let Some(mut proc) = p.process.take() {
                proc.stop();
            }
        }
    }

    /// Produce derived text for one indexed path. Only for claimed paths with
    /// no built-in body (#324). Startup/transport problems are logged and the
    /// plugin is faulted without charging the file; declared engine errors
    /// become `ExtractError::Plugin` so the scanner records a failure row.
    ///
    /// Outside a batch (`!in_batch`, e.g. a watcher event) each call starts
    /// lazily and stops the process before returning (one-shot).
    pub fn derive(&self, path: &Path) -> Result<Vec<DerivedSegment>, ExtractError> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut segments = Vec::new();
        let mut index = 0;
        while index < state.plugins.len() {
            let claims = !state.plugins[index].faulted && state.plugins[index].claim.claims(path);
            if !claims {
                index += 1;
                continue;
            }
            let one_shot = !state.in_batch;
            let result = Self::call_plugin(&mut state.plugins[index], path, &self.log_path);
            match result {
                Ok(mut segs) => {
                    segments.append(&mut segs);
                    if one_shot {
                        if let Some(mut proc) = state.plugins[index].process.take() {
                            proc.stop();
                        }
                    }
                }
                Err(PluginCallError::Transport(message)) => {
                    let id = {
                        let plugin = &mut state.plugins[index];
                        plugin.faulted = true;
                        if let Some(mut proc) = plugin.process.take() {
                            proc.terminate();
                        }
                        plugin.manifest.id.clone()
                    };
                    self.diagnostics(&format!("plugin {id} faulted: {message}"));
                    index += 1;
                    continue;
                }
                Err(PluginCallError::Engine { code, detail }) => {
                    if one_shot {
                        if let Some(mut proc) = state.plugins[index].process.take() {
                            proc.stop();
                        }
                    }
                    return Err(Self::map_error(&state.plugins[index].manifest, &code, &detail));
                }
            }
            index += 1;
        }
        Ok(segments)
    }

    fn call_plugin(
        plugin: &mut Loaded,
        path: &Path,
        log_path: &Path,
    ) -> Result<Vec<DerivedSegment>, PluginCallError> {
        if plugin.process.is_none() {
            let (proc, handshake) = PluginProcess::start(&plugin.dir, &plugin.manifest)
                .map_err(PluginCallError::Transport)?;
            plugin.process = Some(proc);
            manifest::log_line(
                log_path,
                &format!(
                    "plugin {} started (protocol_version={}, max_input_bytes={}, max_output_chars={}, timeout_ms={})",
                    plugin.manifest.id,
                    handshake.protocol_version,
                    handshake.limits.max_input_bytes,
                    handshake.limits.max_output_chars,
                    handshake.limits.timeout_ms
                ),
            );
        }
        let request = serde_json::json!({
            "path": path.to_string_lossy(),
            "options": plugin.settings.options,
        });
        let first = {
            let proc = plugin
                .process
                .as_mut()
                .ok_or_else(|| PluginCallError::Transport("no process".to_string()))?;
            proc.call(&request)
        };
        let wire = match first {
            Ok(wire) => wire,
            Err(message) => {
                // #319: one restart when the process exited mid-batch.
                if let Some(mut proc) = plugin.process.take() {
                    proc.terminate();
                }
                let (mut fresh, handshake) = PluginProcess::start(&plugin.dir, &plugin.manifest)
                    .map_err(|e| PluginCallError::Transport(format!("{message}; restart failed: {e}")))?;
                manifest::log_line(
                    log_path,
                    &format!(
                        "plugin {} restarted after '{}' (protocol_version={})",
                        plugin.manifest.id, message, handshake.protocol_version
                    ),
                );
                let second = fresh.call(&request);
                match second {
                    Ok(wire) => {
                        plugin.process = Some(fresh);
                        wire
                    }
                    Err(e) => {
                        fresh.terminate();
                        return Err(PluginCallError::Transport(format!(
                            "{message}; restart call failed: {e}"
                        )));
                    }
                }
            }
        };
        if let Some(err) = wire.get("error") {
            return Err(PluginCallError::Engine {
                code: err
                    .get("code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("engine")
                    .to_string(),
                detail: err
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            });
        }
        let mut out = Vec::new();
        if let Some(segments) = wire.get("segments").and_then(|v| v.as_array()) {
            for seg in segments {
                let text = seg.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if !text.is_empty() {
                    // #324 A1.2: source label is the plugin id, not a value
                    // supplied by the response. confidence/bbox stay out of
                    // the index (no schema field).
                    out.push(DerivedSegment {
                        text: text.to_string(),
                        label: plugin.manifest.id.clone(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Map a declared error code to one of the four ledger buckets and format
    /// `[plugin-id] code: detail` (#316). Unknown codes conservatively fall
    /// back to `Parse`; `ExtractError::fail_detail` applies `DETAIL_CAP`.
    fn map_error(manifest: &PluginManifest, code: &str, detail: &str) -> ExtractError {
        let reason = manifest
            .error_codes
            .iter()
            .find(|d| d.code == code)
            .map(|d| match d.fail_reason.trim().to_ascii_lowercase().as_str() {
                "too_large" => FailReason::TooLarge,
                "timeout" => FailReason::Timeout,
                "encrypted" => FailReason::Encrypted,
                _ => FailReason::Parse,
            })
            .unwrap_or(FailReason::Parse);
        ExtractError::Plugin {
            reason,
            detail: format!("[{}] {}: {}", manifest.id, code, detail),
        }
    }
}
