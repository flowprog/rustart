//! 开始菜单程序枚举（feat.md §4）。
//!
//! - 递归扫描公共与用户开始菜单目录，以及公共与用户桌面下的 `*.lnk`
//! - 解析目标路径与参数（环境变量展开）；解析失败的条目跳过；
//!   LinkInfo 路径含非 ASCII 时绕过 lnk crate 的有损解码，
//!   按规范重读原始字节（Unicode=UTF-16、ANSI=系统代码页）；
//!   lnk crate 拿不到路径时（目标只存在 ItemIDList 中、无 LinkInfo 的
//!   新式快捷方式，Windows 自带工具与部分安装器都这么建）走系统
//!   IShellLink 接口兜底解析
//! - 过滤：目标为空/不存在、非 `.exe`、名称以 uninstall/卸载开头
//! - 按目标全路径去重（不区分大小写），按名称本地化排序
//!
//! 桌面快捷方式是常见应用入口，不扫桌面会漏掉一批；用户桌面若被
//! OneDrive 重定向到 `%USERPROFILE%\OneDrive\Desktop` 也会一并覆盖。

use crate::model::{path_key, AppEntry, EntrySource};
use crate::pinyin_search::compare_names;
use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

/// Windows 进程创建标志：不创建控制台窗口。
/// GUI 应用启动 PowerShell 子进程时若不加此标志，会弹出一个黑终端窗口。
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// lnk crate 防御：它在部分畸形 .lnk 上会 panic（如 strings.rs 对无 NUL 终止符
// 的字符串 unwrap）。解析失败的条目应跳过而不影响整体（feat.md §4），
// 因此用 catch_unwind 捕获，并在解析期间静默预期内的 panic 输出。
// ---------------------------------------------------------------------------
mod panic_silence {
    use std::cell::Cell;
    use std::sync::Once;

    thread_local! {
        static SILENCED: Cell<bool> = const { Cell::new(false) };
    }

    static INSTALL: Once = Once::new();

    fn install() {
        INSTALL.call_once(|| {
            let default = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let silenced = SILENCED.with(|s| s.get());
                if !silenced {
                    default(info);
                }
            }));
        });
    }

    /// 在静默 panic 输出的前提下执行 `f`。
    pub fn with_silenced<R>(f: impl FnOnce() -> R) -> R {
        install();
        let prev = SILENCED.with(|s| s.replace(true));
        let result = f();
        SILENCED.with(|s| s.set(prev));
        result
    }
}

/// 展开路径中的 `%VAR%` 环境变量（纯 Rust 实现，便于测试）。
pub fn expand_env_vars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var = &after[..end];
            if let Ok(val) = std::env::var(var) {
                out.push_str(&val);
            } else {
                // 未定义的变量原样保留
                out.push_str(&rest[start..start + end + 2]);
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

/// 显示名称是否应被过滤（卸载器，feat.md §4）。
/// 只匹配**开头**为 uninstall/卸载的名称：真实卸载快捷方式遵循
/// "Uninstall X"/"卸载 X" 命名惯例；「Revo Uninstaller」这类产品名
/// 含 uninstall 但不以之开头，用包含匹配会误杀。
pub fn is_uninstaller_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.to_lowercase().starts_with("uninstall") || trimmed.starts_with("卸载")
}

/// 递归收集目录下所有 `.lnk` 文件（扩展名不区分大小写）。
/// 单个子目录读取失败时跳过该子目录，不影响整体。
pub fn walk_lnks(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_lnks(&path, out);
        } else if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// 扫描根目录：开始菜单（公共 + 当前用户）+ 桌面（公共 + 当前用户）。
/// 桌面快捷方式是用户常用应用的常见存放位置，不扫桌面会漏掉一批；
/// OneDrive 同步用户桌面会被重定向到 `%USERPROFILE%\OneDrive\Desktop`，需一并覆盖。
/// 返回实际存在的目录集合（不存在的会自动跳过）。
pub fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(program_data) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(app_data).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    // 公共桌面（All Users 桌面快捷方式）
    if let Ok(public) = std::env::var("PUBLIC") {
        let p = PathBuf::from(public).join("Desktop");
        if p.is_dir() {
            dirs.push(p);
        }
    }
    // 用户桌面（传统或 OneDrive 重定向）
    if let Some(d) = user_desktop() {
        dirs.push(d);
    }
    dirs
}

