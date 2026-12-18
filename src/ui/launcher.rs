//! 主窗口：搜索框 + 应用网格 + 状态栏（feat.md §1、§2、§3、§6）。
//!
//! 鼠标交互基于 gpui 内置拖放：
//! - 单击启动：`.on_click`（gpui 在拖动开始后会抑制 click，天然区分点击/拖拽）
//! - 拖拽排序：`.on_drag`（跟随元素、按住条目内相对位置抓取）+
//!   `.on_drag_move`（拖到哪个格子其他元素即时让位）+ `.on_drop`（顺序落盘）
//! - 窗口拖动：gpui 的 start_window_move 在 Windows 上为空实现，
//!   改用 WM_NCLBUTTONDOWN(HTCAPTION) 原生移动（feat.md §1.3）

use super::{
    CELL_H, CELL_W, MAIN_WINDOW_TITLE, MAX_ROWS, SharedData, WindowsRef, icon_image,
    main_window_size, panel_width, rgba8, text_input::SearchInput,
};
use crate::model::{path_key, AppEntry, EntrySource};
use crate::win;
use gpui::{
    prelude::*, AnyElement, App, ClickEvent, Context, CursorStyle, DragMoveEvent, Entity,
    ExternalPaths, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, Render, ScrollHandle, SharedString,
    Window, div, point, px,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

// 主题色（浅色风格：浅灰蓝底 + 深色文字 + 蓝色点缀）
const PANEL_BG: gpui::Rgba = rgba8(0xF3, 0xF5, 0xFA, 0xFF);
const PANEL_BORDER: gpui::Rgba = rgba8(0x9A, 0xA8, 0xCC, 0x59);
const SEARCH_BG: gpui::Rgba = rgba8(0xFF, 0xFF, 0xFF, 0xF0);
const TEXT_MAIN: gpui::Rgba = rgba8(0x22, 0x28, 0x3C, 0xF2);
const TEXT_DIM: gpui::Rgba = rgba8(0x5F, 0x6A, 0x88, 0xD9);
const ACCENT: gpui::Rgba = rgba8(0x3E, 0x6F, 0xF5, 0xFF);
const ACCENT_DIM: gpui::Rgba = rgba8(0x3E, 0x6F, 0xF5, 0x66);
// 浅色底上悬停/选中用深色低透明叠加
const HOVER_BG: gpui::Rgba = rgba8(0x1E, 0x28, 0x46, 0x0A);
const SELECTED_BG: gpui::Rgba = rgba8(0x1E, 0x28, 0x46, 0x10);
const PRESSED_BG: gpui::Rgba = rgba8(0x1E, 0x28, 0x46, 0x1A);
const STATUS_RED: gpui::Rgba = rgba8(0xD6, 0x40, 0x40, 0xFF);
const MENU_BG: gpui::Rgba = rgba8(0xFF, 0xFF, 0xFF, 0xFB);
const MENU_HOVER: gpui::Rgba = rgba8(0x1E, 0x28, 0x46, 0x08);
const PLACEHOLDER_ICON_BG: gpui::Rgba = rgba8(0xE6, 0xEA, 0xF5, 0xCC);
const SHADOW_COLOR: gpui::Hsla = gpui::Hsla { h: 0.0, s: 0.0, l: 0.0, a: 0.35 };

/// 当前每排显示个数（设置项，5–11，默认 9）。
fn cols(cx: &Context<Launcher>) -> usize {
    cx.global::<SharedData>().config.per_row()
}

/// Pixels → f32（gpui 0.2 内部字段私有，用 to_f64 转）
#[inline]
fn pxv(p: Pixels) -> f32 {
    p.to_f64() as f32
}

/// 拖拽排序时携带的条目标识（按目标路径，重排过程中索引会变）。
#[derive(Clone, Debug)]
struct CellDrag {
    path: String,
}

/// 拖拽时跟随鼠标的悬浮元素（feat.md §2.4：悬浮最上层、轻微半透明 0.8，
/// 按住条目内的相对位置抓取——由 gpui 的 cursor_offset 机制保证）。
struct DragGhost {
    name: SharedString,
    icon: Option<Arc<gpui::RenderImage>>,
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(CELL_W))
            .h(px(CELL_H))
            .p(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .bg(MENU_BG)
            .opacity(0.8)
            .child(render_icon_or_placeholder(self.icon.clone(), 36.0))
            .child(
                div()
                    .mt(px(4.0))
                    .w(px(CELL_W - 10.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(TEXT_MAIN)
                    .child(div().max_w_full().truncate().child(self.name.clone())),
            )
    }
}

/// 条目名称完整提示（feat.md §2.3）：名称过长被截断时，悬停显示完整名称；
/// 存在同名条目时附完整路径（与「打开文件位置」同一路径）以便区分。
/// 样式与右键菜单一致（白底描边圆角 + 阴影），由 gpui 内置 tooltip 机制
/// 悬停约 500ms 后自动弹出、点击/滚动自动消失。
struct NameTooltip {
    name: SharedString,
    /// 同名条目时附带的完整路径
    path: Option<SharedString>,
}

impl Render for NameTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("name-tooltip")
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(MENU_BG)
            .border_1()
            .border_color(PANEL_BORDER)
            .shadow(vec![gpui::BoxShadow {
                color: SHADOW_COLOR,
                blur_radius: px(12.0),
                spread_radius: px(0.0),
                offset: point(px(0.0), px(2.0)),
            }])
            .flex()
            .flex_col()
            .text_size(px(12.0))
            .line_height(px(16.0))
            .text_color(TEXT_MAIN)
            .child(self.name.clone())
            .when_some(self.path.clone(), |tip, path| {
                tip.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(TEXT_DIM)
                        .child(path),
                )
            })
    }
}

