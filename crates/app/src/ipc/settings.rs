use std::collections::BTreeMap;

use rstxt_service::config::{
    self, Config, ConfigTransition, Consequences, Effect, SaveCommand,
};
use serde::Serialize;
use tauri::{AppHandle, State};

use super::AppState;
use super::start_service;

#[tauri::command]
pub fn config_get(state: State<'_, AppState>) -> Result<Config, String> {
    config::load(&state.config_path).map_err(|e| e.to_string())
}

/// One discovered first-party plugin for the settings page (#319). The
/// manifest supplies option declarations; config.toml supplies the enabled
/// flag and the current values, both round-tripped through Config.
#[derive(Debug, Clone, Serialize)]
pub struct PluginOut {
    pub id: String,
    pub version: String,
    pub protocol_version: u32,
    pub extensions: Vec<String>,
    pub no_text_layer: bool,
    pub options: Vec<rstxt_plugins::manifest::OptionDecl>,
    pub enabled: bool,
    pub values: BTreeMap<String, String>,
    /// #323: pinned runtime components + installed markers for the settings page.
    pub runtime: super::plugins::PluginRuntimeOut,
    /// #329: self-reported per-file ceilings from the manifest (never enforced
    /// by the host).
    pub limits: rstxt_plugins::manifest::Limits,
    /// #329: in-memory counters since this process started.
    pub stats: rstxt_plugins::PluginStats,
    /// #329: last 1-2 error summaries parsed from logs/plugins.log.
    pub recent_errors: Vec<String>,
    /// #329: path to logs/plugins.log for the "open log file" action.
    pub log_path: String,
    /// #329: technical environment requirements, surfaced in the UI only when
    /// the current machine does not satisfy them (no Chinese text in Rust).
    pub env_os: Option<String>,
    pub env_arch: Option<String>,
    pub env_os_mismatch: bool,
    pub env_arch_mismatch: bool,
    pub env_system_pdf_renderer_required: bool,
    /// #347: persisted "old files still need recognition" flag for this
    /// plugin. Drives the banner and the fourth card state after reopening
    /// settings or restarting the app.
    pub pending_reextract: bool,
}

/// #329: surface the "missing system PDF renderer" hint only when the
/// manifest declares the requirement AND this host cannot provide one — the
/// same two-part test as `env_os_mismatch` / `env_arch_mismatch`.
fn env_system_pdf_renderer_missing(requires: bool, renderer_available: bool) -> bool {
    requires && !renderer_available
}

/// #329: host-detectable system PDF renderers. The app's own PDF text-layer
/// extraction is pure-Rust `unpdf` (not a system renderer), so a plugin
/// declaring `requires_system_pdf_renderer` depends on a renderer supplied
/// by the OS / system packages: poppler (`pdftoppm`, `pdftocairo`) or
/// MuPDF (`mutool`) on PATH. Plugins that bundle their own renderer (e.g.
/// pypdfium2) declare `requires_system_pdf_renderer = false`.
const SYSTEM_PDF_RENDERERS: &[&str] = &["pdftoppm", "pdftocairo", "mutool"];

fn system_pdf_renderer_available() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let dirs: Vec<std::path::PathBuf> = std::env::split_paths(&path).collect();
    SYSTEM_PDF_RENDERERS.iter().any(|name| {
        executable_in_dirs(
            &format!("{name}{}", std::env::consts::EXE_SUFFIX),
            &dirs,
        )
    })
}

fn executable_in_dirs(name: &str, dirs: &[std::path::PathBuf]) -> bool {
    dirs.iter().any(|dir| {
        std::fs::metadata(dir.join(name))
            .is_ok_and(|meta| meta.is_file() && executable_permission(&meta))
    })
}

