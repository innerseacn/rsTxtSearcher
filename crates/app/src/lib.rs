mod autostart;
mod context_menu;
mod hotkey;
mod ipc;
// `launch` is compiled on every platform: `parse_argv` is the shared funnel for
// cold-start argv, single-instance forwarding, and Windows `rstxt://` deep-link
// tokens (#121). The macOS-only `handle_urls`/`handle_url` path has no caller on
// Windows/Linux, so those helpers remain dead code there — keep the module-level
// allow. (ADR-0006's "deferred capability" wording is historical; see its 后续状态.)
#[allow(dead_code)]
mod launch;
mod relocate;
#[cfg(windows)]
mod shell_integration;
mod tray;
mod window;

/// App entry: wires plugins, service state, and the IPC surface.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri::Manager;

    let app = tauri::Builder::default()
        // Single-instance must be the first plugin (ADR-0005 决策 4). A second
        // start hands its argv to the running instance and exits there; the
        // request reaches the frontend through `launch::forward_args` (票 #116).
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            launch::forward_args(app, argv);
        }))
        // No shortcuts are registered here — #115 owns the real binding.
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // Launch-at-login is only read/written by #115; init writes nothing.
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            ipc::setup_state(&handle)
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            tray::setup(&handle);
            hotkey::setup(&handle)
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            autostart::setup(&handle)
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            // #123: 启动时按当前 config 应用一次右键菜单（写 HKCU，失败只记日志、
            // 不阻断启动）；设置页保存时由 config_set 再按 apply-then-save 重应用。
            context_menu::setup(&handle);
            launch::setup(&handle);
            // #121: Windows 原生 `rstxt://` 协议只在 release 构建注册，dev 版不写
            // 注册表。不用 `tauri::is_dev()` —— 本 crate 没有 `custom-protocol`
            // feature，它恒为 true。注册失败只记日志，不阻断启动。
            #[cfg(windows)]
            {
                if !cfg!(debug_assertions) {
                    if let Err(e) = shell_integration::register_protocol() {
                        eprintln!("rstxt:// registration failed: {e}");
                    }
                }
            }
            // #122: 开机自启由 Run 值以 `--autostart` 拉起，登录后静默启动 ——
            // 主窗口隐藏进托盘，托盘 / 热键 / 扫描照常（用户点托盘或按热键经
            // window::focus 唤出）。手动启动（argv 无此 flag）窗口照常显示。
            // 放在 window::setup 之前：窗口此时已创建，先隐藏再挂关窗钩子。
            // `"main"` 与 window.rs 的 MAIN_WINDOW 一致（标签未在配置里改写）。
            if std::env::args().any(|arg| arg == "--autostart") {
                if let Some(window) = handle.get_webview_window("main") {
                    let _ = window.hide();
                }
            }
            window::setup(&handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipc::system::ping,
            ipc::search::search,
            ipc::search::explain,
            ipc::preview::preview,
            ipc::preview::preview_table,
            ipc::preview::preview_hint,
            ipc::settings::config_get,
            ipc::settings::config_set,
            ipc::settings::plugin_list,
            ipc::plugins::plugin_bootstrap,
            ipc::plugins::plugin_import_offline,
            ipc::plugins::plugin_reextract_old,
            ipc::plugins::plugin_uninstall,
            ipc::system::hotkey_check,
            ipc::system::autostart_get,
            ipc::system::autostart_set,
            ipc::system::platform,
            ipc::system::arch,
            ipc::system::service_status,
            ipc::coverage::unindexed_summary,
            ipc::coverage::unindexed_files,
            ipc::coverage::scan_now,
            ipc::coverage::cancel_scan,
            ipc::coverage::unlock_file,
            ipc::coverage::reparse_group,
            ipc::storage::data_dir,
            ipc::storage::export_csv,
            ipc::storage::pointer_status,
            ipc::storage::clear_pointer_previous,
            ipc::storage::relocate_storage,
            ipc::system::restart_app,
            ipc::system::pending_launch
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|_app, event| match event {
        // macOS 把 `rstxt://` URL 当 Apple Event 送来（冷启动与已运行都走这里）。
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
        tauri::RunEvent::Opened { urls } => launch::handle_urls(_app, &urls),
        _ => {}
    });
}