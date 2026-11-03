//! 图标提取（feat.md §4.1）：从目标 exe 提取 32px 图标并转为 RGBA。
//!
//! 无透明通道的老式图标（整张 alpha=0）强制不透明。

use image::RgbaImage;
use std::mem::size_of;
use std::path::Path;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC,
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHFILEINFOW, SHGFI_FLAGS, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_PIDL,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
};
use windows::core::HSTRING;

/// 从 exe 文件提取 32px RGBA 图标；失败返回 None（跳过该条目，不影响整体）。
///
/// 优先 [`fresh_icon_rgba`] 直读 PE 图标组资源：`SHGetFileInfoW` 在同一进程内
/// 对同一路径会复用已提取的图标——应用替换 exe 换图后，重新扫描仍拿到旧图，
/// 直到进程重启。直读不到（exe 无图标组资源、路径超长等）再回退 Shell 取
/// 系统默认 exe 图标。
pub fn exe_icon_rgba(path: &Path) -> Option<RgbaImage> {
    fresh_icon_rgba(path).or_else(|| shell_icon_rgba(path))
}

/// 直读 exe 图标组资源的第一个图标（无任何缓存，永远是文件当前内容）。
fn fresh_icon_rgba(path: &Path) -> Option<RgbaImage> {
    unsafe {
        // PrivateExtractIconsW 的文件名参数是固定 260 宽字符缓冲区（NUL 结尾）
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
        if wide.len() >= 260 {
            return None; // 超长路径交给 Shell 兜底
        }
        let mut name = [0u16; 260];
        name[..wide.len()].copy_from_slice(&wide);
        let mut icons = [HICON::default()];
        // niconindex=0 取第一个图标组；请求 32×32 时系统在组内选最接近的尺寸；
        // flags=0 即 LR_DEFAULTCOLOR
        let n = PrivateExtractIconsW(&name, 0, 32, 32, Some(&mut icons), None, 0);
        if n != 1 || icons[0].0.is_null() {
            return None;
        }
        let result = hicon_to_rgba(icons[0]);
        let _ = DestroyIcon(icons[0]);
        result
    }
}

/// 经 Shell 提取图标（exe_icon_rgba 的兜底路径）。
fn shell_icon_rgba(path: &Path) -> Option<RgbaImage> {
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let file = HSTRING::from(path.to_string_lossy().as_ref());
        let flags = SHGFI_FLAGS(SHGFI_ICON.0 | SHGFI_LARGEICON.0);
        let ok = SHGetFileInfoW(
            &file,
            Default::default(),
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if ok == 0 || sfi.hIcon.0.is_null() {
            return None;
        }
        let result = hicon_to_rgba(sfi.hIcon);
        let _ = DestroyIcon(sfi.hIcon);
        result
    }
}

/// 从 UWP 应用（AUMID）提取 32px RGBA 图标。
///
/// UWP 应用没有传统可执行路径，`SHGetFileInfoW` 拿 AUMID 字符串取不到图标。
/// 这里先把 `shell:AppsFolder\AUMID` 通过 `SHParseDisplayName` 解析为 PIDL，
/// 再用 `SHGFI_PIDL` 标志调用 `SHGetFileInfoW` 让 Shell 从 AppsFolder 命名空间取图标。
pub fn uwp_icon_rgba(aumid: &str) -> Option<RgbaImage> {
    unsafe {
        let path = HSTRING::from(format!("shell:AppsFolder\\{aumid}"));
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let hr = SHParseDisplayName(&path, None, &mut pidl, 0, None);
        if hr.is_err() || pidl.is_null() {
            return None;
        }
        let mut sfi = SHFILEINFOW::default();
        let flags = SHGFI_FLAGS(SHGFI_ICON.0 | SHGFI_LARGEICON.0 | SHGFI_PIDL.0);
        // SHGFI_PIDL 时第一个参数实际是 PIDL 指针（C 中 LPCWSTR 类型双关）
        let ok = SHGetFileInfoW(
            windows::core::PCWSTR(pidl as *const u16),
            Default::default(),
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        let result = if ok == 0 || sfi.hIcon.0.is_null() {
            None
        } else {
            let r = hicon_to_rgba(sfi.hIcon);
            let _ = DestroyIcon(sfi.hIcon);
            r
        };
        // PIDL 由 CoTaskMem 分配，使用完必须释放
        CoTaskMemFree(Some(pidl as *const _ as *const core::ffi::c_void));
        result
    }
}

/// HICON → RGBA 像素（BGRA 顶向下 DIB → RGBA；全零 alpha 强制不透明）。
unsafe fn hicon_to_rgba(hicon: HICON) -> Option<RgbaImage> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;

        let mut bmp = BITMAP::default();
        if GetObjectW(
            info.hbmColor.into(),
            size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut _ as *mut _),
        ) == 0
        {
            free_iconinfo(&info);
            return None;
        }
        let width = bmp.bmWidth;
        let height = bmp.bmHeight;
        if width <= 0 || height <= 0 {
            free_iconinfo(&info);
            return None;
        }

        let hdc_screen = GetDC(None);
        let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // 顶向下
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0, // BI_RGB
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels: Vec<u8> = vec![0; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            hdc_mem,
            info.hbmColor,
            0,
            height as u32,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);
        free_iconinfo(&info);
        if lines <= 0 {
            return None;
        }

        // BGRA → RGBA，并处理无透明通道的老式图标
        let mut has_alpha = false;
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
            if px[3] != 0 {
                has_alpha = true;
            }
        }
        if !has_alpha {
            for px in pixels.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
        RgbaImage::from_raw(width as u32, height as u32, pixels)
    }
}

unsafe fn free_iconinfo(info: &ICONINFO) {
    unsafe {
        let _ = DeleteObject(info.hbmMask.into());
        let _ = DeleteObject(info.hbmColor.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 冒烟：直读主路径对真实系统 exe 应提取出 32px 图标
    #[test]
    fn fresh_extract_from_system_exe() {
        let notepad = std::path::PathBuf::from(
            std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()),
        )
        .join(r"System32\notepad.exe");
        let icon = fresh_icon_rgba(&notepad).expect("notepad.exe 应有图标");
        assert_eq!(icon.dimensions(), (32, 32));
    }
}