/// 探测当前用户桌面真实路径：优先 OneDrive\Desktop（OneDrive 同步用户），
/// 否则回退到传统 `%USERPROFILE%\Desktop`。仅返回实际存在的目录。
fn user_desktop() -> Option<PathBuf> {
    let userprofile = std::env::var("USERPROFILE").ok()?;
    let candidates = [
        PathBuf::from(&userprofile).join("OneDrive").join("Desktop"),
        PathBuf::from(&userprofile).join("Desktop"),
    ];
    for c in candidates {
        if c.is_dir() {
            return Some(c);
        }
    }
    None
}

/// 解析单个 .lnk：返回 (目标路径, 参数)。任何失败（含 lnk crate 内部 panic）
/// 返回 None（跳过该条目，不影响整体）。
pub fn parse_lnk(path: &Path) -> Option<(PathBuf, String)> {
    panic_silence::with_silenced(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let link = lnk::ShellLink::open(path).ok()?;
            let info = link.link_info().as_ref()?;
            let raw = raw_local_base_path(
                path,
                info.local_base_path_unicode().as_deref(),
                info.local_base_path().as_deref(),
            )?;
            let expanded = expand_env_vars(&raw);
            if expanded.trim().is_empty() {
                return None;
            }
            let args = link.arguments().clone().unwrap_or_default();
            Some((PathBuf::from(expanded), args))
        }))
        .ok()
        .flatten()
    })
    // lnk crate 只读 LinkInfo：目标只存在 ItemIDList 中的快捷方式（Windows
    // 自带工具、部分新式安装器创建）拿不到路径会被静默跳过，这里用系统
    // IShellLink 兜底——与资源管理器同一套解析逻辑。
    .or_else(|| shell_link_target(path))
}

/// 通过系统 IShellLink COM 接口解析 .lnk 的目标与参数（lnk crate 失败时的兜底）。
fn shell_link_target(path: &Path) -> Option<(PathBuf, String)> {
    use windows::core::{HSTRING, Interface};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    unsafe {
        // 扫描线程未必初始化过 COM。S_OK=本次初始化（用完需配对卸载）；
        // S_FALSE/RPC_E_CHANGED_MODE=线程上已初始化（含其他模式），直接可用；
        // 其余失败放弃兜底（返回 None，不影响整体扫描）。
        const RPC_E_CHANGED_MODE: i32 = -2_147_417_850; // 0x80010106
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.0 < 0 && hr.0 != RPC_E_CHANGED_MODE {
            return None;
        }
        let need_uninit = hr.0 == 0; // 仅 S_OK 时由本函数负责卸载

        let result: windows::core::Result<(String, String)> = (|| {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let persist: IPersistFile = link.cast()?;
            persist.Load(&HSTRING::from(path.to_string_lossy().as_ref()), STGM_READ)?;
            let mut file_buf = [0u16; 260];
            link.GetPath(&mut file_buf, std::ptr::null_mut(), 0)?;
            let mut args_buf = [0u16; 260];
            link.GetArguments(&mut args_buf)?;
            Ok((widestr_to_string(&file_buf), widestr_to_string(&args_buf)))
        })();
        if need_uninit {
            CoUninitialize();
        }
        let (file, args) = result.ok()?;
        if file.trim().is_empty() {
            return None; // 无目标（控制面板/运行/网页类快捷方式）
        }
        // 与主路径一致：展开 %VAR%；GetPath 默认不展开环境变量
        Some((PathBuf::from(expand_env_vars(&file)), args))
    }
}

/// NUL 结尾的 UTF-16 缓冲区转 String（无 NUL 时取到末尾，容错）。
fn widestr_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// 取 .lnk 的本地目标路径（未展开环境变量）。
///
/// lnk crate 对 LinkInfo 路径的解码是有损的：Unicode 路径（文件中为 UTF-16）
/// 与 ANSI 路径（系统代码页，如 GBK）都被它当作 UTF-8 处理，含非 ASCII 字符时
/// 会得到乱码路径，随后存在性检查失败、条目被静默丢弃（如「一本日记」这类
/// 只有 ANSI 路径的快捷方式）。因此路径含非 ASCII 时重读文件原始字节，
/// 按 MS-SHLLINK 规范自行解码；lnk crate 的字段仅在纯 ASCII（解码无损）
/// 或自行解码失败时兜底。
fn raw_local_base_path(lnk_path: &Path, unicode: Option<&str>, ansi: Option<&str>) -> Option<String> {
    let mangled = unicode.map_or(false, |u| !u.is_ascii()) || ansi.map_or(false, |a| !a.is_ascii());
    if mangled {
        if let Ok(bytes) = std::fs::read(lnk_path) {
            let recovered = link_info_span(&bytes)
                .and_then(|span| target_from_link_info(span, ansi_encoding()));
            if let Some(text) = recovered {
                return Some(text);
            }
        }
    }
    unicode.map(str::to_owned).or_else(|| ansi.map(str::to_owned))
}

