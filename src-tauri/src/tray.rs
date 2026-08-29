// 系统托盘：菜单构建 + 事件处理 + 设置（尺寸/显隐/闲置/自启）的统一入口。
//
// 职责边界：
// - tray.rs 拥有 Settings 的运行时状态（启动后唯一写回点）
// - mouse_hook.rs 通过 idle_timeout_ms() 的 AtomicU64 感知闲置时长变化
// - 前端只收 settings-changed 事件，不感知托盘存在
//
// CheckMenuItem 单选语义是手动的：muda 不提供 radio group，
// 选中一项时手动 set_checked(false) 同组的其它项。
//
// 菜单项句柄放进 TrayState（tauri managed state）：on_menu_event 回调只给
// MenuId 字符串，要改勾选态必须持有原始 item 引用，靠 AppHandle 反查
// 全局菜单不可行（托盘菜单不是 app menu）。
//
// 退出清理链路：app.exit(0) → runtime ControlFlow::Exit →
// tauri cleanup_before_exit 清空 resources_table 里的 TrayIcon 强引用 →
// tray-icon 的 Drop 在 Windows 上删 Shell_NotifyIcon 图标 + 销毁隐藏窗口，
// 托盘图标即刻消失，不需要进程退出兜底。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Listener, Manager, Wry};
use tauri_plugin_autostart::ManagerExt;

use crate::settings::{self, Settings};

/// 全局鼠标钩子的当前闲置入睡阈值（毫秒），0 = 从不睡。
/// 托盘改设置时更新；mouse_hook 的 tick 循环每轮读取。
static IDLE_TIMEOUT_MS: AtomicU64 = AtomicU64::new(60_000);

/// 全局 Q 版形象显示尺寸（px），与前端 --sprite-size 对齐。
/// mouse_hook 的窗口紧贴定位每轮读取，避免角色与鼠标分离。
static SPRITE_SIZE_PX: AtomicU64 = AtomicU64::new(72);

/// mouse_hook 读取当前闲置阈值（毫秒）。Relaxed 足够：晚一个 tick 应用无感知差异。
pub fn idle_timeout_ms() -> u64 {
    IDLE_TIMEOUT_MS.load(Ordering::Relaxed)
}

/// mouse_hook 读取当前形象显示尺寸（px）。Relaxed 足够：紧贴计算允许一帧延迟。
pub fn sprite_size_px() -> u64 {
    SPRITE_SIZE_PX.load(Ordering::Relaxed)
}

/// 托盘改动后 Settings 在内存中的镜像。所有交互先改这里再落盘/广播。
type SharedSettings = Arc<Mutex<Settings>>;

/// 持有全部需要动态读写勾选态的菜单项。
struct TrayMenuItems {
    toggle_visible: CheckMenuItem<Wry>,
    idle_30: CheckMenuItem<Wry>,
    idle_60: CheckMenuItem<Wry>,
    idle_300: CheckMenuItem<Wry>,
    idle_never: CheckMenuItem<Wry>,
    autostart: CheckMenuItem<Wry>,
    /// macOS：输入监控权限引导项（未授权可点跳设置，授权后禁用）。
    #[cfg(target_os = "macos")]
    open_perm: MenuItem<Wry>,
}

fn lock_settings(shared: &SharedSettings) -> std::sync::MutexGuard<'_, Settings> {
    match shared.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

// ---------------------------------------------------------------------------
// 菜单 ID 常量
// ---------------------------------------------------------------------------

mod ids {
    pub const TOGGLE_VISIBLE: &str = "toggle-visible";
    pub const OPEN_SETTINGS: &str = "open-settings";
    pub const IDLE_30S: &str = "idle-30";
    pub const IDLE_1M: &str = "idle-60";
    pub const IDLE_5M: &str = "idle-300";
    pub const IDLE_NEVER: &str = "idle-never";
    pub const AUTOSTART: &str = "autostart";
    /// macOS：跳转「输入监控」系统设置（未授权时可用）。
    #[cfg(target_os = "macos")]
    pub const OPEN_PERM: &str = "open-permission";
    pub const QUIT: &str = "quit";
}

