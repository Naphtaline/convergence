//! Turning an [`AppEntry`] into a process to spawn.
//!
//! Web apps are rendered by Chromium in `--app` + `--kiosk` mode: a single
//! full-screen window with no tabs, address bar or menus, i.e. the page looks
//! and behaves like an installed application. Each app gets its own profile
//! directory, so logins/cookies are isolated and a web app never "hands off"
//! to an already running browser.

use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::apps::{AppEntry, AppKind};

/// Chromium-family executables, in order of preference.
pub const BROWSER_CANDIDATES: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "brave-browser",
    "microsoft-edge-stable",
    "vivaldi-stable",
];

/// Flags shared by every Chromium window we open.
const COMMON_FLAGS: &[&str] = &[
    "--no-first-run",
    "--no-default-browser-check",
    "--noerrdialogs",
    "--disable-session-crashed-bubble",
    "--hide-crash-restore-bubble",
    // DisableLoadExtensionCommandLineSwitch: keep `--load-extension` working
    // (newer builds turn it off by default).
    "--disable-features=Translate,MediaRouter,DisableLoadExtensionCommandLineSwitch",
    // No keyring pop-up on a TV.
    "--password-store=basic",
    // Videos may start from a controller press.
    "--autoplay-policy=no-user-gesture-required",
    // X11 or Wayland, whichever the session runs.
    "--ozone-platform-hint=auto",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Directory that must exist before spawning (Chromium profile).
    pub prepare_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct BrowserSettings {
    pub executable: PathBuf,
    /// Parent of the per-app profile directories.
    pub profiles_dir: PathBuf,
    /// Where relative `extensions = [...]` entries are looked up.
    pub extensions_dir: PathBuf,
    /// Extra flags for every Chromium window (e.g. hardware video decode).
    pub extra_args: Vec<String>,
    /// Unpacked extension removing YouTube TV's ads, loaded by every web
    /// app tile that opens youtube.com (whatever its `extensions` list says).
    pub youtube_ad_filter: Option<PathBuf>,
    /// Unpacked extension pausing and muting an app left open in the
    /// background, loaded by every Chromium window.
    pub background_pause: Option<PathBuf>,
}

/// Tells the programs an app starts (the extension's native messaging host)
/// which app they belong to.
pub const APP_ID_VAR: &str = "CONVERGENCE_APP_ID";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    NoBrowser,
    EmptyCommand,
    /// The tile is handled by the launcher itself (settings).
    NotAProgram,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchError::NoBrowser => {
                write!(f, "no Chromium browser found (install chromium or set `browser` in the config)")
            }
            LaunchError::EmptyCommand => write!(f, "empty command"),
            LaunchError::NotAProgram => write!(f, "this tile does not open a program"),
        }
    }
}

impl std::error::Error for LaunchError {}

pub fn build(app: &AppEntry, browser: Option<&BrowserSettings>) -> Result<LaunchSpec, LaunchError> {
    match &app.kind {
        AppKind::Native { command } => {
            let (program, rest) = command.split_first().ok_or(LaunchError::EmptyCommand)?;
            let mut args: Vec<String> = rest.to_vec();
            args.extend(app.extra_args.iter().cloned());
            Ok(LaunchSpec { program: program.clone(), args, env: Vec::new(), prepare_dir: None })
        }
        AppKind::WebApp { url, user_agent } => {
            let b = browser.ok_or(LaunchError::NoBrowser)?;
            let profile = b.profiles_dir.join(&app.id);
            let mut args = chromium_base_args(&profile, &app.id);
            args.push("--kiosk".into());
            args.push("--start-fullscreen".into());
            if let Some(ua) = user_agent {
                args.push(format!("--user-agent={ua}"));
            }
            args.extend(load_extensions(app, b));
            args.extend(b.extra_args.iter().cloned());
            args.extend(app.extra_args.iter().cloned());
            args.push(format!("--app={url}"));
            Ok(LaunchSpec {
                program: b.executable.to_string_lossy().into_owned(),
                args,
                env: vec![(APP_ID_VAR.into(), app.id.clone())],
                prepare_dir: Some(profile),
            })
        }
        AppKind::Settings => Err(LaunchError::NotAProgram),
        AppKind::Browser { url } => {
            let b = browser.ok_or(LaunchError::NoBrowser)?;
            let profile = b.profiles_dir.join(&app.id);
            let mut args = chromium_base_args(&profile, &app.id);
            args.push("--start-maximized".into());
            // Bigger UI for 10-foot viewing.
            args.push("--force-device-scale-factor=1.5".into());
            args.extend(load_extensions(app, b));
            args.extend(b.extra_args.iter().cloned());
            args.extend(app.extra_args.iter().cloned());
            if let Some(u) = url {
                args.push(u.clone());
            }
            Ok(LaunchSpec {
                program: b.executable.to_string_lossy().into_owned(),
                args,
                env: vec![(APP_ID_VAR.into(), app.id.clone())],
                prepare_dir: Some(profile),
            })
        }
    }
}