/// 从 .lnk 文件字节中定位 LinkInfo 段。
/// MS-SHLLINK §2.1：ShellLinkHeader 固定 76 字节，LinkFlags 偏移 20，
/// bit1 = HasLinkInfo；bit0 = HasLinkTargetIDList 置位时其后为
/// 2 字节 IDList 长度 + IDList 本体，然后才是 LinkInfo。
fn link_info_span(data: &[u8]) -> Option<&[u8]> {
    let flags = u32::from_le_bytes(data.get(20..24)?.try_into().ok()?);
    if flags & 0x2 == 0 {
        return None; // 没有 LinkInfo
    }
    let mut off = 76usize;
    if flags & 0x1 != 0 {
        let idlist_len = u16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?) as usize;
        off += 2 + idlist_len;
    }
    let size = u32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?) as usize;
    if size < 0x1C {
        return None;
    }
    data.get(off..off + size)
}

/// 解码 LinkInfo 段中的完整本地路径：local_base_path + common_path_suffix。
/// 优先 Unicode 路径（UTF-16 LE）；否则 ANSI 路径按 `ansi_enc`（系统 ANSI 代码页）解码。
/// 偏移量均相对 LinkInfo 段起始（MS-SHLLINK §2.1.1）。
fn target_from_link_info(info: &[u8], ansi_enc: &'static encoding_rs::Encoding) -> Option<String> {
    let rd_u32 = |off: usize| -> Option<u32> {
        info.get(off..off + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    if info.len() < 0x1C || rd_u32(0x08)? & 0x1 == 0 {
        return None; // 无本地基准路径（如纯网络路径快捷方式）
    }
    // LinkInfoHeaderSize >= 0x24 时才有 Unicode 路径偏移（0x1C/0x20）
    if rd_u32(0x04)? >= 0x24 {
        let base_off = rd_u32(0x1C).unwrap_or(0) as usize;
        if base_off != 0 {
            let base = decode_utf16z(info.get(base_off..)?)?;
            let suffix = if rd_u32(0x20).unwrap_or(0) != 0 {
                decode_utf16z(info.get(rd_u32(0x20)? as usize..)?)?
            } else {
                String::new()
            };
            return Some(format!("{base}{suffix}"));
        }
    }
    let base_off = rd_u32(0x10)? as usize;
    let suffix_off = rd_u32(0x18)? as usize;
    if base_off == 0 {
        return None;
    }
    let mut bytes = read_cz(info.get(base_off..)?).to_vec();
    if suffix_off != 0 {
        bytes.extend_from_slice(read_cz(info.get(suffix_off..)?));
    }
    let (text, _, had_errors) = ansi_enc.decode(&bytes);
    if had_errors {
        None
    } else {
        Some(text.into_owned())
    }
}

/// 读 NUL 结尾的 UTF-16 LE 字符串。
fn decode_utf16z(data: &[u8]) -> Option<String> {
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16(&units).ok()
}

/// 读 NUL 结尾的原始字节（不含结尾 NUL；无 NUL 时取到末尾，容错）。
fn read_cz(data: &[u8]) -> &[u8] {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    &data[..end]
}

/// 系统 ANSI 代码页（GetACP）对应的字符编码。
/// 只覆盖常见代码页；未映射时代码按 WINDOWS_1252（与单字节兜底一致）。
fn ansi_encoding() -> &'static encoding_rs::Encoding {
    let acp = unsafe { windows::Win32::Globalization::GetACP() };
    match acp {
        874 => encoding_rs::WINDOWS_874,
        932 => encoding_rs::SHIFT_JIS,
        936 => encoding_rs::GBK,
        949 => encoding_rs::EUC_KR,
        950 => encoding_rs::BIG5,
        1250 => encoding_rs::WINDOWS_1250,
        1251 => encoding_rs::WINDOWS_1251,
        1252 => encoding_rs::WINDOWS_1252,
        1253 => encoding_rs::WINDOWS_1253,
        1254 => encoding_rs::WINDOWS_1254,
        1255 => encoding_rs::WINDOWS_1255,
        1256 => encoding_rs::WINDOWS_1256,
        1257 => encoding_rs::WINDOWS_1257,
        1258 => encoding_rs::WINDOWS_1258,
        65001 => encoding_rs::UTF_8, // 系统开启了「使用 UTF-8 提供全球语言支持」
        _ => encoding_rs::WINDOWS_1252,
    }
}

/// 由（显示名, 目标, 参数）原始三元组构建过滤后的条目列表。
/// 测试用纯函数：文件存在性用 `exists` 谓词注入以便造临时文件。
pub fn build_entries(
    raws: &[(String, PathBuf, String)],
    file_exists: impl Fn(&Path) -> bool,
) -> Vec<AppEntry> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut entries: Vec<AppEntry> = Vec::new();
    for (name, target, args) in raws {
        // 目标为空或文件不存在 → 跳过（UWP 快捷方式目标为空，天然被过滤）
        if target.as_os_str().is_empty() || !file_exists(target) {
            continue;
        }
        // 目标不是 .exe → 跳过
        if !target
            .extension()
            .map(|e| e.eq_ignore_ascii_case("exe"))
            .unwrap_or(false)
        {
            continue;
        }
        // 名称含 uninstall/卸载 → 跳过
        if is_uninstaller_name(name) {
            continue;
        }
        // 按目标全路径去重（不区分大小写）
        let key = path_key(target);
        if !seen.insert(key) {
            continue;
        }
        entries.push(AppEntry::new(name.clone(), target.clone(), args.clone(), EntrySource::StartMenu));
    }
    // 按名称本地化排序（中文按拼音序）
    entries.sort_by(|a, b| compare_names(&a.name, &b.name));
    entries
}

