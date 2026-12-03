//! The home screen ("Accueil").

mod fonts;
mod icons;
mod theme;

use std::f32::consts::TAU;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use convergence_core::apps::{AppEntry, ControllerMode};
use convergence_core::clock;
use convergence_core::input::{Dir, Mode, UiAction};
use convergence_core::ipc::Command;
use convergence_core::launch::{self, BrowserSettings};
use convergence_core::nav::Carousel;
use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align2, Color32, CursorIcon, FontFamily, FontId, Key, Painter,
    Pos2, Rect, Rounding, Sense, Shape, Stroke, TextFormat, ViewportCommand,
};

use crate::state::{Shared, UiEvent};
use theme::Grid;

pub use fonts::install as install_fonts;

const TILE_W: f32 = 266.0;
const TILE_H: f32 = 220.0;
const TILE_GAP: f32 = 24.0;
const ROW_X: f32 = 72.0;
const ROW_Y: f32 = 286.0;
const ROW_W: f32 = 1136.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Pad,
    Keyboard,
    Mouse,
}

struct Toast {
    text: String,
    error: bool,
    until: Instant,
}

pub struct Labels {
    pub room: String,
    pub title: String,
    pub subtitle: String,
    pub controller_label: Option<String>,
}

pub struct LauncherApp {
    labels: Labels,
    apps: Vec<AppEntry>,
    browser: Option<BrowserSettings>,
    shared: Arc<Shared>,
    rx: Receiver<UiEvent>,
    carousel: Carousel,
    scroll: f32,
    running: Option<usize>,
    launched_at: Option<Instant>,
    toast: Option<Toast>,
    pending_warnings: Vec<String>,
    input: InputKind,
    pad_name: Option<String>,
    bridge_error: Option<String>,
}

impl LauncherApp {
    pub fn new(
        labels: Labels,
        apps: Vec<AppEntry>,
        browser: Option<BrowserSettings>,
        shared: Arc<Shared>,
        rx: Receiver<UiEvent>,
        warnings: Vec<String>,
    ) -> Self {
        let carousel = Carousel::new(apps.len());
        LauncherApp {
            labels,
            apps,
            browser,
            shared,
            rx,
            carousel,
            scroll: 0.0,
            running: None,
            launched_at: None,
            toast: None,
            pending_warnings: warnings,
            input: InputKind::Keyboard,
            pad_name: None,
            bridge_error: None,
        }
    }

    fn notify(&mut self, text: impl Into<String>, error: bool) {
        let secs = if error { 7 } else { 4 };
        self.toast = Some(Toast { text: text.into(), error, until: Instant::now() + Duration::from_secs(secs) });
    }

    // ── actions ─────────────────────────────────────────────────────────

    fn action(&mut self, ctx: &egui::Context, a: UiAction) {
        match a {
            UiAction::Move(d) => {
                if self.running.is_none() {
                    self.carousel.step(d);
                }
            }
            UiAction::Activate => match self.running {
                // The launcher is visible while an app runs: A closes the app.
                Some(_) => self.home(ctx),
                None => self.launch(ctx, self.carousel.focus),
            },
            UiAction::Back => {
                if self.running.is_some() {
                    self.home(ctx);
                } else {
                    self.carousel.set(0);
                }
            }
        }
    }

