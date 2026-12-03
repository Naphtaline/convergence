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
    "--disable-features=Translate,MediaRouter",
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
    /// Extra flags for every Chromium window (e.g. hardware video decode).
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    NoBrowser,
    EmptyCommand,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchError::NoBrowser => write!(
                f,
                "aucun navigateur Chromium trouvé (installe chromium ou renseigne `browser` dans la config)"
            ),
            LaunchError::EmptyCommand => write!(f, "commande vide"),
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
            args.extend(b.extra_args.iter().cloned());
            args.extend(app.extra_args.iter().cloned());
            args.push(format!("--app={url}"));
            Ok(LaunchSpec {
                program: b.executable.to_string_lossy().into_owned(),
                args,
                env: Vec::new(),
                prepare_dir: Some(profile),
            })
        }
        AppKind::Browser { url } => {
            let b = browser.ok_or(LaunchError::NoBrowser)?;
            let profile = b.profiles_dir.join(&app.id);
            let mut args = chromium_base_args(&profile, &app.id);
            args.push("--start-maximized".into());
            // Bigger UI for 10-foot viewing.
            args.push("--force-device-scale-factor=1.5".into());
            args.extend(b.extra_args.iter().cloned());
            args.extend(app.extra_args.iter().cloned());
            if let Some(u) = url {
                args.push(u.clone());
            }
            Ok(LaunchSpec {
                program: b.executable.to_string_lossy().into_owned(),
                args,
                env: Vec::new(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::RawApp;

    fn settings() -> BrowserSettings {
        BrowserSettings {
            executable: "/usr/bin/chromium".into(),
            profiles_dir: "/home/tv/.local/share/convergence/profiles".into(),
            extra_args: vec!["--enable-features=VaapiVideoDecoder".into()],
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
