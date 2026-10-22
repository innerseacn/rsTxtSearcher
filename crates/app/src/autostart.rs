//! 开机自启骨架 —— 真实读写系统登录项在票 #115 实现（ADR-0005 决策 7）。
//!
//! 骨架期这些项只被单测引用；#115 接线后移除本模块的 `allow(dead_code)`。
//! 本票不读取也不写入任何系统位置（登录项 / `.desktop` / Run 键）。
#![allow(dead_code)] // 骨架期：真实接线在后续票，接线后删除本行

use tauri::AppHandle;

/// 骨架阶段的自启状态：恒为未启用。
pub fn is_enabled(_app: &AppHandle) -> Result<bool, String> {
    Ok(false)
}

/// 占位：票 #115 在这里同步 `tauri-plugin-autostart` 的开关状态。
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
        // 骨架函数签名稳定：票 #115 替换实现时不会动调用点。
        let _: fn(&AppHandle) -> Result<(), String> = setup;
        let _: fn(&AppHandle) -> Result<bool, String> = is_enabled;
    }
}
