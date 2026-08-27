# LZY Mouse

李泽言 Q 版形象实时跟随鼠标的桌面美化工具（Tauri v2 + vanilla-ts）。
Windows 已实机验收；macOS 代码已写好，待实机验证光标形状检测精度。

## 功能

- **零延迟跟随**：Q 版形象紧贴系统鼠标指针右下方，Rust 侧直接同步窗口位置。
- **8 种状态自动切换**：待机、悬停可点击、悬停文本框、点击按住、拖拽、忙碌加载、快速滚动、闲置小睡。
- **托盘菜单**：显示/隐藏 Q 版、小/中两档尺寸、闲置进入小睡时长、开机自启、退出。
- **设置持久化**：尺寸、显示开关、闲置时长、自启状态均自动保存。

## 运行与构建

```bash
# 安装依赖
npm install

# 开发（热重载）
npm run tauri dev

# 构建 Windows 安装包
npm run tauri build
```

## 投放素材

程序读取的 8 张状态图路径为 `src/assets/li-zeyan/`：

```
src/assets/li-zeyan/
├── idle.png
├── hover_clickable.png
├── hover_text.png
├── press.png
├── drag.png
├── busy.png
├── scroll.png
└── sleep.png
```

投放方式：把 GPT 生成的 PNG 按上述文件名**同名覆盖**即可，HTML/CSS/逻辑零改动。
生成提示词与规范见 `docs/superpowers/specs/2026-08-27-li-zeyan-assets-guide.md`。
当前仓库已放入 256×256 RGBA PNG（约 55KB/张）。

## 托盘菜单

右键系统托盘图标可切换：

- 显示 / 隐藏 Q 版
- 尺寸：小（48px）/ 中（72px）
- 闲置进入小睡：30 秒 / 1 分钟 / 5 分钟 / 从不
- 开机自启动（勾选）
- 退出

## 平台说明

### Windows

已实机验收（Windows 11）。首次启动可能需要允许应用运行；光标形状检测通过 `GetCursorInfo` + 系统光标句柄比对实现。

### macOS

- 首次启动需要授予**辅助功能（Accessibility）**权限，否则无法监听全局鼠标事件。
- 光标形状检测当前为占位实现（`Unknown`），程序会退化为「悬停状态不区分可点击/文本框」，仍可正常跟随与切换按下/滚动/小睡等状态。实机验证时补全 `NSCursor` 比对即可。

## 项目结构

```
lzy-mouse/
├── src-tauri/         # Rust 后端
│   └── src/
│       ├── mouse_hook.rs    # 全局鼠标钩子 + 光标检测 + 窗口同步
│       ├── state_machine.rs # 状态机
│       ├── tray.rs          # 托盘 + 设置
│       └── lib.rs
├── src/               # 前端 WebView
│   ├── main.ts
│   └── assets/li-zeyan/     # 8 张状态 PNG
└── docs/superpowers/specs/  # 设计文档与素材清单
```

## 许可

个人自用项目，素材为 AI 生成的同人创作，非商业用途。
