//! GPUI 界面层：全局共享状态、动作与按键绑定、窗口生命周期、平台事件分发。

pub mod about;
mod icon_image;
pub mod launcher;
pub mod settings;
pub mod text_input;

use crate::config::Config;
use crate::events::AppEvent;
use crate::model::{AppEntry, EntrySource};
use crate::pinyin_search::{match_score, normalize_keyword, PinyinIndex};
use crate::scan;
use crate::win;
use gpui::{
    prelude::*, App, Application, Bounds, Global, Pixels, Task, WindowHandle, WindowOptions,
    actions, div, px, size,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use about::About;
use launcher::Launcher;
use settings::Settings;

/// 常驻保活窗口视图：GPUI 在 Windows 上「最后一个窗口被移除」时会退出进程，
/// 而本应用的主窗口隐藏即销毁、平时仅驻留托盘。用一个隐藏的 1×1 离屏窗口
/// 维持消息循环（feat.md §1.2：退出只能经托盘菜单）。
struct KeepAlive;

impl Render for KeepAlive {
    fn render(&mut self, _window: &mut gpui::Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

fn open_keepalive_window(cx: &mut App) {
    let bounds = Bounds {
        origin: gpui::point(px(-32000.0), px(-32000.0)),
        size: size(px(1.0), px(1.0)),
    };
    let options = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("rustart-keepalive".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: gpui::WindowKind::PopUp,
        show: false,
        focus: false,
        ..Default::default()
    };
    let _ = cx.open_window(options, |_, cx| cx.new(|_| KeepAlive));
}

// ---------------------------------------------------------------------------
// 布局常量（feat.md §1.3、§2.1；与 launcher.rs 渲染几何保持一致）
// ---------------------------------------------------------------------------
/// 条目宽度 94px（每排个数可设置 5–11，默认 9；面板宽度随列数变化）
pub const CELL_W: f32 = 94.0;
/// 条目内容高 76px（含四边 6px 对称留白，相邻条目间隔 12px）
pub const CELL_H: f32 = 76.0;
/// 首屏最多 6 行
pub const MAX_ROWS: usize = 6;
/// 面板总宽：边框 2px + 左右内边距 + 每排 `cols` 个条目
pub fn panel_width(cols: usize) -> f32 {
    CELL_W * cols as f32 + 2.0 + PANEL_PAD * 2.0
}
pub const PANEL_PAD: f32 = 16.0;
pub const PANEL_PT: f32 = 14.0;
pub const PANEL_PB: f32 = 10.0;
pub const SEARCH_H: f32 = 42.0;
pub const SEARCH_MB: f32 = 8.0;
pub const TITLE_H: f32 = 34.0;
pub const FOOTER_H: f32 = 22.0;
pub const BANNER_H: f32 = 46.0;
pub const BANNER_MT: f32 = 6.0;
/// 5 秒内重新唤起保留搜索词（feat.md §3.4）
pub const QUERY_KEEP_SECS: f64 = 5.0;

// ---------------------------------------------------------------------------
// 动作与按键绑定
// ---------------------------------------------------------------------------
actions!(
    rustart,
    [
        NavUp,
        NavDown,
        NavLeft,
        NavRight,
        NavRightTab,
        NavLeftTab,
        Confirm,
        HideWindow,
    ]
);

/// 初始化按键绑定（窗口打开前调用一次）。
/// 空格启动不在此绑定（feat.md §2.2）：由主窗口 on_key_down 按设置开关拦截，
/// 关闭时空格作为字符正常输入搜索框。
pub fn init_bindings(cx: &mut App) {
    use gpui::KeyBinding;
    cx.bind_keys([
        KeyBinding::new("up", NavUp, Some("LauncherRoot")),
        KeyBinding::new("down", NavDown, Some("LauncherRoot")),
        KeyBinding::new("left", NavLeft, Some("LauncherRoot")),
        KeyBinding::new("right", NavRight, Some("LauncherRoot")),
        KeyBinding::new("tab", NavRightTab, Some("LauncherRoot")),
        KeyBinding::new("shift-tab", NavLeftTab, Some("LauncherRoot")),
        KeyBinding::new("enter", Confirm, Some("LauncherRoot")),
        KeyBinding::new("escape", HideWindow, Some("LauncherRoot")),
    ]);
    text_input::init_bindings(cx);
}

// ---------------------------------------------------------------------------
// 共享状态（跨窗口存续：配置、条目、图标缓存、窗口句柄）
// ---------------------------------------------------------------------------

/// 应用全局数据（GPUI Global）。
pub struct SharedData {
    pub config: Config,
    /// 全量条目（已按 order/pinned 合并）
    pub entries: Vec<AppEntry>,
    /// 与 entries 平行：搜索用小写键 (显示名, exe 名)
    pub keys: Vec<(String, String)>,
    /// 与 entries 平行：拼音索引
    pub pinyin: Vec<PinyinIndex>,
    /// 图标缓存：目标路径小写 → 图像
    pub icons: HashMap<String, Arc<gpui::RenderImage>>,
    /// 后台扫描是否已启动/完成（feat.md §4：扫描在后台线程进行）
    pub scan_started: bool,
    pub scan_done: bool,
    /// 本次扫描完成后是否弹窗提示（托盘「重新扫描应用」触发时置位）
    pub notify_on_scan_done: bool,
    /// 启动时热键是否注册成功（feat.md §1.1）
    pub hotkey_ok: bool,
    /// 上次隐藏时刻（5 秒搜索词保留）
    pub last_hidden_at: Option<Instant>,
    pub last_query: String,
    /// 本次运行内是否拖动过窗口（拖动过则不再自动居中，feat.md §1.3）
    pub window_moved: bool,
    pub last_window_bounds: Option<Bounds<Pixels>>,
    /// IME 自动切换去抖代数（feat.md §1.5）
    pub ime_generation: u64,
}

impl Global for SharedData {}

impl SharedData {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            entries: Vec::new(),
            keys: Vec::new(),
            pinyin: Vec::new(),
            icons: HashMap::new(),
            scan_started: false,
            scan_done: false,
            notify_on_scan_done: false,
            hotkey_ok: true,
            last_hidden_at: None,
            last_query: String::new(),
            window_moved: false,
            last_window_bounds: None,
            ime_generation: 0,
        }
    }

    /// 替换全量条目并重建搜索索引。
    pub fn set_entries(&mut self, entries: Vec<AppEntry>) {
        self.keys = entries
            .iter()
            .map(|e| (e.name.to_lowercase(), e.exe_stem().to_lowercase()))
            .collect();
        self.pinyin = entries.iter().map(|e| PinyinIndex::build(&e.name)).collect();
        self.entries = entries;
    }

    /// 在最前插入单个条目（拖入文件置顶）并更新索引。
    pub fn insert_entry_front(&mut self, entry: AppEntry) {
        self.keys
            .insert(0, (entry.name.to_lowercase(), entry.exe_stem().to_lowercase()));
        self.pinyin.insert(0, PinyinIndex::build(&entry.name));
        self.entries.insert(0, entry);
    }

    /// 删除指定条目并同步删除搜索索引（右键「删除此快速打开」）。
    pub fn remove_entry_at(&mut self, idx: usize) {
        if idx >= self.entries.len() {
            return;
        }
        self.entries.remove(idx);
        if idx < self.keys.len() {
            self.keys.remove(idx);
        }
        if idx < self.pinyin.len() {
            self.pinyin.remove(idx);
        }
    }

    /// 把已有条目移到最前（搜索索引同步移动）。
    pub fn move_entry_to_front(&mut self, idx: usize) {
        if idx == 0 || idx >= self.entries.len() {
            return;
        }
        let entry = self.entries.remove(idx);
        self.entries.insert(0, entry);
        if idx < self.keys.len() {
            let key = self.keys.remove(idx);
            self.keys.insert(0, key);
        }
        if idx < self.pinyin.len() {
            let py = self.pinyin.remove(idx);
            self.pinyin.insert(0, py);
        }
    }

    /// 把条目从 from 移到 to（拖拽排序），搜索索引同步移动。
    /// keys/pinyin 与 entries 平行，只动 entries 会造成搜索与显示错位。
    pub fn reorder_entry(&mut self, from: usize, to: usize) {
        if from == to || from >= self.entries.len() || to >= self.entries.len() {
            return;
        }
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        if from < self.keys.len() {
            let key = self.keys.remove(from);
            self.keys.insert(to, key);
        }
        if from < self.pinyin.len() {
            let py = self.pinyin.remove(from);
            self.pinyin.insert(to, py);
        }
    }

    /// 搜索：返回按匹配强度降序（同级按名称本地化排序）的条目下标。
    pub fn search_indices(&self, raw_query: &str) -> Vec<usize> {
        let kw = normalize_keyword(raw_query);
        if kw.is_empty() {
            return (0..self.entries.len()).collect();
        }
        let mut hits: Vec<(usize, u8)> = Vec::new();
        for (i, (name_l, exe_l)) in self.keys.iter().enumerate() {
            if let Some(score) = match_score(name_l, exe_l, &self.pinyin[i], &kw) {
                hits.push((i, score as u8));
            }
        }
        hits.sort_by(|a, b| {
            b.1.cmp(&a.1).then_with(|| {
                crate::pinyin_search::compare_names(&self.entries[a.0].name, &self.entries[b.0].name)
            })
        });
        // 「上次」：该关键字上次启动过的程序排最前，其余元素相对顺序不变
        if let Some(last_path) = self.config.last_opened.get(&kw) {
            if let Some(pos) = hits
                .iter()
                .position(|(i, _)| self.entries[*i].path_key() == *last_path)
            {
                let last = hits.remove(pos);
                hits.insert(0, last);
            }
        }
        hits.into_iter().map(|(i, _)| i).collect()
    }

    /// 当前关键字对应的「上次启动」目标路径（归一化关键字查找）。
    pub fn last_opened_path(&self, raw_query: &str) -> Option<&str> {
        let kw = normalize_keyword(raw_query);
        if kw.is_empty() {
            return None;
        }
        self.config.last_opened.get(&kw).map(|s| s.as_str())
    }

    /// 记录某关键字下成功启动的程序（供下次输入该关键字时置顶并显示「上次」提示）。
    pub fn record_last_opened(&mut self, raw_query: &str, path_key: &str) {
        let kw = normalize_keyword(raw_query);
        if kw.is_empty() {
            return;
        }
        if self.config.last_opened.get(&kw).map(|s| s.as_str()) != Some(path_key) {
            self.config.last_opened.insert(kw, path_key.to_string());
            self.config.save();
        }
    }

    /// 持久化当前顺序（order 落盘，feat.md §5.1）。
    pub fn persist_order(&mut self) {
        self.config.order = crate::merge::current_order(&self.entries);
        self.config.save();
    }

    /// 持久化 pinned 列表（feat.md §2.5）。
    pub fn persist_pinned(&mut self) {
        self.config.save();
    }
}

/// 窗口句柄登记（单例窗口管理）。
pub struct WindowsRef {
    pub main: Option<WindowHandle<Launcher>>,
    pub settings: Option<WindowHandle<Settings>>,
    pub about: Option<WindowHandle<About>>,
}

impl Global for WindowsRef {}

impl WindowsRef {
    pub fn new() -> Self {
        Self { main: None, settings: None, about: None }
    }
}

// ---------------------------------------------------------------------------
// 窗口几何
// ---------------------------------------------------------------------------

/// 计算主窗口总尺寸（宽度随每排个数，高度随内容自适应，feat.md §1.3）。
/// 窗口即面板本身（无边距），+2 为面板边框。
pub fn main_window_size(cols: usize, item_count: usize, banner: bool) -> gpui::Size<Pixels> {
    let rows = item_count.div_ceil(cols.max(1)).min(MAX_ROWS).max(1);
    let mut height = 2.0
        + PANEL_PT
        + SEARCH_H
        + SEARCH_MB
        + TITLE_H
        + rows as f32 * CELL_H
        + 2.0  // footer 上边距
        + FOOTER_H
        + PANEL_PB;
    if banner {
        height += BANNER_MT + BANNER_H;
    }
    size(px(panel_width(cols)), px(height))
}

/// 默认定位：当前屏幕工作区水平居中、顶部约 18% 处；过高时上移（feat.md §1.3）。
pub fn default_main_bounds(target: gpui::Size<Pixels>) -> Bounds<Pixels> {
    let (wx, wy, ww, wh) = win::work_area();
    let scale = win::primary_scale_factor().max(0.5);
    let wx = wx as f32 / scale;
    let wy = wy as f32 / scale;
    let ww = ww as f32 / scale;
    let wh = wh as f32 / scale;
    let w = target.width.to_f64() as f32;
    let h = target.height.to_f64() as f32;
    let x = wx + ((ww - w) / 2.0).max(0.0);
    let mut y = wy + wh * 0.18;
    if y + h > wy + wh {
        y = (wy + wh - h).max(wy);
    }
    Bounds {
        origin: gpui::point(px(x), px(y)),
        size: target,
    }
}

/// 销毁窗口时 Windows 可能把原点报到屏幕外；那种坐标不能当用户摆放位置。
fn bounds_origin_plausible(bounds: Bounds<Pixels>) -> bool {
    let x = bounds.origin.x.to_f64();
    let y = bounds.origin.y.to_f64();
    x > -10_000.0 && y > -10_000.0
}

/// 8 位 RGBA → gpui::Rgba（const 可用；gpui::rgba 非 const）。
pub const fn rgba8(r: u8, g: u8, b: u8, a: u8) -> gpui::Rgba {
    gpui::Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
}

// ---------------------------------------------------------------------------
// 应用入口（main 调用）
// ---------------------------------------------------------------------------

/// 读取配置；首次运行（无配置文件）时按默认值初始化开机自启动。
///
/// 开机启动的权威状态在注册表 Run 键（feat.md §7.2），仅把 `Config` 默认值
/// 改为 true 不会真正自启——必须在首次运行时把 Run 键写入。已有配置文件的
/// 用户不受影响（保留其记录的开关状态）。
fn load_config_with_first_run_init() -> Config {
    let first_run = !Config::path().exists();
    let mut config = Config::load();
    if first_run {
        let enabled = std::env::current_exe()
            .map(|exe| win::autostart::enable(&exe).is_ok())
            .unwrap_or(false);
        config.auto_start = enabled;
        config.save();
    }
    config
}

/// 启动应用：hidden 为 true 时仅驻留托盘不弹窗（开机自启动场景，feat.md §1.7）。
pub fn run(hidden: bool) {
    // 单实例（feat.md §1.6）：二次启动直接静默退出
    if !win::is_first_instance() {
        return;
    }
    let config = load_config_with_first_run_init();

    Application::new().run(move |cx: &mut App| {
        // 事件通道（托盘/热键/拖入）
        let rx = crate::events::init_events();

        init_bindings(cx);
        cx.set_global(SharedData::new(config.clone()));
        cx.set_global(WindowsRef::new());

        // 托盘常驻（feat.md §1.2）
        if let Err(e) = win::tray::init() {
            eprintln!("托盘初始化失败：{e}");
        }

        // 区域外点击检测（feat.md §1.7）：失焦事件覆盖不到的场景由全局鼠标钩子兜底
        if !win::outside_click::init() {
            eprintln!("警告：区域外点击检测启用失败");
        }

        // 全局热键（feat.md §1.1）
        let hotkey_ok = win::hotkey::init(config.hotkey);
        cx.update_global::<SharedData, _>(|g, _| g.hotkey_ok = hotkey_ok);

        // 保活窗口：主窗口销毁后进程不得退出（退出仅经托盘菜单，feat.md §1.2）
        open_keepalive_window(cx);

        // 平台事件泵：主线程消费通道
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            let mut rx = rx;
            while let Some(event) = rx.next().await {
                let Ok(()) = cx.update(|cx| handle_app_event(event, cx)) else { break };
            }
        })
        .detach();

        // 后台扫描开始菜单（feat.md §4）
        start_scan(cx);

        if hidden {
            // 开机自启动：仅驻留托盘；热键失败仍弹窗提醒（feat.md §1.7）
            if !hotkey_ok {
                open_main_window(cx);
            }
        } else {
            open_main_window(cx);
        }
    });
}

