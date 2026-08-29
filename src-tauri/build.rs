fn main() {
    // macOS 全局输入监听权限检测直接 FFI 调 CoreGraphics，
    // 需要链接 CoreGraphics 框架（CGPreflightListenEventAccess 等符号所在）。
    #[cfg(target_os = "macos")]
    println!("cargo:rustc-link-lib=framework=CoreGraphics");

    tauri_build::build()
}
