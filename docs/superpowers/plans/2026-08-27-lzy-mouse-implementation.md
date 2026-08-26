# 李泽言 Q 版鼠标美化工具 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 构建跨 Windows/macOS 的鼠标美化工具：李泽言 Q 版形象零延迟跟随鼠标，按 8 种鼠标状态切换形象。

**Architecture:** Tauri v2 应用。Rust 后端负责全局鼠标监听、光标形状检测、状态机（纯逻辑可测）、窗口位置同步、托盘；前端 WebView 渲染 Q 版图片并按状态换图。

**Tech Stack:** Tauri v2、Rust（rdev、windows/macOS 原生 API）、原生 HTML/CSS/JS 前端（不用框架，保持极简）。

**Spec:** `docs/superpowers/specs/2026-08-27-lzy-mouse-cursor-design.md`

## Global Constraints

- 项目根目录：`D:\andy\gitHubProject\LZY mouse`
- 零延迟跟随：窗口位置必须与鼠标每帧同步，禁止任何缓动/延迟
- 8 状态及优先级：busy > drag > press > scroll > hover_clickable > hover_text > idle > sleep
- 素材目录：`assets/li-zeyan/`，文件名 idle.png / hover_clickable.png / hover_text.png / press.png / drag.png / busy.png / scroll.png / sleep.png
- 缺素材时显示占位色块+状态名，不崩溃，托盘提示
- 尺寸两档：小 48px / 中 72px
- 闲置小睡默认 30s，可调（30s/1min/5min/从不）
- 定位是鼠标美化工具，不加任何点击/右键 Q 版的互动功能
- 每个任务完成后 commit（项目需先 git init）

---

### Task 1: 环境准备 + 项目初始化

**Files:**
- Create: 整个 Tauri 项目脚手架（`src-tauri/`、`src/`、`package.json` 等）

**Interfaces:**
- Produces: 可运行的空白 Tauri v2 应用（`npm run tauri dev` 能打开窗口）

- [ ] **Step 1: 安装 Rust 工具链**

用户机器未装 Rust。运行（或让用户运行）：

```bash
winget install Rustlang.Rustup
```

装完重启终端，验证：

```bash
cargo --version
rustc --version
```

Expected: 输出版本号 ≥ 1.77。

- [ ] **Step 2: 初始化 git 仓库**

```bash
cd "D:/andy/gitHubProject/LZY mouse"
git init
```

- [ ] **Step 3: 用 create-tauri-app 脚手架（ vanilla-ts 模板，不用前端框架）**

```bash
cd "D:/andy/gitHubProject/LZY mouse"
npm create tauri-app@latest . -- --template vanilla-ts --manager npm --yes
npm install
```

注意：目录已有 `docs/` 与 `assets/`，create-tauri-app 会询问覆盖，选择保留已有文件、只添加新文件。

- [ ] **Step 4: 配置 Tauri 窗口为跟随窗**

修改 `src-tauri/tauri.conf.json` 的 `app.windows[0]`：

```json
{
  "label": "main",
  "title": "LZY Mouse",
  "width": 160,
  "height": 160,
  "transparent": true,
  "decorations": false,
  "alwaysOnTop": true,
  "skipTaskbar": true,
  "resizable": false,
  "focus": false,
  "shadow": false
}
```

- [ ] **Step 5: 验证 dev 能跑**

```bash
npm run tauri dev
```

Expected: 弹出 160×160 透明无框小窗（内容为模板默认页面，暂无鼠标跟随）。确认后关闭。

- [ ] **Step 6: Commit**

```bash
git add -A
git commit -m "chore: init tauri v2 project with transparent frameless window"
```

---

### Task 2: 状态机（纯逻辑 + 单元测试）

**Files:**
- Create: `src-tauri/src/state_machine.rs`
- Modify: `src-tauri/src/main.rs`（加 `mod state_machine;`）
- Test: `src-tauri/src/state_machine.rs` 内 `#[cfg(test)]` 模块

**Interfaces:**
- Produces:

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseState {
    Idle, HoverClickable, HoverText, Press, Drag, Busy, Scroll, Sleep,
}

pub struct StateMachine {
    pub state: MouseState,
    // 计数器与时间戳由内部管理
}

