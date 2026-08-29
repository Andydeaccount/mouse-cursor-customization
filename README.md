# LZY Mouse

李泽言 Q 版形象实时跟随鼠标的桌面美化工具（Tauri v2 + vanilla-ts）。
支持 **Windows** 与 **macOS**。

> 个人自用项目，素材为 AI 生成的同人创作，非商业用途。

## 八种鼠标状态

Q 版形象会随你的鼠标行为实时切换，共 8 种状态：

| 待机 Idle | 悬停可点击 | 悬停文本框 | 点击按住 |
|:---:|:---:|:---:|:---:|
| ![idle](src/assets/li-zeyan/idle.png) | ![hover_clickable](src/assets/li-zeyan/hover_clickable.png) | ![hover_text](src/assets/li-zeyan/hover_text.png) | ![press](src/assets/li-zeyan/press.png) |
| 普通箭头光标时 | 悬停在链接/按钮上 | 悬停在文本输入框 | 按住鼠标不动 |

| 拖拽 Drag | 忙碌 Busy | 快速滚动 | 闲置小睡 |
|:---:|:---:|:---:|:---:|
| ![drag](src/assets/li-zeyan/drag.png) | ![busy](src/assets/li-zeyan/busy.png) | ![scroll](src/assets/li-zeyan/scroll.png) | ![sleep](src/assets/li-zeyan/sleep.png) |
| 按住并拖动 | 系统/应用加载中 | 快速滚轮 | 长时间无操作 |

## Windows 与 macOS 的差别

两个平台的「跟随、尺寸调节、托盘菜单、设置持久化」完全一致，差别集中在**状态触发**和**首次运行**：

| 能力 | Windows | macOS |
|------|:-------:|:-----:|
| 待机 / 点击 / 拖拽 / 滚动 / 小睡（5 种输入驱动状态） | ✅ | ✅ |
| 悬停可点击 / 悬停文本框 / 忙碌（3 种光标形状驱动状态） | ✅ | ❌ 暂未实现 |
| 首次运行需要授权 | 不需要 | **需授「输入监控」权限**（否则不跟随） |
| 未授权时的表现 | —— | 角色停在屏幕右下角待机，授权后自动开始跟随 |
| 安装方式 | NSIS `.exe`，可选路径、自动建桌面快捷方式 | `.dmg`，拖入「应用程序」即可 |

> **macOS 已知限制**：光标形状检测（悬停/忙碌三个状态）目前是占位实现，macOS 上不会触发；
> 其余 5 种由按键/滚动/闲置驱动的状态正常。后续可补 `NSCursor` 检测。

## 下载安装（给使用者）

到 [**Releases**](https://github.com/Andydeaccount/mouse-cursor-customization/releases) 页下载对应平台的安装包：

### Windows（`.exe`）
1. 下载 `LZY Mouse_x.x.x_x64-setup.exe`，双击运行。
2. 安装界面为简体中文，**安装路径可改**（默认装当前用户目录，无需管理员权限）。
3. 安装完成后**自动创建桌面快捷方式**和开始菜单项。
4. 首次运行若弹 SmartScreen「Windows 已保护你的电脑」（未签名所致），点「更多信息」→「仍要运行」。

### macOS（`.dmg`）
1. 下载 `.dmg`，双击挂载，把 App **拖进「应用程序」**文件夹。
2. 首次打开：**右键 App → 打开**（未签名，绕过 Gatekeeper）。
3. **授予「输入监控」权限**（否则角色停在右下角不跟随）：
   - 右键菜单栏托盘图标 →「⚠ 去授权输入监控…」→ 跳到系统设置；
   - 在「隐私与安全性 → 输入监控」里勾选本 App；
   - **无需重启**，程序每秒检测一次，勾选后角色立即开始跟随。

## 功能

- **零延迟跟随**：Q 版形象紧贴系统鼠标指针旁，可见角色到光标的距离固定（不随尺寸变化）。
- **8 种状态自动切换**：见上方图鉴（macOS 暂缺 3 种光标形状驱动状态）。
- **连续调尺寸**：托盘菜单「调整尺寸…」弹出设置小窗，滑条 48–216px 连续调节 + 数值精确输入，拖动实时预览、松手落盘。
- **托盘菜单**：显示/隐藏 Q 版、调整尺寸、闲置进入小睡时长、开机自启、退出。
- **设置持久化**：尺寸、显示开关、闲置时长、自启状态均自动保存。

---

## 以下为开发者内容（自己编译）

<details>
<summary>点击展开：依赖 / 编译 / CI</summary>

### 依赖

| 平台 | 必需 |
|------|------|
| 通用 | [Node.js](https://nodejs.org) 18+、[Rust](https://rustup.rs)（stable） |
| macOS | Xcode 命令行工具：`xcode-select --install` |
| Windows | 无需额外组件（Tauri 自动用 WebView2） |

### 运行与构建

```bash
npm install              # 安装前端依赖
npm run tauri dev        # 开发模式（热重载）
npm run tauri build      # 构建安装包 → src-tauri/target/release/bundle/
```

### 通过 GitHub Actions 产出安装包

`.github/workflows/build-release.yml`：推到 `main` 或打 `v*` 标签时，
云端并行构建 **macOS（.dmg）** 和 **Windows（NSIS .exe）**；
打 `v*` 标签时自动建 Release 并挂载两个安装包。

```bash
git tag v0.1.2 && git push origin v0.1.2   # 触发 Release 构建
```

### 投放素材

程序读取的 8 张状态图路径为 `src/assets/li-zeyan/`，把生成的 PNG 按下述文件名**同名覆盖**即可，HTML/CSS/逻辑零改动：

```
src/assets/li-zeyan/
├── idle.png  hover_clickable.png  hover_text.png  press.png
├── drag.png  busy.png             scroll.png      sleep.png
```

### 项目结构

```
lzy-mouse/
├── src-tauri/         # Rust 后端
│   └── src/
│       ├── mouse_hook.rs    # 全局鼠标钩子 + 光标检测 + 异步窗口搬移 + macOS 权限降级
│       ├── macos_perm.rs    # macOS「输入监控」权限检测/引导（仅 macOS 编译）
│       ├── state_machine.rs # 状态机
│       ├── settings.rs      # 设置持久化
│       ├── tray.rs          # 托盘 + 设置
│       └── lib.rs
├── src/               # 前端 WebView
│   ├── main.ts
│   ├── settings.ts          # 设置小窗（滑条调尺寸）
│   └── assets/li-zeyan/     # 8 张状态 PNG
└── .github/workflows/       # 双平台云打包流水线
```

</details>

## 许可

个人自用项目，素材为 AI 生成的同人创作，非商业用途。
