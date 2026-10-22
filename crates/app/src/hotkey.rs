//! 全局热键 —— 注册 / 注销 / 重注册（票 #115，ADR-0005 决策 6）。
//!
//! 语义：accelerator 串用 Tauri `global-shortcut` 的语法；空串 = 不注册
//! （用户禁用）；命中时唤起主窗口并把光标放进搜索框，**不清空已有输入**。
//! 配置变更后立即重绑定（不用重启）：[`apply`] 是唯一的绑定入口，启动路径
//! 与设置页保存路径都走它。注册被系统拒绝（组合已被占用）时，报告原因，
//! 并尽力恢复上一个绑定 —— 绝不静默失败，也不把用户丢在「没有热键」的状态。
//!
//! [`DEFAULT_HOTKEY`] 与 `rstxt_service::config::DEFAULT_HOTKEY` 保持同一字面量
//! （service 层不反向依赖 app 层）；两处都有单测钉住。

use std::str::FromStr;
use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// 主窗口 label（Tauri 默认 label；`tauri.conf.json` 未改写）。
const MAIN_WINDOW: &str = "main";

/// 默认热键，使用 Tauri `global-shortcut` 的 accelerator 串语法；设置页可改。
/// 字面量与 `rstxt_service::config::DEFAULT_HOTKEY` 一致（config 层不反向依赖
/// app 层，故两处各存一份）；下面 `setup` 读取配置失败时回退到它。
pub const DEFAULT_HOTKEY: &str = "CommandOrControl+Shift+Space";

/// 当前生效的 accelerator（`""` = 未绑定 / 已禁用）。重绑时用它做「无变化即跳过」
/// 与「注册失败后回滚」。进程级单例，由 [`setup`] 托管。
#[derive(Default)]
pub struct HotkeyState {
    current: Mutex<String>,
}

/// 解析并校验一条 accelerator。空串（去空白后）合法，表示「禁用」。
///
/// 非法串返回 `global-hotkey` 给出的可读原因（不支持的键名 / 修饰键顺序错误 /
/// 缺主键等），直接透传给设置页。
pub fn validate(accelerator: &str) -> Result<(), String> {
    let s = accelerator.trim();
    if s.is_empty() {
        return Ok(());
    }
    Shortcut::from_str(s).map(|_| ()).map_err(|e| e.to_string())
}

/// 把主窗口唤到前台并把光标放进搜索框（`#q`）。不清空输入、不选中文本。
fn focus_search(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(MAIN_WINDOW) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        // 前端 `#q` 是搜索输入框（约定 id，见 AGENTS.md）；选不中就当无事发生。
        let _ = win.eval("document.getElementById('q')?.focus();");
    }
}

/// 在系统里注册 `accelerator` 并挂上「唤起并聚焦」处理器。
fn register(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    app.global_shortcut()
        .on_shortcut(accelerator, |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                focus_search(app);
            }
        })
        .map_err(|e| e.to_string())
}

fn current_string(state: &HotkeyState) -> String {
    state.current.lock().map(|g| g.clone()).unwrap_or_default()
}

fn set_current(state: &HotkeyState, value: &str) {
    if let Ok(mut guard) = state.current.lock() {
        *guard = value.to_string();
    }
}

/// 应用一条热键配置：先校验，再注销旧绑定、注册新绑定；空串 = 注销后不注册。
///
/// 立即生效，无需重启。注册失败（例如组合已被别的 app 占用）时返回可读错误，
/// 并尽力把旧绑定装回去 —— 一次失败的更改不会让用户丢掉原来的热键。
pub fn apply(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let next = accelerator.trim().to_string();
    // 先纯解析校验：非法串在动 OS 之前就报错，原因精确（不支持的键 / 顺序 / 缺主键）。
    validate(&next)?;

    let state = app.state::<HotkeyState>();
    let prev = current_string(&state);
    if prev == next {
        return Ok(()); // 无变化：保留现绑定（也避免无谓的注册/注销往返）
    }

    app.global_shortcut()
        .unregister_all()
        .map_err(|e| e.to_string())?;

    if next.is_empty() {
        set_current(&state, "");
        return Ok(());
    }

    match register(app, &next) {
        Ok(()) => {
            set_current(&state, &next);
            Ok(())
        }
        Err(e) => {
            // 冲突 / 系统拒绝：把旧绑定装回去（best effort），并如实报错。
            if !prev.is_empty() && register(app, &prev).is_ok() {
                set_current(&state, &prev);
            } else {
                set_current(&state, "");
            }
            Err(e)
        }
    }
}

/// 启动时托管状态并按 `Config.hotkey` 绑定（缺失字段已由 config 层补成默认）。
pub fn setup(app: &AppHandle) -> Result<(), String> {
    if app.try_state::<HotkeyState>().is_none() {
        app.manage(HotkeyState::default());
    }
    let path = rstxt_core::paths::data_dir().join("config.toml");
    let hotkey = match rstxt_service::config::load(&path) {
        Ok(cfg) => cfg.hotkey,
        Err(_) => DEFAULT_HOTKEY.to_string(),
    };
    apply(app, &hotkey)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstxt_service::config::Config;

    #[test]
    fn default_hotkey_is_the_adr_accelerator() {
        assert_eq!(DEFAULT_HOTKEY, "CommandOrControl+Shift+Space");
        assert!(DEFAULT_HOTKEY.contains("CommandOrControl"));
        assert!(DEFAULT_HOTKEY.contains("Shift"));
        assert!(DEFAULT_HOTKEY.ends_with("Space"));
        assert_eq!(Config::default().hotkey, DEFAULT_HOTKEY);
    }

    #[test]
    fn default_accelerator_parses() {
        assert!(validate(DEFAULT_HOTKEY).is_ok());
        assert!(validate("CmdOrControl+Shift+Space").is_ok());
        assert!(validate("Control+Alt+K").is_ok());
        assert!(validate("F5").is_ok());
    }

    #[test]
    fn empty_accelerator_is_valid_and_means_disabled() {
        assert!(validate("").is_ok());
        assert!(validate("   ").is_ok());
    }

    #[test]
    fn invalid_accelerator_reports_a_reason() {
        // 不认识的键名
        let e = validate("Ctrl+DefinitelyNotAKey").unwrap_err();
        assert!(!e.is_empty(), "非法键名要给出原因");
        // 只有修饰键、没有主键
        assert!(validate("Ctrl+Shift").is_err());
        // 修饰键必须在前：主键后面不能再跟修饰键
        assert!(validate("Ctrl+K+Alt").is_err());
    }
}