/// 启动后台扫描并回填数据。
pub fn start_scan(cx: &mut App) {
    let started = cx.update_global::<SharedData, _>(|g, _| {
        if g.scan_started {
            false
        } else {
            g.scan_started = true;
            true
        }
    });
    if !started {
        return;
    }
    let scan_task: Task<Vec<AppEntry>> =
        cx.background_executor().spawn(async move { scan::scan_start_menu() });
    cx.spawn(async move |cx| {
        let scanned = scan_task.await;
        let _ = cx.update(|cx: &mut App| {
            let (order, pinned) = {
                let g = cx.global::<SharedData>();
                (g.config.order.clone(), g.config.pinned.clone())
            };
            let merged = crate::merge::merge_entries(&order, &pinned, scanned, |p| {
                std::fs::metadata(p).is_ok()
            });
            cx.update_global::<SharedData, _>(|g, _| {
                g.set_entries(merged);
                g.scan_done = true;
            });
            launcher::refresh_open_window(cx);
            load_icons(cx);
            // 托盘「重新扫描应用」触发的扫描完成后弹窗提示（feat.md §4）
            let notify = cx.update_global::<SharedData, _>(|g, _| std::mem::take(&mut g.notify_on_scan_done));
            if notify {
                let count = cx.global::<SharedData>().entries.len();
                win::info_popup("rustart", &format!("重新扫描完成，共 {count} 个应用"));
            }
        });
    })
    .detach();
}

