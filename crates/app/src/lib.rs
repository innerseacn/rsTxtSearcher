mod autostart;
mod hotkey;
mod ipc;
mod launch;
mod relocate;
mod tray;
mod window;

/// App entry: wires plugins, service state, and the IPC surface.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Single-instance must be the first plugin (ADR-0005 决策 4). The
        // callback is intentionally empty: forwarding to the running instance
        // is ticket #116's job.
        .plugin(tauri_plugin_single_instance::init(|_app, _argv, _cwd| {}))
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
            launch::handle(&handle, launch::LaunchRequest::empty());
            window::setup(&handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipc::ping,
            ipc::search,
            ipc::snippet,
            ipc::preview,
            ipc::preview_table,
            ipc::config_get,
            ipc::config_set,
            ipc::autostart_get,
            ipc::autostart_set,
            ipc::service_status,
            ipc::failed_files,
            ipc::unsupported_exts,
            ipc::unsupported_files,
            ipc::scan_now,
            ipc::data_dir,
            ipc::pointer_status,
            ipc::clear_pointer_previous,
            ipc::relocate_storage,
            ipc::restart_app
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
