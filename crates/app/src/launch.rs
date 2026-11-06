//! 命令行参数 / `rstxt://` URL scheme / 单实例转发（票 #116，ADR-0005 决策 1/4/8）。
//!
//! 三个来源归一成同一个「搜索请求」[`LaunchRequest`]：
//!
//! * `--search 关键词 --ext md --path 目录`（应用自身的参数，只做唤起 + 预填）
//! * `rstxt://search?q=…&path=…&ext=…`（URL scheme）
//! * 第二实例的 argv（`single-instance` 插件回调 → 转发给已有实例）
//!
//! 与 #106 的分界（ADR-0005 决策 8）：应用不做 `--json` 只读输出，脚本化查询走
//! 独立的 `rstxt-agent`。
//!
//! 冷启动有个时序坑：参数在 `setup` 里就到手了，但那时前端还没跑起来，emit 出去
//! 的事件没有监听者会被丢掉。所以「前端未就绪」时的请求先存在 [`LaunchState`]
//! 里，前端 boot 时用 `pending_launch` 命令取走；取走即标记就绪，此后的请求
//! （第二实例转发、运行中收到的 URL）一律走事件，绝不两边都发。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Url};

use crate::window;

/// 前端监听的事件名：一次唤起（搜索请求或解析错误）。
pub const EVENT_LAUNCH: &str = "launch_request";

/// URL scheme。macOS 的注册在 `crates/app/Info.plist`（`tauri.conf.json` 把它并进
/// bundle 的 Info.plist）；dev 模式没有 bundle，scheme 不生效。
pub const SCHEME: &str = "rstxt";
/// 唯一支持的动作。
pub const ACTION_SEARCH: &str = "search";

/// 一次唤起请求：三个参数都可选（纯冷启动时全空 = 无事可做）。
///
/// `path` 与 `ext` 落到前端既有的「路径包含」「扩展名」筛选维度（票 #73），
/// 不另造一套过滤 UI。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LaunchRequest {
    pub query: Option<String>,
    pub path: Option<String>,
    pub ext: Option<String>,
}

impl LaunchRequest {
    /// 三项都缺席 = 没有要预填的搜索。
    pub fn is_empty(&self) -> bool {
        self.query.is_none() && self.path.is_none() && self.ext.is_none()
    }

    /// 空串一律退化成「没有这个参数」；`ext` 去前导点并转小写 —— 结果筛选器用的
    /// 是无点小写扩展名（`filters.ts` 的 `FilterState.exts`）。
    fn normalized(mut self) -> Self {
        let trim = |value: Option<String>| -> Option<String> {
            value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
        };
        self.query = trim(self.query);
        self.path = trim(self.path);
        self.ext = self
            .ext
            .map(|v| v.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|v| !v.is_empty());
        self
    }
}

/// 唤起来源解析失败的原因。机器码 + 细节，前端按码取文案（与后端 `parse:*`
/// 同一套约定）—— URL 是外部输入，认不出来必须说出来，不能静默吞掉。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// 不是 `rstxt://`（比如误当 http 链接打开）。
    WrongScheme(String),
    /// `rstxt://` 后面没写动作。
    MissingAction,
    /// 动作不是 `search`。
    UnknownAction(String),
    /// 压根不是能解析的 URL。
    MalformedUrl(String),
}

impl LaunchError {
    /// 稳定机器码，前端 `feedbackText` 按码取双语文案。
    pub fn code(&self) -> &'static str {
        match self {
            LaunchError::WrongScheme(_) => "launch:wrong_scheme",
            LaunchError::MissingAction => "launch:missing_action",
            LaunchError::UnknownAction(_) => "launch:unknown_action",
            LaunchError::MalformedUrl(_) => "launch:malformed_url",
        }
    }

    /// 码后面那一段（scheme / action / 解析原因）；没有则空串。
    pub fn detail(&self) -> &str {
        match self {
            LaunchError::WrongScheme(scheme) => scheme,
            LaunchError::UnknownAction(action) => action,
            LaunchError::MalformedUrl(reason) => reason,
            LaunchError::MissingAction => "",
        }
    }
}

