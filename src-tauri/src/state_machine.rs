// 鼠标状态机：纯逻辑模块，不依赖 Tauri 运行时。
//
// 根据鼠标输入事件与系统光标形状，推导当前应显示的 Q 版形象状态。
// 优先级规则：Busy > Drag > Press > Scroll > Hover* > Idle > Sleep。
// 所有时间由调用方传入 `now_ms`（毫秒），测试可完全控制时间推进。

use std::collections::VecDeque;

/// 鼠标对应的形象显示状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseState {
    /// 空闲（普通箭头光标）。
    Idle,
    /// 悬停在可点击元素上（手型光标）。
    HoverClickable,
    /// 悬停在文本上（I 型光标）。
    HoverText,
    /// 按住未动。
    Press,
    /// 按住且移动超过阈值（拖拽）。
    Drag,
    /// 系统/应用繁忙（Busy 光标），最高优先级。
    Busy,
    /// 快速滚动中。
    Scroll,
    /// 长时间无操作（睡眠），最低优先级。
    Sleep,
}

/// 系统光标形状。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorShape {
    Arrow,
    Hand,
    IBeam,
    Busy,
    Wait,
    Unknown,
}

/// 拖拽判定阈值：按住期间累计移动达到该像素数即进入 Drag。
const DRAG_THRESHOLD_PX: f64 = 8.0;

/// 滚动判定窗口长度（毫秒）。
const SCROLL_WINDOW_MS: u128 = 500;

/// 窗口内滚轮事件次数阈值：达到该次数进入 Scroll。
const SCROLL_COUNT_THRESHOLD: usize = 5;

/// 鼠标状态机。
///
/// 内部管理计数器与时间戳；对外暴露 `state` 供渲染层读取。
/// `idle_timeout_secs == 0` 表示永不进入 Sleep。
pub struct StateMachine {
    pub state: MouseState,
    idle_timeout_secs: u64,
    /// 最近一次任何事件的时间戳（Sleep 判定基准）。
    last_activity_ms: u128,
    /// 最近的系统光标形状（非 Busy），松开/退出 Scroll 后据此恢复悬停态。
    last_cursor_shape: CursorShape,
    pressed: bool,
    /// 按住期间累计移动距离（像素）。
    press_move_distance_px: f64,
    /// 滚动事件时间戳队列（用于 500ms 窗口计数）。
    scroll_events_ms: VecDeque<u128>,
    /// 最后一次滚动事件时间戳（Scroll 状态退出判定用）。None 表示从未滚动。
    last_scroll_ms: Option<u128>,
}

impl StateMachine {
    pub fn new(idle_timeout_secs: u64) -> Self {
        Self {
            state: MouseState::Idle,
            idle_timeout_secs,
            last_activity_ms: 0,
            last_cursor_shape: CursorShape::Arrow,
            pressed: false,
            press_move_distance_px: 0.0,
            scroll_events_ms: VecDeque::new(),
            last_scroll_ms: None,
        }
    }

    /// 光标形状对应的常规显示状态；无法映射时为 Idle。
    fn shape_base_state(&self) -> MouseState {
        match self.last_cursor_shape {
            CursorShape::Hand => MouseState::HoverClickable,
            CursorShape::IBeam => MouseState::HoverText,
            _ => MouseState::Idle,
        }
    }

    /// 当前是否处于除 Sleep 外的低优先级常规态（Idle/Hover*）。
    /// 仅这些状态下移动/形状事件才直接映射；调用方需已处理 Busy 早退。
    fn in_normal_state(&self) -> bool {
        matches!(
            self.state,
            MouseState::Idle | MouseState::HoverClickable | MouseState::HoverText
        )
    }

    /// 刷新活跃时间戳并唤醒 Sleep（任意事件都会调用）。
    fn touch(&mut self, now_ms: u128) {
        self.last_activity_ms = now_ms;
        if self.state == MouseState::Sleep {
            // Sleep 是最低优先级：任何事件（含 0 距离移动）都退出
            self.state = self.shape_base_state();
        }
    }

