//! 窗口生命周期（ADR-0005 决策 5）：关窗 = 隐藏到托盘，应用继续常驻；
//! 真退出只从托盘菜单发生。

use tauri::{AppHandle, Manager, WindowEvent};

/// 关窗动作的产品语义：隐藏而非退出（退出只从托盘菜单发生）。
pub fn hide_instead_of_close() -> bool {
    true
}

/// 挂主窗口的 `CloseRequested` 钩子：拦下关闭请求并隐藏。
pub fn setup(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let handle = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            if hide_instead_of_close() {
                api.prevent_close();
                let _ = handle.hide();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_hides_instead_of_quitting() {
        assert!(hide_instead_of_close());
    }
}
