//! The terminal opened from Settings › Terminal, for when something needs
//! fixing by hand.
//!
//! Picked in this order: `$TERMINAL`, the system's default
//! (`x-terminal-emulator`, Debian's alternative), then the first known
//! terminal installed. It runs like a native app: maximized, keyboard mode,
//! and closed with its process group when going home. Terminals that hand
//! new windows to a running server (GNOME Terminal, Xfce, MATE…) are asked
//! for a process of their own, so closing it from Convergence closes it.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use convergence_core::apps::{AppEntry, RawApp};
use convergence_core::launch::find_in_path;

/// Known terminals, in order of preference, with the arguments that give
/// one maximized window in its own process.
const KNOWN: &[(&str, &[&str])] = &[
    ("konsole", &["--separate", "--fullscreen"]),
    ("xfce4-terminal", &["--disable-server", "--maximize"]),
    ("mate-terminal", &["--disable-factory", "--maximize"]),
    ("tilix", &["--new-process", "--maximize"]),
    ("terminator", &["--no-dbus", "--maximise"]),
    ("lxterminal", &["--no-remote"]),
    ("qterminal", &[]),
    ("kitty", &["--start-as=maximized"]),
    ("alacritty", &["-o", "window.startup_mode=\"Maximized\""]),
    ("foot", &["--maximized"]),
    ("wezterm", &["start", "--always-new-process"]),
    ("xterm", &["-maximized"]),
    ("urxvt", &[]),
    // Keeps its window in gnome-terminal-server: --wait at least ties the
    // command to it (it returns when the window is closed).
    ("gnome-terminal", &["--wait", "--maximize"]),
];

/// Command line of the terminal to open, if one is installed.
pub fn command() -> Option<Vec<String>> {
    let path = std::env::var_os("PATH");
    let terminal = std::env::var_os("TERMINAL").filter(|t| !t.is_empty());
    pick(path.as_deref(), terminal.as_deref())
}

fn pick(path: Option<&OsStr>, terminal: Option<&OsStr>) -> Option<Vec<String>> {
    let found = |name: &str| find_in_path(name, path);
    // $TERMINAL: the user's choice (a name or a path).
    if let Some(t) = terminal.and_then(|t| t.to_str()) {
        let program = if t.contains('/') { Some(PathBuf::from(t)).filter(|p| p.is_file()) } else { found(t) };
        if let Some(p) = program {
            return Some(with_args(&p));
        }
    }
    // The system default: a symlink (through /etc/alternatives) to the real
    // terminal, sometimes a wrapper translating xterm options
    // (gnome-terminal.wrapper). Run the real one, with its own arguments.
    if let Some(default) = found("x-terminal-emulator") {
        let real = fs::canonicalize(&default).unwrap_or_else(|_| default.clone());
        let name = file_name(&real);
        let name = name.strip_suffix(".wrapper").unwrap_or(&name);
        return Some(match (KNOWN.iter().any(|(k, _)| *k == name), found(name)) {
            (true, Some(p)) => with_args(&p),
            _ => vec![default.display().to_string()],
        });
    }
    KNOWN.iter().find_map(|(name, _)| found(name)).map(|p| with_args(&p))
}

/// "konsole", for the command of Konsole.
pub fn name(command: &[String]) -> String {
    command.first().map(|c| file_name(Path::new(c))).unwrap_or_default()
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `program` and, for a known terminal, its arguments.
fn with_args(program: &Path) -> Vec<String> {
    let name = file_name(program);
    let args = KNOWN.iter().find(|(k, _)| *k == name).map_or(&[][..], |(_, a)| a);
    std::iter::once(program.display().to_string()).chain(args.iter().map(|a| a.to_string())).collect()
}

/// The terminal `command` as an app to launch (not a home tile).
pub fn entry(command: Vec<String>) -> Option<AppEntry> {
    let raw = RawApp {
        id: Some("terminal".into()),
        name: tr!("terminal.title"),
        subtitle: Some(name(&command)),
        kind: "native".into(),
        command,
        icon: Some("app".into()),
        ..Default::default()
    };
    AppEntry::from_raw(raw, usize::MAX).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn exe(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn picks_terminal_env_then_default_then_known() {
        let dir = std::env::temp_dir().join(format!("conv-term-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.as_os_str();
        let s = |p: &Path| p.display().to_string();

        assert_eq!(pick(Some(path), None), None, "nothing installed");

        let xterm = exe(&dir, "xterm");
        let gnome = exe(&dir, "gnome-terminal");
        assert_eq!(pick(Some(path), None), Some(vec![s(&xterm), "-maximized".into()]), "first known one");

        // Default through a wrapper: the real terminal, with its arguments.
        let wrapper = exe(&dir, "gnome-terminal.wrapper");
        symlink(&wrapper, dir.join("x-terminal-emulator")).unwrap();
        assert_eq!(pick(Some(path), None), Some(vec![s(&gnome), "--wait".into(), "--maximize".into()]));

        // An unknown default runs as is.
        fs::remove_file(dir.join("x-terminal-emulator")).unwrap();
        let other = exe(&dir, "my-term");
        symlink(&other, dir.join("x-terminal-emulator")).unwrap();
        assert_eq!(pick(Some(path), None), Some(vec![s(&dir.join("x-terminal-emulator"))]));

        // $TERMINAL wins, by name or path; a missing one is skipped.
        assert_eq!(pick(Some(path), Some(OsStr::new("xterm"))), Some(vec![s(&xterm), "-maximized".into()]));
        assert_eq!(pick(Some(path), Some(other.as_os_str())), Some(vec![s(&other)]));
        assert_eq!(pick(Some(path), Some(OsStr::new("nope"))), Some(vec![s(&dir.join("x-terminal-emulator"))]));
        fs::remove_dir_all(&dir).unwrap();
    }
}
