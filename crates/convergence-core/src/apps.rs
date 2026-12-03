//! The launcher's notion of an "app" (one tile on the home screen).

use std::fmt;

/// Pictogram drawn on a tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Film,
    Music,
    Play,
    Globe,
    Tv,
    Gamepad,
    Folder,
    App,
}

impl Icon {
    pub fn parse(s: &str) -> Option<Icon> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "film" | "movie" | "movies" | "kodi" => Icon::Film,
            "music" | "spotify" | "audio" => Icon::Music,
            "play" | "video" | "youtube" => Icon::Play,
            "globe" | "web" | "browser" => Icon::Globe,
            "tv" | "live" => Icon::Tv,
            "gamepad" | "game" | "games" => Icon::Gamepad,
            "folder" | "files" => Icon::Folder,
            "app" | "default" => Icon::App,
            _ => return None,
        })
    }
}

/// Colour family of a tile (resolved to real colours by the UI theme).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accent {
    Cyan,
    Green,
    Rose,
    Indigo,
    Amber,
    Violet,
}

impl Accent {
    pub const CYCLE: [Accent; 6] = [
        Accent::Cyan,
        Accent::Green,
        Accent::Rose,
        Accent::Indigo,
        Accent::Amber,
        Accent::Violet,
    ];

    pub fn parse(s: &str) -> Option<Accent> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "cyan" | "teal" | "blue" => Accent::Cyan,
            "green" => Accent::Green,
            "rose" | "red" | "pink" => Accent::Rose,
            "indigo" | "purple" => Accent::Indigo,
            "amber" | "orange" | "yellow" => Accent::Amber,
            "violet" | "magenta" => Accent::Violet,
            _ => return None,
        })
    }
}

/// How the controller behaves while the app is in the foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerMode {
    /// Gamepad is translated to keyboard + mouse (web apps, Spotify…).
    Keyboard,
    /// App reads the gamepad itself (Kodi, games…). Only the "home" chord is kept.
    Passthrough,
}

/// What the B button sends in keyboard mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackKey {
    /// `Escape` — YouTube TV, most TV-style web apps, dialogs.
    Escape,
    /// `Alt+Left` — history back in a regular browser.
    BrowserBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppKind {
    /// A regular desktop program.
    Native { command: Vec<String> },
    /// A web page shown as a full-screen, chrome-less Chromium app window.
    WebApp {
        url: String,
        user_agent: Option<String>,
    },
    /// A normal Chromium window (tabs, address bar) for couch browsing.
    Browser { url: Option<String> },
}

impl AppKind {
    pub fn label(&self) -> &'static str {
        match self {
            AppKind::Native { .. } => "native",
            AppKind::WebApp { .. } => "webapp",
            AppKind::Browser { .. } => "browser",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// Stable identifier (also the Chromium profile folder name).
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub icon: Icon,
    pub accent: Accent,
    pub kind: AppKind,
    pub controller: ControllerMode,
    pub back: BackKey,
    /// Extra command-line arguments appended to the final command.
    pub extra_args: Vec<String>,
}

/// Untyped description of an app, as read from the config file.
#[derive(Debug, Clone, Default)]
pub struct RawApp {
    pub id: Option<String>,
    pub name: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub kind: String,
    pub command: Vec<String>,
    pub url: Option<String>,
    pub user_agent: Option<String>,
    pub controller: Option<String>,
    pub back: Option<String>,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppError {
    pub app: String,
    pub message: String,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "app \"{}\": {}", self.app, self.message)
    }
}

impl std::error::Error for AppError {}

impl AppEntry {
    /// Validate a raw config entry. `index` picks a default accent colour.
    pub fn from_raw(raw: RawApp, index: usize) -> Result<AppEntry, AppError> {
        let name = raw.name.trim().to_string();
        let err = |m: String| AppError {
            app: if name.is_empty() { format!("#{}", index + 1) } else { name.clone() },
            message: m,
        };
        if name.is_empty() {
            return Err(err("`name` is required".into()));
        }

        let kind = match raw.kind.trim().to_ascii_lowercase().as_str() {
            "native" | "desktop" | "app" | "command" => {
                let command: Vec<String> = raw
                    .command
                    .into_iter()
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                if command.is_empty() {
                    return Err(err("native apps need a non-empty `command` list".into()));
                }
                AppKind::Native { command }
            }
            "webapp" | "web" | "web-app" => {
                let url = raw.url.unwrap_or_default().trim().to_string();
                if !is_web_url(&url) {
                    return Err(err(format!(
                        "web apps need a `url` starting with http://, https:// or file:// (got \"{url}\")"
                    )));
                }
                AppKind::WebApp {
                    url,
                    user_agent: raw.user_agent.filter(|s| !s.trim().is_empty()),
                }
            }
            "browser" => {
                let url = raw.url.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
                if let Some(u) = &url {
                    if !is_web_url(u) {
                        return Err(err(format!("invalid `url` \"{u}\"")));
                    }
                }
                AppKind::Browser { url }
            }
            other => {
                return Err(err(format!(
                    "unknown kind \"{other}\" (expected native, webapp or browser)"
                )))
            }
        };

        let icon = match raw.icon.as_deref() {
            Some(s) => Icon::parse(s).ok_or_else(|| err(format!("unknown icon \"{s}\"")))?,
            None => match kind {
                AppKind::Native { .. } => Icon::App,
                AppKind::WebApp { .. } => Icon::Play,
                AppKind::Browser { .. } => Icon::Globe,
            },
        };
        let accent = match raw.color.as_deref() {
            Some(s) => Accent::parse(s).ok_or_else(|| err(format!("unknown color \"{s}\"")))?,
            None => Accent::CYCLE[index % Accent::CYCLE.len()],
        };
        let controller = match raw.controller.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
            None => ControllerMode::Keyboard,
            Some(s) if s == "keyboard" || s == "bridge" => ControllerMode::Keyboard,
            Some(s) if s == "passthrough" || s == "native" || s == "none" => {
                ControllerMode::Passthrough
            }
            Some(s) => return Err(err(format!("unknown controller mode \"{s}\""))),
        };
        let back = match raw.back.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
            None => match kind {
                AppKind::Browser { .. } => BackKey::BrowserBack,
                _ => BackKey::Escape,
            },
            Some(s) if s == "escape" || s == "esc" => BackKey::Escape,
            Some(s) if s == "browser" || s == "alt-left" || s == "history" => BackKey::BrowserBack,
            Some(s) => return Err(err(format!("unknown back key \"{s}\""))),
        };
        let id = match raw.id.as_deref().map(slugify) {
            Some(id) if !id.is_empty() => id,
            _ => slugify(&name),
        };
        let id = if id.is_empty() { format!("app-{}", index + 1) } else { id };

        Ok(AppEntry {
            id,
            name,
            subtitle: raw.subtitle.unwrap_or_default().trim().to_string(),
            icon,
            accent,
            kind,
            controller,
            back,
            extra_args: raw.args,
        })
    }
}

