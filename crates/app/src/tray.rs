//! Tray icon (ADR-0005 决策 5)：常驻菜单栏，标题文字即索引状态。
//!
//! 状态源与 `ipc::service_status` 相同（`AppState.service`），托盘线程按固定
//! 间隔读取并刷新标题；菜单项提供打开窗口 / 暂停扫描 / 立即扫描 / 退出应用。
//! 「暂停扫描」复用 service 的 watcher 开关（票 #99 的 `set_watching`）——不
//! 改动 `ipc.rs` 或 `crates/service` 的 API。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rstxt_service::config;
use rstxt_service::service::{Service, ServiceStatus};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Wry};

use crate::ipc::AppState;

/// 状态刷新间隔：扫描开始/结束在 1s 内反映到菜单栏，代价只是读一次内存状态。
const REFRESH: Duration = Duration::from_secs(1);

/// 托盘菜单里表达的扫描状态短词（ADR-0005 决策 5：不用多套模板图）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Indexing,
    Done,
    /// 待处理文件数（失败 / 不支持格式）。
    Pending(u64),
}

impl Status {
    /// macOS 菜单栏标题长度受限，状态一律短词。
    pub fn label(self) -> String {
        match self {
            Status::Idle => "空闲".into(),
            Status::Indexing => "索引中".into(),
            Status::Done => "已完成".into(),
            Status::Pending(n) => format!("待处理 {n}"),
        }
    }
}

/// 状态映射（纯函数）：扫描中优先；有失败待处理其次；其余按是否配置了根目录
/// 区分「空闲」与「已完成」。`failed_total` 只走 `files_failed` 口径
/// （`files_unsupported` 是独立的覆盖账本，不计入）。
pub fn status_for(service: Option<&ServiceStatus>, failed_total: u64) -> Status {
    match service {
        Some(ServiceStatus::Scanning(_)) => Status::Indexing,
        _ if failed_total > 0 => Status::Pending(failed_total),
        Some(ServiceStatus::Idle) | None => Status::Idle,
        Some(ServiceStatus::Watching) | Some(ServiceStatus::WatchingOff) => Status::Done,
    }
}

/// 从运行中的 service 取状态与失败数；槽为空（重启中 / 尚未启动）按空闲处理。
fn current_title(app: &AppHandle) -> String {
    let title = match app.try_state::<AppState>() {
        Some(state) => match state.service.lock() {
            Ok(slot) => {
                let failed = slot
                    .as_ref()
                    .and_then(|s| s.failed_count().ok())
                    .unwrap_or(0) as u64;
                status_for(slot.as_ref().map(Service::status).as_ref(), failed)
            }
            Err(_) => Status::Idle,
        },
        None => Status::Idle,
    };
    title.label()
}

fn pause_label(paused: bool) -> &'static str {
    if paused {
        "恢复扫描"
    } else {
        "暂停扫描"
    }
}

/// 设置页可能已经关掉 watcher（票 #99）：托盘菜单必须读回同一事实，
/// 否则第一次点击会「暂停」一个已经暂停的 watcher。
fn initial_paused(app: &AppHandle) -> bool {
    app.try_state::<AppState>()
        .and_then(|state| config::load(&state.config_path).ok())
        .map(|cfg| !cfg.watch_enabled)
        .unwrap_or(false)
}

/// 复用 `Service::set_watching` 切换实时索引；成功后才翻转本地标志。
fn set_paused(app: &AppHandle, paused: &AtomicBool, pause_item: &MenuItem<Wry>) {
    let next = !paused.load(Ordering::SeqCst);
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let mut slot = match state.service.lock() {
        Ok(slot) => slot,
        Err(_) => return,
    };
    let Some(service) = slot.as_mut() else {
        return;
    };
    if service.set_watching(!next).is_ok() {
        paused.store(next, Ordering::SeqCst);
        let _ = pause_item.set_text(pause_label(next));
    }
}

fn open_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn scan_now(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        if let Ok(slot) = state.service.lock() {
            if let Some(service) = slot.as_ref() {
                let _ = service.scan_now();
            }
        }
    }
}

