//! Colours from `maquette-smart-tv.svg` and the 1280×720 design grid.

use convergence_core::apps::Accent;
use eframe::egui::{vec2, Color32, Pos2, Rect};

pub const DESIGN_W: f32 = 1280.0;
pub const DESIGN_H: f32 = 720.0;

pub const BG_TOP: Color32 = Color32::from_rgb(0x14, 0x26, 0x3b);
pub const BG_BOTTOM: Color32 = Color32::from_rgb(0x08, 0x0d, 0x19);
pub const TEXT: Color32 = Color32::from_rgb(0xf4, 0xf8, 0xff);
pub const MUTED: Color32 = Color32::from_rgb(0xc1, 0xd0, 0xe0);
pub const LINE: Color32 = Color32::from_rgb(0x34, 0x46, 0x5b);
pub const FOCUS: Color32 = Color32::from_rgb(0x7a, 0xeb, 0xd7);
pub const FOCUS_FILL: Color32 = Color32::from_rgb(0x1f, 0x48, 0x5f);
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0xa6, 0xb2);
/// "Update available" dot (tile, menu, extension row).
pub const UPDATE: Color32 = Color32::from_rgb(0xff, 0xb8, 0x4d);

pub struct ButtonColors {
    pub fill: Color32,
    pub stroke: Color32,
    pub text: Color32,
}

pub const BTN_A: ButtonColors = ButtonColors {
    fill: Color32::from_rgb(0x18, 0x3d, 0x35),
    stroke: FOCUS,
    text: Color32::from_rgb(0xa7, 0xf7, 0xe8),
};
pub const BTN_B: ButtonColors = ButtonColors {
    fill: Color32::from_rgb(0x3a, 0x28, 0x38),
    stroke: Color32::from_rgb(0xff, 0xa6, 0xb2),
    text: Color32::from_rgb(0xff, 0xc3, 0xcc),
};

pub struct TilePalette {
    pub fill: Color32,
    pub stroke: Color32,
    pub icon: Color32,
}

pub fn tile_palette(a: Accent) -> TilePalette {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    match a {
        Accent::Cyan => TilePalette { fill: c(0x12, 0x2e, 0x3a), stroke: c(0x35, 0x58, 0x68), icon: c(0xa2, 0xf4, 0xec) },
        Accent::Green => TilePalette { fill: c(0x13, 0x2c, 0x29), stroke: c(0x3c, 0x59, 0x53), icon: c(0x8d, 0xf0, 0xad) },
        Accent::Rose => TilePalette { fill: c(0x35, 0x22, 0x2e), stroke: c(0x65, 0x42, 0x53), icon: c(0xff, 0xa6, 0xb2) },
        Accent::Indigo => TilePalette { fill: c(0x24, 0x28, 0x42), stroke: c(0x4d, 0x54, 0x74), icon: c(0xb9, 0xc8, 0xff) },
        Accent::Amber => TilePalette { fill: c(0x33, 0x29, 0x1a), stroke: c(0x6a, 0x54, 0x34), icon: c(0xff, 0xd0, 0x8a) },
        Accent::Violet => TilePalette { fill: c(0x2e, 0x23, 0x40), stroke: c(0x5b, 0x48, 0x78), icon: c(0xd7, 0xb4, 0xff) },
        // Same recipe as the named ones: a dark, muted fill of the hue, a
        // mid stroke, a light pastel for the pictogram.
        Accent::Rgb(r, g, b) => {
            let (h, s, _) = to_hsl(r, g, b);
            TilePalette {
                fill: from_hsl(h, s.min(0.38), 0.16),
                stroke: from_hsl(h, s.min(0.28), 0.33),
                icon: from_hsl(h, s.min(0.9), 0.80),
            }
        }
    }
}

fn to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } * 60.0;
    (h, s.min(1.0), l)
}

fn from_hsl(h: f32, s: f32, l: f32) -> Color32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let u = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(u(r), u(g), u(b))
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}

/// Maps the 1280×720 design onto the real screen (letterboxed, centred).
#[derive(Clone, Copy)]
pub struct Grid {
    pub origin: Pos2,
    pub k: f32,
}

impl Grid {
    pub fn fit(screen: Rect) -> Grid {
        let k = (screen.width() / DESIGN_W).min(screen.height() / DESIGN_H);
        let size = vec2(DESIGN_W, DESIGN_H) * k;
        Grid { origin: screen.center() - size / 2.0, k }
    }
    pub fn p(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.k
    }
    pub fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.p(x, y), vec2(w, h) * self.k)
    }
    pub fn s(&self, v: f32) -> f32 {
        v * self.k
    }
}

/// Grid for drawing inside a tile whose top-left is `origin`, at scale `k`.
pub fn local(origin: Pos2, k: f32) -> Grid {
    Grid { origin, k }
}
