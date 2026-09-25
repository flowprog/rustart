//! 启动行为（feat.md §6）：外壳启动 / 管理员启动 / 打开文件位置。

use std::path::Path;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// ShellExecuteW 返回 HINSTANCE：错误时为 ≤32 的小整数值。
/// 返回 (错误描述, 最后错误码)。
/// `dir` 为工作目录；None 时 Shell 会沿用本进程的当前目录，
/// 被启动程序会以 rustart 所在目录运行，因此常规启动应传入目标自身所在目录。
#[inline]
fn shell_run(verb_runas: bool, file: &HSTRING, args: &HSTRING, dir: Option<&HSTRING>) -> Result<u32, String> {
    let verb = if verb_runas { w!("runas") } else { w!("open") };
    // 可选 PCWSTR 参数只接受 Option<&PCWSTR>（None 推断出的类型），先建再借用
    let dir = dir.map(|d| PCWSTR::from_raw(d.as_ptr()));
    let code = unsafe { ShellExecuteW(None, verb, file, args, dir.as_ref(), SW_SHOWNORMAL).0 as isize };
    let last_err = unsafe { GetLastError().0 };
    if code > 32 {
        Ok(last_err)
    } else {
        Err(format!("错误码 {code}"))
    }
}

fn path_hstring(p: &Path) -> HSTRING {
    HSTRING::from(p.to_string_lossy().as_ref())
}

/// 以系统外壳方式启动目标（兼容需要 UAC 提权的程序清单），携带快捷方式参数（feat.md §6.1）。
pub fn shell_launch(target: &Path, arguments: &str) -> Result<(), String> {
    if !target.exists() {
        return Err(format!("启动失败：文件不存在 {}", target.display()));
    }
    let args = HSTRING::from(arguments);
    // 工作目录用目标所在目录，避免被启动程序继承 rustart 的当前目录
    let dir = target.parent().map(path_hstring);
    shell_run(false, &path_hstring(target), &args, dir.as_ref())
        .map(|_| ())
        .map_err(|e| format!("启动失败：{e}"))
}

/// 以管理员身份启动（feat.md §6.2）。
/// 用户在 UAC 确认框点「否」视为正常取消，返回 Ok。
pub fn shell_launch_admin(target: &Path, arguments: &str) -> Result<(), String> {
    if !target.exists() {
        return Err(format!("启动失败：文件不存在 {}", target.display()));
    }
    let args = HSTRING::from(arguments);
    // 工作目录用目标所在目录，避免被启动程序继承 rustart 的当前目录
    let dir = target.parent().map(path_hstring);
    match shell_run(true, &path_hstring(target), &args, dir.as_ref()) {
        Ok(_) => Ok(()),
        // SE_ERR_ACCESSDENIED(5) + ERROR_CANCELLED(1223) = 用户取消 UAC，不算错误
        Err(e) if e.contains("错误码 5") => Ok(()),
        Err(e) => Err(format!("以管理员身份启动失败：{e}")),
    }
}

/// 通过 AUMID 启动应用（feat.md §6）：UWP/MSIX 应用，以及 Win32 经
/// AppKeyStore 注册的开始菜单应用（如 `Devolutions.UniGetUI`）。
/// 通过 `shell:AppsFolder` 命名空间解析 AppID；
/// UWP AUMID 形如 `PackageFamilyName!AppId`，
/// 如 `Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`。
/// UWP 应用沙箱运行，不支持 `runas`（管理员提权），右键菜单应隐藏该项。
pub fn shell_launch_uwp(aumid: &str) -> Result<(), String> {
    let target = HSTRING::from(format!("shell:AppsFolder\\{aumid}"));
    let code =
        unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL).0 as isize };
    if code > 32 {
        Ok(())
    } else {
        Err(format!("启动 UWP 应用失败：错误码 {code}"))
    }
}

/// 在资源管理器中打开并选中目标文件（feat.md §6.3）。
pub fn open_file_location(target: &Path) -> Result<(), String> {
    if !target.exists() {
        return Err(format!("文件不存在：{}", target.display()));
    }
    let select_arg = HSTRING::from(format!("/select,\"{}\"", target.display()));
    let explorer = w!("explorer.exe");
    let code =
        unsafe { ShellExecuteW(None, w!("open"), explorer, &select_arg, None, SW_SHOWNORMAL).0 as isize };
    if code > 32 {
        Ok(())
    } else {
        Err(format!("打开文件位置失败：错误码 {code}"))
    }
}
