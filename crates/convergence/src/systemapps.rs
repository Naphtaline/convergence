//! System apps: programs installed on the computer, shown as native tiles.
//!
//! - **Built in** ([`CATALOGUE`]: Steam, Kodi): a tile appears on the home
//!   screen by itself once the program is installed (system package or
//!   Flatpak), and a config.toml tile for one that isn't is left out. Not
//!   installed, Settings › System apps offers to install it: Flatpak from
//!   Flathub for the user (no password), else the system package through
//!   pkexec.
//! - **Updates**: at start-up, Flatpak and apt are asked which of these
//!   programs have one ([`check_updates`]); A in Settings installs it.
//! - **Added** from Settings › System apps › Add: any program with a
//!   `.desktop` entry (picked from a list filtered as the name is typed), or
//!   a command on `$PATH`. Saved in `webapps.toml` ([`UserSystemApp`]).

use std::collections::HashSet;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use convergence_core::apps::{slugify, AppEntry, AppKind, RawApp};
use convergence_core::launch::find_in_path;
use serde::{Deserialize, Serialize};

/// A program Convergence knows how to find, launch and install.
#[derive(Debug)]
pub struct SystemApp {
    /// Tile id (also what `hidden` lists).
    pub id: &'static str,
    pub name: &'static str,
    /// Subtitle (i18n key).
    pub subtitle: &'static str,
    /// Executable names looked up on `$PATH`.
    pub programs: &'static [&'static str],
    /// Arguments for a TV: Steam opens in Big Picture mode.
    pub args: &'static [&'static str],
    /// Title (part) of the app's TV window. With the app already running,
    /// the command only hands over to it and quits: the launcher then follows
    /// this window instead of the process.
    pub window: Option<&'static str>,
    /// Arguments that make the running app quit cleanly; used whenever the
    /// user goes back to the home screen (Steam keeps running otherwise).
    pub stop: &'static [&'static str],
    /// Process name (`/proc/<pid>/comm`) of the running app, Flatpak or not.
    pub process: &'static str,
    /// Flathub application id.
    pub flatpak: &'static str,
    /// Debian / Ubuntu package.
    pub apt: &'static str,
    /// Drawn logo (see ui/icons.rs).
    pub icon: &'static str,
    pub color: &'static str,
}

pub const CATALOGUE: &[SystemApp] = &[SystemApp {
    id: "steam",
    name: "Steam",
    subtitle: "system.steam_subtitle",
    programs: &["steam"],
    // The flag for a fresh start; the link for a Steam already running
    // (it ignores flags then, but follows steam:// links).
    args: &["-bigpicture", "steam://open/bigpicture"],
    window: Some("Big Picture"),
    stop: &["-shutdown"],
    process: "steam",
    flatpak: "com.valvesoftware.Steam",
    apt: "steam-installer",
    icon: "steam",
    color: "#1a9fff",
}, SystemApp {
    id: "kodi",
    name: "Kodi",
    subtitle: "system.kodi_subtitle",
    programs: &["kodi"],
    args: &[],
    window: None,
    stop: &[],
    process: "kodi.bin",
    flatpak: "tv.kodi.Kodi",
    apt: "kodi",
    icon: "kodi",
    color: "#17b2e7",
}];

/// Where an installed built-in app was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Program(PathBuf),
    Flatpak,
}

/// How a built-in app can be installed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installer {
    /// `flatpak install --user flathub …`: no password.
    Flatpak,
    /// `pkexec apt-get install …`: asks for the administrator password.
    Apt,
}

pub fn path_var() -> Option<OsString> {
    env::var_os("PATH")
}

/// Installed? The system program first (it gets the system's own updates),
/// then a Flatpak (user or system-wide).
pub fn find(app: &SystemApp) -> Option<Found> {
    let path = path_var();
    if let Some(p) = app.programs.iter().find_map(|name| find_in_path(name, path.as_deref())) {
        return Some(Found::Program(p));
    }
    flatpak_installed(app.flatpak).then_some(Found::Flatpak)
}

fn flatpak_installed(id: &str) -> bool {
    flatpak_dirs().iter().any(|d| d.join("app").join(id).join("current").exists())
}

/// User installation first, then the system one.
fn flatpak_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match env::var_os("FLATPAK_USER_DIR").filter(|v| !v.is_empty()) {
        Some(d) => dirs.push(PathBuf::from(d)),
        None => dirs.push(user_data_dir().join("flatpak")),
    }
    dirs.push(PathBuf::from("/var/lib/flatpak"));
    dirs
}

fn user_data_dir() -> PathBuf {
    match env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/share"),
    }
}