impl StateMachine {
    pub fn new(idle_timeout_secs: u64) -> Self;
    pub fn on_mouse_move(&mut self, now_ms: u128, distance: f64) -> MouseState;
    pub fn on_mouse_press(&mut self) -> MouseState;
    pub fn on_mouse_release(&mut self, now_ms: u128) -> MouseState;
    pub fn on_scroll(&mut self, now_ms: u128) -> MouseState;
    pub fn on_cursor_shape(&mut self, shape: CursorShape) -> MouseState;
    pub fn tick(&mut self, now_ms: u128) -> MouseState; // 闲置计时检查
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorShape { Arrow, Hand, IBeam, Busy, Wait, Unknown }
```

优先级规则（测试必须覆盖）：
- Busy 光标出现时，无论其他输入，状态必须是 Busy（最高优先级）
- 按住期间移动超阈值（累计 ≥ 8px）→ Drag；按住不动 → Press
- 松开后回到光标形状对应状态（Hand→HoverClickable，IBeam→HoverText，否则 Idle）
- 500ms 窗口内滚轮事件 ≥ 5 次 → Scroll；500ms 无滚动 → 退出 Scroll
- 闲置 idle_timeout 秒无任何事件 → Sleep；任意事件退出 Sleep
- Busy > Drag > Press > Scroll > Hover* > Idle > Sleep

- [ ] **Step 1: 写失败测试**（state_machine.rs 的 test 模块，覆盖上述每条规则至少 1 个用例，共 ≥ 10 个测试）
- [ ] **Step 2: `cargo test` 确认编译失败**（模块未实现）
- [ ] **Step 3: 实现状态机**
- [ ] **Step 4: `cargo test` 全绿**
- [ ] **Step 5: Commit** `feat: mouse state machine with priority rules`

---

### Task 3: 全局鼠标监听（Windows 优先）

**Files:**
- Create: `src-tauri/src/mouse_hook.rs`
- Modify: `src-tauri/src/main.rs`

**Interfaces:**
- Consumes: `StateMachine`（Task 2）
- Produces:

```rust
pub fn start_mouse_hook(
    app_handle: tauri::AppHandle,
    state: Arc<Mutex<StateMachine>>,
    tx: Sender<()>, // 状态变更通知（用于推事件给前端）
);
```

实现要点：
- 用 `rdev` crate 全局监听 mouse_move / mouse_down / mouse_up / wheel
- Windows：光标形状检测用 `GetCursorInfo`（windows crate），句柄对比 `LoadCursorW(IDC_HAND/IDC_IBEAM/IDC_APPSTARTING/IDC_WAIT)`，30Hz 轮询线程
- 位置事件直接调用 `window.set_position()`（物理像素），节流为每帧一次（约 16ms 合并窗口）
- 鼠标钩子线程回调里只做轻量操作，锁 + 状态机更新 + 通知
- macOS 分支：rdev 同样可用，光标检测写 `#[cfg(target_os = "macos")]` 的 NSCursor 占位实现（返回 Unknown，实机验证时补全）

- [ ] **Step 1: 添加依赖**（rdev、windows、tauri plugins）
- [ ] **Step 2: 实现监听 + 窗口同步 + 光标轮询**
- [ ] **Step 3: `npm run tauri dev` 手动验证**：移动鼠标，用 println! 日志确认状态切换（此时窗口还不跟图，看日志）
- [ ] **Step 4: Commit** `feat: global mouse hook with cursor shape detection`

---

### Task 4: 前端渲染 + 状态事件

**Files:**
- Create: `src/index.html`、`src/main.ts`、`src/styles.css`（重写模板默认页）
- Modify: `src-tauri/src/main.rs`（emit 事件）

**Interfaces:**
- Consumes: Rust 侧 emit 的事件 `mouse-state`（payload: `{ state: string, x: number, y: number }`）与 `settings-changed`（payload: `{ size: number, visible: boolean }`）
- Produces: 屏幕上实际渲染的 Q 版形象

实现要点：
- 窗口 160×160，Q 版图片居中渲染，实际显示尺寸由设置决定（48/72px）
- 收到 `mouse-state` 切换 `<img>` 的 src（`assets/li-zeyan/<state>.png`），带 80ms 渐变切换
- 缺图时（图片 onerror）显示占位：半透明红色圆 + 状态名文字
- idle 状态加 CSS 呼吸动画（±2px 上下浮动），press 加 scale(0.95) 按压感
- 图片放 `src/assets/` 由 Vite 打包，或放 `src-tauri/icons` 外部目录用 `convertFileSrc`；采用前者（打包进应用，用户不需要单独管理文件路径）——但**用户素材是后放进的**，所以实际方案：图片放 `src/assets/li-zeyan/`，开发期放 8 张占位图（纯色 + 状态名，代码生成），用户把真图同名覆盖即可
- 生成占位图脚本：`scripts/gen-placeholders.mjs`（node canvas 或纯 SVG→PNG；用 sharp 或手写 8 个 SVG 文件，Vite 里 svg 也能用——**决定：直接生成 8 个 SVG 占位文件**，文件名 .svg，前端 `<img>` 支持且零依赖）

- [ ] **Step 1: 写占位 SVG 生成脚本并运行**（8 个 SVG，纯色圆 + 状态名文字）
- [ ] **Step 2: 写 index.html / main.ts / styles.css**（监听事件、换图、呼吸动画、缺图兜底）
- [ ] **Step 3: Rust 侧 emit mouse-state 事件**
- [ ] **Step 4: `npm run tauri dev` 验证**：鼠标移动时窗口实时跟随（零延迟感），悬停链接/文本框/点击/滚动时占位图切换
- [ ] **Step 5: Commit** `feat: render state images with placeholder assets`

---

### Task 5: 托盘 + 设置持久化 + 开机自启

**Files:**
- Create: `src-tauri/src/tray.rs`
- Modify: `src-tauri/src/main.rs`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`

**Interfaces:**
- Consumes: tauri-plugin-tray（v2 内置 tray-icon feature）、tauri-plugin-autostart、tauri-plugin-store 或手写 JSON
- Produces: 托盘菜单交互 → emit `settings-changed` 事件给前端 + 窗口位置同步读取的设置

托盘菜单：
- 显示/隐藏（切换）
- 尺寸：小(48) / 中(72)（单选勾）
- 闲置小睡：30秒 / 1分钟 / 5分钟 / 从不（单选勾）
- 开机自启（勾选）
- 退出

设置持久化到 JSON（`dirs::config_dir()/lzy-mouse/settings.json`）：`{ "size": 48|72, "visible": bool, "idle_timeout_secs": u64|0=never, "autostart": bool }`

- [ ] **Step 1: 实现托盘菜单 + 设置读写**
- [ ] **Step 2: emit settings-changed，前端应用尺寸/显隐**
- [ ] **Step 3: 验证**：切尺寸立即生效、隐藏后 Q 版消失（窗口 hide）、重启后设置保留
- [ ] **Step 4: Commit** `feat: tray menu, settings persistence, autostart`

---

### Task 6: 收尾（错误处理、README、验收）

**Files:**
- Create: `README.md`
- Modify: 各处小修

- [ ] **Step 1: 素材自检**：启动时检查 8 张图，缺失则托盘气泡列出缺失项
- [ ] **Step 2: 屏幕边缘 clamp + 多显示器坐标校验**
- [ ] **Step 3: 手动跑一遍 spec 第 8 节验收清单（Windows）**
- [ ] **Step 4: 写 README**（安装素材说明：把 GPT 生成的 8 张 PNG 放 `src/assets/li-zeyan/` 同名覆盖 SVG 占位；构建命令；macOS 权限说明）
- [ ] **Step 5: Commit** `feat: final polish, readme, asset check`

---

## Self-Review 结果

- **Spec 覆盖**：8 状态（Task 2/3）、零延迟跟随（Task 3）、素材方案与占位（Task 4）、托盘/自启/尺寸（Task 5）、错误处理/验收（Task 6）、macOS 分支（Task 3 占位 + README 说明实机验证）✓
- **占位符扫描**：无 TBD/TODO；Task 3 macOS 光标检测明确为占位返回 Unknown，README 注明待实机补全（这是 spec 明确允许的：代码写好待用户验证）
- **类型一致性**：MouseState/CursorShape 枚举、start_mouse_hook 签名、事件名 mouse-state/settings-changed 在各任务间一致 ✓
