//! 命令行参数 / `rstxt://` URL scheme / 单实例转发骨架 —— 真实解析在票 #116
//! 实现（ADR-0005 决策 1 / 4）。
//!
//! 本票只固化一次唤起请求的形状：`--search` / `--ext` 与
//! `rstxt://search?q=…&path=…&ext=…` 都归一成 [`LaunchRequest`]，不解析任何来源。

use tauri::AppHandle;

/// 一次唤起请求：三个参数都可选（纯冷启动时全空）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchRequest {
    pub query: Option<String>,
    pub path: Option<String>,
    pub ext: Option<String>,
}

impl LaunchRequest {
    /// 骨架阶段没有参数来源，恒为空请求。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 三项都缺席 = 纯冷启动，没有要预填的搜索。
    pub fn is_empty(&self) -> bool {
        self.query.is_none() && self.path.is_none() && self.ext.is_none()
    }
}

/// 占位：票 #116 接冷启动参数、URL scheme 与第二实例转发。
pub fn handle(_app: &AppHandle, request: LaunchRequest) {
    // 骨架阶段没有参数来源，请求恒为空。
    if !request.is_empty() {
        // 票 #116：转发 argv / `rstxt://` URL / 第二实例参数并预填 UI。
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_request_has_nothing_to_prefill() {
        let request = LaunchRequest::empty();
        assert!(request.is_empty());
        assert_eq!(request, LaunchRequest::default());
    }

    #[test]
    fn any_field_makes_the_request_non_empty() {
        for request in [
            LaunchRequest {
                query: Some("发票".into()),
                ..LaunchRequest::default()
            },
            LaunchRequest {
                path: Some("/tmp".into()),
                ..LaunchRequest::default()
            },
            LaunchRequest {
                ext: Some("pdf".into()),
                ..LaunchRequest::default()
            },
        ] {
            assert!(!request.is_empty());
        }
    }
}