pub fn installer() -> Option<Installer> {
    let path = path_var();
    if find_in_path("flatpak", path.as_deref()).is_some() {
        Some(Installer::Flatpak)
    } else if find_in_path("apt-get", path.as_deref()).is_some() && find_in_path("pkexec", path.as_deref()).is_some() {
        Some(Installer::Apt)
    } else {
        None
    }
}

pub fn command(app: &SystemApp, found: &Found) -> Vec<String> {
    let mut cmd = match found {
        Found::Program(p) => vec![p.display().to_string()],
        Found::Flatpak => vec!["flatpak".into(), "run".into(), app.flatpak.into()],
    };
    cmd.extend(app.args.iter().map(|a| a.to_string()));
    cmd
}

/// The tile of an installed built-in app.
pub fn tile(app: &SystemApp, found: &Found, index: usize) -> Option<AppEntry> {
    let raw = RawApp {
        id: Some(app.id.into()),
        name: app.name.into(),
        subtitle: Some(tr!(app.subtitle)),
        kind: "native".into(),
        command: command(app, found),
        icon: Some(app.icon.into()),
        color: Some(app.color.into()),
        // Steam reads the controller itself.
        controller: Some("passthrough".into()),
        ..Default::default()
    };
    AppEntry::from_raw(raw, index).ok()
}

/// What identifies a program across tiles: the executable's file name, or
/// the Flatpak id for `flatpak run <id>`.
pub fn program_key(command: &[String]) -> Option<String> {
    let first = command.first()?;
    let base = Path::new(first).file_name()?.to_string_lossy().to_string();
    if base == "flatpak" {
        return command.iter().skip_while(|a| *a != "run").skip(1).find(|a| !a.starts_with('-')).cloned();
    }
    // `sh -c 'steam %U'`, `env VAR=1 steam`: the program inside.
    if matches!(base.as_str(), "sh" | "bash") && command.get(1).map(String::as_str) == Some("-c") {
        let inner = command.get(2)?;
        let words: Vec<String> = inner.split_whitespace().filter(|w| !w.contains('=')).map(String::from).collect();
        return program_key(&words);
    }
    if base == "env" {
        let rest: Vec<String> = command[1..].iter().filter(|a| !a.contains('=') && !a.starts_with('-')).cloned().collect();
        return program_key(&rest);
    }
    Some(base)
}

/// A command as shown in lists: Flatpak's options left out.
pub fn short_command(command: &[String]) -> String {
    match (command.first().and_then(|c| Path::new(c).file_name()), program_key(command)) {
        (Some(base), Some(key)) if base == "flatpak" => format!("flatpak run {key}"),
        _ => command.join(" "),
    }
}

/// Programs of the native tiles in `apps`.
pub fn keys_of(apps: &[AppEntry]) -> HashSet<String> {
    apps.iter()
        .filter_map(|a| match &a.kind {
            AppKind::Native { command } => program_key(command),
            _ => None,
        })
        .collect()
}

/// The window to follow for a tile running a built-in app (Steam's Big
/// Picture), config.toml tiles included.
pub fn handoff_window(app: &AppEntry) -> Option<&'static str> {
    let AppKind::Native { command } = &app.kind else { return None };
    let key = program_key(command)?;
    CATALOGUE.iter().find(|c| is_builtin_program(c, &key)).and_then(|c| c.window)
}

/// The command that makes a tile's built-in app quit cleanly (`steam
/// -shutdown`, `flatpak run com.valvesoftware.Steam -shutdown`).
pub fn stop_command(app: &AppEntry) -> Option<Vec<String>> {
    let AppKind::Native { command } = &app.kind else { return None };
    let key = program_key(command)?;
    let sys = CATALOGUE.iter().find(|c| is_builtin_program(c, &key)).filter(|c| !c.stop.is_empty())?;
    let mut cmd = if key == sys.flatpak {
        vec!["flatpak".to_string(), "run".to_string(), key]
    } else if Path::new(&command[0]).file_name().is_some_and(|f| f.to_string_lossy() == key) {
        vec![command[0].clone()]
    } else {
        vec![key] // `sh -c '… steam'`: the program itself
    };
    cmd.extend(sys.stop.iter().map(|a| a.to_string()));
    Some(cmd)
}

/// Is the tile's built-in app running (started by us or not)? A stop
/// command sent to no instance could start one instead.
pub fn is_running(app: &AppEntry) -> bool {
    let AppKind::Native { command } = &app.kind else { return false };
    let Some(key) = program_key(command) else { return false };
    let Some(sys) = CATALOGUE.iter().find(|c| is_builtin_program(c, &key)) else { return false };
    process_named(sys.process)
}

