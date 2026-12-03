//! Focus handling for the home-screen tiles: one horizontal row, or a grid
//! scrolling vertically.

use crate::input::Dir;

/// How the home screen lays out its tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// One row, scrolling horizontally.
    #[default]
    Row,
    /// [`GRID_COLUMNS`] tiles wide, scrolling vertically.
    Grid,
}

pub const GRID_COLUMNS: usize = 4;

impl Layout {
    pub fn parse(s: &str) -> Option<Layout> {
        match s.trim().to_ascii_lowercase().as_str() {
            "row" | "ligne" | "horizontal" => Some(Layout::Row),
            "grid" | "grille" | "vertical" => Some(Layout::Grid),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Layout::Row => "row",
            Layout::Grid => "grid",
        }
    }

    pub fn columns(self) -> Option<usize> {
        match self {
            Layout::Row => None,
            Layout::Grid => Some(GRID_COLUMNS),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Carousel {
    pub len: usize,
    pub focus: usize,
    /// `None`: a single row. `Some(n)`: a grid `n` tiles wide.
    pub columns: Option<usize>,
}

impl Carousel {
    pub fn new(len: usize) -> Self {
        Carousel { len, focus: 0, columns: None }
    }

    pub fn with_layout(mut self, layout: Layout) -> Self {
        self.columns = layout.columns();
        self
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.columns = layout.columns();
    }

    /// (row, column) of tile `i`.
    pub fn cell(&self, i: usize) -> (usize, usize) {
        match self.columns {
            Some(c) if c > 0 => (i / c, i % c),
            _ => (0, i),
        }
    }

    /// Move focus; returns whether it changed. No wrap-around (TV convention):
    /// in a grid, left/right stay on the row and down stops at the last row.
    pub fn step(&mut self, dir: Dir) -> bool {
        let old = self.focus;
        if self.len == 0 {
            return false;
        }
        let last = self.len - 1;
        match (self.columns, dir) {
            (None, Dir::Left) => self.focus = self.focus.saturating_sub(1),
            (None, Dir::Right) => self.focus = (self.focus + 1).min(last),
            (None, _) => {}
            (Some(c), Dir::Left) if self.focus % c > 0 => self.focus -= 1,
            (Some(c), Dir::Right) if self.focus % c + 1 < c && self.focus < last => self.focus += 1,
            (Some(c), Dir::Up) if self.focus >= c => self.focus -= c,
            // Down from a row above a shorter last row lands on its last tile.
            (Some(c), Dir::Down) if self.focus / c < last / c => self.focus = (self.focus + c).min(last),
            (Some(_), _) => {}
        }
        old != self.focus
    }

    /// Vertical scroll offset (grid) keeping the focused row fully visible.
    /// `top`: height of the content above the first row (welcome title),
    /// which scrolls with the tiles and comes back into view on the first row.
    pub fn grid_scroll_for(&self, top: f32, tile_h: f32, gap: f32, viewport_h: f32, current: f32) -> f32 {
        let Some(c) = self.columns.filter(|&c| c > 0) else { return 0.0 };
        if self.len == 0 {
            return 0.0;
        }
        let rows = (self.len + c - 1) / c;
        let total = top + rows as f32 * tile_h + (rows as f32 - 1.0) * gap;
        let max = (total - viewport_h).max(0.0);
        let row = self.focus / c;
        if row == 0 {
            return 0.0;
        }
        let y = top + row as f32 * (tile_h + gap);
        let mut s = current;
        if y < s {
            s = y;
        } else if y + tile_h > s + viewport_h {
            s = y + tile_h - viewport_h;
        }
        s.clamp(0.0, max)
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
    fn grid_navigation() {
        // 0 1 2 3
        // 4 5 6 7
        // 8 9
        let mut c = Carousel::new(10).with_layout(Layout::Grid);
        assert_eq!(c.cell(9), (2, 1));
        assert!(!c.step(Dir::Up));
        assert!(!c.step(Dir::Left));
        c.set(3);
        assert!(!c.step(Dir::Right), "no wrap to the next row");
        assert!(c.step(Dir::Down));
        assert_eq!(c.focus, 7);
        assert!(c.step(Dir::Down));
        assert_eq!(c.focus, 9, "shorter last row: lands on its last tile");
        assert!(!c.step(Dir::Down));
        assert!(!c.step(Dir::Right), "nothing right of the last tile");
        assert!(c.step(Dir::Up));
        assert_eq!(c.focus, 5);
        c.set_layout(Layout::Row);
        assert!(!c.step(Dir::Up));
        assert!(c.step(Dir::Right));
        assert_eq!(c.focus, 6);
        assert_eq!(Layout::parse("Grille"), Some(Layout::Grid));
        assert_eq!(Layout::parse(Layout::Row.as_str()), Some(Layout::Row));
    }

    #[test]
    fn grid_scroll_keeps_focused_row_visible() {
        // Rows of 220 + 24 gap, viewport fits 2 rows (464).
        let mut c = Carousel::new(10).with_layout(Layout::Grid);
        c.set(9); // row 2
        let s = c.grid_scroll_for(0.0, 220.0, 24.0, 464.0, 0.0);
        assert_eq!(s, 244.0);
        c.set(5); // row 1: still visible
        assert_eq!(c.grid_scroll_for(0.0, 220.0, 24.0, 464.0, s), s);
        c.set(0);
        assert_eq!(c.grid_scroll_for(0.0, 220.0, 24.0, 464.0, s), 0.0);
        assert_eq!(Carousel::new(5).grid_scroll_for(0.0, 220.0, 24.0, 464.0, 9.0), 0.0, "row layout");
    }

    #[test]
    fn grid_scroll_with_title_above() {
        // 158 of title above the rows: row 1 pushes the title out of view.
        let mut c = Carousel::new(6).with_layout(Layout::Grid);
        c.set(5); // row 1
        assert_eq!(c.grid_scroll_for(158.0, 220.0, 24.0, 464.0, 0.0), 158.0);
        c.set(1); // back on row 0: scroll to the very top, title included
        assert_eq!(c.grid_scroll_for(158.0, 220.0, 24.0, 464.0, 158.0), 0.0);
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
