use rstxt_service::scanner::ScanProgress;
use rstxt_service::service::ServiceStatus;
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::launch::{self, LaunchMessage};
use super::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct ProgressOut {
    pub files_seen: u64,
    /// 候选文件总数（票 #209）：`None` 序列化为 `null`，前端据此保持
    /// indeterminate 跑马灯；`Some(n)` 切确定式填充。空目录是 `Some(0)`。
    pub files_total: Option<u64>,
    pub files_indexed: u64,
    pub files_skipped: u64,
    pub files_removed: u64,
    pub files_failed: u64,
    /// Files met this pass with no extractor (票 #98) — never folded into
    /// `files_failed`.
    pub files_unsupported: u64,
    pub unsupported_exts: u64,
    pub files_unsupported_removed: u64,
    pub elapsed_secs: f64,
    pub eta_secs: Option<f64>,
    pub done: bool,
    /// #345: pass ended through a cancel point (user cancel or shutdown).
    pub cancelled: bool,
    /// #348: true for a cancellable full scan round, false for plugin
    /// old-file re-extraction progress reusing the same event.
    pub cancellable: bool,
}

impl From<&ScanProgress> for ProgressOut {
    fn from(p: &ScanProgress) -> Self {
        ProgressOut {
            files_seen: p.files_seen,
            files_total: p.files_total,
            files_indexed: p.files_indexed,
            files_skipped: p.files_skipped,
            files_removed: p.files_removed,
            files_failed: p.files_failed,
            files_unsupported: p.files_unsupported,
            unsupported_exts: p.unsupported_exts,
            files_unsupported_removed: p.files_unsupported_removed,
            elapsed_secs: p.elapsed.as_secs_f64(),
            eta_secs: p.eta.map(|d| d.as_secs_f64()),
            done: p.done,
            cancelled: p.cancelled,
            cancellable: p.cancellable,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StatusOut {
    pub state: String,
    pub progress: Option<ProgressOut>,
    /// Rows in meta.db with `status = failed` — the failure pipeline's
    /// headline number (票 #41); the detail list comes from `failed_files`.
    pub failed_total: usize,
    /// Files with no extractor, and how many extensions that covers (票 #98).
    /// They are a separate ledger: the sum is never the failure count.
    pub unsupported_total: usize,
    pub unsupported_exts: usize,
}

impl StatusOut {
    /// Snapshot needs the failure and coverage counts, which live in the
    /// registry, not in `ServiceStatus` — so they are injected here instead of
    /// faked.
    pub fn new(
        status: &ServiceStatus,
        failed_total: usize,
        unsupported: (usize, usize),
    ) -> Self {
        let (unsupported_total, unsupported_exts) = unsupported;
        match status {
            ServiceStatus::Idle => StatusOut {
                state: "idle".into(),
                progress: None,
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
            ServiceStatus::Watching => StatusOut {
                state: "watching".into(),
                progress: None,
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
            ServiceStatus::WatchingOff => StatusOut {
                state: "watchingOff".into(),
                progress: None,
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
            ServiceStatus::Scanning(p) => StatusOut {
                state: "scanning".into(),
                progress: Some(ProgressOut::from(p)),
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
        }
    }
}

/// 前端 boot 时取走冷启动的唤起请求（`--search` / `--ext` / `--path` 或一条
/// `rstxt://` URL，票 #116）。取走即标记前端就绪：此后的唤起走 `launch_request`
/// 事件，不再存起来 —— 冷启动那一刻前端还没监听者，emit 出去的事件会被丢掉。
#[tauri::command]
pub fn pending_launch(app: AppHandle) -> Option<LaunchMessage> {
    launch::take_pending(&app)
}

#[tauri::command]
pub fn ping() -> String {
    "pong".to_string()
}

/// 后端编译目标平台（票 #122）。设置页据此决定「开机自启」开关显隐，替代不可靠的
/// `navigator.userAgent` 嗅探。返回 `std::env::consts::OS`（"windows" / "macos" /
/// "linux" …）—— 是编译期常量（二进制的编译目标），不是运行时探测。
#[tauri::command]
pub fn platform() -> &'static str {
    std::env::consts::OS
}

/// 后端编译目标 CPU 架构（`std::env::consts::ARCH`，如 "aarch64" / "x86_64"）。
/// 与 `platform()` 同源，供前端区分 Apple Silicon 与 Intel Mac 的离线包可用性。
#[tauri::command]
pub fn arch() -> &'static str {
    std::env::consts::ARCH
}

/// #170 全局热键前置冲突检测（advisory，**不阻断保存**；最终裁决仍是
/// `hotkey::apply`）。纯判定（解析 / 静态表 / 当前绑定短路）在
/// `hotkey::classify`，这里把 `hotkey::check` 的结果原样透传给前端。
///
/// `async`（与 [`config_set`] 同理，票 #55）：探针要经插件的 `run_main_thread`
/// 派发，留在 worker 线程才不会占住 UI 线程，也不会与持有同一把子系统锁的
/// `apply` 抢主线程而死锁。
#[tauri::command]
pub async fn hotkey_check(app: AppHandle, accelerator: String) -> crate::hotkey::CheckOutcome {
    crate::hotkey::check(&app, &accelerator)
}

/// Read back the live OS autostart state (票 #115): reflects a login item the
/// user added or removed by hand, not a remembered flag.
#[tauri::command]
pub fn autostart_get(app: AppHandle) -> Result<bool, String> {
    crate::autostart::is_enabled(&app)
}

/// Turn OS autostart on/off immediately (票 #115); idempotent.
#[tauri::command]
pub fn autostart_set(app: AppHandle, enabled: bool) -> Result<(), String> {
    crate::autostart::set_enabled(&app, enabled)
}

#[tauri::command]
pub fn service_status(state: State<'_, AppState>) -> Result<StatusOut, String> {
let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let (status, failed_total, unsupported) = match slot.as_ref() {
        Some(s) => (
            s.status(),
            s.failed_count().unwrap_or(0),
            s.unsupported_totals().unwrap_or((0, 0)),
        ),
        None => (ServiceStatus::Idle, 0, (0, 0)),
    };
    Ok(StatusOut::new(&status, failed_total, unsupported))
}

/// Restart the process so `setup_state` re-resolves the data dir chain
/// (ADR-0002 step 5). Never returns, so the invoke promise stays pending
/// by design — the frontend must not treat that as an error.
#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dto_maps_progress_and_status() {
        let p = ScanProgress {
            elapsed: std::time::Duration::from_secs(3),
            eta: Some(std::time::Duration::from_secs(9)),
            done: true,
            ..Default::default()
        };
        let out = ProgressOut::from(&p);
        assert_eq!(out.elapsed_secs, 3.0);
        assert_eq!(out.eta_secs, Some(9.0));
        assert!(out.done);
        assert!(!out.cancelled);
        assert!(out.cancellable, "full scan progress is cancellable");
        let cancelled = ProgressOut::from(&ScanProgress {
            cancelled: true,
            ..Default::default()
        });
        assert!(cancelled.cancelled);
        assert!(cancelled.cancellable);
        // #348: plugin re-extract progress carries the same DTO shape but
        // marks itself non-cancellable on every tick.
        let reextract = ProgressOut::from(&ScanProgress {
            cancellable: false,
            files_total: Some(3),
            ..Default::default()
        });
        assert!(!reextract.cancellable);
        assert_eq!(reextract.files_total, Some(3));
        let st = StatusOut::new(&ServiceStatus::Scanning(p), 3, (5, 2));
        assert_eq!(st.state, "scanning");
        assert!(st.progress.is_some());
        assert_eq!(
            StatusOut::new(&ServiceStatus::Watching, 0, (0, 0)).state,
            "watching"
        );
        // 票 #99: watcher switched off — a distinct state instead of claiming
        // 监控中 / "Watching" while events go unheeded.
        assert_eq!(
            StatusOut::new(&ServiceStatus::WatchingOff, 0, (0, 0)).state,
            "watchingOff"
        );
        assert_eq!(StatusOut::new(&ServiceStatus::Idle, 0, (0, 0)).state, "idle");
        // The failure count rides along with the status snapshot (票 #41), and it
        // must not depend on whether a scan is running.
        assert_eq!(st.failed_total, 3);
        assert_eq!(
            StatusOut::new(&ServiceStatus::Idle, 7, (0, 0)).failed_total,
            7,
            "idle state still reports failures"
        );
        // 票 #98: coverage rides along on its own fields — never folded into
        // `failed_total`, and reported even when nothing failed.
        assert_eq!(st.unsupported_total, 5);
        assert_eq!(st.unsupported_exts, 2);
        let covered = StatusOut::new(&ServiceStatus::Idle, 0, (9, 4));
        assert_eq!(covered.failed_total, 0);
        assert_eq!(covered.unsupported_total, 9);
        assert_eq!(covered.unsupported_exts, 4);
    }
}
