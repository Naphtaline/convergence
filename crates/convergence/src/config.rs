//! `~/.config/convergence/config.toml`

use std::fs;
use std::io;
use std::path::Path;

use convergence_core::apps::{dedupe_ids, AppEntry, RawApp};
use serde::Deserialize;

/// Written on first start; mirrors the "Salon" mockup.
pub const DEFAULT_CONFIG: &str = r#"# Convergence — TV shell configuration
# Edit, then restart (or run `convergence quit` and start it again).

room = "Convergence UI"                # top-left label (menus show their path after it)
# Texts left out follow the language chosen in Settings › Language:
# title = "Home"
# subtitle = "Pick an app with the controller."
# controller_label = "Xbox 360 controller"  # bottom-right when no pad name is known

# Chromium-family browser used for web apps. Name on $PATH or absolute path.
# Leave commented to auto-detect (chromium, google-chrome, brave…).
# browser = "chromium"

# Extra flags for every Chromium window, e.g. hardware video decoding:
# chromium_args = ["--enable-features=VaapiVideoDecodeLinuxGL"]

# Languages added from Settings › Language are translated automatically by
# DeepL. Free key (500,000 characters a month; a language uses ~10,000):
# https://www.deepl.com/pro-api
# [translation]
# key = "…:fx"
# pause = 1          # seconds between requests

# ── Apps (one [[app]] block per tile, in display order) ──────────────────
# Steam gets its tile by itself once installed. Kodi's tile below only shows
# when Kodi is installed; Settings › System apps can install both, and add
# other programs without editing this file.
# kind = "native"  : runs `command`
# kind = "webapp"  : `url` in a chrome-less full-screen Chromium window (own profile)
# kind = "browser" : a regular Chromium window, for couch browsing
# kind = "settings": the launcher's settings screen (display, language, extensions…)
# name / subtitle : left out, they follow the interface language (a web app's
#              subtitle is its site); `name` is required except for browser
#              and settings tiles
# icon       = film | music | play | globe | tv | gamepad | folder | app
#              or a service logo: youtube | spotify | kodi | crunchyroll | steam
#              or a picture file: "/path/icon.png" / "~/…"
#              (left out: guessed from the name/command/URL, else by kind)
# color      = cyan | green | rose | indigo | amber | violet, or a hex colour like #e50914
# controller = "keyboard" (pad → keys + mouse, default) | "passthrough" (app reads the pad)
# back       = "escape" | "browser" (Alt+Left)   — what B sends in keyboard mode
# extensions = ["folder", …] — unpacked Chromium extensions (webapp / browser)

[[app]]
name = "Kodi"
kind = "native"
command = ["kodi"]
icon = "kodi"
color = "cyan"
controller = "passthrough"   # Kodi has native gamepad support

[[app]]
name = "Spotify"
kind = "webapp"
url = "https://open.spotify.com"
# Regular website (no D-pad UI): right stick moves the pointer, B goes back in history.
# Playback needs Widevine DRM; Chromium fetches it into the app's profile on first start.
icon = "spotify"
color = "green"
back = "browser"

[[app]]
name = "YouTube"
kind = "webapp"
url = "https://www.youtube.com/tv"
# YouTube's TV interface (made for remotes/D-pads) is served to TV user agents.
user_agent = "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 TV Safari/537.36"
icon = "youtube"
color = "rose"
# Ads are removed by Convergence's built-in YouTube filter, loaded by any
# tile on youtube.com. Sponsor skipping (and uBlock Origin Lite) once
# installed from Settings › Browser extensions (until then they are skipped).
extensions = ["ublock-origin-lite", "sponsorblock"]

[[app]]
name = "Crunchyroll"
kind = "webapp"
url = "https://www.crunchyroll.com"
# Regular website (no D-pad UI): right stick moves the pointer, B goes back in history.
# Playback needs Widevine DRM (Google Chrome has it; distro Chromium often doesn't).
icon = "crunchyroll"
color = "amber"
back = "browser"

[[app]]
kind = "browser"
url = "https://duckduckgo.com"
icon = "globe"
color = "indigo"
# The browser loads every extension installed from Settings; web app
# tiles only load the ones they list, e.g. extensions = ["ublock-origin-lite"].

[[app]]
kind = "settings"
icon = "settings"
color = "violet"

# ── Extensions (installed and updated on demand from Settings) ──────────
# Extensions added from Settings › Browser extensions › Add need no
# block here. Declare one to pin its origin:
# id       : folder name, used in tiles' `extensions = [...]`
# webstore : Chrome Web Store id (32 letters)
#   or github = "owner/repo" publishing releases, asset = end of the file name

[[extension]]
id = "ublock-origin-lite"
name = "uBlock Origin Lite"
github = "uBlockOrigin/uBOL-home"
asset = ".chromium.zip"
"#;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub room: String,
    /// Left out: in the interface language.
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub controller_label: Option<String>,
    pub browser: Option<String>,
    pub chromium_args: Vec<String>,
    #[serde(rename = "app")]
    pub apps: Vec<AppToml>,
    /// Update sources for unpacked extensions (Settings screen).
    #[serde(rename = "extension")]
    pub extensions: Vec<crate::extensions::Source>,
    /// Server translating languages added from Settings › Language.
    pub translation: crate::translate::Service,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            room: "Convergence UI".into(),
            title: None,
            subtitle: None,
            controller_label: None,
            browser: None,
            chromium_args: Vec::new(),
            apps: Vec::new(),
            extensions: Vec::new(),
            translation: Default::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppToml {
    pub id: Option<String>,
    /// Required, except for browser and settings tiles (named in the
    /// interface language).
    pub name: Option<String>,
    pub subtitle: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub command: Vec<String>,
    pub url: Option<String>,
    pub user_agent: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub controller: Option<String>,
    pub back: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
}