    /// 光标形状变化。Busy/Wait 光标为最高优先级：出现即锁定状态；
    /// 非 Busy 形状意味着忙碌结束，退出 Busy 并按新形状映射；
    /// 其余瞬态（Press/Drag/Scroll）中仅更新记忆，不打断当前状态。
    pub fn on_cursor_shape(&mut self, shape: CursorShape) -> MouseState {
        if shape == CursorShape::Busy || shape == CursorShape::Wait {
            self.state = MouseState::Busy;
            return self.state;
        }
        self.last_cursor_shape = shape;
        if self.in_normal_state() || self.state == MouseState::Busy {
            // 忙碌结束（或本来就处于常规态）：按形状直接映射
            self.state = self.shape_base_state();
        } else if self.state == MouseState::Sleep {
            // 任意事件退出 Sleep（含光标形状变化）
            self.state = self.shape_base_state();
        }
        self.state
    }

    pub fn on_mouse_move(&mut self, now_ms: u128, distance: f64) -> MouseState {
        self.touch(now_ms);
        if self.state == MouseState::Busy {
            return self.state;
        }
        if self.pressed {
            self.press_move_distance_px += distance;
            if self.press_move_distance_px >= DRAG_THRESHOLD_PX {
                self.state = MouseState::Drag; // Drag > Press
                return self.state;
            }
        }
        if !self.in_normal_state() {
            return self.state; // Press/Drag/Scroll 中：形状记忆已更新，状态不打断
        }
        self.state = self.shape_base_state();
        self.state
    }

    pub fn on_mouse_press(&mut self) -> MouseState {
        if self.state == MouseState::Busy {
            return self.state; // Busy 最高优先级：忽略按压
        }
        self.pressed = true;
        self.press_move_distance_px = 0.0;
        self.state = MouseState::Press; // Press > Scroll / Hover* / Idle
        self.state
    }

    pub fn on_mouse_release(&mut self, now_ms: u128) -> MouseState {
        self.touch(now_ms);
        let was_pressed = self.pressed;
        self.pressed = false;
        self.press_move_distance_px = 0.0;
        if self.state == MouseState::Busy {
            return self.state; // Busy 锁定：即便刚松开也保持 Busy
        }
        if was_pressed || self.state == MouseState::Drag || self.state == MouseState::Press {
            // 简报规则：松开后回到光标形状对应状态
            self.state = self.shape_base_state();
        }
        self.state
    }

    pub fn on_scroll(&mut self, now_ms: u128) -> MouseState {
        self.touch(now_ms);
        self.scroll_events_ms.push_back(now_ms);
        self.last_scroll_ms = Some(now_ms);
        // 清除窗口外的旧事件（严格超过 500ms 才滑出）
        while let Some(front) = self.scroll_events_ms.front() {
            if now_ms.saturating_sub(*front) > SCROLL_WINDOW_MS {
                self.scroll_events_ms.pop_front();
            } else {
                break;
            }
        }
        if self.state == MouseState::Busy || self.pressed {
            // Busy / Press / Drag > Scroll：滚轮不足以打断更高级状态，
            // 但队列继续积累，供高级状态解除后判定。
            return self.state;
        }
        if self.scroll_events_ms.len() >= SCROLL_COUNT_THRESHOLD {
            self.state = MouseState::Scroll;
        }
        self.state
    }

