//! 设置窗口（feat.md §7）：420px 宽、居中、单例。
//!
//! 所有改动只在控件上暂存；点「确定」按序应用（开机启动 → 热键），
//! 任一步失败整体回滚并红字提示；「取消」（含直接关窗）什么都不改。

use super::{rgba8, SharedData};
use crate::hotkey_cfg::Hotkey;
use crate::win;
use gpui::{
    prelude::*, App, AppContext, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable,
    IntoElement, Render, SharedString, Window, WindowOptions, div, px, size,
};

const WINDOW_W: f32 = 420.0;
const WINDOW_H: f32 = 556.0;

// 主题色（浅色风格，与主窗口一致）
const BG: gpui::Rgba = rgba8(0xF3, 0xF5, 0xFA, 0xFF);
const CARD: gpui::Rgba = rgba8(0xFF, 0xFF, 0xFF, 0xFF);
const BORDER: gpui::Rgba = rgba8(0x9A, 0xA8, 0xCC, 0x59);
const TEXT_MAIN: gpui::Rgba = rgba8(0x22, 0x28, 0x3C, 0xF2);
const TEXT_DIM: gpui::Rgba = rgba8(0x5F, 0x6A, 0x88, 0xD9);
const ACCENT: gpui::Rgba = rgba8(0x3E, 0x6F, 0xF5, 0xFF);
const ACCENT_DIM: gpui::Rgba = rgba8(0x3E, 0x6F, 0xF5, 0x66);
const STATUS_RED: gpui::Rgba = rgba8(0xD6, 0x40, 0x40, 0xFF);
const HOVER: gpui::Rgba = rgba8(0x1E, 0x28, 0x46, 0x0A);

pub struct Settings {
    /// 暂存：唤起快捷键（feat.md §7.1）
    draft_hotkey: Hotkey,
    /// 暂存：开机启动
    draft_autostart: bool,
    /// 暂存：空格启动
    draft_space_launch: bool,
    /// 暂存：每排显示个数（5–11，默认 9）
    draft_per_row: usize,
    /// 实际生效的开机启动（打开时读注册表，feat.md §7.2）
    actual_autostart: bool,
    error: Option<String>,
    #[allow(dead_code)]
    focus_handle: FocusHandle,
}