/// 后台提取所有条目图标并回填缓存（feat.md §4.1）。
pub(crate) fn load_icons(cx: &mut App) {
    // 每条任务携带 (path_key, source, target)，按来源走不同提取路径
    let tasks: Vec<(String, EntrySource, PathBuf)> = {
        let g = cx.global::<SharedData>();
        g.entries
            .iter()
            .filter(|e| !g.icons.contains_key(&e.path_key()))
            .map(|e| (e.path_key(), e.source, e.target.clone()))
            .collect()
    };
    if tasks.is_empty() {
        return;
    }
    let icon_task: Task<Vec<(String, image::RgbaImage)>> =
        cx.background_executor().spawn(async move {
            tasks
                .into_iter()
                .filter_map(|(key, source, target)| {
                    let img = match source {
                        EntrySource::Uwp => {
                            win::icons::uwp_icon_rgba(&target.to_string_lossy())
                        }
                        _ => win::icons::exe_icon_rgba(&target),
                    };
                    img.map(|img| (key, img))
                })
                .collect()
        });
    cx.spawn(async move |cx| {
        let icons = icon_task.await;
        let _ = cx.update(|cx: &mut App| {
            cx.update_global::<SharedData, _>(|g, _| {
                for (key, img) in icons {
                    g.icons.insert(key, icon_image::to_render_image(img));
                }
            });
            launcher::refresh_open_window(cx);
        });
    })
    .detach();
}

