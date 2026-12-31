//! The home screen.

pub(crate) mod fonts;
mod icons;
pub mod settings;
pub(crate) mod theme;

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use convergence_core::apps::{AppEntry, AppKind, ControllerMode};
use convergence_core::clock;
use convergence_core::input::{Dir, Mode, UiAction};
use convergence_core::ipc::Command;
use convergence_core::launch::{self, BrowserSettings};
use convergence_core::nav::Carousel;
use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align2, Color32, CursorIcon, FontFamily, FontId, Key, Painter,
    Pos2, Rect, Rounding, Sense, Shape, Stroke, TextFormat, ViewportCommand,
};

use crate::extensions::Source;
use crate::prefs::Preferences;
use crate::state::{Shared, UiEvent};
use settings::{Outcome, SettingsPage};
use theme::Grid;

pub use fonts::install as install_fonts;

const TILE_W: f32 = 266.0;
const TILE_H: f32 = 220.0;
const TILE_GAP: f32 = 24.0;
const ROW_X: f32 = 72.0;
const ROW_Y: f32 = 286.0;
const ROW_W: f32 = 1136.0;
/// Grid layout: the welcome title and the rows scroll together in the band
/// between header and footer; the first row sits where the row layout's is.
const GRID_Y: f32 = 128.0;
const GRID_H: f32 = 464.0;
const GRID_TOP: f32 = ROW_Y - GRID_Y;
const UPDATE_CHECK_DELAY: Duration = Duration::from_secs(8);
const UPDATE_RETRY_DELAY: Duration = Duration::from_secs(60);
const UPDATE_RETRIES: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputKind {
    Pad,
    Keyboard,
    Mouse,
}

struct Toast {
    text: String,
    error: bool,
    until: Instant,
}

/// Texts from config.toml; those left out follow the interface language.
pub struct Labels {
    pub room: String,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub controller_label: Option<String>,
}

impl Labels {
    fn title(&self) -> String {
        self.title.clone().unwrap_or_else(|| tr!("home.title"))
    }

    fn subtitle(&self) -> String {
        self.subtitle.clone().unwrap_or_else(|| tr!("home.subtitle"))
    }
}

/// config.toml and its tiles (read again when the language changes: the
/// tiles' default names and subtitles are in that language).
pub struct ConfigFile {
    pub path: PathBuf,
    pub apps: Vec<AppEntry>,
}

/// Where extensions live and where their updates come from.
/// (Also the translation server: both are network services set in config.toml.)
pub struct ExtensionSettings {
    pub dir: PathBuf,
    pub sources: Vec<Source>,
    pub translation: crate::translate::Service,
}

/// Web apps added from Settings, and where they are saved.
pub struct WebAppsFile {
    pub path: std::path::PathBuf,
    pub saved: crate::webapps::Saved,
}

/// Preferences and where they are saved.
pub struct PrefsFile {
    pub path: PathBuf,
    pub prefs: Preferences,
}

/// "Quit this app?", over the app (Escape / Guide while it runs).
struct Ask {
    since: Instant,
    /// The answers offered, from left to right.
    choices: &'static [Choice],
    /// The one with the focus.
    focus: usize,
    /// The app's picture, dimmed behind the question, when it can't be
    /// followed live ([`LauncherApp::live`]).
    shot: Option<egui::TextureHandle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    /// Home, the app left open in the background.
    KeepOpen,
    Quit,
    Back,
}

/// A web app left open in the background, paused and muted.
struct Kept {
    id: String,
    /// Its tile.
    index: usize,
    pgid: i32,
    since: Instant,
    /// Its window is still to be minimized, from then on (it zooms out
    /// first).
    hide_at: Option<Instant>,
}

/// How long a window to minimize is waited for (left while still opening).
const HIDE_WAIT: Duration = Duration::from_secs(20);
const MEMORY_CHECK: Duration = Duration::from_secs(3);

/// Escape held down when the question opens must not answer it at once.
const ASK_GUARD: Duration = Duration::from_millis(300);

/// Zoom into the tile of the app being opened, or out of the app left.
struct Transition {
    /// The app's index (`running` style).
    index: usize,
    start: Instant,
    out: bool,
    /// The app's last picture, shrunk into its tile (zoom out), when it
    /// can't be followed live.
    shot: Option<egui::TextureHandle>,
}

const ZOOM_IN: f32 = 0.38;
/// The app is closed once its picture has zoomed out.
const ZOOM_OUT: f32 = crate::state::CLOSE_DELAY.as_millis() as f32 / 1000.0;
/// The tile's colours stay over the screen while the app starts, then fade.
const SPLASH: f32 = 3.0;
const SPLASH_FADE: f32 = 0.3;

pub struct LauncherApp {
    labels: Labels,
    /// The question asked over the running app, if any.
    ask: Option<Ask>,
    ext: ExtensionSettings,
    prefs: PrefsFile,
    /// Kept while closed so running checks/installs still land somewhere.
    settings: Option<SettingsPage>,
    settings_open: bool,
    tx: Sender<UiEvent>,
    /// Tiles from config.toml; `apps` is these plus the added web apps.
    config_apps: Vec<AppEntry>,
    config_path: PathBuf,
    webapps: WebAppsFile,
    apps: Vec<AppEntry>,
    browser: Option<BrowserSettings>,
    shared: Arc<Shared>,
    rx: Receiver<UiEvent>,
    carousel: Carousel,
    scroll: f32,
    /// Index in `apps` of the app in front, or [`EXTRA`].
    running: Option<usize>,
    /// The app in front when it isn't a home tile (Settings › Terminal).
    extra: Option<AppEntry>,
    launched_at: Option<Instant>,
    /// Background check for extension updates: a few seconds after start
    /// (the network may still be coming up at boot), retried if offline.
    next_update_check: Option<Instant>,
    /// Tile pictures (site icons), loaded on first draw; `None`: unreadable.
    images: std::cell::RefCell<std::collections::HashMap<PathBuf, Option<egui::TextureHandle>>>,
    update_retries: u32,
    toast: Option<Toast>,
    pending_warnings: Vec<String>,
    input: InputKind,
    pad_name: Option<String>,
    bridge_error: Option<String>,
    /// The running app's TV window (Steam's Big Picture): leaving it means
    /// going home. Also what is followed when the app handed over to an
    /// instance already open, with no process of ours left.
    following: Option<Following>,
    /// The screen to cover, in pixels (not `--windowed`); see [`LauncherApp::fill_screen`].
    fill_screen: Option<(i32, i32, u32, u32)>,
    /// Times the window was resized to the screen by hand.
    fill_tries: u32,
    /// Convergence was updated: close (to restart) once no app runs.
    restart: bool,
    /// Turn the computer off once the background apps are closed.
    power_off: bool,
    /// Keeps the splash over the web app starting, while it is blank.
    curtain: Option<crate::curtain::Curtain>,
    /// Shown after the name of the interface: the version running (read once,
    /// at start: another may be installed meanwhile).
    version: String,
    /// Spotify Connect receiver: runs while on and no app is open.
    spotify: crate::spotify::Receiver,
    /// The app left, still being closed in the background: no app opens
    /// until it is gone (a browser closing would take the next one in).
    closing: Option<usize>,
    transition: Option<Transition>,
    /// Where the transition's tile was drawn last.
    transition_tile: Option<Rect>,
    /// The app's window, followed live while the launcher is over it
    /// ("Quit?", zoom out).
    live: Option<crate::livecap::LiveCapture>,
    /// Process group of the app in front, to find its window.
    app_pgid: Option<i32>,
    /// Web apps open in the background, the one left first first.
    kept: Vec<Kept>,
    /// Those being closed (id, process group), to free memory.
    leaving: Vec<(String, i32)>,
    /// To the extension pausing the web apps in the background.
    links: crate::background::Links,
    /// The app brought back shows then, once its tile has zoomed in.
    show_at: Option<Instant>,
    next_memory_check: Instant,
}

/// See [`LauncherApp::following`].
struct Following {
    /// Part of the window title.
    title: &'static str,
    /// Seen at least once: its closing means the app was left.
    seen: bool,
    /// The launched process quit at once, handing over to an instance
    /// already running: no process of ours to stop.
    handed_over: bool,
    /// Never seen by then (handed over only): give up and come back.
    until: Option<Instant>,
    next_check: Instant,
}