/// (菜单 ID, 对应秒数)。IDLE_NEVER 映射为 0（永不入睡）。
const IDLE_GROUP: [(&str, u64); 4] = [
    (ids::IDLE_30S, 30),
    (ids::IDLE_1M, 60),
    (ids::IDLE_5M, 300),
    (ids::IDLE_NEVER, 0),
];

// ---------------------------------------------------------------------------
// 启动入口
// ---------------------------------------------------------------------------

/// 托盘 + 设置初始化。在 setup 回调里调用（需要主线程事件循环就绪）。
///
/// 步骤：读设置 → 收敛 autostart 注册表 → 同步 idle 原子量 →
/// 鼠标穿透（Task 4 审查遗留必修项）→ 构建托盘 → 公告前端。
pub fn init(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let mut settings = settings::load();

    // ---- autostart 注册表与 settings.json 双向收敛 ----
    // 以注册表实际值与文件值的不一致为信号：文件代表用户最后意图，
    // 向其收敛；收敛失败则回写注册表现状，避免每次启动重复报错。
    let manager = app.autolaunch();
    match manager.is_enabled() {
        Ok(reg_on) => {
            if reg_on != settings.autostart {
                println!(
                    "[lzy-mouse] autostart mismatch (registry={reg_on}, settings={}), converging to settings",
                    settings.autostart
                );
                let result = if settings.autostart {
                    manager.enable()
                } else {
                    manager.disable()
                };
                if let Err(e) = result {
                    eprintln!("[lzy-mouse] autostart convergence failed: {e:?}");
                    settings.autostart = reg_on;
                    settings.save_or_log();
                }
            }
        }
        Err(e) => eprintln!("[lzy-mouse] autostart probe failed: {e:?}"),
    }

    // ---- 闲置阈值原子量 ----
    IDLE_TIMEOUT_MS.store(
        settings.idle_timeout_secs.saturating_mul(1000),
        Ordering::Relaxed,
    );
    SPRITE_SIZE_PX.store(u64::from(settings.size), Ordering::Relaxed);

    // ---- 【前序必修】鼠标穿透：透明窗口不再拦截桌面点击 ----
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.set_ignore_cursor_events(true) {
            eprintln!("[lzy-mouse] set_ignore_cursor_events failed: {e}");
        }
        if !settings.visible {
            if let Err(e) = window.hide() {
                eprintln!("[lzy-mouse] initial hide failed: {e}");
            }
        }
    } else {
        eprintln!("[lzy-mouse] main window not found at startup");
    }

    // ---- 托盘构建 ----
    let shared: SharedSettings = Arc::new(Mutex::new(settings.clone()));
    build_tray(app.handle(), shared)?;

    // ---- 尺寸实时预览：设置窗拖动滑条时只更新内存态，不落盘 ----
    // 设置窗 emit("size-input") → 这里更新原子量（供 mouse_hook 紧贴定位）
    // 并转发 settings-changed 给主窗口驱动 --sprite-size。持久化只在
    // 松手 commit 时走 set_size 命令。
    {
        let handle = app.handle().clone();
        app.listen_any("size-input", move |event| {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(event.payload()) else {
                return;
            };
            if let Some(size) = v.get("size").and_then(|s| s.as_u64()) {
                let size = (size as u32).clamp(settings::MIN_SIZE, settings::MAX_SIZE);
                SPRITE_SIZE_PX.store(u64::from(size), Ordering::Relaxed);
                let visible = current_visible(&handle);
                if let Err(e) = handle.emit_to(
                    "main",
                    "settings-changed",
                    serde_json::json!({ "size": size, "visible": visible }),
                ) {
                    eprintln!("[lzy-mouse] size-input relay failed: {e}");
                }
            }
        });
    }

    // ---- 启动公告：把完整设置发给前端 ----
    // listen() 在前端是 async 注册：setup 返回时多半还没就绪，
    // 单次 emit 会丢。后台线程多重发射 + 前端幂等 applySettings 兜底，
    // 保证无论哪一帧 register 都能赶上后续事件且重复应用无副作用。
    announce_settings_periodically(app.handle().clone());

    println!(
        "[lzy-mouse] tray initialized (size={}, visible={}, idle={}s, autostart={})",
        settings.size, settings.visible, settings.idle_timeout_secs, settings.autostart
    );
    Ok(())
}

