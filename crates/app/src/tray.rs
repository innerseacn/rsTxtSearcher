//! 托盘常驻骨架 —— 真实菜单在票 #114 实现（ADR-0005 决策 5）。
//!
//! 骨架期这些项只被单测引用；#114 接线后移除本模块的 `allow(dead_code)`。
//! 本票不创建托盘图标、不加菜单项，注册插件也不产生托盘。
#![allow(dead_code)] // 骨架期：真实接线在后续票，接线后删除本行

use tauri::AppHandle;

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

/// 占位：票 #114 在这里创建托盘图标与菜单。
pub fn setup(_app: &AppHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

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
}