/// 一次唤起的结果：要么是一次搜索请求，要么是一条明确的错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchMessage {
    Search(LaunchRequest),
    Error { code: String, detail: String },
}

impl LaunchMessage {
    fn from_error(error: &LaunchError) -> Self {
        LaunchMessage::Error {
            code: error.code().to_string(),
            detail: error.detail().to_string(),
        }
    }
}

/// 唤起通道的状态。冷启动的请求在这里等前端 boot。
#[derive(Default)]
pub struct LaunchState {
    /// 前端就绪前到达的请求（只留最后一条：连续唤起只有最后一条有意义）。
    pending: Mutex<Option<LaunchMessage>>,
    /// 前端调过 `pending_launch` = 之后可以直接 emit。
    ready: AtomicBool,
}

/// 解析命令行参数：`--search 关键词` / `--ext md` / `--path 目录`
/// （`--flag=value` 同义）。认不出的开关一律忽略 —— 应用参数只是唤起手段，
/// Tauri/Chromium 自己的开关不该拦住启动。
pub fn from_args<I, S>(args: I) -> LaunchRequest
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut request = LaunchRequest::default();
    let mut waiting: Option<&'static str> = None;
    for raw in args {
        let arg = raw.as_ref();
        // 上一个 flag 在等值：`--search --ext md` 这种缺值写法不吃掉下一个
        // flag，而是把 `--search` 当作没有值。
        if let Some(flag) = waiting.take() {
            if !arg.starts_with("--") {
                set(&mut request, flag, arg);
                continue;
            }
        }
        let Some(rest) = arg.strip_prefix("--") else {
            continue;
        };
        let (flag, inline) = match rest.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (rest, None),
        };
        let Some(flag) = known_flag(flag) else {
            continue;
        };
        match inline {
            Some(value) => set(&mut request, flag, value),
            None => waiting = Some(flag),
        }
    }
    request.normalized()
}

/// 解析一条 `rstxt://search?q=…&path=…&ext=…`。百分号编码由 `url` 解，与 CLI
/// 落到同一个 [`LaunchRequest`]。
pub fn from_url(raw: &str) -> Result<LaunchRequest, LaunchError> {
    let url = Url::parse(raw).map_err(|e| LaunchError::MalformedUrl(e.to_string()))?;
    from_parsed_url(&url)
}

/// [`from_url`] 的已解析形态（`RunEvent::Opened` 直接送 `url::Url`）。
pub fn from_parsed_url(url: &Url) -> Result<LaunchRequest, LaunchError> {
    let scheme = url.scheme();
    if scheme != SCHEME {
        return Err(LaunchError::WrongScheme(scheme.to_string()));
    }
    let action = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if action.is_empty() {
        return Err(LaunchError::MissingAction);
    }
    if action != ACTION_SEARCH {
        return Err(LaunchError::UnknownAction(action));
    }
    let mut request = LaunchRequest::default();
    for (key, value) in url.query_pairs() {
        if let Some(flag) = known_flag(&key) {
            set(&mut request, flag, &value);
        }
    }
    Ok(request.normalized())
}

fn known_flag(flag: &str) -> Option<&'static str> {
    match flag {
        "search" | "q" => Some("search"),
        "path" => Some("path"),
        "ext" => Some("ext"),
        _ => None,
    }
}

fn set(request: &mut LaunchRequest, flag: &str, value: &str) {
    match flag {
        "search" => request.query = Some(value.to_string()),
        "path" => request.path = Some(value.to_string()),
        "ext" => request.ext = Some(value.to_string()),
        _ => {}
    }
}