fn process_named(name: &str) -> bool {
    let Ok(dir) = fs::read_dir("/proc") else { return false };
    dir.flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .any(|e| fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == name))
}

/// Start `cmd` without waiting for it (reaped on a thread).
pub fn run_detached(cmd: &[String]) -> bool {
    let Some((program, args)) = cmd.split_first() else { return false };
    match Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            true
        }
        Err(e) => {
            eprintln!("convergence: {program}: {e}");
            false
        }
    }
}

/// Same program as a built-in app?
pub fn is_builtin_program(app: &SystemApp, key: &str) -> bool {
    app.programs.contains(&key) || app.flatpak == key
}

/// config.toml tiles minus those of a built-in app that isn't installed
/// (the default Kodi tile, say): Settings › System apps offers to install
/// it instead, and the tile comes back once it is.
///
/// A tile naming the program (`kodi`) of a built-in app installed only as a
/// Flatpak runs the Flatpak instead (`flatpak run tv.kodi.Kodi`): there is
/// no `kodi` command then.
pub fn without_missing(config_apps: &[AppEntry]) -> Vec<AppEntry> {
    let path = path_var();
    config_apps
        .iter()
        .filter(|a| !is_missing_builtin(a))
        .cloned()
        .map(|mut a| {
            if let AppKind::Native { command } = &mut a.kind {
                if let Some(fixed) = flatpak_command(command, path.as_deref(), flatpak_installed) {
                    *command = fixed;
                }
            }
            a
        })
        .collect()
}

/// `command` run through the Flatpak of its built-in app, when it names
/// the app's program by name, that program isn't in `path`, and the
/// Flatpak is installed (`installed`).
fn flatpak_command(command: &[String], path: Option<&OsStr>, installed: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let (first, rest) = command.split_first()?;
    if first.contains('/') {
        return None; // a path written in full: left as is
    }
    let sys = CATALOGUE.iter().find(|c| c.programs.contains(&first.as_str()))?;
    if find_in_path(first, path).is_some() || !installed(sys.flatpak) {
        return None;
    }
    let mut cmd = vec!["flatpak".to_string(), "run".to_string(), sys.flatpak.to_string()];
    cmd.extend(rest.iter().cloned());
    Some(cmd)
}

fn is_missing_builtin(app: &AppEntry) -> bool {
    let AppKind::Native { command } = &app.kind else { return false };
    let Some(key) = program_key(command) else { return false };
    let Some(sys) = CATALOGUE.iter().find(|c| is_builtin_program(c, &key)) else { return false };
    // A path written in full counts if it is there.
    let full = command.first().map(Path::new).filter(|p| p.is_absolute() && p.file_name().is_some_and(|f| f == key.as_str()));
    !full.is_some_and(|p| p.exists()) && find(sys).is_none()
}

/// Tiles of the installed built-in apps that config.toml doesn't already
/// have (a hand-written Steam tile wins).
pub fn installed_tiles(config_apps: &[AppEntry]) -> Vec<AppEntry> {
    let keys = keys_of(config_apps);
    CATALOGUE
        .iter()
        .filter(|app| !config_apps.iter().any(|a| a.id == app.id) && !keys.iter().any(|k| is_builtin_program(app, k)))
        .filter_map(|app| find(app).and_then(|f| tile(app, &f, 0)))
        .collect()
}

// ── install ─────────────────────────────────────────────────────────────

/// Install a built-in app (blocking: run it on a worker thread).
pub fn install(app: &SystemApp, how: Installer) -> Result<(), String> {
    match how {
        Installer::Flatpak => {
            run(&[
                "flatpak",
                "remote-add",
                "--user",
                "--if-not-exists",
                "flathub",
                "https://dl.flathub.org/repo/flathub.flatpakrepo",
            ])?;
            run(&["flatpak", "install", "--user", "--noninteractive", "-y", "flathub", app.flatpak])
        }
        Installer::Apt => run(&["pkexec", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", app.apt]),
    }?;
    match find(app) {
        Some(_) => Ok(()),
        None => Err(tr!("system.not_found_after")),
    }
}

/// Run a command; on failure, its last error line.
pub(crate) fn run(cmd: &[&str]) -> Result<(), String> {
    let out = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| tr!("ext.err.no_program", program = cmd[0], error = e))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let line = err.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or_default();
    Err(match (out.status.code(), line) {
        // pkexec: the password dialog was dismissed, or no agent can show one.
        (Some(126), _) => tr!("system.cancelled"),
        (Some(127), _) if cmd[0] == "pkexec" => tr!("system.no_password_dialog"),
        (_, "") => format!("{} ({})", cmd[0], out.status),
        (_, l) => format!("{}: {l}", cmd[0]),
    })
}

// ── updates ─────────────────────────────────────────────────────────────

/// Where an installed program's updates come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateSource {
    /// A Flatpak (user or system-wide).
    Flatpak(String),
    /// The Debian package owning the program.
    Apt(String),
}

