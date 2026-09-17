//! 全局热键（feat.md §1.1）：注册/切换/失败回滚。
//!
//! 基于 RegisterHotKey 的 global-hotkey crate。必须在 GPUI 主线程（有消息泵的线程）
//! 上创建 manager 并注册；事件经 `events::send_event` 送回应用。

use crate::events::{send_event, AppEvent};
use crate::hotkey_cfg::Hotkey;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use parking_lot::Mutex;
use std::sync::OnceLock;

fn hotkey_of(cfg: Hotkey) -> HotKey {
    match cfg {
        Hotkey::CtrlSpace => HotKey::new(Some(Modifiers::CONTROL), Code::Space),
        Hotkey::AltSpace => HotKey::new(Some(Modifiers::ALT), Code::Space),
    }
}

/// GlobalHotKeyManager 内含原生句柄（非 Send/Sync），仅在主线程访问；
/// 包装以满足 static 的 Sync 约束。
struct SendableManager(GlobalHotKeyManager);
unsafe impl Send for SendableManager {}
unsafe impl Sync for SendableManager {}

struct HotkeyStateStore {
    manager: SendableManager,
    /// 当前成功注册的热键（None = 当前无热键，如被占用）
    active: Mutex<Option<HotKey>>,
}

static STATE: OnceLock<HotkeyStateStore> = OnceLock::new();

fn state() -> &'static HotkeyStateStore {
    STATE.get().expect("hotkey::init 尚未调用")
}

/// 初始化热键管理器并安装事件处理器（GPUI 主线程调用一次）。
/// 返回当前配置对应热键是否注册成功。
pub fn init(cfg: Hotkey) -> bool {
    GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
        if event.state() == HotKeyState::Pressed {
            crate::win::allow_set_foreground();
            send_event(AppEvent::HotkeyPressed);
        }
    }));

    let manager = match GlobalHotKeyManager::new() {
        Ok(m) => m,
        Err(_) => return false,
    };
    let _ = STATE.set(HotkeyStateStore {
        manager: SendableManager(manager),
        active: Mutex::new(None),
    });
    register(cfg)
}

/// 注册热键；被其他程序占用时返回 false。
pub fn register(cfg: Hotkey) -> bool {
    let store = state();
    let hk = hotkey_of(cfg);
    if store.manager.0.register(hk).is_err() {
        return false;
    }
    *store.active.lock() = Some(hk);
    true
}

/// 切换热键（feat.md §1.1）：运行中换键即时生效；新组合被占用时注册失败，
/// 自动恢复旧组合（原热键不断线）。返回切换是否成功。
pub fn switch(new_cfg: Hotkey) -> bool {
    let store = state();
    let old_hk = *store.active.lock();

    // 先注销旧热键
    if let Some(hk) = old_hk {
        let _ = store.manager.0.unregister(hk);
    }

    let new_hk = hotkey_of(new_cfg);
    if store.manager.0.register(new_hk).is_ok() {
        *store.active.lock() = Some(new_hk);
        return true;
    }

    // 新组合失败 → 恢复旧组合
    if let Some(hk) = old_hk {
        if store.manager.0.register(hk).is_ok() {
            *store.active.lock() = Some(hk);
        } else {
            *store.active.lock() = None;
        }
    }
    false
}

/// 当前是否有已注册的热键。
pub fn is_active() -> bool {
    state().active.lock().is_some()
}