/// argv 漏斗（票 #121）：把冷启动 / 第二实例转发 / Windows `rstxt://` deep link
/// 的**整串 argv** 归一成一条 [`LaunchMessage`]。
///
/// 优先级：**URL > flag**。先扫描整串 argv 找第一条 `rstxt://` 词元 —— 注册表
/// `shell\open\command` 把 URL 作为单个 `%1` 词元传入，single-instance 转发的
/// 也是 `args_os()` 全集；找到就交给 [`from_url`]，此时即使还带着 `--search` 等
/// flag 也一律忽略（URL 与 flag 同时出现 → URL 优先）。找不到 URL 才回落
/// [`from_args`]。
///
/// 空请求（纯冷启动 / URL 合法但无参数）用 `LaunchMessage::Search` 包一个空
/// [`LaunchRequest`]，交给 [`handle`] 既有的判空逻辑吞掉（不 focus、不发事件）。
/// URL 解析失败包成 `LaunchMessage::Error`，走前端既有 `launch:*` 机器码的
/// feedback 行，不静默。
pub fn parse_argv<I, S>(args: I) -> LaunchMessage
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    // 要扫两遍（先找 URL，再回落 from_args），先把迭代器收成 Vec。
    let args: Vec<String> = args
        .into_iter()
        .map(|s| s.as_ref().to_string())
        .collect();

    if let Some(raw) = args.iter().find(|a| a.starts_with("rstxt://")) {
        return match from_url(raw) {
            Ok(request) => LaunchMessage::Search(request),
            Err(error) => LaunchMessage::from_error(&error),
        };
    }

    LaunchMessage::Search(from_args(args.iter()))
}

/// 登记状态并处理冷启动 argv（setup 路径）。
///
/// `parse_argv` 同时覆盖两种冷启动来源：应用自身参数（`--search …`）与 Windows
/// `rstxt://` deep link（注册表把整条 URL 作为单个 `%1` 词元塞进 argv）。
pub fn setup(app: &AppHandle) {
    if app.try_state::<LaunchState>().is_none() {
        app.manage(LaunchState::default());
    }
    handle_message(app, parse_argv(std::env::args()));
}

/// 第二实例的 argv（`single-instance` 回调）：转发给已有实例，由它聚焦并执行。
/// Windows 下系统用 `rstxt://` 唤起第二实例时，插件转发的 `args_os()` 全集里
/// 也带着那条 URL，所以同样走 `parse_argv` 的 URL 漏斗。
pub fn forward_args(app: &AppHandle, args: Vec<String>) {
    handle_message(app, parse_argv(args));
}

/// 系统用 Apple Event 送来的 `rstxt://` URL（macOS 冷启动与已运行都走这里）。
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
pub fn handle_urls(app: &AppHandle, urls: &[Url]) {
    for url in urls {
        handle_url(app, url.as_str());
    }
}

/// 处理一条 URL 串：解析不了就给前端一条明确错误，不静默吞掉。
pub fn handle_url(app: &AppHandle, raw: &str) {
    match from_url(raw) {
        Ok(request) => handle(app, request),
        Err(error) => {
            window::focus(app);
            deliver(app, LaunchMessage::from_error(&error));
        }
    }
}

/// 处理一次唤起：空请求（纯冷启动）什么都不做。
pub fn handle(app: &AppHandle, request: LaunchRequest) {
    if request.is_empty() {
        return;
    }
    window::focus(app);
    deliver(app, LaunchMessage::Search(request));
}

/// 一条 [`LaunchMessage`] 落到窗口：搜索请求走既有 [`handle`]（含空请求判定），
/// 解析错误则聚焦 + 直接 emit（前端按 `launch:*` 机器码显示 feedback）。
fn handle_message(app: &AppHandle, message: LaunchMessage) {
    match message {
        LaunchMessage::Search(request) => handle(app, request),
        error @ LaunchMessage::Error { .. } => {
            window::focus(app);
            deliver(app, error);
        }
    }
}

