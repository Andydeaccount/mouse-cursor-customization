// 李泽言 Q 版鼠标美化工具 —— 前端渲染入口。
//
// 职责：
// 1. 监听 Rust 侧 `mouse-state` 事件，切换对应状态图片（80ms 渐变）。
// 2. 监听 `settings-changed`（Task 5 开始 emit）：size 决定显示尺寸，visible 控制隐藏。
// 3. 图片加载失败时显示兜底占位（半透明红圆 + 状态名）。
// 窗口位置跟随完全由 Rust 侧完成，前端不处理 x/y。

import { listen } from "@tauri-apps/api/event";
import { SPRITES, STATE_CLASS, type SpriteState } from "./assets/li-zeyan/sprites";

/// 缺省设置：Task 5 的设置面板生效前先用 72px。
const DEFAULT_SIZE_PX = 72;

const stage = document.querySelector<HTMLDivElement>("#stage");
const sprite = document.querySelector<HTMLImageElement>("#sprite");
const fallback = document.querySelector<HTMLDivElement>("#fallback");
const fallbackLabel = document.querySelector<HTMLElement>(".fallback-label");

if (!stage || !sprite || !fallback || !fallbackLabel) {
  throw new Error("lzy-mouse: required DOM nodes missing from index.html");
}

// 上面的守卫已确保非空；提取局部常量让 TS 收窄在函数内也生效。
const stageEl = stage;
const spriteEl = sprite;
const fallbackEl = fallback;
const fallbackLabelEl = fallbackLabel;

let currentState: SpriteState | null = null;
let fallbackVisible = false;
let lastSeenSeq = -1;

/** 显示兜底占位并标注状态名。 */
function showFallback(state: SpriteState): void {
  fallbackLabelEl.textContent = state;
  if (!fallbackVisible) {
    fallbackEl.classList.remove("hidden");
    spriteEl.classList.add("hidden");
    fallbackVisible = true;
  }
}

/** 恢复正常图片渲染。 */
function hideFallback(): void {
  if (!fallbackVisible) return;
  fallbackEl.classList.add("hidden");
  spriteEl.classList.remove("hidden");
  fallbackVisible = false;
}

/**
 * 切换状态：换图 + 切 #stage 的 class 驱动 CSS 动画。
 * 修复闪白：不再先把图降到透明再换 src，而是先预加载新图（缓存就绪后）瞬间替换，
 * 换图期间旧图保持显示，绝不出现"窗口完全透明"的帧。
 */
function applyState(state: SpriteState): void {
  const nextSrc = SPRITES[state];
  if (currentState === state) return;
  currentState = state;

  // 切换 #stage 上的 state-* class
  for (const cls of Array.from(stageEl.classList)) {
    if (cls.startsWith("state-")) stageEl.classList.remove(cls);
  }
  stageEl.classList.add(`state-${STATE_CLASS[state]}`);

  hideFallback();

  // 预加载新图，加载完成（已缓存）后再替换 src，避免替换瞬间的解码白屏。
  // onerror 兜底交给主 <img> 的 onerror 处理（保持一致行为）。
  const pre = new Image();
  pre.onload = () => {
    spriteEl.style.opacity = "1";
    spriteEl.src = nextSrc;
  };
  pre.onerror = () => {
    console.error(`[lzy-mouse] sprite failed to preload: ${nextSrc}`);
    showFallback(state);
  };
  pre.src = nextSrc;

  spriteEl.onerror = () => {
    console.error(`[lzy-mouse] sprite failed to load: ${nextSrc}`);
    showFallback(state);
  };
}

function applySettings(settings: { size?: number; visible?: boolean }): void {
  const size = settings.size ?? DEFAULT_SIZE_PX;
  stageEl.style.setProperty("--sprite-size", `${size}px`);
  document.body.classList.toggle("hidden-state", settings.visible === false);
}

async function init(): Promise<void> {
  applySettings({ size: DEFAULT_SIZE_PX, visible: true });

  // 先渲染 Idle 图，事件到达前页面不至于空白。
  applyState("Idle");

  await listen<{ state: string; x: number; y: number; seq?: number }>("mouse-state", (event) => {
    const { state: raw, seq } = event.payload;
    if (!Object.hasOwn(SPRITES, raw)) {
      console.warn(`[lzy-mouse] unknown mouse-state payload: ${raw}`);
      return;
    }
    if (seq !== undefined) {
      if (seq < lastSeenSeq) {
        console.warn(`[lzy-mouse] dropping stale mouse-state seq=${seq} < ${lastSeenSeq}`);
        return;
      }
      lastSeenSeq = seq;
    }
    applyState(raw as SpriteState);
  });

  // Task 5 的设置面板才会 emit；监听逻辑先行就位
  await listen<{ size: number; visible: boolean }>("settings-changed", (event) => {
    applySettings(event.payload);
  });
}

init().catch((e) => {
  console.error("[lzy-mouse] init failed:", e);
});
