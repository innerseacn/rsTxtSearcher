//! 窗口生命周期骨架 —— 「关窗 = 隐藏到托盘」在票 #114 实现（ADR-0005 决策 5）。
//!
//! 骨架期 `hide_instead_of_close` 只被单测引用；#114 接线后移除本模块的
//! `allow(dead_code)`。本票不挂窗口事件钩子。
#![allow(dead_code)] // 骨架期：真实接线在后续票，接线后删除本行

use tauri::AppHandle;

/// 关窗动作的产品语义：隐藏而非退出（退出只从托盘菜单发生）。
pub fn hide_instead_of_close() -> bool {
    true
}

/// 占位：票 #114 在这里挂 `WindowEvent::CloseRequested` 钩子。
pub fn setup(_app: &AppHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_hides_instead_of_quitting() {
        assert!(hide_instead_of_close());
    }
}
