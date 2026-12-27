//! Web apps left open in the background: their videos and music are paused
//! and their tabs muted, until they are back in front.
//!
//! A small extension shipped in the binary does it from inside Chromium
//! (`assets/background-pause`), told when by the shell:
//!
//! ```text
//! shell ── unix socket ── convergence (native messaging host) ── extension
//! ```
//!
//! Chromium itself starts the host, declared in the app's profile
//! ([`prepare_profile`]) for this extension only: nothing listens on the
//! network. The host says which app it belongs to ([`APP_ID_VAR`]) and hands
//! the shell's words on.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use convergence_core::launch::APP_ID_VAR;
use convergence_core::paths;

const NAME: &str = "background-pause";
const FILES: &[(&str, &str)] = &[
    ("manifest.json", include_str!("../assets/background-pause/manifest.json")),
    ("worker.js", include_str!("../assets/background-pause/worker.js")),
    ("bridge.js", include_str!("../assets/background-pause/bridge.js")),
    ("media.js", include_str!("../assets/background-pause/media.js")),
];
/// The extension's id, which follows from the `key` of its manifest.
const EXTENSION_ID: &str = "kbgpfngcfgdhfgfmhjhicichponhggob";
/// Name of the host, as worker.js asks for it.
const HOST: &str = "io.github.naphtaline.convergence";

/// See [`crate::adfilter::install`].
pub fn install(dir: &Path) -> Option<PathBuf> {
    crate::adfilter::install_files(dir, NAME, FILES)
}

/// Declare the host in a web app's Chromium profile.
pub fn prepare_profile(profile: &Path) -> io::Result<()> {
    let dir = profile.join("NativeMessagingHosts");
    fs::create_dir_all(&dir)?;
    let manifest = serde_json::json!({
        "name": HOST,
        "description": "Convergence: pauses apps left open in the background",
        "path": crate::selfupdate::restart_program(),
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{EXTENSION_ID}/")],
    });
    fs::write(dir.join(format!("{HOST}.json")), manifest.to_string())
}

// ── the shell's side ────────────────────────────────────────────────────

#[derive(Default)]
struct State {
    /// The apps' extensions, by app id.
    links: HashMap<String, UnixStream>,
    /// Apps in the background.
    away: HashSet<String>,
}

#[derive(Clone, Default)]
pub struct Links(Arc<Mutex<State>>);

impl Links {
    /// Whether the app can be paused: its extension is there and listens.
    pub fn connected(&self, id: &str) -> bool {
        let mut state = self.0.lock().unwrap();
        let Some(link) = state.links.get_mut(id) else { return false };
        // An empty line, ignored by the host: fails if it is gone.
        let alive = link.write_all(b"\n").is_ok();
        if !alive {
            state.links.remove(id);
        }
        alive
    }

    /// The app goes to the background, or comes back.
    pub fn set_away(&self, id: &str, away: bool) {
        let mut state = self.0.lock().unwrap();
        let changed = if away { state.away.insert(id.to_string()) } else { state.away.remove(id) };
        if !changed {
            return;
        }
        if state.links.get_mut(id).is_some_and(|link| tell(link, away).is_err()) {
            state.links.remove(id);
        }
    }

    /// The app is closed, or being closed: nothing more to tell it (it stays
    /// paused and muted meanwhile), and its next start isn't in the
    /// background.
    pub fn forget(&self, id: &str) {
        let mut state = self.0.lock().unwrap();
        state.away.remove(id);
        state.links.remove(id);
    }

    fn add(&self, id: String, mut link: UnixStream) {
        let mut state = self.0.lock().unwrap();
        // Connected late, or again: the app may be in the background already.
        if tell(&mut link, state.away.contains(&id)).is_ok() {
            state.links.insert(id, link);
        }
    }
}

fn tell(link: &mut UnixStream, away: bool) -> io::Result<()> {
    link.write_all(if away { b"background\n" } else { b"front\n" })
}

/// Wait for the apps' extensions on the socket `path`.
pub fn serve(path: PathBuf) -> Links {
    let links = Links::default();
    if let Err(e) = listen(&path, links.clone()) {
        eprintln!("convergence: apps can't stay open in the background: {}: {e}", path.display());
    }
    links
}

