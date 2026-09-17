//! 平台事件（托盘/热键/文件拖入）→ GPUI 主循环的通道。

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use std::path::PathBuf;
use std::sync::OnceLock;

/// 从平台层送入应用层的事件。
#[derive(Debug)]
pub enum AppEvent {
    /// 全局热键按下（唤起/隐藏主窗口）
    HotkeyPressed,
    /// 托盘菜单「显示窗口」
    TrayShow,
    /// 托盘菜单「重新扫描应用」
    TrayRescan,
    /// 托盘菜单「设置」
    TraySettings,
    /// 托盘菜单「关于」
    TrayAbout,
    /// 托盘菜单「退出」
    TrayQuit,
    /// 拖入外部文件（feat.md §2.5）
    FilesDropped(Vec<PathBuf>),
    /// 在主窗口区域外完成了一次鼠标点击（== Esc 语义，feat.md §1.7）
    OutsideClick,
}

static SENDER: OnceLock<UnboundedSender<AppEvent>> = OnceLock::new();

/// 初始化事件通道，返回接收端（在 GPUI 主循环里消费）。
pub fn init_events() -> UnboundedReceiver<AppEvent> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let _ = SENDER.set(tx);
    rx
}

/// 任意线程安全发送事件（静默丢弃无接收方的发送）。
pub fn send_event(event: AppEvent) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.unbounded_send(event);
    }
}