/// Where the program `command` runs gets its updates from: its Flatpak,
/// else the package that installed it (`dpkg-query -S`). None for a
/// program installed by hand.
pub fn update_source(command: &[String]) -> Option<UpdateSource> {
    let key = program_key(command)?;
    if command.first().and_then(|c| Path::new(c).file_name()).is_some_and(|f| f == "flatpak") {
        return Some(UpdateSource::Flatpak(key));
    }
    let path = command
        .first()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.file_name().is_some_and(|f| f == key.as_str()))
        .or_else(|| find_in_path(&key, path_var().as_deref()))?;
    // dpkg knows the path it installed: as found, else with links resolved.
    let real = fs::canonicalize(&path).ok();
    [Some(path), real].into_iter().flatten().find_map(|p| {
        let out = Command::new("dpkg-query").arg("-S").arg(&p).stderr(Stdio::null()).output().ok()?;
        out.status.success().then(|| dpkg_owner(&String::from_utf8_lossy(&out.stdout))).flatten()
    })
    .map(UpdateSource::Apt)
}

/// "steam-installer: /usr/games/steam" → "steam-installer" (no ":amd64").
fn dpkg_owner(out: &str) -> Option<String> {
    let line = out.lines().next()?;
    let (pkgs, _) = line.split_once(": ")?;
    let pkg = pkgs.split(',').next()?.trim();
    let pkg = pkg.split(':').next()?;
    (!pkg.is_empty() && !pkg.contains(' ')).then(|| pkg.to_string())
}

/// Package names in `apt list --upgradable`.
fn apt_upgradable(out: &str) -> HashSet<String> {
    out.lines()
        .filter(|l| l.contains("[upgradable"))
        .filter_map(|l| l.split_once('/').map(|(name, _)| name.to_string()))
        .collect()
}

/// Which of `targets` (id, command) have an update waiting (blocking: on
/// a worker thread). Flatpak asks Flathub; apt reads the package lists the
/// system keeps up to date. The bool: a lookup failed (offline…).
pub fn check_updates(targets: &[(String, Vec<String>)]) -> (Vec<(String, UpdateSource)>, bool) {
    let sources: Vec<(String, UpdateSource)> =
        targets.iter().filter_map(|(id, cmd)| update_source(cmd).map(|s| (id.clone(), s))).collect();
    let mut failed = false;
    let mut listed = |wanted: bool, cmd: &[&str], parse: fn(&str) -> HashSet<String>| -> HashSet<String> {
        if !wanted {
            return HashSet::new();
        }
        match Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output() {
            Ok(out) if out.status.success() => parse(&String::from_utf8_lossy(&out.stdout)),
            _ => {
                failed = true;
                HashSet::new()
            }
        }
    };
    let flatpaks = listed(
        sources.iter().any(|(_, s)| matches!(s, UpdateSource::Flatpak(_))),
        &["flatpak", "remote-ls", "--updates", "--columns=application"],
        |out| out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
    );
    let debs = listed(sources.iter().any(|(_, s)| matches!(s, UpdateSource::Apt(_))), &["apt", "list", "--upgradable"], apt_upgradable);
    let found = sources
        .into_iter()
        .filter(|(_, s)| match s {
            UpdateSource::Flatpak(id) => flatpaks.contains(id),
            UpdateSource::Apt(pkg) => debs.contains(pkg),
        })
        .collect();
    (found, failed)
}

/// Install an update (blocking). apt asks for the administrator password.
pub fn update(source: &UpdateSource) -> Result<(), String> {
    match source {
        UpdateSource::Flatpak(id) => run(&["flatpak", "update", "--noninteractive", "-y", id]),
        UpdateSource::Apt(pkg) => {
            run(&["pkexec", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "--only-upgrade", "-y", pkg])
        }
    }
}

// ── tiles added from Settings ───────────────────────────────────────────

