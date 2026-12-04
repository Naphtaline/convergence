//! Web app tiles added from Paramètres › Applications web, saved in
//! `~/.config/convergence/webapps.toml` (written by the shell, like
//! `preferences.toml`; the hand-edited `config.toml` is never rewritten).
//! They become ordinary `webapp` tiles, placed before the Paramètres tile.
//! The file also lists the `config.toml` tiles hidden from the home screen,
//! and the programs added from Paramètres › Applications système.

use std::fs;
use std::io;
use std::path::Path;

use convergence_core::apps::{dedupe_ids, slugify, AppEntry, AppKind, Icon, RawApp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct UserWebApp {
    /// Tile id, also the Chromium profile folder: kept for the app's life so
    /// logins survive restarts.
    pub id: String,
    pub name: String,
    pub url: String,
    /// The site's icon (PNG file) and its main colour (`#rrggbb`), fetched
    /// after the tile is added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Content of `webapps.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Saved {
    /// Ids of `config.toml` tiles hidden from the home screen.
    #[serde(default)]
    pub hidden: Vec<String>,
    #[serde(default, rename = "webapp")]
    pub apps: Vec<UserWebApp>,
    /// Programs added from Settings › System apps.
    #[serde(default, rename = "system", skip_serializing_if = "Vec::is_empty")]
    pub system: Vec<crate::systemapps::UserSystemApp>,
}

/// Missing file: nothing. Unreadable / broken file: nothing, plus a warning.
pub fn load(path: &Path) -> (Saved, Option<String>) {
    match fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<Saved>(&text) {
            Ok(f) => (f, None),
            Err(e) => {
                let first = e.to_string().lines().next().unwrap_or_default().to_string();
                (Saved::default(), Some(tr!("file.error_in", file = path.display(), error = first)))
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Saved::default(), None),
        Err(e) => (Saved::default(), Some(tr!("file.unreadable", file = path.display(), error = e))),
    }
}

pub fn save(path: &Path, saved: &Saved) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let body = toml::to_string(saved).map_err(io::Error::other)?;
    let tmp = path.with_extension("toml.tmp");
    fs::write(
        &tmp,
        format!("# Apps added from Convergence (Settings › Web apps, System apps).\n# Safe to edit or delete.\n\n{body}"),
    )?;
    fs::rename(tmp, path)
}

/// "netflix.com", "https://www.arte.tv/fr/" → "www.arte.tv"
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    host.rsplit_once('@').map_or(host, |(_, h)| h)
}

