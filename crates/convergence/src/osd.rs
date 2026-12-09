//! The volume slider shown by the volume keys: a small window of its own,
//! over everything (home screen and full-screen apps alike), for a moment.
//!
//! Drawn here, pixel by pixel (egui only draws in the launcher's window):
//! a speaker, the bar with its knob, the level in percent.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use eframe::egui::Color32;
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    ClipOrdering, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, ImageFormat, ImageOrder, Rectangle,
    StackMode, WindowClass,
};

use crate::ui::theme;

/// How long it stays after the last key.
const SHOWN: Duration = Duration::from_millis(1600);
/// Size and place, in the launcher's 1280×720 design units.
const W: f32 = 400.0;
const H: f32 = 64.0;
const TOP: f32 = 44.0;
const BAR: (f32, f32) = (78.0, 306.0);
const CARD: Color32 = Color32::from_rgb(0x10, 0x1c, 0x2c);

/// `(level in percent, muted)` to show. `None`: no X display.
pub fn spawn() -> Option<Sender<(u32, bool)>> {
    std::env::var_os("DISPLAY")?;
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("volume-osd".into())
        .spawn(move || {
            if let Err(e) = run(&rx) {
                eprintln!("convergence: volume slider unavailable: {e}");
            }
        })
        .ok()?;
    Some(tx)
}

struct Shown {
    window: u32,
    pixmap: u32,
    gc: u32,
    size: (u16, u16),
    until: Instant,
}

