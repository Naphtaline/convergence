//! Settings screens:
//!
//! ```text
//! Settings (menu of sections)
//! ├─ Display: home screen layout (row / grid)
//! ├─ Resolution: the TV's modes; one picked is kept only if confirmed
//! ├─ Language: the interface language (built-in ones + locales/*.toml)
//! │  └─ Add: a list of languages; one picked becomes a file to translate
//! ├─ System apps: built-in ones (Steam: installed → hide / show, not
//! │  installed → install); added programs can be removed
//! │  └─ Add: a field filtering the installed programs as it is typed
//! ├─ Web apps: every web app tile; added ones can be removed,
//! │  config.toml ones hidden / shown again
//! │  └─ Add: one field — a link, optionally after a name
//! ├─ Spotify Connect: the TV as a Spotify device for phones while no app
//! │  is open (spotifyd, downloaded on demand), on / off
//! ├─ Browser extensions: check for updates, installed extensions
//! │  └─ Add: one field — a name searches the Chrome Web Store,
//! │     a link / id / GitHub "owner/repo" installs directly
//! ├─ Software update: new releases of Convergence (GitHub), installed
//! │  with a progress bar, then the shell restarts into the new version
//! ├─ Terminal: opens one (not a page)
//! └─ Turn off: the computer, after a second A (not a page)
//! ```
//!
//! Every page is a vertical list driven by the pad (up/down, A, B), the
//! keyboard or the mouse. Network work runs on short-lived threads that
//! report back through the UI channel ([`UiEvent::Extension`]).

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use convergence_core::apps::{Accent, AppEntry, AppKind};
use convergence_core::input::{Dir, UiAction};
use convergence_core::nav::{Layout, GRID_COLUMNS};
use eframe::egui::{self, vec2, Align2, Color32, FontId, Key, Painter, Rect, Rounding, Sense, Stroke};

use super::theme::{self, Grid};
use super::{spinner, text, InputKind};
use crate::display::{self, Mode};
use crate::extensions::{self, Extension, Installed, Release, SearchResult, Source, UserInput};
use crate::selfupdate;
use crate::spotify;
use crate::state::UiEvent;
use crate::systemapps::{self, DesktopApp, Found, Installer, SystemApp, UpdateSource, UserSystemApp};
use crate::webapps::{self, Saved, UserWebApp};

const LEFT: f32 = 72.0;
const WIDTH: f32 = 1136.0;
const LIST_Y: f32 = 262.0;
const ROW_H: f32 = 62.0;
const ROW_GAP: f32 = 10.0;
const VISIBLE_ROWS: usize = 4;
const FIELD_ID: &str = "settings-extension-field";
const WEB_FIELD_ID: &str = "settings-webapp-field";
const SYS_FIELD_ID: &str = "settings-system-field";
/// Programs listed under the field at most.
const MAX_SUGGESTIONS: usize = 60;

/// Result of a worker thread.
#[derive(Debug)]
pub enum ExtEvent {
    Checked { id: String, result: Result<Release, String>, then_install: bool },
    Installed { id: String, result: Result<Installed, String> },
    Searched { query: String, result: Result<Vec<SearchResult>, String> },
    /// Publisher name of a search result (fetched after the results show).
    Publisher { store_id: String, name: Option<String> },
    /// Icon of a web app tile just added.
    WebIcon { id: String, result: Result<crate::siteicon::SiteIcon, String> },
    /// A built-in system app (Steam) finished installing.
    SystemInstalled { id: String, result: Result<(), String> },
    /// Native apps with an update waiting (ids of System apps rows); `failed`:
    /// a lookup failed (offline).
    AppUpdates { found: Vec<(String, UpdateSource)>, failed: bool },
    /// A native app finished updating.
    AppUpdated { id: String, result: Result<(), String> },
    /// Convergence's newest release, when newer than this one.
    ShellRelease(Result<Option<selfupdate::Release>, String>),
    /// Bytes of the Convergence update downloaded so far.
    ShellProgress(u64),
    /// The update is downloaded and checked: being installed.
    ShellInstalling,
    /// The update is installed (the shell then restarts).
    ShellInstalled(Result<(), String>),
    /// spotifyd downloaded: the version installed, None if already the latest.
    Spotify(Result<Option<String>, String>),
}

/// Settings › Spotify Connect (see [`crate::spotify`]).
struct SpotifyState {
    enabled: bool,
    /// What phones list (the room's name).
    name: String,
    dir: PathBuf,
    program: Option<PathBuf>,
    /// Installed from here (None: not, or a spotifyd of the system).
    version: Option<String>,
    /// Downloading; `true`: turn it on once installed.
    busy: Option<bool>,
    error: Option<String>,
}

impl SpotifyState {
    fn new(dir: PathBuf) -> SpotifyState {
        let mut s =
            SpotifyState { enabled: false, name: String::new(), dir, program: None, version: None, busy: None, error: None };
        s.refresh();
        s
    }

    /// Installed or removed meanwhile?
    fn refresh(&mut self) {
        self.program = spotify::find(&self.dir);
        self.version = spotify::installed_version(&self.dir);
    }
}

/// Settings › Software update.
#[derive(Debug, Clone)]
enum Shell {
    /// Not checked yet (or the start-up check failed).
    Idle,
    Checking,
    UpToDate,
    Available(selfupdate::Release),
    /// Bytes downloaded so far.
    Downloading(selfupdate::Release, u64),
    Installing(selfupdate::Release),
    Restarting(selfupdate::Release),
    /// The error, and the release to try again (None: the check failed).
    Failed(String, Option<selfupdate::Release>),
}

impl Shell {
    fn busy(&self) -> bool {
        matches!(self, Shell::Checking | Shell::Downloading(..) | Shell::Installing(_) | Shell::Restarting(_))
    }
}

/// How long "Restarting…" shows before the shell restarts.
const RESTART_DELAY: Duration = Duration::from_millis(1500);

/// A built-in system app and whether it is here.
struct Builtin {
    app: &'static SystemApp,
    found: Option<Found>,
    installing: bool,
    /// config.toml already has a tile for it: nothing to do here.
    in_config: bool,
}

/// A program tile from config.toml: listed under System apps, it can be
/// hidden from the home screen (its id in `hidden`), not deleted.
struct ConfigProgram {
    id: String,
    name: String,
    command: Vec<String>,
}

#[derive(Debug, Clone)]
enum Status {
    /// Not checked yet.
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Installing,
    Error(String),
}

struct Row {
    ext: Extension,
    status: Status,
}

impl Row {
    fn busy(&self) -> bool {
        matches!(self.status, Status::Checking | Status::Installing)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Menu = 0,
    Display = 1,
    Extensions = 2,
    Add = 3,
    WebApps = 4,
    AddWeb = 5,
    Language = 6,
    AddLanguage = 7,
    SystemApps = 8,
    AddSystem = 9,
    Resolution = 10,
    Update = 11,
    Spotify = 12,
}

/// Menu entries, in order. The terminal, then turning off, come after them
/// (not pages).
const MENU: [Page; 8] = [
    Page::Display,
    Page::Resolution,
    Page::Language,
    Page::SystemApps,
    Page::WebApps,
    Page::Spotify,
    Page::Extensions,
    Page::Update,
];

const TERMINAL: usize = MENU.len();
const POWER_OFF: usize = MENU.len() + 1;

/// A resolution being tried: switched back unless kept in time (a TV that
/// can't show it would otherwise stay black).
struct Trial {
    previous: Mode,
    chosen: Mode,
    until: Instant,
}

/// How long a new resolution waits to be kept.
const TRIAL: Duration = Duration::from_secs(15);

/// "1920 × 1080".
fn mode_label(m: &Mode) -> String {
    format!("{} × {}", m.width, m.height)
}

/// State of the name search on the add page.
enum Search {
    None,
    Running(String),
    Done(String, Vec<SearchResult>),
    Failed(String),
}

/// One line of a page, ready to draw.
struct Item {
    title: String,
    detail: String,
    status: String,
    color: Color32,
    strong: bool,
    busy: bool,
    button: bool,
    /// Draw a check mark after the status (the font has no ✓ glyph).
    check: bool,
    /// Shown after the title, lighter ("by Ajay").
    byline: String,
    /// Orange dot after the title: an update waits down this way.
    dot: bool,
}

impl Item {
    fn new(title: impl Into<String>, detail: impl Into<String>) -> Item {
        Item {
            title: title.into(),
            detail: detail.into(),
            status: String::new(),
            color: theme::MUTED,
            strong: false,
            busy: false,
            button: false,
            check: false,
            byline: String::new(),
            dot: false,
        }
    }

    /// Opens a page or runs a command: violet, with a "›".
    fn button(title: &str, detail: &str) -> Item {
        Item { status: "›".into(), button: true, ..Item::new(title, detail) }
    }
}

pub struct SettingsPage {
    page: Page,
    /// Focused item, per page.
    focus: [usize; 13],
    layout: Layout,
    /// Built-in system apps (Steam), installed or not.
    builtin: Vec<Builtin>,
    installer: Option<Installer>,
    /// Programs added as tiles.
    system_apps: Vec<UserSystemApp>,
    /// Installed programs (.desktop entries), read when the Add page opens.
    desktop_apps: Vec<DesktopApp>,
    /// Programs that already have a home tile.
    home_keys: std::collections::HashSet<String>,
    sys_field: String,
    /// Tiles added from a link (Applications web), and every tile id in use
    /// (a new tile must not share another's browser profile).
    webapps: Vec<UserWebApp>,
    /// Web app tiles from config.toml: listed too; they can be hidden from
    /// the home screen (their ids in `hidden`), not deleted.
    config_webapps: Vec<UserWebApp>,
    config_programs: Vec<ConfigProgram>,
    hidden: Vec<String>,
    taken_ids: Vec<String>,
    /// "Add a web app" field.
    web_field: String,
    web_error: Option<String>,
    /// Web app row (0 = first listed site) waiting for a second A to be
    /// removed / hidden.
    confirm_remove: Option<usize>,
    rows: Vec<Row>,
    dir: PathBuf,
    /// Browser tiles load every installed extension; web apps only theirs.
    browser_tiles: Vec<String>,
    webapp_tiles: Vec<(String, Vec<String>)>,
    /// "Add an extension" text field.
    field: String,
    field_error: Option<String>,
    /// The field has (or should get) the keyboard.
    edit_field: bool,
    /// Enter was pressed in the field during the last frame.
    pending_submit: bool,
    search: Search,
    /// Extensions being checked in the background (start-up check): no
    /// messages, and a failure (offline) leaves them unchecked.
    quiet: Vec<String>,
    quiet_failed: bool,
    /// Web apps whose icon is being fetched.
    fetching_icons: Vec<String>,
    /// … of which these at start-up: no message if the site has none.
    quiet_icons: Vec<String>,
    /// A worker result that changes the launcher (see [`take_outcome`]).
    outcome: Option<Outcome>,
    /// Command of Settings › Terminal (looked up when Settings opens).
    terminal: Option<Vec<String>>,
    /// The TV output and its resolutions (read again on each visit).
    screen: Option<display::Output>,
    trial: Option<Trial>,
    /// System apps with an update waiting (row id, where it comes from).
    app_updates: Vec<(String, UpdateSource)>,
    app_checking: bool,
    /// Ids of the apps being updated.
    app_updating: Vec<String>,
    /// Version of the convergence package (None: built from source).
    installed: Option<String>,
    shell: Shell,
    /// The Convergence check is the start-up one: no messages.
    shell_quiet: bool,
    /// When to restart into the update just installed.
    restart_at: Option<Instant>,
    spotify: SpotifyState,
}

/// What the launcher should do after a settings action.
pub enum Outcome {
    Stay,
    Close,
    Toast(String, bool),
    SetLayout(Layout),
    /// Switch the interface to this language code.
    SetLanguage(String),
    /// Create a language file for this code (from [`crate::i18n::CANDIDATES`]).
    AddLanguage(String),
    /// The added web apps changed: save them and rebuild the home tiles.
    WebApps(Saved, String),
    /// Open this app (not a home tile): the terminal.
    Launch(AppEntry),
    /// The screen resolution changed: cover the new screen (and show this).
    ScreenChanged(Option<(String, bool)>),
    /// Keep this resolution ("" for the native one) in the preferences.
    SaveResolution(String, String),
    /// Convergence was updated: close, to start again as the new version
    /// (once no app is running).
    Restart,
    /// Turn the computer off.
    PowerOff,
    /// Spotify Connect turned on / off: save it (and show this, if any).
    SetSpotify(bool, String),
}

impl SettingsPage {
    /// `apps`: the home tiles; `config_apps`: those of config.toml, hidden ones included.
    pub fn open(
        dir: &Path,
        sources: &[Source],
        apps: &[AppEntry],
        config_apps: &[AppEntry],
        saved: &Saved,
        layout: Layout,
    ) -> SettingsPage {
        let rows = extensions::scan(dir, sources).into_iter().map(|ext| Row { ext, status: Status::Idle }).collect();
        let browser_tiles =
            apps.iter().filter(|a| matches!(a.kind, AppKind::Browser { .. })).map(|a| a.name.clone()).collect();
        let webapp_tiles = apps
            .iter()
            .filter(|a| matches!(a.kind, AppKind::WebApp { .. }) && !a.extensions.is_empty())
            .map(|a| (a.name.clone(), a.extensions.clone()))
            .collect();
        SettingsPage {
            page: Page::Menu,
            focus: [0; 13],
            layout,
            builtin: {
                let keys = systemapps::keys_of(config_apps);
                systemapps::CATALOGUE
                    .iter()
                    .map(|app| Builtin {
                        app,
                        found: systemapps::find(app),
                        installing: false,
                        in_config: config_apps.iter().any(|a| a.id == app.id)
                            || keys.iter().any(|k| systemapps::is_builtin_program(app, k)),
                    })
                    .collect()
            },
            installer: systemapps::installer(),
            system_apps: saved.system.clone(),
            desktop_apps: Vec::new(),
            home_keys: systemapps::keys_of(apps),
            sys_field: String::new(),
            webapps: saved.apps.clone(),
            hidden: saved.hidden.clone(),
            config_webapps: config_apps
                .iter()
                .filter_map(|a| match &a.kind {
                    AppKind::WebApp { url, .. } => {
                        Some(UserWebApp { id: a.id.clone(), name: a.name.clone(), url: url.clone(), icon: None, color: None })
                    }
                    _ => None,
                })
                .collect(),
            config_programs: config_apps
                .iter()
                .filter_map(|a| match &a.kind {
                    AppKind::Native { command } => {
                        Some(ConfigProgram { id: a.id.clone(), name: a.name.clone(), command: command.clone() })
                    }
                    _ => None,
                })
                .collect(),
            taken_ids: apps.iter().chain(config_apps).map(|a| a.id.clone()).collect(),
            web_field: String::new(),
            web_error: None,
            confirm_remove: None,
            rows,
            dir: dir.to_path_buf(),
            browser_tiles,
            webapp_tiles,
            field: String::new(),
            field_error: None,
            edit_field: false,
            pending_submit: false,
            search: Search::None,
            quiet: Vec::new(),
            quiet_failed: false,
            fetching_icons: Vec::new(),
            quiet_icons: Vec::new(),
            outcome: None,
            terminal: crate::terminal::command(),
            screen: display::output(),
            trial: None,
            app_updates: Vec::new(),
            app_checking: false,
            app_updating: Vec::new(),
            installed: selfupdate::installed_version(),
            shell: Shell::Idle,
            shell_quiet: false,
            restart_at: None,
            spotify: SpotifyState::new(spotify::dir()),
        }
    }

    /// Spotify Connect's preference, and the name phones list.
    pub fn set_spotify(&mut self, enabled: bool, name: &str) {
        self.spotify.enabled = enabled;
        self.spotify.name = name.to_string();
    }

    /// What a background result asks of the launcher (saving the tiles…).
    pub fn take_outcome(&mut self) -> Option<Outcome> {
        self.outcome.take()
    }

    /// Start-up: fetch the icon of added web apps that have none (added
    /// before icons existed, offline at the time, or file deleted).
    pub fn fetch_missing_icons(&mut self, tx: &Sender<UiEvent>, ctx: &egui::Context) {
        let missing: Vec<UserWebApp> = self
            .webapps
            .iter()
            .filter(|w| !self.fetching_icons.contains(&w.id))
            .filter(|w| w.icon.as_deref().map_or(true, |p| !Path::new(p).exists()))
            .cloned()
            .collect();
        for app in missing {
            self.quiet_icons.push(app.id.clone());
            self.fetch_icon(&app, tx, ctx);
        }
    }

    fn fetch_icon(&mut self, app: &UserWebApp, tx: &Sender<UiEvent>, ctx: &egui::Context) {
        self.fetching_icons.push(app.id.clone());
        let (id, url, tx, ctx) = (app.id.clone(), app.url.clone(), tx.clone(), ctx.clone());
        worker(move || {
            let result = crate::siteicon::fetch(&url, &convergence_core::paths::icons_dir(), &id);
            let _ = tx.send(UiEvent::Extension(ExtEvent::WebIcon { id, result }));
            ctx.request_repaint();
        });
    }

