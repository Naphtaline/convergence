//! Line pictograms, transcribed from the mockup (coordinates are relative to
//! a tile's top-left corner in the 1280×720 design).

use std::f32::consts::TAU;

use convergence_core::apps::Icon;
use eframe::egui::{epaint::Mesh, Color32, Painter, Pos2, Rounding, Shape, Stroke};

use super::theme::Grid;

fn ellipse(g: &Grid, cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<Pos2> {
    (0..40)
        .map(|i| {
            let a = i as f32 / 40.0 * TAU;
            g.p(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}

pub fn draw(p: &Painter, g: &Grid, icon: Icon, color: Color32) {
    let st = Stroke::new(g.s(3.0), color);
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| g.p(x, y)).collect(), st));
    };
    let closed = |pts: &[(f32, f32)]| {
        p.add(Shape::closed_line(pts.iter().map(|&(x, y)| g.p(x, y)).collect(), st));
    };
    match icon {
        Icon::Film => {
            p.rect_stroke(g.r(27.0, 36.0, 47.0, 38.0), Rounding::same(g.s(5.0)), st);
            line(&[(27.0, 46.0), (74.0, 46.0)]);
            line(&[(27.0, 64.0), (74.0, 64.0)]);
            for x in [38.0, 62.0] {
                line(&[(x, 36.0), (x, 46.0)]);
                line(&[(x, 64.0), (x, 74.0)]);
            }
            closed(&[(43.0, 49.0), (55.0, 55.0), (43.0, 61.0)]);
        }
        Icon::Music => {
            line(&[(50.0, 59.0), (50.0, 36.0), (70.0, 31.0), (70.0, 54.0)]);
            line(&[(50.0, 42.0), (70.0, 37.0)]);
            p.add(Shape::closed_line(ellipse(g, 44.0, 61.0, 6.0, 4.0), st));
            p.add(Shape::closed_line(ellipse(g, 64.0, 56.0, 6.0, 4.0), st));
        }
        Icon::Play => {
            p.rect_stroke(g.r(27.0, 36.0, 48.0, 36.0), Rounding::same(g.s(8.0)), st);
            closed(&[(46.0, 45.0), (59.0, 54.0), (46.0, 63.0)]);
        }
        Icon::Globe => {
            p.circle_stroke(g.p(51.0, 54.0), g.s(21.0), st);
            p.add(Shape::closed_line(ellipse(g, 51.0, 54.0, 9.0, 21.0), st));
            line(&[(30.0, 54.0), (72.0, 54.0)]);
        }
        Icon::Tv => {
            p.rect_stroke(g.r(27.0, 36.0, 50.0, 32.0), Rounding::same(g.s(5.0)), st);
            line(&[(40.0, 76.0), (64.0, 76.0)]);
            line(&[(52.0, 68.0), (52.0, 76.0)]);
        }
        Icon::Gamepad => {
            p.rect_stroke(g.r(25.0, 41.0, 54.0, 28.0), Rounding::same(g.s(14.0)), st);
            line(&[(33.0, 55.0), (43.0, 55.0)]);
            line(&[(38.0, 50.0), (38.0, 60.0)]);
            p.circle_filled(g.p(62.0, 52.0), g.s(2.8), color);
            p.circle_filled(g.p(69.0, 58.0), g.s(2.8), color);
        }
        Icon::Folder => {
            closed(&[
                (27.0, 40.0),
                (44.0, 40.0),
                (50.0, 46.0),
                (77.0, 46.0),
                (77.0, 72.0),
                (27.0, 72.0),
            ]);
        }
        Icon::App => {
            for (x, y) in [(27.0, 34.0), (49.0, 34.0), (27.0, 56.0), (49.0, 56.0)] {
                p.rect_stroke(g.r(x, y, 18.0, 18.0), Rounding::same(g.s(5.0)), st);
            }
        }
        Icon::Settings => {
            // Gear: 8 teeth around a ring, hollow centre.
            let (cx, cy) = (51.0, 54.0);
            let pts: Vec<(f32, f32)> = (0..64)
                .map(|i| {
                    let a = i as f32 / 64.0 * TAU;
                    // Square-ish teeth: outer radius on 3/8 of each 1/8 turn.
                    let phase = (a / TAU * 8.0).fract();
                    let r = if (0.3..0.7).contains(&phase) { 21.0 } else { 16.5 };
                    (cx + r * a.cos(), cy + r * a.sin())
                })
                .collect();
            closed(&pts);
            p.circle_stroke(g.p(cx, cy), g.s(7.0), st);
        }
        Icon::YouTube | Icon::Spotify | Icon::Kodi | Icon::Crunchyroll | Icon::Steam => logo(p, g, icon),
    }
}

/// Drawn brand logos (preferred over a downloaded site icon).
pub fn is_logo(icon: Icon) -> bool {
    matches!(icon, Icon::YouTube | Icon::Spotify | Icon::Kodi | Icon::Crunchyroll | Icon::Steam)
}

