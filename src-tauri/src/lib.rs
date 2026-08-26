pub mod mouse_hook;
pub mod state_machine;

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
        .invoke_handler(tauri::generate_handler![greet])
        .setup(|app| {
            let handle = app.handle().clone();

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

            // 全局鼠标钩子：等窗口就绪后再启动。
            mouse_hook::start(handle.clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
