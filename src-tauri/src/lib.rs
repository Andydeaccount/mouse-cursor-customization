pub mod mouse_hook;
pub mod settings;
pub mod state_machine;
pub mod tray;

use tauri::Manager;

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![greet])
        .setup(|app| {
            let handle = app.handle().clone();

            // 托盘 + 设置持久化 + 鼠标穿透 + autostart 一致性。
            // 必须在窗口定位之前完成穿透设置，避免首帧后仍拦截点击；
            // 失败只降级（无托盘/无穿透），不让整个进程起不来。
            if let Err(e) = tray::init(app) {
                eprintln!("[lzy-mouse] tray init failed: {e}");
            }

            // 主窗口初始位置：主显示器水平居中、垂直偏上（黄金分割附近）。
            if let Some(window) = handle.get_webview_window("main") {
                match window.primary_monitor() {
                    Ok(Some(monitor)) => {
                        let scale = monitor.scale_factor();
                        let mw = monitor.size().width as f64;
                        let mh = monitor.position().y as f64 + monitor.size().height as f64;
                        let ww = window.outer_size().map(|s| s.width as f64).unwrap_or(160.0);
                        let wh = window.outer_size().map(|s| s.height as f64).unwrap_or(160.0);
                        let x = ((mw - ww) / 2.0).round() as i32;
                        // 40% 高度处：不顶格也不沉底
                        let y = (monitor.position().y as f64 + (mh - monitor.position().y as f64) * 0.4 - wh / 2.0)
                            .round() as i32;
                        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
                        println!(
                            "[lzy-mouse] main window centered at ({x}, {y}), scale={scale}"
                        );
                    }
                    _ => println!("[lzy-mouse] no primary monitor info, keep default position"),
                }
            }

            // 素材自检：启动时检查 src/assets/li-zeyan/ 下 8 张 PNG 是否存在。
            let missing = mouse_hook::missing_assets();
            if !missing.is_empty() {
                let list = missing.join(", ");
                eprintln!("[lzy-mouse] missing assets: {list}");
                if let Some(tray) = handle.tray_by_id("lzy-main") {
                    let _ = tray.set_tooltip(Some(format!("缺失素材: {list}")));
                }
            }

            // 全局鼠标钩子：等窗口就绪后再启动。
            mouse_hook::start(handle.clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
