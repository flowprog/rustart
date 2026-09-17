//! rustart —— Windows 快速启动器（类 uTools）
//!
//! 全局热键唤起悬浮搜索窗，自动枚举开始菜单中已安装的程序，
//! 网格展示、拼音搜索、拖拽排序，托盘常驻。详见 feat.md。

#![windows_subsystem = "windows"]

mod config;
mod events;
mod hotkey_cfg;
mod merge;
mod model;
mod pinyin_search;
mod scan;
mod ui;
mod win;

fn main() {
    // 开机自启动带 --hidden：仅驻留托盘不弹窗（feat.md §7.3）
    let hidden = std::env::args().any(|a| a == "--hidden");
    ui::run(hidden);
}
