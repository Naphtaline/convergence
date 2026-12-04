//! Choices made in the Paramètres screen, saved in
//! `~/.config/convergence/preferences.toml` (kept apart from the
//! hand-edited `config.toml`, which the shell never rewrites).

use std::fs;
use std::io;
use std::path::Path;

use convergence_core::nav::Layout;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    /// Home screen tiles: "row" or "grid".
    pub layout: String,
    /// Interface language: a code from `locales/` ("en", "fr", "es"…).
    pub language: String,
    /// Screen resolution, "1920x1080"; empty: the screen's native one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolution: String,
    /// Spotify Connect in the background while no app is open (spotify.rs).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub spotify_connect: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            layout: String::new(),
            language: crate::i18n::DEFAULT.into(),
            resolution: String::new(),
            spotify_connect: false,
        }
    }
}

impl Preferences {
    pub fn layout(&self) -> Layout {
        Layout::parse(&self.layout).unwrap_or_default()
    }

    pub fn set_layout(&mut self, l: Layout) {
        self.layout = l.as_str().into();
    }

    /// Missing or unreadable file: defaults.
    pub fn load(path: &Path) -> Preferences {
        fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let body = toml::to_string(self).map_err(io::Error::other)?;
        // Write then rename: never leave a half-written file behind.
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, format!("# Written by Convergence (Settings). Safe to edit or delete.\n{body}"))?;
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("convergence-prefs-{}", std::process::id()));
        let path = dir.join("preferences.toml");
        assert_eq!(Preferences::load(&path).layout(), Layout::Row, "missing file");
        assert_eq!(Preferences::load(&path).language, "en", "English by default");
        let mut p = Preferences::default();
        p.set_layout(Layout::Grid);
        p.save(&path).unwrap();
        assert_eq!(Preferences::load(&path).layout(), Layout::Grid);
        fs::write(&path, "layout = 'nonsense'\n").unwrap();
        assert_eq!(Preferences::load(&path).layout(), Layout::Row);
        assert_eq!(Preferences::load(&path).language, "en", "older file without a language");
        fs::remove_dir_all(dir).unwrap();
    }
}
