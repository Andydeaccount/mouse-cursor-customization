// macOS 全局输入监听权限（「输入监控」）检测与引导。
//
// 背景：mouse_hook 在 macOS 用 rdev::listen，底层是 CGEventTap。
// 未授予「输入监控」权限时 CGEventTap 创建失败，rdev 静默收不到任何事件——
// 表现为角色僵住不动，用户误以为软件坏了。本模块负责：
//   1. has_listen_access()：当前是否能监听全局输入（只读查询，不弹窗）。
//   2. request_listen_access()：未授权时触发系统授权弹窗（仅首次出现一次）。
//   3. open_listen_access_settings()：一键跳到系统设置对应面板。
//
// 这两个权限函数是 CoreGraphics（ApplicationServices）的 C API，macOS 10.15+ 提供。
// 不引第三方 crate：直接 extern 声明 + build.rs 链接 CoreGraphics 框架，符号稳定。

#![cfg(target_os = "macos")]

use std::os::raw::c_int;

// CoreGraphics Boolean 实际是 unsigned char；C API 返回非 0 表示 true。
#[allow(non_camel_case_types)]
type c_bool = c_int;

extern "C" {
    /// 只读查询：当前进程是否已可监听全局输入。不弹窗、可高频调用。
    fn CGPreflightListenEventAccess() -> c_bool;
    /// 请求权限：未授权时弹出系统授权框（仅此一次）；返回这一刻是否已授权。
    fn CGRequestListenEventAccess() -> c_bool;
}

/// 当前是否已授予「输入监控」权限。
pub fn has_listen_access() -> bool {
    unsafe { CGPreflightListenEventAccess() != 0 }
}

/// 触发系统授权弹窗。返回调用后这一刻是否已授权
/// （弹窗异步，用户勾选后由轮询循环在下一秒感知，见 mouse_hook）。
pub fn request_listen_access() -> bool {
    unsafe { CGRequestListenEventAccess() != 0 }
}

/// 打开系统设置的「输入监控」面板，供用户手动勾选本 App。
/// 授权弹窗只在首次请求时出现一次；之后想授权只能来这里手动开。
pub fn open_listen_access_settings() {
    // 等价于 NSWorkspace.openURL；用 `open` 命令避免再引 objc 依赖。
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
        .spawn();
}
