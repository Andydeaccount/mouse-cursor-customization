// 全局鼠标监听 + 光标形状检测 + 零延迟窗口同步。
//
// Windows：使用原生 WH_MOUSE_LL 低级鼠标钩子（语义与 rdev 等价），
// 原因：rdev::listen 内部是 GetMessageA 死循环，没有公开 API 安全终止，
// 看门狗触发时无法干净重建。本模块自己维护钩子的安装/卸载/重启。
// macOS：仍用 rdev 做基础事件源（无光标形状检测），无看门狗。
//
// 零延迟路径：mouse_move 回调内直接 set_position，不做节流合并。

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{Emitter, Manager};

use crate::state_machine::{CursorShape, MouseState, StateMachine};

#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
#[cfg(target_os = "windows")]
use windows::Win32::System::Threading::GetCurrentThreadId;
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, MSG, MSLLHOOKSTRUCT,
    WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

/// 光标形状轮询周期：30Hz ≈ 33ms。
const CURSOR_POLL_INTERVAL_MS: u64 = 33;
/// macOS 占位 tick 线程的周期。
#[cfg(target_os = "macos")]
const TICK_INTERVAL_MS: u64 = 100;
/// 「可见角色」到光标的固定距离（物理像素基准，运行时再乘缩放系数）。
/// 图片在 256px 画布内的可见 bbox 顶边恒定约 5.9%（y0≈15/256），即图片上缘
/// 到人头顶的透明 padding 是图片高度的固定比例。因此把人头顶钉在热点下方
/// 一个固定距离，就能让「人到光标的距离」不随显示尺寸变化——修复「越大越远」。
/// 形象显示尺寸由托盘当前值经 crate::tray::sprite_size_px() 提供。
/// 人头顶到光标的竖直距离（px）。
const SPRITE_HEAD_GAP_PX: f64 = 8.0;
/// 图片左缘到光标的水平距离（px）。
const SPRITE_SIDE_GAP_PX: f64 = 6.0;
/// 图片上缘到人头顶的透明 padding 占图片高度的比例（256px 画布 y0≈15）。
const HEAD_PAD_RATIO: f64 = 15.0 / 256.0;

/// 看门狗检查周期（秒）。
const WATCHDOG_INTERVAL_SECS: u64 = 30;
/// 看门狗触发阈值（秒）：超过此时间未收到任何钩子事件且系统鼠标实际在动，
/// 才判定钩子可能卡死并尝试重建。保守设置，宁可漏报也不误触发。
const WATCHDOG_STALL_SECS: u64 = 60;
/// 连续重建失败后的最大重试次数；超过则放弃，避免无限循环。
const WATCHDOG_MAX_RETRIES: u32 = 3;

/// 全局「是否需要重建鼠标钩子」。由看门狗设置、钩子线程读取。
static NEED_REHOOK: AtomicBool = AtomicBool::new(false);
/// 看门狗是否已给出放弃信号（连续失败过）。
static WATCHDOG_GAVE_UP: AtomicBool = AtomicBool::new(false);
/// 当前已完成的重建次数（调试用）。
static REHOOK_COUNT: AtomicU64 = AtomicU64::new(0);

/// 事件序号，保证前端丢弃乱序/重复 payload。
static EVENT_SEQ: AtomicU64 = AtomicU64::new(0);
/// 最近收到钩子事件的时间戳（毫秒 since epoch），0 表示尚未收到。
static LAST_HOOK_EVENT_MS: AtomicU64 = AtomicU64::new(0);

/// macOS：是否已授予「输入监控」权限。仅 macOS 路径使用；
/// 未授权时角色停在角落待机，授权后由轮询循环自动开钩。
#[cfg(target_os = "macos")]
static LISTEN_ACCESS_GRANTED: AtomicBool = AtomicBool::new(false);

/// 钩子线程写、window-mover 线程读的最新鼠标物理坐标。
///
/// 架构要点：WH_MOUSE_LL 低级钩子回调若阻塞超过约 300ms 会被系统强制摘钩，
/// 而 Tauri 的 set_position / monitor_from_point 都要同步发给主 UI 线程执行——
/// 一旦主线程被「拖动设置窗标题栏的模态移动循环」占住，这些调用就卡住整个钩子，
/// 表现为鼠标本身都卡 1-2 秒。
///
/// 因此钩子回调里**绝不直接碰窗口**：只把坐标写进这里立即返回，
/// 由独立的 window-mover 线程异步读取并搬窗。它被阻塞最多只是窗口晚几帧，
/// 绝不影响鼠标本身。
static LATEST_CURSOR_POS: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));

