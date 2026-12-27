//! YouTube TV ad filter: a small Chromium extension shipped inside the
//! binary (`assets/youtube-tv-ad-filter`) and written to
//! `~/.local/share/convergence/builtin-extensions/` at start.
//!
//! uBlock Origin Lite's filters target YouTube's desktop site and leave the
//! TV interface (`youtube.com/tv`) alone. This extension runs in the page
//! before YouTube's own scripts and strips the ad schedule from the player
//! data (`adPlacements`, `playerAds`, `adSlots`…) and the ad tiles from the
//! home screen, so the app never plays or shows them. Every web app tile
//! that opens youtube.com loads it (see `convergence_core::launch`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Folder name under the built-in extensions dir.
const NAME: &str = "youtube-tv-ad-filter";

const FILES: &[(&str, &str)] = &[
    ("manifest.json", include_str!("../assets/youtube-tv-ad-filter/manifest.json")),
    ("inject.js", include_str!("../assets/youtube-tv-ad-filter/inject.js")),
];

/// Writes the extension under `dir` (only the files that changed) and
/// returns its folder; `None` if it couldn't be written (web apps then run
/// without it).
pub fn install(dir: &Path) -> Option<PathBuf> {
    install_files(dir, NAME, FILES)
}

/// Same for any extension shipped in the binary: `files` (name, content) in
/// the folder `name`.
pub(crate) fn install_files(dir: &Path, name: &str, files: &[(&str, &str)]) -> Option<PathBuf> {
    let target = dir.join(name);
    match write(&target, files) {
        Ok(()) => Some(target),
        Err(e) => {
            eprintln!("convergence: can't write the built-in extension {}: {e}", target.display());
            None
        }
    }
}

fn write(target: &Path, files: &[(&str, &str)]) -> io::Result<()> {
    fs::create_dir_all(target)?;
    for (name, content) in files {
        let path = target.join(name);
        if fs::read_to_string(&path).ok().as_deref() != Some(*content) {
            fs::write(&path, content)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_is_valid_mv3_main_world() {
        let m: serde_json::Value = serde_json::from_str(FILES[0].1).unwrap();
        assert_eq!(m["manifest_version"], 3);
        let cs = &m["content_scripts"][0];
        assert_eq!(cs["world"], "MAIN");
        assert_eq!(cs["run_at"], "document_start");
        assert_eq!(cs["js"][0], "inject.js");
        assert!(cs["matches"][0].as_str().unwrap().contains("youtube.com/tv"));
    }

    #[test]
    fn install_writes_and_refreshes_files() {
        let dir = std::env::temp_dir().join(format!("convergence-adfilter-{}", std::process::id()));
        let target = install(&dir).unwrap();
        assert_eq!(fs::read_to_string(target.join("inject.js")).unwrap(), FILES[1].1);
        // An older copy is replaced.
        fs::write(target.join("inject.js"), "old").unwrap();
        install(&dir).unwrap();
        assert_eq!(fs::read_to_string(target.join("inject.js")).unwrap(), FILES[1].1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
