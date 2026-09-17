//! 区域外点击检测（feat.md §1.7）：点击主窗口外 == 按 Esc 隐藏。
//!
//! 只靠失焦事件不够：点击落在不抢焦点的窗口（桌面、置顶工具窗）上、
//! 或窗口本就不在前台（唤起时没抢到焦点）时，主窗口收不到 WM_ACTIVATE，
//! 失焦隐藏根本不触发，窗口只是被压到别的窗口后面。
//! 因此用 WH_MOUSE_LL 钩子全局监听鼠标：
//! - 按下发生在主窗口外 → 记下（不能立刻隐藏，用户可能是正拖文件进来）
//! - 松手时光标仍在主窗口外（不是拖放到本窗口）→ 通知应用层按 Esc 语义隐藏
//!
//! 回调在安装线程（GPUI 主线程）的消息泵里分发，只做查窗口/查坐标等
//! 微秒级操作，避免触发系统的低级钩子超时移除。

use crate::events::{send_event, AppEvent};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetWindowRect, SetWindowsHookExW, WH_MOUSE_LL,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

/// 按下发生在主窗口外、等待松手判定
static PENDING_OUTSIDE_DOWN: AtomicBool = AtomicBool::new(false);
/// 钩子句柄（随进程生命周期保活，无需卸载）
static HOOK: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        match wparam.0 as u32 {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                if !cursor_inside_main_window() {
                    PENDING_OUTSIDE_DOWN.store(true, Ordering::Relaxed);
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                if PENDING_OUTSIDE_DOWN.swap(false, Ordering::Relaxed)
                    && !cursor_inside_main_window()
                {
                    // 松手时光标仍在窗口外：不是拖放进来，按 Esc 语义隐藏。
                    // 按下与松手之间窗口可能已被隐藏（Esc/热键），事件处理侧自会兜底。
                    send_event(AppEvent::OutsideClick);
                }
            }
            _ => {}
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// 光标当前是否在主窗口矩形内（窗口不存在时视为不在）。
pub fn cursor_inside_main_window() -> bool {
    let Some(hwnd) = super::drop_files::find_window_by_title(crate::ui::MAIN_WINDOW_TITLE) else {
        return false;
    };
    let mut pt = POINT::default();
    let mut rc = RECT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_err() || GetWindowRect(hwnd, &mut rc).is_err() {
            return false;
        }
    }
    pt.x >= rc.left && pt.x < rc.right && pt.y >= rc.top && pt.y < rc.bottom
}

/// 在 GPUI 主线程安装全局鼠标钩子（回调由本线程消息泵分发）。
pub fn init() -> bool {
    match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) } {
        Ok(hook) => {
            HOOK.store(hook.0 as usize, Ordering::Relaxed);
            true
        }
        Err(_) => false,
    }
}