impl From<AppToml> for RawApp {
    /// Texts left out are filled in the interface language (the config is
    /// read again when the language changes).
    fn from(a: AppToml) -> RawApp {
        let kind = a.kind.trim().to_ascii_lowercase();
        let (default_name, default_id) = match kind.as_str() {
            "browser" => (Some(tr!("tile.browser")), "browser"),
            "settings" | "parametres" | "paramètres" => (Some(tr!("settings.title")), "settings"),
            _ => (None, ""),
        };
        // Named by the language: the id (browser profile) must not follow it.
        let id = match (&a.name, a.id) {
            (None, None) if default_name.is_some() => Some(default_id.to_string()),
            (_, id) => id,
        };
        let subtitle = a.subtitle.or_else(|| {
            Some(match kind.as_str() {
                "browser" => tr!("tile.browser_subtitle"),
                "settings" | "parametres" | "paramètres" => tr!("tile.settings_subtitle"),
                "webapp" | "web" | "web-app" => {
                    crate::webapps::host(a.url.as_deref().unwrap_or_default()).trim_start_matches("www.").to_string()
                }
                _ => tr!("tile.native_subtitle"),
            })
        });
        RawApp {
            id,
            name: a.name.or(default_name).unwrap_or_default(),
            subtitle,
            icon: a.icon,
            color: a.color,
            kind: a.kind,
            command: a.command,
            url: a.url,
            user_agent: a.user_agent,
            controller: a.controller,
            back: a.back,
            args: a.args,
            extensions: a.extensions,
        }
    }
}

pub struct Loaded {
    pub config: Config,
    pub apps: Vec<AppEntry>,
    /// Problems to show on screen (invalid apps are skipped, not fatal).
    pub warnings: Vec<String>,
    /// The file couldn't be used: these are the default tiles (the first
    /// warning says why).
    pub fallback: bool,
}

/// Load the config, creating the default file on first run. A broken file
/// falls back to the built-in default so the TV never boots to nothing.
pub fn load(path: &Path) -> Loaded {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Err(e) = write_default(path) {
                eprintln!("convergence: cannot write {}: {e}", path.display());
            }
            DEFAULT_CONFIG.to_string()
        }
        Err(e) => {
            let mut l = parse(DEFAULT_CONFIG);
            l.warnings.insert(0, tr!("config.unreadable", error = e));
            l.fallback = true;
            return l;
        }
    };
    match toml::from_str::<Config>(&text) {
        Ok(_) => parse(&text),
        Err(e) => {
            let mut l = parse(DEFAULT_CONFIG);
            let first_line = e.to_string().lines().next().unwrap_or_default().to_string();
            l.warnings.insert(0, tr!("config.error", error = first_line));
            l.fallback = true;
            l
        }
    }
}

pub fn parse(text: &str) -> Loaded {
    let mut config: Config = toml::from_str(text).unwrap_or_default();
    let mut warnings = Vec::new();
    let mut apps = Vec::new();
    for (i, raw) in std::mem::take(&mut config.apps).into_iter().enumerate() {
        match AppEntry::from_raw(raw.into(), i) {
            Ok(app) => apps.push(app),
            Err(e) => warnings.push(crate::i18n::app_error(&e)),
        }
    }
    dedupe_ids(&mut apps);
    Loaded { config, apps, warnings, fallback: false }
}

fn write_default(path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, DEFAULT_CONFIG)
}

#[cfg(test)]
mod tests {
    use super::*;
    use convergence_core::apps::{AppKind, ControllerMode};

    #[test]
    fn default_config_matches_mockup() {
        let l = parse(DEFAULT_CONFIG);
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        let names: Vec<_> = l.apps.iter().map(|a| a.name.as_str()).collect();
        // Tests run in English (the default language).
        assert_eq!(names, ["Kodi", "Spotify", "YouTube", "Crunchyroll", "Browser", "Settings"]);
        let ids: Vec<_> = l.apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["kodi", "spotify", "youtube", "crunchyroll", "browser", "settings"], "not from the language");
        assert_eq!(l.apps[2].subtitle, "youtube.com", "a web app's site");
        assert_eq!(l.config.title, None);
        assert_eq!(l.apps[0].controller, ControllerMode::Passthrough);
        assert!(matches!(l.apps[2].kind, AppKind::WebApp { .. }));
        assert_eq!(l.config.room, "Convergence UI");
        assert_eq!(l.config.extensions[0].id, "ublock-origin-lite");
    }

    #[test]
    fn invalid_apps_are_skipped_with_warning() {
        let l = parse("[[app]]\nname='x'\nkind='webapp'\n\n[[app]]\nname='y'\nkind='native'\ncommand=['true']\n");
        assert_eq!(l.apps.len(), 1);
        assert_eq!(l.warnings.len(), 1);
    }
}
