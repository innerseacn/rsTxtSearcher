//! 全局热键 —— 注册 / 注销 / 重注册（票 #115，ADR-0005 决策 6）。
//!
//! 语义：accelerator 串用 Tauri `global-shortcut` 的语法；空串 = 不注册
//! （用户禁用）。命中时按四态裁决：窗口关闭/失焦、搜索框未聚焦、或内容未全选
//! 时唤起主窗口并把光标放进搜索框并全选（不清空已有输入）；仅当搜索框已聚焦
//! 且内容已全选时才再次隐藏到托盘。
//! 配置变更后立即重绑定（不用重启）：[`apply`] 是唯一的绑定入口，启动路径
//! 与设置页保存路径都走它。注册被系统拒绝（组合已被占用）时，报告原因，
//! 并尽力恢复上一个绑定 —— 绝不静默失败，也不把用户丢在「没有热键」的状态。
//!
//! [`DEFAULT_HOTKEY`] 与 `rstxt_service::config::DEFAULT_HOTKEY` 保持同一字面量
//! （service 层不反向依赖 app 层）；两处都有单测钉住。
//!
//! #170 新增 [`check`]：保存前的 advisory 前置冲突检测，把「被占用」从保存失败
//! 提前成录制完就能看见的提示。纯判定在 [`classify`]，OS 探针只做一次薄薄的试
//! 注册，绝不动当前绑定；最终裁决仍是 [`apply`]（TOCTOU 由它兜底）。

use std::str::FromStr;
use std::sync::Mutex;

use serde::Serialize;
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
    /// #170 子系统锁：[`check`] 的试注册序列与 [`apply`] 的重绑序列互斥。
    /// `current` 只保护字段；若注册序列不持锁，探针「注册→注销」之间插进一次
    /// 保存，探针会被并行的注销误伤，结果被误报成 occupied。
    op: Mutex<()>,
}

/// #170 前置检测的返回状态，前端按此走 i18n 出中英文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Invalid,
    Occupied,
    Reserved,
    Unverified,
}

/// #170 前置检测结果：`detail` 只放后端原始原因供排查，不参与 UI 文案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckOutcome {
    pub status: CheckStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl CheckOutcome {
    fn ok() -> Self {
        Self {
            status: CheckStatus::Ok,
            detail: None,
        }
    }
    fn invalid(detail: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Invalid,
            detail: Some(detail.into()),
        }
    }
    fn reserved() -> Self {
        Self {
            status: CheckStatus::Reserved,
            detail: None,
        }
    }
    fn occupied(detail: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Occupied,
            detail: Some(detail.into()),
        }
    }
    fn unverified(detail: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Unverified,
            detail: Some(detail.into()),
        }
    }
}

/// OS 永不投递 / 应用内冲突的组合静态表（#170 定案第 4 条：新增条目写明依据）。
/// 用规范化 accelerator 解析后的 `Shortcut::id()` 比对，故录制输出（`Command+KeyL`）
/// 与手写（`Super+L`）命中同一条规则，不受别名影响。
fn is_reserved(shortcut: &Shortcut) -> bool {
    const RESERVED: &[&str] = &[
        "Super+L",            // Windows 锁屏（Win+L）：OS 不投递给应用
        "Control+Alt+Delete", // Windows 安全注意序列（SAS）：OS 保留
        "F3",                 // 应用内预览命中导航（main.ts）：被全局抢走后静默失效
    ];
    RESERVED
        .iter()
        .any(|r| Shortcut::from_str(r).is_ok_and(|s| s.id() == shortcut.id()))
}

/// #170 前置检测的纯逻辑判定，**不碰 OS、不需要 AppHandle**，可在任意平台单测。
/// trim → 解析 → 静态表 → 与 `current` 相等。返回 `Some` = 已判定；
/// `None` = 合法且非当前、非保留，交给 [`check`] 的 OS 试注册。
fn classify(accelerator: &str, current: &str) -> Option<CheckOutcome> {
    let target = accelerator.trim();
    if target.is_empty() {
        return Some(CheckOutcome::ok()); // 空串 = 禁用（config.rs 显式语义）
    }
    let shortcut = match Shortcut::from_str(target) {
        Ok(s) => s,
        Err(e) => return Some(CheckOutcome::invalid(e.to_string())),
    };
    if is_reserved(&shortcut) {
        return Some(CheckOutcome::reserved());
    }
    if target == current.trim() {
        // 当前绑定短路成 ok：否则 OS 因自占用返回 AlreadyRegistered，分不清
        // 是自己还是别人，会被误报成 occupied（#170 关键发现）。
        return Some(CheckOutcome::ok());
    }
    None
}

