//! XDG base directories.

use std::env;
use std::path::PathBuf;

const APP: &str = "convergence";

fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn xdg(var: &str, fallback: &[&str]) -> PathBuf {
    match env::var_os(var).map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => fallback.iter().fold(home(), |p, s| p.join(s)),
    }
}

/// `~/.config/convergence`
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", &[".config"]).join(APP)
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.toml")
}

/// Choices made in the Paramètres screen (written by the shell).
pub fn preferences_file() -> PathBuf {
    config_dir().join("preferences.toml")
}

/// `~/.local/share/convergence`
/// Web app tiles added from Paramètres (written by the shell).
pub fn webapps_file() -> PathBuf {
    config_dir().join("webapps.toml")
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", &[".local", "share"]).join(APP)
}

/// Unpacked Chromium extensions (`extensions = ["name"]` in the config).
pub fn extensions_dir() -> PathBuf {
    data_dir().join("extensions")
}

/// Extensions shipped inside the binary (YouTube TV ad filter), rewritten
/// at every start; kept apart from the ones managed in Settings.
pub fn builtin_extensions_dir() -> PathBuf {
    data_dir().join("builtin-extensions")
}

/// Chromium profiles, one sub-folder per web app.
/// Site icons of web app tiles added from Paramètres.
pub fn icons_dir() -> PathBuf {
    data_dir().join("icons")
}

pub fn profiles_dir() -> PathBuf {
    data_dir().join("profiles")
}

/// Control socket (`convergence home`).
pub fn socket_path() -> PathBuf {
    runtime_file("")
}

/// Socket of the web apps' extension that pauses them in the background.
pub fn background_socket_path() -> PathBuf {
    runtime_file("-background")
}

fn runtime_file(what: &str) -> PathBuf {
    let dir = match env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => env::temp_dir(),
    };
    let user = env::var("USER").unwrap_or_else(|_| "user".into());
    dir.join(format!("{APP}-{user}{what}.sock"))
}