// ---------------------------------------------------------------------------
// 平台事件处理
// ---------------------------------------------------------------------------

/// 处理托盘/热键/拖入事件。
pub fn handle_app_event(event: AppEvent, cx: &mut App) {
    match event {
        AppEvent::HotkeyPressed => toggle_main_window(cx),
        AppEvent::TrayShow => open_main_window(cx),
        // 重跑启动时的扫描流程（feat.md §4）：中途安装/卸载程序后手动刷新。
        // 清空图标缓存，让 load_icons 全量重提（否则应用升级换图标后仍显示旧图）
        AppEvent::TrayRescan => {
            cx.update_global::<SharedData, _>(|g, _| {
                g.scan_started = false;
                g.scan_done = false;
                g.notify_on_scan_done = true;
                g.icons.clear();
            });
            start_scan(cx);
        }
        AppEvent::TraySettings => Settings::open_settings(cx),
        AppEvent::TrayAbout => About::open_about(cx),
        AppEvent::TrayQuit => cx.quit(),
        AppEvent::FilesDropped(files) => launcher::handle_files_dropped(files, cx),
        // 区域外点击 == Esc：完全隐藏（feat.md §1.7）
        AppEvent::OutsideClick => hide_main_window(cx),
    }
}

/// 热键切换：窗口是活动（前台）窗口时隐藏；否则显示/激活。
///
/// 只看「窗口存在」不够：点击落在不抢焦点的窗口（桌面、置顶工具窗）上时
/// 失焦事件根本不会发生，窗口还开着（可能被盖住，视觉上像已隐藏），
/// 此时按热键应当激活显示，而不是先藏一次让用户以为没反应、再按一次才显示。
pub fn toggle_main_window(cx: &mut App) {
    let active = cx
        .global::<WindowsRef>()
        .main
        .map(|h| h.is_active(cx).unwrap_or(false))
        .unwrap_or(false);
    if active {
        hide_main_window(cx);
    } else {
        open_main_window(cx);
    }
}