    /// 周期性检查：滚动静默退出与闲置入睡。
    pub fn tick(&mut self, now_ms: u128) -> MouseState {
        match self.state {
            MouseState::Scroll => {
                // 距最后一次滚动超过 500ms → 退出 Scroll
                if let Some(last) = self.last_scroll_ms {
                    if now_ms - last > SCROLL_WINDOW_MS {
                        self.state = self.shape_base_state();
                    }
                }
            }
            MouseState::Idle | MouseState::HoverClickable | MouseState::HoverText
                if self.idle_timeout_secs > 0 =>
            {
                let timeout_ms = (self.idle_timeout_secs as u128) * 1000;
                if now_ms - self.last_activity_ms >= timeout_ms {
                    self.state = MouseState::Sleep;
                }
            }
            // Busy/Press/Drag 本身意味着活跃；Sleep 不再叠加
            _ => {}
        }
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT_60S_MS: u128 = 60_000;

    /// ---- 初始状态与基本形状映射 ----

    #[test]
    fn initial_state_is_idle() {
        let sm = StateMachine::new(60);
        assert_eq!(sm.state, MouseState::Idle);
    }

    #[test]
    fn cursor_shape_maps_to_hover_states() {
        let mut sm = StateMachine::new(60);
        assert_eq!(sm.on_cursor_shape(CursorShape::Hand), MouseState::HoverClickable);
        assert_eq!(sm.on_cursor_shape(CursorShape::IBeam), MouseState::HoverText);
        assert_eq!(sm.on_cursor_shape(CursorShape::Arrow), MouseState::Idle);
        assert_eq!(sm.on_cursor_shape(CursorShape::Unknown), MouseState::Idle);
    }

    /// ---- 规则：Busy 最高优先级 ----

    #[test]
    fn busy_cursor_highest_priority_over_all_input() {
        let mut sm = StateMachine::new(60);
        assert_eq!(sm.on_cursor_shape(CursorShape::Busy), MouseState::Busy);
        // 之后的一切输入都不能离开 Busy
        assert_eq!(sm.on_mouse_move(100, 999.0), MouseState::Busy);
        assert_eq!(sm.on_mouse_press(), MouseState::Busy);
        assert_eq!(sm.on_mouse_move(200, 999.0), MouseState::Busy);
        for i in 0..6 {
            assert_eq!(sm.on_scroll(300 + i * 10), MouseState::Busy);
        }
        assert_eq!(sm.state, MouseState::Busy);
    }

    #[test]
    fn busy_survives_release_and_exits_on_next_shape_change() {
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Hand); // 记住悬停可点击
        sm.on_cursor_shape(CursorShape::Busy);
        sm.on_mouse_press();
        // 忙碌期间松开：仍是 Busy
        assert_eq!(sm.on_mouse_release(TIMEOUT_60S_MS / 6), MouseState::Busy);
        // 光标恢复后按记忆的形状回到悬停态
        assert_eq!(sm.on_cursor_shape(CursorShape::Hand), MouseState::HoverClickable);
    }

    /// ---- 规则：按住不动 → Press；累计 ≥ 8px → Drag ----

