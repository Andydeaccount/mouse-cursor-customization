# LZY Mouse

李泽言 Q 版形象实时跟随鼠标的桌面美化工具（Tauri v2 + vanilla-ts）。
Windows 已实机验收；macOS 可编译运行，全局输入监听需授予「输入监控」权限（见下）。

## 功能

- **零延迟跟随**：Q 版形象紧贴系统鼠标指针旁，可见角色到光标的距离固定（不随尺寸变化）。
- **8 种状态自动切换**：待机、悬停可点击、悬停文本框、点击按住、拖拽、忙碌加载、快速滚动、闲置小睡。
- **连续调尺寸**：托盘菜单「调整尺寸…」弹出设置小窗，滑条 48–216px 连续调节 + 数值精确输入，拖动实时预览、松手落盘。
- **托盘菜单**：显示/隐藏 Q 版、调整尺寸、闲置进入小睡时长、开机自启、退出。
- **设置持久化**：尺寸、显示开关、闲置时长、自启状态均自动保存。

## 依赖

| 平台 | 必需 |
|------|------|
| 通用 | [Node.js](https://nodejs.org) 18+、[Rust](https://rustup.rs)（stable） |
| macOS | Xcode 命令行工具：`xcode-select --install` |
| Windows | 无需额外组件（Tauri 自动用 WebView2） |

## 运行与构建

```bash
# 1. 克隆后安装前端依赖
npm install

# 2. 开发模式（热重载，适合看效果）
npm run tauri dev

# 3. 构建安装包
npm run tauri build
#   Windows → src-tauri/target/release/bundle/ 下的 .msi / .exe
#   macOS   → src-tauri/target/release/bundle/ 下的 .app / .dmg
```

## macOS 首次运行：授予「输入监控」权限

Q 版形象要跟随系统鼠标，必须监听全局鼠标事件，这需要 macOS 的
**输入监控（Input Monitoring）** 权限。**没有该权限时角色会停在屏幕右下角待机、不跟手**——
这是预期行为，不是软件坏了。

授权步骤（授权后**无需重启**，程序会自动开始跟随）：

1. 启动 App。未授权时角色会停在屏幕右下角（待机状态）。
2. 右键菜单栏托盘图标 → 点 **「⚠ 去授权输入监控…」**，会自动跳到
   「系统设置 → 隐私与安全性 → 输入监控」。
3. 在列表里勾选本 App（LZY Mouse）。
4. 程序每秒检测一次权限，勾选后角色立即开始跟随鼠标。

> 首次启动时系统也可能直接弹出授权框，点允许即可（等价于上面第 3 步）。

### 未签名 App 的打开方式（Gatekeeper）

从源码 `npm run tauri build` 或从 GitHub Release 下载的 `.dmg` **未做 Apple 开发者签名**，
首次双击可能提示「无法验证开发者」。解决办法：

- **右键** `.app` → **打开** → 在弹窗里再点 **打开**；或
- `系统设置 → 隐私与安全性` → 找到被拦截的提示 → **仍要打开**。

只需操作一次，之后正常双击即可。

### macOS 已知限制

光标形状检测（悬停可点击/悬停文本框/忙碌三个状态）目前是占位实现，macOS 上不会触发；
其余由按键/滚动/闲置驱动的状态（按下/拖拽/滚动/小睡/待机）正常。后续可补 `NSCursor` 检测。

## 通过 GitHub Actions 产出安装包

仓库已配置 `.github/workflows/build-release.yml`：推到 `main` 或打 `v*` 标签时，
云端同时构建 **macOS（.dmg）** 和 **Windows（NSIS .exe）** 两个安装包；
打 `v*` 标签时还会自动建 Release 并把两个包都挂上去。

```bash
git tag v0.1.1 && git push origin v0.1.1   # 触发 Release 构建
```

朋友直接从 Releases 页下载对应平台的安装包即可，无需本地编译。

### Windows 安装包（NSIS .exe）

- 下载 `LZY Mouse_x.x.x_x64-setup.exe`，双击运行。
- 安装界面为简体中文；**安装路径可改**（默认装到当前用户目录，无需管理员权限）。
- 安装完成后**自动创建桌面快捷方式**和开始菜单项。
- 首次运行可能弹 SmartScreen「Windows 已保护你的电脑」（未签名所致），
  点「更多信息」→「仍要运行」即可。

### macOS 安装包（.dmg）

- 下载 `.dmg`，双击挂载，把 App **拖进「应用程序」**文件夹即可（macOS 无"安装位置/桌面快捷方式"概念）。
- 首次打开：**右键 App → 打开**（未签名，绕过 Gatekeeper）。
- 之后需授予「输入监控」权限，详见下文。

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

投放方式：把生成的 PNG 按上述文件名**同名覆盖**即可，HTML/CSS/逻辑零改动。
当前仓库已放入 256×256 RGBA PNG。

## 项目结构

```
lzy-mouse/
├── src-tauri/         # Rust 后端
│   └── src/
│       ├── mouse_hook.rs    # 全局鼠标钩子 + 光标检测 + 窗口同步 + macOS 权限降级
│       ├── macos_perm.rs    # macOS「输入监控」权限检测/引导（仅 macOS 编译）
│       ├── state_machine.rs # 状态机
│       ├── settings.rs      # 设置持久化
│       ├── tray.rs          # 托盘 + 设置
│       └── lib.rs
├── src/               # 前端 WebView
│   ├── main.ts
│   ├── settings.ts          # 设置小窗（滑条调尺寸）
│   └── assets/li-zeyan/     # 8 张状态 PNG
└── .github/workflows/       # macOS 云端打包流水线
```

## 许可

个人自用项目，素材为 AI 生成的同人创作，非商业用途。
