// 全局鼠标监听 + 光标形状检测 + 零延迟窗口同步。
//
// 架构（见 task-3 简报）：
// - rdev 全局钩子线程：低级鼠标钩子回调里更新共享状态机 + 同步窗口位置。
//   Windows 上 rdev 用 WH_MOUSE_LL 低级钩子，坐标为**物理像素**（屏幕坐标系，
//   不受进程 DPI 感知影响——tao 已声明 PerMonitorV2 感知，与钩子坐标一致）。
// - 光标形状轮询线程：30Hz GetCursorInfo 取 hCursor 与标准光标句柄比对；
//   同时承担 tick（100ms 粒度）驱动滚动退出/闲置入睡。
//
// 零延迟路径：mouse_move 回调内直接 set_position，不做节流合并
// （Task 3 简报决策：先直接调，实测卡顿再优化）。

use std::sync::Mutex;
use std::time::Instant;

use tauri::{Emitter, Manager};

use crate::state_machine::{MouseState, StateMachine};

/// 光标形状轮询周期：30Hz ≈ 33ms。
const CURSOR_POLL_INTERVAL_MS: u64 = 33;
/// macOS 占位 tick 线程的周期。
#[cfg(target_os = "macos")]
const TICK_INTERVAL_MS: u64 = 100;
/// Q 版形象相对光标热点的偏移（物理像素）：右下角 (+16, +16)。
/// 使 Q 版出现在箭头指针的右下方，不遮挡热点本身。
const CURSOR_OFFSET_X: f64 = 16.0;
const CURSOR_OFFSET_Y: f64 = 16.0;

/// 所有线程共享的可变状态。
struct SharedState {
    machine: StateMachine,
    /// 最近一次 mouse_move 的物理像素坐标（用于状态 emit 时附带位置）。
    last_pos: (f64, f64),
    /// 最近一次发送给前端的状态；只有变化才 emit。
    last_sent_state: Option<MouseState>,
}

impl SharedState {
    fn new(idle_timeout_secs: u64) -> Self {
        Self {
            machine: StateMachine::new(idle_timeout_secs),
            last_pos: (0.0, 0.0),
            last_sent_state: None,
        }
    }
}

/// 进程级单调时钟起点。所有 `now_ms` 都由它派生，
/// 保证严格单调递增（state_machine::tick 的减法非 saturating）。
fn now_ms_since(start: Instant) -> u128 {
    start.elapsed().as_millis()
}

/// 状态变化时推送事件给前端并打日志。
fn notify_if_changed(app: &tauri::AppHandle, shared: &mut SharedState) {
    let new_state = shared.machine.state;
    if shared.last_sent_state == Some(new_state) {
        return; // 只有状态改变才 emit，避免每个 move 事件都发
    }
    shared.last_sent_state = Some(new_state);
    let (x, y) = shared.last_pos;
    println!(
        "[lzy-mouse] state -> {:?} at ({:.0}, {:.0})",
        new_state, x, y
    );
    let payload = serde_json::json!({
        "state": format!("{:?}", new_state),
        "x": x,
        "y": y,
    });
    if let Err(e) = app.emit("mouse-state", payload) {
        eprintln!("[lzy-mouse] emit mouse-state failed: {e}");
    }
}

// ---------------------------------------------------------------------------
// 窗口位置换算
// ---------------------------------------------------------------------------

/// 屏幕物理坐标 → 窗口目标位置（物理像素）。
///
/// 每个显示器缩放系数可能不同（PerMonitorV2）：
/// 先按点查询鼠标所在显示器拿它的 scale_factor，再放大逻辑偏移。
/// 简报中「rdev 给逻辑像素需乘缩放」经查证不成立（rdev 走 WH_MOUSE_LL 物理坐标），
/// 因此只对偏移量做缩放换算，坐标原样使用。
fn window_position_for(
    app: &tauri::AppHandle,
    x: f64,
    y: f64,
) -> Result<tauri::PhysicalPosition<i32>, String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not found".to_string())?;

    // 找到光标所在显示器 → 该显示器的 scale_factor；失败退回窗口自身系数。
    let scale: f64 = window
        .monitor_from_point(x, y)
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .or_else(|| window.scale_factor().ok())
        .unwrap_or(1.0);

    Ok(tauri::PhysicalPosition::new(
        (x + CURSOR_OFFSET_X * scale).round() as i32,
        (y + CURSOR_OFFSET_Y * scale).round() as i32,
    ))
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