fn run(rx: &Receiver<(u32, bool)>) -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let s = conn.setup().roots[screen].clone();
    if s.root_depth < 24 || conn.setup().image_byte_order != ImageOrder::LSB_FIRST {
        return Err("needs a 24-bit TrueColor screen".into());
    }
    let font = crate::ui::fonts::bold_bytes().and_then(|b| FontVec::try_from_vec(b).ok());
    let mut shown: Option<Shown> = None;
    loop {
        let msg = match &shown {
            Some(sh) => rx.recv_timeout(sh.until.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let (level, muted) = match msg {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                if let Some(sh) = shown.take() {
                    conn.destroy_window(sh.window)?;
                    conn.free_pixmap(sh.pixmap)?;
                    conn.free_gc(sh.gc)?;
                    conn.flush()?;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let (sx, sy, sw, sh_) = crate::wmclose::screen_area().unwrap_or((0, 0, s.width_in_pixels as u32, s.height_in_pixels as u32));
        let k = sh_ as f32 / theme::DESIGN_H;
        let size = ((W * k).round() as u16, (H * k).round() as u16);
        if shown.as_ref().is_some_and(|sh| sh.size != size) {
            if let Some(old) = shown.take() {
                conn.destroy_window(old.window)?;
                conn.free_pixmap(old.pixmap)?;
                conn.free_gc(old.gc)?;
            }
        }
        if shown.is_none() {
            let (window, pixmap, gc) = (conn.generate_id()?, conn.generate_id()?, conn.generate_id()?);
            let x = sx + (sw as i32 - size.0 as i32) / 2;
            let y = sy + (TOP * k).round() as i32;
            let aux = CreateWindowAux::new().override_redirect(1).background_pixel(0);
            conn.create_window(s.root_depth, window, s.root, x as i16, y as i16, size.0, size.1, 0, WindowClass::INPUT_OUTPUT, s.root_visual, &aux)?;
            // Rounded ends: the window's shape is the capsule.
            let rects = capsule_rows(size.0, size.1);
            conn.shape_rectangles(shape::SO::SET, shape::SK::BOUNDING, ClipOrdering::UNSORTED, window, 0, 0, &rects)?;
            conn.create_pixmap(s.root_depth, pixmap, window, size.0, size.1)?;
            conn.create_gc(gc, pixmap, &CreateGCAux::new())?;
            conn.change_window_attributes(window, &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().background_pixmap(pixmap))?;
            conn.map_window(window)?;
            shown = Some(Shown { window, pixmap, gc, size, until: Instant::now() });
        }
        let Some(sh) = shown.as_mut() else { continue };
        let img = render(size.0 as usize, size.1 as usize, k, level, muted, font.as_ref());
        conn.put_image(ImageFormat::Z_PIXMAP, sh.pixmap, sh.gc, size.0, size.1, 0, 0, 0, s.root_depth, &img)?;
        conn.clear_area(false, sh.window, 0, 0, 0, 0)?;
        conn.configure_window(sh.window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        conn.flush()?;
        sh.until = Instant::now() + SHOWN;
    }
}

/// One rectangle per pixel row: a capsule `w`×`h`.
fn capsule_rows(w: u16, h: u16) -> Vec<Rectangle> {
    let r = h as f32 / 2.0;
    (0..h)
        .filter_map(|y| {
            let dy = (y as f32 + 0.5 - r).abs();
            let dx = (r * r - dy * dy).max(0.0).sqrt();
            let left = (r - dx).round().max(0.0) as i16;
            let width = (w as i16 - 2 * left).max(0) as u16;
            (width > 0).then_some(Rectangle { x: left, y: y as i16, width, height: 1 })
        })
        .collect()
}

/// The slider as BGRX pixels (X's 32-bit Z pixmap).
fn render(w: usize, h: usize, k: f32, level: u32, muted: bool, font: Option<&FontVec>) -> Vec<u8> {
    let mut c = Canvas { w, h, k, px: vec![rgb(theme::BG_BOTTOM); w * h] };
    let r = H / 2.0;
    // Card, with a thin border.
    c.fill(rgb(theme::LINE), |x, y| seg(x, y, (r, r), (W - r, r)) - r);
    c.fill(rgb(CARD), |x, y| seg(x, y, (r, r), (W - r, r)) - (r - 1.5));
    // Speaker: body and cone, then sound waves or a cross.
    let icon = if muted { rgb(theme::MUTED) } else { rgb(theme::TEXT) };
    c.polygon(icon, &[(23.0, 26.5), (31.0, 26.5), (31.0, 37.5), (23.0, 37.5)]);
    c.polygon(icon, &[(29.0, 26.5), (39.0, 18.5), (39.0, 45.5), (29.0, 37.5)]);
    if muted {
        c.fill(rgb(theme::ERROR), |x, y| seg(x, y, (47.0, 27.0), (57.0, 37.0)) - 1.4);
        c.fill(rgb(theme::ERROR), |x, y| seg(x, y, (47.0, 37.0), (57.0, 27.0)) - 1.4);
    } else {
        let waves = if level == 0 { 0 } else if level < 50 { 1 } else { 2 };
        for radius in [8.0, 14.0].into_iter().take(waves) {
            c.fill(icon, |x, y| {
                let (dx, dy) = (x - 40.0, y - 32.0);
                let ring = ((dx * dx + dy * dy).sqrt() - radius).abs() - 1.3;
                // Only the right-hand side, ±50°.
                let cone = dy.abs() - dx * 1.19;
                ring.max(cone)
            });
        }
    }
    // The bar: track, level, knob.
    let (x0, x1) = BAR;
    let at = x0 + (x1 - x0) * (level.min(100) as f32 / 100.0);
    let fill = if muted { rgb(theme::MUTED).map(|v| v * 0.45) } else { rgb(theme::FOCUS) };
    c.fill(rgb(theme::LINE), |x, y| seg(x, y, (x0, 32.0), (x1, 32.0)) - 3.5);
    c.fill(fill, |x, y| seg(x, y, (x0, 32.0), (at, 32.0)) - 3.5);
    c.fill(if muted { rgb(theme::MUTED) } else { rgb(theme::TEXT) }, |x, y| seg(x, y, (at, 32.0), (at, 32.0)) - 8.0);
    if let Some(font) = font {
        let color = if muted { rgb(theme::MUTED) } else { rgb(theme::TEXT) };
        c.text(font, &level.to_string(), 23.0, (W - 30.0, 40.5), color);
    }
    c.px.iter().flat_map(|p| [to8(p[2]), to8(p[1]), to8(p[0]), 255]).collect()
}

type Rgb = [f32; 3];

fn rgb(c: Color32) -> Rgb {
    [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0]
}

fn to8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Distance from `(x, y)` to the segment `a`–`b`.
fn seg(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py, bx, by) = (x - a.0, y - a.1, b.0 - a.0, b.1 - a.1);
    let len = bx * bx + by * by;
    let t = if len > 0.0 { ((px * bx + py * by) / len).clamp(0.0, 1.0) } else { 0.0 };
    ((px - bx * t).powi(2) + (py - by * t).powi(2)).sqrt()
}

struct Canvas {
    w: usize,
    h: usize,
    /// Pixels per design unit.
    k: f32,
    px: Vec<Rgb>,
}

impl Canvas {
    fn blend(&mut self, i: usize, color: Rgb, a: f32) {
        let p = &mut self.px[i];
        for c in 0..3 {
            p[c] += (color[c] - p[c]) * a;
        }
    }

    /// Fill where `dist` (in design units, negative inside) says, smoothed
    /// over a pixel.
    fn fill(&mut self, color: Rgb, dist: impl Fn(f32, f32) -> f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let (dx, dy) = ((x as f32 + 0.5) / self.k, (y as f32 + 0.5) / self.k);
                let a = (0.5 - dist(dx, dy) * self.k).clamp(0.0, 1.0);
                if a > 0.0 {
                    self.blend(y * self.w + x, color, a);
                }
            }
        }
    }

    /// A convex polygon (design units), 4×4 samples a pixel.
    fn polygon(&mut self, color: Rgb, pts: &[(f32, f32)]) {
        // Inside: on the same side of every edge (either winding).
        let inside = |x: f32, y: f32| {
            let sides = (0..pts.len()).map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0)
            });
            let (mut pos, mut neg) = (false, false);
            for side in sides {
                pos |= side > 0.0;
                neg |= side < 0.0;
            }
            !(pos && neg)
        };
        let (min_x, max_x) = pts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
        let (min_y, max_y) = pts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
        let k = self.k;
        let px = |v: f32| (v * k) as usize;
        for y in px(min_y)..(px(max_y) + 2).min(self.h) {
            for x in px(min_x)..(px(max_x) + 2).min(self.w) {
                let mut hits = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let fx = (x as f32 + (sx as f32 + 0.5) / 4.0) / self.k;
                        let fy = (y as f32 + (sy as f32 + 0.5) / 4.0) / self.k;
                        hits += inside(fx, fy) as u32;
                    }
                }
                if hits > 0 {
                    self.blend(y * self.w + x, color, hits as f32 / 16.0);
                }
            }
        }
    }

    /// `s` right-aligned on `right`, baseline `base` (design units).
    fn text(&mut self, font: &FontVec, s: &str, size: f32, (right, base): (f32, f32), color: Rgb) {
        let scaled = font.as_scaled(PxScale::from(size * self.k));
        let ids: Vec<_> = s.chars().map(|ch| scaled.glyph_id(ch)).collect();
        let width: f32 = ids.iter().map(|&id| scaled.h_advance(id)).sum();
        let mut x = right * self.k - width;
        for id in ids {
            let glyph = id.with_scale_and_position(scaled.scale(), ab_glyph::point(x, base * self.k));
            x += scaled.h_advance(id);
            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let b = outline.px_bounds();
            outline.draw(|gx, gy, a| {
                let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if (0..self.w as i32).contains(&px) && (0..self.h as i32).contains(&py) {
                    self.blend(py as usize * self.w + px as usize, color, a);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_is_round_at_the_ends_only() {
        let rows = capsule_rows(400, 64);
        assert_eq!(rows.len(), 64);
        let middle = rows[32];
        assert_eq!((middle.x, middle.width), (0, 400));
        assert!(rows[0].x > 20 && rows[0].width < 360, "top row is short: {:?}", rows[0]);
    }

    #[test]
    fn renders_every_pixel() {
        let img = render(600, 96, 1.5, 45, false, None);
        assert_eq!(img.len(), 600 * 96 * 4);
        // The bar's level is in the accent colour, the rest of the track isn't.
        let px = |x: usize, y: usize| &img[(y * 600 + x) * 4..(y * 600 + x) * 4 + 3];
        let focus = [theme::FOCUS.b(), theme::FOCUS.g(), theme::FOCUS.r()];
        assert_eq!(px((100.0 * 1.5) as usize, 48), focus);
        assert_ne!(px((290.0 * 1.5) as usize, 48), focus);
    }
}