#[cfg(unix)]
fn executable_permission(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable_permission(_meta: &std::fs::Metadata) -> bool {
    true
}

#[tauri::command]
pub fn plugin_list(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<PluginOut>, String> {
    let cfg = config::load(&state.config_path).unwrap_or_default();
    let data_dir = state
        .config_path
        .parent()
        .ok_or("config has no parent")?
        .to_path_buf();
    super::plugins::ensure_bundled_plugins(&app, &data_dir);
    let plugins_log = data_dir.join("logs").join("plugins.log");
    let discovered = rstxt_plugins::discover(&data_dir.join("plugins"), &plugins_log);
    let stats = state
        .service
        .lock()
        .map_err(|_| "service lock poisoned")?
        .as_ref()
        .map(|s| s.plugin_stats())
        .unwrap_or_default();
    let renderer_available = system_pdf_renderer_available();
    Ok(discovered
        .into_iter()
        .map(|d| {
            let saved = cfg.plugins.get(&d.manifest.id);
            let runtime = super::plugins::plugin_runtime(&d.dir);
            let id = d.manifest.id.clone();
            PluginOut {
                limits: d.manifest.limits.clone(),
                env_os: d.manifest.os.clone(),
                env_arch: d.manifest.arch.clone(),
                env_os_mismatch: d
                    .manifest
                    .os
                    .as_deref()
                    .is_some_and(|os| os != std::env::consts::OS),
                env_arch_mismatch: d
                    .manifest
                    .arch
                    .as_deref()
                    .is_some_and(|arch| arch != std::env::consts::ARCH),
                env_system_pdf_renderer_required: env_system_pdf_renderer_missing(
                    d.manifest.requires_system_pdf_renderer,
                    renderer_available,
                ),
                pending_reextract: cfg.plugins_pending_reextract.contains(&id),
                stats: stats.get(&id).copied().unwrap_or_default(),
                recent_errors: rstxt_plugins::manifest::recent_errors(&plugins_log, &id, 2),
                log_path: plugins_log.display().to_string(),
                id,
                version: d.manifest.version.clone(),
                protocol_version: d.manifest.protocol_version,
                extensions: d.manifest.claims.extensions.clone(),
                no_text_layer: d.manifest.claims.no_text_layer,
                options: d.manifest.options.clone(),
                enabled: saved.map(|s| s.enabled).unwrap_or(false),
                values: saved.map(|s| s.options.clone()).unwrap_or_default(),
                runtime,
            }
        })
        .collect())
}

/// One step the backend actually executed for a save (#304). `effect` is the
/// `Effect::as_str` wire name and `source` the `EffectSource::label` — ADR-0005
/// and ADR-0002 stay encoded as sources, never re-inferred by the UI.
#[derive(Debug, Clone, Serialize)]
pub struct ConsequenceStepOut {
    pub effect: String,
    pub source: String,
}

/// The ordered consequence plan `config_set` executed (#304). This is the one
/// plan the settings page reads its notice from; there is no second classifier
/// on the front-end.
#[derive(Debug, Clone, Serialize)]
pub struct ConsequencePlanOut {
    pub effects: Vec<ConsequenceStepOut>,
}

impl ConsequencePlanOut {
    fn from_plan(plan: &Consequences) -> Self {
        ConsequencePlanOut {
            effects: plan
                .steps()
                .iter()
                .map(|step| ConsequenceStepOut {
                    effect: step.effect.as_str().to_string(),
                    source: step.source.label().to_string(),
                })
                .collect(),
        }
    }
}

/// #250: turn the raw `config_set` payload into the config to persist.
///
/// `Config` has a container-level `#[serde(default)]`, so deserializing a
/// missing `local_index_roots` gives the same empty Vec as an explicit `[]`.
/// The in-place library list is the one field where those two states mean
/// opposite things (keep old vs. really clear), so presence is decided here —
/// on the raw JSON — before the typed `Config` exists. Every other field keeps
/// its existing serde semantics.
fn config_from_payload(payload: &serde_json::Value, old: &Config) -> Result<Config, String> {
    let mut cfg: Config = serde_json::from_value(payload.clone()).map_err(|e| e.to_string())?;
    match payload.get("local_index_roots") {
        // Explicit list — including `[]` from unchecking every toggle — wins.
        Some(value) => {
            cfg.local_index_roots =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        }
        // Field absent (older front-end, or a direct invoke): keep what is on
        // disk. Never `if is_empty() { old }` — that would also undo a real
        // clear.
        None => cfg.local_index_roots = old.local_index_roots.clone(),
    }
    // #319: same keep-vs-clear contract for plugin settings. An older front
    // end that omits plugins must not silently disable installed plugins.
    match payload.get("plugins") {
        Some(value) => {
            cfg.plugins = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        }
        None => cfg.plugins = old.plugins.clone(),
    }
    // #347: pending flags are server-owned. The settings form does not send
    // this field, and a direct invoke must not be able to inject or clear it.
    cfg.plugins_pending_reextract = old.plugins_pending_reextract.clone();
    Ok(cfg)
}

/// Save the config, and rebuild the service when a scan-relevant field
/// changed.
///
/// `async` on purpose (票 #55): the restart drops the old service and builds
/// a new one, and a `sync` command body runs on the UI thread (Tauri's
/// default `ExecutionContext::Blocking`), which is how saving a large root
/// used to freeze the window. Off the UI thread the same work is invisible to
/// the user; the invoke still resolves only after the restart completed, so a
/// failed start surfaces as the save error instead of a silently dead service.
#[tauri::command]
pub async fn config_set(
    app: AppHandle,
    state: State<'_, AppState>,
    cfg: serde_json::Value,
) -> Result<ConsequencePlanOut, String> {
    let old = config::load(&state.config_path).unwrap_or_default();
    let payload = cfg; // the wire name is `cfg`; keep it distinct from the typed value
    let cfg = config_from_payload(&payload, &old)?.with_pending_reextract(&old);
    // #255/#261: the consequence table — not this function — decides what a
    // save implies and in which order. `SaveConfig` is the boundary step: the
    // apply-then-save rows before it must fail *before* the new file is
    // written, everything after it runs on the durable config. `AppRestart`
    // belongs to `relocate_storage` and never appears on this command.
    let plan = ConfigTransition::classify(&old, &cfg, SaveCommand::ConfigSet);
    for step in plan.steps() {
        match step.effect {
            // 票 #115 / ADR-0005 §6: 热键改动立即重绑定（不重启）。先 apply 再
            // 落盘：非法 / 被占用的组合在这里就报错，由 hotkey::apply 回滚旧绑定。
            Effect::HotkeyRebind => crate::hotkey::apply(&app, &cfg.hotkey)?,
            // 票 #123: 右键菜单同 apply-then-save（Windows 写 / 删 HKCU 两棵键），
            // 失败直接返回、不落盘；切语言传的是新语言，MUIVerb 随之重写。
            Effect::ContextMenuSync => {
                crate::context_menu::apply(cfg.context_menu, cfg.language)?
            }
            Effect::SaveConfig => {
                config::save(&cfg, &state.config_path).map_err(|e| e.to_string())?
            }
            // 票 #159: language 是纯 UI 字段；落盘后就地重标托盘标题与菜单
            // （不重建托盘、不动刷新线程）。
            Effect::TrayRelabel => crate::tray::apply_language(&app, cfg.language),
            Effect::ServiceRestart => {
                let data_dir = state
                    .config_path
                    .parent()
                    .ok_or("config has no parent")?
                    .to_path_buf();
                let _restart = state.restart.lock().map_err(|_| "restart lock poisoned")?;
                // Take the old service out of the slot and drop it *outside*
                // that lock: shutdown joins the scan thread, and
                // `service_status` polls the same slot every 3s from the UI
                // thread. While the slot is empty the status command reports
                // idle rather than blocking.
                let old_service = state
                    .service
                    .lock()
                    .map_err(|_| "service lock poisoned")?
                    .take();
                drop(old_service);
                let replacement = start_service(&app, &cfg, &data_dir)?;
                let mut slot = state.service.lock().map_err(|_| "service lock poisoned")?;
                *slot = Some(replacement);
            }
            // 票 #99: the watcher toggle is not scan-relevant — flip it in
            // place so the change lands without paying a full service restart
            // (and without disturbing a running scan). Held under the restart
            // lock so a concurrent restart cannot interleave with the flip.
            Effect::WatcherFlip => {
                let _restart = state.restart.lock().map_err(|_| "restart lock poisoned")?;
                let mut slot = state.service.lock().map_err(|_| "service lock poisoned")?;
                if let Some(service) = slot.as_mut() {
                    service.set_watching(cfg.watch_enabled).map_err(|e| e.to_string())?;
                }
            }
            // #250: an in-place library switch is surfaced by the settings page
            // as "restart the app"; the IPC layer has nothing to execute.
            Effect::LocalIndexRestartPrompt => {}
            // Produced only by `SaveCommand::RelocateStorage` (ADR-0002).
            Effect::AppRestart => {}
        }
    }
    // #304: hand the exact plan we just executed back to the caller. The
    // settings page reads its saved notice from this, not from a local
    // re-classification of the form values.
    Ok(ConsequencePlanOut::from_plan(&plan))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
use crate::ipc::test_support::scratch;

    #[test]
    fn dto_maps_the_executed_consequence_plan() {
        // #304: the IPC result carries the ordered effects and their ADR
        // sources from the one rule table — the front-end must not re-derive
        // either from the form values.
        let old = Config::default();
        let new = Config {
            hotkey: "CommandOrControl+K".into(),
            language: config::Language::En,
            local_index_roots: vec![PathBuf::from("/data")],
            ..Default::default()
        };
        let plan = ConfigTransition::classify(&old, &new, SaveCommand::ConfigSet);
        let out = ConsequencePlanOut::from_plan(&plan);
        assert_eq!(
            out.effects.iter().map(|s| s.effect.as_str()).collect::<Vec<_>>(),
            vec![
                "hotkey_rebind",
                "context_menu",
                "save",
                "tray_relabel",
                "local_index_restart_prompt",
            ],
            "wire names and order come from the executed plan"
        );
        assert_eq!(out.effects[0].source, "ADR-0005 §6");
        assert_eq!(out.effects[1].source, "config diff");

        let relocate = ConfigTransition::classify(&old, &new, SaveCommand::RelocateStorage);
        let out = ConsequencePlanOut::from_plan(&relocate);
        assert_eq!(out.effects.len(), 1);
        assert_eq!(out.effects[0].effect, "app_restart");
        assert_eq!(out.effects[0].source, "ADR-0002");
    }

    #[test]
    fn scan_relevant_ignores_ui_only_fields() {
        let a = Config::default();
        let b = Config {
            theme: rstxt_service::config::Theme::Dark,
            language: rstxt_service::config::Language::En,
            hotkey: "Cmd+K".into(),
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "UI fields must not restart service"
        );

        let b = Config {
            include_roots: vec![PathBuf::from("/x")],
            ..b
        };
        assert!(
            !a.scan_relevant_eq(&b),
            "roots change must restart"
        );

        let b = Config {
            scan_interval: rstxt_service::config::ScanInterval::TwoHours,
            ..Default::default()
        };
        assert!(
            !a.scan_relevant_eq(&b),
            "interval change restarts scheduler"
        );
    }

    /// 票 #99: the watcher toggle must **not** ride the scan-relevant restart —
    /// `config_set` flips it in place via `Service::set_watching`; only then is
    /// the change near-instant and independent of a running scan.
    #[test]
    fn watch_toggle_is_not_scan_relevant() {
        let a = Config::default();
        let b = Config {
            watch_enabled: false,
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "the watcher toggle flips in place, not through a restart"
        );
    }

    /// 票 #123: 右键开关是纯 UI 偏好，切换不得触发服务重启（与 watch_enabled
    /// 一样被 scan_relevant 显式排除）。
    #[test]
    fn context_menu_toggle_is_not_scan_relevant() {
        let a = Config::default();
        let b = Config {
            context_menu: !a.context_menu,
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "context_menu must not restart the service"
        );
    }

    fn local_roots_config(tag: &str) -> (std::path::PathBuf, Config) {
        let path = scratch(tag).join("config.toml");
        let cfg = Config {
            include_roots: vec![
                PathBuf::from("/data/docs"),
                PathBuf::from("/data/private"),
            ],
            local_index_roots: vec![PathBuf::from("/data/private")],
            ..Default::default()
        };
        config::save(&cfg, &path).unwrap();
        (path, cfg)
    }

    #[test]
    fn normal_save_without_local_index_roots_keeps_the_old_list() {
        let (path, _old) = local_roots_config("cfg250-normal");
        let old = config::load(&path).unwrap();
        let mut payload = serde_json::to_value(&old).unwrap();
        payload
            .as_object_mut()
            .unwrap()
            .remove("local_index_roots");
        assert!(payload.get("local_index_roots").is_none());

        let next = config_from_payload(&payload, &old).unwrap();
        config::save(&next, &path).unwrap();
        assert_eq!(
            config::load(&path).unwrap().local_index_roots,
            vec![PathBuf::from("/data/private")],
            "a missing field must not clear the in-place library"
        );
    }

    #[test]
    fn save_before_relocate_with_explicit_empty_clears_the_old_list() {
        let (path, _old) = local_roots_config("cfg250-relocate");
        let old = config::load(&path).unwrap();
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["local_index_roots"] = serde_json::json!([]);

        let next = config_from_payload(&payload, &old).unwrap();
        config::save(&next, &path).unwrap();
        assert!(
            config::load(&path).unwrap().local_index_roots.is_empty(),
            "an explicit [] must really clear the list"
        );
    }

    #[test]
    fn explicit_local_index_roots_round_trip_the_same_list() {
        let (path, _old) = local_roots_config("cfg250-explicit");
        let old = config::load(&path).unwrap();
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["local_index_roots"] = serde_json::json!(["/data/docs", "/data/private"]);

        let next = config_from_payload(&payload, &old).unwrap();
        config::save(&next, &path).unwrap();
        assert_eq!(
            config::load(&path).unwrap().local_index_roots,
            vec![PathBuf::from("/data/docs"), PathBuf::from("/data/private")]
        );
    }

    #[test]
    fn plugin_settings_keep_when_absent_and_clear_when_explicit_empty() {
        let path = scratch("cfg319-plugins").join("config.toml");
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "plugins": {"ocr": {"enabled": true, "lang": "chi_sim"}}
        }))
        .unwrap();
        config::save(&cfg, &path).unwrap();
        let old = config::load(&path).unwrap();
        assert!(old.plugins["ocr"].enabled);
        assert_eq!(old.plugins["ocr"].options["lang"], "chi_sim");

        // Older front-end omits plugins → keep what is on disk.
        let mut payload = serde_json::to_value(&old).unwrap();
        payload.as_object_mut().unwrap().remove("plugins");
        let kept = config_from_payload(&payload, &old).unwrap();
        assert_eq!(kept.plugins, old.plugins);

        // Explicit empty object → a real clear.
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["plugins"] = serde_json::json!({});
        let cleared = config_from_payload(&payload, &old).unwrap();
        assert!(cleared.plugins.is_empty());

        // Flat option keys round-trip through the wire payload.
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["plugins"] = serde_json::json!({
            "ocr": {"enabled": false, "lang": "eng"}
        });
        let edited = config_from_payload(&payload, &old).unwrap();
        assert!(!edited.plugins["ocr"].enabled);
        assert_eq!(edited.plugins["ocr"].options["lang"], "eng");
    }

    /// #347: the settings form cannot inject or clear pending flags; only
    /// `config_set`'s transition rule (against the on-disk baseline) can.
    #[test]
    fn pending_reextract_is_server_owned_on_config_from_payload() {
        let mut old = Config::default();
        old.plugins_pending_reextract.insert("ocr".into());
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["plugins_pending_reextract"] = serde_json::json!(["forged"]);
        let kept = config_from_payload(&payload, &old).unwrap();
        assert_eq!(kept.plugins_pending_reextract, old.plugins_pending_reextract);

        let mut next = config_from_payload(&payload, &old).unwrap();
        next.plugins.insert(
            "ocr".into(),
            rstxt_service::config::PluginConfig {
                enabled: true,
                ..Default::default()
            },
        );
        let saved = next.with_pending_reextract(&old);
        assert!(saved.plugins_pending_reextract.contains("ocr"));
        assert!(!saved.plugins_pending_reextract.contains("forged"));
    }

    #[test]
    fn local_index_roots_stays_out_of_scan_relevant() {
        let a = Config::default();
        let b = Config {
            local_index_roots: vec![PathBuf::from("/private")],
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "#250: switching libraries needs an explicit restart, not a silent service swap"
        );
    }

    /// #329 review fix: the renderer hint needs both the manifest declaration
    /// and an unsatisfied host environment, just like os/arch mismatches.
    #[test]
    fn env_system_pdf_renderer_missing_requires_manifest_and_host() {
        assert!(!env_system_pdf_renderer_missing(false, false));
        assert!(!env_system_pdf_renderer_missing(false, true));
        assert!(
            !env_system_pdf_renderer_missing(true, true),
            "a host with a system renderer must not show the missing-dependency hint"
        );
        assert!(env_system_pdf_renderer_missing(true, false));
    }

    #[test]
    fn system_pdf_renderer_probe_only_counts_executable_cli_renderers() {
        let dir = scratch("cfg329-renderer");
        let name = format!("pdftoppm{}", std::env::consts::EXE_SUFFIX);
        let exe = dir.join(&name);
        let dirs = vec![dir.clone()];
        assert!(!executable_in_dirs(&name, &dirs));

        std::fs::write(&exe, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(
                !executable_in_dirs(&name, &dirs),
                "a non-executable file is not a renderer"
            );
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(executable_in_dirs(&name, &dirs));
        assert!(!executable_in_dirs(
            &format!("mutool{}", std::env::consts::EXE_SUFFIX),
            &dirs
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}