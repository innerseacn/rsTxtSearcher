//! 全局热键骨架 —— 真实注册在票 #115 实现（ADR-0005 决策 6）。
//!
//! 骨架期 `DEFAULT_HOTKEY` 只被单测引用；#115 接线后移除本模块的
//! `allow(dead_code)`。本票不注册任何键。
#![allow(dead_code)] // 骨架期：真实接线在后续票，接线后删除本行

use tauri::AppHandle;

/// 默认热键，使用 Tauri `global-shortcut` 的 accelerator 串语法；设置页可改。
pub const DEFAULT_HOTKEY: &str = "CommandOrControl+Shift+Space";

/// 占位：票 #115 在这里注册全局热键并接 `Config.hotkey`。
pub fn setup(_app: &AppHandle) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hotkey_is_the_adr_accelerator() {
        assert_eq!(DEFAULT_HOTKEY, "CommandOrControl+Shift+Space");
        assert!(DEFAULT_HOTKEY.contains("CommandOrControl"));
        assert!(DEFAULT_HOTKEY.contains("Shift"));
        assert!(DEFAULT_HOTKEY.ends_with("Space"));
    }
}