/// 扫描开始菜单（后台线程调用），返回排序去重后的条目。
pub fn scan_start_menu() -> Vec<AppEntry> {
    let mut entries = scan_dirs(&start_menu_dirs());
    entries.extend(scan_uwp_apps());
    // 合并 Win32 与 UWP 后整体按名称排序（拼音序），让两类条目交错而非分块
    entries.sort_by(|a, b| compare_names(&a.name, &b.name));
    entries
}

/// 扫描已安装的 Microsoft Store（UWP）应用。
///
/// 通过 PowerShell `Get-StartApps` 获取已注册到开始菜单的应用列表，
/// 筛选 AppID 含 `!`（AUMID 格式）的条目。UWP 应用的 `.lnk` 快捷方式在
/// 开始菜单中 `local_base_path` 为空，会被 `build_entries` 过滤掉，需单独枚举。
///
/// 每个条目的 AUMID 存入 `target` 字段，启动时走 `shell:AppsFolder\AUMID`。
/// PowerShell 进程启动有几百毫秒开销，但扫描在后台线程不影响 UI。
fn scan_uwp_apps() -> Vec<AppEntry> {
    // 设 UTF-8 输出避免中文应用名乱码；Get-StartApps 返回的 Name 已是本地化解析后的名称
    // 用 `+ '|' +` 拼接避免双引号字符串内 `|` 被 PowerShell 误解析为管道
    let script = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
Get-StartApps | Where-Object { $_.AppID -like '*!*' -and -not ($_.AppID -like '*\\*') } | \
ForEach-Object { $_.Name + '|' + $_.AppID }";
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(out) = output else {
        return Vec::new();
    };
    // PowerShell 退出码不可靠（即使 stdout 正常也可能非 0），只看 stdout 内容
    let text = String::from_utf8_lossy(&out.stdout);
    let mut seen: HashSet<String> = HashSet::new();
    let mut entries: Vec<AppEntry> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, aumid)) = line.split_once('|') else {
            continue;
        };
        let name = name.trim();
        let aumid = aumid.trim();
        if name.is_empty() || aumid.is_empty() || is_uninstaller_name(name) {
            continue;
        }
        // AUMID 小写作为去重键（与 Win32 路径不冲突）
        let key = aumid.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        entries.push(AppEntry::new(
            name,
            PathBuf::from(aumid),
            String::new(),
            EntrySource::Uwp,
        ));
    }
    entries.sort_by(|a, b| compare_names(&a.name, &b.name));
    entries
}