    #[test]
    fn press_without_movement_stays_press() {
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Arrow);
        assert_eq!(sm.on_mouse_press(), MouseState::Press);
        // 按住期间小幅移动（不足阈值）仍是 Press
        assert_eq!(sm.on_mouse_move(100, 2.0), MouseState::Press);
        assert_eq!(sm.state, MouseState::Press);
    }

    #[test]
    fn accumulated_movement_reaches_threshold_enters_drag() {
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        assert_eq!(sm.on_mouse_move(100, 3.0), MouseState::Press);   // 3px
        assert_eq!(sm.on_mouse_move(200, 4.9), MouseState::Press);   // 7.9px，未到阈值
        assert_eq!(sm.on_mouse_move(300, 0.1), MouseState::Drag);    // 8.0px ≥ 8
        assert_eq!(sm.state, MouseState::Drag);
    }

    #[test]
    fn threshold_boundary_exactly_8px_enters_drag() {
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        // 单次恰好 8.0px，≥ 阈值即触发
        assert_eq!(sm.on_mouse_move(100, 8.0), MouseState::Drag);
    }

    #[test]
    fn single_large_move_immediately_enters_drag() {
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        assert_eq!(sm.on_mouse_move(100, 20.0), MouseState::Drag);
    }

    #[test]
    fn drag_persists_until_release() {
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        sm.on_mouse_move(100, 30.0); // Drag
        // 持续按住期间无论怎么动都是 Drag
        assert_eq!(sm.on_mouse_move(200, 0.0), MouseState::Drag);
        assert_eq!(sm.on_mouse_move(300, 5.0), MouseState::Drag);
    }

    /// ---- 规则：松开后回到光标形状对应状态 ----

    #[test]
    fn release_restores_hover_clickable_from_hand_memory() {
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Hand);
        sm.on_mouse_press();
        sm.on_mouse_move(100, 50.0); // 进入 Drag
        assert_eq!(sm.on_mouse_release(200), MouseState::HoverClickable);
    }

    #[test]
    fn release_restores_hover_text_from_ibeam_memory() {
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::IBeam);
        sm.on_mouse_press();
        assert_eq!(sm.on_mouse_release(100), MouseState::HoverText);
    }

    #[test]
    fn release_restores_idle_for_non_hover_shapes() {
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Arrow);
        sm.on_mouse_press();
        assert_eq!(sm.on_mouse_release(100), MouseState::Idle);
    }

    /// ---- 规则：500ms 窗口内滚轮 ≥ 5 次 → Scroll ----

    #[test]
    fn fewer_than_five_scrolls_do_not_enter_scroll() {
        let mut sm = StateMachine::new(60);
        for i in 0..4 {
            assert_eq!(sm.on_scroll(i * 50), MouseState::Idle);
        }
        assert_eq!(sm.state, MouseState::Idle);
    }

    #[test]
    fn five_scrolls_within_window_enter_scroll() {
        let mut sm = StateMachine::new(60);
        for i in 0..4 {
            sm.on_scroll(i * 50);
        }
        assert_eq!(sm.on_scroll(200), MouseState::Scroll);
        assert_eq!(sm.state, MouseState::Scroll);
    }

    #[test]
    fn events_older_than_window_are_pruned() {
        let mut sm = StateMachine::new(60);
        // 4 次滚动之后隔 600ms（旧事件全部滑出窗口）
        for i in 0..4 {
            sm.on_scroll(i * 50);
        }
        // 新窗口里再来 4 次仍不够 5 次
        for i in 0..4 {
            assert_eq!(sm.on_scroll(700 + i * 50), MouseState::Idle);
        }
        // 第 9 次（新窗口第 5 次）才进入 Scroll
        assert_eq!(sm.on_scroll(900), MouseState::Scroll);
    }

    /// ---- 规则：500ms 无滚动退出 Scroll ----

    #[test]
    fn tick_keeps_scroll_within_window_and_exits_after_quiet() {
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Arrow);
        for i in 0..5 {
            sm.on_scroll(i * 10);
        }
        assert_eq!(sm.state, MouseState::Scroll);
        // 最后一次滚动在 40ms，500ms 整仍在窗口内（>500 才退出）
        assert_eq!(sm.tick(40 + 500), MouseState::Scroll);
        // 超过 500ms 无滚动 → 退出 Scroll 回到光标形状对应状态
        assert_eq!(sm.tick(40 + 501), MouseState::Idle);
    }

    #[test]
    fn continued_scrolling_extends_scroll_state() {
        let mut sm = StateMachine::new(60);
        for i in 0..5 {
            sm.on_scroll(i * 10);
        }
        // 每 100ms 补一次滚动，持续远超单次窗口时长仍保持 Scroll
        for round in 1..10u128 {
            sm.on_scroll(round * 100);
            assert_eq!(sm.tick(round * 100 + 40), MouseState::Scroll);
        }
    }

    /// ---- 规则：闲置 idle_timeout 秒 → Sleep ----

    #[test]
    fn tick_enters_sleep_after_idle_timeout() {
        let mut sm = StateMachine::new(60); // 60s
        // 临界：timeout 到点即进入（≥ 判定）
        assert_eq!(sm.tick(TIMEOUT_60S_MS), MouseState::Sleep);
    }

    #[test]
    fn tick_before_timeout_does_not_sleep() {
        let mut sm = StateMachine::new(60);
        assert_eq!(sm.tick(TIMEOUT_60S_MS - 1), MouseState::Idle);
    }

    #[test]
    fn activity_resets_idle_timer() {
        let mut sm = StateMachine::new(60);
        // 开机很久之后才有一系列活动，以最后一次活动为基准计时
        sm.on_mouse_move(TIMEOUT_60S_MS * 2, 1.5);
        assert_eq!(
            sm.tick(TIMEOUT_60S_MS * 2 + TIMEOUT_60S_MS),
            MouseState::Sleep
        );
    }

    #[test]
    fn zero_timeout_never_sleeps() {
        let mut sm = StateMachine::new(0);
        assert_eq!(sm.tick(u64::MAX as u128), MouseState::Idle);
    }

    #[test]
    fn busy_press_drag_states_do_not_sleep() {
        // Press 不睡
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        assert_eq!(sm.tick(TIMEOUT_60S_MS * 10), MouseState::Press);
        // Drag 不睡
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        sm.on_mouse_move(100, 99.0);
        assert_eq!(sm.tick(TIMEOUT_60S_MS * 10), MouseState::Drag);
        // Busy 不睡
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Busy);
        assert_eq!(sm.tick(TIMEOUT_60S_MS * 10), MouseState::Busy);
    }

    /// ---- 规则：任意事件退出 Sleep（含 0 距离移动） ----

    #[test]
    fn any_event_wakes_from_sleep_even_zero_distance_move() {
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Hand);
        sm.tick(TIMEOUT_60S_MS); // Sleep
        assert_eq!(sm.state, MouseState::Sleep);
        // 0 距离移动也算事件，唤醒并按光标记忆回到悬停态
        assert_eq!(sm.on_mouse_move(TIMEOUT_60S_MS + 1, 0.0), MouseState::HoverClickable);

        let mut sm = StateMachine::new(60);
        sm.tick(TIMEOUT_60S_MS); // Sleep
        assert_eq!(sm.on_scroll(TIMEOUT_60S_MS + 1), MouseState::Idle);
        assert_eq!(sm.state, MouseState::Idle);

        let mut sm = StateMachine::new(60);
        sm.tick(TIMEOUT_60S_MS); // Sleep
        assert_eq!(sm.on_mouse_press(), MouseState::Press);
    }

    #[test]
    fn cursor_shape_event_wakes_from_sleep() {
        let mut sm = StateMachine::new(60);
        sm.tick(TIMEOUT_60S_MS); // Sleep
        assert_eq!(sm.on_cursor_shape(CursorShape::IBeam), MouseState::HoverText);
    }

    /// ---- 规则：优先级链 Busy > Drag > Press > Scroll > Hover* > Idle ----

    #[test]
    fn press_interrupts_scroll_state() {
        let mut sm = StateMachine::new(60);
        for i in 0..5 {
            sm.on_scroll(i * 10);
        }
        assert_eq!(sm.state, MouseState::Scroll);
        assert_eq!(sm.on_mouse_press(), MouseState::Press); // Press > Scroll
    }

    #[test]
    fn scroll_entering_does_not_override_busy_or_pressed() {
        // Busy 中滚轮爆量也不离开 Busy
        let mut sm = StateMachine::new(60);
        sm.on_cursor_shape(CursorShape::Busy);
        for i in 0..5 {
            sm.on_scroll(i * 10);
        }
        assert_eq!(sm.state, MouseState::Busy);

        // 按住拖拽中滚轮也留在 Press/Drag 一侧
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        for i in 0..5 {
            assert_eq!(sm.on_scroll(i * 10), MouseState::Press);
        }
        assert_eq!(sm.state, MouseState::Press);
    }

    #[test]
    fn hover_only_reached_when_no_transient_active() {
        // 光标形状变化不会打断 Press/Drag/Scroll 瞬态（只被记忆供以后恢复）
        let mut sm = StateMachine::new(60);
        sm.on_mouse_press();
        sm.on_mouse_move(100, 100.0); // Drag
        assert_eq!(sm.on_cursor_shape(CursorShape::Hand), MouseState::Drag);
        assert_eq!(sm.on_mouse_release(200), MouseState::HoverClickable); // 形状记忆生效

        let mut sm = StateMachine::new(60);
        for i in 0..5 {
            sm.on_scroll(i * 10);
        }
        assert_eq!(sm.on_cursor_shape(CursorShape::IBeam), MouseState::Scroll);
        assert_eq!(sm.tick(10 * 4 + 501), MouseState::HoverText); // 退出 Scroll 后按 IBeam 恢复
    }

    #[test]
    fn full_lifecycle_smoke_test() {
        let mut sm = StateMachine::new(60);
        assert_eq!(sm.state, MouseState::Idle);
        // 悬停文字 → 快速滚动 → 抓取拖拽 → 松开 → 长时间静置入睡
        sm.on_cursor_shape(CursorShape::IBeam);
        assert_eq!(sm.state, MouseState::HoverText);
        for i in 0..5 {
            sm.on_scroll(1_000 + i * 20);
        }
        assert_eq!(sm.state, MouseState::Scroll);
        assert_eq!(sm.on_mouse_press(), MouseState::Press);
        assert_eq!(sm.on_mouse_move(1_300, 12.0), MouseState::Drag);
        assert_eq!(sm.on_mouse_release(1_400), MouseState::HoverText);
        assert_eq!(sm.tick(1_400 + TIMEOUT_60S_MS), MouseState::Sleep);
    }
}
