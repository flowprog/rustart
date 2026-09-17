//! 拖入外部文件（feat.md §2.5）：接管 GPUI 窗口的 WM_DROPFILES。
//!
//! GPUI 不直接暴露 HWND 与外部拖放，这里通过窗口标题找到 HWND，
//! 打开 DragAcceptFiles 并子类化窗口过程，把文件列表送回应用事件通道。
//!
//! 此外，子类化过程会拦截 WM_SETCURSOR：GPUI 在窗口空白可拖动行上
//! 设置的 CursorStyle::Crosshair 会被渲染为系统纯十字（IDC_CROSS），
//! 这里把它替换为带四向箭头十字（IDC_SIZEALL），让悬停时即呈现
//! Windows 原生“可拖动”语义；按下进入系统移动循环时光标由系统管理，
//! 同样显示 IDC_SIZEALL，保持视觉连贯。

use crate::events::{send_event, AppEvent};
use std::sync::OnceLock;
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, DefSubclassProc, HDROP, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetCursor, GetCursorPos, GetWindowTextW, HCURSOR, IDC_CROSS, IDC_SIZEALL,
    IMAGE_CURSOR, LoadImageW, LR_DEFAULTSIZE, LR_SHARED, SendMessageW, SetCursor,
};

const WM_DROPFILES: u32 = 0x0233;
const WM_NCLBUTTONDOWN: u32 = 0x00A1;
const WM_SETCURSOR: u32 = 0x0020;
const HTCAPTION: usize = 0x2;
const SUBCLASS_ID: usize = 0x5271; // 任意固定 id

/// 通过标题栏拖动无边框窗口（feat.md §1.3）。
///
/// gpui 的 `start_window_move` 在 Windows 上是空实现（仅 Wayland/X11），
/// 这里用经典技巧：ReleaseCapture 后向窗口发送 WM_NCLBUTTONDOWN(HTCAPTION)，
/// 进入系统原生移动循环（feat：按住标题行拖动，光标显示移动十字）。
pub fn begin_window_drag(title: &str) -> bool {
    let Some(hwnd) = find_window_by_title(title) else { return false };
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return false;
        }
        let _ = ReleaseCapture();
        // lParam 为屏幕坐标（低 16 位 x，高 16 位 y）
        let lparam = ((pt.y as isize) << 16) | (pt.x as isize & 0xFFFF);
        SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION)), Some(LPARAM(lparam)));
    }
    true
}

/// 按窗口标题查找顶级窗口（GPUI 不暴露 HWND，用标题定位）。
///
/// 注意不能用 FindWindowW：它对 GPUI 创建的窗口（Zed::Window 类 +
/// DirectComposition 扩展样式）匹配不到——窗口文本精确等于标题、
/// EnumWindows 也枚举得到，FindWindowW 却返回空。必须逐窗口比对。
pub fn find_window_by_title(title: &str) -> Option<HWND> {
    /// UTF-16 标题（无结尾 NUL）+ 结果槽
    struct Ctx {
        title: Vec<u16>,
        found: isize,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        let mut buf = [0u16; 128];
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
        if n > 0 && &buf[..n] == ctx.title.as_slice() {
            ctx.found = hwnd.0 as isize;
            return BOOL(0); // 找到即停止枚举
        }
        BOOL(1)
    }
    let mut ctx = Ctx {
        title: title.encode_utf16().collect(),
        found: 0,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    (ctx.found != 0).then(|| HWND(ctx.found as *mut _))
}

/// 子类化窗口过程：截获 WM_DROPFILES 与 WM_SETCURSOR。
unsafe extern "system" fn drop_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_SETCURSOR {
            // 先让 GPUI 处理：它会按当前 CursorStyle 调用 SetCursor（title-row
            // 上是 Crosshair → IDC_CROSS 纯十字）。
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            // 把纯十字替换为带四向箭头十字，使悬停于空白可拖动行时光标即显示
            // Windows 原生的“可拖动”形态；实际按下进入系统移动循环后由
            // Windows 自身管理光标，同样显示 IDC_SIZEALL。
            if GetCursor().0 == cross_cursor().0 {
                SetCursor(Some(size_all_cursor()));
            }
            return result;
        }
        if msg == WM_DROPFILES && wparam.0 != 0 {
            let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut files: Vec<std::path::PathBuf> = Vec::new();
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                if copied > 0 {
                    let path = String::from_utf16_lossy(&buf[..copied as usize]);
                    files.push(std::path::PathBuf::from(path));
                }
            }
            DragFinish(hdrop);
            // 只接受真实存在的文件（忽略文件夹与无效路径），多文件去重
            let mut seen = std::collections::HashSet::new();
            files.retain(|p| {
                std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
                    && seen.insert(p.to_string_lossy().to_lowercase())
            });
            if !files.is_empty() {
                send_event(AppEvent::FilesDropped(files));
            }
            LRESULT(0)
        } else {
            DefSubclassProc(hwnd, msg, wparam, lparam)
        }
    }
}

/// 为主窗口启用文件拖入（GPUI 主线程调用；窗口须已创建完成）。
pub fn install_for_window(title: &str) -> bool {
    let Some(hwnd) = find_window_by_title(title) else {
        return false;
    };
    unsafe {
        DragAcceptFiles(hwnd, true);
        SetWindowSubclass(hwnd, Some(drop_subclass_proc), SUBCLASS_ID, 0).as_bool()
    }
}

/// 用 LR_SHARED 加载系统共享光标句柄。
/// 与 GPUI 内部 `load_cursor` 采用相同加载方式，对同一 IDC_* 返回同一句柄，
/// 因此可直接与 `GetCursor()` 返回值比较以识别当前光标。
fn load_shared_cursor(idc: PCWSTR) -> HCURSOR {
    unsafe {
        let handle = LoadImageW(None, idc, IMAGE_CURSOR, 0, 0, LR_DEFAULTSIZE | LR_SHARED)
            .unwrap_or_default();
        HCURSOR(handle.0)
    }
}

/// `HCURSOR` 的 Send/Sync 包装：句柄本身是只读、进程级共享的系统资源，
/// 跨线程只读访问安全，但裸指针本身不实现 Send/Sync，需手动声明。
#[derive(Copy, Clone)]
struct SafeCursor(HCURSOR);
unsafe impl Send for SafeCursor {}
unsafe impl Sync for SafeCursor {}

/// 缓存的 IDC_CROSS（纯十字）句柄，用于识别 GPUI 设置的 Crosshair 光标。
fn cross_cursor() -> HCURSOR {
    static CROSS: OnceLock<SafeCursor> = OnceLock::new();
    CROSS.get_or_init(|| SafeCursor(load_shared_cursor(IDC_CROSS))).0
}

/// 缓存的 IDC_SIZEALL（带四向箭头十字）句柄，用于覆盖纯十字显示。
fn size_all_cursor() -> HCURSOR {
    static SIZEALL: OnceLock<SafeCursor> = OnceLock::new();
    SIZEALL.get_or_init(|| SafeCursor(load_shared_cursor(IDC_SIZEALL))).0
}
