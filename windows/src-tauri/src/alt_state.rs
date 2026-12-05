//! 左 Alt 透传 + Menu Mask Key 状态机（仿 AutoHotkey `#MenuMaskKey` 机制）。
//!
//! 设计原则：
//! - **绝不暂扣或吞掉左 Alt**：`Alt DOWN` / `Alt UP` 原样放行给系统，因此游戏里的自由视角、
//!   `Alt+左键`、Clash 热键录制、`Alt+Tab` 切进管理员权限窗口全部保持 Windows 原生手感，
//!   也不会因漏掉 `Alt UP` 导致全局 Alt 卡死。
//! - **菜单栏屏蔽（Menu Mask Key）**：只有在按住 Alt 期间真正命中过映射键时，才在临时抬起 Alt
//!   和最终物理松开 Alt 前插入一次无害的掩码键（`0xE8`），阻止 Windows 激活菜单栏。

#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};

/// 左 Alt 透传状态机。
pub struct LeftAltState {
    held: AtomicBool,
    /// 本次按住 Alt 期间是否命中过至少一次映射键（决定松开 Alt 前是否需要补 Mask Key）。
    consumed: AtomicBool,
}

impl LeftAltState {
    pub const fn new() -> Self {
        Self {
            held: AtomicBool::new(false),
            consumed: AtomicBool::new(false),
        }
    }

    pub fn is_held(&self) -> bool {
        self.held.load(Ordering::Relaxed)
    }

    pub fn is_consumed(&self) -> bool {
        self.consumed.load(Ordering::Relaxed)
    }

    /// 收到物理左 Alt 按下（钩子会原样放行）。仅在首次按下时清零 `consumed`，
    /// 长按触发的键盘自动重复（auto-repeat）保持 `consumed` 不变。
    pub fn on_alt_down(&self) {
        if !self.held.swap(true, Ordering::Relaxed) {
            self.consumed.store(false, Ordering::Relaxed);
        }
    }

    /// 收到物理左 Alt 抬起（钩子随后原样放行）。
    /// 返回 `true` 表示期间命中过映射键，应在放行 `Alt UP` 前发送一次 Mask Key 以抑制菜单栏激活。
    pub fn on_alt_up(&self) -> bool {
        let was_held = self.held.swap(false, Ordering::Relaxed);
        let was_consumed = self.consumed.swap(false, Ordering::Relaxed);
        was_held && was_consumed
    }

    /// 用系统实时 `GetAsyncKeyState(VK_LMENU)` 对账。
    /// 因为左 Alt 始终透传，系统逻辑态就是真实物理态：若在高权限窗口里松开了 Alt，
    /// 回到普通窗口的第一个按键就会立刻清掉残留状态，返回当前是否真正按着左 Alt。
    pub fn sync_alt_down(&self, system_alt_down: bool) -> bool {
        if !system_alt_down {
            self.held.store(false, Ordering::Relaxed);
            self.consumed.store(false, Ordering::Relaxed);
            false
        } else {
            self.held.load(Ordering::Relaxed) || system_alt_down
        }
    }

    /// 本次按住 Alt 期间命中了映射键。
    pub fn mark_consumed(&self) {
        self.held.store(true, Ordering::Relaxed);
        self.consumed.store(true, Ordering::Relaxed);
    }

    /// 停用映射或进入放行名单时清空内部标记（左 Alt 本身已透传给系统，无需额外补发）。
    pub fn reset(&self) {
        self.held.store(false, Ordering::Relaxed);
        self.consumed.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_alt_tap_does_not_mask_menu() {
        let s = LeftAltState::new();
        s.on_alt_down();
        assert!(!s.on_alt_up(), "单独按 Alt 不应发 Mask Key，保留菜单栏行为");
    }

    #[test]
    fn mapped_key_masks_menu_even_after_auto_repeat() {
        let s = LeftAltState::new();
        s.on_alt_down();
        s.mark_consumed();
        // 长按触发自动重复不应清掉 consumed
        s.on_alt_down();
        s.on_alt_down();
        assert!(s.is_consumed());
        assert!(s.on_alt_up(), "命中过映射键后松开 Alt 必须发 Mask Key");
        assert!(!s.is_held());
        assert!(!s.is_consumed());
    }

    #[test]
    fn sync_clears_stale_state_after_elevated_window() {
        let s = LeftAltState::new();
        s.on_alt_down();
        s.mark_consumed();
        // 在管理员权限游戏内松开了 Alt，系统实时状态为 false
        assert!(!s.sync_alt_down(false));
        assert!(!s.is_held());
        assert!(!s.is_consumed());
    }

    #[test]
    fn non_mapped_combo_does_not_mask_menu() {
        let s = LeftAltState::new();
        s.on_alt_down();
        assert!(s.sync_alt_down(true));
        // 未调用 mark_consumed（例如 Alt+Tab / Alt+左键）
        assert!(!s.on_alt_up());
    }
}