/// 打开（或重新创建）主窗口。
pub fn open_main_window(cx: &mut App) {
    // 已打开：聚焦搜索框并全选 → 激活窗口（feat.md §1.4）
    if let Some(handle) = cx.global::<WindowsRef>().main {
        let ok = handle
            .update(cx, |launcher, window, cx| {
                launcher.cancel_pending_hide();
                let input = launcher.input.clone();
                let focus = input.read(cx).focus_handle.clone();
                window.focus(&focus);
                input.update(cx, |i, cx| i.select_all(cx));
                launcher.reset_selection();
                window.activate_window();
                cx.activate(true);
                window.refresh();
            })
            .is_ok();
        if ok {
            raise_main_window(cx);
            return;
        }
    }

    // 5 秒内重新唤起保留搜索词；超时清空（feat.md §3.4）
    let query = {
        let g = cx.global::<SharedData>();
        let keep = g
            .last_hidden_at
            .map(|t| t.elapsed().as_secs_f64() < QUERY_KEEP_SECS)
            .unwrap_or(false);
        if keep {
            g.last_query.clone()
        } else {
            String::new()
        }
    };

    // 定位：拖动过则停在用户摆放的位置（本次运行内），否则默认居中（feat.md §1.3）
    let item_count = cx.global::<SharedData>().entries.len().max(1);
    let cols = cx.global::<SharedData>().config.per_row();
    let target = main_window_size(cols, item_count, false);
    let bounds = {
        let g = cx.global::<SharedData>();
        match (g.window_moved, g.last_window_bounds) {
            (true, Some(mut b)) if bounds_origin_plausible(b) => {
                b.size = target;
                b
            }
            _ => default_main_bounds(target),
        }
    };

    let options = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(MAIN_WINDOW_TITLE.into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        kind: gpui::WindowKind::PopUp, // 无边框悬浮窗、不出现在任务栏（feat.md §1.3）
        focus: true,
        show: true,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };

    // 打开失败不再 panic（windows 子系统下 panic 不可见且直接杀进程），记录后返回
    let handle = match cx.open_window(options, |window, cx| Launcher::open(window, cx, query)) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("打开主窗口失败：{e:#}");
            return;
        }
    };
    cx.update_global::<WindowsRef, _>(|g, _| g.main = Some(handle));
    let _ = handle.update(cx, |_, window, cx| {
        window.activate_window();
        cx.activate(true);
    });

    // 启用外部文件拖入（feat.md §2.5）：GPUI 不暴露 HWND，按标题找到后子类化
    cx.defer(|_| {
        if !win::drop_files::install_for_window(MAIN_WINDOW_TITLE) {
            eprintln!("警告：主窗口文件拖入启用失败");
        }
    });
    raise_main_window(cx);
}