/// Simplified service logos, filled, in each brand's own colours (the tile
/// accent is ignored). Same ~50×44 footprint as the pictograms above.
fn logo(p: &Painter, g: &Grid, icon: Icon) {
    let rgb = |r, gr, b| Color32::from_rgb(r, gr, b);
    let poly = |pts: &[(f32, f32)], fill: Color32| {
        p.add(Shape::convex_polygon(pts.iter().map(|&(x, y)| g.p(x, y)).collect(), fill, Stroke::NONE));
    };
    match icon {
        Icon::YouTube => {
            p.rect_filled(g.r(25.0, 38.0, 54.0, 38.0), Rounding::same(g.s(10.0)), rgb(0xff, 0x00, 0x00));
            poly(&[(46.0, 47.0), (61.0, 57.0), (46.0, 67.0)], Color32::WHITE);
        }
        Icon::Spotify => {
            p.circle_filled(g.p(52.0, 56.0), g.s(22.0), rgb(0x1e, 0xd7, 0x60));
            // Three sound waves, widest on top, bowing upwards.
            let ink = rgb(0x12, 0x12, 0x12);
            for (y, half, w) in [(50.0, 14.0, 4.2), (58.0, 12.0, 3.5), (65.5, 10.0, 2.8)] {
                let pts: Vec<_> = (0..=16)
                    .map(|i| {
                        let u = i as f32 / 16.0 * 2.0 - 1.0; // -1..1
                        // Right end a little lower than the left, like the logo.
                        g.p(52.0 + u * half, y - 5.0 * (1.0 - u * u) + 1.5 * u)
                    })
                    .collect();
                p.add(Shape::line(pts.clone(), Stroke::new(g.s(w), ink)));
                for end in [pts[0], pts[16]] {
                    p.circle_filled(end, g.s(w / 2.0), ink);
                }
            }
        }
        Icon::Kodi => {
            // Four diamonds arranged in a larger diamond.
            let blue = rgb(0x17, 0xb2, 0xe7);
            let (cx, cy, d, gap) = (52.0, 56.0, 10.0, 11.5);
            for (ox, oy) in [(0.0, -gap), (gap, 0.0), (0.0, gap), (-gap, 0.0)] {
                let (x, y) = (cx + ox, cy + oy);
                poly(&[(x, y - d), (x + d, y), (x, y + d), (x - d, y)], blue);
            }
        }
        Icon::Crunchyroll => {
            // Orange disc, white crescent, orange "eye" towards the top right.
            let orange = rgb(0xf4, 0x75, 0x21);
            p.circle_filled(g.p(52.0, 56.0), g.s(22.0), orange);
            p.circle_filled(g.p(55.0, 54.0), g.s(13.5), Color32::WHITE);
            p.circle_filled(g.p(59.5, 50.0), g.s(7.0), orange);
        }
        Icon::Steam => {
            // Disc shading from navy (bottom left) to blue (top right), with
            // the white mechanism: a big ring and its hub at the top right,
            // linked by an arm to a small ring, itself tied to the left edge.
            let (cx, cy, r) = (52.0, 56.0, 22.0);
            let (navy, blue) = (rgb(0x10, 0x1c, 0x34), rgb(0x16, 0x8e, 0xd4));
            let shade = |x: f32, y: f32| {
                let t = (((x - cx) - (y - cy)) / (2.0 * r) * 1.2 + 0.5).clamp(0.0, 1.0);
                lerp(navy, blue, t)
            };
            let mut mesh = Mesh::default();
            mesh.colored_vertex(g.p(cx, cy), shade(cx, cy));
            const N: u32 = 64;
            for i in 0..N {
                let a = i as f32 / N as f32 * TAU;
                let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
                mesh.colored_vertex(g.p(x, y), shade(x, y));
                mesh.add_triangle(0, 1 + i, 1 + (i + 1) % N);
            }
            p.add(Shape::mesh(mesh));
            let white = Color32::WHITE;
            let (bx, by, sx, sy) = (cx + 7.0, cy - 6.0, cx - 9.0, cy + 8.5);
            let arm = |from: (f32, f32), to: (f32, f32), w: f32| {
                p.add(Shape::line_segment([g.p(from.0, from.1), g.p(to.0, to.1)], Stroke::new(g.s(w), white)));
            };
            arm((cx - 19.0, cy + 3.5), (sx, sy), 5.5);
            arm((sx, sy), (bx - 4.0, by + 4.0), 6.0);
            p.circle_filled(g.p(bx, by), g.s(9.0), white);
            p.circle_filled(g.p(bx, by), g.s(6.2), shade(bx, by));
            p.circle_filled(g.p(bx, by), g.s(4.0), white);
            p.circle_filled(g.p(sx, sy), g.s(5.5), white);
            p.circle_filled(g.p(sx, sy), g.s(2.8), shade(sx, sy));
        }
        _ => {}
    }
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}
