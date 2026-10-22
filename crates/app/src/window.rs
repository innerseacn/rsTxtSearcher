//! 窗口生命周期（ADR-0005 决策 5）：关窗 = 隐藏到托盘，应用继续常驻；
//! 真退出只从托盘菜单发生。

use tauri::{AppHandle, Manager, WindowEvent};

/// 主窗口 label（Tauri 默认 label；`tauri.conf.json` 未改写）。
const MAIN_WINDOW: &str = "main";

/// 关窗动作的产品语义：隐藏而非退出（退出只从托盘菜单发生）。
pub fn hide_instead_of_close() -> bool {
    true
}

/// 把主窗口唤到前台（命令行 / URL scheme / 单实例转发共用的一条唤起路径，
/// 票 #116）。隐藏到托盘后也要能唤回来。
pub fn focus(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 挂主窗口的 `CloseRequested` 钩子：拦下关闭请求并隐藏。
pub fn setup(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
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
