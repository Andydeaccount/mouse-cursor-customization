// 设置小窗（调整尺寸）前端入口。
//
// 数据链路：
// - 拖动滑条 / 输入数字（input 事件）→ emit("size-input") 实时预览，不落盘。
// - 松手 / 失焦提交（change 事件）→ invoke("set_size") 持久化。
// - 预览图与主跟随窗用同一套 SPRITES 素材，所见即所得。

import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { SPRITES } from "./assets/li-zeyan/sprites";

const MIN = 48;
const MAX = 216;

const range = document.querySelector<HTMLInputElement>("#size-range");
const number = document.querySelector<HTMLInputElement>("#size-number");
const previewImg = document.querySelector<HTMLImageElement>("#preview-img");
const closeBtn = document.querySelector<HTMLButtonElement>("#close-btn");

if (!range || !number || !previewImg || !closeBtn) {
  throw new Error("lzy-mouse settings: required DOM nodes missing from settings.html");
}

// 上面的守卫已确保非空；提取局部常量让 TS 收窄在闭包内也生效。
const rangeEl = range;
const numberEl = number;
const previewImgEl = previewImg;
const closeBtnEl = closeBtn;

const clamp = (v: number): number => Math.min(MAX, Math.max(MIN, Math.round(v)));

/** 把数值同步到滑条、输入框与预览图。 */
function render(size: number): void {
  rangeEl.value = String(size);
  numberEl.value = String(size);
  // 预览图按真实尺寸渲染，但超过预览盒时由 CSS max-width/height 收敛。
  previewImgEl.style.width = `${size}px`;
  previewImgEl.style.height = `${size}px`;
}

// ---- 实时预览：只发事件，不持久化。rAF 节流避免拖动时事件刷屏。 ----
let rafPending = false;
function livePreview(size: number): void {
  render(size);
  if (rafPending) return;
  rafPending = true;
  requestAnimationFrame(() => {
    rafPending = false;
    void emit("size-input", { size: clamp(size) });
  });
}

// ---- 提交：clamp 后持久化。 ----
function commit(size: number): void {
  const s = clamp(size);
  render(s);
  void invoke("set_size", { size: s });
}

previewImgEl.src = SPRITES.Idle;

rangeEl.addEventListener("input", () => livePreview(Number(rangeEl.value)));
rangeEl.addEventListener("change", () => commit(Number(rangeEl.value)));

numberEl.addEventListener("input", () => {
  const v = Number(numberEl.value);
  if (!Number.isNaN(v)) livePreview(v);
});
numberEl.addEventListener("change", () => commit(Number(numberEl.value)));

closeBtnEl.addEventListener("click", () => void getCurrentWindow().close());
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") void getCurrentWindow().close();
});

// 打开时读取当前尺寸初始化（失败回退默认 72）。
invoke<number>("get_size")
  .then(render)
  .catch(() => render(72));