/// How long a handed-over app may take to show its window.
const HANDOFF_WAIT: Duration = Duration::from_secs(30);

/// `running` index of [`LauncherApp::extra`].
const EXTRA: usize = usize::MAX;

impl LauncherApp {
    pub fn new(
        labels: Labels,
        config: ConfigFile,
        webapps: WebAppsFile,
        browser: Option<BrowserSettings>,
        ext: ExtensionSettings,
        prefs: PrefsFile,
        shared: Arc<Shared>,
        tx: Sender<UiEvent>,
        rx: Receiver<UiEvent>,
        warnings: Vec<String>,
    ) -> Self {
        let config_apps = config.apps;
        let system = crate::systemapps::installed_tiles(&config_apps);
        let (apps, _) = crate::webapps::merge(crate::systemapps::without_missing(&config_apps), &webapps.saved, system);
        let carousel = Carousel::new(apps.len()).with_layout(prefs.prefs.layout());
        let spotify = crate::spotify::Receiver::new(crate::spotify::dir(), &labels.room);
        LauncherApp {
            spotify,
            labels,
            ext,
            prefs,
            settings: None,
            settings_open: false,
            tx,
            config_apps,
            config_path: config.path,
            webapps,
            apps,
            browser,
            shared,
            rx,
            carousel,
            scroll: 0.0,
            running: None,
            ask: None,
            extra: None,
            fill_screen: None,
            fill_tries: 0,
            restart: false,
            power_off: false,
            curtain: None,
            version: crate::selfupdate::current_label(crate::selfupdate::installed_version().as_deref()),
            launched_at: None,
            next_update_check: Some(Instant::now() + UPDATE_CHECK_DELAY),
            images: Default::default(),
            update_retries: 0,
            toast: None,
            pending_warnings: warnings,
            input: InputKind::Keyboard,
            pad_name: None,
            bridge_error: None,
            following: None,
            closing: None,
            transition: None,
            transition_tile: None,
            live: None,
            app_pgid: None,
            kept: Vec::new(),
            leaving: Vec::new(),
            links: Default::default(),
            show_at: None,
            next_memory_check: Instant::now(),
        }
    }

    pub fn background_links(mut self, links: crate::background::Links) -> Self {
        self.links = links;
        self
    }

    fn notify(&mut self, text: impl Into<String>, error: bool) {
        let secs = if error { 7 } else { 4 };
        self.toast = Some(Toast { text: text.into(), error, until: Instant::now() + Duration::from_secs(secs) });
    }

    // ── actions ─────────────────────────────────────────────────────────