/// 所有线程共享的可变状态。
struct SharedState {
    machine: StateMachine,
    /// 最近一次真实输入（move/press/release/scroll）的时间戳。
    /// 用于托盘动态阈值下的闲置入睡判定。
    last_input_ms: Option<u128>,
    /// 最近一次 mouse_move 的物理像素坐标；None 表示尚未收到首个 move，
    /// 该阶段的状态一律不对外发送，避免「初始态 Idle@(0,0)」幽灵帧。
    last_pos: Option<(f64, f64)>,
    /// 最近一次发送给前端的状态；只有变化才 emit。
    last_sent_state: Option<MouseState>,
}

impl SharedState {
    fn new() -> Self {
        Self {
            // 状态机内置入睡停用（timeout=0）；入睡改在 run_tick 里按托盘阈值判定。
            machine: StateMachine::new(0),
            last_input_ms: None,
            last_pos: None,
            last_sent_state: None,
        }
    }

    fn note_input(&mut self, now_ms: u128) {
        self.last_input_ms = Some(now_ms);
    }
}

/// 进程级单调时钟起点。所有 `now_ms` 都由它派生，
/// 保证严格单调递增（state_machine::tick 的减法非 saturating）。
fn now_ms_since(start: Instant) -> u128 {
    start.elapsed().as_millis()
}

/// 状态变化时需要对外投递的信息。
struct StateNotification {
    state: MouseState,
    x: f64,
    y: f64,
}

/// 【锁内】检查状态是否变化；变化则收集通知数据并记录已发送。
///
/// 注意：此函数只做纯内存操作，**绝不**在此做 println/emit——
/// 它会被 WH_MOUSE_LL 回调线程调用，Windows 对低级钩子回调有
/// 超时限制（约 300ms 未返回即强制摘钩），任何阻塞都可能导致全局监听消失。
fn collect_if_changed(shared: &mut SharedState) -> Option<StateNotification> {
    let new_state = shared.machine.state;
    if shared.last_sent_state == Some(new_state) {
        return None; // 只有状态改变才 emit，避免每个 move 事件都发
    }
    let (x, y) = shared.last_pos?;
    shared.last_sent_state = Some(new_state);
    Some(StateNotification { state: new_state, x, y })
}

/// 【锁外】把状态变化投递给前端（println + tauri emit）。
///
/// 必须在释放共享锁之后调用：emit 涉及 IPC、println 涉及 stdout 锁，
/// 两者耗时不可控，不能占用钩子回调持有的锁。
fn deliver_notification(app: &tauri::AppHandle, n: &StateNotification) {
    let seq = EVENT_SEQ.fetch_add(1, Ordering::Relaxed);
    println!(
        "[lzy-mouse] state -> {:?} at ({:.0}, {:.0}) seq={seq}",
        n.state, n.x, n.y
    );
    let payload = serde_json::json!({
        "state": format!("{:?}", n.state),
        "x": n.x,
        "y": n.y,
        "seq": seq,
    });
    if let Err(e) = app.emit("mouse-state", payload) {
        eprintln!("[lzy-mouse] emit mouse-state failed: {e}");
    }
}

// ---------------------------------------------------------------------------
// 窗口位置换算 + 屏幕边缘 clamp
// ---------------------------------------------------------------------------