/// 热键唤起时前台常被别的进程占着，立刻拉一次并短延迟再拉一次。
fn raise_main_window(cx: &mut App) {
    win::force_foreground_by_title(MAIN_WINDOW_TITLE);
    cx.spawn(async move |cx| {
        for ms in [50_u64, 150] {
            cx.background_executor()
                .timer(Duration::from_millis(ms))
                .await;
            let _ = cx.update(|_| {
                win::force_foreground_by_title(MAIN_WINDOW_TITLE);
            });
        }
    })
    .detach();
}

/// 隐藏主窗口（记录隐藏时刻与搜索词）。
pub fn hide_main_window(cx: &mut App) {
    let handle = match cx.global::<WindowsRef>().main {
        Some(h) => h,
        None => return,
    };
    let mut query = String::new();
    let mut bounds = None;
    let _ = handle.update(cx, |launcher, window, _| {
        query = launcher.search_query().to_string();
        bounds = Some(window.bounds());
    });
    cx.update_global::<SharedData, _>(|g, _| {
        g.last_hidden_at = Some(Instant::now());
        g.last_query = query;
        if g.window_moved {
            if let Some(bounds) = bounds.filter(|b| bounds_origin_plausible(*b)) {
                g.last_window_bounds = Some(bounds);
            }
        }
    });
    let _ = handle.update(cx, |_, window, _| window.remove_window());
    cx.update_global::<WindowsRef, _>(|g, _| g.main = None);
}

