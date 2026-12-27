//! The launcher's notion of an "app" (one tile on the home screen).

use std::fmt;
use std::path::PathBuf;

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
    Settings,
    // Service logos, drawn in their own brand colours.
    YouTube,
    Spotify,
    Kodi,
    Crunchyroll,
    Steam,
}

impl Icon {
    /// Logo of a known service whose name appears in `text` (app name, URL, command).
    pub fn guess_service(text: &str) -> Option<Icon> {
        let t = text.to_ascii_lowercase();
        [
            ("youtube", Icon::YouTube),
            ("spotify", Icon::Spotify),
            ("kodi", Icon::Kodi),
            ("crunchyroll", Icon::Crunchyroll),
            ("steam", Icon::Steam),
        ]
        .into_iter()
        .find(|(k, _)| t.contains(k))
        .map(|(_, i)| i)
    }

    pub fn parse(s: &str) -> Option<Icon> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "film" | "movie" | "movies" => Icon::Film,
            "music" | "audio" => Icon::Music,
            "play" | "video" => Icon::Play,
            "globe" | "web" | "browser" => Icon::Globe,
            "tv" | "live" => Icon::Tv,
            "gamepad" | "game" | "games" => Icon::Gamepad,
            "folder" | "files" => Icon::Folder,
            "app" | "default" => Icon::App,
            "settings" | "gear" | "cog" => Icon::Settings,
            "youtube" => Icon::YouTube,
            "spotify" => Icon::Spotify,
            "kodi" => Icon::Kodi,
            "crunchyroll" => Icon::Crunchyroll,
            "steam" => Icon::Steam,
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
    /// Any colour, e.g. a web app's brand colour (`color = "#e50914"`).
    Rgb(u8, u8, u8),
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
            hex if hex.starts_with('#') && hex.len() == 7 => {
                let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
                Accent::Rgb(byte(1)?, byte(3)?, byte(5)?)
            }
            _ => return None,
        })
    }

    /// `#rrggbb` for [`Accent::Rgb`], the name otherwise.
    pub fn as_string(&self) -> String {
        match self {
            Accent::Cyan => "cyan".into(),
            Accent::Green => "green".into(),
            Accent::Rose => "rose".into(),
            Accent::Indigo => "indigo".into(),
            Accent::Amber => "amber".into(),
            Accent::Violet => "violet".into(),
            Accent::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        }
    }
}

/// How the controller behaves while the app is in the foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerMode {
    /// Gamepad is translated to keyboard + mouse (web apps, Spotify…).
    Keyboard,
    /// App reads the gamepad itself (Steam, Kodi, games…): none of it is handled here.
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
    /// The launcher's own settings screen (no process is started).
    Settings,
}

impl AppKind {
    pub fn label(&self) -> &'static str {
        match self {
            AppKind::Native { .. } => "native",
            AppKind::WebApp { .. } => "webapp",
            AppKind::Browser { .. } => "browser",
            AppKind::Settings => "settings",
        }
    }

    /// Whether opening this tile starts Chromium.
    pub fn uses_browser(&self) -> bool {
        matches!(self, AppKind::WebApp { .. } | AppKind::Browser { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// Stable identifier (also the Chromium profile folder name).
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub icon: Icon,
    /// Picture drawn instead of `icon` (a web app's site icon), when the
    /// config's `icon` is a file path. `icon` stays the fallback.
    pub image: Option<PathBuf>,
    pub accent: Accent,
    pub kind: AppKind,
    pub controller: ControllerMode,
    pub back: BackKey,
    /// Extra command-line arguments appended to the final command.
    pub extra_args: Vec<String>,
    /// Web apps / browser: unpacked Chromium extensions to load (folder
    /// names under the extensions dir, or absolute / `~/` paths).
    pub extensions: Vec<String>,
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
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppError {
    /// The tile's name, or "#3" for a nameless one.
    pub app: String,
    pub problem: Problem,
}

/// What is wrong with a tile (the shell words it in the user's language;
/// `Display` gives English, for logs). Strings: the value found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NameRequired,
    EmptyCommand,
    WebAppUrl(String),
    InvalidUrl(String),
    UnknownKind(String),
    UnknownIcon(String),
    UnknownColor(String),
    UnknownController(String),
    UnknownBack(String),
    ExtensionsNotAllowed,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::NameRequired => write!(f, "`name` is required"),
            Problem::EmptyCommand => write!(f, "native apps need a non-empty `command` list"),
            Problem::WebAppUrl(u) => {
                write!(f, "web apps need a `url` starting with http://, https:// or file:// (got \"{u}\")")
            }
            Problem::InvalidUrl(u) => write!(f, "invalid `url` \"{u}\""),
            Problem::UnknownKind(k) => {
                write!(f, "unknown kind \"{k}\" (expected native, webapp, browser or settings)")
            }
            Problem::UnknownIcon(s) => write!(f, "unknown icon \"{s}\""),
            Problem::UnknownColor(s) => write!(f, "unknown color \"{s}\""),
            Problem::UnknownController(s) => write!(f, "unknown controller mode \"{s}\""),
            Problem::UnknownBack(s) => write!(f, "unknown back key \"{s}\""),
            Problem::ExtensionsNotAllowed => write!(f, "`extensions` only applies to web apps and the browser"),
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "app \"{}\": {}", self.app, self.problem)
    }
}

impl std::error::Error for AppError {}