fn listen(path: &Path, links: Links) -> io::Result<()> {
    // Left by a shell that crashed (only one runs at a time, see main.rs).
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    thread::Builder::new().name("background-links".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let timeout = Some(Duration::from_secs(2));
            if stream.set_read_timeout(timeout).and(stream.set_write_timeout(timeout)).is_err() {
                continue;
            }
            let mut id = String::new();
            let Ok(reader) = stream.try_clone() else { continue };
            if BufReader::new(reader.take(256)).read_line(&mut id).is_ok() && !id.trim().is_empty() {
                links.add(id.trim().to_string(), stream);
            }
        }
    })?;
    Ok(())
}

// ── the native messaging host ───────────────────────────────────────────

/// `convergence chrome-extension://…`, started by Chromium: hands what the
/// shell says to the extension, until either of them is gone.
pub fn native_host() -> ExitCode {
    // Chromium closes our input when the extension or the browser ends.
    thread::spawn(|| {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        std::process::exit(0);
    });
    let relayed = std::env::var(APP_ID_VAR).map_err(io::Error::other).and_then(|id| {
        let mut stream = UnixStream::connect(paths::background_socket_path())?;
        writeln!(stream, "{id}")?;
        relay(stream, io::stdout())
    });
    match relayed {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("convergence: background host: {e}");
            ExitCode::FAILURE
        }
    }
}

fn relay(from: impl Read, mut to: impl Write) -> io::Result<()> {
    for line in BufReader::new(from).lines() {
        let background = match line?.as_str() {
            "background" => true,
            "front" => false,
            _ => continue,
        };
        // Native messaging: the length (32 bits, native order), then JSON.
        let message = format!("{{\"background\":{background}}}");
        to.write_all(&(message.len() as u32).to_ne_bytes())?;
        to.write_all(message.as_bytes())?;
        to.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_and_host_agree() {
        let m: serde_json::Value = serde_json::from_str(FILES[0].1).unwrap();
        assert_eq!(m["manifest_version"], 3);
        assert!(m["permissions"].as_array().unwrap().contains(&"nativeMessaging".into()));
        assert!(FILES[1].1.contains(&format!("\"{HOST}\"")));
        // Every script the manifest names is shipped.
        let scripts = m["content_scripts"].as_array().unwrap().iter().map(|c| c["js"][0].as_str().unwrap());
        for script in scripts.chain([m["background"]["service_worker"].as_str().unwrap()]) {
            assert!(FILES.iter().any(|(name, _)| *name == script), "{script}");
        }
    }

    #[test]
    fn profile_declares_the_host() {
        let dir = std::env::temp_dir().join(format!("convergence-host-{}", std::process::id()));
        prepare_profile(&dir).unwrap();
        let text = fs::read_to_string(dir.join(format!("NativeMessagingHosts/{HOST}.json"))).unwrap();
        let m: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(m["name"], HOST);
        assert!(Path::new(m["path"].as_str().unwrap()).is_absolute());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn words_reach_the_extension() {
        let path = std::env::temp_dir().join(format!("convergence-links-{}.sock", std::process::id()));
        let links = serve(path.clone());
        links.set_away("arte", true); // before it is connected
        assert!(!links.connected("arte"));
        let mut host = UnixStream::connect(&path).unwrap();
        writeln!(host, "arte").unwrap();
        for _ in 0..100 {
            if links.connected("arte") {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        links.set_away("arte", true); // nothing new
        links.set_away("arte", false);
        links.set_away("arte", true);
        links.forget("arte"); // hangs up, without a word
        assert!(!links.0.lock().unwrap().away.contains("arte"));
        let mut out = Vec::new();
        relay(host, &mut out).unwrap();
        let message = |s: &str| [&(s.len() as u32).to_ne_bytes()[..], s.as_bytes()].concat();
        let (background, front) = (message("{\"background\":true}"), message("{\"background\":false}"));
        assert_eq!(out, [background.clone(), front, background].concat());
        let _ = fs::remove_file(path);
    }
}