pub fn start(app_handle: tauri::AppHandle) {
    let epoch = Instant::now();
    let idle_timeout_secs = 60u64; // TODO(Task 5): 从设置读取

    let shared = std::sync::Arc::new(Mutex::new(SharedState::new(idle_timeout_secs)));

    // ---- rdev 全局钩子线程 ----
    {
        let app = app_handle.clone();
        let shared = shared.clone();
        let hook_epoch = epoch;
        std::thread::Builder::new()
            .name("lzy-rdev-hook".into())
            .spawn(move || {
                let result = rdev::listen(move |event: rdev::Event| {
                    handle_rdev_event(&app, &shared, hook_epoch, event);
                });
                if let Err(e) = result {
                    eprintln!("[lzy-mouse] rdev listen failed: {e:?}");
                }
            })
            .expect("failed to spawn rdev hook thread");
    }

    // ---- 光标轮询 + tick 线程 ----
    #[cfg(target_os = "windows")]
    {
        let app = app_handle.clone();
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("lzy-cursor-poll".into())
            .spawn(move || cursor_poll_loop(app, shared))
            .expect("failed to spawn cursor poll thread");
    }
    #[cfg(target_os = "macos")]
    {
        // macOS 光标检测占位（NSCursor 实机验证时补全）；
        // 仅启动纯 tick 驱动，形状恒为 Unknown。
        let app = app_handle;
        let shared = shared.clone();
        let _ = shared;
        std::thread::Builder::new()
            .name("lzy-tick".into())
            .spawn(move || macos_tick_loop(app, shared))
            .expect("failed to spawn tick thread");
    }
}

// ---------------------------------------------------------------------------
// rdev 事件处理（在钩子回调线程上执行，保持轻量）
// ---------------------------------------------------------------------------

fn handle_rdev_event(
    app: &tauri::AppHandle,
    shared: &std::sync::Arc<Mutex<SharedState>>,
    epoch: Instant,
    event: rdev::Event,
) {
    let now = now_ms_since(epoch);
    match event.event_type {
        rdev::EventType::MouseMove { x, y } => {
            // 计算与上次坐标的距离供 Drag 判定。
            let distance = {
                let mut guard = match shared.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                let dx = x - guard.last_pos.0;
                let dy = y - guard.last_pos.1;
                let dist = (dx * dx + dy * dy).sqrt();
                guard.last_pos = (x, y);
                dist
            };
            sync_window(app, x, y);

            let mut guard = match shared.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.machine.on_mouse_move(now, distance);
            notify_if_changed(app, &mut guard);
        }
        rdev::EventType::ButtonPress(button) => {
            if matches!(button, rdev::Button::Left | rdev::Button::Right) {
                let mut guard = match shared.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                guard.machine.on_mouse_press();
                notify_if_changed(app, &mut guard);
            }
        }
        rdev::EventType::ButtonRelease(_button) => {
            let mut guard = match shared.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.machine.on_mouse_release(now);
            notify_if_changed(app, &mut guard);
        }
        rdev::EventType::Wheel { .. } => {
            let mut guard = match shared.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.machine.on_scroll(now);
            notify_if_changed(app, &mut guard);
        }
        _ => {}
    }
}