impl Settings {
    /// 打开设置窗口（单例；已打开则激活）。
    pub fn open_settings(cx: &mut App) {
        if let Some(handle) = cx.global::<super::WindowsRef>().settings {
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
                title: Some("rustart 设置".into()),
                appears_transparent: false,
                traffic_light_position: None,
            }),
            window_background: gpui::WindowBackgroundAppearance::Opaque,
            kind: gpui::WindowKind::Normal,
            focus: true,
            show: true,
            ..Default::default()
        };
        let exe = std::env::current_exe().ok();
        let handle = cx
            .open_window(options, |window, cx| {
                Self::build(window, cx, exe)
            })
            .expect("打开设置窗口失败");
        cx.update_global::<super::WindowsRef, _>(|g, _| g.settings = Some(handle));
        cx.activate(true);
    }

    fn build(window: &mut Window, cx: &mut App, exe: Option<std::path::PathBuf>) -> Entity<Self> {
        // 直接关窗 = 取消语义（feat.md §7.2）：清理窗口登记
        window.on_window_should_close(cx, |_, cx: &mut App| {
            cx.update_global::<super::WindowsRef, _>(|g, _| g.settings = None);
            true
        });
        cx.new(|cx| {
            // 打开时显示实际生效状态：开机启动以注册表为准（feat.md §7.2）
            let actual_autostart = exe
                .as_deref()
                .map(win::autostart::is_enabled)
                .unwrap_or(false);
            let (hotkey, space, per_row) = {
                let g = cx.global::<SharedData>();
                (g.config.hotkey, g.config.space_launch, g.config.per_row())
            };
            let focus_handle = cx.focus_handle();
            Self {
                draft_hotkey: hotkey,
                draft_autostart: actual_autostart,
                draft_space_launch: space,
                draft_per_row: per_row,
                actual_autostart,
                error: None,
                focus_handle,
            }
        })
    }

    fn pick_hotkey(&mut self, hk: Hotkey, _e: &gpui::ClickEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.draft_hotkey = hk;
        cx.notify();
    }

    fn toggle_autostart(&mut self, _e: &gpui::ClickEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.draft_autostart = !self.draft_autostart;
        cx.notify();
    }

    fn toggle_space(&mut self, _e: &gpui::ClickEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.draft_space_launch = !self.draft_space_launch;
        cx.notify();
    }

    fn pick_per_row(&mut self, n: usize, _e: &gpui::ClickEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.draft_per_row = n;
        cx.notify();
    }

    /// 确定：按序应用（开机启动 → 热键），任一步失败整体回滚（feat.md §7.2）。
    fn apply(&mut self, _e: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let exe = std::env::current_exe().ok();

        // 1. 开机启动
        if self.draft_autostart != self.actual_autostart {
            let result = match (&exe, self.draft_autostart) {
                (Some(exe), true) => win::autostart::enable(exe),
                (_, false) => win::autostart::disable(),
                (None, true) => Err(anyhow::anyhow!("无法获取程序路径")),
            };
            if let Err(e) = result {
                self.fail(&format!("开机启动设置失败：{e:#}"), cx);
                return;
            }
        }

        // 2. 热键（切换即时生效；被占用时回滚）
        let current_hotkey = cx.global::<SharedData>().config.hotkey;
        let hotkey_changed = self.draft_hotkey != current_hotkey;
        if hotkey_changed && !win::hotkey::switch(self.draft_hotkey) {
            // 整体回滚：把刚写入的自启动退回（feat.md §7.2）
            if self.draft_autostart != self.actual_autostart {
                let rollback = match (&exe, self.actual_autostart) {
                    (Some(exe), true) => win::autostart::enable(exe),
                    (_, false) => win::autostart::disable(),
                    (None, true) => Ok(()),
                };
                if let Err(e) = rollback {
                    eprintln!("自启动回滚失败：{e:#}");
                }
            }
            self.fail("热键切换失败：新组合被其他程序占用，已恢复原热键", cx);
            return;
        }

        // 全部成功：写入配置、关闭窗口
        cx.update_global::<SharedData, _>(|g, _| {
            g.config.hotkey = self.draft_hotkey;
            g.config.auto_start = self.draft_autostart;
            g.config.space_launch = self.draft_space_launch;
            g.config.per_row = self.draft_per_row;
            if hotkey_changed {
                g.hotkey_ok = win::hotkey::is_active();
            }
            g.config.save();
        });
        // 每排个数变化：刷新主窗口（重算网格列数与窗口宽度）
        if let Some(handle) = cx.global::<super::WindowsRef>().main.clone() {
            let _ = handle.update(cx, |_, _, cx| cx.notify());
        }
        self.close(window, cx);
    }

    fn fail(&mut self, msg: &str, cx: &mut Context<Self>) {
        // 控件拨回实际状态（feat.md §7.2）
        self.draft_autostart = self.actual_autostart;
        self.error = Some(msg.to_string());
        cx.notify();
    }

    /// 取消：什么都不改，直接关窗（feat.md §7.2）。
    fn cancel(&mut self, _e: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
    }

    /// 关闭设置窗口：直接调用当前 update 上下文中的 `window.remove_window()`，
    /// 无需再通过 `WindowHandle::update` 重新借入 entity —— 那样在已借出状态下会失败。
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.update_global::<super::WindowsRef, _>(|g, _| g.settings = None);
        window.remove_window();
    }
}

