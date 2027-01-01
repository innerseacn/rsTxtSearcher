//! Tray icon (ADR-0005 决策 5)：常驻菜单栏，索引状态经悬停 tooltip 表达。
//!
//! 状态源与 `ipc::service_status` 相同（`AppState.service`），托盘线程按固定
//! 间隔读取并刷新 tooltip；菜单栏不再显示标题文字。菜单项提供打开窗口 /
//! 暂停扫描 / 立即扫描 / 退出应用。
//! 「暂停扫描」复用 service 的 watcher 开关（票 #99 的 `set_watching`）——不
//! 改动 `ipc` 模块或 `crates/service` 的 API。
//! 票 #159：tooltip 状态词与菜单文案跟随 `config.language`（zh/en）。`setup` 启动
//! 时读一次 config，之后语言只走 `TrayState.lang` 内存槽；设置页保存后由
//! `ipc::settings::config_set` 调 `apply_language` 就地重标，不重建托盘、不动刷新线程。

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rstxt_service::config::{self, Language};
use rstxt_service::service::{Service, ServiceStatus};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Manager, Wry};

use crate::ipc::AppState;

/// 状态刷新间隔：扫描开始/结束在 1s 内反映到菜单栏，代价只是读一次内存状态
/// （`AppState.service` 与 `TrayState.lang`），不读盘、不解析 TOML。
const REFRESH: Duration = Duration::from_secs(1);

/// macOS 菜单栏模板图的 2x 原始 RGBA 像素（36x36，纯黑前景 + 透明底），由
/// `scripts/generate-tray-template.py` 从应用图标轮廓生成。直接嵌 RGBA 而非解码
/// PNG，避免启用未 vendor 的 `image` crate（离线构建）。
#[cfg(target_os = "macos")]
const TRAY_TEMPLATE_2X: &[u8] = include_bytes!("../icons/tray-template@2x.rgba");
#[cfg(target_os = "macos")]
const TRAY_TEMPLATE_SIZE: u32 = 36;

/// 悬停 tooltip 里表达的扫描状态短词（ADR-0005 决策 5：不用多套模板图）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Indexing,
    Done,
    /// 待处理文件数（失败 / 不支持格式）。
    Pending(u64),
}