/// A program added as a tile from Settings › System apps › Add.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct UserSystemApp {
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Picture file (PNG) from the icon theme, and its main colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl UserSystemApp {
    pub fn entry(&self, index: usize) -> Result<AppEntry, String> {
        let raw = RawApp {
            id: Some(self.id.clone()),
            name: self.name.clone(),
            subtitle: Some(self.subtitle.clone().unwrap_or_else(|| tr!("tile.native_subtitle"))),
            kind: "native".into(),
            command: self.command.clone(),
            icon: self.icon.clone(),
            color: self.color.clone(),
            ..Default::default()
        };
        match AppEntry::from_raw(raw.clone(), index) {
            Ok(app) => Ok(app),
            Err(_) => AppEntry::from_raw(RawApp { color: None, ..raw }, index).map_err(|e| crate::i18n::app_error(&e)),
        }
    }

    /// A tile for a picked program; `taken_ids`: ids in use (a fresh one is made).
    pub fn new(found: &DesktopApp, taken_ids: &[String]) -> UserSystemApp {
        let base = format!("sys-{}", slugify(&found.name));
        let mut id = base.clone();
        let mut n = 2;
        while taken_ids.iter().any(|t| *t == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        let icon = found.icon.as_ref().map(|p| p.display().to_string());
        let color = found.icon.as_deref().and_then(crate::siteicon::color_of_file);
        UserSystemApp {
            id,
            name: found.name.clone(),
            command: found.command.clone(),
            subtitle: found.generic.clone(),
            icon,
            color,
        }
    }
}

// ── installed programs (.desktop entries) ───────────────────────────────

/// A program from the applications menu (or a command typed in full).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    pub name: String,
    /// "Web browser", "Game platform"…
    pub generic: Option<String>,
    pub command: Vec<String>,
    pub icon: Option<PathBuf>,
    /// Extra words matched by the search (keywords, executable).
    pub search: String,
}

/// Where `.desktop` files and icon themes live: the user's, the system's,
/// then Flatpak exports (not always in `$XDG_DATA_DIRS` outside a desktop).
fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![user_data_dir()];
    let system = env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty());
    dirs.extend(system.as_deref().unwrap_or("/usr/local/share:/usr/share").split(':').map(PathBuf::from));
    dirs.extend(flatpak_dirs().into_iter().map(|d| d.join("exports/share")));
    let mut seen = HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

/// Every launchable program in the applications menu, sorted by name.
pub fn scan() -> Vec<DesktopApp> {
    let lang = crate::i18n::current();
    let mut ids = HashSet::new();
    let mut apps = Vec::new();
    for dir in data_dirs() {
        let root = dir.join("applications");
        let mut files = Vec::new();
        collect_desktop_files(&root, &mut files);
        files.sort();
        for file in files {
            // Same desktop id in an earlier dir: that one wins (user overrides).
            let id = file.strip_prefix(&root).unwrap_or(&file).to_string_lossy().replace('/', "-");
            if !ids.insert(id) {
                continue;
            }
            if let Some(app) = fs::read_to_string(&file).ok().and_then(|t| parse_desktop(&t, &lang)) {
                apps.push(app);
            }
        }
    }
    apps.retain(|a| program_key(&a.command).as_deref() != Some("convergence"));
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn collect_desktop_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_desktop_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "desktop") {
            out.push(p);
        }
    }
}

/// The `[Desktop Entry]` of a `.desktop` file, if it is a visible,
/// graphical application. Names in `lang` when the file has them.
pub fn parse_desktop(text: &str, lang: &str) -> Option<DesktopApp> {
    let mut in_entry = false;
    let mut get = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            get.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
        }
    }
    let yes = |k: &str| get.get(k).is_some_and(|v| v == "true");
    if get.get("Type").map(String::as_str) != Some("Application") || yes("NoDisplay") || yes("Hidden") || yes("Terminal") {
        return None;
    }
    // Panels of one desktop's control centre (Cinnamon, GNOME…), and
    // settings tools: not apps for a TV.
    if get.contains_key("OnlyShowIn") || get.get("Categories").is_some_and(|c| c.split(';').any(|c| c == "Settings")) {
        return None;
    }
    if let Some(try_exec) = get.get("TryExec") {
        let path = path_var();
        convergence_core::launch::resolve_executable(try_exec, path.as_deref())?;
    }
    let localized = |key: &str| {
        get.get(&format!("{key}[{lang}]"))
            .or_else(|| get.iter().find(|(k, _)| k.starts_with(&format!("{key}[{lang}_"))).map(|(_, v)| v))
            .or_else(|| get.get(key))
            .filter(|v| !v.is_empty())
            .cloned()
    };
    let name = localized("Name")?;
    let command = parse_exec(get.get("Exec")?);
    if command.is_empty() {
        return None;
    }
    let icon = get.get("Icon").and_then(|i| find_icon(i));
    let keywords = localized("Keywords").unwrap_or_default().replace(';', " ");
    let program = program_key(&command).unwrap_or_default();
    Some(DesktopApp { name, generic: localized("GenericName"), command, icon, search: format!("{keywords} {program}") })
}