/// #170 前置检测：advisory，**不阻断保存**，TOCTOU 由 [`apply`] 兜底。
///
/// 与 [`apply`] 共用 `HotkeyState::op` 锁，整段探针（注册→注销）与任何一次
/// 重绑互斥。探针只 `register(target)`（无 handler）→ 立即 `unregister(target)`，
/// 全程不读改 `current`、不用 `unregister_all`，当前绑定毫发无损。
pub fn check(app: &AppHandle, accelerator: &str) -> CheckOutcome {
    let state = app.state::<HotkeyState>();
    let Ok(_op) = state.op.lock() else {
        return CheckOutcome::unverified("hotkey subsystem lock poisoned");
    };
    let current = current_string(&state);
    if let Some(outcome) = classify(accelerator, &current) {
        return outcome;
    }
    let target = accelerator.trim();
    // classify 已证明 target 可解析；再解析一次把类型化的 Shortcut 交给插件，
    // register/unregister 内部便不再按字符串重解析。
    let Ok(shortcut) = Shortcut::from_str(target) else {
        return CheckOutcome::invalid("unexpected re-parse failure");
    };
    match app.global_shortcut().register(shortcut) {
        Ok(()) => match app.global_shortcut().unregister(shortcut) {
            Ok(()) => CheckOutcome::ok(),
            // 探针残留了一条无 handler 的注册：结果不可信，交给 apply 兜底。
            Err(e) => CheckOutcome::unverified(e.to_string()),
        },
        // Windows：RegisterHotKey 返回 0 时按 Win32 error 1409 映射成
        // AlreadyRegistered、其余为 OsError —— 两者都表示「组合当前不空闲」。
        // 这里只认 register 的 Err 这一机器信号，**不靠错误字符串内容猜**；
        // 解析错误早已在 classify 里过滤成 invalid。
        Err(tauri_plugin_global_shortcut::Error::GlobalHotkey(detail)) => {
            CheckOutcome::occupied(detail)
        }
        // 主线程派发 / channel 失败：探针没跑完，无法下结论。
        Err(e) => CheckOutcome::unverified(e.to_string()),
    }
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

/// 把主窗口唤到前台并把光标放进搜索框（`#q`），聚焦并全选已有内容（#207）。
/// 不清空输入，直接键入即替换选中内容。
fn focus_search(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(MAIN_WINDOW) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        // 前端 `#q` 是搜索输入框（约定 id，见 AGENTS.md）；取不到就当无事发生。
        // 从托盘唤回（状态①）时 show()/set_focus() 是异步的：紧跟其后的 eval 里
        // select() 会被稍后完成的原生焦点切换折叠成光标。先同步 apply() 一次
        // （窗口已聚焦的状态②③立即生效），再用短延时重做一次，覆盖焦点切换
        // 晚于 eval 的状态①，确保刚唤起时也能全选。
        let _ = win.eval(
            "const q = document.getElementById('q'); if (q) { \
             const apply = () => { q.focus(); q.select(); }; apply(); \
             setTimeout(apply, 60); \
             }",
        );
    }
}

/// 热键按下后的动作裁决结果（#207 四态规格）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyAction {
    /// 唤起 / 聚焦搜索框并全选已有内容。
    FocusSelect,
    /// 隐藏主窗口到托盘（应用常驻）。
    Hide,
}

/// 四态裁决的纯函数，便于单测钉住状态→动作映射，生产路径在
/// [`register`] 的 `eval_with_callback` 回调里调用它。
fn decide_action(
    visible: bool,
    focused: bool,
    q_focused: bool,
    all_selected: bool,
) -> HotkeyAction {
    // 四态：只有「窗口可见 + 窗口聚焦 + #q 聚焦 + #q 内容已全选」才隐藏；
    // 其余一切状态都走「唤起 / 聚焦 #q 并全选」。
    if visible && focused && q_focused && all_selected {
        HotkeyAction::Hide
    } else {
        HotkeyAction::FocusSelect
    }
}

/// 查询 `#q` 的 DOM 状态：是否聚焦、内容是否已全部选中。
const Q_STATE_JS: &str = r#"(() => {
  const q = document.getElementById('q');
  const qFocused = !!q && document.activeElement === q;
  const allSelected = !!q && q.value.length > 0 &&
    q.selectionStart === 0 && q.selectionEnd === q.value.length;
  return JSON.stringify({ qFocused, allSelected });
})()"#;

