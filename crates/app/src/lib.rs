mod ipc;
mod relocate;

/// App entry: wires plugins, service state, and the IPC surface.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            ipc::setup_state(&app.handle().clone())
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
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