impl Status {
    /// 状态一律短词（原菜单栏标题长度受限，现走 tooltip 仍沿用短词）。zh 保留既有四词；en 采用票面
    /// 指定的 Idle / Indexing / Done / Pending N —— 其中 Indexing 与前端
    /// `i18n.ts` 的 `stateScanning` 一致，Idle 是票面指定词（前端空闲状态词是
    /// Ready），Done / Pending N 在前端无对应键（票 #159）。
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

/// Language ↔ `TrayState.lang` 内存槽的 AtomicU8 编码。
fn lang_bits(lang: Language) -> u8 {
    match lang {
        Language::Zh => 0,
        Language::En => 1,
    }
}

fn lang_from_bits(bits: u8) -> Language {
    match bits {
        1 => Language::En,
        _ => Language::Zh,
    }
}

/// 启动时读一次 config.language（票面要求 `tray::setup` 从 config 读语言）。
/// 按 `AppState` 记录的 config_path 读回（与 `initial_paused` 同源），失败按
/// 默认中文；之后运行期语言只走 `TrayState.lang` 内存槽，不再读盘。
fn read_lang(app: &AppHandle) -> Language {
    app.try_state::<AppState>()
        .and_then(|state| config::load(&state.config_path).ok())
        .map(|cfg| cfg.language)
        .unwrap_or_default()
}

/// 从共享 `TrayState` 读当前语言（纯内存，不读盘、不解析 TOML）。`apply_language`
/// 维护这个槽；`TrayState` 未注册（单测 / 托盘构建失败）时按默认中文。
fn current_lang(app: &AppHandle) -> Language {
    app.try_state::<TrayState>()
        .map(|s| lang_from_bits(s.lang.load(Ordering::SeqCst)))
        .unwrap_or_default()
}

/// 服务状态 → 指定语言的状态词（纯计算）。setup 的初始 tooltip 用它：此时
/// `TrayState` 尚未注册，语言由调用方显式传入。
fn title_for(app: &AppHandle, lang: Language) -> String {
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

/// 刷新线程入口：语言从共享 state 读（内存），循环体无需读盘、无需传参。
fn current_title(app: &AppHandle) -> String {
    title_for(app, current_lang(app))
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
/// 侧硬编码文案，前端 `i18n.ts` 未覆盖这几项；`Scan Now` 沿用前端 `scanNowBtn`
/// 的「立即扫描 / Scan now」词干（标题式大小写），并非逐字照搬。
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
/// `apply_language`；菜单项与 tray 都是资源句柄，clone 只是复制 Arc。`lang` 是
/// 运行期语言槽（AtomicU8），让 1s 刷新线程读内存而非每轮读盘。
struct TrayState {
    open: MenuItem<Wry>,
    pause: MenuItem<Wry>,
    scan: MenuItem<Wry>,
    quit: MenuItem<Wry>,
    paused: Arc<AtomicBool>,
    lang: AtomicU8,
    tray: TrayIcon<Wry>,
}

/// 设置页切语言后立即重标 tooltip 状态与四个菜单项（票 #159）：照 `set_paused`
/// 的 `set_text` 做法就地改文案，不重建托盘、不重启刷新线程。先把语言写进
/// `TrayState.lang` 内存槽，`set_paused`、1s 刷新线程与这里的 tooltip 都从同一
/// 槽读，所以下一个周期内不会闪回旧语言，且全程不读盘。
pub fn apply_language(app: &AppHandle, lang: Language) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    // 先更新内存语言槽，再 set_text / set_tooltip：current_title 会读回新语言。
    state.lang.store(lang_bits(lang), Ordering::SeqCst);
    let labels = menu_labels(lang);
    let _ = state.open.set_text(labels.open);
    let _ = state
        .pause
        .set_text(pause_label(lang, state.paused.load(Ordering::SeqCst)));
    let _ = state.scan.set_text(labels.scan);
    let _ = state.quit.set_text(labels.quit);
    let status = current_title(app);
    let _ = state.tray.set_tooltip(Some(status.as_str()));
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
        let _ = pause_item.set_text(pause_label(current_lang(app), next));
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
        // 菜单栏不显示标题文字；初始 tooltip 直接给当前状态，避免首秒只显示应用名。
        .tooltip(title_for(app, lang))
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "tray.open" => open_window(app),
            "tray.pause" => set_paused(app, &handler_paused, &handler_pause),
            "tray.scan" => scan_now(app),
            "tray.quit" => app.exit(0),
            _ => {}
        });
    // macOS 菜单栏按 NSImage template 渲染：纯黑前景 + 透明底，由系统按浅色/深色/
    // 透明菜单栏自动反色成黑/白单色，保证对比度；tray-icon 会按菜单栏高度缩放。
    #[cfg(target_os = "macos")]
    {
        let icon = tauri::image::Image::new(
            TRAY_TEMPLATE_2X,
            TRAY_TEMPLATE_SIZE,
            TRAY_TEMPLATE_SIZE,
        );
        builder = builder.icon(icon).icon_as_template(true);
    }
    // 其他平台保持彩色默认窗口图标不变。
    #[cfg(not(target_os = "macos"))]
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
        lang: AtomicU8::new(lang_bits(lang)),
        tray: tray.clone(),
    });

    // 状态刷新：只读内存 state（AppState.service + TrayState.lang），不阻塞 UI
    // 线程、不读盘。语言由 apply_language 就地维护在 TrayState.lang，tooltip 在下
    // 一个 1s 周期内跟随新语言（票 #159）；循环体不因语言切换而改动。
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("rstxt-tray-status".into())
        .spawn(move || {
            let mut last = String::new();
            loop {
                let status = current_title(&handle);
                if status != last {
                    // 状态只在悬停 tooltip 展示；macOS 菜单栏不再显示标题文字。
                    let _ = tray.set_tooltip(Some(status.as_str()));
                    last = status;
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
        // zh 保持既有四词；en 用票面指定词表（票 #159）。
        assert_eq!(Status::Idle.label(Language::Zh), "空闲");
        assert_eq!(Status::Indexing.label(Language::Zh), "索引中");
        assert_eq!(Status::Done.label(Language::Zh), "已完成");
        assert_eq!(Status::Pending(3).label(Language::Zh), "待处理 3");
        assert_eq!(Status::Idle.label(Language::En), "Idle");
        assert_eq!(Status::Indexing.label(Language::En), "Indexing");
        assert_eq!(Status::Done.label(Language::En), "Done");
        assert_eq!(Status::Pending(3).label(Language::En), "Pending 3");
        // 悬停 tooltip 状态短词预算随语言参数化（标题文字已移除，状态只走 tooltip）：
        // 中文沿用既有 ≤10；英文按票面词表
        // 实测最大为 "Pending 12345" = 13 字符（词根 Pending 比中文「待处理」长），
        // 取 16 = 实测 13 + 3 字符余量，避免悄悄放宽断言（票 #159）。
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
        // 扫描中压过失败数：状态词反映「正在做什么」。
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

    #[cfg(target_os = "macos")]
    #[test]
    fn template_icon_is_monochrome_with_transparent_background() {
        let stride = TRAY_TEMPLATE_SIZE as usize * 4;
        assert_eq!(TRAY_TEMPLATE_2X.len(), stride * TRAY_TEMPLATE_SIZE as usize);
        let pixels = TRAY_TEMPLATE_2X.as_chunks::<4>().0;
        assert!(pixels.iter().all(|px| px[..3] == [0, 0, 0]));
        // 四角透明、前景有实心像素，避免误用带白底/边框的彩色图标。
        assert_eq!(TRAY_TEMPLATE_2X[3], 0);
        assert_eq!(TRAY_TEMPLATE_2X[stride - 1], 0);
        assert_eq!(TRAY_TEMPLATE_2X[TRAY_TEMPLATE_2X.len() - 1], 0);
        assert!(pixels.iter().any(|px| px[3] == 255));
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