fn announce_settings_periodically(app: AppHandle<Wry>) {
    std::thread::Builder::new()
        .name("lzy-settings-announce".into())
        .spawn(move || {
            // 前端 listen 在 setup 返回后才注册，单次 emit 可能丢；
            // 保留两次（启动时 + 500ms 后）作为最小兜底，避免 10 秒 20 次刷屏。
            for attempt in 0..2u32 {
                let payload = full_payload(&app);
                if let Err(e) = app.emit("settings-changed", payload) {
                    eprintln!("[lzy-mouse] settings announce #{attempt} failed: {e}");
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        })
        .expect("failed to spawn settings announcer");
}

/// 完整 payload：size 来自内存镜像，visible 以窗口运行时真值为准
/// （二者在 apply_visible 里本就同步更新，这里读双源属防御式对齐）。
fn full_payload(app: &AppHandle<Wry>) -> serde_json::Value {
    let state = app.state::<TrayState>();
    let size = lock_settings(&state.settings).size;
    let visible = current_visible(app);
    serde_json::json!({ "size": size, "visible": visible })
}

/// 广播当前完整设置给前端。所有托盘操作之后调用。
fn broadcast(app: &AppHandle<Wry>) {
    let payload = full_payload(app);
    if let Err(e) = app.emit("settings-changed", payload) {
        eprintln!("[lzy-mouse] emit settings-changed failed: {e}");
    }
}

fn current_visible(app: &AppHandle<Wry>) -> bool {
    app.get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(true)
}

/// 设置窗打开时读取当前尺寸（px）。
#[tauri::command]
pub fn get_size(app: AppHandle<Wry>) -> u32 {
    lock_settings(&app.state::<TrayState>().settings).size
}

/// 设置窗「提交」尺寸：clamp → 存盘 → 更新原子量 → 广播。
/// 与 size-input 的实时预览分离：只有这里会写 settings.json。
#[tauri::command]
pub fn set_size(app: AppHandle<Wry>, size: u32) {
    let size = size.clamp(settings::MIN_SIZE, settings::MAX_SIZE);
    let state = app.state::<TrayState>();
    {
        let mut s = lock_settings(&state.settings);
        s.size = size;
        s.save_or_log();
    }
    SPRITE_SIZE_PX.store(u64::from(size), Ordering::Relaxed);
    broadcast(&app);
    println!("[lzy-mouse] size set to {size}px");
}

// ---------------------------------------------------------------------------
// 托盘构建
// ---------------------------------------------------------------------------

/// macOS：根据「输入监控」权限状态构造引导菜单项。
/// 未授权：「⚠ 去授权输入监控…」可点，点击跳系统设置；
/// 已授权：「✓ 已授权输入监控」禁用，作为状态指示。
#[cfg(target_os = "macos")]
fn build_perm_item(app: &AppHandle<Wry>) -> tauri::Result<MenuItem<Wry>> {
    if crate::macos_perm::has_listen_access() {
        MenuItem::with_id(app, ids::OPEN_PERM, "✓ 已授权输入监控", false, None::<&str>)
    } else {
        MenuItem::with_id(app, ids::OPEN_PERM, "⚠ 去授权输入监控…", true, None::<&str>)
    }
}

fn build_tray(app: &AppHandle<Wry>, shared: SharedSettings) -> tauri::Result<()> {
    let initial = lock_settings(&shared);

    let check =
        |id: &'static str, text: &str, checked: bool| -> tauri::Result<CheckMenuItem<Wry>> {
            CheckMenuItem::with_id(app, id, text, true, checked, None::<&str>)
        };

    let items = TrayMenuItems {
        toggle_visible: check(ids::TOGGLE_VISIBLE, "显示/隐藏", initial.visible)?,
        idle_30: check(ids::IDLE_30S, "闲置小睡：30 秒", initial.idle_timeout_secs == 30)?,
        idle_60: check(ids::IDLE_1M, "闲置小睡：1 分钟", initial.idle_timeout_secs == 60)?,
        idle_300: check(ids::IDLE_5M, "闲置小睡：5 分钟", initial.idle_timeout_secs == 300)?,
        idle_never: check(ids::IDLE_NEVER, "闲置小睡：从不", initial.idle_timeout_secs == 0)?,
        autostart: check(ids::AUTOSTART, "开机自启", initial.autostart)?,
        #[cfg(target_os = "macos")]
        open_perm: build_perm_item(app)?,
    };
    drop(initial); // MutexGuard 不能跨 run_main_thread 的阻塞点存活

    let open_settings =
        MenuItem::with_id(app, ids::OPEN_SETTINGS, "调整尺寸…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, ids::QUIT, "退出", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let sep3 = PredefinedMenuItem::separator(app)?;
    let sep4 = PredefinedMenuItem::separator(app)?;

    // macOS 在「调整尺寸」之后插入权限引导项（items.open_perm）；其它平台无此项。
    #[cfg(target_os = "macos")]
    let menu = Menu::with_items(
        app,
        &[
            &items.toggle_visible,
            &sep1,
            &open_settings,
            &items.open_perm,
            &sep2,
            &items.idle_30,
            &items.idle_60,
            &items.idle_300,
            &items.idle_never,
            &sep3,
            &items.autostart,
            &sep4,
            &quit,
        ],
    )?;

    #[cfg(not(target_os = "macos"))]
    let menu = Menu::with_items(
        app,
        &[
            &items.toggle_visible,
            &sep1,
            &open_settings,
            &sep2,
            &items.idle_30,
            &items.idle_60,
            &items.idle_300,
            &items.idle_never,
            &sep3,
            &items.autostart,
            &sep4,
            &quit,
        ],
    )?;

    let TrayMenuItems {
        toggle_visible,
        idle_30,
        idle_60,
        idle_300,
        idle_never,
        autostart,
        #[cfg(target_os = "macos")]
        open_perm,
    } = items;
    app.manage(TrayState {
        settings: shared,
        toggle_visible,
        idle_30,
        idle_60,
        idle_300,
        idle_never,
        autostart,
        #[cfg(target_os = "macos")]
        open_perm,
    });

    TrayIconBuilder::with_id("lzy-main")
        .icon(
            app.default_window_icon()
                .expect("bundle icon missing")
                .clone(),
        )
        .tooltip("李泽言 Q 版鼠标")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| handle_menu_event(app, event.id.as_ref()))
        .build(app)?;

    Ok(())
}

/// tauri managed state：设置镜像 + 全部可变勾选态的菜单项句柄。
struct TrayState {
    settings: SharedSettings,
    toggle_visible: CheckMenuItem<Wry>,
    idle_30: CheckMenuItem<Wry>,
    idle_60: CheckMenuItem<Wry>,
    idle_300: CheckMenuItem<Wry>,
    idle_never: CheckMenuItem<Wry>,
    autostart: CheckMenuItem<Wry>,
    /// macOS：输入监控权限引导项（授权后改为禁用指示）。
    #[cfg(target_os = "macos")]
    open_perm: MenuItem<Wry>,
}

// ---------------------------------------------------------------------------
// 菜单事件处理
// ---------------------------------------------------------------------------

fn handle_menu_event(app: &AppHandle<Wry>, id: &str) {
    println!("[lzy-mouse] tray menu: {id}");
    let state = app.state::<TrayState>();

    match id {
        ids::TOGGLE_VISIBLE => {
            let next = !current_visible(app);
            state.toggle_visible.set_checked(next).ok();
            apply_visible(app, &state, next);
        }
        ids::OPEN_SETTINGS => {
            // 弹出设置小窗（托盘菜单放不下的空间留给滑条 + 数值输入）。
            if let Some(w) = app.get_webview_window("settings") {
                if let Err(e) = w.show() {
                    eprintln!("[lzy-mouse] settings show failed: {e}");
                }
                if let Err(e) = w.set_focus() {
                    eprintln!("[lzy-mouse] settings focus failed: {e}");
                }
            } else {
                eprintln!("[lzy-mouse] settings window not found");
            }
        }
        ids::IDLE_30S | ids::IDLE_1M | ids::IDLE_5M | ids::IDLE_NEVER => {
            let Some(secs) = IDLE_GROUP.iter().find(|(mid, _)| *mid == id).map(|(_, s)| *s)
            else {
                return;
            };
            {
                let mut s = lock_settings(&state.settings);
                if s.idle_timeout_secs != secs {
                    s.idle_timeout_secs = secs;
                } else {
                    refresh_idle_checks(&state, secs);
                    return;
                }
            }
            IDLE_TIMEOUT_MS.store(secs.saturating_mul(1000), Ordering::Relaxed);
            refresh_idle_checks(&state, secs);
            settings_save_and_broadcast(app, &state);
            println!("[lzy-mouse] idle timeout set to {secs}s");
        }
        #[cfg(target_os = "macos")]
        ids::OPEN_PERM => {
            // 跳转系统设置「输入监控」面板。授权由待机循环感知并自动开钩，
            // 无需重启；这里只把菜单项标为已点击（禁用），避免重复跳面板。
            crate::macos_perm::open_listen_access_settings();
            state.open_perm.set_enabled(false).ok();
            state.open_perm.set_text("✓ 已打开设置（勾选后自动生效）").ok();
        }
        ids::AUTOSTART => {
            // 用注册表实际状态取反，而不是信任 muda 的勾选翻转
            let desired = match app.autolaunch().is_enabled() {
                Ok(on) => !on,
                Err(e) => {
                    eprintln!("[lzy-mouse] autostart probe on click failed: {e:?}");
                    return;
                }
            };
            let manager = app.autolaunch();
            let result = if desired { manager.enable() } else { manager.disable() };
            match result {
                Ok(_) => {
                    {
                        let mut s = lock_settings(&state.settings);
                        s.autostart = desired;
                        s.save_or_log();
                    }
                    state.autostart.set_checked(desired).ok();
                    println!("[lzy-mouse] autostart -> {desired}");
                }
                Err(e) => {
                    eprintln!("[lzy-mouse] autostart write failed: {e:?}");
                    // 回滚 UI 与内存镜像到真实状态，避免勾选与注册表脱节
                    if let Ok(actual) = manager.is_enabled() {
                        lock_settings(&state.settings).autostart = actual;
                        state.autostart.set_checked(actual).ok();
                    }
                }
            }
        }
        ids::QUIT => {
            println!("[lzy-mouse] exiting via tray");
            app.exit(0); // RunEvent::Exit → cleanup_before_exit 卸载托盘图标
        }
        _ => {}
    }
}

fn refresh_idle_checks(state: &TrayState, secs: u64) {
    state.idle_30.set_checked(secs == 30).ok();
    state.idle_60.set_checked(secs == 60).ok();
    state.idle_300.set_checked(secs == 300).ok();
    state.idle_never.set_checked(secs == 0).ok();
}

/// 显示/隐藏切换：先动窗口再持久化 + 广播（消失与否由窗口决定，事件只是 CSS 层）。
fn apply_visible(app: &AppHandle<Wry>, state: &TrayState, visible: bool) {
    if let Some(window) = app.get_webview_window("main") {
        let result = if visible { window.show() } else { window.hide() };
        if let Err(e) = result {
            eprintln!(
                "[lzy-mouse] window {} failed: {e}",
                if visible { "show" } else { "hide" }
            );
        }
    }
    lock_settings(&state.settings).visible = visible;
    settings_save_and_broadcast(app, state);
}

/// 写回磁盘（尽力而为）再广播前端。
fn settings_save_and_broadcast(app: &AppHandle<Wry>, state: &TrayState) {
    {
        let s = lock_settings(&state.settings);
        s.save_or_log();
    }
    broadcast(app);
}