/// 零延迟窗口跟随：move 回调内直接 set_position。
fn sync_window(app: &tauri::AppHandle, x: f64, y: f64) {
    if let Some(window) = app.get_webview_window("main") {
        match window_position_for(app, x, y) {
            Ok(pos) => {
                if let Err(e) = window.set_position(pos) {
                    eprintln!("[lzy-mouse] set_position failed: {e}");
                }
            }
            Err(e) => eprintln!("[lzy-mouse] position calc failed: {e}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Windows 光标形状检测
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod win_cursor {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorInfo, LoadCursorW, CURSORINFO, CURSOR_SHOWING, HCURSOR, IDC_APPSTARTING,
        IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_WAIT,
    };

    use crate::state_machine::CursorShape;

    /// 预解析的标准光标句柄表。LoadCursorW 不共享系统句柄时会失配，
    /// 此时全部落 Unknown —— 行为退化为 Idle 显示，不影响正确性关键路径。
    pub struct CursorHandles {
        arrow: HCURSOR,
        hand: HCURSOR,
        ibeam: HCURSOR,
        busy: HCURSOR,
        wait: HCURSOR,
    }

    impl CursorHandles {
        pub fn load() -> Self {
            unsafe {
                Self {
                    arrow: load(IDC_ARROW),
                    hand: load(IDC_HAND),
                    ibeam: load(IDC_IBEAM),
                    busy: load(IDC_APPSTARTING),
                    wait: load(IDC_WAIT),
                }
            }
        }

        fn classify(&self, h: HCURSOR) -> CursorShape {
            if h == self.hand {
                return CursorShape::Hand;
            }
            if h == self.ibeam {
                return CursorShape::IBeam;
            }
            if h == self.busy {
                return CursorShape::Busy; // AppStarting：后台忙
            }
            if h == self.wait {
                return CursorShape::Wait; // 沙漏：前台忙
            }
            if h == self.arrow {
                return CursorShape::Arrow;
            }
            CursorShape::Unknown
        }
    }

    unsafe fn load(id: windows::core::PCWSTR) -> HCURSOR {
        LoadCursorW(None, id).unwrap_or_default()
    }

    /// 单次轮询：取当前光标句柄并分类。光标隐藏时返回 None（保持现状）。
    pub fn poll(handles: &CursorHandles) -> Option<CursorShape> {
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            GetCursorInfo(&mut info).ok()?;
        }
        if info.flags.0 & CURSOR_SHOWING.0 == 0 {
            return None; // 光标隐藏（如播放器、触屏）：不打扰当前状态
        }
        Some(handles.classify(info.hCursor))
    }
}

#[cfg(target_os = "windows")]
fn cursor_poll_loop(app: tauri::AppHandle, shared: std::sync::Arc<Mutex<SharedState>>) {
    let epoch = Instant::now();
    let handles = win_cursor::CursorHandles::load();

    loop {
        // 1. 光标形状 → 状态机
        if let Some(shape) = win_cursor::poll(&handles) {
            let mut guard = lock(&shared);
            guard.machine.on_cursor_shape(shape);
            notify_if_changed(&app, &mut guard);
        }

        // 2. tick：滚动静默退出 + 闲置入睡（100ms 粒度）
        run_tick(&app, &shared, epoch);

        std::thread::sleep(std::time::Duration::from_millis(CURSOR_POLL_INTERVAL_MS));
    }
}

// ---------------------------------------------------------------------------
// macOS 占位（README 说明：实机验证时补 NSCursor 实现）
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn macos_tick_loop(app: tauri::AppHandle, shared: std::sync::Arc<Mutex<SharedState>>) {
    let epoch = Instant::now();
    loop {
        run_tick(&app, &shared, epoch);
        std::thread::sleep(std::time::Duration::from_millis(TICK_INTERVAL_MS));
    }
}

// ---------------------------------------------------------------------------
// 公共小工具
// ---------------------------------------------------------------------------

fn run_tick(
    app: &tauri::AppHandle,
    shared: &std::sync::Arc<Mutex<SharedState>>,
    epoch: Instant,
) {
    let now = now_ms_since(epoch);
    let mut guard = lock(shared);
    guard.machine.tick(now);
    notify_if_changed(app, &mut guard);
}

/// Mutex 中毒时直接取内部数据：状态机逻辑不会 panic 出锁，
/// 中毒最可能源于同线程栈展开，继续运行比丢全局监听更安全。
fn lock(shared: &Mutex<SharedState>) -> std::sync::MutexGuard<'_, SharedState> {
    match shared.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}