    /// Check every installed extension for updates without any message:
    /// the result only shows as dots (Settings tile, menu, rows).
    pub fn check_updates_quietly(&mut self, tx: &Sender<UiEvent>, ctx: &egui::Context) {
        self.quiet_failed = false;
        for i in 0..self.rows.len() {
            let r = &self.rows[i];
            if r.ext.source.is_some() && r.ext.installed.is_some() && !r.busy() {
                self.quiet.push(r.ext.id.clone());
                self.check(i, false, tx, ctx);
            }
        }
        self.check_app_updates(tx, ctx);
        if matches!(self.shell, Shell::Idle) {
            self.check_shell(true, tx, ctx);
        }
    }

    /// Look for a newer Convergence on GitHub; `quiet`: the start-up check
    /// (a dot if there is one, nothing else).
    fn check_shell(&mut self, quiet: bool, tx: &Sender<UiEvent>, ctx: &egui::Context) {
        if self.shell.busy() {
            return;
        }
        self.shell = Shell::Checking;
        self.shell_quiet = quiet;
        let installed = self.installed.clone();
        let (tx, ctx) = (tx.clone(), ctx.clone());
        worker(move || {
            let result = selfupdate::check(installed.as_deref());
            let _ = tx.send(UiEvent::Extension(ExtEvent::ShellRelease(result)));
            ctx.request_repaint();
        });
    }

    /// Download, check and install `rel`, reporting progress.
    fn start_shell_update(&mut self, rel: selfupdate::Release, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        if !selfupdate::can_install() {
            self.shell = Shell::Failed(tr!("update.no_helper"), Some(rel));
            return Outcome::Stay;
        }
        self.shell = Shell::Downloading(rel.clone(), 0);
        let (tx, ctx) = (tx.clone(), ctx.clone());
        worker(move || {
            let send = |ev| {
                let _ = tx.send(UiEvent::Extension(ev));
                ctx.request_repaint();
            };
            let dir = selfupdate::download_dir();
            let result = selfupdate::download(&rel, &dir, |n| send(ExtEvent::ShellProgress(n))).and_then(|deb| {
                send(ExtEvent::ShellInstalling);
                selfupdate::install(&deb)
            });
            let _ = std::fs::remove_dir_all(&dir);
            send(ExtEvent::ShellInstalled(result));
        });
        Outcome::Stay
    }

    /// The Software update menu line.
    fn shell_summary(&self) -> String {
        let version = selfupdate::current_label(self.installed.as_deref());
        match &self.shell {
            Shell::Idle => tr!("update.version", version = version),
            Shell::Checking => tr!("update.checking"),
            Shell::UpToDate => tr!("update.up_to_date_detail", version = version),
            Shell::Available(r) => tr!("update.available_detail", version = r.version),
            Shell::Downloading(r, done) => {
                tr!("update.downloading_detail", version = r.version, percent = percent(*done, r.size))
            }
            Shell::Installing(_) => tr!("update.installing"),
            Shell::Restarting(_) => tr!("update.restarting"),
            Shell::Failed(e, _) => e.clone(),
        }
    }

    /// The one row of Software update: check, or update.
    fn update_items(&self, focused: bool) -> Vec<Item> {
        let a = |item: &mut Item, key: &str| {
            if focused {
                item.status = tr!(key);
                item.color = theme::FOCUS;
                item.strong = true;
            }
        };
        let mut item = match &self.shell {
            Shell::Idle | Shell::Failed(_, None) => {
                let mut item = Item::new(tr!("update.check"), tr!("update.check_detail"));
                a(&mut item, "update.a_check");
                item
            }
            Shell::Checking => {
                let mut item = Item::new(tr!("update.check"), tr!("update.check_detail"));
                item.status = tr!("update.checking");
                item.busy = true;
                item
            }
            Shell::UpToDate => {
                let mut item = Item::new(tr!("update.check"), tr!("update.check_detail"));
                item.status = tr!("update.up_to_date");
                item.color = theme::FOCUS;
                item.check = true;
                a(&mut item, "update.a_check");
                item
            }
            Shell::Available(r) | Shell::Failed(_, Some(r)) => {
                let title = match self.shell {
                    Shell::Available(_) => tr!("update.install", version = r.version),
                    _ => tr!("update.retry", version = r.version),
                };
                let mut item = Item::new(title, release_detail(r));
                item.dot = true;
                item.status = tr!("update.available");
                a(&mut item, "update.a_update");
                item
            }
            Shell::Downloading(r, _) | Shell::Installing(r) | Shell::Restarting(r) => {
                let mut item = Item::new(tr!("update.install", version = r.version), release_detail(r));
                item.status = tr!(match self.shell {
                    Shell::Downloading(..) => "update.downloading",
                    Shell::Installing(_) => "update.installing",
                    _ => "update.restarting",
                });
                item.busy = true;
                item
            }
        };
        item.button = true;
        vec![item]
    }

    /// Ask Flatpak / apt about the installed system apps (no messages).
    fn check_app_updates(&mut self, tx: &Sender<UiEvent>, ctx: &egui::Context) {
        if self.app_checking {
            return;
        }
        let targets: Vec<(String, Vec<String>)> = self
            .builtin
            .iter()
            .filter_map(|b| b.found.as_ref().map(|f| (b.app.id.to_string(), systemapps::command(b.app, f))))
            .chain(self.system_apps.iter().map(|a| (a.id.clone(), a.command.clone())))
            .collect();
        if targets.is_empty() {
            return;
        }
        self.app_checking = true;
        let (tx, ctx) = (tx.clone(), ctx.clone());
        worker(move || {
            let (found, failed) = systemapps::check_updates(&targets);
            let _ = tx.send(UiEvent::Extension(ExtEvent::AppUpdates { found, failed }));
            ctx.request_repaint();
        });
    }

    fn app_update(&self, id: &str) -> Option<&UpdateSource> {
        self.app_updates.iter().find(|(i, _)| i == id).map(|(_, s)| s)
    }

    fn app_name(&self, id: &str) -> String {
        match self.builtin.iter().find(|b| b.app.id == id) {
            Some(b) => b.app.name.to_string(),
            None => self.system_apps.iter().find(|a| a.id == id).map_or(id.to_string(), |a| a.name.clone()),
        }
    }

    /// A on a system app with an update: install it.
    fn start_app_update(&mut self, id: &str, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        let Some(source) = self.app_update(id).cloned() else { return Outcome::Stay };
        if self.app_updating.iter().any(|u| u == id) {
            return Outcome::Stay;
        }
        self.app_updating.push(id.to_string());
        let name = self.app_name(id);
        let (id, tx, ctx) = (id.to_string(), tx.clone(), ctx.clone());
        worker(move || {
            let result = systemapps::update(&source);
            let _ = tx.send(UiEvent::Extension(ExtEvent::AppUpdated { id, result }));
            ctx.request_repaint();
        });
        Outcome::Toast(tr!("system.updating_toast", name = name), false)
    }

    /// The update dot and status of a System apps row.
    fn mark_update(&self, item: &mut Item, id: &str, focused: bool, confirming: bool) {
        if self.app_updating.iter().any(|u| u == id) {
            item.status = tr!("system.updating");
            item.color = theme::MUTED;
            item.strong = false;
            item.check = false;
            item.busy = true;
        } else if self.app_update(id).is_some() {
            item.dot = true;
            if !confirming {
                item.check = false;
                item.status = if focused { tr!("system.a_update") } else { tr!("system.update_available") };
                item.color = if focused { theme::FOCUS } else { theme::MUTED };
                item.strong = focused;
            }
        }
    }

    /// True once, after a quiet check where some lookups failed.
    pub fn take_quiet_failure(&mut self) -> bool {
        self.quiet.is_empty()
            && !self.app_checking
            && !matches!(self.shell, Shell::Checking)
            && std::mem::take(&mut self.quiet_failed)
    }

    /// Updates ready to install: extensions and system apps.
    pub fn updates(&self) -> usize {
        self.ext_updates() + self.app_updates.len() + usize::from(matches!(self.shell, Shell::Available(_)))
    }

    fn ext_updates(&self) -> usize {
        self.rows.iter().filter(|r| matches!(r.status, Status::Available(_))).count()
    }

    /// Keep what an older page learned (updates found, up to date) for the
    /// extensions still installed at the same version.
    pub fn carry_over(&mut self, old: &SettingsPage) {
        for row in &mut self.rows {
            let Some(prev) = old.rows.iter().find(|r| r.ext.id == row.ext.id) else { continue };
            let same = prev.ext.installed.as_ref().map(|i| &i.version) == row.ext.installed.as_ref().map(|i| &i.version);
            if same && matches!(prev.status, Status::Available(_) | Status::UpToDate) {
                row.status = prev.status.clone();
            }
        }
        let ids: Vec<String> = self
            .builtin
            .iter()
            .filter(|b| b.found.is_some())
            .map(|b| b.app.id.to_string())
            .chain(self.system_apps.iter().map(|a| a.id.clone()))
            .collect();
        self.app_updates = old.app_updates.iter().filter(|(id, _)| ids.contains(id)).cloned().collect();
        // A Convergence update keeps going (its events come to this page).
        self.shell = old.shell.clone();
        self.shell_quiet = old.shell_quiet;
        self.restart_at = old.restart_at;
        // A spotifyd download keeps going too.
        self.spotify.busy = old.spotify.busy;
    }

    pub fn busy(&self) -> bool {
        self.rows.iter().any(Row::busy)
            || matches!(self.search, Search::Running(_))
            || !self.fetching_icons.is_empty()
            || crate::translate::any_running()
            || self.builtin.iter().any(|b| b.installing)
            || self.app_checking
            || !self.app_updating.is_empty()
            || self.shell.busy()
            || self.spotify.busy.is_some()
    }

    /// Breadcrumb (after the shell's name), page title and subtitle.
    pub fn titles(&self) -> (Vec<String>, String, String) {
        let crumbs = |keys: &[&str]| keys.iter().map(|k| tr!(k)).collect::<Vec<_>>();
        let (path, title, subtitle) = match self.page {
            Page::Menu => (crumbs(&["settings.title"]), "settings.title", "settings.subtitle"),
            Page::Display => (crumbs(&["settings.title", "display.title"]), "display.title", "display.subtitle"),
            Page::Resolution => {
                (crumbs(&["settings.title", "resolution.title"]), "resolution.title", "resolution.subtitle")
            }
            Page::Update => (crumbs(&["settings.title", "update.title"]), "update.title", "update.subtitle"),
            Page::Spotify => (crumbs(&["settings.title", "spotify.title"]), "spotify.title", "spotify.subtitle"),
            Page::Language => (crumbs(&["settings.title", "language.title"]), "language.title", "language.subtitle"),
            Page::AddLanguage => {
                (crumbs(&["settings.title", "language.title", "common.add"]), "language.add_title", "language.add_subtitle")
            }
            Page::Extensions => (crumbs(&["settings.title", "ext.crumb"]), "ext.title", "ext.subtitle"),
            Page::Add => (crumbs(&["settings.title", "ext.crumb", "common.add"]), "ext_add.title", "ext_add.subtitle"),
            Page::WebApps => (crumbs(&["settings.title", "web.title"]), "web.title", "web.subtitle"),
            Page::AddWeb => (crumbs(&["settings.title", "web.title", "common.add"]), "web_add.title", "web_add.subtitle"),
            Page::SystemApps => (crumbs(&["settings.title", "system.title"]), "system.title", "system.subtitle"),
            Page::AddSystem => {
                (crumbs(&["settings.title", "system.title", "common.add"]), "system_add.title", "system_add.subtitle")
            }
        };
        (path, tr!(title), tr!(subtitle))
    }

    pub fn back_label(&self) -> String {
        tr!(if self.page == Page::Menu { "footer.back_home" } else { "footer.back" })
    }

    /// Open on the Language page, on the language in use (after a switch).
    pub fn show_language(&mut self) {
        self.go(Page::Language);
    }

    /// Back on the Language page, on `code` (a language just added).
    pub fn show_added_language(&mut self, code: &str) {
        self.go(Page::Language);
        if let Some(i) = crate::i18n::available().iter().position(|(c, _)| c == code) {
            self.set_focus(i);
        }
    }

    /// Languages that can still be added.
    fn addable_languages(&self) -> Vec<(&'static str, &'static str)> {
        let have = crate::i18n::available();
        crate::i18n::CANDIDATES.iter().copied().filter(|(c, _)| !have.iter().any(|(h, _)| h == c)).collect()
    }

    /// Rows listed on the extensions page: installed, being installed, or failed.
    fn listed_rows(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|&i| {
                let r = &self.rows[i];
                r.ext.installed.is_some() || r.busy() || matches!(r.status, Status::Error(_))
            })
            .collect()
    }

    fn used_by(&self, id: &str) -> Vec<String> {
        let mut names = self.browser_tiles.clone();
        names.extend(self.webapp_tiles.iter().filter(|(_, ids)| ids.iter().any(|x| x == id)).map(|(n, _)| n.clone()));
        names
    }

    fn results(&self) -> &[SearchResult] {
        match &self.search {
            Search::Done(_, r) => r,
            _ => &[],
        }
    }

    fn len(&self) -> usize {
        match self.page {
            Page::Menu => POWER_OFF + 1,
            Page::Display => 2,
            Page::Resolution => self.screen.as_ref().map_or(1, |o| o.modes.len().max(1)),
            Page::Update => 1,
            // On / off, then spotifyd's version if installed from here.
            Page::Spotify => 1 + usize::from(self.spotify.version.is_some()),
            // The languages, then "Add a language…".
            Page::Language => crate::i18n::available().len() + 1,
            Page::AddLanguage => self.addable_languages().len(),
            Page::WebApps => 1 + self.config_webapps.len() + self.webapps.len(),
            Page::AddWeb => 1,
            Page::SystemApps => 1 + self.builtin.len() + self.config_programs.len() + self.system_apps.len(),
            Page::AddSystem => 1 + self.suggestions().len(),
            Page::Extensions => 2 + self.listed_rows().len(),
            Page::Add => 1 + self.results().len(),
        }
    }

    fn focus(&self) -> usize {
        self.focus[self.page as usize].min(self.len().saturating_sub(1))
    }

    fn set_focus(&mut self, idx: usize) {
        self.focus[self.page as usize] = idx.min(self.len().saturating_sub(1));
    }

    pub fn focus_item(&mut self, idx: usize) {
        self.set_focus(idx);
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.edit_field = false;
        self.confirm_remove = None;
        if page == Page::SystemApps {
            // Installed or removed outside meanwhile?
            for b in self.builtin.iter_mut().filter(|b| !b.installing) {
                b.found = systemapps::find(b.app);
            }
            self.installer = systemapps::installer();
        }
        if page == Page::Spotify {
            self.spotify.refresh();
        }
        if page == Page::AddSystem && self.desktop_apps.is_empty() {
            self.desktop_apps = systemapps::scan();
        }
        if page == Page::Resolution {
            // The TV may have been changed meanwhile; start on the mode in use.
            self.screen = display::output();
            self.set_focus(self.screen.as_ref().and_then(|o| o.current).unwrap_or(0));
        }
        if page == Page::Display {
            // Start on the layout in use, like the home screen starts on a tile.
            self.set_focus(layout_index(self.layout));
        }
        if page == Page::Language {
            // A language file may have been added or edited meanwhile.
            if let Some(w) = crate::i18n::reload().into_iter().next() {
                self.outcome = Some(Outcome::Toast(w, true));
            }
            let current = crate::i18n::current();
            self.set_focus(crate::i18n::available().iter().position(|(c, _)| *c == current).unwrap_or(0));
        }
        if page == Page::Extensions {
            // Follow the dots: straight to the first extension to update.
            let listed = self.listed_rows();
            if let Some(n) = listed.iter().position(|&i| matches!(self.rows[i].status, Status::Available(_))) {
                self.set_focus(2 + n);
            }
        }
    }

    // ── actions ─────────────────────────────────────────────────────────

    pub fn action(&mut self, a: UiAction, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        match a {
            UiAction::Back => {
                if self.edit_field {
                    self.edit_field = false;
                    return Outcome::Stay;
                }
                match self.page {
                    Page::Menu => {
                        self.confirm_remove = None;
                        return Outcome::Close;
                    }
                    Page::Display
                    | Page::Resolution
                    | Page::Update
                    | Page::Spotify
                    | Page::Language
                    | Page::Extensions
                    | Page::WebApps
                    | Page::SystemApps => {
                        self.go(Page::Menu)
                    }
                    Page::AddSystem => self.go(Page::SystemApps),
                    Page::Add => self.go(Page::Extensions),
                    Page::AddLanguage => {
                        self.go(Page::Language);
                        self.set_focus(self.len() - 1);
                    }
                    Page::AddWeb => self.go(Page::WebApps),
                }
                Outcome::Stay
            }
            // Display: two cards side by side, moved through like home tiles.
            UiAction::Move(Dir::Left) if self.page == Page::Display => {
                self.set_focus(0);
                Outcome::Stay
            }
            UiAction::Move(Dir::Right) if self.page == Page::Display => {
                self.set_focus(1);
                Outcome::Stay
            }
            UiAction::Move(Dir::Up | Dir::Down) if self.page == Page::Display => Outcome::Stay,
            UiAction::Move(Dir::Up) => {
                self.confirm_remove = None;
                self.set_focus(self.focus().saturating_sub(1));
                self.edit_field = false;
                Outcome::Stay
            }
            UiAction::Move(Dir::Down) => {
                self.confirm_remove = None;
                self.set_focus(self.focus() + 1);
                self.edit_field = false;
                Outcome::Stay
            }
            UiAction::Move(_) => Outcome::Stay,
            UiAction::Activate => self.activate(self.focus(), tx, ctx),
        }
    }