/// Make ids unique by suffixing `-2`, `-3`… (profiles must not be shared).
pub fn dedupe_ids(apps: &mut [AppEntry]) {
    let mut seen: Vec<String> = Vec::new();
    for app in apps.iter_mut() {
        let base = app.id.clone();
        let mut n = 2;
        while seen.contains(&app.id) {
            app.id = format!("{base}-{n}");
            n += 1;
        }
        seen.push(app.id.clone());
    }
}

/// Lowercase ASCII slug: "Films du NAS" -> "films-du-nas", "Télé" -> "tele".
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = fold_accent(c).to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn fold_accent(c: char) -> char {
    match c {
        'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' | 'À' | 'Â' | 'Ä' | 'Á' => 'a',
        'ç' | 'Ç' => 'c',
        'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
        'î' | 'ï' | 'í' | 'ì' | 'Î' | 'Ï' => 'i',
        'ô' | 'ö' | 'ó' | 'ò' | 'õ' | 'Ô' | 'Ö' => 'o',
        'ù' | 'û' | 'ü' | 'ú' | 'Ù' | 'Û' | 'Ü' => 'u',
        'ÿ' | 'ý' => 'y',
        'ñ' | 'Ñ' => 'n',
        other => other,
    }
}

fn is_web_url(u: &str) -> bool {
    u.starts_with("http://") || u.starts_with("https://") || u.starts_with("file://")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(kind: &str) -> RawApp {
        RawApp { name: "Films du NAS".into(), kind: kind.into(), ..Default::default() }
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Films du NAS"), "films-du-nas");
        assert_eq!(slugify("  Télé à la carte!! "), "tele-a-la-carte");
        assert_eq!(slugify("***"), "");
    }

    #[test]
    fn native_requires_command() {
        assert!(AppEntry::from_raw(raw("native"), 0).is_err());
        let mut r = raw("native");
        r.command = vec!["kodi".into()];
        let app = AppEntry::from_raw(r, 0).unwrap();
        assert_eq!(app.id, "films-du-nas");
        assert_eq!(app.icon, Icon::App);
        assert_eq!(app.accent, Accent::Cyan);
        assert_eq!(app.controller, ControllerMode::Keyboard);
    }

    #[test]
    fn webapp_validation_and_defaults() {
        let mut r = raw("webapp");
        r.url = Some("youtube.com".into());
        assert!(AppEntry::from_raw(r.clone(), 2).is_err());
        r.url = Some("https://www.youtube.com/tv".into());
        let app = AppEntry::from_raw(r, 2).unwrap();
        assert_eq!(app.accent, Accent::Rose);
        assert_eq!(app.back, BackKey::Escape);
        assert!(matches!(app.kind, AppKind::WebApp { .. }));
    }

    #[test]
    fn browser_defaults_to_history_back() {
        let app = AppEntry::from_raw(raw("browser"), 3).unwrap();
        assert_eq!(app.back, BackKey::BrowserBack);
        assert_eq!(app.icon, Icon::Globe);
    }

    #[test]
    fn bad_values_are_reported() {
        let mut r = raw("browser");
        r.icon = Some("unicorn".into());
        let e = AppEntry::from_raw(r, 0).unwrap_err();
        assert!(e.to_string().contains("unicorn"));
        assert!(AppEntry::from_raw(raw("teleport"), 0).is_err());
    }

    #[test]
    fn duplicate_ids() {
        let a = AppEntry::from_raw(raw("browser"), 0).unwrap();
        let mut v = vec![a.clone(), a.clone(), a];
        dedupe_ids(&mut v);
        let ids: Vec<_> = v.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["films-du-nas", "films-du-nas-2", "films-du-nas-3"]);
    }
}
