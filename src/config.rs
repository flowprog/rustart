//! 持久化配置 `rustart.json`（feat.md §8）。
//!
//! 与原文档的差异：按项目要求，配置文件放在**可执行文件所在目录**，
//! 而不是 `%USERPROFILE%`。容错策略：缺字段退化为默认值；解析失败先把原文件
//! 备份为 `rustart.json.bad` 并提示用户；非「文件不存在」的读错误同样提示，并且
//! 本次会话禁止写回，避免默认值覆盖原文件；写入采用「临时文件 + 原子替换」。

use crate::hotkey_cfg::Hotkey;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 每排显示个数下限
pub const PER_ROW_MIN: usize = 5;
/// 每排显示个数上限
pub const PER_ROW_MAX: usize = 11;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// 用户排序后的目标 exe 全路径（feat.md §5.1）
    pub order: Vec<String>,
    /// 手动拖入的置顶项文件全路径（feat.md §2.5）
    pub pinned: Vec<String>,
    /// 唤起热键（默认 Alt+Space）
    pub hotkey: Hotkey,
    /// 开机自启动记录（默认开启；权威状态在注册表，此字段随开关同步）
    pub auto_start: bool,
    /// 空格启动（默认关闭）
    pub space_launch: bool,
    /// 每排显示个数（默认 9，有效范围 5–11）
    pub per_row: usize,
    /// 按搜索关键字记住上次启动的程序（归一化关键字 → 目标路径小写）
    pub last_opened: HashMap<String, String>,
    /// 本次会话是否允许写回（读取失败或备份失败时为 false，避免默认值覆盖原文件）。
    /// 仅运行时状态，不参与序列化。
    #[serde(skip)]
    writable: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            order: Vec::new(),
            pinned: Vec::new(),
            hotkey: Hotkey::default(),
            auto_start: true,
            space_launch: false,
            per_row: 9,
            last_opened: HashMap::new(),
            writable: true,
        }
    }
}

impl Config {
    /// 每排显示个数（手工编辑配置文件导致越界时钳制回有效范围）。
    pub fn per_row(&self) -> usize {
        self.per_row.clamp(PER_ROW_MIN, PER_ROW_MAX)
    }

    /// 配置文件路径：可执行文件所在目录下的 `rustart.json`。
    /// 无法取得可执行文件路径时退化为当前目录。
    pub fn path() -> PathBuf {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        dir.join("rustart.json")
    }

    /// 读取配置；解析失败会备份原文件并弹窗提示，非「文件不存在」的读错误会
    /// 提示并禁止本次会话写回。
    pub fn load() -> Self {
        let (config, warning) = Self::read(&Self::path());
        if let Some(w) = warning {
            eprintln!("{w}");
            show_warning(&w);
        }
        config
    }

    /// 同 [`Self::load`]，但不弹窗（告警仅输出到 stderr），便于测试与复用。
    pub fn load_from(path: &Path) -> Self {
        let (config, warning) = Self::read(path);
        if let Some(w) = warning {
            eprintln!("{w}");
        }
        config
    }

    /// 读取并解析配置，返回（配置, 需要提示用户的告警）。
    fn read(path: &Path) -> (Config, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // 正常首次运行：无配置文件即默认值，可写回
                return (Config::default(), None);
            }
            Err(e) => {
                // 读错误（无权限、被占用、路径是目录等）：不写回，避免覆盖原文件
                let mut config = Config::default();
                config.writable = false;
                let msg = format!(
                    "读取配置文件失败（{e}），本次使用默认值，且不会覆盖原文件：\n{}",
                    path.display()
                );
                return (config, Some(msg));
            }
        };
        // 去掉 UTF-8 BOM（Windows 记事本另存常见）
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        match serde_json::from_str::<Config>(text) {
            Ok(mut config) => {
                config.writable = true;
                (config, None)
            }
            Err(e) => {
                // 解析失败：先备份原文件为 *.bad，提示用户；备份成功才允许写回
                let bad = bad_path(path);
                let backup_ok = backup(path, &bad).is_ok();
                let mut config = Config::default();
                config.writable = backup_ok;
                let msg = if backup_ok {
                    format!(
                        "配置文件解析失败（{e}），已备份原文件为：\n{}\n本次使用默认值。",
                        bad.display()
                    )
                } else {
                    format!(
                        "配置文件解析失败（{e}），且备份为 {} 失败，本次使用默认值，且不会覆盖原文件。",
                        bad.display()
                    )
                };
                (config, Some(msg))
            }
        }
    }

    /// 保存配置：UTF-8、缩进格式化、中文不转义；先写临时文件再原子替换。
    /// 保存失败静默（不打断使用）；读取降级状态下不写回。
    pub fn save(&self) {
        let _ = self.save_to(&Self::path());
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if !self.writable {
            anyhow::bail!("配置处于只读降级状态（读取/备份失败），已禁止写回以保护原文件");
        }
        let text = serde_json::to_string_pretty(self).context("序列化配置失败")?;
        let tmp = path.with_extension("json.tmp");
        {
            let mut f = std::fs::File::create(&tmp).context("创建临时配置文件失败")?;
            f.write_all(text.as_bytes()).context("写入临时配置文件失败")?;
            f.sync_all().ok();
        }
        // Windows 上 rename 到已存在目标需要 remove（std::fs::rename 在 Win32 用 MoveFileEx REPLACE）
        std::fs::rename(&tmp, path).context("替换配置文件失败")?;
        Ok(())
    }
}