/// 主窗口标题（drop_files 按标题定位 HWND 用）。
pub const MAIN_WINDOW_TITLE: &str = "rustart 快速启动器";

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(names: &[&str]) -> SharedData {
        let mut g = SharedData::new(Config::default());
        let entries: Vec<AppEntry> = names
            .iter()
            .map(|&n| AppEntry::new(n, format!("c:/{n}.exe"), "", EntrySource::StartMenu))
            .collect();
        g.set_entries(entries);
        g
    }

    /// 搜索某名字必须命中该名字自己的条目（keys/pinyin 与 entries 对齐的直接体现）。
    /// 错位时（只重排了 entries）搜索命中的下标会指向别的应用。
    fn assert_search_hits_self(g: &SharedData, name: &str) {
        let idx = g.entries.iter().position(|e| e.name == name).unwrap();
        let hits = g.search_indices(name);
        assert!(hits.contains(&idx), "搜索「{name}」未命中自身条目，命中下标：{hits:?}");
    }

    #[test]
    fn drag_reorder_and_move_first_keep_search_aligned() {
        let mut g = shared(&["微信", "termy", "gitcomet", "计算器"]);
        // 拖拽排序：把 termy(1) 拖到 gitcomet(2) 的位置
        g.reorder_entry(1, 2);
        // 右键「移动到第一个位置」：gitcomet 移到最前
        let idx = g.entries.iter().position(|e| e.name == "gitcomet").unwrap();
        g.move_entry_to_front(idx);
        assert_eq!(g.entries[0].name, "gitcomet");
        for name in ["微信", "termy", "gitcomet", "计算器"] {
            assert_search_hits_self(&g, name);
        }
        // exe 名搜索同样保持对齐
        let idx = g.entries.iter().position(|e| e.name == "termy").unwrap();
        assert!(g.search_indices("termy").contains(&idx));
    }

    #[test]
    fn last_opened_moves_to_front_keeping_rest_order() {
        let mut g = shared(&["微信", "微信支付", "微店", "计算器"]);
        // 输入 w 时默认按匹配度/名称排序
        let before = g.search_indices("w");
        assert!(before.len() >= 2);
        // 假设上次在关键字 w 下启动了排序中靠后的那个
        let target = before[before.len() - 1];
        let path = g.entries[target].path_key();
        g.record_last_opened("W", &path);
        assert_eq!(g.last_opened_path(" w "), Some(path.as_str()));
        let after = g.search_indices("w");
        assert_eq!(after[0], target, "上次启动的条目应排最前");
        // 其余元素相对顺序不变
        assert_eq!(after[1..], before[..before.len() - 1]);
        // 空关键字不产生「上次」置顶
        assert_eq!(g.last_opened_path(""), None);
    }

    #[test]
    fn remove_entry_keeps_search_aligned_and_no_stale_hits() {
        let mut g = shared(&["微信", "termy", "gitcomet", "计算器"]);
        // 右键「删除此快速打开」：删掉中间的 termy
        let idx = g.entries.iter().position(|e| e.name == "termy").unwrap();
        g.remove_entry_at(idx);
        assert_eq!(g.entries.len(), 3);
        assert!(!g.entries.iter().any(|e| e.name == "termy"));
        // 剩余条目搜索仍命中自身（keys/pinyin 同步删除）
        for name in ["微信", "gitcomet", "计算器"] {
            assert_search_hits_self(&g, name);
        }
        // 被删条目不再命中
        assert!(g.search_indices("termy").is_empty());
        // 越界下标安全无操作
        g.remove_entry_at(999);
        assert_eq!(g.entries.len(), 3);
    }
}