/// 屏幕物理坐标 → 窗口目标位置（物理像素），并 clamp 到当前显示器内。
///
/// 每个显示器缩放系数可能不同（PerMonitorV2）：
/// 先按点查询鼠标所在显示器拿它的 scale_factor，再放大逻辑偏移。
/// rdev 走 WH_MOUSE_LL 物理坐标，因此坐标原样使用，只对偏移量做缩放。
fn window_position_for(
    app: &tauri::AppHandle,
    x: f64,
    y: f64,
) -> Result<tauri::PhysicalPosition<i32>, String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not found".to_string())?;

    let monitor = window
        .monitor_from_point(x, y)
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
        .or_else(|| window.current_monitor().ok().flatten());

    let (mon_left, mon_top, mon_right, mon_bottom) = match monitor {
        Some(m) => {
            let pos = m.position();
            let size = m.size();
            let right = pos.x + size.width as i32;
            let bottom = pos.y + size.height as i32;
            // 防御：如果 OS 返回异常尺寸，至少允许在无限大坐标系里放置。
            if right <= pos.x || bottom <= pos.y {
                (i32::MIN, i32::MIN, i32::MAX, i32::MAX)
            } else {
                (pos.x, pos.y, right, bottom)
            }
        }
        None => (i32::MIN, i32::MIN, i32::MAX, i32::MAX),
    };

    let scale: f64 = window
        .monitor_from_point(x, y)
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .or_else(|| window.scale_factor().ok())
        .unwrap_or(1.0);

    let ww = window.outer_size().map(|s| s.width as i32).unwrap_or(160);
    let wh = window.outer_size().map(|s| s.height as i32).unwrap_or(160);

    // ---- 固定「可见角色」距离 + 象限翻转 ----
    // 设计目标：可见的 Q 版人到光标的距离恒定，不随显示尺寸变化。
    //
    // 为什么不能钉「图片边缘」：8 张图在 256px 画布内的可见 bbox 顶边都
    // 恒定约 5.9%（y0≈15/256），即图片上缘到人头顶的透明 padding 是图片
    // 高度的固定比例。钉图片上缘 → 图越大 padding 越大 → 人离光标越远
    // （用户实测反馈）。改为钉「人头顶」：图片上缘放在人头顶上方一个图片
    // 比例的位置，光标到人头顶保持恒定。
    //
    // 图片在窗口内按 --sprite-size 居中显示，所以：
    //   窗口中心 = 图片中心 = (图片上缘 + sprite/2, 图片左缘 + sprite/2)。
    // 竖直方向让「人头顶」位于热点下方 FIXED_HEAD_GAP：
    //   图片上缘 = 热点 + FIXED_HEAD_GAP - HEAD_PAD·sprite
    // 水平方向让「图片左缘」位于热点右侧 FIXED_SIDE_GAP（与尺寸无关），
    // 空间不足时翻到热点左侧。
    let sprite = crate::tray::sprite_size_px() as f64;
    let scale_f = scale;
    let sprite_phys = sprite * scale_f;

    // 人头顶到光标热点的固定距离（物理 px），所有尺寸一致。
    let head_gap = SPRITE_HEAD_GAP_PX * scale_f;
    // 图片左缘到光标热点的固定距离（物理 px）。
    let side_gap = SPRITE_SIDE_GAP_PX * scale_f;
    // 图片上缘到人头顶的透明 padding 占图片高度的比例（256px 画布 y0≈15）。
    let head_pad = HEAD_PAD_RATIO * sprite_phys;

    // 图片可见框的上缘/左缘（物理坐标）。
    let mut top = y + head_gap - head_pad;
    let mut left = x + side_gap;

    // 翻转 Y：下方放不下「人头顶 + 完整图片」就翻到热点上方（人头顶改贴在热点上方）。
    if top + sprite_phys > mon_bottom as f64 - SPRITE_HEAD_GAP_PX * scale_f {
        top = y - head_gap - (sprite_phys - head_pad);
    }
    // 翻转 X：右侧放不下就翻到热点左侧（图片右缘贴热点左侧固定距离）。
    if left + sprite_phys > mon_right as f64 - SPRITE_SIDE_GAP_PX * scale_f {
        left = x - side_gap - sprite_phys;
    }

    // 图片中心 = 窗口中心，反推窗口左上角。
    let raw_x = left + sprite_phys / 2.0 - ww as f64 / 2.0;
    let raw_y = top + sprite_phys / 2.0 - wh as f64 / 2.0;

    // clamp 目标窗口完整落在显示器内；窗口比显示器大时贴左上。
    let min_x = mon_left.min(mon_right - ww);
    let max_x = mon_right - ww;
    let min_y = mon_top.min(mon_bottom - wh);
    let max_y = mon_bottom - wh;

    let clamped_x = raw_x.clamp(min_x as f64, max_x as f64);
    let clamped_y = raw_y.clamp(min_y as f64, max_y as f64);

    Ok(tauri::PhysicalPosition::new(
        clamped_x.round() as i32,
        clamped_y.round() as i32,
    ))
}

/// 实际搬窗：计算目标位置并 set_position。
/// 只由 window-mover 线程调用，绝不在钩子回调里调（见 LATEST_CURSOR_POS 注释）。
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