/// Name guessed from the address: the label before the top-level domain,
/// capitalised ("open.spotify.com" → "Spotify", "www.arte.tv" → "Arte").
fn guess_name(url: &str) -> String {
    let h = host(url).split(':').next().unwrap_or_default();
    let labels: Vec<&str> = h.split('.').filter(|l| !l.is_empty()).collect();
    let main = match labels.len() {
        0 => return String::new(),
        1 => labels[0],
        // "bbc.co.uk": skip a short second-level label.
        n if n >= 3 && labels[n - 2].len() <= 3 && labels[n - 1].len() == 2 => labels[n - 3],
        n => labels[n - 2],
    };
    let mut c = main.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Field text → new tile. Accepts "https://site.tld/…", "site.tld" (https is
/// added) or a name before the link: "Arte https://www.arte.tv".
pub fn parse_input(text: &str, existing: &[UserWebApp], taken_ids: &[String]) -> Result<UserWebApp, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(tr!("web_add.empty"));
    }
    let (name, link) = match text.rsplit_once(char::is_whitespace) {
        Some((n, l)) => (n.trim().to_string(), l.trim()),
        None => (String::new(), text),
    };
    let url = if link.contains("://") {
        link.to_string()
    } else if link.contains('.') && !link.starts_with('.') {
        format!("https://{link}")
    } else {
        return Err(tr!("web_add.not_a_link", link = link));
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(tr!("web_add.scheme"));
    }
    let h = host(&url);
    if h.is_empty() || h.contains(char::is_whitespace) {
        return Err(tr!("web_add.invalid", link = link));
    }
    if let Some(same) = existing.iter().find(|a| a.url.trim_end_matches('/') == url.trim_end_matches('/')) {
        return Err(tr!("web_add.duplicate", name = same.name));
    }
    let name = if name.is_empty() { guess_name(&url) } else { name };
    if name.is_empty() {
        return Err(tr!("web_add.no_name"));
    }
    // A fresh id: never reuse another tile's Chromium profile.
    let base = format!("web-{}", slugify(&name));
    let used = |id: &str| taken_ids.iter().any(|t| t == id) || existing.iter().any(|a| a.id == id);
    let mut id = base.clone();
    let mut n = 2;
    while used(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    Ok(UserWebApp { id, name, url, icon: None, color: None })
}

impl UserWebApp {
    /// An ordinary web app tile: a regular website, so B goes back in history
    /// and the right stick moves the pointer, like Spotify or Crunchyroll.
    pub fn entry(&self, index: usize) -> Result<AppEntry, String> {
        let raw = RawApp {
            id: Some(self.id.clone()),
            name: self.name.clone(),
            subtitle: Some(host(&self.url).trim_start_matches("www.").to_string()),
            kind: "webapp".into(),
            url: Some(self.url.clone()),
            back: Some("browser".into()),
            icon: self.icon.clone(),
            color: self.color.clone(),
            ..Default::default()
        };
        let mut app = match AppEntry::from_raw(raw.clone(), index) {
            Ok(app) => app,
            // A bad colour in a hand-edited file: drop it rather than the tile.
            Err(_) => AppEntry::from_raw(RawApp { color: None, ..raw }, index).map_err(|e| crate::i18n::app_error(&e))?,
        };
        if app.icon == Icon::Play {
            app.icon = Icon::Globe; // no known logo: a website
        }
        Ok(app)
    }
}

/// The home tiles, in order: config.toml's (minus the hidden web apps and programs), the
/// installed built-in system apps (`system`, minus the hidden ones), the
/// added programs, then the added web apps — all before the Paramètres tile
/// (or at the end if there is none).
pub fn merge(mut apps: Vec<AppEntry>, saved: &Saved, system: Vec<AppEntry>) -> (Vec<AppEntry>, Vec<String>) {
    let mut warnings = Vec::new();
    // Only web apps and programs can be hidden: never the Paramètres tile, say.
    apps.retain(|a| !(matches!(a.kind, AppKind::WebApp { .. } | AppKind::Native { .. }) && saved.hidden.contains(&a.id)));
    let at = apps.iter().position(|a| a.kind == AppKind::Settings).unwrap_or(apps.len());
    let base = apps.len();
    let mut new: Vec<AppEntry> = system.into_iter().filter(|a| !saved.hidden.contains(&a.id)).collect();
    new.extend(saved.system.iter().filter_map(|s| s.entry(base).map_err(|e| warnings.push(e)).ok()));
    new.extend(saved.apps.iter().enumerate().filter_map(|(i, w)| w.entry(base + i).map_err(|e| warnings.push(e)).ok()));
    apps.splice(at..at, new);
    dedupe_ids(&mut apps);
    (apps, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, kind: &str) -> AppEntry {
        let raw = RawApp {
            name: name.into(),
            kind: kind.into(),
            url: Some("https://example.org".into()),
            ..Default::default()
        };
        AppEntry::from_raw(raw, 0).unwrap()
    }

    #[test]
    fn input_forms() {
        let a = parse_input("https://www.arte.tv/fr/", &[], &[]).unwrap();
        assert_eq!((a.name.as_str(), a.id.as_str(), a.url.as_str()), ("Arte", "web-arte", "https://www.arte.tv/fr/"));
        assert_eq!(parse_input("netflix.com", &[], &[]).unwrap().url, "https://netflix.com");
        assert_eq!(parse_input("open.spotify.com", &[], &[]).unwrap().name, "Spotify");
        assert_eq!(parse_input("www.bbc.co.uk/iplayer", &[], &[]).unwrap().name, "Bbc");
        let named = parse_input("  Ma télé  https://tv.example.org ", &[], &[]).unwrap();
        assert_eq!((named.name.as_str(), named.id.as_str()), ("Ma télé", "web-ma-tele"));
        assert!(parse_input("", &[], &[]).is_err());
        assert!(parse_input("netflix", &[], &[]).is_err(), "no dot: not a link");
        assert!(parse_input("ftp://x.org", &[], &[]).is_err());
        // Same site twice is refused; same name gets a fresh profile id.
        assert!(parse_input("https://www.arte.tv/fr", &[a.clone()], &[]).is_err());
        let again = parse_input("Arte https://arte.tv/de", &[a.clone()], &["web-arte-2".into()]).unwrap();
        assert_eq!(again.id, "web-arte-3");
    }

    #[test]
    fn merged_before_settings_as_webapps() {
        let w = parse_input("https://www.arte.tv", &[], &[]).unwrap();
        let s = parse_input("Musique https://open.spotify.com", &[], &[]).unwrap();
        let nas = AppEntry::from_raw(
            RawApp { name: "NAS".into(), kind: "native".into(), command: vec!["kodi".into()], ..Default::default() },
            0,
        )
        .unwrap();
        let config = vec![app("Films", "browser"), app("Vieux", "webapp"), nas, app("Paramètres", "settings")];
        let saved =
            Saved { hidden: vec!["vieux".into(), "nas".into(), "parametres".into()], apps: vec![w, s], system: vec![] };
        let (apps, warnings) = merge(config, &saved, vec![]);
        assert!(warnings.is_empty());
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Films", "Arte", "Musique", "Paramètres"], "web app and program hidden, settings never");
        assert!(matches!(apps[1].kind, AppKind::WebApp { .. }));
        assert_eq!(apps[1].subtitle, "arte.tv");
        assert_eq!(apps[1].icon, Icon::Globe);
        assert_eq!(apps[2].icon, Icon::Spotify, "logo guessed from the URL");
        assert_eq!(apps[1].back, convergence_core::apps::BackKey::BrowserBack);
        // Fetched icon and colour.
        let mut netflix = parse_input("netflix.com", &[], &[]).unwrap();
        netflix.icon = Some("/icons/web-netflix.png".into());
        netflix.color = Some("#e50914".into());
        let e = netflix.entry(0).unwrap();
        assert_eq!(e.image.as_deref(), Some(Path::new("/icons/web-netflix.png")));
        assert_eq!(e.accent, convergence_core::apps::Accent::Rgb(0xe5, 0x09, 0x14));
        netflix.color = Some("rouge".into());
        assert!(netflix.entry(0).is_ok(), "bad colour ignored");
    }

    #[test]
    fn system_apps_before_web_apps() {
        let steam = crate::systemapps::tile(&crate::systemapps::CATALOGUE[0], &crate::systemapps::Found::Flatpak, 0).unwrap();
        let gimp = crate::systemapps::UserSystemApp {
            id: "sys-gimp".into(),
            name: "GIMP".into(),
            command: vec!["gimp".into()],
            subtitle: None,
            icon: None,
            color: None,
        };
        let config = vec![app("Films", "browser"), app("Paramètres", "settings")];
        let mut saved = Saved { hidden: vec![], apps: vec![parse_input("https://www.arte.tv", &[], &[]).unwrap()], system: vec![gimp] };
        let names = |saved: &Saved| {
            merge(config.clone(), saved, vec![steam.clone()]).0.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&saved), ["Films", "Steam", "GIMP", "Arte", "Paramètres"]);
        saved.hidden.push("steam".into());
        assert_eq!(names(&saved), ["Films", "GIMP", "Arte", "Paramètres"], "built-in app hidden");
    }

    #[test]
    fn file_round_trip() {
        let dir = std::env::temp_dir().join(format!("convergence-webapps-{}", std::process::id()));
        let path = dir.join("webapps.toml");
        assert_eq!(load(&path), (Saved::default(), None));
        let saved = Saved {
            hidden: vec!["spotify".into()],
            apps: vec![parse_input("Arte https://www.arte.tv", &[], &[]).unwrap()],
            system: vec![crate::systemapps::UserSystemApp {
                id: "sys-gimp".into(),
                name: "GIMP".into(),
                command: vec!["gimp".into()],
                subtitle: None,
                icon: None,
                color: None,
            }],
        };
        save(&path, &saved).unwrap();
        assert_eq!(load(&path).0, saved);
        fs::write(&path, "[[webapp]]\nname = 1\n").unwrap();
        assert!(load(&path).1.is_some());
        fs::remove_dir_all(dir).unwrap();
    }
}
