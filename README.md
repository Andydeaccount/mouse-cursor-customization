# LZY Mouse

李泽言 Q 版形象跟随鼠标的 Windows 桌面小工具（Tauri v2 + vanilla-ts）。

## 更换形象素材（当前为占位图）

真图尚未放入。当前 `src/assets/li-zeyan/` 下是 8 个占位 SVG（彩色圆 + 状态名）。

用 GPT 生成的 PNG 替换步骤：

1. 把 8 张 PNG 放进 `src/assets/li-zeyan/`，文件名：
   `idle.png`、`hover_clickable.png`、`hover_text.png`、`press.png`、
   `drag.png`、`busy.png`、`scroll.png`、`sleep.png`
2. **只改一个文件**：`src/assets/li-zeyan/sprites.ts`，把其中的 `.svg` import 全部改成 `.png`
3. 完成（HTML/CSS/逻辑零改动）

建议 PNG 尺寸 160×160 或更高、透明背景。

## 开发

```bash
npm install
npm run tauri dev
```

## 构建

```bash
npm run tauri build
```
