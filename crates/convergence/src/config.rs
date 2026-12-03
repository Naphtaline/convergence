//! `~/.config/convergence/config.toml`

use std::fs;
use std::io;
use std::path::Path;

use convergence_core::apps::{dedupe_ids, AppEntry, RawApp};
use serde::Deserialize;

/// Written on first start; mirrors the "Salon" mockup.
pub const DEFAULT_CONFIG: &str = r#"# Convergence — TV shell configuration
# Edit, then restart (or run `convergence quit` and start it again).

room = "SALON"                         # top-left label
title = "Accueil"
subtitle = "Choisis une appli avec la manette."
controller_label = "Manette Xbox 360"  # shown bottom-right when no pad name is known

# Chromium-family browser used for web apps. Name on $PATH or absolute path.
# Leave commented to auto-detect (chromium, google-chrome, brave…).
# browser = "chromium"

# Extra flags for every Chromium window, e.g. hardware video decoding:
# chromium_args = ["--enable-features=VaapiVideoDecodeLinuxGL"]

# ── Apps (one [[app]] block per tile, in display order) ──────────────────
# kind = "native"  : runs `command`
# kind = "webapp"  : `url` in a chrome-less full-screen Chromium window (own profile)
# kind = "browser" : a regular Chromium window, for couch browsing
# icon       = film | music | play | globe | tv | gamepad | folder | app
# color      = cyan | green | rose | indigo | amber | violet
# controller = "keyboard" (pad → keys + mouse, default) | "passthrough" (app reads the pad)
# back       = "escape" | "browser" (Alt+Left)   — what B sends in keyboard mode

[[app]]
name = "Films du NAS"
subtitle = "Kodi"
kind = "native"
command = ["kodi"]
icon = "film"
color = "cyan"
controller = "passthrough"   # Kodi has native gamepad support

[[app]]
name = "Spotify"
subtitle = "Appli de bureau"
kind = "native"
command = ["spotify"]
icon = "music"
color = "green"

[[app]]
name = "YouTube"
subtitle = "Vue web intégrée"
kind = "webapp"
url = "https://www.youtube.com/tv"
# YouTube's TV interface (made for remotes/D-pads) is served to TV user agents.
user_agent = "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 TV Safari/537.36"
icon = "play"
color = "rose"

[[app]]
name = "Navigateur"
subtitle = "Navigateur externe"
kind = "browser"
url = "https://duckduckgo.com"
icon = "globe"
color = "indigo"
"#;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub room: String,
    pub title: String,
    pub subtitle: String,
    pub controller_label: Option<String>,
    pub browser: Option<String>,
    pub chromium_args: Vec<String>,
    #[serde(rename = "app")]
    pub apps: Vec<AppToml>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            room: "SALON".into(),
            title: "Accueil".into(),
            subtitle: "Choisis une appli avec la manette.".into(),
            controller_label: None,
            browser: None,
            chromium_args: Vec::new(),
            apps: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppToml {
    pub id: Option<String>,
    pub name: String,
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
}

impl From<AppToml> for RawApp {
    fn from(a: AppToml) -> RawApp {
        RawApp {
            id: a.id,
            name: a.name,
            subtitle: a.subtitle,
            icon: a.icon,
            color: a.color,
            kind: a.kind,
            command: a.command,
            url: a.url,
            user_agent: a.user_agent,
            controller: a.controller,
            back: a.back,
            args: a.args,
        }
    }
}

pub struct Loaded {
    pub config: Config,
    pub apps: Vec<AppEntry>,
    /// Problems to show on screen (invalid apps are skipped, not fatal).
    pub warnings: Vec<String>,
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
            l.warnings.insert(0, format!("Config illisible ({e}) — configuration par défaut"));
            return l;
        }
    };
    match toml::from_str::<Config>(&text) {
        Ok(_) => parse(&text),
        Err(e) => {
            let mut l = parse(DEFAULT_CONFIG);
            let first_line = e.to_string().lines().next().unwrap_or_default().to_string();
            l.warnings.insert(0, format!("Erreur dans config.toml : {first_line} — configuration par défaut"));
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
            Err(e) => warnings.push(e.to_string()),
        }
    }
    dedupe_ids(&mut apps);
    Loaded { config, apps, warnings }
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
        assert_eq!(names, ["Films du NAS", "Spotify", "YouTube", "Navigateur"]);
        assert_eq!(l.apps[0].controller, ControllerMode::Passthrough);
        assert!(matches!(l.apps[2].kind, AppKind::WebApp { .. }));
        assert_eq!(l.config.room, "SALON");
    }

    #[test]
    fn invalid_apps_are_skipped_with_warning() {
        let l = parse("[[app]]\nname='x'\nkind='webapp'\n\n[[app]]\nname='y'\nkind='native'\ncommand=['true']\n");
        assert_eq!(l.apps.len(), 1);
        assert_eq!(l.warnings.len(), 1);
    }
}