/// 创建托盘图标与菜单，并启动状态刷新线程。构建失败只记日志，不影响应用启动。
pub fn setup(app: &AppHandle) {
    let paused = Arc::new(AtomicBool::new(initial_paused(app)));
    let pause_text = pause_label(paused.load(Ordering::SeqCst));

    let open = match MenuItem::with_id(app, "tray.open", "打开窗口", true, None::<&str>) {
        Ok(item) => item,
        Err(e) => {
            eprintln!("tray: open item failed: {e}");
            return;
        }
    };
    let pause = match MenuItem::with_id(app, "tray.pause", pause_text, true, None::<&str>) {
        Ok(item) => item,
        Err(e) => {
            eprintln!("tray: pause item failed: {e}");
            return;
        }
    };
    let scan = match MenuItem::with_id(app, "tray.scan", "立即扫描", true, None::<&str>) {
        Ok(item) => item,
        Err(e) => {
            eprintln!("tray: scan item failed: {e}");
            return;
        }
    };
    let quit = match MenuItem::with_id(app, "tray.quit", "退出应用", true, None::<&str>) {
        Ok(item) => item,
        Err(e) => {
            eprintln!("tray: quit item failed: {e}");
            return;
        }
    };
    let separator = match PredefinedMenuItem::separator(app) {
        Ok(item) => item,
        Err(e) => {
            eprintln!("tray: separator failed: {e}");
            return;
        }
    };
    let menu = match Menu::with_items(app, &[&open, &pause, &scan, &separator, &quit]) {
        Ok(menu) => menu,
        Err(e) => {
            eprintln!("tray: menu failed: {e}");
            return;
        }
    };

    let handler_pause = pause.clone();
    let handler_paused = paused.clone();
    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .tooltip("rsTxtSearcher")
        .title(current_title(app))
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "tray.open" => open_window(app),
            "tray.pause" => set_paused(app, &handler_paused, &handler_pause),
            "tray.scan" => scan_now(app),
            "tray.quit" => app.exit(0),
            _ => {}
        });
    // 复用应用图标（icon.png）；tray-icon 在 macOS 上按菜单栏高度缩放。
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let tray = match builder.build(app) {
        Ok(tray) => tray,
        Err(e) => {
            eprintln!("tray: build failed: {e}");
            return;
        }
    };

    // 状态刷新：只读 AppState，不阻塞 UI 线程。
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("rstxt-tray-status".into())
        .spawn(move || {
            let mut last = String::new();
            loop {
                let title = current_title(&handle);
                if title != last {
                    // macOS shows the menu-bar title; Windows has no tray title,
                    // so the tooltip carries the same status there.
                    let _ = tray.set_title(Some(&title));
                    let _ = tray.set_tooltip(Some(title.as_str()));
                    last = title;
                }
                std::thread::sleep(REFRESH);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanning() -> ServiceStatus {
        ServiceStatus::Scanning(Default::default())
    }

    #[test]
    fn status_labels_stay_short() {
        assert_eq!(Status::Idle.label(), "空闲");
        assert_eq!(Status::Indexing.label(), "索引中");
        assert_eq!(Status::Done.label(), "已完成");
        assert_eq!(Status::Pending(3).label(), "待处理 3");
        for status in [
            Status::Idle,
            Status::Indexing,
            Status::Done,
            Status::Pending(12_345),
        ] {
            assert!(status.label().chars().count() <= 10);
        }
    }

    #[test]
    fn mapping_covers_every_status_branch() {
        // 扫描中压过失败数：标题反映「正在做什么」。
        assert_eq!(status_for(Some(&scanning()), 0), Status::Indexing);
        assert_eq!(status_for(Some(&scanning()), 9), Status::Indexing);
        // 无根目录 = 空闲（即使有历史失败，先报待处理）。
        assert_eq!(status_for(Some(&ServiceStatus::Idle), 0), Status::Idle);
        assert_eq!(status_for(None, 0), Status::Idle);
        // 一轮扫描完成后的两种 watcher 状态都算已完成。
        assert_eq!(status_for(Some(&ServiceStatus::Watching), 0), Status::Done);
        assert_eq!(
            status_for(Some(&ServiceStatus::WatchingOff), 0),
            Status::Done
        );
        // 有失败待处理时优先提示数量（files_failed 口径）。
        assert_eq!(
            status_for(Some(&ServiceStatus::Watching), 2),
            Status::Pending(2)
        );
        assert_eq!(
            status_for(Some(&ServiceStatus::WatchingOff), 7),
            Status::Pending(7)
        );
        assert_eq!(
            status_for(Some(&ServiceStatus::Idle), 1),
            Status::Pending(1)
        );
    }

    #[test]
    fn pause_menu_label_toggles() {
        assert_eq!(pause_label(false), "暂停扫描");
        assert_eq!(pause_label(true), "恢复扫描");
    }
}
