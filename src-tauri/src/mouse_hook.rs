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

use crate::state_machine::{CursorShape, MouseState, StateMachine};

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
    /// 最近一次真实输入（move/press/release/scroll）的时间戳。
    /// Task 5 起闲置入睡改由本模块门控（见 run_tick），
    /// 这里镜像一份「最后活跃时刻」用于超时判定——
    /// 状态机自身的 last_activity_ms 是私有的，不便读取；
    /// 且本镜像只统计真实输入，与 state_machine::touch 的语义一致
    /// （on_cursor_shape 不刷新活跃计时，也不应推迟入睡）。
    /// None 表示尚未收到首个输入——与幽灵帧同理，不参与入睡判定。
    last_input_ms: Option<u128>,
    /// 最近一次 mouse_move 的物理像素坐标（用于状态 emit 时附带位置）；
    /// None 表示尚未收到首个 move——该阶段的状态一律不对外发送，
    /// 避免「初始态 Idle@(0,0)」幽灵帧出现在前端。
    last_pos: Option<(f64, f64)>,
    /// 最近一次发送给前端的状态；只有变化才 emit。
    last_sent_state: Option<MouseState>,
}

impl SharedState {
    fn new() -> Self {
        Self {
            // 内建入睡停用（timeout=0）：阈值由托盘动态可变，
            // 入睡改在本模块 run_tick 里按 tray::idle_timeout_ms() 判定。
            // state_machine.rs 一行未动，28 个既有测试全部保留原语义。
            machine: StateMachine::new(0),
            last_input_ms: None,
            last_pos: None,
            last_sent_state: None,
        }
    }

    /// 真实输入发生时调用：刷新共享活跃时间戳并唤醒 Sleep
    /// （对齐 state_machine::touch 的语义；move/press/release/scroll
    /// 本身就会调机器的 touch，这里只维护本模块的镜像）。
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
    println!(
        "[lzy-mouse] state -> {:?} at ({:.0}, {:.0})",
        n.state, n.x, n.y
    );
    let payload = serde_json::json!({
        "state": format!("{:?}", n.state),
        "x": n.x,
        "y": n.y,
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

    let shared = std::sync::Arc::new(Mutex::new(SharedState::new()));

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
    // 必须复用与 hook 线程相同的 epoch：state_machine 记录的是 hook 线程
    // 时钟下的时间戳，poll 线程若自建更晚的 epoch，其 now_ms 可能小于
    // 已记录的时间戳 → tick 的非 saturating 减法下溢（debug panic /
    // release 假超时）。
    #[cfg(target_os = "windows")]
    {
        let app = app_handle.clone();
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("lzy-cursor-poll".into())
            .spawn(move || cursor_poll_loop(app, shared, epoch))
            .expect("failed to spawn cursor poll thread");
    }
    #[cfg(target_os = "macos")]
    {
        // macOS 光标检测占位（NSCursor 实机验证时补全）；
        // 仅启动纯 tick 驱动，形状恒为 Unknown。
        let app = app_handle;
        std::thread::Builder::new()
            .name("lzy-tick".into())
            .spawn(move || macos_tick_loop(app, shared, epoch))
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
            // 单次加锁完成：Drag 距离计算 + last_pos 更新 + 状态机推进。
            let notification = {
                let mut guard = match shared.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                // 计算与上次坐标的距离供 Drag 判定。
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
            sync_window(app, x, y);
            if let Some(n) = notification {
                deliver_notification(app, &n);
            }
        }
        rdev::EventType::ButtonPress(button) => {
            if matches!(button, rdev::Button::Left | rdev::Button::Right) {
                let mut guard = match shared.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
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
            // 与 press 相同的按钮过滤：中键/X 键不参与抓取语义，
            // 忽略其 release 以保持 press/release 配对对称
            // （否则中键松开会误触发 touch 唤醒 Sleep / 恢复计时）。
            if matches!(button, rdev::Button::Left | rdev::Button::Right) {
                let mut guard = match shared.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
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
            let mut guard = match shared.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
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
fn cursor_poll_loop(
    app: tauri::AppHandle,
    shared: std::sync::Arc<Mutex<SharedState>>,
    epoch: Instant,
) {
    let handles = win_cursor::CursorHandles::load();
    // 上次喂给状态机的光标形状。轮询线程缓存它，仅当形状真正变化时才调
    // on_cursor_shape：否则 Sleep 态会被 30Hz 的同形状事件反复唤醒又入睡
    // （on_cursor_shape 不刷新活跃计时 → 同一轮 tick 立即打回 Sleep），
    // 每次唤醒+入睡各 emit 一条事件，造成 Idle/Sleep 双向刷屏。
    let mut last_fed_shape: Option<CursorShape> = None;

    loop {
        // 1. 光标形状 → 状态机（形状未变化时跳过）
        if let Some(shape) = win_cursor::poll(&handles) {
            if last_fed_shape != Some(shape) {
                let mut guard = lock(&shared);
                // Sleep 只能被真实输入（move/press/scroll）唤醒——那些路径
                // 都会 touch() 刷新活跃计时。光标静止时系统光标仍可能在
                // Arrow/Hand 等之间"闪变"（悬停动画、无边框窗口热点切换），
                // 若放行会把刚入睡的状态立即唤醒，再被同轮 tick 打回 Sleep，
                // 循环刷屏。因此 Sleep 期间仅放行 Busy/Wait（最高优先级），
                // 其余形状不喂、也不更新 last_fed_shape——醒后首帧如实喂入。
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

        // 2. tick：滚动静默退出 + 闲置入睡（100ms 粒度）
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

    // Task 5：闲置入睡（阈值由托盘动态设定，0 = 从不）。
    // 判定条件与 state_machine::tick 的原 Sleep 分支保持一致：
    // 仅 Idle/Hover* 会入睡（Busy/Press/Drag 意味着活跃，Sleep 不叠加）；
    // 区别是活跃基准改读本模块镜像的 last_input_ms（真实输入时刻）。
    // 阈值为 0 或从未有过输入时跳过——后者避免启动即睡的伪超时。
    let timeout_ms = crate::tray::idle_timeout_ms();
    if timeout_ms > 0
        && matches!(
            guard.machine.state,
            MouseState::Idle | MouseState::HoverClickable | MouseState::HoverText
        )
    {
        if let Some(last_input) = guard.last_input_ms {
            if now - last_input >= timeout_ms as u128 {
                // 注意：state_machine.rs 的 tick() 以内置 idle_timeout_secs 为基准，
                // 而 Task 5 要求阈值由托盘动态可变（0 = 从不）。
                // 因此这里在 tick() 之后直接写入 Sleep：状态机核心逻辑保持原样，
                // 仅把入睡判定外包到本模块；state_machine.rs 的测试与优先级不变。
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