    fn set_layout(&mut self, l: Layout) -> Outcome {
        if self.layout == l {
            return Outcome::Stay;
        }
        self.layout = l;
        Outcome::SetLayout(l)
    }

    /// Enter pressed in the text field (seen while drawing).
    pub fn take_submit(&mut self, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Option<Outcome> {
        if !std::mem::take(&mut self.pending_submit) {
            return None;
        }
        Some(match self.page {
            Page::AddWeb => self.submit_web_field(tx, ctx),
            Page::AddSystem => self.submit_sys_field(),
            _ => self.submit_field(tx, ctx),
        })
    }

    /// A on a resolution: switch to it for [`TRIAL`]; A again on it keeps it.
    fn choose_resolution(&mut self, idx: usize) -> Outcome {
        let Some(out) = self.screen.clone() else { return Outcome::Stay };
        let Some(mode) = out.modes.get(idx).cloned() else { return Outcome::Stay };
        // Saved as "" when native: another TV then gets its own native one.
        let key = if out.native == Some(idx) { String::new() } else { mode.key() };
        if self.trial.as_ref().is_some_and(|t| t.chosen.same_size(&mode)) {
            self.trial = None;
            return Outcome::SaveResolution(key, tr!("resolution.kept", resolution = mode_label(&mode)));
        }
        if self.trial.is_none() && out.current == Some(idx) {
            return Outcome::SaveResolution(key, String::new());
        }
        // Back to where the trial started, not to the previous trial.
        let previous = match &self.trial {
            Some(t) => Some(t.previous.clone()),
            None => out.current.map(|i| out.modes[i].clone()),
        };
        if let Err(e) = display::apply(&out.name, &mode) {
            return Outcome::Toast(tr!("resolution.failed", error = e), true);
        }
        self.screen = display::output();
        match previous {
            Some(previous) => {
                self.trial = Some(Trial { previous, chosen: mode, until: Instant::now() + TRIAL });
                Outcome::ScreenChanged(None)
            }
            // Nothing to go back to: kept at once.
            None => Outcome::SaveResolution(key, tr!("resolution.kept", resolution = mode_label(&mode))),
        }
    }

    /// Every frame: a resolution not kept in time is switched back.
    pub fn tick(&mut self) -> Option<Outcome> {
        if self.restart_at.is_some_and(|at| at <= Instant::now()) {
            self.restart_at = None;
            return Some(Outcome::Restart);
        }
        if self.trial.as_ref()?.until > Instant::now() {
            return None;
        }
        let trial = self.trial.take()?;
        let name = self.screen.as_ref()?.name.clone();
        let result = display::apply(&name, &trial.previous);
        self.screen = display::output();
        Some(Outcome::ScreenChanged(Some(match result {
            Ok(()) => (tr!("resolution.reverted", resolution = mode_label(&trial.previous)), false),
            Err(e) => (tr!("resolution.failed", error = e), true),
        })))
    }

    fn resolution_detail(&self) -> String {
        let Some(out) = &self.screen else { return tr!("resolution.unavailable") };
        match out.current.map(|i| (i, &out.modes[i])) {
            Some((i, m)) if out.native == Some(i) => format!("{} · {}", mode_label(m), tr!("resolution.native")),
            Some((_, m)) => mode_label(m),
            None => tr!("resolution.unavailable"),
        }
    }

    fn resolution_items(&self) -> Vec<Item> {
        let Some(out) = &self.screen else {
            return vec![Item::new(tr!("resolution.unavailable"), tr!("resolution.unavailable_detail"))];
        };
        out.modes
            .iter()
            .enumerate()
            .map(|(n, m)| {
                let mut detail = Vec::new();
                if m.rate > 0.0 {
                    let whole = (m.rate - m.rate.round()).abs() < 0.05;
                    detail.push(if whole { format!("{:.0} Hz", m.rate) } else { format!("{:.2} Hz", m.rate) });
                }
                if out.native == Some(n) {
                    detail.push(tr!("resolution.native"));
                }
                let mut item = Item::new(mode_label(m), detail.join(" · "));
                match &self.trial {
                    Some(t) if t.chosen.same_size(m) => {
                        let left = t.until.saturating_duration_since(Instant::now()).as_secs() + 1;
                        item.status = tr!("resolution.keep", n = left);
                        item.color = theme::FOCUS;
                        item.strong = true;
                    }
                    _ if out.current == Some(n) => {
                        item.status = tr!("common.active");
                        item.color = theme::FOCUS;
                        item.check = true;
                    }
                    _ => {}
                }
                item
            })
            .collect()
    }

    fn activate(&mut self, idx: usize, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        match self.page {
            Page::Menu if idx == POWER_OFF => {
                // A second A turns off, like removing a tile.
                if self.confirm_remove.take() == Some(POWER_OFF) {
                    return Outcome::PowerOff;
                }
                self.confirm_remove = Some(POWER_OFF);
                Outcome::Stay
            }
            Page::Menu if idx == TERMINAL => match self.terminal.clone().and_then(crate::terminal::entry) {
                Some(app) => Outcome::Launch(app),
                None => Outcome::Toast(tr!("terminal.none"), true),
            },
            Page::Menu => {
                self.go(MENU[idx]);
                // Opening Software update looks for a release (again).
                if MENU[idx] == Page::Update && matches!(self.shell, Shell::Idle | Shell::UpToDate | Shell::Failed(_, None)) {
                    self.check_shell(false, tx, ctx);
                }
                Outcome::Stay
            }
            Page::Update => match self.shell.clone() {
                Shell::Idle | Shell::UpToDate | Shell::Failed(_, None) => {
                    self.check_shell(false, tx, ctx);
                    Outcome::Stay
                }
                Shell::Available(rel) | Shell::Failed(_, Some(rel)) => self.start_shell_update(rel, tx, ctx),
                _ => Outcome::Stay,
            },
            Page::Resolution => self.choose_resolution(idx),
            Page::Spotify => self.activate_spotify(idx, tx, ctx),
            Page::Language => match crate::i18n::available().into_iter().nth(idx) {
                Some((code, _)) if code != crate::i18n::current() => Outcome::SetLanguage(code),
                Some(_) => Outcome::Stay,
                None => {
                    self.go(Page::AddLanguage);
                    self.set_focus(0);
                    Outcome::Stay
                }
            },
            Page::AddLanguage => match self.addable_languages().get(idx) {
                Some((code, _)) => Outcome::AddLanguage(code.to_string()),
                None => Outcome::Stay,
            },
            Page::WebApps => {
                if idx == 0 {
                    self.go(Page::AddWeb);
                    return Outcome::Stay;
                }
                let row = idx - 1;
                if let Some(w) = self.config_webapps.get(row) {
                    // Hidden: A shows it again straight away.
                    if let Some(pos) = self.hidden.iter().position(|h| *h == w.id) {
                        let msg = tr!("web.shown", name = w.name);
                        self.hidden.remove(pos);
                        return Outcome::WebApps(self.saved(), msg);
                    }
                }
                if self.confirm_remove != Some(row) {
                    // Ask for a second A before a tile leaves the home screen.
                    self.confirm_remove = Some(row);
                    return Outcome::Stay;
                }
                self.confirm_remove = None;
                match row.checked_sub(self.config_webapps.len()) {
                    None => {
                        let w = &self.config_webapps[row];
                        let msg = tr!("web.hidden_toast", name = w.name);
                        self.hidden.push(w.id.clone());
                        Outcome::WebApps(self.saved(), msg)
                    }
                    Some(i) => {
                        let gone = self.webapps.remove(i);
                        self.set_focus(idx);
                        Outcome::WebApps(self.saved(), tr!("web.removed", name = gone.name))
                    }
                }
            }
            Page::AddWeb => {
                if self.edit_field {
                    return self.submit_web_field(tx, ctx);
                }
                self.edit_field = true;
                Outcome::Stay
            }
            Page::SystemApps => self.activate_system(idx, tx, ctx),
            Page::AddSystem => {
                if idx == 0 {
                    if self.edit_field {
                        return self.submit_sys_field();
                    }
                    self.edit_field = true;
                    return Outcome::Stay;
                }
                match self.suggestions().into_iter().nth(idx - 1) {
                    Some(found) => self.add_program(&found),
                    None => Outcome::Stay,
                }
            }
            Page::Display => self.set_layout(LAYOUTS[idx.min(1)]),
            Page::Extensions => match idx {
                0 => {
                    let mut n = 0;
                    for i in 0..self.rows.len() {
                        let r = &self.rows[i];
                        if r.ext.source.is_some() && r.ext.installed.is_some() && !r.busy() {
                            self.check(i, false, tx, ctx);
                            n += 1;
                        }
                    }
                    if n == 0 {
                        return Outcome::Toast(tr!("ext.nothing_to_check"), false);
                    }
                    Outcome::Stay
                }
                1 => {
                    self.go(Page::Add);
                    self.set_focus(0);
                    Outcome::Stay
                }
                _ => match self.listed_rows().get(idx - 2) {
                    Some(&i) => self.activate_row(i, tx, ctx),
                    None => Outcome::Stay,
                },
            },
            Page::Add => {
                if idx == 0 {
                    if self.edit_field {
                        return self.submit_field(tx, ctx);
                    }
                    self.edit_field = true;
                    return Outcome::Stay;
                }
                let Some(found) = self.results().get(idx - 1).cloned() else { return Outcome::Stay };
                let i = self.row_for(found.source());
                if self.rows[i].ext.installed.is_some() && !matches!(self.rows[i].status, Status::Available(_)) {
                    return Outcome::Toast(tr!("ext.already_installed", name = self.rows[i].ext.display_name()), false);
                }
                self.activate_row(i, tx, ctx)
            }
        }
    }

    /// A on Spotify Connect: on / off (installing spotifyd first if needed);
    /// A on spotifyd's version: look for a newer one.
    fn activate_spotify(&mut self, idx: usize, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        if self.spotify.busy.is_some() {
            return Outcome::Stay;
        }
        if idx == 1 {
            return self.install_spotify(false, tx, ctx);
        }
        self.spotify.refresh();
        if self.spotify.program.is_none() {
            return self.install_spotify(true, tx, ctx);
        }
        self.spotify.enabled = !self.spotify.enabled;
        let msg = if self.spotify.enabled { tr!("spotify.on_toast", name = self.spotify.name) } else { tr!("spotify.off_toast") };
        Outcome::SetSpotify(self.spotify.enabled, msg)
    }

    /// Download the latest spotifyd (unless it is the one installed), then
    /// turn Spotify Connect on if `enable`.
    fn install_spotify(&mut self, enable: bool, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        self.spotify.busy = Some(enable);
        self.spotify.error = None;
        let (dir, installed, tx, ctx) = (self.spotify.dir.clone(), self.spotify.version.clone(), tx.clone(), ctx.clone());
        worker(move || {
            let result = spotify::latest().and_then(|rel| {
                if installed.as_deref() == Some(rel.version.as_str()) {
                    return Ok(None);
                }
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                spotify::install(&dir, &rel).map(|()| Some(rel.version))
            });
            let _ = tx.send(UiEvent::Extension(ExtEvent::Spotify(result)));
            ctx.request_repaint();
        });
        Outcome::Toast(tr!("spotify.installing_toast"), false)
    }

    fn spotify_items(&self, focused: usize) -> Vec<Item> {
        let s = &self.spotify;
        let mut item = Item::new(tr!("spotify.title"), String::new());
        if s.busy.is_some() {
            item.detail = tr!("spotify.installing_detail");
            item.status = tr!("spotify.installing");
            item.busy = true;
        } else if s.program.is_none() {
            item.detail = match &s.error {
                Some(e) => shorten(&tr!("spotify.install_failed", error = e), 110),
                None => tr!("spotify.not_installed_detail"),
            };
            item.status = tr!("spotify.a_install");
            item.color = theme::FOCUS;
        } else if s.enabled {
            item.detail = tr!("spotify.on_detail", name = s.name);
            item.status = if focused == 0 { tr!("spotify.a_off") } else { tr!("spotify.on") };
            item.color = theme::FOCUS;
            item.check = focused != 0;
        } else {
            item.detail = tr!("spotify.off_detail");
            item.status = if focused == 0 { tr!("spotify.a_on") } else { tr!("spotify.off") };
        }
        let mut items = vec![item];
        if let Some(v) = &s.version {
            let mut item = Item::new(tr!("spotify.version_title", version = v), tr!("spotify.version_detail"));
            if focused == 1 && s.busy.is_none() {
                item.status = tr!("spotify.a_check");
            }
            items.push(item);
        }
        items
    }

    fn activate_row(&mut self, i: usize, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        let row = &self.rows[i];
        if row.busy() {
            return Outcome::Stay;
        }
        if row.ext.source.is_none() {
            return Outcome::Toast(tr!("ext.no_source", name = row.ext.display_name()), true);
        }
        match row.status.clone() {
            Status::Available(rel) => self.install(i, rel, tx, ctx),
            // Not installed yet: check, then install right away.
            _ => self.check(i, row.ext.installed.is_none(), tx, ctx),
        }
        Outcome::Stay
    }

    /// Row for `src.id`, created (not installed yet) if unknown.
    fn row_for(&mut self, src: Source) -> usize {
        if let Some(i) = self.rows.iter().position(|r| r.ext.id == src.id) {
            if self.rows[i].ext.source.is_none() {
                self.rows[i].ext.source = Some(src);
            }
            return i;
        }
        self.rows.push(Row { ext: Extension { id: src.id.clone(), source: Some(src), installed: None }, status: Status::Idle });
        self.rows.len() - 1
    }

    fn saved(&self) -> Saved {
        Saved { hidden: self.hidden.clone(), apps: self.webapps.clone(), system: self.system_apps.clone() }
    }

    // ── system apps ─────────────────────────────────────────────────────

    /// System apps page: 0 = "Add…", then the built-in apps, then the added programs.
    fn activate_system(&mut self, idx: usize, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        if idx == 0 {
            self.sys_field.clear();
            self.go(Page::AddSystem);
            self.set_focus(0);
            return Outcome::Stay;
        }
        let row = idx - 1;
        let confirmed = self.confirm_remove == Some(row);
        self.confirm_remove = None;
        if let Some(b) = self.builtin.get(row) {
            let (app, name) = (b.app, b.app.name);
            if b.installing {
                return Outcome::Stay;
            }
            if b.found.is_some() && self.app_update(app.id).is_some() {
                return self.start_app_update(app.id, tx, ctx);
            }
            // Installed, with a config.toml tile: the config shows it. (Missing,
            // it can be installed here like any built-in app.)
            if b.in_config && b.found.is_some() {
                return Outcome::Stay;
            }
            if b.found.is_some() {
                // Installed: hidden / shown like a config.toml web app.
                if let Some(pos) = self.hidden.iter().position(|h| h == app.id) {
                    self.hidden.remove(pos);
                    return Outcome::WebApps(self.saved(), tr!("web.shown", name = name));
                }
                if !confirmed {
                    self.confirm_remove = Some(row);
                    return Outcome::Stay;
                }
                self.hidden.push(app.id.to_string());
                return Outcome::WebApps(self.saved(), tr!("web.hidden_toast", name = name));
            }
            // Not installed: install it (after a second A: it is a big download).
            let Some(how) = self.installer else {
                return Outcome::Toast(tr!("system.no_installer", name = name), true);
            };
            if !confirmed {
                self.confirm_remove = Some(row);
                return Outcome::Stay;
            }
            self.builtin[row].installing = true;
            let (tx, ctx) = (tx.clone(), ctx.clone());
            worker(move || {
                let result = systemapps::install(app, how);
                let _ = tx.send(UiEvent::Extension(ExtEvent::SystemInstalled { id: app.id.to_string(), result }));
                ctx.request_repaint();
            });
            return Outcome::Toast(tr!("system.installing_toast", name = name), false);
        }
        let row_c = row - self.builtin.len();
        if let Some(c) = self.config_programs.get(row_c) {
            // A config.toml tile: hidden / shown, like a config.toml web app.
            let (id, name) = (c.id.clone(), c.name.clone());
            if let Some(pos) = self.hidden.iter().position(|h| *h == id) {
                self.hidden.remove(pos);
                return Outcome::WebApps(self.saved(), tr!("web.shown", name = name));
            }
            if !confirmed {
                self.confirm_remove = Some(row);
                return Outcome::Stay;
            }
            self.hidden.push(id);
            return Outcome::WebApps(self.saved(), tr!("web.hidden_toast", name = name));
        }
        let i = row_c - self.config_programs.len();
        if i >= self.system_apps.len() {
            return Outcome::Stay;
        }
        let id = self.system_apps[i].id.clone();
        if self.app_update(&id).is_some() {
            return self.start_app_update(&id, tx, ctx);
        }
        if !confirmed {
            self.confirm_remove = Some(row);
            return Outcome::Stay;
        }
        let gone = self.system_apps.remove(i);
        if let Some(k) = systemapps::program_key(&gone.command) {
            self.home_keys.remove(&k);
        }
        self.set_focus(idx);
        Outcome::WebApps(self.saved(), tr!("web.removed", name = gone.name))
    }

    /// Programs matching the field, then the command typed in full if it
    /// is one that isn't listed.
    fn suggestions(&self) -> Vec<DesktopApp> {
        let mut list: Vec<DesktopApp> =
            systemapps::suggest(&self.desktop_apps, &self.sys_field).into_iter().take(MAX_SUGGESTIONS).cloned().collect();
        if !self.sys_field.trim().is_empty() {
            if let Some(cmd) = systemapps::typed_command(&self.sys_field) {
                let key = systemapps::program_key(&cmd.command);
                let listed = list.iter().any(|a| systemapps::program_key(&a.command) == key && a.command == cmd.command);
                if !listed {
                    list.push(cmd);
                }
            }
        }
        list
    }

    /// Already a home tile (config.toml, built-in or added)?
    fn on_home(&self, found: &DesktopApp) -> bool {
        let Some(key) = systemapps::program_key(&found.command) else { return false };
        self.home_keys.contains(&key)
            || self.builtin.iter().any(|b| b.found.is_some() && systemapps::is_builtin_program(b.app, &key))
    }

    fn add_program(&mut self, found: &DesktopApp) -> Outcome {
        if self.on_home(found) {
            return Outcome::Toast(tr!("system.already_toast", name = found.name), false);
        }
        let app = UserSystemApp::new(found, &self.taken_ids);
        let msg = tr!("web.added", name = app.name);
        if let Some(k) = systemapps::program_key(&app.command) {
            self.home_keys.insert(k);
        }
        self.taken_ids.push(app.id.clone());
        self.system_apps.push(app);
        self.sys_field.clear();
        self.go(Page::SystemApps);
        self.set_focus(self.builtin.len() + self.config_programs.len() + self.system_apps.len());
        Outcome::WebApps(self.saved(), msg)
    }

    /// Enter in the field: the first match.
    fn submit_sys_field(&mut self) -> Outcome {
        self.edit_field = false;
        match self.suggestions().into_iter().next() {
            Some(found) => self.add_program(&found),
            None if self.sys_field.trim().is_empty() => Outcome::Stay,
            None => Outcome::Toast(tr!("system_add.no_match", query = self.sys_field.trim()), true),
        }
    }

    fn is_hidden(&self, w: &UserWebApp) -> bool {
        self.hidden.contains(&w.id)
    }

    /// Every web app tile (configured, then added): a site gets one tile.
    fn all_webapps(&self) -> Vec<UserWebApp> {
        self.config_webapps.iter().chain(&self.webapps).cloned().collect()
    }

    fn submit_web_field(&mut self, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        self.edit_field = false;
        match webapps::parse_input(&self.web_field, &self.all_webapps(), &self.taken_ids) {
            Ok(app) => {
                let msg = tr!("web.added", name = app.name);
                self.fetch_icon(&app, tx, ctx);
                self.taken_ids.push(app.id.clone());
                self.webapps.push(app);
                self.web_field.clear();
                self.web_error = None;
                self.go(Page::WebApps);
                self.set_focus(self.config_webapps.len() + self.webapps.len());
                Outcome::WebApps(self.saved(), msg)
            }
            Err(e) => {
                self.web_error = Some(e);
                Outcome::Stay
            }
        }
    }

    fn submit_field(&mut self, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Outcome {
        self.edit_field = false;
        match extensions::parse_user_input(&self.field) {
            Ok(UserInput::Search(query)) => {
                self.field_error = None;
                self.search = Search::Running(query.clone());
                let (tx, ctx) = (tx.clone(), ctx.clone());
                worker(move || {
                    let result = extensions::search(&query);
                    let _ = tx.send(UiEvent::Extension(ExtEvent::Searched { query, result }));
                    ctx.request_repaint();
                });
                Outcome::Stay
            }
            Ok(UserInput::Source(src)) => {
                let what = src.origin();
                let i = self.row_for(src);
                self.field.clear();
                self.field_error = None;
                if self.rows[i].ext.installed.is_some() {
                    return Outcome::Toast(tr!("ext.already_installed", name = self.rows[i].ext.display_name()), false);
                }
                if self.rows[i].busy() {
                    return Outcome::Stay;
                }
                self.check(i, true, tx, ctx);
                Outcome::Toast(tr!("ext.installing_from", origin = what), false)
            }
            Err(e) => {
                self.field_error = Some(e);
                Outcome::Stay
            }
        }
    }

    fn check(&mut self, i: usize, then_install: bool, tx: &Sender<UiEvent>, ctx: &egui::Context) {
        let row = &mut self.rows[i];
        let Some(src) = row.ext.source.clone() else { return };
        row.status = Status::Checking;
        let (tx, ctx, id) = (tx.clone(), ctx.clone(), row.ext.id.clone());
        worker(move || {
            let result = extensions::latest(&src);
            let _ = tx.send(UiEvent::Extension(ExtEvent::Checked { id, result, then_install }));
            ctx.request_repaint();
        });
    }

    fn install(&mut self, i: usize, rel: Release, tx: &Sender<UiEvent>, ctx: &egui::Context) {
        let row = &mut self.rows[i];
        let Some(src) = row.ext.source.clone() else { return };
        row.status = Status::Installing;
        let (tx, ctx, id, dir) = (tx.clone(), ctx.clone(), row.ext.id.clone(), self.dir.clone());
        worker(move || {
            let result = extensions::install(&dir, &src, &rel);
            let _ = tx.send(UiEvent::Extension(ExtEvent::Installed { id, result }));
            ctx.request_repaint();
        });
    }

    /// Apply a worker result. Returns a message to show, if any.
    pub fn on_event(&mut self, ev: ExtEvent, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Option<(String, bool)> {
        match ev {
            ExtEvent::Searched { query, result } => {
                // Ignore a late answer to an older search.
                if !matches!(&self.search, Search::Running(q) if *q == query) {
                    return None;
                }
                match result {
                    Ok(found) => {
                        let any = !found.is_empty();
                        // Names come from each detail page: fetch them side by side.
                        for r in &found {
                            let (store_id, tx, ctx) = (r.store_id.clone(), tx.clone(), ctx.clone());
                            worker(move || {
                                // A failed lookup keeps what the results showed.
                                let name = extensions::publisher(&store_id).ok().flatten();
                                let _ = tx.send(UiEvent::Extension(ExtEvent::Publisher { store_id, name }));
                                ctx.request_repaint();
                            });
                        }
                        self.search = Search::Done(query, found);
                        if any && self.page == Page::Add {
                            self.set_focus(1); // first result: ready for A
                        }
                        None
                    }
                    Err(e) => {
                        self.search = Search::Failed(e.clone());
                        Some((tr!("ext_add.search_failed", error = e), true))
                    }
                }
            }
            ExtEvent::Publisher { store_id, name: Some(name) } => {
                if let Search::Done(_, found) = &mut self.search {
                    for r in found.iter_mut().filter(|r| r.store_id == store_id) {
                        r.publisher = Some(name.clone());
                    }
                }
                None
            }
            ExtEvent::Publisher { name: None, .. } => None,
            ExtEvent::ShellRelease(result) => {
                let quiet = std::mem::take(&mut self.shell_quiet);
                if !matches!(self.shell, Shell::Checking) {
                    return None;
                }
                self.shell = match result {
                    Ok(Some(rel)) => Shell::Available(rel),
                    Ok(None) => Shell::UpToDate,
                    // Offline at start-up: tried again later, quietly.
                    Err(_) if quiet => {
                        self.quiet_failed = true;
                        Shell::Idle
                    }
                    Err(e) => Shell::Failed(e, None),
                };
                None
            }
            ExtEvent::ShellProgress(done) => {
                if let Shell::Downloading(_, n) = &mut self.shell {
                    *n = done;
                }
                None
            }
            ExtEvent::ShellInstalling => {
                if let Shell::Downloading(rel, _) = &self.shell {
                    self.shell = Shell::Installing(rel.clone());
                }
                None
            }
            ExtEvent::ShellInstalled(result) => {
                let rel = match &self.shell {
                    Shell::Downloading(r, _) | Shell::Installing(r) => r.clone(),
                    _ => return None,
                };
                match result {
                    Ok(()) => {
                        selfupdate::RESTART.store(true, std::sync::atomic::Ordering::SeqCst);
                        self.restart_at = Some(Instant::now() + RESTART_DELAY);
                        let msg = tr!("update.done", version = rel.version);
                        self.shell = Shell::Restarting(rel);
                        Some((msg, false))
                    }
                    Err(e) => {
                        self.shell = Shell::Failed(e.clone(), Some(rel));
                        Some((tr!("update.failed", error = e), true))
                    }
                }
            }
            ExtEvent::AppUpdates { found, failed } => {
                self.app_checking = false;
                self.app_updates = found;
                if failed {
                    self.quiet_failed = true; // retried like the extensions
                }
                None
            }
            ExtEvent::AppUpdated { id, result } => {
                self.app_updating.retain(|u| *u != id);
                let name = self.app_name(&id);
                match result {
                    Ok(()) => {
                        self.app_updates.retain(|(i, _)| *i != id);
                        Some((tr!("system.updated", name = name), false))
                    }
                    Err(e) => Some((tr!("system.update_failed", name = name, error = e), true)),
                }
            }
            ExtEvent::Spotify(result) => {
                let enable = self.spotify.busy.take().unwrap_or(false);
                self.spotify.refresh();
                match result {
                    Err(e) => {
                        self.spotify.error = Some(e.clone());
                        Some((tr!("spotify.install_failed", error = e), true))
                    }
                    Ok(_) if enable && self.spotify.program.is_some() => {
                        self.spotify.enabled = true;
                        self.outcome = Some(Outcome::SetSpotify(true, String::new()));
                        Some((tr!("spotify.on_toast", name = self.spotify.name), false))
                    }
                    Ok(Some(v)) => Some((tr!("spotify.updated_toast", version = v), false)),
                    Ok(None) => {
                        let v = self.spotify.version.clone().unwrap_or_default();
                        Some((tr!("spotify.up_to_date_toast", version = v), false))
                    }
                }
            }
            ExtEvent::SystemInstalled { id, result } => {
                let b = self.builtin.iter_mut().find(|b| b.app.id == id)?;
                b.installing = false;
                b.found = systemapps::find(b.app);
                let name = b.app.name;
                match result {
                    Ok(()) => {
                        self.hidden.retain(|h| *h != id);
                        // Rebuild the home tiles: the new one appears.
                        self.outcome = Some(Outcome::WebApps(self.saved(), String::new()));
                        Some((tr!("system.installed", name = name), false))
                    }
                    Err(e) => Some((tr!("system.install_failed", name = name, error = e), true)),
                }
            }
            ExtEvent::WebIcon { id, result } => {
                self.fetching_icons.retain(|f| *f != id);
                let quiet = self.quiet_icons.contains(&id);
                self.quiet_icons.retain(|f| *f != id);
                let app = self.webapps.iter_mut().find(|w| w.id == id)?; // removed meanwhile
                match result {
                    Ok(icon) => {
                        app.icon = Some(icon.path.display().to_string());
                        app.color = icon.color;
                        self.outcome = Some(Outcome::WebApps(self.saved(), String::new()));
                        None
                    }
                    // The tile keeps its globe and default colour.
                    Err(_) if quiet => None,
                    Err(e) => Some((tr!("web.icon_not_found", name = app.name, error = e), false)),
                }
            }
            ExtEvent::Checked { id, result, then_install } => {
                let quiet = match self.quiet.iter().position(|q| *q == id) {
                    Some(n) => {
                        self.quiet.remove(n);
                        true
                    }
                    None => false,
                };
                let i = self.rows.iter().position(|r| r.ext.id == id)?;
                let name = self.rows[i].ext.display_name();
                match result {
                    Err(_) if quiet => {
                        self.rows[i].status = Status::Idle;
                        self.quiet_failed = true;
                        None
                    }
                    Ok(rel) if !rel.is_newer_than(self.rows[i].ext.installed.as_ref()) => {
                        self.rows[i].status = Status::UpToDate;
                        None
                    }
                    Ok(rel) if then_install => {
                        self.install(i, rel, tx, ctx);
                        None
                    }
                    Ok(rel) => {
                        self.rows[i].status = Status::Available(rel);
                        None
                    }
                    Err(e) => {
                        self.rows[i].status = Status::Error(e.clone());
                        Some((tr!("common.name_error", name = name, error = e), true))
                    }
                }
            }
            ExtEvent::Installed { id, result } => {
                let i = self.rows.iter().position(|r| r.ext.id == id)?;
                match result {
                    Ok(inst) => {
                        let key = if self.rows[i].ext.installed.is_some() { "ext.updated" } else { "ext.installed_toast" };
                        let msg = tr!(key, name = inst.name, version = inst.version);
                        self.rows[i].ext.installed = Some(inst);
                        self.rows[i].status = Status::UpToDate;
                        Some((msg, false))
                    }
                    Err(e) => {
                        let name = self.rows[i].ext.display_name();
                        self.rows[i].status = Status::Error(e.clone());
                        Some((tr!("ext.install_failed", name = name, error = e), true))
                    }
                }
            }
        }
    }

    // ── content of each page ────────────────────────────────────────────

    fn items(&self, focused: usize) -> Vec<Item> {
        match self.page {
            Page::Menu => {
                let installed: Vec<String> =
                    self.rows.iter().filter(|r| r.ext.installed.is_some()).map(|r| r.ext.display_name()).collect();
                let ext_detail = match installed.len() {
                    0 => tr!("menu.ext_none"),
                    n => tr!("menu.ext_installed", n = n, names = installed.join(", ")),
                };
                let all = self.all_webapps();
                let names: Vec<&str> = all.iter().filter(|w| !self.is_hidden(w)).map(|w| w.name.as_str()).collect();
                let mut web_detail = match names.len() {
                    0 => tr!("menu.web_none"),
                    n => tr!("menu.web_tiles", n = n, names = names.join(", ")),
                };
                match all.len() - names.len() {
                    0 => {}
                    n => web_detail.push_str(&format!(" · {}", tr!("menu.web_hidden", n = n))),
                }
                let shown: Vec<&str> = self
                    .builtin
                    .iter()
                    .filter(|b| b.found.is_some() && !b.in_config && !self.hidden.iter().any(|h| h == b.app.id))
                    .map(|b| b.app.name)
                    .chain(self.config_programs.iter().filter(|c| !self.hidden.contains(&c.id)).map(|c| c.name.as_str()))
                    .chain(self.system_apps.iter().map(|a| a.name.as_str()))
                    .collect();
                let mut sys_detail = match shown.len() {
                    0 => tr!("menu.system_none"),
                    n => tr!("menu.web_tiles", n = n, names = shown.join(", ")),
                };
                let missing: Vec<&str> =
                    self.builtin.iter().filter(|b| b.found.is_none()).map(|b| b.app.name).collect();
                if !missing.is_empty() {
                    sys_detail.push_str(&format!(" · {}", tr!("menu.system_not_installed", names = missing.join(", "))));
                }
                let current = crate::i18n::current();
                let language = crate::i18n::available().into_iter().find(|(c, _)| *c == current).map(|(_, n)| n);
                MENU.iter()
                    .map(|page| match page {
                        Page::Display => Item::button(
                            &tr!("display.title"),
                            &tr!("menu.display_detail", layout = layout_label(self.layout).to_lowercase()),
                        ),
                        Page::Language => Item::button(&tr!("language.title"), &language.clone().unwrap_or(current.clone())),
                        Page::Resolution => Item::button(&tr!("resolution.title"), &self.resolution_detail()),
                        Page::Update => {
                            let mut item = Item::button(&tr!("update.title"), &shorten(&self.shell_summary(), 90));
                            item.dot = matches!(self.shell, Shell::Available(_));
                            item
                        }
                        Page::WebApps => Item::button(&tr!("web.title"), &shorten(&web_detail, 90)),
                        Page::Spotify => {
                            let detail = if self.spotify.enabled && self.spotify.program.is_some() {
                                tr!("spotify.menu_on", name = self.spotify.name)
                            } else {
                                tr!("spotify.menu_off")
                            };
                            Item::button(&tr!("spotify.title"), &shorten(&detail, 90))
                        }
                        Page::SystemApps => {
                            let mut item = Item::button(&tr!("system.title"), &shorten(&sys_detail, 90));
                            if let n @ 1.. = self.app_updates.len() {
                                item.detail = shorten(&tr!("menu.ext_updates", n = n, detail = sys_detail), 90);
                                item.dot = true;
                            }
                            item
                        }
                        _ => {
                            let mut item = Item::button(&tr!("ext.title"), &shorten(&ext_detail, 90));
                            if let n @ 1.. = self.ext_updates() {
                                item.detail = shorten(&tr!("menu.ext_updates", n = n, detail = ext_detail), 90);
                                item.dot = true;
                            }
                            item
                        }
                    })
                    .chain(std::iter::once(Item::button(
                        &tr!("terminal.title"),
                        &match &self.terminal {
                            Some(cmd) => tr!("terminal.detail", program = crate::terminal::name(cmd)),
                            None => tr!("terminal.none"),
                        },
                    )))
                    .chain(std::iter::once({
                        let mut item = Item::button(&tr!("power.title"), &tr!("power.detail"));
                        if self.confirm_remove == Some(POWER_OFF) {
                            item.status = tr!("power.confirm");
                            item.color = theme::FOCUS;
                            item.strong = true;
                        }
                        item
                    }))
                    .collect()
            }
            Page::WebApps => {
                let mut items = vec![Item::button(&tr!("web.add_button"), &tr!("web.add_button_detail"))];
                let fixed = self.config_webapps.len();
                for (n, w) in self.config_webapps.iter().enumerate() {
                    let hidden = self.is_hidden(w);
                    let where_ = if hidden { format!("config.toml · {}", tr!("web.hidden_detail")) } else { "config.toml".into() };
                    let mut item = Item::new(&w.name, format!("{} · {where_}", shorten(&w.url, 80)));
                    if self.confirm_remove == Some(n) {
                        item.status = tr!("web.confirm_hide");
                        item.color = theme::ERROR;
                        item.strong = true;
                    } else if hidden && focused == n + 1 {
                        item.status = tr!("web.show_again");
                        item.color = theme::FOCUS;
                        item.strong = true;
                    } else if hidden {
                        item.status = tr!("web.hidden");
                    } else if focused == n + 1 {
                        item.status = tr!("web.hide");
                    }
                    items.push(item);
                }
                for (i, w) in self.webapps.iter().enumerate() {
                    let mut item = Item::new(&w.name, format!("{} · {}", shorten(&w.url, 90), tr!("web.added_here")));
                    if self.fetching_icons.contains(&w.id) {
                        item.status = tr!("web.icon_busy");
                        item.busy = true;
                    }
                    if self.confirm_remove == Some(fixed + i) {
                        item.status = tr!("web.confirm_remove");
                        item.color = theme::ERROR;
                        item.strong = true;
                    } else if focused == fixed + i + 1 {
                        item.status = tr!("web.remove");
                    }
                    items.push(item);
                }
                items
            }
            // The field, drawn by draw_web_field().
            Page::AddWeb => vec![Item::new("", "")],
            Page::SystemApps => {
                let mut items = vec![Item::button(&tr!("system.add_button"), &tr!("system.add_button_detail"))];
                for (n, b) in self.builtin.iter().enumerate() {
                    let row_focused = focused == n + 1;
                    let confirm = self.confirm_remove == Some(n);
                    let hidden = self.hidden.iter().any(|h| h == b.app.id);
                    let mut item = Item::new(b.app.name, String::new());
                    match &b.found {
                        Some(_) if b.in_config => {
                            item.detail = tr!("system.in_config");
                        }
                        _ if b.installing => {
                            item.detail = tr!("system.installing_detail");
                            item.status = tr!("system.installing");
                            item.busy = true;
                        }
                        Some(found) => {
                            item.detail = match found {
                                Found::Program(p) => tr!("system.installed_program", path = p.display()),
                                Found::Flatpak => tr!("system.installed_flatpak"),
                            };
                            if hidden {
                                item.detail.push_str(&format!(" · {}", tr!("web.hidden_detail")));
                            }
                            if confirm {
                                item.status = tr!("web.confirm_hide");
                                item.color = theme::ERROR;
                                item.strong = true;
                            } else if hidden && row_focused {
                                item.status = tr!("web.show_again");
                                item.color = theme::FOCUS;
                                item.strong = true;
                            } else if hidden {
                                item.status = tr!("web.hidden");
                            } else if row_focused {
                                item.status = tr!("web.hide");
                            } else {
                                item.check = true;
                            }
                        }
                        None => {
                            item.detail = match self.installer {
                                Some(Installer::Flatpak) => tr!("system.not_installed_flatpak"),
                                Some(Installer::Apt) => tr!("system.not_installed_apt", package = b.app.apt),
                                None => tr!("system.not_installed_none"),
                            };
                            if confirm {
                                item.status = tr!("system.confirm_install");
                                item.color = theme::FOCUS;
                                item.strong = true;
                            } else if row_focused && self.installer.is_some() {
                                item.status = tr!("system.a_install");
                                item.color = theme::FOCUS;
                                item.strong = true;
                            } else {
                                item.status = tr!("system.disabled");
                            }
                        }
                    }
                    if b.found.is_some() {
                        self.mark_update(&mut item, b.app.id, row_focused, confirm);
                    }
                    items.push(item);
                }
                let before = self.builtin.len();
                for (i, c) in self.config_programs.iter().enumerate() {
                    let n = before + i;
                    let hidden = self.hidden.contains(&c.id);
                    let mut detail = tr!("system.config_detail", command = shorten(&systemapps::short_command(&c.command), 70));
                    if hidden {
                        detail.push_str(&format!(" · {}", tr!("web.hidden_detail")));
                    }
                    let mut item = Item::new(&c.name, detail);
                    if self.confirm_remove == Some(n) {
                        item.status = tr!("web.confirm_hide");
                        item.color = theme::ERROR;
                        item.strong = true;
                    } else if hidden && focused == n + 1 {
                        item.status = tr!("web.show_again");
                        item.color = theme::FOCUS;
                        item.strong = true;
                    } else if hidden {
                        item.status = tr!("web.hidden");
                    } else if focused == n + 1 {
                        item.status = tr!("web.hide");
                    }
                    items.push(item);
                }
                let fixed = before + self.config_programs.len();
                for (i, a) in self.system_apps.iter().enumerate() {
                    let mut item =
                        Item::new(&a.name, tr!("system.added_detail", command = shorten(&systemapps::short_command(&a.command), 80)));
                    if self.confirm_remove == Some(fixed + i) {
                        item.status = tr!("web.confirm_remove");
                        item.color = theme::ERROR;
                        item.strong = true;
                    } else if focused == fixed + i + 1 {
                        item.status = tr!("web.remove");
                    }
                    let (focus, confirming) = (focused == fixed + i + 1, self.confirm_remove == Some(fixed + i));
                    self.mark_update(&mut item, &a.id, focus, confirming);
                    items.push(item);
                }
                items
            }
            Page::AddSystem => {
                let mut items = vec![Item::new("", "")]; // the text field is drawn instead
                for (n, found) in self.suggestions().iter().enumerate() {
                    let program = systemapps::short_command(&found.command);
                    let detail = match &found.generic {
                        // Typed in full, not from the applications menu.
                        _ if !self.desktop_apps.contains(found) => tr!("system_add.command", command = shorten(&program, 90)),
                        Some(g) => format!("{} · {}", shorten(g, 50), shorten(&program, 70)),
                        None => shorten(&program, 100),
                    };
                    let mut item = Item::new(shorten(&found.name, 62), detail);
                    if self.on_home(found) {
                        item.status = tr!("system_add.already");
                        item.check = true;
                    } else if focused == n + 1 {
                        item.status = tr!("language.a_add");
                        item.color = theme::FOCUS;
                        item.strong = true;
                    }
                    items.push(item);
                }
                items
            }
            // Drawn as cards by draw_layout_cards().
            Page::Display => Vec::new(),
            Page::Resolution => self.resolution_items(),
            Page::Update => self.update_items(focused == 0),
            Page::Spotify => self.spotify_items(focused),
            Page::Language => {
                let current = crate::i18n::current();
                let mut items: Vec<Item> = crate::i18n::available()
                    .into_iter()
                    .enumerate()
                    .map(|(n, (code, name))| {
                        let translating = crate::translate::progress(&code);
                        let detail = match crate::i18n::progress(&code) {
                            _ if crate::i18n::is_built_in(&code) => tr!("language.built_in", code = code),
                            _ if translating.is_some() => {
                                let (done, all) = translating.unwrap_or_default();
                                tr!("translate.running", file = format!("locales/{code}.toml"), percent = done * 100 / all.max(1))
                            }
                            Some((done, all)) => tr!(
                                "language.from_file",
                                file = format!("locales/{code}.toml"),
                                percent = done * 100 / all.max(1)
                            ),
                            None => format!("locales/{code}.toml"),
                        };
                        let mut item = Item::new(name, detail);
                        item.busy = translating.is_some();
                        if code == current {
                            item.status = tr!("common.active");
                            item.color = theme::FOCUS;
                            item.check = true;
                        } else if focused == n {
                            item.status = tr!("language.use");
                            item.color = theme::FOCUS;
                            item.strong = true;
                        }
                        item
                    })
                    .collect();
                items.push(Item::button(&tr!("language.add_button"), &tr!("language.add_button_detail")));
                items
            }
            Page::AddLanguage => self
                .addable_languages()
                .into_iter()
                .enumerate()
                .map(|(n, (code, name))| {
                    let how = match crate::translate::deepl_target(code) {
                        Some(_) => tr!("language.add_auto", code = code),
                        None => tr!("language.add_manual", code = code),
                    };
                    let mut item = Item::new(name, how);
                    if focused == n {
                        item.status = tr!("language.a_add");
                        item.color = theme::FOCUS;
                        item.strong = true;
                    }
                    item
                })
                .collect(),
            Page::Extensions => {
                let checking = self.rows.iter().any(|r| matches!(r.status, Status::Checking));
                let mut items = vec![
                    Item {
                        busy: checking,
                        status: if checking { tr!("ext.checking") } else { "›".into() },
                        ..Item::button(&tr!("ext.check_button"), &tr!("ext.check_button_detail"))
                    },
                    Item::button(&tr!("ext.add_button"), &tr!("ext.add_button_detail")),
                ];
                for (n, i) in self.listed_rows().into_iter().enumerate() {
                    items.push(self.row_item(&self.rows[i], focused == n + 2));
                }
                items
            }
            Page::Add => {
                let mut items = vec![Item::new("", "")]; // the text field is drawn instead
                for (n, found) in self.results().iter().enumerate() {
                    let row = self.rows.iter().find(|r| r.ext.id == found.store_id);
                    let mut item = match &found.publisher {
                        Some(by) => Item {
                            byline: tr!("ext.by", name = shorten(by, 30)),
                            ..Item::new(shorten(&found.name, 62), shorten(&found.description, 120))
                        },
                        None => Item::new(found.name.clone(), shorten(&found.description, 120)),
                    };
                    match row.map(|r| (&r.status, r.ext.installed.is_some())) {
                        Some((Status::Checking | Status::Installing, _)) => {
                            item.status = tr!("ext.installing");
                            item.busy = true;
                        }
                        Some((Status::Error(err), _)) => {
                            item.status = tr!("common.error", error = shorten(err, 50));
                            item.color = theme::ERROR;
                        }
                        Some((_, true)) => {
                            item.status = tr!("ext.installed");
                            item.check = true;
                        }
                        _ if focused == n + 1 => {
                            item.status = tr!("ext.a_install");
                            item.color = theme::FOCUS;
                            item.strong = true;
                        }
                        _ => {}
                    }
                    items.push(item);
                }
                items
            }
        }
    }

    fn row_item(&self, row: &Row, focused: bool) -> Item {
        let mut detail = match &row.ext.installed {
            Some(i) => tr!("ext.version", version = i.version),
            None => tr!("ext.not_installed"),
        };
        if let Some(src) = &row.ext.source {
            detail.push_str(&format!(" · {}", src.origin()));
        }
        if row.ext.installed.is_some() {
            let used = self.used_by(&row.ext.id);
            if used.is_empty() {
                detail.push_str(&format!(" · {}", tr!("ext.used_by_none")));
            } else {
                detail.push_str(&format!(" · {}", tr!("ext.used_by", names = used.join(", "))));
            }
        }
        let mut item = Item::new(row.ext.display_name(), detail);
        item.busy = row.busy();
        let (status, color, strong) = match (&row.status, &row.ext.source) {
            (_, None) => (tr!("ext.no_source_status"), theme::MUTED, false),
            (Status::Idle, _) if row.ext.installed.is_none() => (tr!("ext.a_install"), theme::FOCUS, true),
            (Status::Idle, _) => (if focused { tr!("ext.a_check") } else { String::new() }, theme::MUTED, false),
            (Status::Checking, _) => (tr!("ext.checking"), theme::MUTED, false),
            (Status::Installing, _) => (tr!("ext.installing"), theme::MUTED, false),
            (Status::UpToDate, _) => (tr!("ext.up_to_date"), theme::MUTED, false),
            (Status::Available(r), _) => (tr!("ext.available", version = r.version), theme::FOCUS, true),
            (Status::Error(e), _) => (tr!("common.error", error = shorten(e, 60)), theme::ERROR, false),
        };
        let check = matches!(row.status, Status::UpToDate) && row.ext.source.is_some();
        let dot = matches!(row.status, Status::Available(_));
        Item { status, color, strong, check, dot, ..item }
    }

    // ── drawing ─────────────────────────────────────────────────────────

    /// Draws the current page; returns an item index that was clicked.
    pub fn draw(&mut self, ui: &mut egui::Ui, p: &Painter, g: &Grid, input: InputKind) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let t = ui.input(|i| i.time) as f32;
        let focus = self.focus();
        let items = self.items(focus);
        let page = self.page;

        // Scroll so the focused item stays visible.
        let first = (focus + 1).saturating_sub(VISIBLE_ROWS).min(items.len().saturating_sub(VISIBLE_ROWS));
        let mut clicked = None;
        let mut hovered = None;
        for (slot, idx) in (first..items.len()).take(VISIBLE_ROWS).enumerate() {
            let item = &items[idx];
            let y = LIST_Y + slot as f32 * (ROW_H + ROW_GAP);
            let rect = g.r(LEFT, y, WIDTH, ROW_H);
            let is_field = matches!(page, Page::Add | Page::AddWeb | Page::AddSystem) && idx == 0;
            // The text field handles its own clicks.
            if !is_field {
                let resp = ui.interact(rect, egui::Id::new(("settings-item", page as usize, idx)), Sense::click());
                if input == InputKind::Mouse && resp.hovered() {
                    hovered = Some(idx);
                }
                if resp.clicked() {
                    clicked = Some(idx);
                }
            }
            let f = ctx.animate_bool_with_time(egui::Id::new(("settings-focus", page as usize, idx)), focus == idx, 0.14);
            let fill = if item.button { theme::tile_palette(Accent::Violet).fill } else { Color32::from_rgb(0x12, 0x22, 0x33) };
            item_frame(p, g, rect, f, fill);

            if is_field {
                if page == Page::AddWeb {
                    self.draw_web_field(ui, p, g, rect, focus == 0);
                } else if page == Page::AddSystem {
                    self.draw_sys_field(ui, p, g, rect, focus == 0, items.len() - 1);
                } else {
                    self.draw_field(ui, p, g, rect, focus == 0, t);
                }
                continue;
            }
            let title = text(p, g.p(LEFT + 24.0, y + 28.0), &item.title, g.s(22.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
            let mut after = title.max.x;
            if item.dot {
                p.circle_filled(egui::pos2(after + g.s(14.0), g.p(0.0, y + 19.0).y), g.s(5.0), theme::UPDATE);
                after += g.s(20.0);
            }
            if !item.byline.is_empty() {
                let at = egui::pos2(after + g.s(12.0), g.p(0.0, y + 27.0).y);
                text(p, at, &item.byline, g.s(17.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
            }
            text(p, g.p(LEFT + 24.0, y + 51.0), &item.detail, g.s(16.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
            let (size, baseline) = if item.status == "›" { (34.0, 43.0) } else { (18.0, 39.0) };
            let mut right = LEFT + WIDTH - 24.0;
            if item.check {
                let pts = [(right - 16.0, y + 32.0), (right - 10.0, y + 38.0), (right, y + 25.0)];
                p.add(egui::Shape::line(pts.iter().map(|&(x, y)| g.p(x, y)).collect(), Stroke::new(g.s(2.5), theme::FOCUS)));
                right -= 26.0;
            }
            let r = text(p, g.p(right, y + baseline), &item.status, g.s(size), item.strong, item.color, Align2::RIGHT_BOTTOM, 0.0);
            if item.busy {
                spinner(p, r.left_center() - vec2(g.s(22.0), 0.0), g.s(10.0), t, theme::FOCUS);
            }
        }
        if let Some(idx) = hovered {
            if idx != focus {
                self.set_focus(idx);
                self.edit_field = false;
            }
        }
        if page == Page::Display {
            if let Some(idx) = self.draw_layout_cards(ui, p, g, input, focus) {
                clicked = Some(idx);
            }
        }
        if page == Page::Update {
            self.draw_update_panel(p, g, t);
        }
        if items.len() > VISIBLE_ROWS {
            let pos = format!("{} / {}", focus + 1, items.len());
            text(p, g.p(LEFT + WIDTH, LIST_Y - 14.0), &pos, g.s(17.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
        }
        if self.busy() {
            ctx.request_repaint();
        }
        clicked
    }

    /// The two layouts as large cards: the focus ring moves between them
    /// like on the home screen, and the one in use wears an "Active" badge.
    fn draw_layout_cards(&mut self, ui: &mut egui::Ui, p: &Painter, g: &Grid, input: InputKind, focus: usize) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let (y, w, h, gap) = (LIST_Y + 8.0, 360.0, 286.0, 28.0);
        let mut clicked = None;
        for (n, l) in LAYOUTS.into_iter().enumerate() {
            let x = LEFT + n as f32 * (w + gap);
            let rect = g.r(x, y, w, h);
            let resp = ui.interact(rect, egui::Id::new(("settings-layout", n)), Sense::click());
            if input == InputKind::Mouse && resp.hovered() && focus != n {
                self.set_focus(n);
            }
            if resp.clicked() {
                clicked = Some(n);
            }
            let f = ctx.animate_bool_with_time(egui::Id::new(("settings-layout-focus", n)), focus == n, 0.14);
            item_frame(p, g, rect, f, Color32::from_rgb(0x12, 0x22, 0x33));

            let active = l == self.layout;
            // Sketch of the home screen in this layout.
            let (sx, sy, sw, sh) = (x + 24.0, y + 24.0, w - 48.0, 150.0);
            p.rect(g.r(sx, sy, sw, sh), Rounding::same(g.s(10.0)), Color32::from_rgb(0x0c, 0x16, 0x24), Stroke::new(g.s(1.0), theme::LINE));
            let cell = if active { theme::FOCUS.gamma_multiply(0.55) } else { theme::MUTED.gamma_multiply(0.35) };
            let round = Rounding::same(g.s(5.0));
            match l {
                Layout::Row => {
                    // Title line, then a row of tiles cut by the right edge.
                    p.rect_filled(g.r(sx + 16.0, sy + 22.0, 110.0, 12.0), round, cell);
                    for c in 0..5 {
                        let cx = sx + 16.0 + c as f32 * 70.0;
                        let cw = 62.0f32.min(sx + sw - 8.0 - cx).max(0.0);
                        p.rect_filled(g.r(cx, sy + 56.0, cw, 72.0), round, cell);
                    }
                }
                Layout::Grid => {
                    // Title line scrolling with a 4-wide grid cut by the bottom edge.
                    p.rect_filled(g.r(sx + 16.0, sy + 14.0, 110.0, 12.0), round, cell);
                    for r in 0..3 {
                        let cy = sy + 38.0 + r as f32 * 50.0;
                        let ch = 42.0f32.min(sy + sh - 8.0 - cy).max(0.0);
                        for c in 0..GRID_COLUMNS {
                            p.rect_filled(g.r(sx + 16.0 + c as f32 * 68.0, cy, 60.0, ch), round, cell);
                        }
                    }
                }
            }
            text(p, g.p(x + 24.0, y + 216.0), &layout_label(l), g.s(22.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
            let detail = tr!(match l {
                Layout::Row => "display.row_detail",
                Layout::Grid => "display.grid_detail",
            });
            text(p, g.p(x + 24.0, y + 242.0), &detail, g.s(16.0), false, theme::MUTED, Align2::LEFT_BOTTOM, 0.0);
            if active {
                // Badge in the bottom-left corner: check mark + "Active", as
                // wide as the word in the current language.
                let (bx, by) = (x + 24.0, y + 256.0);
                let label = tr!("common.active");
                let font = FontId::new(g.s(15.0), egui::FontFamily::Name(super::fonts::BOLD.into()));
                let word = p.layout_no_wrap(label.clone(), font, theme::FOCUS).size().x / g.k;
                p.rect_filled(g.r(bx, by, 43.0 + word, 22.0), Rounding::same(g.s(11.0)), theme::FOCUS.gamma_multiply(0.18));
                let pts = [(bx + 10.0, by + 11.0), (bx + 15.0, by + 16.0), (bx + 24.0, by + 6.0)];
                p.add(egui::Shape::line(pts.iter().map(|&(x, y)| g.p(x, y)).collect(), Stroke::new(g.s(2.2), theme::FOCUS)));
                text(p, g.p(bx + 31.0, by + 17.0), &label, g.s(15.0), true, theme::FOCUS, Align2::LEFT_BOTTOM, 0.0);
            }
        }
        clicked
    }

    /// Under the Software update row: the versions, the progress bar while
    /// updating, and what's new in the release.
    fn draw_update_panel(&self, p: &Painter, g: &Grid, t: f32) {
        // Ends above the footer line (y 600).
        let (x, y, w, h) = (LEFT, LIST_Y + ROW_H + 18.0, WIDTH, 252.0);
        item_frame(p, g, g.r(x, y, w, h), 0.0, Color32::from_rgb(0x12, 0x22, 0x33));
        let (left, right) = (x + 28.0, x + w - 28.0);
        let small = |at: (f32, f32), s: &str, color| {
            text(p, g.p(at.0, at.1), s, g.s(16.0), false, color, Align2::LEFT_BOTTOM, 0.0);
        };

        // Versions: installed, latest.
        let current = selfupdate::current_label(self.installed.as_deref());
        let rel = match &self.shell {
            Shell::Available(r)
            | Shell::Downloading(r, _)
            | Shell::Installing(r)
            | Shell::Restarting(r)
            | Shell::Failed(_, Some(r)) => Some(r),
            _ => None,
        };
        let latest = match (&self.shell, rel) {
            (_, Some(r)) => r.version.clone(),
            (Shell::UpToDate, None) => current.clone(),
            (Shell::Checking, None) => tr!("update.checking"),
            _ => "—".to_string(),
        };
        small((left, y + 30.0), &tr!("update.installed_label"), theme::MUTED);
        text(p, g.p(left, y + 62.0), &current, g.s(26.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        small((left + 300.0, y + 30.0), &tr!("update.latest_label"), theme::MUTED);
        let latest_color = if rel.is_some() { theme::UPDATE } else { theme::TEXT };
        text(p, g.p(left + 300.0, y + 62.0), &latest, g.s(26.0), true, latest_color, Align2::LEFT_BOTTOM, 0.0);
        if let Some(r) = rel.filter(|r| !r.date.is_empty()) {
            small((left + 600.0, y + 30.0), &tr!("update.date_label"), theme::MUTED);
            text(p, g.p(left + 600.0, y + 62.0), &r.date, g.s(26.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
        }

        // Progress bar: the download, then installing (indeterminate).
        let bar_y = y + 106.0;
        let progress = match &self.shell {
            Shell::Downloading(r, done) => Some((tr!("update.downloading"), Some((*done, r.size)))),
            Shell::Installing(_) => Some((tr!("update.installing"), None)),
            Shell::Restarting(r) => Some((tr!("update.restarting"), Some((r.size, r.size)))),
            _ => None,
        };
        if let Some((stage, bytes)) = progress {
            text(p, g.p(left, bar_y - 8.0), &stage, g.s(18.0), true, theme::TEXT, Align2::LEFT_BOTTOM, 0.0);
            if let Some((done, total)) = bytes {
                let label = format!("{} · {} %", tr!("update.mb", done = mb(done), total = mb(total)), percent(done, total));
                text(p, g.p(right, bar_y - 8.0), &label, g.s(16.0), false, theme::MUTED, Align2::RIGHT_BOTTOM, 0.0);
            }
            let track = g.r(left, bar_y, right - left, 18.0);
            p.rect_filled(track, Rounding::same(g.s(9.0)), Color32::from_rgb(0x0c, 0x16, 0x24));
            let round = Rounding::same(g.s(9.0));
            match bytes {
                Some((done, total)) => {
                    let frac = if total == 0 { 0.0 } else { (done as f32 / total as f32).clamp(0.0, 1.0) };
                    if frac > 0.0 {
                        let fill = g.r(left, bar_y, ((right - left) * frac).max(18.0), 18.0);
                        p.rect_filled(fill, round, theme::FOCUS);
                    }
                }
                None => {
                    // A segment sliding back and forth: apt gives no progress.
                    let seg = (right - left) * 0.3;
                    let k = ((t * 1.4).sin() + 1.0) / 2.0;
                    p.rect_filled(g.r(left + (right - left - seg) * k, bar_y, seg, 18.0), round, theme::FOCUS);
                }
            }
            small((left, bar_y + 46.0), &tr!("update.restart_note"), theme::MUTED);
        } else {
            let (msg, color) = match &self.shell {
                Shell::Idle => (tr!("update.not_checked"), theme::MUTED),
                Shell::Checking => (tr!("update.checking"), theme::MUTED),
                Shell::UpToDate => (tr!("update.latest_msg"), theme::FOCUS),
                Shell::Available(_) => (tr!("update.available_msg"), theme::UPDATE),
                Shell::Failed(e, _) => (shorten(e, 120), theme::ERROR),
                _ => (String::new(), theme::MUTED),
            };
            text(p, g.p(left, bar_y + 8.0), &msg, g.s(18.0), true, color, Align2::LEFT_BOTTOM, 0.0);
        }

        // What's new: the first lines of the release notes.
        if let Some(r) = rel.filter(|r| !r.notes.is_empty()) {
            let top = bar_y + 72.0;
            small((left, top), &tr!("update.notes"), theme::MUTED);
            for (n, line) in notes_lines(&r.notes, 3).iter().enumerate() {
                small((left, top + 22.0 * (n + 1) as f32), &shorten(line, 120), theme::TEXT);
            }
        }
    }

    fn draw_field(&mut self, ui: &mut egui::Ui, p: &Painter, g: &Grid, rect: Rect, focused: bool, t: f32) {
        let (label, color) = match (&self.field_error, &self.search, self.edit_field) {
            (Some(e), _, _) => (shorten(e, 110), theme::ERROR),
            (None, _, true) => (tr!("ext_add.editing"), theme::MUTED),
            (None, Search::Running(q), _) => (tr!("ext_add.searching", query = q), theme::MUTED),
            (None, Search::Done(q, r), _) if r.is_empty() => (tr!("ext_add.no_results", query = q), theme::ERROR),
            (None, Search::Done(q, r), _) => (tr!("ext_add.results", n = r.len(), query = q), theme::MUTED),
            (None, Search::Failed(e), _) => (shorten(e, 110), theme::ERROR),
            (None, Search::None, false) if focused => (tr!("ext_add.prompt"), theme::FOCUS),
            (None, Search::None, false) => (tr!("ext_add.label"), theme::MUTED),
        };
        let lr = text(p, rect.left_top() + vec2(g.s(24.0), g.s(22.0)), &label, g.s(15.0), false, color, Align2::LEFT_BOTTOM, 0.0);
        if matches!(self.search, Search::Running(_)) {
            spinner(p, lr.right_center() + vec2(g.s(18.0), 0.0), g.s(7.0), t, theme::FOCUS);
        }

        let input_rect =
            Rect::from_min_max(rect.left_top() + vec2(g.s(22.0), g.s(27.0)), rect.right_bottom() - vec2(g.s(22.0), g.s(5.0)));
        let id = egui::Id::new(FIELD_ID);
        let edit = egui::TextEdit::singleline(&mut self.field)
            .id(id)
            .font(FontId::proportional(g.s(20.0)))
            .text_color(theme::TEXT)
            .hint_text(tr!("ext_add.hint"))
            .frame(false)
            .desired_width(input_rect.width());
        let resp = ui.put(input_rect, edit);
        if resp.changed() {
            self.field_error = None;
        }
        self.field_focus(ui, &resp, id);
    }

    /// Keyboard focus of a page's text field follows `edit_field` (A / Enter
    /// on the field, B / moving away), and Enter in it asks for a submit.
    fn field_focus(&mut self, ui: &egui::Ui, resp: &egui::Response, id: egui::Id) {
        if resp.gained_focus() {
            self.edit_field = true; // clicked into the field
        }
        if resp.lost_focus() {
            // Enter submits; Escape / click elsewhere just leaves the field.
            self.pending_submit = self.edit_field && ui.input(|i| i.key_pressed(Key::Enter));
            self.edit_field = false;
        } else if self.edit_field && !resp.has_focus() {
            resp.request_focus(); // A / Enter on the field
        } else if !self.edit_field && resp.has_focus() {
            ui.memory_mut(|m| m.surrender_focus(id)); // moved away with the pad
        }
    }

    fn draw_sys_field(&mut self, ui: &mut egui::Ui, p: &Painter, g: &Grid, rect: Rect, focused: bool, matches: usize) {
        let query = self.sys_field.trim().to_string();
        let (label, color) = match (self.edit_field, matches) {
            (_, 0) if !query.is_empty() => (tr!("system_add.no_match", query = shorten(&query, 60)), theme::ERROR),
            (true, n) => (format!("{} · {}", tr!("system_add.count", n = n), tr!("system_add.editing")), theme::MUTED),
            (false, _) if focused => (tr!("system_add.prompt"), theme::FOCUS),
            (false, n) => (tr!("system_add.count", n = n), theme::MUTED),
        };
        text(p, rect.left_top() + vec2(g.s(24.0), g.s(22.0)), &label, g.s(15.0), false, color, Align2::LEFT_BOTTOM, 0.0);
        let input_rect =
            Rect::from_min_max(rect.left_top() + vec2(g.s(22.0), g.s(27.0)), rect.right_bottom() - vec2(g.s(22.0), g.s(5.0)));
        let id = egui::Id::new(SYS_FIELD_ID);
        let edit = egui::TextEdit::singleline(&mut self.sys_field)
            .id(id)
            .font(FontId::proportional(g.s(20.0)))
            .text_color(theme::TEXT)
            .hint_text(tr!("system_add.hint"))
            .frame(false)
            .desired_width(input_rect.width());
        let resp = ui.put(input_rect, edit);
        self.field_focus(ui, &resp, id);
    }

    fn draw_web_field(&mut self, ui: &mut egui::Ui, p: &Painter, g: &Grid, rect: Rect, focused: bool) {
        let (label, color) = match (&self.web_error, self.edit_field) {
            (Some(e), _) => (shorten(e, 110), theme::ERROR),
            (None, true) => (tr!("web_add.editing"), theme::MUTED),
            (None, false) if focused => (tr!("web_add.prompt"), theme::FOCUS),
            (None, false) => (tr!("web_add.label"), theme::MUTED),
        };
        text(p, rect.left_top() + vec2(g.s(24.0), g.s(22.0)), &label, g.s(15.0), false, color, Align2::LEFT_BOTTOM, 0.0);
        let input_rect =
            Rect::from_min_max(rect.left_top() + vec2(g.s(22.0), g.s(27.0)), rect.right_bottom() - vec2(g.s(22.0), g.s(5.0)));
        let id = egui::Id::new(WEB_FIELD_ID);
        let edit = egui::TextEdit::singleline(&mut self.web_field)
            .id(id)
            .font(FontId::proportional(g.s(20.0)))
            .text_color(theme::TEXT)
            .hint_text(tr!("web_add.hint"))
            .frame(false)
            .desired_width(input_rect.width());
        let resp = ui.put(input_rect, edit);
        if resp.changed() {
            self.web_error = None;
        }
        self.field_focus(ui, &resp, id);

        // Preview of the tile that will be added.
        if !self.web_field.trim().is_empty() && self.web_error.is_none() {
            let y = rect.bottom() + g.s(36.0);
            let (msg, color) = match webapps::parse_input(&self.web_field, &self.all_webapps(), &self.taken_ids) {
                Ok(app) => (tr!("web_add.preview", name = app.name, host = webapps::host(&app.url)), theme::TEXT),
                Err(e) => (e, theme::MUTED),
            };
            text(p, egui::pos2(rect.left() + g.s(24.0), y), &msg, g.s(18.0), false, color, Align2::LEFT_BOTTOM, 0.0);
        }
    }
}

/// Run network work off the UI thread. Unit tests never touch the network:
/// they feed results to `on_event` themselves.
fn worker(f: impl FnOnce() + Send + 'static) {
    if cfg!(test) {
        drop(f);
        return;
    }
    thread::spawn(f);
}

const LAYOUTS: [Layout; 2] = [Layout::Row, Layout::Grid];

fn layout_index(l: Layout) -> usize {
    LAYOUTS.iter().position(|&x| x == l).unwrap_or(0)
}

fn layout_label(l: Layout) -> String {
    match l {
        Layout::Row => tr!("display.row"),
        Layout::Grid => tr!("display.grid", n = GRID_COLUMNS),
    }
}

fn item_frame(p: &Painter, g: &Grid, rect: Rect, t: f32, fill: Color32) {
    let radius = Rounding::same(g.s(16.0));
    if t > 0.01 {
        p.rect_filled(rect.expand(g.s(4.0)), Rounding::same(g.s(20.0)), theme::FOCUS.gamma_multiply(0.10 * t));
    }
    let fill = theme::lerp(fill, theme::FOCUS_FILL, t);
    let stroke = Stroke::new(g.s(1.0 + 2.0 * t), theme::lerp(theme::LINE, theme::FOCUS, t));
    p.rect(rect, radius, fill, stroke);
}

/// "3.2 MB · released on 2026-12-04".
fn release_detail(r: &selfupdate::Release) -> String {
    let size = format!("{} MB", mb(r.size));
    if r.date.is_empty() {
        size
    } else {
        tr!("update.install_detail", size = size, date = r.date)
    }
}

/// Bytes as megabytes, one decimal: "3.2".
fn mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_000_000.0)
}

fn percent(done: u64, total: u64) -> u64 {
    if total == 0 {
        0
    } else {
        (done.min(total) * 100) / total
    }
}

/// Up to `max` lines of release notes (Markdown), as plain text, without
/// the headings.
fn notes_lines(notes: &str, max: usize) -> Vec<String> {
    notes
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.replace("**", ""))
        .map(|l| match l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            Some(rest) => format!("• {rest}"),
            None => l,
        })
        .take(max)
        .collect()
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use convergence_core::apps::RawApp;
    use std::fs;
    use std::sync::mpsc;

    fn page(name: &str) -> (SettingsPage, PathBuf) {
        let dir = std::env::temp_dir().join(format!("convergence-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("ubol")).unwrap();
        fs::write(dir.join("ubol/manifest.json"), r#"{"name":"uBOL","version":"1.0"}"#).unwrap();
        let src = |id: &str| Source::github(id, None, "o/r", Some(".zip"));
        let tile = |name: &str, kind: &str, ext: Vec<String>| {
            let r = RawApp {
                name: name.into(),
                kind: kind.into(),
                url: Some("https://example.org".into()),
                extensions: ext,
                ..Default::default()
            };
            AppEntry::from_raw(r, 0).unwrap()
        };
        let apps = [tile("Navigateur", "browser", vec![]), tile("Vidéo", "webapp", vec!["ubol".into()])];
        let mut p = SettingsPage::open(&dir, &[src("ubol"), src("absent")], &apps, &apps, &Saved::default(), Layout::Row);
        p.screen = None; // not the screen of the machine running the tests
        p.installed = Some("0.1.0-1".into()); // nor its convergence package
        for b in &mut p.builtin {
            b.found = None; // nor its programs (no update check against them)
        }
        (p, dir)
    }

    /// Position of `page` in the menu.
    fn at(page: Page) -> usize {
        MENU.iter().position(|p| *p == page).unwrap()
    }

    fn rel(v: &str) -> Release {
        Release { version: v.into(), url: "file:///nonexistent".into(), size: 0 }
    }

    fn ctx() -> (Sender<UiEvent>, egui::Context) {
        let (tx, _rx) = mpsc::channel();
        (tx, egui::Context::default())
    }

    #[test]
    fn menu_sections_and_back() {
        let (mut p, dir) = page("nav");
        let (tx, ctx) = ctx();
        assert_eq!(p.titles().0, ["Settings"], "tests run in English");
        assert_eq!(p.back_label(), "Back to home");
        p.set_focus(at(Page::Extensions));
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::Extensions);
        assert_eq!(p.titles().0, ["Settings", "Extensions"]);
        assert_eq!(p.len(), 3, "2 buttons + the installed extension (missing one hidden)");
        assert_eq!(p.used_by("ubol"), ["Navigateur", "Vidéo"]);
        for _ in 0..5 {
            p.action(UiAction::Move(Dir::Down), &tx, &ctx);
        }
        assert_eq!(p.focus(), 2, "clamped to the last row");
        p.set_focus(1);
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::Add);
        assert_eq!(p.len(), 1, "no suggestions, only the field");
        // A on the field starts editing; B leaves the field, then the page.
        p.action(UiAction::Activate, &tx, &ctx);
        assert!(p.edit_field);
        p.action(UiAction::Back, &tx, &ctx);
        assert!(!p.edit_field);
        assert_eq!(p.page, Page::Add);
        p.action(UiAction::Back, &tx, &ctx);
        assert_eq!(p.page, Page::Extensions);
        p.action(UiAction::Back, &tx, &ctx);
        assert!(matches!(p.action(UiAction::Back, &tx, &ctx), Outcome::Close));

        // After the pages: the terminal, opened as an app.
        assert_eq!(p.len(), MENU.len() + 2);
        p.terminal = Some(vec!["/usr/bin/xterm".into(), "-maximized".into()]);
        assert_eq!(p.items(0)[TERMINAL].detail, "Command line, for fixing things by hand · xterm");
        p.set_focus(MENU.len());
        match p.action(UiAction::Activate, &tx, &ctx) {
            Outcome::Launch(app) => {
                assert_eq!((app.id.as_str(), app.subtitle.as_str()), ("terminal", "xterm"));
                assert!(matches!(&app.kind, AppKind::Native { command } if command == &["/usr/bin/xterm", "-maximized"]));
            }
            _ => panic!("the terminal entry launches it"),
        }
        assert_eq!(p.page, Page::Menu);
        p.terminal = None;
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Toast(_, true)), "none installed");

        // Last entry: turning off, only after a second A in a row.
        p.action(UiAction::Move(Dir::Down), &tx, &ctx);
        assert_eq!((p.focus(), p.items(0).last().unwrap().title.as_str()), (p.len() - 1, "Turn off"));
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay));
        assert_eq!(p.items(0).last().unwrap().status, "A: confirm turning off");
        p.action(UiAction::Move(Dir::Up), &tx, &ctx);
        p.action(UiAction::Move(Dir::Down), &tx, &ctx);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay), "asked again after moving away");
        assert!(matches!(p.action(UiAction::Back, &tx, &ctx), Outcome::Close));
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay), "asked again after leaving");
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::PowerOff));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resolution_trial_keep_and_revert() {
        let (mut p, dir) = page("resolution");
        let (tx, ctx) = ctx();
        let mode = |w: u32, h: u32, rate: f64| Mode { name: format!("{w}x{h}"), width: w, height: h, rate };
        display::FAKE.with(|f| {
            *f.borrow_mut() = Some(display::Output {
                name: "HDMI-1".into(),
                modes: vec![mode(3840, 2160, 30.0), mode(1920, 1080, 59.94)],
                native: Some(0),
                current: Some(1),
            })
        });
        p.screen = display::output();
        assert_eq!(p.items(0)[at(Page::Resolution)].detail, "1920 × 1080");
        p.set_focus(at(Page::Resolution));
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!((p.page, p.focus()), (Page::Resolution, 1), "starts on the mode in use");
        let items = p.items(1);
        assert_eq!((items[0].detail.as_str(), items[1].detail.as_str()), ("30 Hz · native", "59.94 Hz"));
        assert_eq!(items[1].status, "Active");

        // A: switched, waiting to be kept; A again keeps it (native: saved as "").
        p.set_focus(0);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::ScreenChanged(None)));
        assert_eq!(p.screen.as_ref().unwrap().current, Some(0));
        assert!(p.items(0)[0].status.starts_with("A: keep · back in "));
        match p.action(UiAction::Activate, &tx, &ctx) {
            Outcome::SaveResolution(key, msg) => assert_eq!((key.as_str(), msg.as_str()), ("", "Resolution kept: 3840 × 2160")),
            _ => panic!("kept"),
        }
        assert!(p.trial.is_none());

        // Not kept in time: switched back.
        p.set_focus(1);
        p.action(UiAction::Activate, &tx, &ctx);
        assert!(p.tick().is_none(), "still waiting");
        p.trial.as_mut().unwrap().until = Instant::now() - Duration::from_secs(1);
        match p.tick() {
            Some(Outcome::ScreenChanged(Some((msg, false)))) => assert_eq!(msg, "Back to 3840 × 2160"),
            _ => panic!("switched back"),
        }
        assert_eq!(p.screen.as_ref().unwrap().current, Some(0));

        // A on the mode in use: just saved.
        p.set_focus(0);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::SaveResolution(k, m) if k.is_empty() && m.is_empty()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shell_update_check_download_install_restart() {
        let (mut p, dir) = page("shellupdate");
        let (tx, ctx) = ctx();
        let release = selfupdate::Release {
            version: "0.2.0-1".into(),
            url: "https://example.org/convergence_0.2.0-1_amd64.deb".into(),
            size: 3_000_000,
            sha256: "ab".into(),
            date: "2027-01-10".into(),
            notes: "## Changes\n- Faster\n* **Bold** item".into(),
        };
        assert_eq!(p.items(0)[at(Page::Update)].detail, "Version 0.1.0-1");

        // Opening the page looks for a release.
        p.set_focus(at(Page::Update));
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::Update);
        assert!(matches!(p.shell, Shell::Checking) && p.busy());
        assert!(p.on_event(ExtEvent::ShellRelease(Ok(None)), &tx, &ctx).is_none());
        assert!(matches!(p.shell, Shell::UpToDate));
        assert!(p.items(0)[0].check);

        // A checks again; a release is found.
        p.action(UiAction::Activate, &tx, &ctx);
        p.on_event(ExtEvent::ShellRelease(Ok(Some(release.clone()))), &tx, &ctx);
        let row = &p.items(0)[0];
        assert_eq!((row.title.as_str(), row.status.as_str(), row.dot), ("Update to 0.2.0-1", "A: update", true));
        assert_eq!(row.detail, "3.0 MB · released on 2027-01-10");
        assert_eq!(p.updates(), 1, "a dot on the Settings tile");

        // A: download, with progress, then install.
        p.action(UiAction::Activate, &tx, &ctx);
        assert!(matches!(p.shell, Shell::Downloading(_, 0)));
        p.on_event(ExtEvent::ShellProgress(1_500_000), &tx, &ctx);
        assert_eq!(p.shell_summary(), "Downloading version 0.2.0-1… 50 %");
        p.action(UiAction::Activate, &tx, &ctx); // busy: nothing starts again
        assert!(matches!(p.shell, Shell::Downloading(_, 1_500_000)));
        p.on_event(ExtEvent::ShellInstalling, &tx, &ctx);
        assert!(matches!(p.shell, Shell::Installing(_)));

        // A failure can be retried.
        let msg = p.on_event(ExtEvent::ShellInstalled(Err("pkexec: cancelled".into())), &tx, &ctx);
        assert_eq!(msg, Some(("Update failed: pkexec: cancelled".to_string(), true)));
        assert_eq!(p.items(0)[0].title, "Try again: update to 0.2.0-1");
        p.action(UiAction::Activate, &tx, &ctx);
        assert!(matches!(p.shell, Shell::Downloading(..)));

        // Leaving Settings and coming back: the update goes on.
        let mut again = page("shellupdate2").0;
        again.carry_over(&p);
        assert!(matches!(again.shell, Shell::Downloading(..)));

        // Installed: "Restarting…", then the launcher is asked to restart.
        let msg = p.on_event(ExtEvent::ShellInstalled(Ok(())), &tx, &ctx);
        assert_eq!(msg, Some(("Convergence 0.2.0-1 installed: restarting".to_string(), false)));
        assert!(selfupdate::RESTART.swap(false, std::sync::atomic::Ordering::SeqCst));
        assert!(matches!(p.shell, Shell::Restarting(_)) && p.busy());
        assert!(p.tick().is_none(), "not right away");
        p.restart_at = Some(Instant::now());
        assert!(matches!(p.tick(), Some(Outcome::Restart)));
        assert!(p.tick().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shell_update_quiet_check() {
        let (mut p, dir) = page("shellquiet");
        let (tx, ctx) = ctx();
        p.check_updates_quietly(&tx, &ctx);
        assert!(matches!(p.shell, Shell::Checking));
        // Offline at start-up: no message, tried again later.
        assert!(p.on_event(ExtEvent::ShellRelease(Err("offline".into())), &tx, &ctx).is_none());
        assert!(matches!(p.shell, Shell::Idle));
        p.quiet.clear(); // the extension checks (their workers don't run in tests)
        assert!(p.take_quiet_failure());
        // A failed check by hand shows its error.
        p.go(Page::Update);
        p.action(UiAction::Activate, &tx, &ctx);
        p.on_event(ExtEvent::ShellRelease(Err("no network".into())), &tx, &ctx);
        assert_eq!(p.shell_summary(), "no network");
        assert_eq!(p.items(0)[0].status, "A: check");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn release_notes_as_plain_lines() {
        let lines = notes_lines("## Changes\n\n- Faster\n* **Bold** item\nMore", 3);
        assert_eq!(lines, ["• Faster", "• Bold item", "More"]);
        assert_eq!((percent(5, 0), percent(1, 3), percent(9, 3)), (0, 33, 100));
        assert_eq!(mb(3_163_144), "3.2");
    }

    #[test]
    fn layout_setting() {
        let (mut p, dir) = page("layout");
        let (tx, ctx) = ctx();
        p.action(UiAction::Activate, &tx, &ctx); // Affichage
        assert_eq!(p.page, Page::Display);
        assert_eq!(p.focus(), 0, "starts on the layout in use");
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay), "already row");
        assert!(matches!(p.action(UiAction::Move(Dir::Right), &tx, &ctx), Outcome::Stay), "moving only moves focus");
        assert_eq!(p.layout, Layout::Row);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::SetLayout(Layout::Grid)));
        p.action(UiAction::Back, &tx, &ctx);
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.focus(), 1, "reopens on grid");
        p.action(UiAction::Move(Dir::Left), &tx, &ctx);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::SetLayout(Layout::Row)));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn language_page() {
        let (mut p, dir) = page("language");
        let (tx, ctx) = ctx();
        assert_eq!(p.items(0)[at(Page::Language)].detail, "English", "menu shows the language in use");
        p.set_focus(at(Page::Language));
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::Language);
        assert_eq!(p.titles().0, ["Settings", "Language"]);
        let names: Vec<String> = p.items(0).into_iter().map(|i| i.title).collect();
        assert_eq!(names[..3], ["English", "Français", "Español"], "each in its own language");
        assert_eq!(p.focus(), 0, "starts on the language in use");
        assert!(p.items(0)[0].check);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay), "already in use");
        p.action(UiAction::Move(Dir::Down), &tx, &ctx);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::SetLanguage(c) if c == "fr"));
        // Last row: add a language, picked from a list.
        let last = p.len() - 1;
        assert_eq!(p.items(0)[last].title, "Add a language…");
        p.set_focus(last);
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::AddLanguage);
        assert_eq!(p.titles().0, ["Settings", "Language", "Add"]);
        assert_eq!(p.items(0)[0].title, "Deutsch");
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::AddLanguage(c) if c == "de"));
        p.action(UiAction::Back, &tx, &ctx);
        assert_eq!((p.page, p.focus()), (Page::Language, last), "back on the add button");
        p.action(UiAction::Back, &tx, &ctx);
        assert_eq!(p.page, Page::Menu);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn spotify_connect_install_toggle_update() {
        let (mut p, dir) = page("spotify");
        let (tx, ctx) = ctx();
        p.spotify = SpotifyState::new(dir.join("spotifyd"));
        p.set_spotify(false, "Salon");
        let program = std::env::var_os("PATH").and_then(|v| convergence_core::launch::find_in_path("spotifyd", Some(&v)));
        if program.is_some() {
            return; // a spotifyd of this machine would be used: not this test's case
        }
        p.go(MENU[at(Page::Spotify)]);
        assert_eq!(p.len(), 1);
        assert_eq!(p.items(0)[0].status, "A: install");
        // Not installed: A downloads it (no worker in tests), then turns it on.
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Toast(_, false)));
        assert!(p.busy() && p.items(0)[0].busy);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay), "busy");
        let msg = p.on_event(ExtEvent::Spotify(Err("offline".into())), &tx, &ctx);
        assert_eq!(msg, Some(("Can't install spotifyd: offline".into(), true)));
        assert!(!p.spotify.enabled && p.items(0)[0].detail.contains("offline"));
        // Installed (the worker put the program in place).
        p.action(UiAction::Activate, &tx, &ctx);
        let sd = dir.join("spotifyd");
        fs::create_dir_all(&sd).unwrap();
        fs::write(sd.join("spotifyd"), "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(sd.join("spotifyd"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(sd.join("version"), "0.4.2").unwrap();
        let msg = p.on_event(ExtEvent::Spotify(Ok(Some("0.4.2".into()))), &tx, &ctx).unwrap();
        assert!(msg.0.contains("“Salon”"), "{msg:?}");
        assert!(matches!(p.take_outcome(), Some(Outcome::SetSpotify(true, _))));
        assert!(p.spotify.enabled);
        assert_eq!(p.len(), 2, "on / off + spotifyd's version");
        assert_eq!(p.items(1)[1].title, "spotifyd 0.4.2");
        // A turns it off, A again on.
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::SetSpotify(false, _)));
        assert_eq!(p.items(0)[0].status, "A: turn on");
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::SetSpotify(true, _)));
        // The version row looks for an update: none newer.
        p.action(UiAction::Move(Dir::Down), &tx, &ctx);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Toast(_, false)));
        let msg = p.on_event(ExtEvent::Spotify(Ok(None)), &tx, &ctx);
        assert_eq!(msg, Some(("spotifyd is up to date (0.4.2).".into(), false)));
        assert!(p.spotify.enabled, "still on");
        // The menu says it.
        p.action(UiAction::Back, &tx, &ctx);
        assert_eq!(p.items(0)[at(Page::Spotify)].detail, "On · “Salon” in Spotify › Devices");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn config_programs_hide_and_show() {
        let (mut p, dir) = page("configprog");
        let (tx, ctx) = ctx();
        p.config_programs.push(ConfigProgram { id: "nas".into(), name: "Films du NAS".into(), command: vec!["kodi".into()] });
        p.go(Page::SystemApps);
        let row = 1 + p.builtin.len();
        assert_eq!(p.len(), row + 1, "add button + built-ins + the config.toml program");
        p.set_focus(row);
        let item = &p.items(row)[row];
        assert_eq!((item.title.as_str(), item.detail.as_str()), ("Films du NAS", "kodi · config.toml"));
        // Hidden after A twice, shown again with one A.
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay));
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not hidden") };
        assert_eq!(saved.hidden, ["nas"]);
        assert!(p.items(row)[row].detail.ends_with("hidden from the home screen"), "{}", p.items(row)[row].detail);
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not shown") };
        assert!(saved.hidden.is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn system_apps_install_hide_and_add() {
        let (mut p, dir) = page("system");
        let (tx, ctx) = ctx();
        p.set_focus(at(Page::SystemApps));
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::SystemApps);
        assert_eq!(p.titles().0, ["Settings", "System apps"]);
        assert_eq!(p.len(), 3, "add button + Steam + Kodi");
        // Whatever this computer has: Steam not installed, Flatpak available.
        // (In tests, worker() drops the job: nothing is ever installed.)
        p.builtin[0].found = None;
        p.builtin[0].in_config = false;
        p.installer = Some(Installer::Flatpak);
        p.set_focus(1);
        let item = &p.items(1)[1];
        assert_eq!((item.title.as_str(), item.status.as_str()), ("Steam", "A: install"));
        assert_eq!(p.items(0)[1].status, "Disabled", "unfocused");
        // A twice: a big download, so it asks first.
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay));
        assert_eq!(p.items(1)[1].status, "A: confirm (large download)");
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Toast(_, false)));
        assert!(p.builtin[0].installing && p.busy());
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay), "nothing while installing");
        let msg = p.on_event(ExtEvent::SystemInstalled { id: "steam".into(), result: Err("no network".into()) }, &tx, &ctx);
        assert_eq!(msg, Some(("Can't install Steam: no network".into(), true)));
        assert!(!p.builtin[0].installing);
        // No way to install it here: says so. (The event looked for Steam
        // again, on this computer: pretend once more it isn't there.)
        p.builtin[0].found = None;
        p.installer = None;
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Toast(_, true)));
        // Installed: hidden after A twice, shown again with one A.
        p.builtin[0].found = Some(Found::Program("/usr/games/steam".into()));
        assert_eq!(p.items(1)[1].detail, "Installed · /usr/games/steam");
        p.action(UiAction::Activate, &tx, &ctx);
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not hidden") };
        assert_eq!(saved.hidden, ["steam"]);
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not shown") };
        assert!(saved.hidden.is_empty());

        // Add a program: the list narrows as the name is typed.
        let app = |name: &str, cmd: &str| DesktopApp {
            name: name.into(),
            generic: None,
            command: vec![cmd.into()],
            icon: None,
            search: cmd.into(),
        };
        p.desktop_apps = vec![app("Firefox", "firefox"), app("GIMP", "gimp"), app("Steam", "steam")];
        p.set_focus(0);
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::AddSystem);
        assert_eq!(p.titles().0, ["Settings", "System apps", "Add"]);
        assert_eq!(p.len(), 4, "field + every program while empty");
        assert_eq!(p.items(0)[3].status, "On the home screen", "Steam is installed");
        p.sys_field = "gi".into();
        assert_eq!(p.items(0).iter().skip(1).map(|i| i.title.clone()).collect::<Vec<_>>(), ["GIMP"]);
        // Enter in the field adds the first match.
        p.edit_field = true;
        let Outcome::WebApps(saved, msg) = p.submit_sys_field() else { panic!("not added") };
        assert_eq!(msg, "“GIMP” added to the home screen.");
        assert_eq!((saved.system[0].id.as_str(), saved.system[0].command.clone()), ("sys-gimp", vec!["gimp".to_string()]));
        let row = 1 + p.builtin.len();
        assert_eq!((p.page, p.focus()), (Page::SystemApps, row), "on the new row");
        assert_eq!(p.items(row)[row].detail, "gimp · added here");
        // Twice: already on the home screen.
        p.go(Page::AddSystem);
        p.sys_field = "GIMP".into();
        assert!(matches!(p.submit_sys_field(), Outcome::Toast(_, false)));
        p.sys_field = "zzz-no-such-program".into();
        assert!(matches!(p.submit_sys_field(), Outcome::Toast(_, true)));
        // Removed after A twice.
        p.go(Page::SystemApps);
        p.set_focus(row);
        p.action(UiAction::Activate, &tx, &ctx);
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not removed") };
        assert!(saved.system.is_empty());

        // Kodi: config.toml has a tile for it, but it isn't installed: it
        // can be installed here all the same.
        assert_eq!(p.builtin[1].app.id, "kodi");
        p.builtin[1].in_config = true;
        p.builtin[1].found = None;
        p.installer = Some(Installer::Flatpak);
        p.set_focus(2);
        assert_eq!(p.items(2)[2].status, "A: install");
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay));
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Toast(_, false)));
        assert!(p.builtin[1].installing);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn system_app_updates_dots_and_update() {
        let (mut p, dir) = page("app-updates");
        let (tx, ctx) = ctx();
        p.builtin[0].found = Some(Found::Program("/usr/games/steam".into()));
        // What the start-up check found (Flatpak / apt).
        let found = vec![("steam".to_string(), UpdateSource::Apt("steam-installer".into()))];
        assert!(p.on_event(ExtEvent::AppUpdates { found, failed: false }, &tx, &ctx).is_none(), "quiet");
        assert_eq!(p.updates(), 1, "the Settings tile shows it");
        let menu = p.items(0);
        assert!(menu[at(Page::SystemApps)].dot && menu[at(Page::SystemApps)].detail.starts_with("1 update available"));
        assert!(!menu[at(Page::Extensions)].dot, "not an extension update");

        p.set_focus(at(Page::SystemApps));
        p.action(UiAction::Activate, &tx, &ctx);
        assert!(p.items(0)[1].dot);
        assert_eq!(p.items(0)[1].status, "Update available");
        p.set_focus(1);
        assert_eq!(p.items(1)[1].status, "A: update");
        // A updates (instead of hiding the tile).
        match p.action(UiAction::Activate, &tx, &ctx) {
            Outcome::Toast(msg, false) => assert_eq!(msg, "Updating Steam…"),
            _ => panic!("update started"),
        }
        assert_eq!(p.items(1)[1].status, "Updating…");
        assert!(p.busy());
        let msg = p.on_event(ExtEvent::AppUpdated { id: "steam".into(), result: Ok(()) }, &tx, &ctx);
        assert_eq!(msg, Some(("Steam is up to date".into(), false)));
        assert_eq!(p.updates(), 0);
        // Kept when Settings is rebuilt (like extension updates).
        p.app_updates = vec![("steam".to_string(), UpdateSource::Apt("steam-installer".into()))];
        let (mut fresh, dir2) = page("app-updates-2");
        fresh.builtin[0].found = Some(Found::Program("/usr/games/steam".into()));
        fresh.carry_over(&p);
        assert_eq!(fresh.updates(), 1);
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(dir2).unwrap();
    }

    #[test]
    fn web_apps_add_and_remove() {
        let (mut p, dir) = page("web");
        let (tx, ctx) = ctx();
        p.set_focus(at(Page::WebApps));
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::WebApps);
        assert_eq!(p.len(), 2, "add button + the configured web app");
        // A config.toml tile: A twice hides it, A once shows it again.
        p.set_focus(1);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay));
        assert_eq!(p.confirm_remove, Some(0));
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not hidden") };
        assert_eq!(saved.hidden, ["video"]);
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not shown") };
        assert!(saved.hidden.is_empty());
        p.set_focus(0);
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.page, Page::AddWeb);
        assert_eq!(p.titles().0, ["Settings", "Web apps", "Add"]);
        p.web_field = "pas un lien".into();
        assert!(matches!(p.submit_web_field(&tx, &ctx), Outcome::Stay));
        assert!(p.web_error.is_some());
        p.web_field = "https://example.org/".into();
        assert!(matches!(p.submit_web_field(&tx, &ctx), Outcome::Stay), "site already has a configured tile");
        p.web_field = "Vidéo https://www.arte.tv".into();
        let Outcome::WebApps(saved, _) = p.submit_web_field(&tx, &ctx) else { panic!("not added") };
        assert_eq!(saved.apps[0].id, "web-video", "not the configured tile's id");
        assert_eq!((p.page, p.focus()), (Page::WebApps, 2), "back on the list, on the new tile");
        assert!(p.web_field.is_empty());
        // The icon arrives later: the tile takes it and its colour.
        assert_eq!(p.fetching_icons, ["web-video"]);
        assert!(p.busy(), "page kept while fetching");
        let icon = crate::siteicon::SiteIcon { path: "/i/web-video.png".into(), color: Some("#e50914".into()) };
        assert!(p.on_event(ExtEvent::WebIcon { id: "web-video".into(), result: Ok(icon) }, &tx, &ctx).is_none());
        let Some(Outcome::WebApps(saved, msg)) = p.take_outcome() else { panic!("no update") };
        assert_eq!((saved.apps[0].icon.as_deref(), saved.apps[0].color.as_deref()), (Some("/i/web-video.png"), Some("#e50914")));
        assert!(msg.is_empty(), "silent");
        assert!(p.fetching_icons.is_empty());
        // A asks, a move cancels, A twice removes.
        p.action(UiAction::Activate, &tx, &ctx);
        assert_eq!(p.confirm_remove, Some(1));
        p.action(UiAction::Move(Dir::Up), &tx, &ctx);
        assert_eq!(p.confirm_remove, None);
        p.action(UiAction::Move(Dir::Down), &tx, &ctx);
        assert!(matches!(p.action(UiAction::Activate, &tx, &ctx), Outcome::Stay));
        let Outcome::WebApps(saved, _) = p.action(UiAction::Activate, &tx, &ctx) else { panic!("not removed") };
        assert!(saved.apps.is_empty());
        assert_eq!(p.focus(), 1, "clamped to the configured tile");
        p.action(UiAction::Back, &tx, &ctx);
        assert_eq!(p.page, Page::Menu);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn field_searches_names_and_lists_results() {
        let (mut p, dir) = page("field");
        let (tx, ctx) = ctx();
        p.go(Page::Add);
        p.field = "example.com/page".into();
        assert!(matches!(p.submit_field(&tx, &ctx), Outcome::Stay));
        assert!(p.field_error.is_some());

        p.field = "sponsor block".into();
        p.submit_field(&tx, &ctx);
        assert!(matches!(&p.search, Search::Running(q) if q == "sponsor block"));
        // A stale answer is ignored; the matching one fills the list.
        let found = |id: &str| SearchResult { store_id: id.into(), name: "SB".into(), description: "d".into(), publisher: None };
        let stale = ExtEvent::Searched { query: "old".into(), result: Ok(vec![found("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")]) };
        assert!(p.on_event(stale, &tx, &ctx).is_none());
        assert_eq!(p.len(), 1);
        let ok = ExtEvent::Searched { query: "sponsor block".into(), result: Ok(vec![found("mnjggcdmjocbbbhaepdhchncahnbgone")]) };
        p.on_event(ok, &tx, &ctx);
        assert_eq!(p.len(), 2);
        assert_eq!(p.focus(), 1, "focus jumps to the first result");
        let named = ExtEvent::Publisher { store_id: "mnjggcdmjocbbbhaepdhchncahnbgone".into(), name: Some("Ajay".into()) };
        p.on_event(named, &tx, &ctx);
        assert_eq!(p.results()[0].publisher.as_deref(), Some("Ajay"));
        assert_eq!(p.items(1)[1].byline, "by Ajay");

        // A on a result queues its install (check runs in a thread).
        p.action(UiAction::Activate, &tx, &ctx);
        let row = p.rows.iter().find(|r| r.ext.id == "mnjggcdmjocbbbhaepdhchncahnbgone").unwrap();
        assert!(matches!(row.status, Status::Checking));
        assert_eq!(row.ext.source.as_ref().unwrap().webstore.as_deref(), Some("mnjggcdmjocbbbhaepdhchncahnbgone"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn quiet_check_shows_only_dots() {
        let (mut p, dir) = page("quiet");
        let (tx, ctx) = ctx();
        p.check_updates_quietly(&tx, &ctx);
        assert_eq!(p.quiet, ["ubol"], "only installed extensions with a source");
        p.on_event(ExtEvent::ShellRelease(Ok(None)), &tx, &ctx); // Convergence: up to date
        // Offline at boot: no message, nothing marked, retry possible.
        assert!(p.on_event(ExtEvent::Checked { id: "ubol".into(), result: Err("offline".into()), then_install: false }, &tx, &ctx).is_none());
        assert!(matches!(p.rows[0].status, Status::Idle));
        assert!(p.take_quiet_failure());
        assert!(!p.take_quiet_failure(), "reported once");
        // An update: dot on the menu item and the row, counted for the tile.
        p.check_updates_quietly(&tx, &ctx);
        assert!(p.on_event(ExtEvent::Checked { id: "ubol".into(), result: Ok(rel("2.0")), then_install: false }, &tx, &ctx).is_none());
        assert_eq!(p.updates(), 1);
        assert!(p.items(0)[at(Page::Extensions)].dot, "Browser extensions");
        assert!(p.items(0)[at(Page::Extensions)].detail.starts_with("1 update available"));
        p.go(Page::Extensions);
        assert_eq!(p.focus(), 2, "opens on the extension to update");
        assert!(p.items(0)[2].dot, "the extension's row");
        // Reopening keeps it while the same version is installed.
        let (mut fresh, dir2) = page("quiet2");
        fresh.carry_over(&p);
        assert_eq!(fresh.updates(), 1);
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(dir2).unwrap();
    }

    #[test]
    fn missing_icons_fetched_quietly() {
        let (_, dir) = page("icons");
        let (tx, ctx) = ctx();
        let have = dir.join("have.png");
        fs::write(&have, b"png").unwrap();
        let app = |id: &str, icon: Option<&Path>| UserWebApp {
            id: id.into(),
            name: id.into(),
            url: "https://x.tld".into(),
            icon: icon.map(|p| p.display().to_string()),
            color: None,
        };
        let saved = Saved {
            hidden: vec![],
            apps: vec![app("none", None), app("gone", Some(&dir.join("gone.png"))), app("ok", Some(&have))],
            system: vec![],
        };
        let mut p = SettingsPage::open(&dir, &[], &[], &[], &saved, Layout::Row);
        p.fetch_missing_icons(&tx, &ctx);
        assert_eq!(p.fetching_icons, ["none", "gone"]);
        p.fetch_missing_icons(&tx, &ctx);
        assert_eq!(p.fetching_icons.len(), 2, "not twice");
        // A site without icon at boot: no message.
        assert!(p.on_event(ExtEvent::WebIcon { id: "none".into(), result: Err("x".into()) }, &tx, &ctx).is_none());
        assert!(p.take_outcome().is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn check_results_update_rows() {
        let (mut p, dir) = page("check");
        let (tx, ctx) = ctx();
        let checked = |id: &str, result| ExtEvent::Checked { id: id.into(), result, then_install: false };

        assert!(p.on_event(checked("ubol", Ok(rel("1.0"))), &tx, &ctx).is_none());
        assert!(matches!(p.rows[0].status, Status::UpToDate));

        p.on_event(checked("ubol", Ok(rel("2.0"))), &tx, &ctx);
        assert!(matches!(&p.rows[0].status, Status::Available(r) if r.version == "2.0"));

        let (msg, err) = p.on_event(checked("absent", Err("réseau".into())), &tx, &ctx).unwrap();
        assert!(err && msg.contains("réseau"));
        assert!(matches!(p.rows[1].status, Status::Error(_)));

        let done = ExtEvent::Installed { id: "ubol".into(), result: Ok(Installed { name: "uBOL".into(), version: "2.0".into() }) };
        let (msg, err) = p.on_event(done, &tx, &ctx).unwrap();
        assert!(!err && msg.contains("2.0") && msg.contains("updated"));
        assert_eq!(p.rows[0].ext.installed.as_ref().unwrap().version, "2.0");
        assert!(matches!(p.rows[0].status, Status::UpToDate));
        fs::remove_dir_all(dir).unwrap();
    }
}