/// 扫描给定目录集合（便于测试注入）。
pub fn scan_dirs(dirs: &[PathBuf]) -> Vec<AppEntry> {
    let mut lnk_files = Vec::new();
    for dir in dirs {
        walk_lnks(dir, &mut lnk_files);
    }
    let mut raws: Vec<(String, PathBuf, String)> = Vec::new();
    for path in lnk_files {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        match parse_lnk(&path) {
            Some((target, args)) => raws.push((stem, target, args)),
            None => continue, // 解析失败跳过，不影响整体
        }
    }
    build_entries(&raws, |p| std::fs::metadata(p).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rustart_scan_{}_{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// 构造最小可被 lnk crate 接受的 .lnk 字节：76 字节头（+ 可选 IDList）+ LinkInfo。
    fn minimal_lnk(link_info: &[u8], with_idlist: bool) -> Vec<u8> {
        let mut data = vec![0u8; 76];
        data[0..4].copy_from_slice(&0x4Cu32.to_le_bytes()); // HeaderSize
        data[4..20].copy_from_slice(&[
            0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x46,
        ]); // LinkCLSID
        let flags: u32 = if with_idlist { 0x3 } else { 0x2 }; // HasLinkTargetIDList | HasLinkInfo
        data[20..24].copy_from_slice(&flags.to_le_bytes());
        data[60..64].copy_from_slice(&1u32.to_le_bytes()); // ShowCommand = SW_SHOWNORMAL
        if with_idlist {
            data.extend_from_slice(&4u16.to_le_bytes()); // IDListSize
            data.extend_from_slice(&[0xE0, 0x1C, 0x60, 0x00]); // 两个 ITEMID
        }
        data.extend_from_slice(link_info);
        data
    }

    /// 构造 ANSI-only LinkInfo：无 Unicode 部分（LinkInfoHeaderSize < 0x24），
    /// local_base_path 为给定原始字节（如 GBK 编码的中文路径）。
    fn ansi_link_info(path_bytes: &[u8]) -> Vec<u8> {
        let volume_id: &[u8] = &[
            0x14, 0, 0, 0, // VolumeIDSize
            3, 0, 0, 0, // DriveType = DRIVE_FIXED
            0x34, 0x12, 0, 0, // DriveSerialNumber
            0x10, 0, 0, 0, // VolumeLabelOffset = 0x10（ASCII 标签）
            b'C', b':', b'\\', 0, // VolumeLabel
        ];
        let base_off = 0x1C + volume_id.len();
        let suffix_off = base_off + path_bytes.len() + 1;
        let mut info = Vec::new();
        info.extend_from_slice(&0u32.to_le_bytes()); // LinkInfoSize，稍后回填
        info.extend_from_slice(&0x1Cu32.to_le_bytes()); // LinkInfoHeaderSize（无 Unicode 偏移）
        info.extend_from_slice(&1u32.to_le_bytes()); // VolumeIDAndLocalBasePath
        info.extend_from_slice(&0x1Cu32.to_le_bytes()); // VolumeIDOffset
        info.extend_from_slice(&(base_off as u32).to_le_bytes()); // LocalBasePathOffset
        info.extend_from_slice(&0u32.to_le_bytes()); // CommonNetworkRelativeLinkOffset
        info.extend_from_slice(&(suffix_off as u32).to_le_bytes()); // CommonPathSuffixOffset
        info.extend_from_slice(volume_id);
        info.extend_from_slice(path_bytes);
        info.push(0); // base 结尾 NUL
        info.push(0); // 空 suffix
        let size = info.len() as u32;
        info[0..4].copy_from_slice(&size.to_le_bytes());
        info
    }

    /// 构造含 Unicode 路径的 LinkInfo（LinkInfoHeaderSize = 0x24），
    /// ANSI base 为 `ansi_base`，Unicode base 为 `path_utf16`（UTF-16 LE，无结尾 NUL）。
    fn unicode_link_info(path_utf16: &[u8], ansi_base: &[u8]) -> Vec<u8> {
        let volume_id: &[u8] = &[
            0x14, 0, 0, 0,
            3, 0, 0, 0,
            0x34, 0x12, 0, 0,
            0x10, 0, 0, 0,
            b'C', b':', b'\\', 0,
        ];
        let ansi_base_off = 0x24 + volume_id.len();
        let ansi_suffix_off = ansi_base_off + ansi_base.len() + 1;
        let unicode_base_off = ansi_suffix_off + 1;
        let unicode_suffix_off = unicode_base_off + path_utf16.len() + 2;
        let mut info = Vec::new();
        info.extend_from_slice(&0u32.to_le_bytes()); // LinkInfoSize，稍后回填
        info.extend_from_slice(&0x24u32.to_le_bytes()); // LinkInfoHeaderSize（含 Unicode 偏移）
        info.extend_from_slice(&1u32.to_le_bytes()); // VolumeIDAndLocalBasePath
        info.extend_from_slice(&0x24u32.to_le_bytes()); // VolumeIDOffset
        info.extend_from_slice(&(ansi_base_off as u32).to_le_bytes()); // LocalBasePathOffset
        info.extend_from_slice(&0u32.to_le_bytes()); // CommonNetworkRelativeLinkOffset
        info.extend_from_slice(&(ansi_suffix_off as u32).to_le_bytes()); // CommonPathSuffixOffset
        info.extend_from_slice(&(unicode_base_off as u32).to_le_bytes()); // LocalBasePathOffsetUnicode
        info.extend_from_slice(&(unicode_suffix_off as u32).to_le_bytes()); // CommonPathSuffixOffsetUnicode
        info.extend_from_slice(volume_id);
        info.extend_from_slice(ansi_base);
        info.push(0); // ANSI base 结尾 NUL
        info.push(0); // 空 ANSI suffix
        info.extend_from_slice(path_utf16);
        info.extend_from_slice(&[0, 0]); // Unicode base 结尾 NUL
        info.extend_from_slice(&[0, 0]); // 空 Unicode suffix
        let size = info.len() as u32;
        info[0..4].copy_from_slice(&size.to_le_bytes());
        info
    }

    fn utf16le(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for u in s.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    #[test]
    fn ansi_path_decoded_with_codepage() {
        // GBK 编码的中文路径：lnk crate 会把它当 UTF-8 解成乱码，自行解码恢复正常
        let (bytes, _, _) = encoding_rs::GBK.encode("C:\\工具\\app.exe");
        let info = ansi_link_info(&bytes);
        assert_eq!(
            target_from_link_info(&info, encoding_rs::GBK).as_deref(),
            Some("C:\\工具\\app.exe")
        );
    }

    #[test]
    fn unicode_path_preferred_over_ansi() {
        let path = "C:\\微信\\WeChat.exe";
        let info = unicode_link_info(&utf16le(path), b"C:\\garbage");
        assert_eq!(target_from_link_info(&info, encoding_rs::GBK).as_deref(), Some(path));
    }

    #[test]
    fn link_info_span_locates_with_and_without_idlist() {
        let info = ansi_link_info(b"C:\\a.exe");
        assert_eq!(link_info_span(&minimal_lnk(&info, false)), Some(&info[..]));
        assert_eq!(link_info_span(&minimal_lnk(&info, true)), Some(&info[..]));
        // 没有 LinkInfo 标志
        let data = vec![0u8; 76];
        assert_eq!(link_info_span(&data), None);
    }

    #[test]
    fn parse_lnk_recovers_ansi_chinese_path() {
        // lnk crate 输出的 ANSI 路径已是乱码，parse_lnk 应重读字节按系统代码页恢复；
        // 仅在 ANSI 代码页为 GBK 的系统上断言（开发机为 936）
        if ansi_encoding() != encoding_rs::GBK {
            return;
        }
        let dir = tmp_dir("gbk");
        let (bytes, _, _) = encoding_rs::GBK.encode("C:\\一本日记.exe");
        let lnk_path = dir.join("一本日记.lnk");
        std::fs::write(&lnk_path, minimal_lnk(&ansi_link_info(&bytes), false)).unwrap();
        let (target, args) = parse_lnk(&lnk_path).unwrap();
        assert_eq!(target, PathBuf::from("C:\\一本日记.exe"));
        assert_eq!(args, "");
    }

    #[test]
    fn parse_lnk_ascii_path_unchanged() {
        // 纯 ASCII ANSI 路径：lnk crate 解码无损，走原路径
        let dir = tmp_dir("ascii");
        let lnk_path = dir.join("plain.lnk");
        std::fs::write(&lnk_path, minimal_lnk(&ansi_link_info(b"C:\\apps\\tool.exe"), false)).unwrap();
        let (target, _) = parse_lnk(&lnk_path).unwrap();
        assert_eq!(target, PathBuf::from("C:\\apps\\tool.exe"));
    }

    #[test]
    fn env_expansion() {
        unsafe { std::env::set_var("RUSTART_TEST_VAR", "hello") };
        assert_eq!(expand_env_vars("%RUSTART_TEST_VAR%\\bin"), "hello\\bin");
        assert_eq!(expand_env_vars("C:%RUSTART_TEST_VAR%%RUSTART_TEST_VAR%"), "C:hellohello");
        // 未定义变量与孤立的 % 原样保留
        assert_eq!(expand_env_vars("%NO_SUCH_VAR_XYZ%"), "%NO_SUCH_VAR_XYZ%");
        assert_eq!(expand_env_vars("100%"), "100%");
    }

    #[test]
    fn walk_finds_lnks_case_insensitive() {
        let dir = tmp_dir("walk");
        std::fs::write(dir.join("A.lnk"), b"x").unwrap();
        std::fs::write(dir.join("b.LNK"), b"x").unwrap();
        std::fs::create_dir_all(dir.join("sub\\deep")).unwrap();
        std::fs::write(dir.join("sub\\deep\\C.Lnk"), b"x").unwrap();
        std::fs::write(dir.join("sub\\readme.txt"), b"x").unwrap();
        let mut out = Vec::new();
        walk_lnks(&dir, &mut out);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn filters_and_dedup() {
        let dir = tmp_dir("filter");
        let good = dir.join("Good.exe");
        std::fs::write(&good, b"x").unwrap();
        let good2 = dir.join("good.EXE"); // 同目标不同大小写 → 去重
        std::fs::write(&good2, b"x").unwrap();
        let missing = dir.join("Missing.exe");
        let not_exe = dir.join("doc.pdf");
        std::fs::write(&not_exe, b"x").unwrap();

        let raws = vec![
            ("微信".to_string(), good.clone(), String::new()),
            ("微信副本".to_string(), good2.clone(), String::new()), // 重复目标
            ("消失的应用".to_string(), missing, String::new()),      // 不存在
            ("文档".to_string(), not_exe.clone(), String::new()),   // 非 exe
            ("Uninstall Tool".to_string(), dir.join("u.exe"), String::new()), // 卸载器（英文，开头匹配）
            ("卸载XX向导".to_string(), dir.join("u2.exe"), String::new()),     // 卸载器（中文，开头匹配）
        ];
        let entries = build_entries(&raws, |p| p == &good || p == &good2 || p == &not_exe);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "微信");
    }

    #[test]
    fn localized_sort_in_build_entries() {
        let dir = tmp_dir("sort");
        for (name, file) in [("微信", "w.exe"), ("计算器", "c.exe"), ("支付宝", "z.exe")] {
            let p = dir.join(file);
            std::fs::write(&p, b"x").unwrap();
            std::fs::write(dir.join(format!("{}.lnk", name)), b"").unwrap();
            let _ = name;
        }
        let raws = vec![
            ("微信".into(), dir.join("w.exe"), String::new()),
            ("计算器".into(), dir.join("c.exe"), String::new()),
            ("支付宝".into(), dir.join("z.exe"), String::new()),
        ];
        let entries = build_entries(&raws, |p| std::fs::metadata(p).is_ok());
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["计算器", "微信", "支付宝"]);
    }

    #[test]
    fn scan_dirs_skips_broken_lnk() {
        // 写入伪 .lnk（解析失败）→ 整体不 panic，返回空列表
        let dir = tmp_dir("broken");
        std::fs::write(dir.join("垃圾.lnk"), b"not a real lnk").unwrap();
        let entries = scan_dirs(&[dir.clone()]);
        assert!(entries.is_empty());
    }

    #[test]
    fn uninstaller_name_detection() {
        assert!(is_uninstaller_name("Uninstall WeChat"));
        assert!(is_uninstaller_name("卸载 微信"));
        // 产品名含 uninstall/卸载但开头不是 → 不是卸载快捷方式，不过滤
        assert!(!is_uninstaller_name("Revo Uninstaller"));
        assert!(!is_uninstaller_name("微信"));
    }
}
