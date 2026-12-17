//! PluginHost: lazy sidecar processes and the derived-text seam.
//!
//! Protocol (one line per request/response, stdin/stdout):
//!   handshake <- {"protocol_version":N,"limits":{...}}
//!   request   -> {"path":"...", "options":{...}}
//!   response  <- {"segments":[{"text":"...","label":"..."}]} or {"error":{"code","detail"}}
//! Startup/transport problems are diagnostics: the plugin is faulted and
//! logged to plugins.log, never charged to a file (#98 ledgers stay clean).
//! Only a declared engine error becomes an ExtractError for the scanner.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use rstxt_parsers::ExtractError;

use crate::claim::PluginClaim;
use crate::manifest::{self, Discovered, PluginManifest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedSegment {
    pub text: String,
    pub label: String,
}

/// One config.toml [plugins.<id>] entry, shared with the service so config and
/// process use a single settings shape (#319).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginConfig {
    pub enabled: bool,
    #[serde(default, flatten)]
    pub options: BTreeMap<String, String>,
}

#[derive(Debug)]
enum PluginCallError {
    /// Spawn, handshake, closed stdout: plugin faulted, logged, no file failure.
    Transport(String),
    /// Plugin reported a declared error code: maps to a FailReason ledger.
    Engine { code: String, detail: String },
}

#[derive(Debug)]
struct PluginProcess {
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    stdout: BufReader<ChildStdout>,
}

impl PluginProcess {
    fn start(dir: &Path, manifest: &PluginManifest) -> Result<Self, String> {
        let mut child = Command::new(dir.join(&manifest.executable))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn: {e}"))?;
        let stdin = BufWriter::new(child.stdin.take().ok_or("no stdin")?);
        let stdout = BufReader::new(child.stdout.take().ok_or("no stdout")?);
        let mut proc = Self { child, stdin: Some(stdin), stdout };
        let mut line = String::new();
        proc.stdout.read_line(&mut line).map_err(|e| format!("handshake read: {e}"))?;
        let wire: serde_json::Value =
            serde_json::from_str(line.trim()).map_err(|e| format!("handshake json: {e}"))?;
        let version = wire.get("protocol_version").and_then(|v| v.as_u64()).unwrap_or(0);
        if version != manifest.protocol_version as u64 {
            return Err(format!(
                "protocol mismatch: plugin {} got {version}, host expects {}",
                manifest.id, manifest.protocol_version
            ));
        }
        Ok(proc)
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

    fn stop(&mut self) {
        self.stdin.take();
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
    /// Plugin ids absent from settings are discovered but stay disabled.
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

    fn diagnostics(&self, message: &str) {
        manifest::log_line(&self.log_path, message);
    }

    /// True when at least one enabled, unfaulted plugin claims this path.
    pub fn claims(&self, path: &Path) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.plugins.iter().any(|p| !p.faulted && p.claim.claims(path))
    }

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
            if let Some(proc) = p.process.as_mut() {
                proc.stop();
            }
            p.process = None;
        }
    }

    /// Produce derived text for one indexed path. Only for claimed paths with
    /// no built-in body (#324). Startup/transport problems are logged and the
    /// plugin is faulted without charging the file; declared engine errors
    /// become ExtractError so the scanner records a failure.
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
            let result = Self::call_plugin(&mut state.plugins[index], path);
            match result {
                Ok(mut segs) => segments.append(&mut segs),
                Err(PluginCallError::Transport(message)) => {
                    let plugin = &mut state.plugins[index];
                    self.diagnostics(&format!("plugin {} faulted: {}", plugin.manifest.id, message));
                    plugin.faulted = true;
                    plugin.process = None;
                    index += 1;
                    continue;
                }
                Err(PluginCallError::Engine { code, detail }) => {
                    let plugin = &mut state.plugins[index];
                    let mapped = Self::map_error(&plugin.manifest, &code, &detail);
                    return Err(mapped);
                }
            }
            if one_shot {
                if let Some(proc) = state.plugins[index].process.as_mut() {
                    proc.stop();
                }
                state.plugins[index].process = None;
            }
            index += 1;
        }
        Ok(segments)
    }

    fn call_plugin(plugin: &mut Loaded, path: &Path) -> Result<Vec<DerivedSegment>, PluginCallError> {
        if plugin.process.is_none() {
            plugin.process = Some(
                PluginProcess::start(&plugin.dir, &plugin.manifest)
                    .map_err(PluginCallError::Transport)?,
            );
        }
        let request = serde_json::json!({
            "path": path.to_string_lossy(),
            "options": plugin.settings.options,
        });
        let first = plugin
            .process
            .as_mut()
            .ok_or_else(|| PluginCallError::Transport("no process".to_string()))?
            .call(&request);
        let wire = match first {
            Ok(wire) => wire,
            Err(message) => {
                // #319: one restart when the process exited mid-batch.
                plugin.process = None;
                plugin.process = Some(
                    PluginProcess::start(&plugin.dir, &plugin.manifest)
                        .map_err(|e| PluginCallError::Transport(format!("{message}; restart: {e}")))?,
                );
                plugin
                    .process
                    .as_mut()
                    .ok_or_else(|| PluginCallError::Transport("no process".to_string()))?
                    .call(&request)
                    .map_err(PluginCallError::Transport)?
            }
        };
        if let Some(err) = wire.get("error") {
            return Err(PluginCallError::Engine {
                code: err.get("code").and_then(|v| v.as_str()).unwrap_or("engine").to_string(),
                detail: err.get("detail").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            });
        }
        let mut out = Vec::new();
        if let Some(segments) = wire.get("segments").and_then(|v| v.as_array()) {
            for seg in segments {
                let text = seg.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if !text.is_empty() {
                    // #324 A1.2: source label is the plugin id, not a value
                    // supplied by the response.
                    out.push(DerivedSegment {
                        text: text.to_string(),
                        label: plugin.manifest.id.clone(),
                    });
                }
            }
        }
        Ok(out)
    }

    fn map_error(manifest: &PluginManifest, code: &str, detail: &str) -> ExtractError {
        let reason = manifest
            .error_codes
            .iter()
            .find(|d| d.code == code)
            .map(|d| d.fail_reason.as_str())
            .unwrap_or("parse");
        match reason {
            "too_large" => ExtractError::TooLarge,
            "timeout" => ExtractError::Timeout,
            "encrypted" => ExtractError::Encrypted,
            _ => ExtractError::Parse(format!("[{}] {}: {}", manifest.id, code, detail)),
        }
    }
}
