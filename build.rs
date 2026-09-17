//! 把 rustart.ico 嵌入可执行文件资源： exe / 主窗口 / 托盘共用同一套图标（feat.md §9）。

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("rustart.ico");
    // 版本信息（资源编译器需要）
    res.set("FileDescription", "rustart 快速启动器");
    res.set("ProductName", "rustart");
    res.set("LegalCopyright", "");
    if let Err(e) = res.compile() {
        println!("cargo:warning=图标资源编译失败: {e}");
    }
}