impl Focusable for Settings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Settings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hotkey = self.draft_hotkey;
        let per_row = self.draft_per_row;
        div()
            .id("settings-root")
            .size_full()
            .flex()
            .flex_col()
            .p(px(22.0))
            .bg(BG)
            .font_family("Microsoft YaHei")
            .child(
                div()
                    .text_size(px(17.0))
                    .text_color(TEXT_MAIN)
                    .mb(px(16.0))
                    .child("设置"),
            )
            // 唤起快捷键（feat.md §7.1）
            .child(card("唤起快捷键").child(hotkey_row(hotkey, cx)))
            .child(
                div()
                    .mt(px(4.0))
                    .px(px(4.0))
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(TEXT_DIM)
                    .child(SharedString::from(
                        "说明：Ctrl+Space 会抢占中文输入法的中英切换；\nAlt+Space 会抢占 Windows 窗口系统菜单。",
                    )),
            )
            // 开机启动
            .child(card("开机启动").child(switch_row(
                "login",
                "登录 Windows 后自动启动（仅驻留托盘）",
                self.draft_autostart,
                cx.listener(Self::toggle_autostart),
            )))
            // 空格启动
            .child(card("空格启动").child(switch_row(
                "space",
                "开启后：按空格即启动选中项（无法输入空格字符）",
                self.draft_space_launch,
                cx.listener(Self::toggle_space),
            )))
            // 每排显示个数（5–11，默认 9；窗口宽度随之变化）
            .child(card("每排显示个数").child(per_row_row(per_row, cx)))
            .child(div().flex_1())
            // 错误红字（feat.md §7.2）
            .when_some(self.error.clone(), |el, err| {
                el.child(
                    div()
                        .mb(px(8.0))
                        .text_size(px(12.0))
                        .text_color(STATUS_RED)
                        .child(SharedString::from(err)),
                )
            })
            // 按钮
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("btn-cancel")
                            .px(px(18.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(BORDER)
                            .text_size(px(13.0))
                            .text_color(TEXT_DIM)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(HOVER))
                            .on_click(cx.listener(Self::cancel))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("btn-ok")
                            .px(px(18.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(ACCENT)
                            .text_size(px(13.0))
                            .text_color(rgba8(0xFF, 0xFF, 0xFF, 0xFF))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.85))
                            .on_click(cx.listener(Self::apply))
                            .child("确定"),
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

fn hotkey_row(current: Hotkey, cx: &Context<Settings>) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .gap(px(10.0))
        .children(Hotkey::ALL.map(|hk| {
            let selected = hk == current;
            div()
                .id(SharedString::from(format!("hotkey-{}", hk.as_str())))
                .px(px(14.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .text_size(px(13.0))
                .when(selected, |d| {
                    d.bg(ACCENT_DIM).border_1().border_color(ACCENT).text_color(TEXT_MAIN)
                })
                .when(!selected, |d| {
                    d.border_1().border_color(BORDER).text_color(TEXT_DIM)
                })
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(HOVER))
                .on_click(cx.listener(move |this: &mut Settings, _e, w, cx| {
                    this.pick_hotkey(hk, _e, w, cx);
                }))
                .child(SharedString::from(hk.display().to_string()))
        }))
}

/// 每排个数分段选择：5–11 七个数字按钮（选中高亮，与快捷键行同款式）。
fn per_row_row(current: usize, cx: &Context<Settings>) -> impl IntoElement {
    use crate::config::{PER_ROW_MAX, PER_ROW_MIN};
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(8.0))
        .children((PER_ROW_MIN..=PER_ROW_MAX).map(|n| {
            let selected = n == current;
            div()
                .id(SharedString::from(format!("per-row-{n}")))
                .px(px(13.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .text_size(px(13.0))
                .when(selected, |d| {
                    d.bg(ACCENT_DIM).border_1().border_color(ACCENT).text_color(TEXT_MAIN)
                })
                .when(!selected, |d| {
                    d.border_1().border_color(BORDER).text_color(TEXT_DIM)
                })
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(HOVER))
                .on_click(cx.listener(move |this: &mut Settings, _e, w, cx| {
                    this.pick_per_row(n, _e, w, cx);
                }))
                .child(SharedString::from(n.to_string()))
        }))
}

fn switch_row(
    id: &'static str,
    label: &str,
    on: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(TEXT_DIM)
                .flex_1()
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .id(id)
                .w(px(36.0))
                .h(px(20.0))
                .rounded(px(10.0))
                .when(on, |d| d.bg(ACCENT))
                .when(!on, |d| d.bg(rgba8(0xB8, 0xC1, 0xD9, 0xFF)))
                .flex()
                .items_center()
                .px(px(2.0))
                .cursor(CursorStyle::PointingHand)
                .on_click(on_click)
                .child(
                    div()
                        .size(px(16.0))
                        .rounded_full()
                        .bg(gpui::white())
                        .when(on, |d| d.ml(px(16.0)))
                        .when(!on, |d| d.ml(px(0.0))),
                ),
        )
}
