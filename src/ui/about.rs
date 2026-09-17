//! 关于窗口：版本信息 + 使用说明（托盘菜单「关于」打开，420px 宽、居中、单例）。
//!
//! 版本号单一来源是 Cargo.toml（`env!("CARGO_PKG_VERSION")`），改版本只需改一处。

use super::{rgba8, WindowsRef};
use gpui::{
    prelude::*, App, AppContext, Bounds, Context, CursorStyle, Entity, IntoElement, Render,
    SharedString, Window, WindowOptions, div, px, size,
};

const WINDOW_W: f32 = 560.0;
const WINDOW_H: f32 = 580.0;

// 主题色（浅色风格，与设置窗口一致）
const BG: gpui::Rgba = rgba8(0xF3, 0xF5, 0xFA, 0xFF);
const CARD: gpui::Rgba = rgba8(0xFF, 0xFF, 0xFF, 0xFF);
const BORDER: gpui::Rgba = rgba8(0x9A, 0xA8, 0xCC, 0x59);
const TEXT_MAIN: gpui::Rgba = rgba8(0x22, 0x28, 0x3C, 0xF2);
const TEXT_DIM: gpui::Rgba = rgba8(0x5F, 0x6A, 0x88, 0xD9);
const ACCENT: gpui::Rgba = rgba8(0x3E, 0x6F, 0xF5, 0xFF);

/// 使用说明（feat.md §7.4）
const USAGE: [&str; 7] = [
    "1. 同步：程序首次运行后会在程序目录生成同名的 json 配置文件，即 rustart.json，换电脑时将其拷贝过去即可同步。",
    "2. 主窗口的程序可通过拖拽排序，搜索时可按方向键和tab键移动，支持扫描UWP程序。",
    "3. 此程序免费开源，绿色使用无需安装，力求运行快占用小并保持简洁不会加入剪贴板、翻译等功能",
    "4. 每次程序启动的时候包括随开机启动，都会重新扫描一次安装程序，中途不会再扫描，如果中途需要可点击重新扫描。",
    "5. 非安装的绿色程序可通过拖拽进主窗口加入启动项，刚加入进来始终在第一个位置显示，后续可自行拖拽调整位置。",
    "6. 输入法自动切换，当显示主窗口时，如果检测到中文输入会自动切换为英文，可能部分输入法会不支持。",
    "7. 输入字符搜索到结果后若没有回车打开程序，则几秒内再次显示主窗口时输入字符会保留，防止误关闭，按esc键或者alt space键或者在区域外点击都可关闭隐藏主窗口"
];

pub struct About;

impl About {
    /// 打开关于窗口（单例；已打开则激活）。
    pub fn open_about(cx: &mut App) {
        if let Some(handle) = cx.global::<WindowsRef>().about {
            let _ = handle.update(cx, |_, window, cx| {
                cx.activate(true);
                window.refresh();
            });
            return;
        }
        let bounds = Bounds::centered(None, size(px(WINDOW_W), px(WINDOW_H)), cx);
        let options = WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("rustart 关于".into()),
                appears_transparent: false,
                traffic_light_position: None,
            }),
            window_background: gpui::WindowBackgroundAppearance::Opaque,
            kind: gpui::WindowKind::Normal,
            focus: true,
            show: true,
            ..Default::default()
        };
        let handle = cx
            .open_window(options, |window, cx| Self::build(window, cx))
            .expect("打开关于窗口失败");
        cx.update_global::<WindowsRef, _>(|g, _| g.about = Some(handle));
        cx.activate(true);
    }

    fn build(window: &mut Window, cx: &mut App) -> Entity<Self> {
        // 直接关窗：清理窗口登记
        window.on_window_should_close(cx, |_, cx: &mut App| {
            cx.update_global::<WindowsRef, _>(|g, _| g.about = None);
            true
        });
        cx.new(|_| Self)
    }

    fn close(&mut self, _e: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.update_global::<WindowsRef, _>(|g, _| g.about = None);
        window.remove_window();
    }
}

impl Render for About {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("about-root")
            .size_full()
            .flex()
            .flex_col()
            .p(px(22.0))
            .bg(BG)
            .font_family("Microsoft YaHei")
            // 顶部：应用名 + 版本号（不做卡片，压缩纵向占用）
            .child(
                div()
                    .mb(px(16.0))
                    .child(
                        div()
                            .text_size(px(17.0))
                            .text_color(TEXT_MAIN)
                            .child("rustart 快速启动器"),
                    )
                    .child(
                        div()
                            .mt(px(4.0))
                            .text_size(px(13.0))
                            .text_color(TEXT_DIM)
                            .child(SharedString::from(format!(
                                "版本：{}",
                                env!("CARGO_PKG_VERSION")
                            ))),
                    ),
            )
            // 使用说明（feat.md §7.4）：卡片占满剩余高度，条目超出时可内部滚动
            .child(
                card("使用说明")
                    .flex_1()
                    .min_h(px(0.0))
                    .child(
                        div()
                            .id("usage-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .children(USAGE.map(|text| line(text, TEXT_MAIN))),
                    ),
            )
            // 关闭按钮
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(
                        div()
                            .id("btn-about-close")
                            .px(px(18.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(ACCENT)
                            .text_size(px(13.0))
                            .text_color(rgba8(0xFF, 0xFF, 0xFF, 0xFF))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.85))
                            .on_click(cx.listener(Self::close))
                            .child("关闭"),
                    ),
            )
    }
}

fn card(title: &str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .mt(px(10.0))
        .p(px(14.0))
        .rounded(px(10.0))
        .bg(CARD)
        .border_1()
        .border_color(BORDER)
        .child(
            div()
                .mb(px(10.0))
                .text_size(px(13.0))
                .text_color(TEXT_MAIN)
                .child(SharedString::from(title.to_string())),
        )
}

fn line(text: &str, color: gpui::Rgba) -> impl IntoElement {
    div()
        .mb(px(8.0))
        .text_size(px(13.0))
        .line_height(px(20.0))
        .text_color(color)
        .child(SharedString::from(text.to_string()))
}
