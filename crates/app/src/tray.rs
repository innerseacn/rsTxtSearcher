//! Tray icon (ADR-0005 决策 5)：常驻菜单栏，标题文字即索引状态。
//!
//! 状态源与 `ipc::service_status` 相同（`AppState.service`），托盘线程按固定
//! 间隔读取并刷新标题；菜单项提供打开窗口 / 暂停扫描 / 立即扫描 / 退出应用。
//! 「暂停扫描」复用 service 的 watcher 开关（票 #99 的 `set_watching`）——不
//! 改动 `ipc.rs` 或 `crates/service` 的 API。
//! 票 #159：标题状态词与菜单文案跟随 `config.language`（zh/en），设置页保存
//! 后由 `ipc::config_set` 调 `apply_language` 就地重标，不重建托盘。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rstxt_service::config::{self, Language};
use rstxt_service::service::{Service, ServiceStatus};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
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
    /// macOS 菜单栏标题长度受限，状态一律短词。zh 保留既有四词；en 词根对齐
    /// 前端 `i18n.ts` 的 `stateIdle` / `stateScanning`（票 #159，不新造第三套说法）。
    pub fn label(self, lang: Language) -> String {
        match (lang, self) {
            (Language::Zh, Status::Idle) => "空闲".into(),
            (Language::Zh, Status::Indexing) => "索引中".into(),
            (Language::Zh, Status::Done) => "已完成".into(),
            (Language::Zh, Status::Pending(n)) => format!("待处理 {n}"),
            (Language::En, Status::Idle) => "Idle".into(),
            (Language::En, Status::Indexing) => "Indexing".into(),
            (Language::En, Status::Done) => "Done".into(),
            (Language::En, Status::Pending(n)) => format!("Pending {n}"),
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

/// 当前界面语言：设置页把 `language` 落盘到 config.toml，这里按 `AppState`
/// 记录的 config_path 读回（与 `initial_paused` 同源）。读取失败按默认中文。
fn read_lang(app: &AppHandle) -> Language {
    app.try_state::<AppState>()
        .and_then(|state| config::load(&state.config_path).ok())
        .map(|cfg| cfg.language)
        .unwrap_or_default()
}

/// 从运行中的 service 取状态与失败数；槽为空（重启中 / 尚未启动）按空闲处理。
fn current_title(app: &AppHandle, lang: Language) -> String {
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
    title.label(lang)
}

/// 「暂停/恢复扫描」菜单项文案（票 #159：按语言取值）。
fn pause_label(lang: Language, paused: bool) -> &'static str {
    match (lang, paused) {
        (Language::Zh, false) => "暂停扫描",
        (Language::Zh, true) => "恢复扫描",
        (Language::En, false) => "Pause Scanning",
        (Language::En, true) => "Resume Scanning",
    }
}

/// 三个静态菜单项文案（「暂停」随 paused 动态，走 `pause_label`）。托盘是 Rust
/// 侧硬编码文案，前端 `i18n.ts` 未覆盖这几项；en 词根对齐其 `scanNowBtn`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MenuLabels {
    open: &'static str,
    scan: &'static str,
    quit: &'static str,
}

fn menu_labels(lang: Language) -> MenuLabels {
    match lang {
        Language::Zh => MenuLabels {
            open: "打开窗口",
            scan: "立即扫描",
            quit: "退出应用",
        },
        Language::En => MenuLabels {
            open: "Open Window",
            scan: "Scan Now",
            quit: "Quit",
        },
    }
}

/// 就地重标需要的托盘句柄（票 #159）。`config_set` 保存语言后调用
/// `apply_language`；菜单项与 tray 都是资源句柄，clone 只是复制 Arc。
struct TrayState {
    open: MenuItem<Wry>,
    pause: MenuItem<Wry>,
    scan: MenuItem<Wry>,
    quit: MenuItem<Wry>,
    paused: Arc<AtomicBool>,
    tray: TrayIcon<Wry>,
}