    fn launch(&mut self, ctx: &egui::Context, index: usize) {
        let Some(app) = self.apps.get(index) else { return };
        let spec = match launch::build(app, self.browser.as_ref()) {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("Impossible de lancer {} : {e}", app.name);
                self.notify(msg, true);
                return;
            }
        };
        let name = app.name.clone();
        let mode = match app.controller {
            ControllerMode::Keyboard => Mode::Keyboard { back: app.back },
            ControllerMode::Passthrough => Mode::Passthrough,
        };
        let result = self.shared.supervisor.lock().unwrap().launch(index, &name, &spec);
        match result {
            Ok(()) => {
                self.carousel.set(index);
                self.running = Some(index);
                self.launched_at = Some(Instant::now());
                self.shared.set_mode(mode);
            }
            Err(e) => {
                let msg = if e.kind() == std::io::ErrorKind::NotFound {
                    format!("Impossible de lancer {name} : « {} » est introuvable", spec.program)
                } else {
                    format!("Impossible de lancer {name} : {e}")
                };
                self.notify(msg, true);
            }
        }
        ctx.request_repaint();
    }

    /// Close the foreground app and come back.
    fn home(&mut self, ctx: &egui::Context) {
        self.shared.go_home();
        self.returned(ctx);
    }

    fn returned(&mut self, ctx: &egui::Context) {
        self.running = None;
        self.launched_at = None;
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    // ── per-frame input ─────────────────────────────────────────────────

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::Action(a) => {
                    self.input = InputKind::Pad;
                    self.action(ctx, a);
                }
                UiEvent::Home => {
                    self.input = InputKind::Pad;
                    if self.running.is_some() {
                        self.returned(ctx);
                    } else {
                        self.carousel.set(0);
                    }
                }
                UiEvent::Ipc(cmd) => match cmd {
                    Command::Show => {
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    Command::Home => self.returned(ctx),
                    Command::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
                    Command::Launch(id) => match self.apps.iter().position(|a| a.id == id) {
                        Some(i) => self.launch(ctx, i),
                        None => self.notify(format!("Appli inconnue : {id}"), true),
                    },
                },
                UiEvent::PadConnected(name) => {
                    self.notify(format!("Manette connectée : {name}"), false);
                    self.pad_name = Some(name);
                }
                UiEvent::PadDisconnected => {
                    self.pad_name = None;
                    self.notify("Manette déconnectée", false);
                }
                UiEvent::BridgeUnavailable(e) => {
                    self.notify(
                        format!("La manette ne peut pas piloter cette appli ({e}). Voir README : règle udev uinput."),
                        true,
                    );
                    self.bridge_error = Some(e);
                }
            }
        }
    }

    fn poll_app(&mut self, ctx: &egui::Context) {
        // try_lock: the gamepad thread may be busy stopping the app.
        let report = match self.shared.supervisor.try_lock() {
            Ok(mut s) => s.poll(),
            Err(_) => None,
        };
        if let Some(r) = report {
            self.shared.set_mode(Mode::Launcher);
            if !r.requested && r.ran_for < Duration::from_secs(4) && r.code.unwrap_or(0) != 0 {
                self.notify(format!("{} s'est arrêté (code {})", r.name, r.code.unwrap_or(-1)), true);
            }
            self.returned(ctx);
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        let (actions, quit, moved) = ctx.input(|i| {
            let mut a = Vec::new();
            let map = [
                (Key::ArrowLeft, UiAction::Move(Dir::Left)),
                (Key::ArrowRight, UiAction::Move(Dir::Right)),
                (Key::ArrowUp, UiAction::Move(Dir::Up)),
                (Key::ArrowDown, UiAction::Move(Dir::Down)),
                (Key::Enter, UiAction::Activate),
                (Key::Space, UiAction::Activate),
                (Key::Escape, UiAction::Back),
                (Key::Backspace, UiAction::Back),
            ];
            for (k, act) in map {
                if i.key_pressed(k) {
                    a.push(act);
                }
            }
            let quit = i.modifiers.ctrl && i.key_pressed(Key::Q);
            (a, quit, i.pointer.delta() != egui::Vec2::ZERO)
        });
        if quit {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if !actions.is_empty() {
            self.input = InputKind::Keyboard;
        }
        for a in actions {
            self.action(ctx, a);
        }
        if moved {
            self.input = InputKind::Mouse;
        }
    }

    // ── drawing ─────────────────────────────────────────────────────────

    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let screen = ctx.screen_rect();
        let painter = ui.painter().clone();
        let g = Grid::fit(screen);

        background(&painter, screen);
        self.header(&painter, &g);

        let target = self.carousel.scroll_for(TILE_W, TILE_GAP, ROW_W, self.scroll);
        self.scroll = target;
        let scroll = ctx.animate_value_with_time(egui::Id::new("carousel-scroll"), target, 0.22);

        if self.apps.is_empty() {
            text(&painter, g.p(ROW_X, ROW_Y + 60.0), "Aucune appli configurée.", g.s(29.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
            let hint = format!("Ajoute des blocs [[app]] dans {}", convergence_core::paths::config_file().display());
            text(&painter, g.p(ROW_X, ROW_Y + 100.0), &hint, g.s(20.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        }

        // Tiles may slide in from the screen edges, so clip to the screen, not the row.
        let mut clicked = None;
        for i in 0..self.apps.len() {
            let x = ROW_X + i as f32 * (TILE_W + TILE_GAP) - scroll;
            let rect = g.r(x, ROW_Y, TILE_W, TILE_H);
            if rect.max.x < screen.min.x - 50.0 || rect.min.x > screen.max.x + 50.0 {
                continue;
            }
            let resp = ui.interact(rect, egui::Id::new(("tile", i)), Sense::click());
            if self.input == InputKind::Mouse && resp.hovered() && self.running.is_none() {
                self.carousel.set(i);
            }
            if resp.clicked() {
                clicked = Some(i);
            }
            let focused = i == self.carousel.focus;
            let t = ctx.animate_bool_with_time(egui::Id::new(("focus", i)), focused, 0.14);
            self.tile(&painter, &self.apps[i], rect, t, self.running == Some(i));
        }
        if let Some(i) = clicked {
            self.input = InputKind::Mouse;
            if self.running.is_none() {
                self.launch(&ctx, i);
            }
        }

        self.footer(&painter, &g);
        self.draw_toast(&painter, &g);
        if let Some(i) = self.running {
            if self.overlay(ui, &painter, &g, screen, i) {
                self.input = InputKind::Mouse;
                self.home(&ctx);
            }
        }

        let cursor = if self.input == InputKind::Mouse { CursorIcon::Default } else { CursorIcon::None };
        ctx.output_mut(|o| o.cursor_icon = cursor);
    }

    fn header(&self, p: &Painter, g: &Grid) {
        p.circle_filled(g.p(77.0, 67.0), g.s(5.0), theme::FOCUS);
        text(p, g.p(93.0, 74.0), &self.labels.room, g.s(19.0), true, theme::TEXT, Align2::LEFT_BOTTOM, g.s(4.0));
        let now = clock::now();
        text(p, g.p(1208.0, 76.0), &now.hhmm(), g.s(25.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
        text(p, g.p(1208.0 - 90.0, 74.0), &now.french_date(), g.s(18.0), false, theme::MUTED.gamma_multiply(0.7), Align2::RIGHT_BOTTOM, 0.0);
        p.line_segment([g.p(72.0, 104.0), g.p(1208.0, 104.0)], Stroke::new(g.s(1.0), theme::LINE));
        text(p, g.p(72.0, 194.0), &self.labels.title, g.s(56.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        text(p, g.p(74.0, 238.0), &self.labels.subtitle, g.s(24.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
    }

    fn tile(&self, p: &Painter, app: &AppEntry, rect: Rect, t: f32, running: bool) {
        let pal = theme::tile_palette(app.accent);
        // Focused tiles grow slightly and glow, TV-style.
        let rect = Rect::from_center_size(rect.center(), rect.size() * (1.0 + 0.035 * t));
        let k = rect.width() / TILE_W;
        let radius = Rounding::same(24.0 * k);
        if t > 0.01 {
            for (grow, alpha) in [(14.0, 0.05), (8.0, 0.08), (3.0, 0.12)] {
                p.rect_filled(rect.expand(grow * k), Rounding::same((24.0 + grow) * k), theme::FOCUS.gamma_multiply(alpha * t));
            }
        }
        let fill = theme::lerp(pal.fill, theme::FOCUS_FILL, t);
        let stroke = Stroke::new(k * (1.0 + 3.0 * t), theme::lerp(pal.stroke, theme::FOCUS, t));
        p.rect(rect, radius, fill, stroke);

        let local = theme::local(rect.min, k);
        icons::draw(p, &local, app.icon, pal.icon);
        text(p, local.p(27.0, 131.0), &app.name, local.s(29.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        text(p, local.p(28.0, 168.0), &app.subtitle, local.s(18.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        if running {
            p.circle_filled(local.p(TILE_W - 32.0, 42.0), local.s(6.0), pal.icon);
            text(p, local.p(TILE_W - 46.0, 48.0), "En cours", local.s(16.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
        }
    }

    fn footer(&self, p: &Painter, g: &Grid) {
        p.line_segment([g.p(72.0, 602.0), g.p(1208.0, 602.0)], Stroke::new(g.s(1.0), theme::LINE));
        let (open, back) = if self.running.is_some() { ("Fermer l'appli", "Fermer l'appli") } else { ("Ouvrir", "Retour") };
        let right = match self.input {
            InputKind::Pad => {
                let x = glyph_button(p, g, 91.0, "A", &theme::BTN_A);
                let end = text(p, g.p(x + 14.0, 656.0), open, g.s(22.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
                let bx = (end.max.x - g.origin.x) / g.k + 48.0;
                let x2 = glyph_button(p, g, bx + 18.0, "B", &theme::BTN_B);
                text(p, g.p(x2 + 14.0, 656.0), back, g.s(22.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
                self.pad_name
                    .clone()
                    .or_else(|| self.labels.controller_label.clone())
                    .unwrap_or_else(|| "Manette".into())
            }
            InputKind::Keyboard | InputKind::Mouse => {
                let end = keycap(p, g, 72.0, "Entrée");
                let e2 = text(p, g.p(end + 12.0, 656.0), open, g.s(22.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
                let bx = (e2.max.x - g.origin.x) / g.k + 40.0;
                let end2 = keycap(p, g, bx, "Échap");
                text(p, g.p(end2 + 12.0, 656.0), back, g.s(22.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
                match &self.pad_name {
                    Some(n) => format!("Clavier · pavé tactile · {n}"),
                    None => "Clavier · pavé tactile".into(),
                }
            }
        };
        text(p, g.p(1208.0, 656.0), &right, g.s(22.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
    }

    fn draw_toast(&mut self, p: &Painter, g: &Grid) {
        if let Some(w) = (!self.pending_warnings.is_empty()).then(|| self.pending_warnings.remove(0)) {
            self.notify(w, true);
        }
        let Some(toast) = &self.toast else { return };
        if Instant::now() > toast.until {
            self.toast = None;
            return;
        }
        let font = FontId::proportional(g.s(20.0));
        let galley = p.layout(toast.text.clone(), font, theme::TEXT, g.s(1000.0));
        let size = galley.size() + vec2(g.s(48.0), g.s(24.0));
        let rect = Rect::from_center_size(g.p(640.0, 558.0), size);
        let (fill, stroke) = if toast.error {
            (Color32::from_rgb(0x3a, 0x22, 0x2c), theme::ERROR)
        } else {
            (Color32::from_rgb(0x16, 0x2f, 0x3a), theme::FOCUS)
        };
        p.rect(rect, Rounding::same(size.y / 2.0), fill, Stroke::new(g.s(1.5), stroke));
        p.galley(rect.center() - galley.size() / 2.0, galley, theme::TEXT);
    }

    fn overlay(&self, ui: &egui::Ui, p: &Painter, g: &Grid, screen: Rect, index: usize) -> bool {
        let app = &self.apps[index];
        p.rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha(190));
        let card = g.r(300.0, 196.0, 680.0, 300.0);
        p.rect(card, Rounding::same(g.s(28.0)), Color32::from_rgb(0x10, 0x1c, 0x2c), Stroke::new(g.s(1.0), theme::LINE));
        let pal = theme::tile_palette(app.accent);
        icons::draw(p, &theme::local(card.min + vec2(g.s(10.0), g.s(10.0)), g.k), app.icon, pal.icon);

        let starting = self.launched_at.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false);
        let title = if starting { format!("Lancement de {}…", app.name) } else { format!("{} est ouvert", app.name) };
        let c = |x: f32, y: f32| pos2(card.min.x + g.s(x), card.min.y + g.s(y));
        text(p, c(110.0, 78.0), &title, g.s(34.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        if starting {
            let t = ui.input(|i| i.time) as f32;
            spinner(p, c(620.0, 64.0), g.s(16.0), t, theme::FOCUS);
            ui.ctx().request_repaint();
        }
        let detail = match app.controller {
            ControllerMode::Keyboard if self.bridge_error.is_none() => "La manette pilote l'appli : stick droit = souris, RT = clic.",
            ControllerMode::Keyboard => "Pilotage manette indisponible : utilise clavier et pavé tactile.",
            ControllerMode::Passthrough => "L'appli gère elle-même la manette.",
        };
        text(p, c(110.0, 118.0), detail, g.s(20.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        text(p, c(110.0, 168.0), "Revenir à l'accueil :", g.s(20.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        text(p, c(110.0, 198.0), "bouton Guide · ou maintenir Back puis Start · ou `convergence home`", g.s(19.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);

        // "A  Fermer l'appli et revenir" — also clickable.
        let center = c(128.0, 254.0);
        p.circle(center, g.s(18.0), theme::BTN_A.fill, Stroke::new(g.s(1.0), theme::BTN_A.stroke));
        text(p, center + vec2(0.0, g.s(7.0)), "A", g.s(20.0), true, theme::BTN_A.text, Align2::CENTER_BOTTOM, 0.0);
        let label = text(p, c(160.0, 262.0), "Fermer l'appli et revenir", g.s(22.0), false, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        let hit = Rect::from_min_max(center - vec2(g.s(24.0), g.s(24.0)), label.max + vec2(g.s(12.0), g.s(8.0)));
        ui.interact(hit, egui::Id::new("overlay-close"), Sense::click()).clicked()
    }
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
        self.poll_app(ctx);
        self.keyboard(ctx);
        egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| self.draw(ui));
        // Repaint for the clock / toast / app polling; otherwise egui sleeps.
        let next = if self.running.is_some() { 400 } else if self.toast.is_some() { 250 } else { 1000 };
        ctx.request_repaint_after(Duration::from_millis(next));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = theme::BG_BOTTOM;
        [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shared.go_home();
        let _ = std::fs::remove_file(convergence_core::paths::socket_path());
    }
}

// ── drawing helpers ─────────────────────────────────────────────────────

fn background(p: &Painter, screen: Rect) {
    // Diagonal gradient (#14263b → #080d19) as a 4-vertex mesh.
    let mid = theme::lerp(theme::BG_TOP, theme::BG_BOTTOM, 0.5);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(screen.left_top(), theme::BG_TOP);
    mesh.colored_vertex(screen.right_top(), mid);
    mesh.colored_vertex(screen.right_bottom(), theme::BG_BOTTOM);
    mesh.colored_vertex(screen.left_bottom(), mid);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(Shape::mesh(mesh));
}

/// Draw text with its *baseline* at `pos.y` (like SVG). Returns its rect.
#[allow(clippy::too_many_arguments)]
fn text(p: &Painter, pos: Pos2, s: &str, size: f32, bold: bool, color: Color32, align: Align2, spacing: f32) -> Rect {
    let family = if bold { FontFamily::Name(fonts::BOLD.into()) } else { FontFamily::Proportional };
    let mut job = LayoutJob::default();
    job.append(
        s,
        0.0,
        TextFormat { font_id: FontId::new(size, family), color, extra_letter_spacing: spacing, ..Default::default() },
    );
    let galley = p.layout_job(job);
    let w = galley.size().x;
    let x = match align.x() {
        egui::Align::Min => pos.x,
        egui::Align::Center => pos.x - w / 2.0,
        egui::Align::Max => pos.x - w,
    };
    // Approximate ascent so that `pos.y` lands on the baseline.
    let top = pos.y - size * 0.95;
    let rect = Rect::from_min_size(pos2(x, top), galley.size());
    p.galley(rect.min, galley, color);
    rect
}

/// Round controller button glyph centred at design x on the footer row.
/// Returns the design x where its label should start.
fn glyph_button(p: &Painter, g: &Grid, cx: f32, label: &str, c: &theme::ButtonColors) -> f32 {
    p.circle(g.p(cx, 648.0), g.s(18.0), c.fill, Stroke::new(g.s(1.0), c.stroke));
    text(p, g.p(cx, 655.0), label, g.s(20.0), true, c.text, Align2::CENTER_BOTTOM, 0.0);
    cx + 18.0
}

/// Keyboard keycap on the footer row starting at design x. Returns its right edge (design x).
fn keycap(p: &Painter, g: &Grid, x: f32, label: &str) -> f32 {
    let galley = p.layout_no_wrap(label.to_string(), FontId::new(g.s(17.0), FontFamily::Name(fonts::BOLD.into())), theme::BTN_A.text);
    let w = galley.size().x / g.k + 24.0;
    let rect = g.r(x, 632.0, w, 32.0);
    p.rect(rect, Rounding::same(g.s(8.0)), theme::BTN_A.fill, Stroke::new(g.s(1.0), theme::BTN_A.stroke));
    p.galley(rect.center() - galley.size() / 2.0, galley, theme::BTN_A.text);
    x + w
}

fn spinner(p: &Painter, center: Pos2, r: f32, t: f32, color: Color32) {
    let start = t * 4.0;
    let pts: Vec<Pos2> = (0..=24)
        .map(|i| {
            let a = start + i as f32 / 24.0 * TAU * 0.7;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(r * 0.22, color)));
}
