//! 资源管理器右键「在此搜索」—— 跨平台薄封装（票 #123，#120 定案第 5 条）。
//!
//! 注册表实现只在 Windows 编译（`crate::shell_integration` 是 `#[cfg(windows)]`
//! 模块）：这里给出两侧一致的 `apply(enabled, lang)` 签名，让 `ipc::settings::config_set`
//! 与 `lib.rs` 的 setup 不需要各自 `#[cfg]` 分支。非 Windows 目标一律 no-op
//! 返回 `Ok(())` —— 右键是 Windows Explorer 的能力，macOS / Linux 不写任何东西。
//!
//! 与 `crates/app/src/autostart.rs` 的分平台写法一致：Windows 委托给深模块，
//! 其余平台退化为空操作，调用点与签名级单测不受平台影响。

use rstxt_service::config::{self, Language};
use tauri::{AppHandle, Manager};

/// UI 语言 → 注册表写入用的短码。`context_menu_apply` 据此取 MUIVerb 文案。
#[cfg(windows)]
fn lang_code(lang: Language) -> &'static str {
    match lang {
        Language::Zh => "zh",
        Language::En => "en",
    }
}

/// 按 `(enabled, language)` 应用一次右键菜单。Windows 写 / 删 HKCU 两棵键；
/// 其余平台 no-op。`config_set` 在落盘前调用、失败即返回错误（apply-then-save），
/// 切语言时传的是**新**语言，故 MUIVerb 会跟着重写。
#[cfg(windows)]
pub fn apply(enabled: bool, lang: Language) -> Result<(), String> {
    crate::shell_integration::context_menu_apply(enabled, lang_code(lang))
}

/// 非 Windows 目标：右键菜单不存在，`apply` 恒成功（`ipc::settings::config_set` 的
/// apply-then-save 次序在任何平台都成立，只是这里没有系统副作用）。
#[cfg(not(windows))]
pub fn apply(_enabled: bool, _lang: Language) -> Result<(), String> {
    Ok(())
}

/// 启动时按当前 config 应用一次（票 #123）。config 从 `AppState` 记录的
/// `config_path` 读回（与 `tray::read_lang` 同源，setup_state 已把它注册进
/// Tauri state）；读不到按 `Config::default()`。注册表写失败只记日志、不阻断
/// 启动（与 #121 的 `register_protocol` 一致的兜底），下次保存设置会重试。
pub fn setup(app: &AppHandle) {
    let cfg = app
        .try_state::<crate::ipc::AppState>()
        .and_then(|state| config::load(&state.config_path).ok())
        .unwrap_or_default();
    if let Err(e) = apply(cfg.context_menu, cfg.language) {
        eprintln!("context menu apply failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 票 #123: 跨平台签名稳定 —— `config_set` / `setup` 的调用点不随平台变化。
    #[test]
    fn apply_keeps_a_stable_cross_platform_signature() {
        let _: fn(bool, Language) -> Result<(), String> = apply;
        #[cfg(not(windows))]
        {
            assert!(apply(true, Language::Zh).is_ok());
            assert!(apply(false, Language::En).is_ok());
        }
    }
}
