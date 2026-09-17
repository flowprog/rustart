//! Windows 平台集成层。
//!
//! 单实例、工作区查询等基础能力。其余拆分在子模块：
//! launcher（启动）、icons（图标提取）、autostart（开机自启）、
//! ime（输入法自动切换）、tray（托盘）、hotkey（全局热键）、drop_files（拖入）。

pub mod autostart;
pub mod drop_files;
pub mod hotkey;
pub mod icons;
pub mod ime;
pub mod launcher;
pub mod outside_click;
pub mod tray;

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, RECT};
use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, LOGPIXELSX};
use windows::Win32::System::Threading::{AttachThreadInput, CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId,
    MessageBoxW, SetForegroundWindow, SetWindowPos, SystemParametersInfoW, HWND_NOTOPMOST,
    HWND_TOPMOST, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_ACTION,
};

/// 左键当前是否按下（失焦时判断用户是否正在从资源管理器拖文件）。
pub fn left_mouse_down() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 }
}

/// 任一鼠标键（左/右/中）当前是否按下。
/// 用于区分「真实点击导致的失焦」（必有按键按下）与「其他程序抢焦点」。
pub fn any_mouse_down() -> bool {
    unsafe {
        GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
            || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0
            || GetAsyncKeyState(VK_MBUTTON.0 as i32) < 0
    }
}

/// 热键线程调用：把前台权限让给本进程（异步唤起时否则会被系统拦住）。
pub fn allow_set_foreground() {
    let _ = unsafe { AllowSetForegroundWindow(u32::MAX) };
}

/// 简单信息弹窗（后台线程弹出 MessageBox，不阻塞主线程消息泵）。
pub fn info_popup(title: &str, message: &str) {
    let title = title.to_string();
    let message = message.to_string();
    std::thread::spawn(move || unsafe {
        let text = HSTRING::from(message.as_str());
        let caption = HSTRING::from(title.as_str());
        let _ = MessageBoxW(None, &text, &caption, MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
    });
}

/// 把已存在的主窗口拉到最前（失焦隐藏后热键唤起常被别的进程挡住）。
pub fn force_foreground_by_title(title: &str) {
    let Some(hwnd) = drop_files::find_window_by_title(title) else {
        return;
    };
    unsafe {
        let fg = GetForegroundWindow();
        let fg_tid = GetWindowThreadProcessId(fg, None);
        let this_tid = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != this_tid && AttachThreadInput(this_tid, fg_tid, true).as_bool();
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(this_tid, fg_tid, false);
        }
    }
}

/// 单实例检查（feat.md §1.6）：已有一个实例在运行时返回 false（本次静默退出）。
pub fn is_first_instance() -> bool {
    unsafe {
        match CreateMutexW(None, false, w!("Local\\rustart-single-instance")) {
            Ok(_handle) => {
                // 命名互斥体随句柄存活到进程退出（不调用 CloseHandle 即可保活）。
                GetLastError() != ERROR_ALREADY_EXISTS
            }
            Err(_) => true, // 创建失败时放行，不影响可用性
        }
    }
}

/// 主显示器系统 DPI 相对 96 的缩放（逻辑像素换算用）。
pub fn primary_scale_factor() -> f32 {
    unsafe {
        let hdc = GetDC(None);
        let dpi = GetDeviceCaps(Some(hdc), LOGPIXELSX);
        let _ = ReleaseDC(None, hdc);
        if dpi <= 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }
}

/// 主显示器工作区（去掉任务栏），失败时退化为 1920x1040。
pub fn work_area() -> (f64, f64, f64, f64) {
    let mut rect = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SYSTEM_PARAMETERS_INFO_ACTION(0x0030), // SPI_GETWORKAREA
            0,
            Some(&mut rect as *mut _ as *mut _),
            Default::default(),
        )
        .is_ok()
    };
    if ok {
        (
            rect.left as f64,
            rect.top as f64,
            (rect.right - rect.left) as f64,
            (rect.bottom - rect.top) as f64,
        )
    } else {
        (0.0, 0.0, 1920.0, 1040.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_area_returns_sane_value() {
        let (x, y, w, h) = work_area();
        assert!(w >= 640.0 && h >= 480.0);
        assert!(x.abs() < 100_000.0 && y.abs() < 100_000.0);
    }
}
