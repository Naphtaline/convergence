//! Focus handling for the home-screen carousel (one row of tiles).

use crate::input::Dir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Carousel {
    pub len: usize,
    pub focus: usize,
}

impl Carousel {
    pub fn new(len: usize) -> Self {
        Carousel { len, focus: 0 }
    }

    /// Move focus; returns whether it changed. No wrap-around (TV convention).
    pub fn step(&mut self, dir: Dir) -> bool {
        let old = self.focus;
        match dir {
            Dir::Left => self.focus = self.focus.saturating_sub(1),
            Dir::Right if self.len > 0 => self.focus = (self.focus + 1).min(self.len - 1),
            _ => {}
        }
        old != self.focus
    }

    pub fn set(&mut self, i: usize) -> bool {
        let i = i.min(self.len.saturating_sub(1));
        let changed = i != self.focus;
        self.focus = i;
        changed
    }

    /// Horizontal scroll offset that keeps the focused tile fully visible,
    /// moving as little as possible from `current`.
    pub fn scroll_for(&self, tile_w: f32, gap: f32, viewport_w: f32, current: f32) -> f32 {
        if self.len == 0 {
            return 0.0;
        }
        let total = self.len as f32 * tile_w + (self.len as f32 - 1.0) * gap;
        let max = (total - viewport_w).max(0.0);
        let x = self.focus as f32 * (tile_w + gap);
        let mut s = current;
        if x < s {
            s = x;
        } else if x + tile_w > s + viewport_w {
            s = x + tile_w - viewport_w;
        }
        s.clamp(0.0, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_is_clamped() {
        let mut c = Carousel::new(3);
        assert!(!c.step(Dir::Left));
        assert!(c.step(Dir::Right));
        assert!(c.step(Dir::Right));
        assert!(!c.step(Dir::Right));
        assert!(!c.step(Dir::Up));
        assert_eq!(c.focus, 2);
        let mut empty = Carousel::new(0);
        assert!(!empty.step(Dir::Right));
    }

    #[test]
    fn scroll_keeps_focus_visible() {
        // 4 tiles of 266 + 24 gap fit exactly in 1136: never scroll.
        let mut c = Carousel::new(4);
        c.set(3);
        assert_eq!(c.scroll_for(266.0, 24.0, 1136.0, 0.0), 0.0);
        // 6 tiles: focusing the 6th scrolls by two tiles.
        let mut c = Carousel::new(6);
        c.set(5);
        let s = c.scroll_for(266.0, 24.0, 1136.0, 0.0);
        assert_eq!(s, 2.0 * 290.0);
        // Coming back to the first scrolls back to 0.
        c.set(0);
        assert_eq!(c.scroll_for(266.0, 24.0, 1136.0, s), 0.0);
        // A visible tile doesn't move the view.
        c.set(3);
        assert_eq!(c.scroll_for(266.0, 24.0, 1136.0, s), s);
    }
}