pub struct Launcher {
    pub input: Entity<SearchInput>,
    /// 当前搜索词缓存（与输入框同步）
    query: String,
    /// 展示条目（entries 下标）；搜索时为按匹配度排序的结果
    displayed: Vec<usize>,
    /// 选中项（displayed 下标），唤起时重置为第一项
    selection: usize,
    /// 底部红字状态（feat.md §10）
    status: Option<String>,
    /// 条目右键菜单（feat.md §2.3）
    context_menu: Option<ContextMenu>,
    /// 拖入文件确认（feat.md §2.5）
    drop_files: Option<Vec<PathBuf>>,
    scroll: ScrollHandle,
    /// 本次窗口是否激活过（未激活过不因失焦隐藏，feat.md §1.7）
    ever_activated: bool,
    /// 最近一次激活时刻：热键唤起后 250ms 内的「无鼠标失焦」视为焦点争夺抖动，
    /// 不隐藏而改拉回前台（真实点击离开时鼠标必然处于按下状态）
    last_activated_at: Option<std::time::Instant>,
    /// 本次唤起内因焦点争夺拉回前台的次数（防与其他程序无限互抢）
    focus_fight_retries: u8,
    /// 等待外部拖拽松手的任务代数（拖入文件或重新激活时取消隐藏）
    hide_generation: u64,
    focus_handle: FocusHandle,
}

struct ContextMenu {
    /// entries 下标
    entry_idx: usize,
    /// 窗口坐标
    position: Point<Pixels>,
}

impl Launcher {
    /// 创建主窗口视图（窗口打开时调用）。
    pub fn open(window: &mut Window, cx: &mut App, initial_query: String) -> Entity<Self> {
        let input = cx.new(|cx| SearchInput::new("搜索应用：支持拼音 / 首字母", cx));
        if !initial_query.is_empty() {
            let q = initial_query.clone();
            input.update(cx, move |i, cx| i.set_text(q, cx));
        }
        let input_for_observers = input.clone();
        let initial_status = {
            let g = cx.global::<SharedData>();
            if !g.hotkey_ok {
                Some("热键注册失败：可通过托盘右键菜单 → 设置更换热键".to_string())
            } else {
                None
            }
        };

        let launcher = cx.new(|cx| {
            let focus_handle = cx.focus_handle();
            let mut view = Self {
                input: input_for_observers.clone(),
                query: initial_query.clone(),
                displayed: (0..cx.global::<SharedData>().entries.len()).collect(),
                selection: 0,
                status: initial_status.clone(),
                context_menu: None,
                drop_files: None,
                scroll: ScrollHandle::new(),
                ever_activated: false,
                last_activated_at: None,
                focus_fight_retries: 0,
                hide_generation: 0,
                focus_handle,
            };
            if !initial_query.is_empty() {
                view.refilter(cx);
            }

            // 输入变化 → 即时过滤（feat.md §3.4）
            cx.observe(&input_for_observers, |this: &mut Launcher, _input, cx| {
                this.on_input_changed(cx);
            })
            .detach();

            // 窗口激活/失焦（feat.md §1.4、§1.7）
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.ever_activated = true;
                    this.last_activated_at = Some(std::time::Instant::now());
                    this.hide_generation += 1;
                    this.schedule_ime_switch(cx);
                } else if this.ever_activated {
                    this.hide_on_deactivate(window, cx);
                }
            })
            .detach();