fn chromium_base_args(profile: &Path, id: &str) -> Vec<String> {
    let mut args = vec![
        format!("--user-data-dir={}", profile.display()),
        // WM_CLASS on X11 / app-id on Wayland: lets window managers target it.
        format!("--class=convergence-{id}"),
    ];
    args.extend(COMMON_FLAGS.iter().map(|s| s.to_string()));
    args
}

/// Resolve the browser: explicit config value (name or path) first, then the
/// usual Chromium executables on `$PATH`.
pub fn discover_browser(configured: Option<&str>) -> Option<PathBuf> {
    let path_var = env::var_os("PATH");
    if let Some(c) = configured.map(str::trim).filter(|c| !c.is_empty()) {
        return resolve_executable(c, path_var.as_deref());
    }
    BROWSER_CANDIDATES
        .iter()
        .find_map(|name| find_in_path(name, path_var.as_deref()))
}

/// `name` may be an absolute/relative path or a bare program name.
pub fn resolve_executable(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return is_executable(&p).then_some(p);
    }
    find_in_path(name, path_var)
}

pub fn find_in_path(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    env::split_paths(path_var)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(p: &Path) -> bool {
    p.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// `--load-extension=a,b` for the app's unpacked extensions, if any.
///
/// Browser tiles load **every** extension installed in the extensions dir
/// (that is what the settings screen manages), plus any listed on the tile;
/// web apps only load the ones they list.
fn load_extensions(app: &AppEntry, b: &BrowserSettings) -> Option<String> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if matches!(app.kind, AppKind::Browser { .. }) {
        let mut all: Vec<PathBuf> = std::fs::read_dir(&b.extensions_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .filter(|p| p.join("manifest.json").is_file())
            .collect();
        all.sort();
        dirs.extend(all);
    }
    if let (AppKind::WebApp { url, .. }, Some(filter)) = (&app.kind, &b.youtube_ad_filter) {
        if is_youtube(url) && filter.join("manifest.json").is_file() {
            dirs.push(filter.clone());
        }
    }
    dirs.extend(b.background_pause.iter().filter(|p| p.join("manifest.json").is_file()).cloned());
    for e in &app.extensions {
        let p = match e.strip_prefix("~/") {
            Some(rest) => env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
            None => b.extensions_dir.join(e), // `join` keeps absolute paths as they are
        };
        // A missing folder would make Chromium show an error dialog.
        if !p.join("manifest.json").is_file() {
            eprintln!("convergence: extension not found: {}", p.display());
        } else if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    if dirs.is_empty() {
        return None;
    }
    let list: Vec<String> = dirs.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    Some(format!("--load-extension={}", list.join(",")))
}

/// `url` is on youtube.com or one of its subdomains.
fn is_youtube(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host); // user:pass@host
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    host == "youtube.com" || host.ends_with(".youtube.com")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::RawApp;

    fn settings() -> BrowserSettings {
        BrowserSettings {
            executable: "/usr/bin/chromium".into(),
            profiles_dir: "/home/tv/.local/share/convergence/profiles".into(),
            extensions_dir: "/home/tv/.local/share/convergence/extensions".into(),
            extra_args: vec!["--enable-features=VaapiVideoDecoder".into()],
            youtube_ad_filter: None,
            background_pause: None,
        }
    }

    fn app(kind: &str, f: impl FnOnce(&mut RawApp)) -> AppEntry {
        let mut r = RawApp { name: "YouTube".into(), kind: kind.into(), ..Default::default() };
        f(&mut r);
        AppEntry::from_raw(r, 0).unwrap()
    }

    #[test]
    fn webapp_is_kiosk_app_window_with_own_profile() {
        let a = app("webapp", |r| {
            r.url = Some("https://www.youtube.com/tv".into());
            r.user_agent = Some("TV UA".into());
        });
        let s = build(&a, Some(&settings())).unwrap();
        assert_eq!(s.program, "/usr/bin/chromium");
        assert!(s.args.contains(&"--kiosk".to_string()));
        assert!(s.args.contains(&"--user-agent=TV UA".to_string()));
        assert!(s
            .args
            .contains(&"--user-data-dir=/home/tv/.local/share/convergence/profiles/youtube".to_string()));
        assert!(s.args.contains(&"--enable-features=VaapiVideoDecoder".to_string()));
        assert_eq!(s.args.last().unwrap(), "--app=https://www.youtube.com/tv");
        assert_eq!(
            s.prepare_dir.as_deref(),
            Some(Path::new("/home/tv/.local/share/convergence/profiles/youtube"))
        );
    }

    #[test]
    fn webapp_without_browser_fails() {
        let a = app("webapp", |r| r.url = Some("https://example.org".into()));
        assert_eq!(build(&a, None), Err(LaunchError::NoBrowser));
    }

    #[test]
    fn browser_is_a_normal_window() {
        let a = app("browser", |r| r.url = Some("https://duckduckgo.com".into()));
        let s = build(&a, Some(&settings())).unwrap();
        assert!(!s.args.contains(&"--kiosk".to_string()));
        assert_eq!(s.args.last().unwrap(), "https://duckduckgo.com");
    }

    #[test]
    fn extensions_are_loaded_unpacked() {
        let root = std::env::temp_dir().join(format!("convergence-ext-test-{}", std::process::id()));
        for d in ["dir/ublock", "abs"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("manifest.json"), "{}").unwrap();
        }
        let mut b = settings();
        b.extensions_dir = root.join("dir");
        let abs = root.join("abs").to_string_lossy().into_owned();
        std::fs::create_dir_all(root.join("dir/other")).unwrap();
        std::fs::write(root.join("dir/other/manifest.json"), "{}").unwrap();
        std::fs::create_dir_all(root.join("dir/.staging-x")).unwrap();
        std::fs::write(root.join("dir/.staging-x/manifest.json"), "{}").unwrap();
        let (ublock, other) = (root.join("dir/ublock"), root.join("dir/other"));

        // Browser: everything installed, plus listed extras, no duplicates.
        let a = app("browser", |r| r.extensions = vec!["ublock".into(), abs.clone(), "missing".into()]);
        let s = build(&a, Some(&b)).unwrap();
        let want = format!("--load-extension={},{},{abs}", other.display(), ublock.display());
        assert!(s.args.contains(&want), "{:?}", s.args);

        // Web app: only what it lists.
        let a = app("webapp", |r| {
            r.url = Some("https://example.org".into());
            r.extensions = vec!["ublock".into()];
        });
        let s = build(&a, Some(&b)).unwrap();
        assert!(s.args.contains(&format!("--load-extension={}", ublock.display())), "{:?}", s.args);
        std::fs::remove_dir_all(&root).unwrap();
        let a = app("browser", |_| {});
        assert!(!build(&a, Some(&settings())).unwrap().args.iter().any(|x| x.starts_with("--load-extension")));
    }

    #[test]
    fn youtube_web_apps_get_the_ad_filter() {
        let root = std::env::temp_dir().join(format!("convergence-adfilter-test-{}", std::process::id()));
        let (filter, ublock) = (root.join("builtin/yt"), root.join("dir/ublock"));
        for d in [&filter, &ublock] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("manifest.json"), "{}").unwrap();
        }
        let mut b = settings();
        b.extensions_dir = root.join("dir");
        b.youtube_ad_filter = Some(filter.clone());
        let load = |kind: &str, url: &str, ext: &[&str]| {
            let a = app(kind, |r| {
                r.url = Some(url.into());
                r.extensions = ext.iter().map(|s| s.to_string()).collect();
            });
            build(&a, Some(&b)).unwrap().args.into_iter().find(|x| x.starts_with("--load-extension="))
        };
        assert_eq!(
            load("webapp", "https://www.youtube.com/tv", &["ublock"]),
            Some(format!("--load-extension={},{}", filter.display(), ublock.display()))
        );
        assert_eq!(load("webapp", "http://youtube.com", &[]), Some(format!("--load-extension={}", filter.display())));
        assert_eq!(load("webapp", "https://notyoutube.com/tv", &[]), None);
        assert_eq!(load("webapp", "https://example.org/?u=www.youtube.com", &[]), None);
        // The browser only loads what Settings installed.
        assert_eq!(load("browser", "https://www.youtube.com", &[]), Some(format!("--load-extension={}", ublock.display())));
        // Pausing in the background is for all of them.
        let mut b = b.clone();
        b.background_pause = Some(filter.clone());
        for kind in ["webapp", "browser"] {
            let a = app(kind, |r| r.url = Some("https://example.org".into()));
            let s = build(&a, Some(&b)).unwrap();
            assert!(s.args.iter().any(|x| x.starts_with("--load-extension=") && x.contains(&filter.display().to_string())));
            assert_eq!(s.env, [(APP_ID_VAR.to_string(), a.id.clone())]);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn youtube_hosts() {
        assert!(is_youtube("https://www.youtube.com/tv"));
        assert!(is_youtube("http://YouTube.com:443#/watch"));
        assert!(is_youtube("m.youtube.com"));
        assert!(!is_youtube("https://youtube.com.evil.org/tv"));
        assert!(!is_youtube("https://fakeyoutube.com"));
    }

    #[test]
    fn native_command_and_extra_args() {
        let a = app("native", |r| {
            r.command = vec!["kodi".into(), "--standalone".into()];
            r.args = vec!["-fs".into()];
        });
        let s = build(&a, None).unwrap();
        assert_eq!(s.program, "kodi");
        assert_eq!(s.args, ["--standalone", "-fs"]);
    }

    #[test]
    fn path_lookup() {
        let path = std::env::join_paths(["/nonexistent", "/bin", "/usr/bin"]).unwrap();
        assert!(find_in_path("sh", Some(&path)).is_some());
        assert!(find_in_path("definitely-not-a-program", Some(&path)).is_none());
        assert!(resolve_executable("/bin/sh", None).is_some());
        assert!(resolve_executable("/etc/hostname", None).is_none());
    }
}
