//! 数据模型：启动条目。

use std::path::{Path, PathBuf};

/// 条目来源
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntrySource {
    /// 开始菜单扫描
    StartMenu,
    /// 手动拖入置顶（feat.md §2.5）
    Pinned,
    /// 经 AUMID 启动的应用（UWP/MSIX 或 Win32 AppKeyStore 注册）：
    /// target 字段存 AppID，启动走 shell:AppsFolder
    Uwp,
}

/// 一个可启动的条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// 显示名称（网格下方文字）
    pub name: String,
    /// 目标 exe 全路径
    pub target: PathBuf,
    /// 快捷方式携带的参数（可为空）
    pub arguments: String,
    pub source: EntrySource,
}

impl AppEntry {
    pub fn new(name: impl Into<String>, target: impl Into<PathBuf>, arguments: impl Into<String>, source: EntrySource) -> Self {
        Self {
            name: name.into(),
            target: target.into(),
            arguments: arguments.into(),
            source,
        }
    }

    /// exe 文件名去扩展名（参与搜索匹配，feat.md §3.1）
    pub fn exe_stem(&self) -> String {
        self.target
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// 用于去重/排序/持久化的路径键（小写全路径）
    pub fn path_key(&self) -> String {
        path_key(&self.target)
    }
}

/// 目标全路径的小写形式（去重键）
pub fn path_key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}
