//! Tauri IPC surface: app state + command modules, split by domain.
//! DTOs stay plain serde structs here; service/core stay serde-free.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rstxt_core::library_set::{LibrarySet, LocalOpenError};
use rstxt_core::preview::TablePreviewCache;
use rstxt_service::config::{self, Config};
use rstxt_service::scanner::ScanProgress;
use rstxt_service::service::Service;
use tauri::{AppHandle, Emitter, Manager};

pub(crate) mod coverage;
pub(crate) mod plugins;
pub(crate) mod preview;
pub(crate) mod search;
mod search_profile;
pub(crate) mod settings;
pub(crate) mod storage;
pub(crate) mod system;
#[cfg(test)]
pub(crate) mod test_support;

use system::ProgressOut;

pub(crate) struct AppState {
    pub service: Mutex<Option<Service>>,
    /// Serializes service restarts (票 #55): two saves in flight must not both
    /// build a replacement service — the loser would leak a live watcher and
    /// scheduler. `service_status` never touches this lock, so a restart in
    /// progress cannot stall the status poll on the UI thread.
    pub restart: Mutex<()>,
    /// #201 stage 2: the main reader plus one reader per in-place library.
    /// Replaces the old single `reader` so every query/report command can
    /// fan out; with no in-place roots this degrades to exactly one reader.
    /// #232: the set and its path→library rule now live in `rstxt_core`.
    pub readers: Mutex<LibrarySet>,
    /// #338: versioned (path, mtime, size) table preview session cache. Shared
    /// by the async preview commands so a window hit never re-reads/reparses.
    pub preview_cache: Arc<TablePreviewCache>,
    /// #338: per-(path, command kind) generation counters; only a newer
    /// request for the same preview session supersedes a late result.
    pub preview_generations: preview::PreviewGenerations,
    pub config_path: PathBuf,
}

impl AppState {
    /// Directory holding this session's `config.toml` (the active data dir).
    pub(crate) fn data_dir(&self) -> Result<PathBuf, String> {
        self.config_path
            .parent()
            .map(|p| p.to_path_buf())
            .ok_or_else(|| "config has no parent".to_string())
    }
}

/// #319/#324: registry assembly lives in `Service::start_in` (called here on
/// every service start/restart) so service-restart tests and direct callers
/// exercise the exact same injection; this wrapper only adapts progress+error.
pub fn start_service(
    app: &AppHandle,
    cfg: &Config,
    data_dir: &std::path::Path,
) -> Result<Service, String> {
    let handle = app.clone();
    let cb = move |p: &ScanProgress| {
        let _ = handle.emit("scan_progress", ProgressOut::from(p));
    };
    Service::start_in(cfg.clone(), cfg.include_roots.clone(), data_dir, cb)
        .map_err(|e| e.to_string())
}

/// Build index reader + start the service + manage app state (setup path).
///
/// #319/#324: the format-table injection (built-ins + enabled plugin path
/// claims) is assembled inside `Service::start_in`, reached from here on the
/// initial start and every `Effect::ServiceRestart`; keeping it there also
/// covers direct `start_in` callers and tests with the same code path.
pub fn setup_state(app: &AppHandle) -> Result<(), String> {
    let data_dir = rstxt_core::paths::data_dir();
    let config_path = data_dir.join("config.toml");
    let cfg = config::load(&config_path).unwrap_or_default();
    // #323: deliver bundled first-party plugin skeletons before service start.
    // Plugin uninstall is a persistent config marker — without it a manually
    // deleted directory would be re-delivered on every start.
    plugins::ensure_bundled_plugins(app, &data_dir, &cfg);
    // Derived-pair pre-flight: an index written by an older build must be
    // wiped before anything opens it (see `schema::DerivedPair::repair_all`).
    // The service repeats the main-library pass in `start_in`; both are no-ops
    // once the pair is consistent (#253 kept that double pre-flight).
    rstxt_core::schema::DerivedPair::repair_all(std::slice::from_ref(&data_dir))
        .map_err(|e| e.to_string())?;
    let index = rstxt_core::schema::open_index_or_create(&data_dir.join("index"))
        .map_err(|e| e.to_string())?;
    let reader = index.reader().map_err(|e| e.to_string())?;
    drop(index);
    let service = start_service(app, &cfg, &data_dir)?;
    // #201 stage 2: open one reader per in-place library before the service
    // moves into AppState. #232: strict=true — the library was just built in
    // stage 1, so an unreadable one is a real startup error, never a "skip the
    // private corpus" fallback (the agent passes strict=false for its read-only
    // surface; the assembly fold is shared in `rstxt_core::library_set`).
    let locals = service.local_indexes().iter().map(|local| {
        let opened = local
            .index
            .reader()
            .map_err(|e| LocalOpenError::Failed(e.to_string()));
        (local.root.clone(), opened)
    });
    let readers = LibrarySet::from_parts(reader, locals, true)?;
    app.manage(AppState {
        service: Mutex::new(Some(service)),
        restart: Mutex::new(()),
        readers: Mutex::new(readers),
        preview_cache: Arc::new(TablePreviewCache::default()),
        preview_generations: preview::PreviewGenerations::default(),
        config_path,
    });
    Ok(())
}