/// window-mover 线程：以固定频率读最新鼠标坐标并异步搬窗。
///
/// 这是「窗口跟随」的唯一执行者。钩子回调只写 LATEST_CURSOR_POS，
/// 这里以 ~120Hz 取出并调 sync_window。即使主线程被模态循环占住导致
/// set_position 阻塞，也只是窗口晚几帧，钩子（鼠标）永不受影响。
fn window_mover_loop(app: tauri::AppHandle) {
    let mut last_moved: Option<(i32, i32)> = None;
    loop {
        std::thread::sleep(Duration::from_millis(8)); // ~120Hz，远快于感知
        let (x, y) = match LATEST_CURSOR_POS.lock() {
            Ok(p) => *p,
            Err(poisoned) => *poisoned.into_inner(),
        };
        // 没动过就跳过，省得空转调窗口 API。
        let key = (x.round() as i32, y.round() as i32);
        if last_moved == Some(key) {
            continue;
        }
        last_moved = Some(key);
        sync_window(&app, x, y);
    }
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

pub fn start(app_handle: tauri::AppHandle) {
    let epoch = Instant::now();
    let shared = std::sync::Arc::new(Mutex::new(SharedState::new()));
    // window-mover 线程在所有 cfg 分支之后才启动，先留一份句柄，
    // 避免被 Windows/macOS 分支里的赋值 move 走。
    let mover_app = app_handle.clone();

    #[cfg(target_os = "windows")]
    {
        let app = app_handle.clone();
        let hook_shared = shared.clone();
        let hook_epoch = epoch;
        std::thread::Builder::new()
            .name("lzy-mouse-hook".into())
            .spawn(move || windows_hook_loop(app, hook_shared, hook_epoch))
            .expect("failed to spawn mouse hook thread");

        spawn_watchdog(app_handle.clone(), epoch);

        let poll_app = app_handle;
        let poll_shared = shared;
        let poll_epoch = epoch;
        std::thread::Builder::new()
            .name("lzy-cursor-poll".into())
            .spawn(move || cursor_poll_loop(poll_app, poll_shared, poll_epoch))
            .expect("failed to spawn cursor poll thread");
    }

    #[cfg(target_os = "macos")]
    {
        // ---- 输入监控权限门禁 ----
        // 未授权时 rdev::listen 会静默收不到事件（角色僵住像死机）。
        // 改为：未授权 → 角色停角落待机 + 每秒轮询权限；授权后自动开钩跟随。
        let granted = crate::macos_perm::has_listen_access();
        LISTEN_ACCESS_GRANTED.store(granted, Ordering::Relaxed);
        if !granted {
            // 触发一次系统授权弹窗（仅首次有效；之后只能去设置手动开）。
            let after = crate::macos_perm::request_listen_access();
            LISTEN_ACCESS_GRANTED.store(after, Ordering::Relaxed);
            println!(
                "[lzy-mouse] macOS listen access: {}",
                if after { "granted" } else { "pending (corner-standby)" }
            );
        }

        if LISTEN_ACCESS_GRANTED.load(Ordering::Relaxed) {
            spawn_macos_listener(app_handle.clone(), shared.clone(), epoch);
        } else {
            // 待机：把角色停到屏幕角落，并每秒检查权限是否已授予。
            spawn_macos_standby(app_handle.clone(), shared.clone(), epoch);
        }

        let tick_app = app_handle;
        let tick_shared = shared;
        let tick_epoch = epoch;
        std::thread::Builder::new()
            .name("lzy-tick".into())
            .spawn(move || macos_tick_loop(tick_app, tick_shared, tick_epoch))
            .expect("failed to spawn tick thread");
    }

    // 窗口搬移线程（两平台共用）：异步跟随，钩子/事件回调永不被窗口调用阻塞。
    std::thread::Builder::new()
        .name("lzy-window-mover".into())
        .spawn(move || window_mover_loop(mover_app))
        .expect("failed to spawn window mover thread");
}

// ---------------------------------------------------------------------------
// Windows 原生低级鼠标钩子
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
struct HookState {
    hhook: HHOOK,
    thread_id: u32,
}

#[cfg(target_os = "windows")]
unsafe impl Send for HookState {}

#[cfg(target_os = "windows")]
static CURRENT_HOOK: std::sync::Mutex<Option<HookState>> = std::sync::Mutex::new(None);

#[cfg(target_os = "windows")]
struct HookContext {
    app: tauri::AppHandle,
    shared: Arc<Mutex<SharedState>>,
    epoch: Instant,
}

#[cfg(target_os = "windows")]
thread_local! {
    static HOOK_CTX: RefCell<Option<HookContext>> = const { RefCell::new(None) };
}

#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug)]
enum MouseAction {
    Move,
    LeftPress,
    LeftRelease,
    RightPress,
    RightRelease,
    Wheel,
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn raw_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        HOOK_CTX.with(|ctx| {
            if let Some(ref ctx) = *ctx.borrow() {
                let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                if let Some(action) = parse_mouse_msg(wparam.0 as u32) {
                    handle_hook_event(
                        &ctx.app,
                        &ctx.shared,
                        ctx.epoch,
                        action,
                        info.pt.x as f64,
                        info.pt.y as f64,
                    );
                }
            }
        });
    }
    CallNextHookEx(None, code, wparam, lparam)
}