/// 设置页切语言后立即重标标题与四个菜单项（票 #159）：照 `set_paused` 的
/// `set_text` 做法就地改文案，不重建托盘、不重启刷新线程。刷新线程每 1s 用
/// `read_lang` 读回同一份 config，所以下一个周期内不会闪回旧语言。
pub fn apply_language(app: &AppHandle, lang: Language) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let labels = menu_labels(lang);
    let _ = state.open.set_text(labels.open);
    let _ = state
        .pause
        .set_text(pause_label(lang, state.paused.load(Ordering::SeqCst)));
    let _ = state.scan.set_text(labels.scan);
    let _ = state.quit.set_text(labels.quit);
    let title = current_title(app, lang);
    let _ = state.tray.set_title(Some(&title));
    let _ = state.tray.set_tooltip(Some(title.as_str()));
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
        let _ = pause_item.set_text(pause_label(read_lang(app), next));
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
    let lang = read_lang(app);
    let paused = Arc::new(AtomicBool::new(initial_paused(app)));
    let pause_text = pause_label(lang, paused.load(Ordering::SeqCst));
    let labels = menu_labels(lang);

    let open = match MenuItem::with_id(app, "tray.open", labels.open, true, None::<&str>) {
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
    let scan = match MenuItem::with_id(app, "tray.scan", labels.scan, true, None::<&str>) {
        Ok(item) => item,
        Err(e) => {
            eprintln!("tray: scan item failed: {e}");
            return;
        }
    };
    let quit = match MenuItem::with_id(app, "tray.quit", labels.quit, true, None::<&str>) {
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
        .title(current_title(app, lang))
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

    app.manage(TrayState {
        open: open.clone(),
        pause: pause.clone(),
        scan: scan.clone(),
        quit: quit.clone(),
        paused: paused.clone(),
        tray: tray.clone(),
    });

    // 状态刷新：只读 AppState，不阻塞 UI 线程。每轮读回当前语言，切语言后
    // 下一个周期内标题就跟着变（票 #159）。
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("rstxt-tray-status".into())
        .spawn(move || {
            let mut last = String::new();
            loop {
                let lang = read_lang(&handle);
                let title = current_title(&handle, lang);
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
    fn status_labels_are_localized_and_stay_short() {
        // zh 保持既有四词；en 词根对齐前端 i18n（票 #159）。
        assert_eq!(Status::Idle.label(Language::Zh), "空闲");
        assert_eq!(Status::Indexing.label(Language::Zh), "索引中");
        assert_eq!(Status::Done.label(Language::Zh), "已完成");
        assert_eq!(Status::Pending(3).label(Language::Zh), "待处理 3");
        assert_eq!(Status::Idle.label(Language::En), "Idle");
        assert_eq!(Status::Indexing.label(Language::En), "Indexing");
        assert_eq!(Status::Done.label(Language::En), "Done");
        assert_eq!(Status::Pending(3).label(Language::En), "Pending 3");
        // macOS 菜单栏短词预算随语言参数化：中文沿用既有 ≤10；英文词根更长
        // （"Pending 12345" = 13 字符），放宽到 ≤16。
        for (lang, budget) in [(Language::Zh, 10), (Language::En, 16)] {
            for status in [
                Status::Idle,
                Status::Indexing,
                Status::Done,
                Status::Pending(12_345),
            ] {
                let label = status.label(lang);
                assert!(!label.is_empty(), "empty label for {status:?}/{lang:?}");
                assert!(
                    label.chars().count() <= budget,
                    "{status:?}/{lang:?} label {label:?} exceeds {budget}"
                );
            }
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
    fn pause_menu_label_toggles_in_both_languages() {
        assert_eq!(pause_label(Language::Zh, false), "暂停扫描");
        assert_eq!(pause_label(Language::Zh, true), "恢复扫描");
        assert_eq!(pause_label(Language::En, false), "Pause Scanning");
        assert_eq!(pause_label(Language::En, true), "Resume Scanning");
    }

    #[test]
    fn static_menu_labels_follow_language() {
        let zh = menu_labels(Language::Zh);
        assert_eq!(zh.open, "打开窗口");
        assert_eq!(zh.scan, "立即扫描");
        assert_eq!(zh.quit, "退出应用");
        let en = menu_labels(Language::En);
        assert_eq!(en.open, "Open Window");
        assert_eq!(en.scan, "Scan Now");
        assert_eq!(en.quit, "Quit");
        assert_ne!(zh, en);
    }
}