/// `Exec` value → arguments: quotes and escapes resolved, field codes
/// (`%U`, `%f`…) dropped.
pub fn parse_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut quote: Option<char> = None;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', Some('"')) | ('\\', None) => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ('"' | '\'', None) => {
                quote = Some(c);
                has = true;
            }
            (q, Some(open)) if q == open => quote = None,
            (c, None) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
                has = false;
            }
            _ => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        args.push(cur);
    }
    args.into_iter()
        .filter_map(|a| {
            // A lone field code goes; inside a word (sh -c '… %U') it is cut out.
            if a.len() == 2 && a.starts_with('%') && a != "%%" {
                return None;
            }
            let mut out = String::new();
            let mut it = a.chars().peekable();
            while let Some(c) = it.next() {
                if c == '%' {
                    match it.next() {
                        Some('%') => out.push('%'),
                        Some(_) | None => {}
                    }
                } else {
                    out.push(c);
                }
            }
            let out = out.trim_end().to_string();
            (!out.is_empty()).then_some(out)
        })
        .collect()
}

/// A PNG for an icon theme name (largest first) or an absolute path. SVG
/// icons can't be drawn: the tile keeps its drawn icon.
pub fn find_icon(name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        let p = PathBuf::from(name);
        return (p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) && p.is_file()).then_some(p);
    }
    const SIZES: [&str; 8] = ["512x512", "256x256", "192x192", "128x128", "96x96", "64x64", "48x48", "32x32"];
    let dirs = data_dirs();
    for size in SIZES {
        for d in &dirs {
            let p = d.join("icons/hicolor").join(size).join("apps").join(format!("{name}.png"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    dirs.iter().map(|d| d.join("pixmaps").join(format!("{name}.png"))).find(|p| p.is_file())
}

/// Programs matching what is typed, best first: name starting with it, a
/// word of the name starting with it, then the name, generic name,
/// keywords or executable containing it. Empty: all of them.
pub fn suggest<'a>(apps: &'a [DesktopApp], query: &str) -> Vec<&'a DesktopApp> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return apps.iter().collect();
    }
    let mut scored: Vec<(u8, &DesktopApp)> = apps
        .iter()
        .filter_map(|a| {
            let name = a.name.to_lowercase();
            // "gimp" for GNU Image Manipulation Program; "org.gimp.gimp" → "gimp".
            let program = program_key(&a.command).unwrap_or_default().to_lowercase();
            let program = program.rsplit('.').next().unwrap_or_default();
            let rank = if name.starts_with(&q) {
                0
            } else if name.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) || program.starts_with(&q) {
                1
            } else if name.contains(&q) {
                2
            } else if a.generic.as_deref().unwrap_or_default().to_lowercase().contains(&q)
                || a.search.to_lowercase().contains(&q)
            {
                3
            } else {
                return None;
            };
            Some((rank, a))
        })
        .collect();
    scored.sort_by_key(|(rank, a)| (*rank, a.name.to_lowercase()));
    scored.into_iter().map(|(_, a)| a).collect()
}