#[cfg(target_os = "windows")]
fn parse_mouse_msg(msg: u32) -> Option<MouseAction> {
    match msg {
        WM_MOUSEMOVE => Some(MouseAction::Move),
        WM_LBUTTONDOWN => Some(MouseAction::LeftPress),
        WM_LBUTTONUP => Some(MouseAction::LeftRelease),
        WM_RBUTTONDOWN => Some(MouseAction::RightPress),
        WM_RBUTTONUP => Some(MouseAction::RightRelease),
        WM_MOUSEWHEEL => Some(MouseAction::Wheel),
        // 中键 / X 键不参与核心状态语义，忽略以保持 press/release 对称。
        WM_MBUTTONDOWN | WM_MBUTTONUP => None,
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn windows_hook_loop(app: tauri::AppHandle, shared: Arc<Mutex<SharedState>>, epoch: Instant) {
    let mut retry = 0u32;
    loop {
        if WATCHDOG_GAVE_UP.load(Ordering::Relaxed) {
            break;
        }
        if retry > WATCHDOG_MAX_RETRIES {
            eprintln!("[lzy-mouse] hook watchdog gave up after {retry} retries");
            WATCHDOG_GAVE_UP.store(true, Ordering::Relaxed);
            break;
        }

        HOOK_CTX.with(|ctx| {
            ctx.borrow_mut().replace(HookContext {
                app: app.clone(),
                shared: shared.clone(),
                epoch,
            });
        });

        unsafe {
            let hhook = match SetWindowsHookExW(WH_MOUSE_LL, Some(raw_hook_proc), None, 0) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("[lzy-mouse] SetWindowsHookExW failed: {e}");
                    HOOK_CTX.with(|ctx| { ctx.borrow_mut().take(); });
                    std::thread::sleep(Duration::from_secs(5));
                    retry += 1;
                    continue;
                }
            };

            let thread_id = GetCurrentThreadId();
            if let Ok(mut guard) = CURRENT_HOOK.lock() {
                guard.replace(HookState { hhook, thread_id });
            }

            LAST_HOOK_EVENT_MS.store(now_ms_since(epoch) as u64, Ordering::Relaxed);
            println!("[lzy-mouse] WH_MOUSE_LL installed (tid={thread_id}, retry={retry})");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_QUIT {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            // WM_QUIT 收到：卸载钩子，清掉 thread-local 上下文。
            let _ = UnhookWindowsHookEx(hhook);
            if let Ok(mut guard) = CURRENT_HOOK.lock() {
                guard.take();
            }
            HOOK_CTX.with(|ctx| { ctx.borrow_mut().take(); });
            println!("[lzy-mouse] WH_MOUSE_LL unhooked");
        }

        if NEED_REHOOK.swap(false, Ordering::Relaxed) {
            retry += 1;
            REHOOK_COUNT.fetch_add(1, Ordering::Relaxed);
            println!("[lzy-mouse] rehooking (retry={retry})");
            continue;
        }

        // 非预期退出且没有看门狗请求。
        eprintln!("[lzy-mouse] hook loop exited without rehook request");
        break;
    }
}

#[cfg(target_os = "windows")]
fn handle_hook_event(
    app: &tauri::AppHandle,
    shared: &Arc<Mutex<SharedState>>,
    epoch: Instant,
    action: MouseAction,
    x: f64,
    y: f64,
) {
    LAST_HOOK_EVENT_MS.store(now_ms_since(epoch) as u64, Ordering::Relaxed);
    let now = now_ms_since(epoch);

    let notification = match action {
        MouseAction::Move => {
            let n = {
                let mut guard = lock(shared);
                let distance = match guard.last_pos {
                    Some((lx, ly)) => ((x - lx).powi(2) + (y - ly).powi(2)).sqrt(),
                    None => 0.0,
                };
                guard.last_pos = Some((x, y));
                guard.note_input(now);
                guard.machine.on_mouse_move(now, distance);
                collect_if_changed(&mut guard)
            };
            // 关键：只记录坐标，立即返回。窗口搬移交给 window-mover 线程异步做，
            // 避免在钩子回调里同步 set_position（会被主线程模态移动循环阻塞）。
            if let Ok(mut pos) = LATEST_CURSOR_POS.lock() {
                *pos = (x, y);
            }
            n
        }
        MouseAction::LeftPress | MouseAction::RightPress => {
            let mut guard = lock(shared);
            guard.note_input(now);
            guard.machine.on_mouse_press();
            collect_if_changed(&mut guard)
        }
        MouseAction::LeftRelease | MouseAction::RightRelease => {
            let mut guard = lock(shared);
            guard.note_input(now);
            guard.machine.on_mouse_release(now);
            collect_if_changed(&mut guard)
        }
        MouseAction::Wheel => {
            let mut guard = lock(shared);
            guard.note_input(now);
            guard.machine.on_scroll(now);
            collect_if_changed(&mut guard)
        }
    };

    if let Some(n) = notification {
        deliver_notification(app, &n);
    }
}

#[cfg(target_os = "windows")]
fn stop_current_hook() {
    let state = match CURRENT_HOOK.lock() {
        Ok(g) => *g,
        Err(p) => *p.into_inner(),
    };
    if let Some(hs) = state {
        unsafe {
            let _ = UnhookWindowsHookEx(hs.hhook);
            let _ = PostThreadMessageW(hs.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        println!("[lzy-mouse] watchdog requested hook stop (tid={})", hs.thread_id);
    }
}

#[cfg(target_os = "windows")]
fn spawn_watchdog(_app: tauri::AppHandle, epoch: Instant) {
    std::thread::Builder::new()
        .name("lzy-hook-watchdog".into())
        .spawn(move || {
            let mut last_pos: Option<(i32, i32)> = None;

            loop {
                std::thread::sleep(Duration::from_secs(WATCHDOG_INTERVAL_SECS));
                if WATCHDOG_GAVE_UP.load(Ordering::Relaxed) {
                    break;
                }

                let mut pt = POINT { x: 0, y: 0 };
                let cursor_ok = unsafe { GetCursorPos(&mut pt).is_ok() };
                let now = now_ms_since(epoch);
                let last_event = LAST_HOOK_EVENT_MS.load(Ordering::Relaxed) as u128;

                let mut moved = false;
                if cursor_ok {
                    if let Some((lx, ly)) = last_pos {
                        let dx = pt.x - lx;
                        let dy = pt.y - ly;
                        if dx != 0 || dy != 0 {
                            moved = true;
                        }
                    }
                    last_pos = Some((pt.x, pt.y));
                }

                let stall = if last_event == 0 {
                    0
                } else {
                    now.saturating_sub(last_event)
                };
                println!(
                    "[lzy-mouse] watchdog: stall={stall}ms moved={moved} cursor_ok={cursor_ok}"
                );

                // 保守触发：确有事件流、已卡死阈值、且系统光标在看门狗周期内实际移动过。
                if last_event != 0
                    && stall >= (WATCHDOG_STALL_SECS * 1000) as u128
                    && moved
                {
                    eprintln!("[lzy-mouse] watchdog: hook appears stalled, requesting rehook");
                    NEED_REHOOK.store(true, Ordering::Relaxed);
                    stop_current_hook();
                }
            }
        })
        .expect("failed to spawn hook watchdog thread");
}

// ---------------------------------------------------------------------------
// macOS：输入监听（rdev / CGEventTap）+ 权限待机
// ---------------------------------------------------------------------------

/// 启动 rdev 全局监听线程。仅在已授予「输入监控」权限后调用。
#[cfg(target_os = "macos")]
fn spawn_macos_listener(
    app: tauri::AppHandle,
    shared: Arc<Mutex<SharedState>>,
    epoch: Instant,
) {
    std::thread::Builder::new()
        .name("lzy-rdev-hook".into())
        .spawn(move || rdev_listen_wrapper(app, shared, epoch))
        .expect("failed to spawn rdev hook thread");
}

/// 未授权降级：角色停到主屏右下角待机（显示 sleep 图，不跟手），
/// 每秒轮询权限；一旦用户在系统设置勾选授权，自动启动监听并切回跟手。
/// 这样朋友授权后无需重启 App 即可生效。
#[cfg(target_os = "macos")]
fn spawn_macos_standby(
    app: tauri::AppHandle,
    shared: Arc<Mutex<SharedState>>,
    epoch: Instant,
) {
    std::thread::Builder::new()
        .name("lzy-macos-standby".into())
        .spawn(move || {
            // 先把角色放到角落待机位 + 切到 Sleep 图（仅做这一次）。
            park_window_in_corner(&app);
            force_send_state(&app, &shared, MouseState::Sleep);

            loop {
                std::thread::sleep(Duration::from_secs(1));
                if crate::macos_perm::has_listen_access() {
                    LISTEN_ACCESS_GRANTED.store(true, Ordering::Relaxed);
                    println!("[lzy-mouse] listen access granted, starting listener");
                    spawn_macos_listener(app.clone(), shared.clone(), epoch);
                    break;
                }
            }
        })
        .expect("failed to spawn macos standby thread");
}

/// 把主窗口停到主显示器右下角（留边距），未授权时的「待机位」。
/// 不复用 window_position_for：那套是为「钉住光标」设计的，这里要固定角落。
#[cfg(target_os = "macos")]
fn park_window_in_corner(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let pos = monitor.position();
    let size = monitor.size();
    let Ok(outer) = window.outer_size() else {
        return;
    };
    // 右下角，留 24px 物理边距（约 Retina 上的 12pt 视觉边距）。
    let margin: i32 = 24;
    let x = pos.x + size.width as i32 - outer.width as i32 - margin;
    let y = pos.y + size.height as i32 - outer.height as i32 - margin;
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

/// 强制把某个状态推给前端（绕过「仅变化才发」的去重），
/// 用于待机时无论当前状态如何都显示 Sleep 待机图。
#[cfg(target_os = "macos")]
fn force_send_state(
    app: &tauri::AppHandle,
    shared: &Arc<Mutex<SharedState>>,
    state: MouseState,
) {
    let (x, y) = {
        let mut guard = lock(shared);
        guard.machine.state = state;
        let pos = guard.last_pos.unwrap_or((0.0, 0.0));
        guard.last_sent_state = None; // 清掉去重记忆，保证这次一定发出
        pos
    };
    deliver_notification(app, &StateNotification { state, x, y });
}

#[cfg(target_os = "macos")]
fn rdev_listen_wrapper(
    app: tauri::AppHandle,
    shared: Arc<Mutex<SharedState>>,
    epoch: Instant,
) {
    let result = rdev::listen(move |event: rdev::Event| {
        handle_rdev_event(&app, &shared, epoch, event);
    });
    if let Err(e) = result {
        eprintln!("[lzy-mouse] rdev listen failed: {e:?}");
    }
}

// ---------------------------------------------------------------------------
// rdev 事件处理（Windows/macOS 共享，Windows 原生钩子不使用此路径）
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn handle_rdev_event(
    app: &tauri::AppHandle,
    shared: &std::sync::Arc<Mutex<SharedState>>,
    epoch: Instant,
    event: rdev::Event,
) {
    let now = now_ms_since(epoch);
    LAST_HOOK_EVENT_MS.store(now as u64, Ordering::Relaxed);

    match event.event_type {
        rdev::EventType::MouseMove { x, y } => {
            let notification = {
                let mut guard = lock(shared);
                let distance = match guard.last_pos {
                    Some((lx, ly)) => {
                        let dx = x - lx;
                        let dy = y - ly;
                        (dx * dx + dy * dy).sqrt()
                    }
                    None => 0.0,
                };
                guard.last_pos = Some((x, y));
                guard.note_input(now);
                guard.machine.on_mouse_move(now, distance);
                collect_if_changed(&mut guard)
            };
            // 与 Windows 钩子同理：只记录坐标，搬窗交给 window-mover 线程。
            if let Ok(mut pos) = LATEST_CURSOR_POS.lock() {
                *pos = (x, y);
            }
            if let Some(n) = notification {
                deliver_notification(app, &n);
            }
        }
        rdev::EventType::ButtonPress(button) => {
            if matches!(button, rdev::Button::Left | rdev::Button::Right) {
                let mut guard = lock(shared);
                guard.note_input(now);
                guard.machine.on_mouse_press();
                let n = collect_if_changed(&mut guard);
                drop(guard);
                if let Some(n) = n {
                    deliver_notification(app, &n);
                }
            }
        }
        rdev::EventType::ButtonRelease(button) => {
            if matches!(button, rdev::Button::Left | rdev::Button::Right) {
                let mut guard = lock(shared);
                guard.note_input(now);
                guard.machine.on_mouse_release(now);
                let n = collect_if_changed(&mut guard);
                drop(guard);
                if let Some(n) = n {
                    deliver_notification(app, &n);
                }
            }
        }
        rdev::EventType::Wheel { .. } => {
            let mut guard = lock(shared);
            guard.note_input(now);
            guard.machine.on_scroll(now);
            let n = collect_if_changed(&mut guard);
            drop(guard);
            if let Some(n) = n {
                deliver_notification(app, &n);
            }
        }
        _ => {}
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
                return CursorShape::Busy;
            }
            if h == self.wait {
                return CursorShape::Wait;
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

    pub fn poll(handles: &CursorHandles) -> Option<CursorShape> {
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            GetCursorInfo(&mut info).ok()?;
        }
        if info.flags.0 & CURSOR_SHOWING.0 == 0 {
            return None;
        }
        Some(handles.classify(info.hCursor))
    }
}

#[cfg(target_os = "windows")]
fn cursor_poll_loop(
    app: tauri::AppHandle,
    shared: std::sync::Arc<Mutex<SharedState>>,
    epoch: Instant,
) {
    let handles = win_cursor::CursorHandles::load();
    let mut last_fed_shape: Option<CursorShape> = None;

    loop {
        if WATCHDOG_GAVE_UP.load(Ordering::Relaxed) {
            eprintln!("[lzy-mouse] cursor poll loop exiting because watchdog gave up");
            break;
        }

        if let Some(shape) = win_cursor::poll(&handles) {
            if last_fed_shape != Some(shape) {
                let mut guard = lock(&shared);
                let feed = guard.machine.state != MouseState::Sleep
                    || matches!(shape, CursorShape::Busy | CursorShape::Wait);
                if feed {
                    last_fed_shape = Some(shape);
                    guard.machine.on_cursor_shape(shape);
                }
                let notification = collect_if_changed(&mut guard);
                drop(guard);
                if let Some(n) = notification {
                    deliver_notification(&app, &n);
                }
            }
        }

        run_tick(&app, &shared, epoch);
        std::thread::sleep(std::time::Duration::from_millis(CURSOR_POLL_INTERVAL_MS));
    }
}

// ---------------------------------------------------------------------------
// macOS 占位（README 说明：实机验证时补 NSCursor 实现）
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn macos_tick_loop(
    app: tauri::AppHandle,
    shared: std::sync::Arc<Mutex<SharedState>>,
    epoch: Instant,
) {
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

    let timeout_ms = crate::tray::idle_timeout_ms();
    if timeout_ms > 0
        && matches!(
            guard.machine.state,
            MouseState::Idle | MouseState::HoverClickable | MouseState::HoverText
        )
    {
        if let Some(last_input) = guard.last_input_ms {
            if now - last_input >= timeout_ms as u128 {
                guard.machine.state = MouseState::Sleep;
            }
        }
    }

    let n = collect_if_changed(&mut guard);
    drop(guard);
    if let Some(n) = n {
        deliver_notification(app, &n);
    }
}

/// Mutex 中毒时直接取内部数据：状态机逻辑不会 panic 出锁，
/// 中毒最可能源于同线程栈展开，继续运行比丢全局监听更安全。
fn lock(shared: &Mutex<SharedState>) -> std::sync::MutexGuard<'_, SharedState> {
    match shared.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

// ---------------------------------------------------------------------------
// 素材自检（Rust 侧检查源码目录，dev/prod 都找得到）
// ---------------------------------------------------------------------------

const ASSET_NAMES: &[&str] = &[
    "idle.png",
    "hover_clickable.png",
    "hover_text.png",
    "press.png",
    "drag.png",
    "busy.png",
    "scroll.png",
    "sleep.png",
];

/// 检查 src/assets/li-zeyan/ 下 8 张 PNG 是否存在。
/// 返回缺失的文件名列表（空表示全部存在）。
pub fn missing_assets() -> Vec<String> {
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.join("src").join("assets").join("li-zeyan"))
        .unwrap_or_default();
    ASSET_NAMES
        .iter()
        .filter(|name| !base.join(name).exists())
        .map(|s| s.to_string())
        .collect()
}
