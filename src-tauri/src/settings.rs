// 设置持久化：%APPDATA%/lzy-mouse/settings.json（dirs::config_dir 按平台解析）。
//
// 手写 serde struct + std::fs，不引入 tauri-plugin-store：
// 只有一个几十字节的 JSON 文件，独立模块读写比插件轻得多。
// 所有托盘操作后由 tray.rs 写回；启动时 lib.rs 读入并分发。

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 配置目录名与文件名（相对 config_dir）。
const CONFIG_DIR: &str = "lzy-mouse";
const CONFIG_FILE: &str = "settings.json";

/// settings.json 的完整结构。
///
/// `size` 仅接受 48 | 72；反序列化出其它值时在 load 阶段修正为默认，
/// 保证 tray 单选菜单的三态（小/中）不会出现第四态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)] // 文件缺字段时逐字段走 Default，向前兼容
pub struct Settings {
    /// Q 版显示尺寸（px）：48 或 72。
    pub size: u32,
    /// Q 版是否可见（窗口级 show/hide 与前端 hidden-state 共用此开关）。
    pub visible: bool,
    /// 闲置入睡秒数；0 = 从不。
    pub idle_timeout_secs: u64,
    /// 开机自启（与注册表 Run 键状态镜像，registry 是运行时事实源）。
    pub autostart: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: 72,
            visible: true,
            idle_timeout_secs: 60,
            autostart: false,
        }
    }
}

impl Settings {
    /// 非法 size 归一化：只允许 48 / 72，其余回落默认 72。
    fn sanitize(&mut self) {
        if self.size != 48 && self.size != 72 {
            eprintln!(
                "[lzy-mouse] settings: invalid size {}, falling back to 72",
                self.size
            );
            self.size = 72;
        }
    }
}

/// 配置文件完整路径；拿不到 config_dir 时返回 None（内存态继续运行）。
fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(CONFIG_DIR).join(CONFIG_FILE))
}

/// 启动时读取设置。文件缺失/损坏/字段缺失都退回默认值并打日志。
pub fn load() -> Settings {
    let Some(path) = config_path() else {
        eprintln!("[lzy-mouse] settings: no config dir, using defaults");
        return Settings::default();
    };
    match fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // 首次运行：落一份默认文件，用户能在 %APPDATA% 里看到配置入口
            let settings = Settings::default();
            println!("[lzy-mouse] settings: first run, writing defaults to {}", path.display());
            if let Err(e) = settings.save() {
                eprintln!("[lzy-mouse] settings: failed to write defaults: {e}");
            }
            settings
        }
        Err(e) => {
            eprintln!("[lzy-mouse] settings: read failed ({e}), using defaults");
            Settings::default()
        }
        Ok(text) => match serde_json::from_str::<Settings>(&text) {
            Ok(mut s) => {
                s.sanitize();
                s
            }
            Err(e) => {
                eprintln!("[lzy-mouse] settings: parse failed ({e}), using defaults");
                Settings::default()
            }
        },
    }
}

impl Settings {
    /// 写回磁盘。失败只打日志不 panic——持久化失败不应拖垮全局钩子。
    pub fn save(&self) -> Result<(), String> {
        let Some(path) = config_path() else {
            return Err("config_dir unavailable".to_string());
        };
        let dir = path
            .parent()
            .ok_or_else(|| format!("bad config path: {}", path.display()))?;
        fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let text =
            serde_json::to_string_pretty(self).map_err(|e| format!("serialize: {e}"))?;
        fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))
    }

    /// save + 失败日志的组合（所有调用点都是「尽力写」语义）。
    pub fn save_or_log(&self) {
        if let Err(e) = self.save() {
            eprintln!("[lzy-mouse] settings: save failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_match_spec() {
        let s = Settings::default();
        assert_eq!(s.size, 72);
        assert!(s.visible);
        assert_eq!(s.idle_timeout_secs, 60);
        assert!(!s.autostart);
    }

    #[test]
    fn roundtrip_serializes_all_fields() {
        let s = Settings { size: 48, visible: false, idle_timeout_secs: 0, autostart: true };
        let text = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.size, 48);
        assert!(!back.visible);
        assert_eq!(back.idle_timeout_secs, 0);
        assert!(back.autostart);
    }

    #[test]
    fn missing_fields_fall_back_via_serde_default() {
        let back: Settings = serde_json::from_str(r#"{"size": 48}"#).unwrap();
        assert_eq!(back.size, 48);
        assert_eq!(back.idle_timeout_secs, 60);
        assert!(back.visible);
        assert!(!back.autostart);
    }

    #[test]
    fn sanitize_rejects_unknown_sizes() {
        let mut s = Settings { size: 999, ..Settings::default() };
        s.sanitize();
        assert_eq!(s.size, 72);
        let mut s = Settings { size: 48, ..Settings::default() };
        s.sanitize();
        assert_eq!(s.size, 48);
    }
}
