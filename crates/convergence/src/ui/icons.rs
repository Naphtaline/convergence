//! Line pictograms, transcribed from the mockup (coordinates are relative to
//! a tile's top-left corner in the 1280×720 design).

use std::f32::consts::TAU;

use convergence_core::apps::Icon;
use eframe::egui::{Color32, Painter, Pos2, Rounding, Shape, Stroke};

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
    }
}