/// A command typed in full ("retroarch -f"), when its program is on `$PATH`.
pub fn typed_command(text: &str) -> Option<DesktopApp> {
    let command = parse_exec(text.trim());
    let path = path_var();
    let program = convergence_core::launch::resolve_executable(command.first()?, path.as_deref())?;
    let base = program.file_name()?.to_string_lossy().to_string();
    let mut name = base.replace(['-', '_'], " ");
    if let Some(f) = name.get(..1) {
        name = f.to_uppercase() + &name[1..];
    }
    let icon = find_icon(&base);
    Some(DesktopApp { name, generic: None, command, icon, search: base })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_lookups_parse_dpkg_and_apt() {
        assert_eq!(dpkg_owner("steam-installer: /usr/games/steam\n").as_deref(), Some("steam-installer"));
        assert_eq!(dpkg_owner("kodi-bin:amd64, kodi: /usr/bin/kodi").as_deref(), Some("kodi-bin"));
        assert_eq!(dpkg_owner("diversion by foo from: /usr/bin/x"), None);
        let apt = "Listing...\nkodi/noble-updates 2:21.2 amd64 [upgradable from: 2:21.1]\nsteam-installer/noble 1:1.0.0.79 i386\n";
        assert_eq!(apt_upgradable(apt), HashSet::from(["kodi".to_string()]));
        // A Flatpak tile: its id, no lookup needed.
        let cmd = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(update_source(&cmd(&["flatpak", "run", "tv.kodi.Kodi"])), Some(UpdateSource::Flatpak("tv.kodi.Kodi".into())));
        assert_eq!(update_source(&cmd(&["/nonexistent/convergence-test-program"])), None);
    }

    #[test]
    fn only_missing_builtins_are_dropped() {
        let raw = |cmd: &[&str]| RawApp {
            name: "X".into(),
            kind: "native".into(),
            command: cmd.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let other = AppEntry::from_raw(raw(&["/bin/sh"]), 0).unwrap();
        assert_eq!(without_missing(&[other.clone()]), [other], "not a built-in app");
        // Written in full and there: kept, whatever $PATH says.
        let here = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir().join(format!("conv-kodi-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let kodi = dir.join("kodi");
        fs::copy(here, &kodi).unwrap();
        let tile = AppEntry::from_raw(raw(&[kodi.to_str().unwrap()]), 0).unwrap();
        assert_eq!(without_missing(&[tile.clone()]), [tile]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exec_lines() {
        assert_eq!(parse_exec("firefox %u"), ["firefox"]);
        assert_eq!(parse_exec(r#""/opt/My App/run" --flag %F"#), ["/opt/My App/run", "--flag"]);
        assert_eq!(parse_exec("sh -c 'STEAM_FRAME_FORCE_CLOSE=1 steam %U'"), ["sh", "-c", "STEAM_FRAME_FORCE_CLOSE=1 steam"]);
        assert_eq!(parse_exec(r#"echo "100%%" a\ b"#), ["echo", "100%", "a b"]);
        assert_eq!(parse_exec("/usr/bin/flatpak run --branch=stable com.valvesoftware.Steam @@u %U @@"), [
            "/usr/bin/flatpak",
            "run",
            "--branch=stable",
            "com.valvesoftware.Steam",
            "@@u",
            "@@"
        ]);
    }

    #[test]
    fn flatpak_only_runs_the_flatpak() {
        let c = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let empty = std::env::temp_dir().join(format!("conv-nopath-{}", std::process::id()));
        let path = Some(empty.as_os_str());
        let kodi_flatpak = |id: &str| id == "tv.kodi.Kodi";
        assert_eq!(
            flatpak_command(&c(&["kodi", "--standalone"]), path, kodi_flatpak),
            Some(c(&["flatpak", "run", "tv.kodi.Kodi", "--standalone"]))
        );
        assert_eq!(flatpak_command(&c(&["kodi"]), path, |_| false), None, "no Flatpak either: left as is");
        assert_eq!(flatpak_command(&c(&["/opt/kodi/kodi"]), path, kodi_flatpak), None, "full path");
        assert_eq!(flatpak_command(&c(&["vlc"]), path, kodi_flatpak), None, "not a built-in app");
    }

    #[test]
    fn program_keys() {
        let k = |c: &[&str]| program_key(&c.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(k(&["/usr/games/steam", "-gamepadui"]).as_deref(), Some("steam"));
        assert_eq!(k(&["flatpak", "run", "--branch=stable", "com.valvesoftware.Steam"]).as_deref(), Some("com.valvesoftware.Steam"));
        assert_eq!(k(&["sh", "-c", "STEAM_FRAME_FORCE_CLOSE=1 steam"]).as_deref(), Some("steam"));
        assert_eq!(k(&["env", "GDK_BACKEND=x11", "kodi"]).as_deref(), Some("kodi"));
        assert_eq!(k(&[]), None);
    }

    #[test]
    fn desktop_entries() {
        let text = "[Desktop Entry]\nType=Application\nName=Files\nName[fr]=Fichiers\nGenericName=File manager\n\
                    Keywords=folder;explorer;\nExec=nemo %U\nIcon=/nonexistent.png\n\n[Desktop Action new]\nName=Other\nExec=x\n";
        let a = parse_desktop(text, "fr").unwrap();
        assert_eq!((a.name.as_str(), a.command.clone()), ("Fichiers", vec!["nemo".to_string()]));
        assert_eq!(a.generic.as_deref(), Some("File manager"));
        assert_eq!(a.icon, None, "missing picture");
        assert!(a.search.contains("explorer") && a.search.contains("nemo"));
        assert_eq!(parse_desktop(text, "de").unwrap().name, "Files");
        let regional = text.replace("Name[fr]", "Name[pt_BR]");
        assert_eq!(parse_desktop(&regional, "pt").unwrap().name, "Fichiers");
        for skip in [
            "NoDisplay=true",
            "Terminal=true",
            "Hidden=true",
            "TryExec=/nonexistent/program",
            "OnlyShowIn=X-Cinnamon;",
            "Categories=Settings;DesktopSettings;",
        ] {
            assert!(parse_desktop(&text.replace("Exec=nemo", &format!("{skip}\nExec=nemo")), "en").is_none(), "{skip}");
        }
        assert!(parse_desktop(&text.replace("Type=Application", "Type=Link"), "en").is_none());
    }

    #[test]
    fn suggestions_rank_prefixes_first() {
        let app = |name: &str, generic: &str, search: &str| DesktopApp {
            name: name.into(),
            generic: (!generic.is_empty()).then(|| generic.into()),
            command: vec![name.to_lowercase()],
            icon: None,
            search: search.into(),
        };
        let apps = vec![
            app("Disk Usage", "", "baobab"),
            app("GIMP", "Image editor", "gimp"),
            app("Steam", "", "games steam"),
            app("Visual Studio Code", "Text editor", "code"),
        ];
        let names = |q: &str| suggest(&apps, q).iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("st"), ["Steam", "Visual Studio Code"], "prefix, then a word's prefix");
        assert_eq!(names("gi"), ["GIMP"]);
        let flatpak = |c: &str| c.split(' ').map(String::from).collect::<Vec<_>>();
        let gnu = DesktopApp {
            command: flatpak("/usr/bin/flatpak run --branch=stable org.gimp.GIMP"),
            ..app("GNU Image Manipulation Program", "", "")
        };
        let login = app("Login Window", "", "");
        let both = [login, gnu];
        let ranked: Vec<_> = suggest(&both, "gi").iter().map(|a| a.name.clone()).collect();
        assert_eq!(ranked, ["GNU Image Manipulation Program", "Login Window"], "executable prefix before a name containing it");
        assert_eq!(short_command(&both[1].command), "flatpak run org.gimp.GIMP");
        assert_eq!(names("EDIT"), ["GIMP", "Visual Studio Code"], "generic name");
        assert_eq!(names("baob"), ["Disk Usage"], "executable");
        assert_eq!(names("  ").len(), 4, "empty: everything");
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn steam_tile() {
        let steam = &CATALOGUE[0];
        let t = tile(steam, &Found::Flatpak, 0).unwrap();
        assert_eq!(t.id, "steam");
        let big_picture = ["-bigpicture".to_string(), "steam://open/bigpicture".to_string()];
        let flatpak = ["flatpak", "run", "com.valvesoftware.Steam"].map(String::from);
        assert_eq!(t.kind, AppKind::Native { command: [flatpak.as_slice(), &big_picture].concat() });
        assert_eq!(t.controller, convergence_core::apps::ControllerMode::Passthrough);
        assert_eq!(t.icon, convergence_core::apps::Icon::Steam, "drawn logo, whatever the icon theme has");
        assert_eq!(handoff_window(&t), Some("Big Picture"));
        let stop = |t: &AppEntry| stop_command(t).unwrap();
        assert_eq!(stop(&t), ["flatpak", "run", "com.valvesoftware.Steam", "-shutdown"]);
        let t = tile(steam, &Found::Program("/usr/games/steam".into()), 0).unwrap();
        assert_eq!(t.kind, AppKind::Native { command: [&["/usr/games/steam".to_string()][..], &big_picture].concat() });
        assert_eq!(t.image, None);
        assert_eq!(stop(&t), ["/usr/games/steam", "-shutdown"]);
        // A hand-written tile wrapping Steam, and one that isn't Steam.
        let raw = |cmd: &[&str]| RawApp {
            name: "X".into(),
            kind: "native".into(),
            command: cmd.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let wrapped = AppEntry::from_raw(raw(&["sh", "-c", "STEAM_FRAME_FORCE_CLOSE=1 steam"]), 0).unwrap();
        assert_eq!(stop(&wrapped), ["steam", "-shutdown"]);
        assert_eq!(stop_command(&AppEntry::from_raw(raw(&["kodi"]), 0).unwrap()), None);
        assert!(is_builtin_program(steam, "steam") && is_builtin_program(steam, "com.valvesoftware.Steam"));
    }

    #[test]
    fn running_processes_by_name() {
        // This test's own process is named after the test binary.
        let me = fs::read_to_string("/proc/self/comm").unwrap();
        assert!(process_named(me.trim_end()));
        assert!(!process_named("no-such-process-name"));
    }

    #[test]
    fn added_program_ids_are_fresh() {
        let found = DesktopApp { name: "Disk Usage".into(), generic: None, command: vec!["baobab".into()], icon: None, search: String::new() };
        let a = UserSystemApp::new(&found, &["sys-disk-usage".into()]);
        assert_eq!(a.id, "sys-disk-usage-2");
        let e = a.entry(0).unwrap();
        assert_eq!(e.kind, AppKind::Native { command: vec!["baobab".into()] });
    }
}