/// 损坏配置的备份路径：`rustart.json` → `rustart.json.bad`。
fn bad_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(".bad");
    PathBuf::from(s)
}

/// 备份损坏的配置文件；优先改名（原文件不再留下），改名失败则退回复制。
fn backup(path: &Path, bad: &Path) -> std::io::Result<()> {
    match std::fs::rename(path, bad) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(path, bad)?;
            Ok(())
        }
    }
}

/// 弹窗提示用户（GUI 子系统无控制台，eprintln 不可见）。
fn show_warning(msg: &str) {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{
            MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW,
        };
        let text = HSTRING::from(msg);
        let caption = HSTRING::from("rustart 配置提示");
        unsafe {
            MessageBoxW(None, &text, &caption, MB_OK | MB_ICONWARNING | MB_SETFOREGROUND);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = msg;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_file(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("rustart_test_{}_{}", std::process::id(), name));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn default_matches_spec() {
        let c = Config::default();
        assert!(c.order.is_empty());
        assert!(c.pinned.is_empty());
        assert_eq!(c.hotkey, Hotkey::AltSpace);
        assert!(c.auto_start);
        assert!(!c.space_launch);
        assert_eq!(c.per_row, 9);
    }

    #[test]
    fn per_row_out_of_range_clamped() {
        // 手工编辑配置越界时，读取侧钳制到有效范围（5–11）
        let p = tmp_file("perrow.json");
        std::fs::write(&p, r#"{"perRow": 99}"#).unwrap();
        assert_eq!(Config::load_from(&p).per_row(), 11);
        std::fs::write(&p, r#"{"perRow": 1}"#).unwrap();
        assert_eq!(Config::load_from(&p).per_row(), 5);
        // 缺字段 → 默认 9
        std::fs::write(&p, "{}").unwrap();
        assert_eq!(Config::load_from(&p).per_row(), 9);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn corrupted_file_backs_up_and_falls_back_to_default() {
        let p = tmp_file("corrupt.json");
        let bad = bad_path(&p);
        let _ = std::fs::remove_file(&bad);
        std::fs::write(&p, "{ not json !!!").unwrap();
        let c = Config::load_from(&p);
        assert_eq!(c, Config::default());
        // 原文件已备份（内容保留），且备份成功后允许写回新默认值
        assert!(!p.exists());
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{ not json !!!");
        assert!(c.writable);
        std::fs::remove_file(&bad).ok();
    }

    #[test]
    fn type_mismatch_backs_up_and_falls_back_to_default() {
        let p = tmp_file("typemismatch.json");
        let bad = bad_path(&p);
        let _ = std::fs::remove_file(&bad);
        std::fs::write(&p, r#"{"perRow": "9", "order": ["a"]}"#).unwrap();
        let c = Config::load_from(&p);
        assert_eq!(c, Config::default());
        assert!(bad.exists());
        assert!(c.writable);
        std::fs::remove_file(&bad).ok();
    }

    #[test]
    fn utf8_bom_is_tolerated() {
        let p = tmp_file("bom.json");
        std::fs::write(&p, "\u{feff}{\"spaceLaunch\": true}").unwrap();
        let c = Config::load_from(&p);
        assert!(c.space_launch);
        assert!(c.writable);
        assert!(!bad_path(&p).exists());
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn read_error_blocks_write_back() {
        // 用目录充当配置文件路径，制造非「文件不存在」的读错误
        let p = tmp_file("readerr.json");
        std::fs::create_dir_all(&p).unwrap();
        let c = Config::load_from(&p);
        assert!(c.order.is_empty());
        assert_eq!(c.per_row, 9);
        assert!(!c.writable);
        assert!(c.save_to(&p).is_err());
        std::fs::remove_dir_all(&p).ok();
    }

    #[test]
    fn missing_fields_fall_back_to_default() {
        let p = tmp_file("missing.json");
        std::fs::write(&p, r#"{"spaceLaunch": true}"#).unwrap();
        let c = Config::load_from(&p);
        assert!(c.space_launch);
        assert_eq!(c.hotkey, Hotkey::AltSpace);
        assert!(c.order.is_empty());
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn save_load_roundtrip_keeps_chinese_and_fields() {
        let p = tmp_file("roundtrip.json");
        let mut c = Config::default();
        c.order.push("C:\\Program Files\\微信\\WeChat.exe".into());
        c.pinned.push("C:\\Tools\\我的工具.exe".into());
        c.hotkey = Hotkey::AltSpace;
        c.auto_start = true;
        c.space_launch = true;
        c.per_row = 7;
        c.save_to(&p).unwrap();

        let text = std::fs::read_to_string(&p).unwrap();
        // 中文不转义
        assert!(text.contains("微信"));
        assert!(!text.contains("\\u5fae"));
        // camelCase 字段名
        assert!(text.contains("\"autoStart\""));
        assert!(text.contains("\"spaceLaunch\""));
        assert!(text.contains("\"perRow\""));

        let loaded = Config::load_from(&p);
        assert_eq!(loaded, c);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn save_overwrites_existing_file() {
        let p = tmp_file("overwrite.json");
        std::fs::write(&p, "old").unwrap();
        let c = Config {
            space_launch: true,
            ..Default::default()
        };
        c.save_to(&p).unwrap();
        let loaded = Config::load_from(&p);
        assert!(loaded.space_launch);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn load_missing_file_is_default() {
        let p = std::env::temp_dir().join("rustart_test_definitely_missing.json");
        let _ = std::fs::remove_file(&p);
        assert_eq!(Config::load_from(&p), Config::default());
    }
}
