//! 托盘常驻（feat.md §1.2）：图标 + 悬浮提示 + 右键菜单（设置/显示窗口/退出）。
//!
//! 在 GPUI 主线程（消息泵所在线程）创建；菜单事件经 `events::send_event` 送回应用。

use crate::events::{send_event, AppEvent};
use std::sync::OnceLock;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

const TOOLTIP: &str = "rustart 快速启动器";

/// TrayIcon（Windows 实现）内含 Rc，非 Send/Sync；仅在主线程创建与持有，
/// 包装以满足 static 的 Sync 约束，不做任何跨线程访问。
#[allow(dead_code)]
struct SendableTray(TrayIcon);
unsafe impl Send for SendableTray {}
unsafe impl Sync for SendableTray {}

static TRAY: OnceLock<SendableTray> = OnceLock::new();
static MENU_IDS: OnceLock<(MenuId, MenuId, MenuId, MenuId, MenuId)> = OnceLock::new();

/// 初始化托盘（GPUI 主线程调用一次）。失败返回 Err（托盘是兜底交互，失败时记录但不致命）。
pub fn init() -> anyhow::Result<()> {
    let menu = Menu::new();
    // 自上而下：设置、重新扫描应用、显示窗口、关于、退出（feat.md §1.2）
    let settings = MenuItem::new("设置", true, None);
    let rescan = MenuItem::new("重新扫描应用", true, None);
    let show = MenuItem::new("显示窗口", true, None);
    let about = MenuItem::new("关于", true, None);
    let quit = MenuItem::new("退出", true, None);
    menu.append(&settings)?;
    menu.append(&rescan)?;
    menu.append(&show)?;
    menu.append(&about)?;
    menu.append(&quit)?;
    let _ = MENU_IDS.set((
        settings.id().clone(),
        rescan.id().clone(),
        show.id().clone(),
        about.id().clone(),
        quit.id().clone(),
    ));

    MenuEvent::set_event_handler(Some(|event: MenuEvent| {
        let Some((settings, rescan, show, about, quit)) = MENU_IDS.get() else { return };
        if event.id() == settings {
            send_event(AppEvent::TraySettings);
        } else if event.id() == rescan {
            send_event(AppEvent::TrayRescan);
        } else if event.id() == show {
            send_event(AppEvent::TrayShow);
        } else if event.id() == about {
            send_event(AppEvent::TrayAbout);
        } else if event.id() == quit {
            send_event(AppEvent::TrayQuit);
        }
    }));

    let icon = build_icon()?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(TOOLTIP)
        .with_icon(icon)
        .build()?;
    let _ = TRAY.set(SendableTray(tray));
    Ok(())
}

/// 托盘图标：直接从 exe 自身资源加载 32px（feat.md §9：exe / 主窗口 / 托盘
/// 共用同一套图标；build.rs 用 winresource 把 rustart.ico 以 ID 1 嵌入，
/// LoadImage 自动选 32px 尺寸，缺该尺寸时由 Windows 缩放）。
fn build_icon() -> anyhow::Result<tray_icon::Icon> {
    tray_icon::Icon::from_resource(1, Some((32, 32)))
        .map_err(|e| anyhow::anyhow!("加载托盘图标资源失败: {e}"))
}