impl AppEntry {
    /// Validate a raw config entry. `index` picks a default accent colour.
    pub fn from_raw(raw: RawApp, index: usize) -> Result<AppEntry, AppError> {
        let name = raw.name.trim().to_string();
        let err = |problem: Problem| AppError {
            app: if name.is_empty() { format!("#{}", index + 1) } else { name.clone() },
            problem,
        };
        if name.is_empty() {
            return Err(err(Problem::NameRequired));
        }

        let kind = match raw.kind.trim().to_ascii_lowercase().as_str() {
            "native" | "desktop" | "app" | "command" => {
                let command: Vec<String> = raw
                    .command
                    .into_iter()
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                if command.is_empty() {
                    return Err(err(Problem::EmptyCommand));
                }
                AppKind::Native { command }
            }
            "webapp" | "web" | "web-app" => {
                let url = raw.url.unwrap_or_default().trim().to_string();
                if !is_web_url(&url) {
                    return Err(err(Problem::WebAppUrl(url)));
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
                        return Err(err(Problem::InvalidUrl(u.clone())));
                    }
                }
                AppKind::Browser { url }
            }
            "settings" | "parametres" | "paramètres" => AppKind::Settings,
            other => {
                return Err(err(Problem::UnknownKind(other.to_string())))
            }
        };

        // `icon = "/path/to/picture.png"` (or "~/…"): an image file.
        let image = raw.icon.as_deref().map(str::trim).filter(|s| s.starts_with('/') || s.starts_with("~/")).map(|s| {
            match (s.strip_prefix("~/"), std::env::var_os("HOME")) {
                (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
                _ => PathBuf::from(s),
            }
        });
        let icon = match raw.icon.as_deref().filter(|_| image.is_none()) {
            Some(s) => Icon::parse(s).ok_or_else(|| err(Problem::UnknownIcon(s.to_string())))?,
            // No icon given: a known service's logo if the name, command or URL
            // mentions it, else a generic pictogram for the kind of app.
            None => {
                let (hint, generic) = match &kind {
                    AppKind::Native { command } => (command[0].as_str(), Icon::App),
                    AppKind::WebApp { url, .. } => (url.as_str(), Icon::Play),
                    AppKind::Browser { url } => (url.as_deref().unwrap_or(""), Icon::Globe),
                    AppKind::Settings => ("", Icon::Settings),
                };
                Icon::guess_service(&name).or_else(|| Icon::guess_service(hint)).unwrap_or(generic)
            }
        };
        let accent = match raw.color.as_deref() {
            Some(s) => Accent::parse(s).ok_or_else(|| err(Problem::UnknownColor(s.to_string())))?,
            None => Accent::CYCLE[index % Accent::CYCLE.len()],
        };
        let controller = match raw.controller.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
            None => ControllerMode::Keyboard,
            Some(s) if s == "keyboard" || s == "bridge" => ControllerMode::Keyboard,
            Some(s) if s == "passthrough" || s == "native" || s == "none" => {
                ControllerMode::Passthrough
            }
            Some(s) => return Err(err(Problem::UnknownController(s))),
        };
        let back = match raw.back.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
            None => match kind {
                AppKind::Browser { .. } => BackKey::BrowserBack,
                _ => BackKey::Escape,
            },
            Some(s) if s == "escape" || s == "esc" => BackKey::Escape,
            Some(s) if s == "browser" || s == "alt-left" || s == "history" => BackKey::BrowserBack,
            Some(s) => return Err(err(Problem::UnknownBack(s))),
        };
        let extensions: Vec<String> =
            raw.extensions.into_iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect();
        if !extensions.is_empty() && !kind.uses_browser() {
            return Err(err(Problem::ExtensionsNotAllowed));
        }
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
            image,
            accent,
            kind,
            controller,
            back,
            extra_args: raw.args,
            extensions,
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
        assert_eq!(app.icon, Icon::Kodi); // guessed from the command
        assert_eq!(app.accent, Accent::Cyan);
        assert_eq!(app.controller, ControllerMode::Keyboard);
    }

    #[test]
    fn service_logo_is_guessed_when_no_icon_given() {
        let mut r = raw("native");
        r.command = vec!["mpv".into()];
        assert_eq!(AppEntry::from_raw(r, 0).unwrap().icon, Icon::App);

        let mut r = raw("webapp");
        r.name = "Animés".into();
        r.url = Some("https://www.crunchyroll.com".into());
        assert_eq!(AppEntry::from_raw(r.clone(), 0).unwrap().icon, Icon::Crunchyroll);
        r.icon = Some("play".into()); // an explicit icon wins
        assert_eq!(AppEntry::from_raw(r, 0).unwrap().icon, Icon::Play);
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
    fn hex_colours_and_image_icons() {
        let mut r = raw("browser");
        r.color = Some("#E50914".into());
        r.icon = Some("/data/icons/netflix.png".into());
        let a = AppEntry::from_raw(r, 0).unwrap();
        assert_eq!(a.accent, Accent::Rgb(0xe5, 0x09, 0x14));
        assert_eq!(a.accent.as_string(), "#e50914");
        assert_eq!(a.image.as_deref(), Some(std::path::Path::new("/data/icons/netflix.png")));
        assert_eq!(a.icon, Icon::Globe, "fallback pictogram kept");
        assert_eq!(Accent::parse("#12345"), None);
        assert_eq!(Accent::parse("#gg0000"), None);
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
