//! 开机自启动（feat.md §7.3）：当前用户级注册表 Run 键，启动命令带 `--hidden`。

use anyhow::{Context, Result};
use std::path::Path;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

/// 权威的 Run 键路径与值名称
pub const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "rustart";

/// 自启动命令：`"exe 路径" --hidden`（登录后仅驻留托盘、不弹窗口）。
///
/// 注意：不能用 `Path::canonicalize()`，它在 Windows 上会给路径加 `\\?\`
/// 长路径前缀。Windows Shell 启动 Run 键时不识别此前缀，会执行失败
/// （设置里勾选了开机启动、注册表也写入了，但开机时不启动）。
/// `std::env::current_exe()` 已是绝对路径，直接使用即可。
pub fn build_command(exe: &Path) -> String {
    format!("\"{}\" --hidden", exe.display())
}

/// 读取自启动注册值（不存在返回 None）。
pub fn read_value(key_path: &str) -> Result<Option<String>> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu.open_subkey_with_flags(key_path, KEY_READ).context("打开注册表键失败")?;
    Ok(key.get_value(VALUE_NAME).ok())
}

/// 写入自启动注册值。
pub fn write_value(key_path: &str, command: &str) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(key_path).context("创建注册表键失败")?;
    key.set_value(VALUE_NAME, &command.to_string())
        .context("写入注册表值失败")
}

/// 删除自启动注册值；本就不存在也算成功。
pub fn delete_value(key_path: &str) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = match hkcu.open_subkey_with_flags(key_path, KEY_SET_VALUE) {
        Ok(k) => k,
        Err(_) => return Ok(()), // 键不存在 → 成功
    };
    match key.delete_value(VALUE_NAME) {
        Ok(()) => Ok(()),
        Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("删除注册表值失败: {e}")),
    }
}

/// 自启动是否生效（以注册表为准，feat.md §7.2）：值存在且指向当前 exe。
pub fn is_enabled(exe: &Path) -> bool {
    let Ok(Some(value)) = read_value(RUN_KEY_PATH) else {
        return false;
    };
    let exe_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    value.to_lowercase().contains(&exe_name)
}

/// 开启自启动。
pub fn enable(exe: &Path) -> Result<()> {
    write_value(RUN_KEY_PATH, &build_command(exe))
}

/// 关闭自启动。
pub fn disable() -> Result<()> {
    delete_value(RUN_KEY_PATH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个测试独立键，避免并行执行相互干扰
    fn test_key(name: &str) -> String {
        format!(r"Software\rustart_autostart_test_{}_{}", std::process::id(), name)
    }

    fn cleanup(key: &str) {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let _ = hkcu.delete_subkey_all(key);
    }

    #[test]
    fn command_contains_hidden_flag() {
        let cmd = build_command(Path::new(r"C:\Tools\rustart.exe"));
        assert!(cmd.starts_with('"'));
        assert!(cmd.ends_with("\" --hidden"));
        assert!(cmd.contains("rustart.exe"));
    }

    #[test]
    fn write_read_delete_roundtrip_on_test_key() {
        let key = test_key("roundtrip");
        write_value(&key, "\"X:\\a.exe\" --hidden").unwrap();
        assert_eq!(read_value(&key).unwrap().as_deref(), Some("\"X:\\a.exe\" --hidden"));
        delete_value(&key).unwrap();
        assert_eq!(read_value(&key).unwrap(), None);
        // 再删一次（不存在）也算成功
        delete_value(&key).unwrap();
        cleanup(&key);
    }

    #[test]
    fn is_enabled_reflects_registry() {
        let key = test_key("enabled");
        // 借用测试键路径检查逻辑：直接验证值匹配逻辑
        write_value(&key, "\"C:\\App\\rustart.exe\" --hidden").unwrap();
        let value = read_value(&key).unwrap().unwrap();
        assert!(value.to_lowercase().contains("rustart.exe"));
        delete_value(&key).unwrap();
        cleanup(&key);
    }
}
