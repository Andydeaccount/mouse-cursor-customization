// ============================================================================
// 素材映射（唯一需要修改的文件）
// ============================================================================
//
// 当前：8 张真图 PNG（用户 GPT 生成，1254×1254 RGBA）。
// 原始占位 SVG 仍在同目录（idle.svg 等），作后备参考，不参与打包 import。
// 若需回退占位图：把下方 import 的 ".png" 改回 ".svg" 即可，
// main.ts / CSS 均无需改动。

import idleImg from "./idle.png";
import hoverClickableImg from "./hover_clickable.png";
import hoverTextImg from "./hover_text.png";
import pressImg from "./press.png";
import dragImg from "./drag.png";
import busyImg from "./busy.png";
import scrollImg from "./scroll.png";
import sleepImg from "./sleep.png";

/// 与 Rust `MouseState` 枚举完全一致的判别字段（serde 走 format!("{:?}")）。
export type SpriteState =
  | "Idle"
  | "HoverClickable"
  | "HoverText"
  | "Press"
  | "Drag"
  | "Busy"
  | "Scroll"
  | "Sleep";

/** 状态 → 图片 URL。换图时只需改这里的 import。 */
export const SPRITES: Record<SpriteState, string> = {
  Idle: idleImg,
  HoverClickable: hoverClickableImg,
  HoverText: hoverTextImg,
  Press: pressImg,
  Drag: dragImg,
  Busy: busyImg,
  Scroll: scrollImg,
  Sleep: sleepImg,
};

/** 状态对应到 body 的 class（驱动 CSS 动画：呼吸/按压）。 */
export const STATE_CLASS: Record<SpriteState, string> = {
  Idle: "idle",
  HoverClickable: "hover-clickable",
  HoverText: "hover-text",
  Press: "press",
  Drag: "drag",
  Busy: "busy",
  Scroll: "scroll",
  Sleep: "sleep",
};
