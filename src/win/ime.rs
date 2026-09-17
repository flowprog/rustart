//! 输入法自动切换（feat.md §1.5）。
//!
//! 窗口获得焦点后调用：若 IME 开启且处于中文输入模式，模拟一次 Shift 切到英文。
//! 检测不到状态时不动作（宁可漏切，不能误切）。去抖由调用方负责。

use windows::Win32::Foundation::{GetLastError, WPARAM};
use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, VIRTUAL_KEY, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, SendMessageW, WM_IME_CONTROL,
};

const IMC_GETOPENSTATUS: usize = 0x0005;
const IMC_GETCONVERSIONMODE: usize = 0x0001;
/// 常见中文 IME 的 native（中文）转换模式值；0 为 alphanumeric（英文）
const CONVERSION_MODE_NATIVE: isize = 1;
const VK_SHIFT: u16 = 0x10;

fn wparam(v: usize) -> WPARAM {
    WPARAM(v)
}

/// 检测当前 IME 是否处于「开启 + 中文模式」。
fn ime_is_chinese_mode() -> Option<bool> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None; // 无前台窗口 → 不动作
        }
        let ime_wnd = ImmGetDefaultIMEWnd(fg);
        if ime_wnd.0.is_null() {
            return None; // 检测不到 → 不动作
        }
        let open = SendMessageW(ime_wnd, WM_IME_CONTROL, Some(wparam(IMC_GETOPENSTATUS)), None).0;
        if open == 0 {
            return Some(false); // IME 关闭 → 不操作
        }
        let mode =
            SendMessageW(ime_wnd, WM_IME_CONTROL, Some(wparam(IMC_GETCONVERSIONMODE)), None).0;
        Some(mode == CONVERSION_MODE_NATIVE)
    }
}

/// 模拟一次 Shift 按下+抬起（多数中文 IME 以此切换中英文）。
fn send_shift_once() {
    let shift = KEYBDINPUT {
        wVk: VIRTUAL_KEY(VK_SHIFT),
        wScan: 0,
        dwFlags: Default::default(),
        time: 0,
        dwExtraInfo: 0,
    };
    let up = KEYBDINPUT { dwFlags: KEYEVENTF_KEYUP, ..shift };
    let inputs = [
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: shift } },
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: up } },
    ];
    unsafe {
        let sent = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        if sent != 2 {
            let _ = GetLastError();
        }
    }
}

/// 入口：若 IME 开启且处于中文输入模式，模拟一次 Shift 切到英文。
/// 发送前重新检测（由本函数保证），检测不到状态时不动作。
pub fn switch_to_english_if_chinese() {
    match ime_is_chinese_mode() {
        Some(true) => send_shift_once(),
        _ => {}
    }
}
