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
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::HSTRING;

/// 从 exe 文件提取 32px RGBA 图标；失败返回 None（跳过该条目，不影响整体）。
pub fn exe_icon_rgba(path: &Path) -> Option<RgbaImage> {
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