fn parse_q_state(json: &str) -> (bool, bool) {
    // Tauri `eval_with_callback` 把 JS 结果再序列化成 JSON 字符串：Q_STATE_JS 已经
    // `JSON.stringify(...)`，回调收到的是带转义的「JSON 字符串套 JSON」。先按 Value
    // 解析；若结果是 String（双编码），再解一层，否则直接在对象上取字段。
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(json) else {
        return (false, false); // 解析失败 → 安全默认：聚焦并全选
    };
    if let Some(inner) = value.as_str() {
        match serde_json::from_str::<serde_json::Value>(inner) {
            Ok(parsed) => value = parsed,
            Err(_) => return (false, false),
        }
    }
    let q_focused = value.get("qFocused").and_then(|v| v.as_bool()).unwrap_or(false);
    let all_selected = value.get("allSelected").and_then(|v| v.as_bool()).unwrap_or(false);
    (q_focused, all_selected)
}

/// 在系统里注册 `accelerator` 并挂上「唤起并聚焦 / 再次按下隐藏」处理器。
fn register(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    app.global_shortcut()
        .on_shortcut(accelerator, |app, _shortcut, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            let Some(win) = app.get_webview_window(MAIN_WINDOW) else {
                return;
            };
            // ① 窗口关闭 / 失焦：无需问 DOM，直接唤起并聚焦全选。
            let visible = matches!(win.is_visible(), Ok(true));
            let focused = matches!(win.is_focused(), Ok(true));
            if !visible || !focused {
                focus_search(app);
                return;
            }
            // ②③ 窗口聚焦：再问 DOM 搜索框是否聚焦、内容是否已全选，
            // 只有两项皆真（④）才隐藏，否则聚焦并全选。eval_with_callback 是
            // Tauri 自带的只读求值通道，不新增 IPC 命令、不改前端文件。
            let app_for_cb = app.clone();
            let _ = win.eval_with_callback(Q_STATE_JS, move |json| {
                let (q_focused, all_selected) = parse_q_state(&json);
                match decide_action(true, true, q_focused, all_selected) {
                    HotkeyAction::Hide => {
                        if let Some(win) = app_for_cb.get_webview_window(MAIN_WINDOW) {
                            let _ = win.hide();
                        }
                    }
                    HotkeyAction::FocusSelect => focus_search(&app_for_cb),
                }
            });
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
///
/// #170：与 [`check`] 共用 `op` 锁保护整段重绑序列；`unregister_all()` 收窄为
/// `unregister(prev)`（`prev` 空则跳过）—— 当前只有 #115 一处注册，属行为等价。
pub fn apply(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let next = accelerator.trim().to_string();
    // 先纯解析校验：非法串在动 OS 之前就报错，原因精确（不支持的键 / 顺序 / 缺主键）。
    validate(&next)?;

    let state = app.state::<HotkeyState>();
    // #170：与 check 共用子系统锁，保护整段重绑序列不与探针交错。
    let _op = state
        .op
        .lock()
        .map_err(|_| "hotkey subsystem lock poisoned".to_string())?;
    let prev = current_string(&state);
    if prev == next {
        return Ok(()); // 无变化：保留现绑定（也避免无谓的注册/注销往返）
    }

    // #170：只注销上一条绑定（prev 空 = 尚未绑定，跳过）。当前只有 #115 一处
    // 注册，unregister(prev) 与 unregister_all() 行为等价，且不会误伤探针。
    if !prev.is_empty() {
        app.global_shortcut()
            .unregister(prev.as_str())
            .map_err(|e| e.to_string())?;
    }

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
    fn hotkey_four_state_decision() {
        // ① 窗口关闭 / 失焦 → 唤起并聚焦全选
        assert_eq!(decide_action(false, false, false, false), HotkeyAction::FocusSelect);
        assert_eq!(decide_action(true, false, false, false), HotkeyAction::FocusSelect);
        // ② 窗口有焦点但搜索框未聚焦 → 聚焦并全选
        assert_eq!(decide_action(true, true, false, false), HotkeyAction::FocusSelect);
        // ③ 搜索框聚焦但未全选内容 → 全选
        assert_eq!(decide_action(true, true, true, false), HotkeyAction::FocusSelect);
        // ④ 搜索框聚焦且已全选 → 隐藏到托盘
        assert_eq!(decide_action(true, true, true, true), HotkeyAction::Hide);
    }

    #[test]
    fn parse_q_state_reads_both_flags_and_defaults_to_focus() {
        assert_eq!(parse_q_state(r#"{"qFocused":true,"allSelected":true}"#), (true, true));
        assert_eq!(parse_q_state(r#"{"qFocused":true,"allSelected":false}"#), (true, false));
        assert_eq!(parse_q_state(r#"{"qFocused":false,"allSelected":false}"#), (false, false));
        // 解析失败 / 字段缺失 → 安全默认聚焦全选
        assert_eq!(parse_q_state(""), (false, false));
        assert_eq!(parse_q_state("not json"), (false, false));
        assert_eq!(parse_q_state(r#"{"qFocused":true}"#), (true, false));
    }

    #[test]
    fn parse_q_state_unwraps_tauri_double_encoding() {
        // Tauri eval_with_callback 把 JS 的 JSON.stringify 结果再包一层 JSON 字符串
        assert_eq!(
            parse_q_state(r#""{\"qFocused\":true,\"allSelected\":true}""#),
            (true, true)
        );
        assert_eq!(
            parse_q_state(r#""{\"qFocused\":true,\"allSelected\":false}""#),
            (true, false)
        );
        // 未双编码（直接对象）也要能解析
        assert_eq!(parse_q_state(r#"{"qFocused":true,"allSelected":true}"#), (true, true));
        // 无法解析 → 安全默认
        assert_eq!(parse_q_state("garbage"), (false, false));
    }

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

    // ---- #170 前置检测纯逻辑（classify / CheckOutcome wire shape）----

    #[test]
    fn classify_treats_empty_as_disabled_ok() {
        // 空串 = 禁用，check("") 必须是 ok，不触发 OS 试注册。
        assert_eq!(classify("", DEFAULT_HOTKEY), Some(CheckOutcome::ok()));
        assert_eq!(classify("   ", DEFAULT_HOTKEY), Some(CheckOutcome::ok()));
    }

    #[test]
    fn classify_rejects_invalid_accelerators() {
        for bad in ["Ctrl+DefinitelyNotAKey", "Ctrl+Shift", "Ctrl+K+Alt"] {
            assert!(
                matches!(
                    classify(bad, DEFAULT_HOTKEY),
                    Some(CheckOutcome {
                        status: CheckStatus::Invalid,
                        ..
                    })
                ),
                "{bad:?} 应为 invalid"
            );
        }
    }

    #[test]
    fn classify_current_binding_short_circuits_to_ok() {
        // 当前已绑定的组合必须短路成 ok：否则 OS 探针会因自占用把它误报 occupied。
        assert_eq!(
            classify(DEFAULT_HOTKEY, DEFAULT_HOTKEY),
            Some(CheckOutcome::ok())
        );
    }

    #[test]
    fn classify_reserved_static_table_and_aliases() {
        for r in ["Super+L", "Control+Alt+Delete", "F3", "Command+KeyL"] {
            assert!(
                matches!(
                    classify(r, DEFAULT_HOTKEY),
                    Some(CheckOutcome {
                        status: CheckStatus::Reserved,
                        ..
                    })
                ),
                "{r:?} 应为 reserved"
            );
        }
        // Ctrl+L 不是系统保留组合，应交给 OS 探针（None）。
        assert_eq!(classify("Control+L", DEFAULT_HOTKEY), None);
    }

    #[test]
    fn classify_valid_new_combo_defers_to_os_probe() {
        // 合法、非当前、非保留 → None，由 check 的试注册决定 ok / occupied。
        assert_eq!(classify("Alt+K", DEFAULT_HOTKEY), None);
        assert_eq!(classify("Control+Shift+J", DEFAULT_HOTKEY), None);
    }

    #[test]
    fn check_outcome_serializes_to_the_wire_strings() {
        // 前端按这些字符串分支（ipc.ts HotkeyCheckStatus），改名即静默破坏。
        let occupied = serde_json::to_value(CheckOutcome::occupied("in use")).unwrap();
        assert_eq!(occupied["status"], "occupied");
        assert_eq!(occupied["detail"], "in use");
        let ok = serde_json::to_value(CheckOutcome::ok()).unwrap();
        assert_eq!(ok["status"], "ok");
        assert!(ok.get("detail").is_none(), "detail 为 None 时不出现在 JSON");
        assert_eq!(
            serde_json::to_value(CheckOutcome::reserved()).unwrap()["status"],
            "reserved"
        );
        assert_eq!(
            serde_json::to_value(CheckOutcome::invalid("bad")).unwrap()["status"],
            "invalid"
        );
        assert_eq!(
            serde_json::to_value(CheckOutcome::unverified("?")).unwrap()["status"],
            "unverified"
        );
    }
}