    fn action(&mut self, ctx: &egui::Context, a: UiAction) {
        if let Some(ask) = self.ask.as_mut() {
            match a {
                UiAction::Move(Dir::Left) => ask.focus = ask.focus.saturating_sub(1),
                UiAction::Move(Dir::Right) => ask.focus = (ask.focus + 1).min(ask.choices.len() - 1),
                UiAction::Move(_) => {}
                UiAction::Activate => {
                    let choice = ask.choices[ask.focus];
                    self.answer(ctx, choice);
                }
                UiAction::Back if ask.since.elapsed() >= ASK_GUARD => self.resume(),
                UiAction::Back => {}
            }
            ctx.request_repaint();
            return;
        }
        if self.settings_open && self.running.is_none() {
            if let Some(page) = self.settings.as_mut() {
                let outcome = page.action(a, &self.tx, ctx);
                let later = page.take_outcome(); // e.g. a broken language file seen on the way
                self.settings_outcome(ctx, outcome);
                if let Some(o) = later {
                    self.settings_outcome(ctx, o);
                }
                ctx.request_repaint();
                return;
            }
        }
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

    fn answer(&mut self, ctx: &egui::Context, choice: Choice) {
        match choice {
            Choice::KeepOpen => self.keep_open(ctx),
            Choice::Quit => self.home(ctx),
            Choice::Back => self.resume(),
        }
    }

    fn settings_outcome(&mut self, ctx: &egui::Context, o: Outcome) {
        match o {
            Outcome::Stay => {}
            Outcome::Close => self.settings_open = false,
            Outcome::Toast(msg, err) => self.notify(msg, err),
            Outcome::SetLayout(l) => {
                self.carousel.set_layout(l);
                self.scroll = 0.0;
                self.prefs.prefs.set_layout(l);
                if let Err(e) = self.prefs.prefs.save(&self.prefs.path) {
                    self.notify(tr!("file.not_saved", file = self.prefs.path.display(), error = e), true);
                }
            }
            Outcome::SetLanguage(code) => self.set_language(ctx, &code),
            Outcome::AddLanguage(code) => {
                let name = crate::i18n::CANDIDATES.iter().find(|(c, _)| *c == code).map_or(code.as_str(), |(_, n)| n);
                let machine = crate::translate::deepl_target(&code).is_some();
                match crate::i18n::add_language(&code, name, machine) {
                    Ok(path) => {
                        // "~/.config/…": short enough to read on a TV.
                        let file = path.display().to_string();
                        let file = match std::env::var("HOME") {
                            Ok(home) if !home.is_empty() && file.starts_with(&home) => format!("~{}", &file[home.len()..]),
                            _ => file,
                        };
                        if let Some(page) = self.settings.as_mut() {
                            page.show_added_language(&code);
                        }
                        if machine {
                            self.translate(ctx, &code, path);
                        } else {
                            self.notify(tr!("language.added", name = name, file = file), false);
                        }
                    }
                    Err(e) => self.notify(tr!("language.add_failed", name = name, error = e), true),
                }
            }
            Outcome::Launch(app) => self.launch_extra(ctx, app),
            Outcome::Restart => self.restart = true,
            Outcome::PowerOff => {
                self.power_off = true;
                // Closed cleanly first: browsers save their logins then.
                while !self.kept.is_empty() {
                    self.close_kept(0);
                }
                self.notify(tr!("power.going"), false);
                ctx.request_repaint();
            }
            Outcome::SetSpotify(on, msg) => {
                self.prefs.prefs.spotify_connect = on;
                match self.prefs.prefs.save(&self.prefs.path) {
                    Err(e) => self.notify(tr!("file.not_saved", file = self.prefs.path.display(), error = e), true),
                    Ok(()) if !msg.is_empty() => self.notify(msg, false),
                    Ok(()) => {}
                }
            }
            Outcome::ScreenChanged(msg) => {
                self.screen_changed();
                if let Some((msg, err)) = msg {
                    self.notify(msg, err);
                }
            }
            Outcome::SaveResolution(key, msg) => {
                self.prefs.prefs.resolution = key;
                match self.prefs.prefs.save(&self.prefs.path) {
                    Err(e) => self.notify(tr!("file.not_saved", file = self.prefs.path.display(), error = e), true),
                    Ok(()) if !msg.is_empty() => self.notify(msg, false),
                    Ok(()) => {}
                }
                self.screen_changed();
            }
            Outcome::WebApps(list, msg) => {
                self.webapps.saved = list;
                match crate::webapps::save(&self.webapps.path, &self.webapps.saved) {
                    Ok(()) if msg.is_empty() => {}
                    Ok(()) => self.notify(msg, false),
                    Err(e) => self.notify(tr!("file.not_saved", file = self.webapps.path.display(), error = e), true),
                }
                self.rebuild_tiles();
            }
        }
    }

    /// Switch the interface language and save it. The config is read again:
    /// tiles without a name / subtitle of their own get them in the new
    /// language.
    fn set_language(&mut self, ctx: &egui::Context, code: &str) {
        if !crate::i18n::set(code) {
            return;
        }
        // Added earlier but never (fully) translated: try again now.
        if let Some(path) = crate::i18n::awaiting_translation(code).filter(|_| crate::translate::deepl_target(code).is_some()) {
            self.translate(ctx, code, path);
        }
        self.prefs.prefs.language = code.to_string();
        if let Err(e) = self.prefs.prefs.save(&self.prefs.path) {
            self.notify(tr!("file.not_saved", file = self.prefs.path.display(), error = e), true);
        }
        self.reload_config_tiles();
        // A fresh page names the tiles in the new language; one with work
        // in flight is kept.
        if !self.settings.as_ref().is_some_and(SettingsPage::busy) {
            let mut page = self.new_settings_page();
            page.show_language();
            self.settings = Some(page);
        }
    }

    /// Read config.toml's tiles again, for their default names / subtitles in
    /// the current language. A file broken since start-up keeps the tiles on
    /// screen (and says why) rather than falling back to the default ones.
    fn reload_config_tiles(&mut self) {
        let loaded = crate::config::load(&self.config_path);
        if loaded.fallback {
            if let Some(w) = loaded.warnings.into_iter().next() {
                self.notify(w, true);
            }
            return;
        }
        self.config_apps = loaded.apps;
        self.rebuild_tiles();
    }

    /// Machine-translate a language file in the background (see translate.rs).
    fn translate(&mut self, ctx: &egui::Context, code: &str, path: PathBuf) {
        let name = language_name(code);
        if crate::translate::start(&self.ext.translation, code, path, self.tx.clone(), ctx.clone()) {
            self.notify(tr!("translate.started", name = name), false);
        }
    }

    /// Home tiles after the added web apps changed (no app is in front
    /// meanwhile: the settings screen is only shown at home).
    fn rebuild_tiles(&mut self) {
        let focused = self.apps.get(self.carousel.focus).map(|a| a.id.clone());
        let system = crate::systemapps::installed_tiles(&self.config_apps);
        let (apps, warnings) = crate::webapps::merge(crate::systemapps::without_missing(&self.config_apps), &self.webapps.saved, system);
        if let Some(w) = warnings.into_iter().next() {
            self.notify(w, true);
        }
        self.apps = apps;
        // Apps in the background follow their tile, or close with it.
        for i in (0..self.kept.len()).rev() {
            match self.apps.iter().position(|a| a.id == self.kept[i].id) {
                Some(index) => self.kept[i].index = index,
                None => self.close_kept(i),
            }
        }
        let layout = self.prefs.prefs.layout();
        self.carousel = Carousel::new(self.apps.len()).with_layout(layout);
        // Stay on the same tile (the Paramètres one, usually).
        if let Some(i) = focused.and_then(|id| self.apps.iter().position(|a| a.id == id)) {
            self.carousel.set(i);
        }
        self.scroll = 0.0;
    }

    fn new_settings_page(&self) -> SettingsPage {
        let mut page = SettingsPage::open(
            &self.ext.dir,
            &self.ext.sources,
            &self.apps,
            &self.config_apps,
            &self.webapps.saved,
            self.prefs.prefs.layout(),
        );
        if let Some(old) = &self.settings {
            page.carry_over(old); // updates already found stay marked
        }
        page.set_spotify(self.prefs.prefs.spotify_connect, &self.labels.room);
        page
    }

    /// Start-up check for extension updates (no messages: dots only).
    fn background_update_check(&mut self, ctx: &egui::Context) {
        if let Some(page) = self.settings.as_mut() {
            if page.take_quiet_failure() && self.update_retries < UPDATE_RETRIES {
                self.update_retries += 1;
                self.next_update_check = Some(Instant::now() + UPDATE_RETRY_DELAY);
            }
        }
        let Some(at) = self.next_update_check else { return };
        if Instant::now() < at {
            return;
        }
        if self.settings.as_ref().is_some_and(SettingsPage::busy) {
            // Something runs (a check, an install, a translation): try a
            // little later rather than skipping the check for the session.
            self.next_update_check = Some(Instant::now() + UPDATE_CHECK_DELAY);
            return;
        }
        self.next_update_check = None;
        // An open page is checked in place: replacing it would send the
        // user back to the top of the menu.
        if !(self.settings_open && self.settings.is_some()) {
            self.settings = Some(self.new_settings_page());
        }
        if let Some(page) = self.settings.as_mut() {
            page.check_updates_quietly(&self.tx, ctx);
            if self.update_retries == 0 {
                page.fetch_missing_icons(&self.tx, ctx); // once per start
            }
        }
    }

    fn open_settings(&mut self, ctx: &egui::Context, index: usize) {
        self.carousel.set(index);
        // Keep a page with work in flight; otherwise re-read what is installed.
        if !self.settings.as_ref().is_some_and(SettingsPage::busy) {
            self.settings = Some(self.new_settings_page());
        }
        self.settings_open = true;
        ctx.request_repaint();
    }

    /// Full screen even without a window manager: the full-screen request
    /// is only honoured by one, so a session without Openbox would leave a
    /// 1280×720 window in the corner of the TV. Then the window is moved and
    /// sized to the screen by hand (a few times at most, never fighting a
    /// window manager that says no).
    /// The screen size comes from X11 (RandR), not from egui, whose monitor
    /// size can be wrong without a window manager.
    pub fn fill_screen(mut self, on: bool) -> Self {
        self.fill_screen = if on { crate::wmclose::screen_area() } else { None };
        self
    }

    /// New resolution: cover the new screen.
    fn screen_changed(&mut self) {
        if self.fill_screen.is_some() {
            self.fill_screen = crate::wmclose::screen_area();
            self.fill_tries = 0;
        }
    }

    fn cover_screen(&mut self, ctx: &egui::Context) {
        let Some((x, y, w, h)) = self.fill_screen else { return };
        if self.fill_tries >= 5 {
            return;
        }
        let Some(inner) = ctx.input(|i| i.viewport().inner_rect) else { return };
        // egui works in points: pixels / scale factor.
        let ppp = ctx.pixels_per_point();
        let (pos, size) = (egui::pos2(x as f32, y as f32) / ppp, egui::vec2(w as f32, h as f32) / ppp);
        if (inner.size() - size).abs().max_elem() < 2.0 && (inner.min - pos).abs().max_elem() < 2.0 {
            return;
        }
        self.fill_tries += 1;
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    }

    /// A home tile, or [`EXTRA`].
    fn app_at(&self, index: usize) -> Option<&AppEntry> {
        if index == EXTRA {
            self.extra.as_ref()
        } else {
            self.apps.get(index)
        }
    }

    /// Open an app that isn't a home tile (Settings › Terminal).
    fn launch_extra(&mut self, ctx: &egui::Context, app: AppEntry) {
        self.extra = Some(app);
        self.launch(ctx, EXTRA);
    }

    fn launch(&mut self, ctx: &egui::Context, index: usize) {
        if self.power_off {
            return;
        }
        let Some(app) = self.app_at(index) else { return };
        if app.kind == AppKind::Settings {
            self.open_settings(ctx, index);
            return;
        }
        let (id, browser) = (app.id.clone(), app.kind.uses_browser());
        if browser && self.running == Some(index) {
            self.resume(); // `convergence launch` of the app in front
            return;
        }
        if self.running.is_some() && self.can_keep_open() {
            self.keep_open(ctx);
        }
        if let Some(k) = self.kept.iter().position(|k| k.id == id) {
            if self.reopen(ctx, k, index) {
                return;
            }
        }
        if self.leaving.iter().any(|(left, _)| *left == id) {
            let name = self.apps[index].name.clone();
            self.notify(tr!("launch.wait", name = name), false);
            return;
        }
        if let Some(name) = self.closing.and_then(|i| self.app_at(i)).map(|a| a.name.clone()) {
            self.notify(tr!("launch.wait", name = name), false);
            return;
        }
        self.make_room(if browser { crate::memory::WEB_APP } else { crate::memory::NATIVE_APP });
        // Never minimized under the zoom of the next app.
        self.hide_kept(true);
        let Some(app) = self.app_at(index) else { return };
        let spec = match launch::build(app, self.browser.as_ref()) {
            Ok(s) => s,
            Err(e) => {
                let msg = tr!("launch.failed", name = app.name, error = crate::i18n::launch_error(&e));
                self.notify(msg, true);
                return;
            }
        };
        let name = app.name.clone();
        let mode = pad_mode(app);
        if let Some(profile) = spec.prepare_dir.as_deref().filter(|_| browser) {
            if let Err(e) = crate::background::prepare_profile(profile) {
                eprintln!("convergence: {name} can't stay open in the background: {e}");
            }
        }
        // Before the app: its window must never be in front of it.
        let toolbar = matches!(app.kind, AppKind::Browser { .. });
        self.curtain = if browser { crate::curtain::Curtain::start(crate::curtain::LOADING, toolbar) } else { None };
        let result = self.shared.supervisor.lock().unwrap().launch(index, &name, &spec);
        match result {
            Ok(()) => {
                self.settings_open = false;
                if index != EXTRA {
                    self.carousel.set(index);
                }
                self.running = Some(index);
                self.launched_at = Some(Instant::now());
                self.transition = Some(Transition { index, start: Instant::now(), out: false, shot: None });
                self.live = None;
                self.app_pgid = self.shared.supervisor.lock().unwrap().pgid();
                if let Some(c) = &self.curtain {
                    c.over(self.app_pgid);
                }
                self.shared.set_mode(mode);
                let Some(app) = self.app_at(index) else { return };
                *self.shared.stop_command.lock().unwrap() = crate::systemapps::stop_command(app);
                self.following = crate::systemapps::handoff_window(app).map(|title| Following {
                    title,
                    seen: false,
                    handed_over: false,
                    until: None,
                    next_check: Instant::now(),
                });
            }
            Err(e) => {
                self.curtain = None;
                let msg = if e.kind() == std::io::ErrorKind::NotFound {
                    tr!("launch.not_found", name = name, program = spec.program)
                } else {
                    tr!("launch.failed", name = name, error = e)
                };
                self.notify(msg, true);
            }
        }
        ctx.request_repaint();
    }

    /// Whether the app in front can stay open in the background: a web app
    /// whose extension is there to pause and mute it.
    fn can_keep_open(&self) -> bool {
        self.running.and_then(|i| self.app_at(i)).is_some_and(|a| a.kind.uses_browser() && self.links.connected(&a.id))
    }

    /// Home, the web app in front staying open: paused and muted once it has
    /// zoomed out.
    fn keep_open(&mut self, ctx: &egui::Context) {
        let Some((index, id)) = self.running.and_then(|i| Some((i, self.app_at(i)?.id.clone()))) else { return };
        let Some(pgid) = self.shared.keep_open() else { return self.home(ctx) };
        let shot = self.ask.take().and_then(|a| a.shot);
        self.show_at = None;
        let now = Instant::now();
        self.kept.push(Kept { id, index, pgid, since: now, hide_at: Some(now + crate::state::CLOSE_DELAY) });
        // Another app may still be closing: not this one.
        let closing = self.closing;
        self.returned(ctx, shot);
        self.closing = closing;
    }

    /// Bring `kept[k]` back in front, as tile `index`. False if it is gone.
    fn reopen(&mut self, ctx: &egui::Context, k: usize, index: usize) -> bool {
        let kept = self.kept.remove(k);
        if !self.shared.supervisor.lock().unwrap().resume(kept.pgid, index) {
            self.links.forget(&kept.id);
            return false;
        }
        self.hide_kept(true);
        self.settings_open = false;
        self.carousel.set(index);
        self.running = Some(index);
        self.launched_at = None;
        self.live = None;
        self.following = None;
        self.app_pgid = Some(kept.pgid);
        // Chromium's window is blank for a moment then too.
        let toolbar = matches!(self.apps[index].kind, AppKind::Browser { .. });
        self.curtain = crate::curtain::Curtain::start(crate::curtain::BACK, toolbar);
        if let Some(c) = &self.curtain {
            c.over(self.app_pgid);
        }
        self.transition = Some(Transition { index, start: Instant::now(), out: false, shot: None });
        self.show_at = Some(Instant::now() + Duration::from_secs_f32(ZOOM_IN));
        *self.shared.stop_command.lock().unwrap() = None;
        self.shared.set_mode(pad_mode(&self.apps[index]));
        ctx.request_repaint();
        true
    }

    /// The app brought back, in front and playing on, once `show_at` is due
    /// (or `now`).
    fn show_reopened(&mut self, now: bool) {
        if !self.show_at.is_some_and(|at| now || Instant::now() >= at) {
            return;
        }
        self.show_at = None;
        crate::wmclose::activate_app(self.app_pgid, None);
        if let Some(app) = self.running.and_then(|i| self.app_at(i)) {
            self.links.set_away(&app.id, false);
        }
    }

    /// Pause and mute the apps just left, and minimize their windows, once
    /// they have zoomed out (or `now`).
    fn hide_kept(&mut self, now: bool) {
        let t = Instant::now();
        for k in &mut self.kept {
            if !k.hide_at.is_some_and(|at| now || t >= at) {
                continue;
            }
            self.links.set_away(&k.id, true);
            let done = crate::wmclose::minimize(k.pgid) || k.since.elapsed() >= HIDE_WAIT;
            // No window yet: one still opening.
            k.hide_at = (!done).then(|| t + Duration::from_millis(300));
        }
    }

    /// Close `kept[k]`, cleanly, without waiting for it.
    fn close_kept(&mut self, k: usize) {
        let kept = self.kept.remove(k);
        // (Not the supervisor's own way: it is about the app in front.)
        self.shared.supervisor.lock().unwrap().close_background(kept.pgid, crate::wmclose::request_close);
        self.links.forget(&kept.id);
        self.leaving.push((kept.id, kept.pgid));
    }

    /// Close background apps, the one left first first, until `need` MiB are
    /// available.
    fn make_room(&mut self, need: u64) {
        if self.kept.is_empty() {
            return;
        }
        let Some(available) = crate::memory::available().filter(|a| *a < need) else { return };
        let sizes: Vec<u64> = self.kept.iter().map(|k| crate::memory::used_by(k.pgid)).collect();
        for _ in 0..crate::memory::to_close(available, need, &sizes) {
            let name = self.app_at(self.kept[0].index).map(|a| a.name.clone()).unwrap_or_default();
            eprintln!("convergence: closing {name} to free memory ({available} MiB available, {need} wanted)");
            self.close_kept(0);
            self.notify(tr!("launch.freed", name = name), false);
        }
    }

    /// Turn the computer off, asked from Settings, once no app is left.
    fn poll_power_off(&mut self, ctx: &egui::Context) {
        if !self.power_off || !self.leaving.is_empty() || self.closing.is_some() {
            return;
        }
        self.power_off = false;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Err(e) = power_off() {
                eprintln!("convergence: can't turn off: {e}");
                let _ = tx.send(UiEvent::Notice(tr!("power.failed", error = e)));
                ctx.request_repaint();
            }
        });
    }

    /// Per frame: the apps in the background.
    fn poll_kept(&mut self) {
        self.show_reopened(false);
        self.hide_kept(false);
        if self.kept.is_empty() && self.leaving.is_empty() {
            return;
        }
        // try_lock: see poll_app.
        let Ok((gone, closing)) = self.shared.supervisor.try_lock().map(|mut s| (s.poll_background(), s.closing_background()))
        else {
            return;
        };
        for k in self.kept.iter().filter(|k| gone.contains(&k.pgid)) {
            self.links.forget(&k.id);
        }
        self.kept.retain(|k| !gone.contains(&k.pgid));
        self.leaving.retain(|(_, pgid)| closing.contains(pgid));
        // One at a time: what a closing app frees isn't available yet.
        if self.leaving.is_empty() && Instant::now() >= self.next_memory_check {
            self.next_memory_check = Instant::now() + MEMORY_CHECK;
            self.make_room(crate::memory::LOW);
        }
    }

    /// Close the foreground app and come back.
    /// Home is back at once; the app closes in the background.
    fn home(&mut self, ctx: &egui::Context) {
        let shot = self.ask.take().and_then(|a| a.shot);
        self.shared.go_home();
        self.stop_handed_over();
        self.returned(ctx, shot);
    }

    /// Escape / Guide in an app: show "Quit it?" over it (the app runs on).
    fn ask_quit(&mut self, ctx: &egui::Context, pad: bool) {
        if self.running.is_none() || self.ask.is_some() {
            if self.ask.is_none() {
                self.shared.resume(); // nothing to ask about
            }
            return;
        }
        self.curtain = None;
        self.show_reopened(true);
        // Followed while the app is still in front (what is covered before
        // isn't kept); else a still picture.
        self.live = self.follow_app(ctx);
        let shot = if self.live.is_some() {
            None
        } else {
            crate::wmclose::screenshot().map(|img| ctx.load_texture("ask-shot", img, egui::TextureOptions::LINEAR))
        };
        let choices: &[Choice] =
            if self.can_keep_open() { &[Choice::KeepOpen, Choice::Quit, Choice::Back] } else { &[Choice::Quit, Choice::Back] };
        self.ask = Some(Ask { since: Instant::now(), choices, focus: 0, shot });
        self.input = if pad { InputKind::Pad } else { InputKind::Keyboard };
        crate::wmclose::raise_own();
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// The app's window, followed live.
    fn follow_app(&self, ctx: &egui::Context) -> Option<crate::livecap::LiveCapture> {
        let title = self.following.as_ref().map(|f| f.title);
        crate::livecap::LiveCapture::start(self.app_pgid, title, ctx)
    }

    /// "Back to the app": the app in front again, as it was.
    fn resume(&mut self) {
        self.ask = None;
        self.live = None;
        self.shared.resume();
        let pgid = self.shared.supervisor.lock().unwrap().pgid();
        crate::wmclose::activate_app(pgid, self.following.as_ref().map(|f| f.title));
    }

    /// Back home (`shot`: the app's last picture, for the zoom out).
    fn returned(&mut self, ctx: &egui::Context, shot: Option<egui::TextureHandle>) {
        self.ask = None;
        self.curtain = None;
        *self.shared.asking.lock().unwrap() = None;
        if let Some(index) = self.running {
            self.transition = Some(Transition { index, start: Instant::now(), out: true, shot });
            if self.shared.supervisor.lock().unwrap().is_closing() {
                self.closing = Some(index);
            }
            // The app's window may stay up while it closes: home goes over it.
            crate::wmclose::raise_own();
        }
        if self.show_at.take().is_some() {
            // Left while it was being brought back: its next start isn't in
            // the background.
            if let Some(app) = self.running.and_then(|i| self.app_at(i)) {
                self.links.forget(&app.id);
            }
        }
        self.running = None;
        self.launched_at = None;
        self.following = None;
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
                        // Still in front, closed after the zoom out: followed meanwhile.
                        if self.live.is_none() {
                            self.live = self.follow_app(ctx);
                        }
                        self.stop_handed_over();
                        self.returned(ctx, None);
                    } else if self.settings_open {
                        self.settings_open = false;
                    } else {
                        self.carousel.set(0);
                    }
                }
                UiEvent::AskQuit { pad } => self.ask_quit(ctx, pad),
                UiEvent::Notice(text) => self.notify(text, false),
                UiEvent::Ipc(cmd) => match cmd {
                    Command::Show => {
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    Command::Home => self.returned(ctx, None),
                    Command::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
                    Command::Launch(id) => match self.apps.iter().position(|a| a.id == id) {
                        Some(i) => self.launch(ctx, i),
                        None => self.notify(tr!("ipc.unknown_app", id = id), true),
                    },
                },
                UiEvent::PadConnected(name) => {
                    self.notify(tr!("pad.connected", name = name), false);
                    self.pad_name = Some(name);
                }
                UiEvent::PadDisconnected => {
                    self.pad_name = None;
                    self.notify(tr!("pad.disconnected"), false);
                }
                UiEvent::BridgeUnavailable(e) => {
                    self.notify(
                        tr!("pad.bridge_unavailable", error = e),
                        true,
                    );
                    self.bridge_error = Some(e);
                }
                UiEvent::Translated { code, result } => {
                    let name = language_name(&code);
                    match result {
                        Ok(s) if s.kept == 0 => self.notify(tr!("translate.done", name = name, n = s.translated), false),
                        Ok(s) => self.notify(tr!("translate.done_partly", name = name, n = s.translated, kept = s.kept), false),
                        Err(e) => self.notify(tr!("translate.failed", name = name, error = e), true),
                    }
                    crate::i18n::reload();
                    if code == crate::i18n::current() {
                        // Tile names / subtitles in the language just translated.
                        self.reload_config_tiles();
                    }
                }
                UiEvent::Extension(ev) => {
                    let msg = self.settings.as_mut().and_then(|page| page.on_event(ev, &self.tx, ctx));
                    if let Some((msg, err)) = msg {
                        self.notify(msg, err);
                    }
                    if let Some(o) = self.settings.as_mut().and_then(SettingsPage::take_outcome) {
                        self.settings_outcome(ctx, o);
                    }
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
            // Quit at once, without error, for an app that hands over to an
            // instance already running (Steam): stay "in the app" (pad left
            // to it) while its window is open.
            let quick = !r.requested && r.code == Some(0) && r.ran_for < Duration::from_secs(4);
            let handoff = self.app_at(r.app_index).and_then(crate::systemapps::handoff_window).filter(|_| quick);
            if let Some(title) = handoff {
                let now = Instant::now();
                self.following =
                    Some(Following { title, seen: false, handed_over: true, until: Some(now + HANDOFF_WAIT), next_check: now });
                return;
            }
            self.shared.set_mode(Mode::Launcher);
            if !r.requested && r.ran_for < Duration::from_secs(4) && r.code.unwrap_or(0) != 0 {
                self.notify(tr!("launch.exited", name = r.name, code = r.code.unwrap_or(-1)), true);
            }
            self.returned(ctx, None);
        }
        self.follow_window(ctx);
    }

    /// Going home from an app that handed over (no process of ours for the
    /// supervisor to stop): quit it with its stop command (`steam
    /// -shutdown`), else close its window like its ✕.
    fn stop_handed_over(&self) {
        let Some(f) = self.following.as_ref().filter(|f| f.handed_over) else { return };
        let Some(app) = self.running.and_then(|i| self.app_at(i)) else { return };
        // Sent to no instance, a stop command could start one.
        if !crate::systemapps::is_running(app) {
            return;
        }
        let stopped = self.shared.stop_command.lock().unwrap().clone().is_some_and(|cmd| crate::systemapps::run_detached(&cmd));
        if !stopped {
            crate::wmclose::close_titled(f.title);
        }
    }

    /// Back home once the followed window closed (left from inside the app),
    /// or never showed up after a hand-over: the app is stopped too.
    fn follow_window(&mut self, ctx: &egui::Context) {
        let Some(f) = self.following.as_mut() else { return };
        let now = Instant::now();
        if now < f.next_check {
            return;
        }
        f.next_check = now + Duration::from_secs(1);
        if crate::wmclose::window_titled(f.title) {
            if !f.seen && self.ask.is_none() && self.running.is_some() {
                // Its window is up: in front of the launcher, with the
                // keyboard. A window manager (Cinnamon…) doesn't let it take
                // the screen from a full-screen window by itself.
                crate::wmclose::activate_app(self.app_pgid, Some(f.title));
            }
            f.seen = true;
        } else if f.seen || f.until.is_some_and(|u| now >= u) {
            // Like the home button: our process (if any) is stopped, a
            // handed-over app gets its stop command.
            self.home(ctx);
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        // Typing in a text field (settings): keys are text, not shortcuts.
        if ctx.wants_keyboard_input() {
            self.input = InputKind::Keyboard;
            return;
        }
        let asking = self.ask.is_some();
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
            // Over the app, a held Escape (key repeat) doesn't answer.
            if asking
                && !i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, repeat: false, .. }))
            {
                a.retain(|x| *x != UiAction::Back || i.key_pressed(Key::Backspace));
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

        let live = self.live.as_mut().and_then(|l| l.texture(&ctx));
        if self.ask.is_some() {
            self.draw_ask(ui, &painter, &g, screen, live.as_ref());
            return;
        }
        background(&painter, screen);
        if self.settings_open && self.running.is_none() {
            self.draw_settings(ui, &painter, &g);
            return;
        }
        let grid = self.carousel.columns.is_some();
        // Grid: the welcome title is drawn below, scrolling with the tiles.
        let titles = (!grid).then(|| (self.labels.title(), self.labels.subtitle()));
        self.header(&painter, &g, &[], titles.as_ref().map(|(t, s)| (t.as_str(), s.as_str())));

        let target = if grid {
            self.carousel.grid_scroll_for(GRID_TOP, TILE_H, TILE_GAP, GRID_H, self.scroll)
        } else {
            self.carousel.scroll_for(TILE_W, TILE_GAP, ROW_W, self.scroll)
        };
        self.scroll = target;
        let scroll_id = if grid { "grid-scroll" } else { "carousel-scroll" };
        let scroll = ctx.animate_value_with_time(egui::Id::new(scroll_id), target, 0.22);
        // Grid rows scroll under the header / above the footer: clip there.
        let clip = if grid { Rect::from_min_max(g.p(0.0, 110.0), g.p(1280.0, 598.0)).intersect(screen) } else { screen };
        let tiles_painter = painter.with_clip_rect(clip);
        if grid {
            let p = &tiles_painter;
            let at = |x: f32, y: f32| g.p(x, y - scroll);
            text(p, at(72.0, 194.0), &self.labels.title(), g.s(56.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
            text(p, at(74.0, 238.0), &self.labels.subtitle(), g.s(24.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        }

        if self.apps.is_empty() {
            text(&painter, g.p(ROW_X, ROW_Y + 60.0), &tr!("home.empty"), g.s(29.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
            let hint = tr!("home.empty_hint", file = self.config_path.display());
            text(&painter, g.p(ROW_X, ROW_Y + 100.0), &hint, g.s(20.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        }

        // Tiles may slide in from the screen edges, so clip to the screen, not the row.
        let mut clicked = None;
        for i in 0..self.apps.len() {
            let rect = if grid {
                let (row, col) = self.carousel.cell(i);
                let y = ROW_Y + row as f32 * (TILE_H + TILE_GAP) - scroll;
                g.r(ROW_X + col as f32 * (TILE_W + TILE_GAP), y, TILE_W, TILE_H)
            } else {
                g.r(ROW_X + i as f32 * (TILE_W + TILE_GAP) - scroll, ROW_Y, TILE_W, TILE_H)
            };
            if !rect.expand(g.s(20.0)).intersects(clip) {
                continue;
            }
            // Only the visible part of a tile reacts to the mouse.
            let resp = ui.interact(rect.intersect(clip), egui::Id::new(("tile", i)), Sense::click());
            if self.input == InputKind::Mouse && resp.hovered() && self.running.is_none() {
                self.carousel.set(i);
            }
            if resp.clicked() {
                clicked = Some(i);
            }
            let focused = i == self.carousel.focus;
            let t = ctx.animate_bool_with_time(egui::Id::new(("focus", i)), focused, 0.14);
            if self.transition.as_ref().is_some_and(|z| z.index == i) {
                self.transition_tile = Some(rect);
            }
            let state = if self.running == Some(i) {
                Some(tr!("home.running"))
            } else if self.closing == Some(i) {
                Some(tr!("home.closing"))
            } else if self.kept.iter().any(|k| k.index == i) {
                Some(tr!("home.paused"))
            } else if self.leaving.iter().any(|(id, _)| *id == self.apps[i].id) {
                Some(tr!("home.closing"))
            } else {
                None
            };
            self.tile(&tiles_painter, &self.apps[i], rect, t, state.as_deref());
        }
        if let Some(i) = clicked {
            self.input = InputKind::Mouse;
            if self.running.is_none() {
                self.launch(&ctx, i);
            }
        }

        self.footer(&painter, &g);
        let zoom = self.zoom_progress();
        if let Some(i) = self.running {
            // Under the splash until it fades.
            if zoom.map_or(true, |(_, alpha)| alpha < 1.0) && self.overlay(ui, &painter, &g, screen, i) {
                self.input = InputKind::Mouse;
                self.home(&ctx);
            }
        }
        if let Some((t, alpha)) = zoom {
            self.draw_zoom(&painter, &g, screen, t, alpha, live.as_ref());
            ctx.request_repaint();
        }
        self.draw_toast(&painter, &g);

        let cursor = if self.input == InputKind::Mouse { CursorIcon::Default } else { CursorIcon::None };
        ctx.output_mut(|o| o.cursor_icon = cursor);
    }

    /// The transition now: how far the tile has grown to the screen (0–1)
    /// and how opaque it is. Ends it once over.
    fn zoom_progress(&mut self) -> Option<(f32, f32)> {
        let z = self.transition.as_ref()?;
        let x = z.start.elapsed().as_secs_f32();
        let state = if z.out {
            (x < ZOOM_OUT).then(|| (1.0 - ease_in_out(x / ZOOM_OUT), 1.0))
        } else if self.running == Some(z.index) {
            // Grown, then over the screen while the app starts (its window
            // comes on top of it), then fading to the "open" card.
            // (Not while it is what the curtain shows.)
            let held = self.curtain.as_ref().is_some_and(|c| c.up());
            let fade = if held { 0.0 } else { (x - ZOOM_IN.max(SPLASH)) / SPLASH_FADE };
            (fade < 1.0).then(|| (ease_out((x / ZOOM_IN).min(1.0)), 1.0 - fade.clamp(0.0, 1.0)))
        } else {
            None
        };
        if state.is_none() {
            self.transition = None;
            self.transition_tile = None;
            if self.ask.is_none() {
                self.live = None;
            }
        }
        state
    }

    /// The tile of the transition's app, grown by `t` towards the whole screen.
    /// `live`: the app's picture as it plays (zoom out).
    fn draw_zoom(&self, p: &Painter, g: &Grid, screen: Rect, t: f32, alpha: f32, live: Option<&egui::TextureHandle>) {
        let Some(z) = &self.transition else { return };
        let Some(app) = self.app_at(z.index) else { return };
        // Landing (zoom out): the real tile shows through.
        let alpha = if z.out { alpha * smoothstep(t / 0.2) } else { alpha };
        // Its tile, else (not a home tile, scrolled away) one in the middle.
        let from = self.transition_tile.unwrap_or_else(|| g.r(640.0 - TILE_W / 2.0, ROW_Y, TILE_W, TILE_H));
        let k0 = from.width() / TILE_W;
        p.rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha((150.0 * t * alpha) as u8));
        let rect = Rect::from_min_max(from.min.lerp(screen.min, t), from.max.lerp(screen.max, t));
        let pal = theme::tile_palette(app.accent);
        let fill = theme::lerp(theme::FOCUS_FILL, pal.fill, t).gamma_multiply(alpha);
        let stroke = Stroke::new(k0 * 4.0 * (1.0 - t), theme::FOCUS.gamma_multiply(alpha * (1.0 - t)));
        p.rect(rect, Rounding::same(24.0 * k0 * (1.0 - t)), fill, stroke);
        // Zoom out: the app's picture, fading into the tile as it shrinks.
        let picture = if z.out { live.or(z.shot.as_ref()) } else { None };
        let shown = match picture {
            Some(tex) => {
                // Seen playing most of the way; into the tile at the end.
                let a = smoothstep((t - 0.08) / 0.35) * alpha;
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                p.image(tex.id(), rect, uv, Color32::WHITE.gamma_multiply(a));
                a
            }
            None => 0.0,
        };
        let a = alpha * (1.0 - shown);
        if a <= 0.01 {
            return;
        }
        // The icon, from its place in the tile to the middle of the screen.
        let k = k0 + (g.k * 2.2 - k0) * t;
        let center = (from.min + vec2(52.0, 55.0) * k0).lerp(screen.center() - vec2(0.0, g.s(50.0)), t);
        let local = theme::local(center - vec2(52.0, 55.0) * k, k);
        let picture = app.image.as_deref().filter(|_| !icons::is_logo(app.icon)).and_then(|path| self.image(p.ctx(), path));
        match picture {
            Some(tex) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                p.image(tex.id(), local.r(27.0, 30.0, 50.0, 50.0), uv, Color32::WHITE.gamma_multiply(a));
            }
            None => icons::draw(p, &local, app.icon, pal.icon.gamma_multiply(a)),
        }
        let name_a = smoothstep((t - 0.5) / 0.5) * a;
        if name_a > 0.01 {
            let at = center + vec2(0.0, g.s(120.0));
            text(p, at, &app.name, g.s(44.0), true, theme::TEXT.gamma_multiply(name_a), Align2::CENTER_BOTTOM, 0.0);
            if !z.out && self.running == Some(z.index) {
                let time = p.ctx().input(|i| i.time) as f32;
                spinner(p, at + vec2(0.0, g.s(60.0)), g.s(16.0), time, theme::FOCUS.gamma_multiply(name_a));
            }
        }
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui, painter: &Painter, g: &Grid) {
        let ctx = ui.ctx().clone();
        let (crumbs, title, subtitle) = self
            .settings
            .as_ref()
            .map(SettingsPage::titles)
            .unwrap_or_else(|| (vec![tr!("settings.title")], tr!("settings.title"), String::new()));
        let crumbs: Vec<&str> = crumbs.iter().map(String::as_str).collect();
        self.header(painter, g, &crumbs, Some((&title, &subtitle)));
        let input = self.input;
        let clicked = self.settings.as_mut().and_then(|page| page.draw(ui, painter, g, input));
        let submitted = self.settings.as_mut().and_then(|page| page.take_submit(&self.tx, &ctx));
        if let Some(o) = submitted {
            self.settings_outcome(&ctx, o);
        }
        if let Some(idx) = clicked {
            self.input = InputKind::Mouse;
            if let Some(page) = self.settings.as_mut() {
                page.focus_item(idx);
            }
            self.action(&ctx, UiAction::Activate);
        }
        self.footer(painter, g);
        self.draw_toast(painter, g);
        let cursor = if self.input == InputKind::Mouse { CursorIcon::Default } else { CursorIcon::None };
        ctx.output_mut(|o| o.cursor_icon = cursor);
    }

    /// Top bar: shell name, then the menu path when in a sub-menu
    /// ("CONVERGENCE UI › SETTINGS › EXTENSIONS"); clock on the right.
    /// `titles`: big title + subtitle, if the page shows them.
    fn header(&self, p: &Painter, g: &Grid, crumbs: &[&str], titles: Option<(&str, &str)>) {
        p.circle_filled(g.p(77.0, 67.0), g.s(5.0), theme::FOCUS);
        let root_color = if crumbs.is_empty() { theme::TEXT } else { theme::MUTED };
        let mut end = text(p, g.p(93.0, 74.0), &self.labels.room.to_uppercase(), g.s(19.0), true, root_color, Align2::LEFT_BOTTOM, g.s(4.0));
        let at = pos2(end.max.x + g.s(12.0), g.p(0.0, 74.0).y);
        end = text(p, at, &self.version, g.s(13.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        for (i, crumb) in crumbs.iter().enumerate() {
            let last = i + 1 == crumbs.len();
            let sep = text(p, pos2(end.max.x + g.s(10.0), g.p(0.0, 74.0).y), "›", g.s(22.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
            let color = if last { theme::TEXT } else { theme::MUTED };
            let at = pos2(sep.max.x + g.s(10.0), g.p(0.0, 74.0).y);
            end = text(p, at, &crumb.to_uppercase(), g.s(19.0), true, color, Align2::LEFT_BOTTOM, g.s(3.0));
        }
        let now = clock::now();
        text(p, g.p(1208.0, 76.0), &now.hhmm(), g.s(25.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
        text(p, g.p(1208.0 - 90.0, 74.0), &crate::i18n::date(&now), g.s(18.0), false, theme::MUTED.gamma_multiply(0.7), Align2::RIGHT_BOTTOM, 0.0);
        p.line_segment([g.p(72.0, 104.0), g.p(1208.0, 104.0)], Stroke::new(g.s(1.0), theme::LINE));
        if let Some((title, subtitle)) = titles {
            text(p, g.p(72.0, 194.0), title, g.s(56.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
            text(p, g.p(74.0, 238.0), subtitle, g.s(24.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        }
    }

    /// `state`: "Running" / "Closing…" in the corner.
    fn tile(&self, p: &Painter, app: &AppEntry, rect: Rect, t: f32, state: Option<&str>) {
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
        // A site icon, unless the service has a drawn logo (crisper).
        let picture = app.image.as_deref().filter(|_| !icons::is_logo(app.icon)).and_then(|path| self.image(p.ctx(), path));
        match picture {
            Some(tex) => {
                let r = local.r(27.0, 30.0, 50.0, 50.0);
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                p.image(tex.id(), r, uv, Color32::WHITE);
            }
            None => icons::draw(p, &local, app.icon, pal.icon),
        }
        // Long names / subtitles (or long words in some languages) end in "…".
        let room = local.s(TILE_W - 54.0);
        let name = fit(p, &app.name, local.s(29.0), true, room);
        text(p, local.p(27.0, 131.0), &name, local.s(29.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        let subtitle = fit(p, &app.subtitle, local.s(18.0), false, room);
        text(p, local.p(28.0, 168.0), &subtitle, local.s(18.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        let updates = if app.kind == AppKind::Settings { self.settings.as_ref().map_or(0, SettingsPage::updates) } else { 0 };
        if updates > 0 {
            // Extension updates found: the way to them starts here.
            p.circle_filled(local.p(TILE_W - 32.0, 42.0), local.s(7.0), theme::UPDATE);
            let label = tr!("home.updates", n = updates);
            text(p, local.p(TILE_W - 48.0, 48.0), &label, local.s(16.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
        }
        if let Some(state) = state {
            p.circle_filled(local.p(TILE_W - 32.0, 42.0), local.s(6.0), pal.icon);
            text(p, local.p(TILE_W - 46.0, 48.0), state, local.s(16.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
        }
    }

    /// Texture for a tile picture, read once (a missing file is not retried).
    fn image(&self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        let mut cache = self.images.borrow_mut();
        cache
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                let img = image::open(path).ok()?.into_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                Some(ctx.load_texture(path.display().to_string(), color, egui::TextureOptions::LINEAR))
            })
            .clone()
    }

    fn footer(&self, p: &Painter, g: &Grid) {
        p.line_segment([g.p(72.0, 602.0), g.p(1208.0, 602.0)], Stroke::new(g.s(1.0), theme::LINE));
        let (open, back) = if self.running.is_some() {
            (tr!("footer.close_app"), tr!("footer.close_app"))
        } else if self.settings_open {
            (tr!("footer.choose"), self.settings.as_ref().map_or_else(|| tr!("footer.back"), SettingsPage::back_label))
        } else {
            (tr!("footer.open"), tr!("footer.back"))
        };
        let (open, back) = (open.as_str(), back.as_str());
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
                    .unwrap_or_else(|| tr!("footer.controller"))
            }
            InputKind::Keyboard | InputKind::Mouse => {
                let end = keycap(p, g, 72.0, &tr!("key.enter"));
                let e2 = text(p, g.p(end + 12.0, 656.0), open, g.s(22.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
                let bx = (e2.max.x - g.origin.x) / g.k + 40.0;
                let end2 = keycap(p, g, bx, &tr!("key.escape"));
                text(p, g.p(end2 + 12.0, 656.0), back, g.s(22.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
                match &self.pad_name {
                    Some(n) => format!("{} · {n}", tr!("footer.keyboard")),
                    None => tr!("footer.keyboard"),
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

    /// "Quit YouTube?" over the app's dimmed picture: Quit / Back to the app.
    /// `live`: the app's picture as it plays.
    fn draw_ask(&mut self, ui: &egui::Ui, p: &Painter, g: &Grid, screen: Rect, live: Option<&egui::TextureHandle>) {
        let Some(ask) = &self.ask else { return };
        let Some(app) = self.running.and_then(|i| self.app_at(i)) else { return };
        match live.or(ask.shot.as_ref()) {
            Some(tex) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                p.image(tex.id(), screen, uv, Color32::from_gray(255));
                p.rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha(170));
            }
            None => background(p, screen),
        }
        // The time, where the home screen has it.
        text(p, g.p(1208.0, 76.0), &clock::now().hhmm(), g.s(25.0), true, theme::TEXT, Align2::RIGHT_BOTTOM, 0.0);
        let keep = ask.choices.contains(&Choice::KeepOpen);
        // 260 wide each, 20 apart, 40 on the sides.
        let width = 60.0 + 280.0 * ask.choices.len() as f32;
        let card = g.r(640.0 - width / 2.0, 190.0, width, 290.0);
        p.rect(card, Rounding::same(g.s(28.0)), Color32::from_rgb(0x10, 0x1c, 0x2c), Stroke::new(g.s(1.0), theme::LINE));
        let pal = theme::tile_palette(app.accent);
        icons::draw(p, &theme::local(card.min + vec2(g.s(10.0), g.s(10.0)), g.k), app.icon, pal.icon);
        let c = |x: f32, y: f32| pos2(card.min.x + g.s(x), card.min.y + g.s(y));
        text(p, c(110.0, 78.0), &tr!("ask.title", name = app.name), g.s(34.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        let detail = if keep { tr!("ask.detail_keep", name = app.name) } else { tr!("ask.detail", name = app.name) };
        text(p, c(110.0, 114.0), &detail, g.s(19.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);

        let mut clicked = None;
        let mut hovered = None;
        for (n, choice) in ask.choices.iter().enumerate() {
            let label = match choice {
                Choice::KeepOpen => tr!("ask.home"),
                Choice::Quit => tr!("ask.quit"),
                Choice::Back => tr!("ask.back", name = app.name),
            };
            let rect = Rect::from_min_size(c(40.0 + n as f32 * 280.0, 148.0), vec2(g.s(260.0), g.s(64.0)));
            let focused = ask.focus == n;
            let t = ui.ctx().animate_bool_with_time(egui::Id::new(("ask-focus", n)), focused, 0.14);
            let fill = theme::lerp(Color32::from_rgb(0x16, 0x26, 0x38), theme::FOCUS_FILL, t);
            let stroke = Stroke::new(g.s(1.0 + 2.0 * t), theme::lerp(theme::LINE, theme::FOCUS, t));
            p.rect(rect, Rounding::same(g.s(16.0)), fill, stroke);
            let color = if focused { theme::TEXT } else { theme::MUTED };
            let label = fit(p, &label, g.s(22.0), focused, rect.width() - g.s(24.0));
            text(p, rect.center() + vec2(0.0, g.s(10.0)), &label, g.s(22.0), focused, color, Align2::CENTER_BOTTOM, 0.0);
            let resp = ui.interact(rect, egui::Id::new(("ask-button", n)), Sense::click());
            if resp.hovered() && self.input == InputKind::Mouse {
                hovered = Some(n);
            }
            if resp.clicked() {
                clicked = Some(*choice);
            }
        }
        let hint = if self.input == InputKind::Pad { tr!("ask.hint_pad") } else { tr!("ask.hint_keys") };
        text(p, c(40.0, 254.0), &hint, g.s(18.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);

        if let (Some(n), Some(ask)) = (hovered, self.ask.as_mut()) {
            ask.focus = n;
        }
        if let Some(choice) = clicked {
            self.answer(&ui.ctx().clone(), choice);
        }
        let cursor = if self.input == InputKind::Mouse { CursorIcon::Default } else { CursorIcon::None };
        ui.ctx().output_mut(|o| o.cursor_icon = cursor);
    }

    fn overlay(&self, ui: &egui::Ui, p: &Painter, g: &Grid, screen: Rect, index: usize) -> bool {
        let Some(app) = self.app_at(index) else { return false };
        p.rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha(190));
        let card = g.r(300.0, 196.0, 680.0, 300.0);
        p.rect(card, Rounding::same(g.s(28.0)), Color32::from_rgb(0x10, 0x1c, 0x2c), Stroke::new(g.s(1.0), theme::LINE));
        let pal = theme::tile_palette(app.accent);
        icons::draw(p, &theme::local(card.min + vec2(g.s(10.0), g.s(10.0)), g.k), app.icon, pal.icon);

        let starting = self.launched_at.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false);
        let title = if starting { tr!("overlay.starting", name = app.name) } else { tr!("overlay.open", name = app.name) };
        let c = |x: f32, y: f32| pos2(card.min.x + g.s(x), card.min.y + g.s(y));
        text(p, c(110.0, 78.0), &title, g.s(34.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        if starting {
            let t = ui.input(|i| i.time) as f32;
            spinner(p, c(620.0, 64.0), g.s(16.0), t, theme::FOCUS);
            ui.ctx().request_repaint();
        }
        let detail = match app.controller {
            ControllerMode::Keyboard if self.bridge_error.is_none() => tr!("overlay.pad_bridge"),
            ControllerMode::Keyboard => tr!("overlay.pad_unavailable"),
            ControllerMode::Passthrough => tr!("overlay.pad_passthrough"),
        };
        text(p, c(110.0, 118.0), &detail, g.s(20.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
        let how = match app.controller {
            ControllerMode::Keyboard => tr!("overlay.home_how"),
            ControllerMode::Passthrough => tr!("overlay.home_how_passthrough"),
        };
        text(p, c(110.0, 168.0), &tr!("overlay.home_title"), g.s(20.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        text(p, c(110.0, 198.0), &how, g.s(19.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);

        // "A  Close the app and go back" — also clickable.
        let center = c(128.0, 254.0);
        p.circle(center, g.s(18.0), theme::BTN_A.fill, Stroke::new(g.s(1.0), theme::BTN_A.stroke));
        text(p, center + vec2(0.0, g.s(7.0)), "A", g.s(20.0), true, theme::BTN_A.text, Align2::CENTER_BOTTOM, 0.0);
        let label = text(p, c(160.0, 262.0), &tr!("overlay.close"), g.s(22.0), false, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        let hit = Rect::from_min_max(center - vec2(g.s(24.0), g.s(24.0)), label.max + vec2(g.s(12.0), g.s(8.0)));
        ui.interact(hit, egui::Id::new("overlay-close"), Sense::click()).clicked()
    }
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.cover_screen(ctx);
        if let Some(o) = self.settings.as_mut().and_then(SettingsPage::tick) {
            self.settings_outcome(ctx, o);
        }
        self.drain_events(ctx);
        self.background_update_check(ctx);
        self.poll_app(ctx);
        self.poll_kept();
        self.poll_power_off(ctx);
        if self.closing.is_some() && self.shared.supervisor.try_lock().is_ok_and(|mut s| !s.is_closing()) {
            self.closing = None;
        }
        // Phones can play on the TV only while nothing else is on screen.
        self.spotify.sync(self.prefs.prefs.spotify_connect && self.running.is_none());
        if self.restart && self.running.is_none() {
            // main() starts the new version once the window is closed.
            self.restart = false;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        self.keyboard(ctx);
        egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| self.draw(ui));
        // Repaint for the clock / toast / app polling; otherwise egui sleeps.
        let next = if self.show_at.is_some() || self.kept.iter().any(|k| k.hide_at.is_some()) {
            50
        } else if self.running.is_some() || self.closing.is_some() || !self.leaving.is_empty() {
            400
        } else if self.toast.is_some() {
            250
        } else {
            1000
        };
        ctx.request_repaint_after(Duration::from_millis(next));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = theme::BG_BOTTOM;
        [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shared.go_home();
        // Closed for good before leaving (logins are saved on a clean close).
        let mut supervisor = self.shared.supervisor.lock().unwrap();
        supervisor.close_all_background(crate::wmclose::request_close);
        supervisor.wait_closing();
        drop(supervisor);
        self.spotify.shutdown();
        let _ = std::fs::remove_file(convergence_core::paths::socket_path());
        let _ = std::fs::remove_file(convergence_core::paths::background_socket_path());
    }
}

// ── drawing helpers ─────────────────────────────────────────────────────

/// Turn the computer off, as the user of the session (systemd allows it
/// without a password, unless someone else is logged in).
fn power_off() -> Result<(), String> {
    let out = std::process::Command::new("systemctl")
        .args(["--no-ask-password", "poweroff"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(err.lines().next().unwrap_or("systemctl poweroff").to_string())
}

/// What the pad does in `app`.
fn pad_mode(app: &AppEntry) -> Mode {
    match app.controller {
        ControllerMode::Keyboard => Mode::Keyboard { back: app.back },
        ControllerMode::Passthrough => Mode::Passthrough,
    }
}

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
/// A language's own name ("Deutsch"), else its code.
fn language_name(code: &str) -> String {
    crate::i18n::available().into_iter().find(|(c, _)| c == code).map_or_else(|| code.to_string(), |(_, n)| n)
}

/// `s`, cut with "…" so that it is at most `max_w` wide.
fn fit(p: &Painter, s: &str, size: f32, bold: bool, max_w: f32) -> String {
    let family = if bold { FontFamily::Name(fonts::BOLD.into()) } else { FontFamily::Proportional };
    let width = |t: &str| p.layout_no_wrap(t.to_string(), FontId::new(size, family.clone()), Color32::WHITE).size().x;
    if width(s) <= max_w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    // Longest prefix that fits with the ellipsis.
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let t: String = chars[..mid].iter().collect::<String>().trim_end().to_string() + "…";
        if width(&t) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>().trim_end().trim_end_matches(',').to_string() + "…"
}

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

fn ease_out(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(3)
}

fn ease_in_out(x: f32) -> f32 {
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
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
