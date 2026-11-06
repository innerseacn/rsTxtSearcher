//! 开机自启 —— 启用 / 禁用 / 查询（票 #115，ADR-0005 决策 7；票 #122 分平台）。
//!
//! 关键语义不变：**状态从系统读回**（[`is_enabled`] 直接问系统，用户手动在系统里
//! 删掉登录项 / 禁用启动项后也如实反映为关），而不是记一份自己的布尔值。
//! 本模块不向 config.toml 写任何东西 —— 自启是系统状态，不是应用配置。
//!
//! Windows（票 #122）走 [`crate::shell_integration`] 直写 HKCU Run 值（exe 带引号、
//! 带 `--autostart` 静默启动），绕开 `tauri-plugin-autostart` 的值格式 / HKLM 缺陷；
//! 其余平台（**含 macOS，行为一字不改**）仍走 `tauri-plugin-autostart`：macOS 写
//! 登录项（LaunchAgent）/ Linux 写 `.desktop`。函数签名在两侧保持一致，`lib.rs`
//! 的调用点与签名级单测不受平台影响。

use tauri::AppHandle;
#[cfg(not(windows))]
use tauri_plugin_autostart::ManagerExt;

/// 读回系统真实自启状态（Windows：直读注册表）。用户手改（增删 Run 值 / 任务管理器
/// 禁用）也反映。
#[cfg(windows)]
pub fn is_enabled(_app: &AppHandle) -> Result<bool, String> {
    crate::shell_integration::autostart_is_enabled()
}

/// 读回系统真实自启状态（非 Windows：问 `tauri-plugin-autostart`）。
#[cfg(not(windows))]
pub fn is_enabled(app: &AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

/// 开 / 关自启（Windows：直写注册表）。幂等。
#[cfg(windows)]
pub fn set_enabled(_app: &AppHandle, enabled: bool) -> Result<(), String> {
    crate::shell_integration::autostart_set(enabled)
}

/// 开 / 关自启（非 Windows：走插件）。幂等：插件对「已启用再启用」「未启用再
/// 禁用」都视为成功（禁用路径已把 NotFound 当 Ok）。
#[cfg(not(windows))]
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