            view
        });

        // 聚焦搜索框并全选（feat.md §1.4）
        let input_focus = input.read(cx).focus_handle.clone();
        window.focus(&input_focus);
        input.update(cx, |i, cx| i.select_all(cx));
        launcher
    }

    pub fn search_query(&self) -> &str {
        &self.query
    }

    pub fn cancel_pending_hide(&mut self) {
        self.hide_generation += 1;
        self.focus_fight_retries = 0;
    }

    /// 每次唤起，选中项一律重置为第一项（feat.md §1.4）。
    pub fn reset_selection(&mut self) {
        self.selection = 0;
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    fn on_input_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        if text == self.query {
            return;
        }
        self.query = text;
        self.refilter(cx);
        cx.notify();
    }

    /// 重新计算过滤结果并重置选中为第一项（feat.md §3.4）。
    fn refilter(&mut self, cx: &App) {
        self.displayed = cx.global::<SharedData>().search_indices(&self.query);
        self.selection = 0;
    }

    /// 数据就绪后重建展示（扫描完成 / 新增置顶）。
    pub fn refresh_data(&mut self, cx: &mut Context<Self>) {
        if self.query.is_empty() {
            let len = cx.global::<SharedData>().entries.len();
            self.displayed = (0..len).collect();
            if self.selection >= self.displayed.len() {
                self.selection = 0;
            }
        } else {
            self.refilter(cx);
        }
        cx.notify();
    }

    fn is_searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn selected_entry_idx(&self) -> Option<usize> {
        self.displayed.get(self.selection).copied()
    }

    // -----------------------------------------------------------------
    // 键盘动作（feat.md §2.2）
    // -----------------------------------------------------------------
    fn nav(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.displayed.is_empty() {
            return;
        }
        let target = self.selection as isize + delta;
        self.selection = target.clamp(0, self.displayed.len() as isize - 1) as usize;
        self.scroll_selection_into_view(cx);
        cx.notify();
    }

    fn nav_up(&mut self, _: &super::NavUp, _: &mut Window, cx: &mut Context<Self>) {
        self.nav(-(cols(cx) as isize), cx);
    }

    fn nav_down(&mut self, _: &super::NavDown, _: &mut Window, cx: &mut Context<Self>) {
        self.nav(cols(cx) as isize, cx);
    }

    fn nav_left(&mut self, _: &super::NavLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.nav(-1, cx);
    }

    fn nav_right(&mut self, _: &super::NavRight, _: &mut Window, cx: &mut Context<Self>) {
        self.nav(1, cx);
    }

    fn nav_right_tab(&mut self, _: &super::NavRightTab, _: &mut Window, cx: &mut Context<Self>) {
        self.nav(1, cx);
    }

    fn nav_left_tab(&mut self, _: &super::NavLeftTab, _: &mut Window, cx: &mut Context<Self>) {
        self.nav(-1, cx);
    }

    fn confirm(&mut self, _: &super::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        // 拖放确认框弹出时 Enter = 确认加入（feat.md §2.5）
        if self.drop_files.is_some() {
            self.confirm_drop(cx);
            return;
        }
        self.close_context_menu();
        self.launch_selected(window, cx);
    }

    /// 空格启动：仅在设置开启时拦截（feat.md §2.2）。
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.global::<SharedData>().config.space_launch {
            return; // 未开启：不拦截，空格作为字符输入搜索框
        }
        if event.keystroke.key != "space" || event.keystroke.modifiers.modified() {
            return;
        }
        if self.input.read(cx).is_composing() {
            return; // 输入法组合中不拦截
        }
        cx.stop_propagation();
        self.launch_selected(window, cx);
    }

    fn hide_action(&mut self, _: &super::HideWindow, window: &mut Window, cx: &mut Context<Self>) {
        // Esc 始终关闭窗口，区域外点击使用相同语义。
        self.hide(window, cx, true);
    }

    /// 热键唤起后刚激活就被抢前台的宽限期（毫秒）。
    /// 实测焦点争夺失焦发生在激活后 1–2ms，远小于人的反应时间。
    const FOCUS_FIGHT_GRACE: Duration = Duration::from_millis(250);
    /// 同一次唤起内最多拉回前台的次数（防与其他程序无限互抢）。
    const FOCUS_FIGHT_MAX_RETRIES: u8 = 3;

    /// 失焦立即隐藏；仅在左键仍按住时等待松手，以允许从外部拖入文件。
    fn hide_on_deactivate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !win::any_mouse_down() {
            // 刚激活后的极短时间内、且没有任何鼠标按键按下 → 不是用户点击离开，
            // 而是被点击的应用（热键唤起瞬间前台仍在它的菜单模式）反抢了焦点。
            // 此时不隐藏（窗口会被立刻销毁，表现为「按热键没反应，要按两次」），
            // 改为把窗口拉回前台。
            let in_grace = self
                .last_activated_at
                .is_some_and(|t| t.elapsed() < Self::FOCUS_FIGHT_GRACE);
            // g.main 已清空 = 窗口正在销毁（启动程序后/热键关闭），不再拉回
            let still_open = cx.global::<WindowsRef>().main.is_some();
            if still_open && in_grace && self.focus_fight_retries < Self::FOCUS_FIGHT_MAX_RETRIES {
                self.focus_fight_retries += 1;
                win::force_foreground_by_title(MAIN_WINDOW_TITLE);
                return;
            }
            self.hide(window, cx, true);
            return;
        }

        self.hide_generation += 1;
        let generation = self.hide_generation;
        cx.spawn_in(window, async move |this, cx| {
            while win::left_mouse_down() {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                // 期间窗口重新激活（拖拽悬停等）→ 代数变化，取消本次判定
                let keep_waiting = this.update_in(cx, |this, _, _| {
                    this.hide_generation == generation && this.drop_files.is_none()
                });
                if !matches!(keep_waiting, Ok(true)) {
                    return;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                // 不用 is_window_active（GetActiveWindow 是线程队列本地状态，
                // 焦点已移交其他进程时仍可能返回本窗口）：按光标落点判定——
                // 松手时光标在本窗口内 = 拖放落在这里，交给拖入确认流程
                if this.hide_generation != generation
                    || this.drop_files.is_some()
                    || win::outside_click::cursor_inside_main_window()
                {
                    return;
                }
                this.hide(window, cx, true);
            });
        })
        .detach();
    }

    /// 隐藏并记录状态（feat.md §1.4）。
    ///
    /// `keep_query`：是否把当前搜索词存入 `last_query` 供下次唤起恢复。
    /// - 失焦/拖动隐藏 → `true`：用户没主动启动程序，搜索词还有用
    /// - 启动程序后隐藏 → `false`：用户已经选定程序，搜索词无需保留
    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>, keep_query: bool) {
        let query = if keep_query { self.query.clone() } else { String::new() };
        let bounds = window.bounds();
        cx.update_global::<SharedData, _>(|g, _| {
            g.last_hidden_at = Some(std::time::Instant::now());
            g.last_query = query;
            if g.window_moved {
                let x = bounds.origin.x.to_f64();
                let y = bounds.origin.y.to_f64();
                if x > -10_000.0 && y > -10_000.0 {
                    g.last_window_bounds = Some(bounds);
                }
            }
        });
        cx.update_global::<WindowsRef, _>(|g, _| g.main = None);
        window.remove_window();
    }

    // -----------------------------------------------------------------
    // 启动（feat.md §6）
    // -----------------------------------------------------------------
    fn launch_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry_idx) = self.selected_entry_idx() else { return };
        self.launch_idx(entry_idx, window, cx);
    }

    fn launch_idx(&mut self, entry_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = cx.global::<SharedData>().entries.get(entry_idx).cloned() else {
            return;
        };
        let result = match entry.source {
            EntrySource::Uwp => win::launcher::shell_launch_uwp(&entry.target.to_string_lossy()),
            _ => win::launcher::shell_launch(&entry.target, &entry.arguments),
        };
        match result {
            Ok(()) => {
                self.remember_last_opened(&entry.path_key(), cx);
                self.launch_success_cleanup(window, cx)
            }
            Err(msg) => self.set_status(msg, cx),
        }
    }

    fn launch_admin(&mut self, entry_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = cx.global::<SharedData>().entries.get(entry_idx).cloned() else {
            return;
        };
        // UWP 沙箱运行，不支持 runas 提权
        let result = match entry.source {
            EntrySource::Uwp => Err("UWP 应用不支持以管理员身份启动".to_string()),
            _ => win::launcher::shell_launch_admin(&entry.target, &entry.arguments),
        };
        match result {
            Ok(()) => {
                self.remember_last_opened(&entry.path_key(), cx);
                self.launch_success_cleanup(window, cx)
            }
            Err(msg) => self.set_status(msg, cx),
        }
    }

    /// 记录当前搜索关键字下启动的程序（下次输入该关键字时置顶并显示「上次」）。
    /// 必须在 launch_success_cleanup 清空输入前调用。
    fn remember_last_opened(&self, path_key: &str, cx: &mut Context<Self>) {
        if self.query.trim().is_empty() {
            return;
        }
        let query = self.query.clone();
        cx.update_global::<SharedData, _>(|g, _| {
            g.record_last_opened(&query, path_key);
        });
    }

    /// 启动成功：清空搜索、隐藏窗口（feat.md §6.1）。
    fn launch_success_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.hide(window, cx, false);
    }

    fn set_status(&mut self, msg: String, cx: &mut Context<Self>) {
        self.status = Some(msg.clone());
        cx.notify();
        // 6 秒后自动清除同样的状态
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.status.as_deref() == Some(msg.as_str()) {
                    this.status = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------
    // 右键菜单（feat.md §2.3）
    // -----------------------------------------------------------------
    fn cell_right_click(
        &mut self,
        displayed_idx: usize,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry_idx) = self.displayed.get(displayed_idx).copied() else { return };
        self.context_menu = Some(ContextMenu { entry_idx, position: event.position });
        cx.notify();
    }

    fn close_context_menu(&mut self) {
        self.context_menu = None;
    }

    fn menu_launch_admin(&mut self, _e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.context_menu.take() {
            self.launch_admin(menu.entry_idx, window, cx);
        }
    }

    fn menu_move_to_first(&mut self, _e: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.take() else { return };
        let target = cx
            .global::<SharedData>()
            .entries
            .get(menu.entry_idx)
            .map(|e| e.path_key());
        let Some(path) = target else { return };
        // 移到网格左上角并立即落盘（feat.md §5.2）
        cx.update_global::<SharedData, _>(|g, _| {
            if let Some(idx) = g.entries.iter().position(|e| e.path_key() == path) {
                // 用同步移动 keys/pinyin 的版本，避免搜索索引与条目错位
                g.move_entry_to_front(idx);
                g.persist_order();
            }
        });
        self.refilter_keep_selection(&path, cx);
        cx.notify();
    }

    fn menu_open_location(&mut self, _e: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.take() else { return };
        let Some(entry) = cx
            .global::<SharedData>()
            .entries
            .get(menu.entry_idx)
            .cloned()
        else {
            return;
        };
        // UWP 应用无传统文件路径，无法定位
        let result = if entry.source == EntrySource::Uwp {
            Err("UWP 应用不支持打开文件位置".to_string())
        } else {
            win::launcher::open_file_location(&entry.target).map_err(|e| e)
        };
        if let Err(msg) = result {
            self.set_status(msg, cx);
        }
    }

    /// 删除拖入的置顶条目（feat.md §2.3）：只移除快速打开入口，
    /// 不动磁盘文件；从 pinned 落盘移除，之后可重新拖入新版程序。
    fn menu_remove_pinned(&mut self, _e: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.take() else { return };
        let Some(entry) = cx
            .global::<SharedData>()
            .entries
            .get(menu.entry_idx)
            .cloned()
        else {
            return;
        };
        // 仅对拖入置顶的条目提供（菜单项也只在 Pinned 时渲染，这里再校验一次）
        if entry.source != EntrySource::Pinned {
            return;
        }
        let target = entry.target.clone();
        cx.update_global::<SharedData, _>(|g, _| {
            if let Some(idx) = g.entries.iter().position(|e| e.target == target) {
                g.remove_entry_at(idx);
            }
            crate::merge::unpin_file(&mut g.config.pinned, &target);
            // persist_order 会重算 order 并整体落盘（pinned 一并保存）
            g.persist_order();
        });
        self.refilter(cx);
        cx.notify();
    }

    fn dismiss_menu(&mut self, _e: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    /// 重新过滤并把指定条目保持为选中（feat.md §5.2：移动后保持选中）。
    fn refilter_keep_selection(&mut self, path_key_str: &str, cx: &mut Context<Self>) {
        let pos = {
            let displayed = cx.global::<SharedData>().search_indices(&self.query);
            displayed
                .iter()
                .position(|&i| cx.global::<SharedData>().entries[i].path_key() == path_key_str)
                .unwrap_or(0)
        };
        self.displayed = cx.global::<SharedData>().search_indices(&self.query);
        self.selection = pos;
        self.scroll_selection_into_view(cx);
    }

    // -----------------------------------------------------------------
    // 拖拽排序（feat.md §2.4）：gpui 内置拖放
    // -----------------------------------------------------------------
    /// 拖到某格子上方：被拖条目即时让位到该格子的位置，顺序立即落盘。
    fn reorder_dragged_to(
        &mut self,
        dragged_path: &str,
        hovered_path: &str,
        cx: &mut Context<Self>,
    ) {
        if dragged_path == hovered_path {
            return;
        }
        let new_pos = cx.update_global::<SharedData, _>(|g, _| {
            let from = g.entries.iter().position(|e| e.path_key() == dragged_path);
            let to = g.entries.iter().position(|e| e.path_key() == hovered_path);
            if let (Some(from), Some(to)) = (from, to) {
                g.reorder_entry(from, to);
                g.persist_order();
                Some(to)
            } else {
                None
            }
        });
        // 未搜索时 displayed 为恒等映射；选中跟随被拖条目
        if !self.is_searching() {
            if let Some(pos) = new_pos {
                self.selection = pos;
            }
        }
        cx.notify();
    }

    /// 松手：顺序已在让位时落盘，这里只需刷新。
    fn drop_reorder(&mut self, _drag: &CellDrag, _window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// 保证选中项可见（feat.md §2.2）。
    fn scroll_selection_into_view(&mut self, cx: &Context<Self>) {
        if self.displayed.is_empty() {
            return;
        }
        let row = (self.selection / cols(cx)) as f32;
        let viewport_rows = self.grid_viewport_h(cx) / CELL_H;
        let mut offset_rows = pxv(self.scroll.offset().y) / CELL_H;
        if row < offset_rows {
            offset_rows = row;
        } else if row + 1.0 > offset_rows + viewport_rows {
            offset_rows = row + 1.0 - viewport_rows;
        } else {
            return;
        }
        self.scroll.set_offset(point(px(0.0), px(offset_rows * CELL_H)));
    }

    fn grid_viewport_h(&self, cx: &Context<Self>) -> f32 {
        let rows = self.displayed.len().div_ceil(cols(cx)).min(MAX_ROWS).max(1);
        rows as f32 * CELL_H
    }

    // -----------------------------------------------------------------
    // IME 自动切换（feat.md §1.5）
    // -----------------------------------------------------------------
    fn schedule_ime_switch(&mut self, cx: &mut Context<Self>) {
        let generation = cx.update_global::<SharedData, _>(|g, _| {
            g.ime_generation += 1;
            g.ime_generation
        });
        cx.spawn(async move |_this, cx| {
            // 约 120ms 后检测：IME 开启且中文模式 → 模拟一次 Shift（去抖：只保留最后一次）
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = cx.update(|cx: &mut App| {
                if cx.global::<SharedData>().ime_generation == generation {
                    win::ime::switch_to_english_if_chinese();
                }
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------
    // 拖入文件确认（feat.md §2.5）
    // -----------------------------------------------------------------
    pub fn offer_files(
        &mut self,
        files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide_generation += 1;
        self.drop_files = Some(files);
        let input = self.input.clone();
        let focus = input.read(cx).focus_handle.clone();
        window.focus(&focus);
        cx.activate(true);
        cx.notify();
    }

    fn confirm_drop(&mut self, cx: &mut Context<Self>) {
        let Some(files) = self.drop_files.take() else { return };
        // 解析快捷方式真实目标；只接受真实存在的文件并去重
        let mut resolved: Vec<PathBuf> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for file in files {
            let target = if file
                .extension()
                .map(|e| e.eq_ignore_ascii_case("lnk"))
                .unwrap_or(false)
            {
                crate::scan::parse_lnk(&file).map(|(t, _)| t).unwrap_or(file.clone())
            } else {
                file.clone()
            };
            if std::fs::metadata(&target).map(|m| m.is_file()).unwrap_or(false)
                && seen.insert(target.to_string_lossy().to_lowercase())
            {
                resolved.push(target);
            }
        }

        cx.update_global::<SharedData, _>(|g, _| {
            // 倒序插入，使拖入列表第一项落在网格第一格
            for path in resolved.iter().rev() {
                let key = path_key(path);
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| key.clone());
                if let Some(idx) = g.entries.iter().position(|e| e.path_key() == key) {
                    g.move_entry_to_front(idx);
                } else {
                    g.insert_entry_front(AppEntry::new(name, path.clone(), "", EntrySource::Pinned));
                }
                crate::merge::pin_file(&mut g.config.pinned, path);
            }
            g.persist_order();
            g.persist_pinned();
        });

        self.refilter(cx);
        self.selection = 0;
        super::load_icons(cx);
        cx.notify();
    }

    fn on_external_paths_dropped(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut files: Vec<PathBuf> = paths.paths().to_vec();
        let mut seen = std::collections::HashSet::new();
        files.retain(|p| {
            std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
                && seen.insert(p.to_string_lossy().to_lowercase())
        });
        if !files.is_empty() {
            self.offer_files(files, window, cx);
        }
    }

    fn confirm_drop_click(&mut self, _e: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_drop(cx);
    }

    fn cancel_drop(&mut self, _e: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.drop_files = None;
        cx.notify();
    }
}

impl Focusable for Launcher {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = self.is_searching();
        let count = self.displayed.len();
        let scan_done = cx.global::<SharedData>().scan_done;
        let cols = cols(cx);
        let viewport_h = self.grid_viewport_h(cx);

        // 尺寸随内容/每排个数自适应（feat.md §1.3）：与当前客户区尺寸不符时下一帧调整
        {
            let target = main_window_size(cols, count.max(1), self.drop_files.is_some());
            let current = window.bounds().size;
            if (pxv(current.width) - pxv(target.width)).abs() > 1.0
                || (pxv(current.height) - pxv(target.height)).abs() > 1.0
            {
                window.on_next_frame(move |window, _| window.resize(target));
            }
        }

        // 同名条目集合（feat.md §2.3）：这些条目的悬停提示附完整路径以便区分
        let dup_names: std::collections::HashSet<String> = {
            let g = cx.global::<SharedData>();
            let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
            for e in &g.entries {
                *counts.entry(e.name.as_str()).or_insert(0) += 1;
            }
            counts
                .into_iter()
                .filter(|(_, c)| *c > 1)
                .map(|(name, _)| name.to_string())
                .collect()
        };

        // 网格内容（feat.md §2.1：9 列；空态文案）
        let grid_children: Vec<AnyElement> = if count == 0 {
            vec![div()
                .id("grid-empty")
                .w_full()
                .h(px(120.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(TEXT_DIM)
                .text_size(px(14.0))
                .child(SharedString::from(if scan_done {
                    "没有匹配的应用"
                } else {
                    "正在扫描已安装程序…"
                }))
                .into_any_element()]
        } else {
            self.displayed
                .iter()
                .enumerate()
                .map(|(displayed_idx, &entry_idx)| {
                    self.render_cell(displayed_idx, entry_idx, cx, &dup_names)
                })
                .collect()
        };

        let panel = div()
            .id("launcher-root")
            .key_context("LauncherRoot")
            .flex()
            .flex_col()
            .w(px(panel_width(cols)))
            .h_full()
            .pl(px(super::PANEL_PAD))
            .pr(px(super::PANEL_PAD))
            .pt(px(super::PANEL_PT))
            .pb(px(super::PANEL_PB))
            .rounded(px(8.0))
            .bg(PANEL_BG)
            .border_1()
            .border_color(PANEL_BORDER)
            .font_family("Microsoft YaHei")
            // 键盘动作（feat.md §2.2）
            .on_action(cx.listener(Self::nav_up))
            .on_action(cx.listener(Self::nav_down))
            .on_action(cx.listener(Self::nav_left))
            .on_action(cx.listener(Self::nav_right))
            .on_action(cx.listener(Self::nav_right_tab))
            .on_action(cx.listener(Self::nav_left_tab))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::hide_action))
            // 空格启动（feat.md §2.2，仅开启时拦截）
            .on_key_down(cx.listener(Self::on_key_down))
            // 搜索框（feat.md §2 布局：顶部搜索）
            .child(
                div()
                    .id("search-row")
                    .h(px(super::SEARCH_H))
                    .mb(px(super::SEARCH_MB))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .rounded(px(10.0))
                    .bg(SEARCH_BG)
                    .border_1()
                    .border_color(PANEL_BORDER)
                    .child(
                        div()
                            .mr(px(8.0))
                            .text_color(TEXT_DIM)
                            .text_size(px(17.0))
                            .child("⌕"),
                    )
                    .child(self.input.clone()),
            )
            // 分组标题行：可按住拖动窗口（feat.md §1.3 / §2.1）
            .child(
                div()
                    .id("title-row")
                    .h(px(super::TITLE_H))
                    .flex()
                    .items_center()
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, window, cx| {
                            let before = window.bounds().origin;
                            win::drop_files::begin_window_drag(MAIN_WINDOW_TITLE);
                            let bounds = window.bounds();
                            if bounds.origin != before {
                                cx.update_global::<SharedData, _>(|g, _| {
                                    g.window_moved = true;
                                    g.last_window_bounds = Some(bounds);
                                });
                            }
                        }),
                    )
                    .text_size(px(13.0))
                    .text_color(TEXT_DIM)
                    .child(SharedString::from(if searching {
                        format!("搜索结果 {count}")
                    } else {
                        format!("已安装应用 {count}")
                    }))
                    .child(div().flex_1()),
            )
            // 网格滚动区（feat.md §2.1：首屏最多 6 行）
            .child(
                div()
                    .id("grid")
                    .flex()
                    .flex_wrap()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .h(px(viewport_h))
                    .children(grid_children),
            )
            // 拖入确认横幅（feat.md §2.5）
            .when_some(
                self.drop_files.as_ref().map(|files| {
                    if files.len() == 1 {
                        let name = files[0]
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        format!("是否将「{name}」加入启动选项？")
                    } else {
                        format!("是否将这 {} 个文件加入启动选项？", files.len())
                    }
                }),
                |panel, label| {
                    panel.child(
                        div()
                            .id("drop-banner")
                            .h(px(super::BANNER_H))
                            .mt(px(super::BANNER_MT))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .rounded(px(8.0))
                            .bg(rgba8(0x3E, 0x6F, 0xF5, 0x1F))
                            .border_1()
                            .border_color(ACCENT_DIM)
                            .text_size(px(13.0))
                            .text_color(TEXT_MAIN)
                            .child(SharedString::from(label))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("drop-confirm-btn")
                                    .px(px(14.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .bg(ACCENT)
                                    .text_color(rgba8(0xFF, 0xFF, 0xFF, 0xFF))
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.opacity(0.85))
                                    .on_click(cx.listener(Self::confirm_drop_click))
                                    .child("加入"),
                            )
                            .child(
                                div()
                                    .id("drop-cancel-btn")
                                    .ml(px(8.0))
                                    .px(px(14.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(PANEL_BORDER)
                                    .text_color(TEXT_DIM)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(MENU_HOVER))
                                    .on_click(cx.listener(Self::cancel_drop))
                                    .child("取消"),
                            ),
                    )
                },
            )
            // 底部状态栏（feat.md §10）
            .child(
                div()
                    .id("footer")
                    .h(px(super::FOOTER_H))
                    .mt(px(2.0))
                    .flex()
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(if self.status.is_some() { STATUS_RED } else { TEXT_DIM })
                    .truncate()
                    .child(SharedString::from(self.status.clone().unwrap_or_default())),
            );

        let mut root = div()
            .id("launcher-window-root")
            .size_full()
            .flex()
            .on_drop(cx.listener(Self::on_external_paths_dropped))
            .child(panel);

        // 右键菜单浮层（feat.md §2.3）
        if let Some(menu) = &self.context_menu {
            // 拖入置顶的条目多一项「删除此快速打开」（feat.md §2.3）
            let removable = cx
                .global::<SharedData>()
                .entries
                .get(menu.entry_idx)
                .is_some_and(|e| e.source == EntrySource::Pinned);
            // 菜单实际高度：menu_item 为 py 7*2 + line_height 20 = 34px/项，
            // 容器 py 4*2 + 边框 1*2 = 10px，另留 2px 余量。
            // 估算必须精确：低估会让向上翻转后底部仍超出窗口被裁掉。
            const MENU_W: f32 = 190.0;
            const MENU_ITEM_H: f32 = 34.0;
            const MENU_CHROME_H: f32 = 12.0;
            let menu_h = MENU_CHROME_H + MENU_ITEM_H * (3.0 + usize::from(removable) as f32);
            const MARGIN: f32 = 4.0;
            let win_w = pxv(window.bounds().size.width);
            let win_h = pxv(window.bounds().size.height);
            let mut x = pxv(menu.position.x);
            let mut y = pxv(menu.position.y);
            // 超出右/下边界时反向展开，避免第 9 列等场景菜单被截断
            if x + MENU_W + MARGIN > win_w {
                x = (win_w - MENU_W - MARGIN).max(MARGIN);
            }
            if y + menu_h + MARGIN > win_h {
                y = (win_h - menu_h - MARGIN).max(MARGIN);
            }
            let menu_element = div()
                .id("context-menu")
                .absolute()
                .left(px(x))
                .top(px(y))
                .min_w(px(MENU_W))
                .rounded(px(8.0))
                .bg(MENU_BG)
                .border_1()
                .border_color(PANEL_BORDER)
                .shadow(vec![gpui::BoxShadow {
                    color: SHADOW_COLOR,
                    blur_radius: px(16.0),
                    spread_radius: px(0.0),
                    offset: point(px(0.0), px(4.0)),
                }])
                .occlude()
                .flex()
                .flex_col()
                .py(px(4.0))
                .child(menu_item("menu-first", "移动到第一个位置", cx.listener(Self::menu_move_to_first)))
                .child(menu_item("menu-admin", "以管理员身份启动", cx.listener(Self::menu_launch_admin)))
                .child(menu_item("menu-locate", "打开文件位置", cx.listener(Self::menu_open_location)))
                .when(removable, |menu| {
                    menu.child(menu_item_danger(
                        "menu-remove",
                        "删除此快速打开",
                        cx.listener(Self::menu_remove_pinned),
                    ))
                });
            // 点击菜单外关闭
            root = root
                .child(
                    div()
                        .id("menu-backdrop")
                        .absolute()
                        .size_full()
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::dismiss_menu))
                        .on_mouse_down(MouseButton::Right, cx.listener(Self::dismiss_menu)),
                )
                .child(menu_element);
        }

        root
    }
}

impl Launcher {
    fn render_cell(
        &self,
        displayed_idx: usize,
        entry_idx: usize,
        cx: &Context<Self>,
        dup_names: &std::collections::HashSet<String>,
    ) -> AnyElement {
        let g = cx.global::<SharedData>();
        let entry = &g.entries[entry_idx];
        let selected = displayed_idx == self.selection;
        let icon = g.icons.get(&entry.path_key()).cloned();
        let name: SharedString = entry.name.clone().into();
        let path = entry.path_key();
        let searching = self.is_searching();
        // 「上次」提示：当前关键字上次启动的程序（已由 search_indices 置顶到第一格）
        let show_last_hint = searching
            && displayed_idx == 0
            && g.last_opened_path(&self.query) == Some(path.as_str());

        div()
            .id(("cell", displayed_idx))
            .relative()
            // 悬停显示完整名称（feat.md §2.3）：格子下方名称超宽被截断时仍可看到全名；
            // 同名条目额外附完整路径（与「打开文件位置」同一路径）以便区分
            .tooltip({
                let name = name.clone();
                let path = dup_names
                    .contains(entry.name.as_str())
                    .then(|| SharedString::from(entry.target.to_string_lossy().into_owned()));
                move |_window, cx| {
                    cx.new(|_| NameTooltip { name: name.clone(), path: path.clone() }).into()
                }
            })
            .w(px(CELL_W))
            .h(px(CELL_H))
            .p(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .when(selected, |d| d.bg(SELECTED_BG))
            .hover(|s| s.bg(HOVER_BG).cursor(CursorStyle::PointingHand))
            .active(|s| s.bg(PRESSED_BG))
            // 右键 → 菜单（feat.md §2.3）
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this: &mut Self, e: &MouseDownEvent, window, cx| {
                    this.cell_right_click(displayed_idx, e, window, cx);
                }),
            )
            // 单击启动（feat.md §2.3）：gpui 在拖动开始后抑制 click
            .on_click(cx.listener(move |this: &mut Self, e: &ClickEvent, window, cx| {
                if e.is_right_click() {
                    return; // 右键在 on_mouse_down 中处理
                }
                this.launch_idx(entry_idx, window, cx);
            }))
            // 拖拽排序（feat.md §2.4；搜索中禁用）
            .when(!searching, |cell| {
                let drag_value = CellDrag { path: path.clone() };
                cell.on_drag(drag_value, move |drag, _offset, _window, cx| {
                    // 拖动开始：构造跟随鼠标的悬浮元素（图标 + 名称，0.8 半透明）
                    let (name, icon) = {
                        let g = cx.global::<SharedData>();
                        g.entries
                            .iter()
                            .find(|e| e.path_key() == drag.path)
                            .map(|e| {
                                (
                                    SharedString::from(e.name.clone()),
                                    g.icons.get(&e.path_key()).cloned(),
                                )
                            })
                            .unwrap_or_else(|| (SharedString::from(""), None))
                    };
                    cx.new(|_| DragGhost { name, icon })
                })
                // 拖到哪个格子：其他元素即时让位（feat.md §2.4）
                .on_drag_move(
                    cx.listener(move |this: &mut Self, e: &DragMoveEvent<CellDrag>, _window, cx| {
                        // on_drag_move 会在捕获阶段对每个格子都触发，只处理鼠标真正悬停的那个
                        if !e.bounds.contains(&e.event.position) {
                            return;
                        }
                        this.reorder_dragged_to(&e.drag(cx).path.clone(), &path, cx);
                    }),
                )
                // 松手：顺序已在让位过程中落盘
                .on_drop(cx.listener(Self::drop_reorder))
            })
            .when(show_last_hint, |cell| {
                cell.child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .right(px(2.0))
                        .px(px(4.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(ACCENT)
                        .text_size(px(9.0))
                        .line_height(px(11.0))
                        .text_color(rgba8(0xFF, 0xFF, 0xFF, 0xFF))
                        .child("上次"),
                )
            })
            .child(render_icon_or_placeholder(icon, 36.0))
            .child(
                div()
                    .mt(px(4.0))
                    .w(px(CELL_W - 10.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(TEXT_MAIN)
                    .child(div().max_w_full().truncate().child(name)),
            )
            .into_any_element()
    }
}

fn menu_item(
    id: &'static str,
    label: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(14.0))
        .py(px(7.0))
        .text_size(px(13.0))
        // 定死行高，使实际高度与右键菜单定位处的高度计算一致（7*2+20=34px/项）
        .line_height(px(20.0))
        .text_color(TEXT_MAIN)
        .cursor(CursorStyle::PointingHand)
        .hover(|s| s.bg(MENU_HOVER))
        .on_click(on_click)
        .child(SharedString::from(label.to_string()))
}

/// 危险操作菜单项（红字，如「删除此快速打开」）。
fn menu_item_danger(
    id: &'static str,
    label: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    menu_item(id, label, on_click).text_color(STATUS_RED)
}

fn render_icon_or_placeholder(icon: Option<Arc<gpui::RenderImage>>, size: f32) -> AnyElement {
    if let Some(image) = icon {
        icon_image::render(image, px(size)).into_any_element()
    } else {
        div()
            .size(px(size))
            .rounded(px(size * 0.22))
            .flex()
            .items_center()
            .justify_center()
            .bg(PLACEHOLDER_ICON_BG)
            .text_size(px(size * 0.42))
            .text_color(TEXT_DIM)
            .child("·")
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 对外接口（ui/mod.rs 调用）
// ---------------------------------------------------------------------------

/// 数据就绪后刷新打开着的主窗口（高度自适应在 Render 中处理）。
pub fn refresh_open_window(cx: &mut App) {
    if let Some(handle) = cx.global::<WindowsRef>().main {
        let _ = handle.update(cx, |launcher, _, cx| {
            launcher.refresh_data(cx);
        });
    }
}

/// 处理拖入的文件（feat.md §2.5）：确保窗口打开并弹确认。
pub fn handle_files_dropped(files: Vec<PathBuf>, cx: &mut App) {
    super::open_main_window(cx);
    if let Some(handle) = cx.global::<WindowsRef>().main {
        let _ = handle.update(cx, |launcher, window, cx| {
            launcher.offer_files(files, window, cx);
        });
    }
}
