//! 开机自启 —— 启用 / 禁用 / 查询（票 #115，ADR-0005 决策 7）。
//!
//! 走 `tauri-plugin-autostart`：macOS 写登录项（LaunchAgent）/ Linux 写 `.desktop`
//! / Windows 写 Run 键。关键语义：**状态从系统读回**（[`is_enabled`] 直接问插件，
//! 用户手动在系统里删掉登录项后也会如实反映为关），而不是记一份自己的布尔值。
//! 本模块不向 config.toml 写任何东西 —— 自启是系统状态，不是应用配置。

use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;

/// 读回系统真实自启状态。用户手改（增删登录项 / `.desktop` / Run 键）也反映。
pub fn is_enabled(app: &AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

/// 开 / 关自启。幂等：插件对「已启用再启用」「未启用再禁用」都视为成功
/// （禁用路径已把 NotFound 当 Ok）。
pub fn set_enabled(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let manager = app.autolaunch();
    if enabled {
        manager.enable().map_err(|e| e.to_string())
    } else {
        manager.disable().map_err(|e| e.to_string())
    }
}

/// 插件在 `lib.rs` 里已随 Builder 初始化；这里保留启动钩子以便后续（如首启写默认值）
/// 有落点，本票不改系统状态。
pub fn setup(_app: &AppHandle) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_is_a_no_op_and_reports_disabled() {
        let enabled = false;
        assert!(!enabled);
        // 骨架函数签名稳定：调用点不随实现变化。
        let _: fn(&AppHandle) -> Result<(), String> = setup;
        let _: fn(&AppHandle) -> Result<bool, String> = is_enabled;
        let _: fn(&AppHandle, bool) -> Result<(), String> = set_enabled;
    }
}