/// 前端 boot 时取走冷启动请求；此后 [`deliver`] 直接 emit。
pub fn take_pending(app: &AppHandle) -> Option<LaunchMessage> {
    let state = app.try_state::<LaunchState>()?;
    state.ready.store(true, Ordering::SeqCst);
    state.pending.lock().ok().and_then(|mut guard| guard.take())
}

/// 前端就绪 = emit；否则存起来等 `take_pending`（没有监听者的事件会被丢掉）。
fn deliver(app: &AppHandle, message: LaunchMessage) {
    let Some(state) = app.try_state::<LaunchState>() else {
        return;
    };
    if state.ready.load(Ordering::SeqCst) {
        let _ = app.emit(EVENT_LAUNCH, message);
    } else if let Ok(mut guard) = state.pending.lock() {
        *guard = Some(message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(raw: &[&str]) -> LaunchRequest {
        from_args(raw.iter().map(|s| s.to_string()))
    }

    // ---- 命令行参数 ----

    #[test]
    fn cli_parses_all_three_flags() {
        assert_eq!(
            args(&["rsTxtSearcher", "--search", "发票", "--ext", "md", "--path", "/tmp/demo"]),
            LaunchRequest {
                query: Some("发票".into()),
                path: Some("/tmp/demo".into()),
                ext: Some("md".into()),
            }
        );
    }

    #[test]
    fn cli_accepts_inline_value_form() {
        assert_eq!(
            args(&["--search=发票", "--ext=md"]),
            LaunchRequest {
                query: Some("发票".into()),
                ext: Some("md".into()),
                path: None,
            }
        );
    }

    #[test]
    fn cli_missing_value_is_not_the_next_flag() {
        // `--search` 没有值时不能把 `--ext` 当成关键词吃掉。
        assert_eq!(
            args(&["--search", "--ext", "md"]),
            LaunchRequest {
                ext: Some("md".into()),
                ..LaunchRequest::default()
            }
        );
    }

    #[test]
    fn cli_ignores_unknown_flags_and_bare_words() {
        assert!(args(&["--flag=value", "--deep-link", "some/file.txt"]).is_empty());
    }

    #[test]
    fn cli_normalizes_blank_and_dotted_values() {
        assert!(args(&["--search", "   "]).is_empty());
        assert_eq!(
            args(&["--ext", ".MD"]).ext.as_deref(),
            Some("md"),
            "扩展名按筛选器的口径归一：无点、小写"
        );
        assert_eq!(args(&["--path", "  /tmp  "]).path.as_deref(), Some("/tmp"));
    }

    // ---- URL ----

    #[test]
    fn url_parses_all_three_params() {
        assert_eq!(
            from_url("rstxt://search?q=%E5%8F%91%E7%A5%A8&path=%2Ftmp%2Fdemo&ext=md").unwrap(),
            LaunchRequest {
                query: Some("发票".into()),
                path: Some("/tmp/demo".into()),
                ext: Some("md".into()),
            }
        );
    }

    #[test]
    fn url_without_params_is_an_empty_request() {
        // 动作合法但没带参数：不是错误，只是没有要预填的东西。
        assert!(from_url("rstxt://search").unwrap().is_empty());
        assert!(from_url("rstxt://search?q=&ext=").unwrap().is_empty());
    }

    #[test]
    fn url_decodes_percent_and_plus_encoding() {
        let request = from_url("rstxt://search?q=a+b%20c%26d").unwrap();
        assert_eq!(request.query.as_deref(), Some("a b c&d"));
    }

    #[test]
    fn url_rejects_a_foreign_scheme() {
        assert_eq!(
            from_url("https://example.com/search?q=x"),
            Err(LaunchError::WrongScheme("https".into()))
        );
    }

    #[test]
    fn url_rejects_a_missing_action() {
        assert_eq!(from_url("rstxt://"), Err(LaunchError::MissingAction));
        assert_eq!(from_url("rstxt:///?q=x"), Err(LaunchError::MissingAction));
    }

    #[test]
    fn url_rejects_an_unknown_action() {
        assert_eq!(
            from_url("rstxt://open?q=x"),
            Err(LaunchError::UnknownAction("open".into()))
        );
    }

    #[test]
    fn url_rejects_something_that_is_not_a_url() {
        let error = from_url("rstxt search").unwrap_err();
        assert_eq!(error.code(), "launch:malformed_url");
        assert!(!error.detail().is_empty(), "解析失败要带上原因");
    }

    // ---- 两个来源 → 同一个结构 ----

    #[test]
    fn cli_and_url_map_to_the_same_request() {
        let from_cli = args(&["--search", "发票", "--ext", "md", "--path", "/tmp/demo"]);
        let from_scheme =
            from_url("rstxt://search?q=%E5%8F%91%E7%A5%A8&ext=md&path=%2Ftmp%2Fdemo").unwrap();
        assert_eq!(from_cli, from_scheme);
    }

    #[test]
    fn launch_message_serializes_with_a_kind_tag() {
        let search = serde_json::to_value(LaunchMessage::Search(LaunchRequest {
            query: Some("发票".into()),
            path: None,
            ext: None,
        }))
        .unwrap();
        assert_eq!(search["kind"], "search");
        assert_eq!(search["query"], "发票");
        assert_eq!(search["path"], serde_json::Value::Null);

        let error = serde_json::to_value(LaunchMessage::from_error(&LaunchError::UnknownAction(
            "open".into(),
        )))
        .unwrap();
        assert_eq!(error["kind"], "error");
        assert_eq!(error["code"], "launch:unknown_action");
        assert_eq!(error["detail"], "open");
    }

    #[test]
    fn empty_request_has_nothing_to_prefill() {
        assert!(LaunchRequest::default().is_empty());
        assert!(args(&[]).is_empty());
    }

    // ---- argv 漏斗（#121）----

    fn argv(raw: &[&str]) -> LaunchMessage {
        parse_argv(raw.iter().map(|s| s.to_string()))
    }

    #[test]
    fn argv_parses_a_url_token() {
        assert_eq!(
            argv(&["rsTxtSearcher", "rstxt://search?q=%E6%8A%A5%E5%91%8A&ext=md"]),
            LaunchMessage::Search(LaunchRequest {
                query: Some("报告".into()),
                path: None,
                ext: Some("md".into()),
            })
        );
    }

    #[test]
    fn argv_prefers_url_over_flags() {
        // URL 与 flag 同时出现 → URL 优先，--search 的值被忽略。
        assert_eq!(
            argv(&[
                "rsTxtSearcher",
                "--search",
                "被忽略",
                "rstxt://search?q=%E6%8A%A5%E5%91%8A",
            ]),
            LaunchMessage::Search(LaunchRequest {
                query: Some("报告".into()),
                path: None,
                ext: None,
            })
        );
    }

    #[test]
    fn argv_reports_invalid_urls_as_launch_errors() {
        assert_eq!(
            argv(&["rsTxtSearcher", "rstxt://open?q=x"]),
            LaunchMessage::Error {
                code: "launch:unknown_action".into(),
                detail: "open".into(),
            }
        );
        assert_eq!(
            argv(&["rstxt://"]),
            LaunchMessage::Error {
                code: "launch:missing_action".into(),
                detail: "".into(),
            }
        );
    }

    #[test]
    fn argv_without_url_falls_back_to_from_args() {
        // 无 URL → 行为与既有 from_args 完全一致。
        assert_eq!(
            argv(&["rsTxtSearcher", "--search", "发票", "--ext", "md"]),
            LaunchMessage::Search(args(&["--search", "发票", "--ext", "md"]))
        );
    }

    #[test]
    fn argv_empty_and_paramless_url_are_empty_searches() {
        assert_eq!(argv(&[]), LaunchMessage::Search(LaunchRequest::default()));
        assert_eq!(
            argv(&["rstxt://search"]),
            LaunchMessage::Search(LaunchRequest::default())
        );
    }
}
