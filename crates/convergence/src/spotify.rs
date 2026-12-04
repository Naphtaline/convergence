//! Spotify Connect in the background: while no app is open, the TV shows up
//! in the Spotify app of every phone on the local network (Spotify ›
//! Devices), which can then play music on it and control it.
//!
//! The receiver is [spotifyd](https://github.com/Spotifyd/spotifyd), a small
//! open-source Spotify Connect daemon (GPL-3.0) without a window. It isn't
//! packaged by Debian / Ubuntu nor on Flathub, so Settings › Spotify Connect
//! downloads its release from GitHub (checked against GitHub's SHA-256)
//! into `~/.local/share/convergence/spotifyd/`; a `spotifyd` already on
//! `$PATH` is used as well.
//!
//! [`Receiver`] starts it when the home screen is idle and stops it as soon
//! as an app opens, so the two never play at once and the app gets the
//! sound card to itself. Phones find it through zeroconf (mDNS): no login is
//! needed on the TV. Remote control needs Spotify Premium (Spotify's rule).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use convergence_core::launch::find_in_path;

const REPO: &str = "Spotifyd/spotifyd";
/// Name of the program, installed or on `$PATH`.
const PROGRAM: &str = "spotifyd";
/// Installed version, next to the program.
const VERSION_FILE: &str = "version";
/// PID of the receiver we started: one left by a crashed shell is stopped.
const PID_FILE: &str = "spotifyd.pid";
/// How long spotifyd may take to quit before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(2);

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}
/// What Ctrl+C sends: spotifyd leaves Spotify cleanly (SIGTERM would kill
/// it on the spot).
const SIGINT: i32 = 2;

/// `~/.local/share/convergence/spotifyd/`
pub fn dir() -> PathBuf {
    convergence_core::paths::data_dir().join("spotifyd")
}

/// The program to run: the one installed from Settings, else one on `$PATH`.
pub fn find(dir: &Path) -> Option<PathBuf> {
    let own = dir.join(PROGRAM);
    if is_executable(&own) {
        return Some(own);
    }
    find_in_path(PROGRAM, std::env::var_os("PATH").as_deref())
}

/// Version installed from Settings (None: not installed by us).
pub fn installed_version(dir: &Path) -> Option<String> {
    is_executable(&dir.join(PROGRAM)).then(|| fs::read_to_string(dir.join(VERSION_FILE)).unwrap_or_default().trim().to_string())
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

// ── installing ──────────────────────────────────────────────────────────

/// A spotifyd build for this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Release asset for `arch` (`std::env::consts::ARCH`); the "full" build
/// (PulseAudio and ALSA).
fn asset_name(arch: &str) -> Option<String> {
    let arch = match arch {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        "arm" => "armv7",
        _ => return None,
    };
    Some(format!("spotifyd-linux-{arch}-full.tar.gz"))
}

/// The latest release (blocking: run it on a worker thread).
pub fn latest() -> Result<Release, String> {
    let body = crate::extensions::curl(&[&format!("https://api.github.com/repos/{REPO}/releases/latest")])?;
    parse_release(&body, std::env::consts::ARCH)
}

fn parse_release(body: &[u8], arch: &str) -> Result<Release, String> {
    let json: serde_json::Value = serde_json::from_slice(body).map_err(|e| tr!("update.bad_reply", error = e))?;
    let want = asset_name(arch).ok_or_else(|| tr!("spotify.err.arch", arch = arch))?;
    let version = json["tag_name"].as_str().unwrap_or_default().trim_start_matches('v').to_string();
    let asset = json["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str() == Some(want.as_str()))
        .ok_or_else(|| tr!("spotify.err.no_build", file = want))?;
    let sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:"));
    match (asset["browser_download_url"].as_str(), asset["size"].as_u64(), sha256) {
        (Some(url), Some(size), Some(sha)) if !version.is_empty() => {
            Ok(Release { version, url: url.to_string(), size, sha256: sha.to_lowercase() })
        }
        _ => Err(tr!("update.bad_reply", error = "asset")),
    }
}

/// Download `rel`, check it and put the program in `dir` (blocking). The
/// program in place is replaced only once the new one is complete.
pub fn install(dir: &Path, rel: &Release) -> Result<(), String> {
    let staging = dir.join(".staging");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result = (|| {
        let archive = staging.join("spotifyd.tar.gz");
        let archive_s = archive.to_string_lossy().into_owned();
        crate::extensions::curl(&["--max-time", "600", "-o", &archive_s, &rel.url])?;
        let size = fs::metadata(&archive).map_or(0, |m| m.len());
        if size != rel.size || crate::selfupdate::sha256(&archive)? != rel.sha256 {
            return Err(tr!("update.corrupt"));
        }
        let out = Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&staging)
            .output()
            .map_err(|e| tr!("ext.err.no_program", program = "tar", error = e))?;
        if !out.status.success() {
            return Err(tr!("spotify.err.archive", error = String::from_utf8_lossy(&out.stderr).trim()));
        }
        let program = staging.join(PROGRAM);
        if !program.is_file() {
            return Err(tr!("spotify.err.archive", error = format!("no {PROGRAM} inside")));
        }
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        // rename(2) over the program in use is fine: a running spotifyd
        // keeps its (now unlinked) file until it quits.
        fs::rename(&program, dir.join(PROGRAM)).map_err(|e| e.to_string())?;
        fs::write(dir.join(VERSION_FILE), &rel.version).map_err(|e| e.to_string())
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

// ── running ─────────────────────────────────────────────────────────────

/// spotifyd's command line: in the foreground (we supervise it), shown as a
/// TV named `name`, its login cached in `cache` (once a phone connected, the
/// account lists the TV even off the local network).
fn args(name: &str, cache: &Path, pulse: bool) -> Vec<String> {
    let mut a = vec![
        "--no-daemon".to_string(),
        format!("--device-name={name}"),
        "--device-type=tv".into(),
        format!("--cache-path={}", cache.display()),
        // Only the login: music isn't kept on disk.
        "--no-audio-cache".into(),
    ];
    if pulse {
        // PulseAudio / PipeWire: shares the sound card with the apps.
        a.push("--backend=pulseaudio".into());
    }
    a
}

/// A PulseAudio (or PipeWire-Pulse) server is reachable.
fn pulse_available() -> bool {
    std::env::var_os("PULSE_SERVER").is_some()
        || std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| Path::new(&d).join("pulse/native").exists())
}

/// The background receiver: started while wanted, stopped otherwise.
pub struct Receiver {
    dir: PathBuf,
    name: String,
    child: Option<Child>,
    /// SIGINT sent: killed if still there by then.
    stopping: Option<Instant>,
    /// It quit by itself: not started again before then.
    retry_at: Option<Instant>,
    failures: u32,
}

impl Receiver {
    /// `name`: what phones list. A receiver left running by a shell that
    /// crashed is stopped (it would show up twice).
    pub fn new(dir: PathBuf, name: &str) -> Receiver {
        stop_stale(&dir);
        let name = name.trim();
        let name = if name.is_empty() { "Convergence" } else { name };
        Receiver { dir, name: name.to_string(), child: None, stopping: None, retry_at: None, failures: 0 }
    }

    #[cfg(test)]
    fn is_running(&self) -> bool {
        self.child.is_some() && self.stopping.is_none()
    }

    /// Called every frame: start or stop the receiver so that it runs
    /// exactly while `want` (Spotify Connect on, no app open).
    pub fn sync(&mut self, want: bool) {
        self.reap();
        match (&self.child, want) {
            (None, true) if self.retry_at.is_none_or(|t| Instant::now() >= t) => self.start(),
            (Some(_), false) if self.stopping.is_none() => self.request_stop(),
            // Turned back on while stopping: it starts again once gone.
            _ => {}
        }
    }

    fn start(&mut self) {
        let Some(program) = find(&self.dir) else { return };
        let cache = self.dir.join("cache");
        let _ = fs::create_dir_all(&cache);
        use std::os::unix::process::CommandExt;
        let spawned = Command::new(&program)
            .args(args(&self.name, &cache, pulse_available()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            // Its own group: the pad's chords and Ctrl+C don't reach it.
            .process_group(0)
            .spawn();
        match spawned {
            Ok(child) => {
                let _ = fs::write(self.dir.join(PID_FILE), child.id().to_string());
                self.child = Some(child);
            }
            Err(e) => {
                eprintln!("convergence: can't start {}: {e}", program.display());
                self.failed();
            }
        }
    }

    fn request_stop(&mut self) {
        if let Some(c) = &self.child {
            unsafe { kill(c.id() as i32, SIGINT) };
            self.stopping = Some(Instant::now() + STOP_GRACE);
        }
    }

    /// Forget a process that quit; kill one that outstays its stop.
    fn reap(&mut self) {
        let Some(c) = self.child.as_mut() else { return };
        match c.try_wait() {
            Ok(None) => {
                if self.stopping.is_some_and(|t| Instant::now() >= t) {
                    let _ = c.kill();
                    let _ = c.wait();
                } else {
                    return;
                }
            }
            Ok(Some(status)) if self.stopping.is_none() => {
                eprintln!("convergence: spotifyd quit by itself ({status})");
                self.failed();
            }
            _ => {}
        }
        if self.stopping.take().is_some() {
            self.failures = 0;
            self.retry_at = None;
        }
        self.child = None;
        let _ = fs::remove_file(self.dir.join(PID_FILE));
    }

    /// Wait longer after each failure (30 s, 1 min… up to 5 min).
    fn failed(&mut self) {
        self.failures += 1;
        let wait = Duration::from_secs(30 * u64::from(self.failures.min(10)));
        self.retry_at = Some(Instant::now() + wait);
    }

    /// Stop now (the shell quits): waits for it, briefly.
    pub fn shutdown(&mut self) {
        if self.child.is_some() && self.stopping.is_none() {
            self.request_stop();
        }
        while self.child.is_some() {
            self.reap();
            if self.child.is_some() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Stop the receiver a previous run left behind, if the PID file still
/// names one of our spotifyd processes.
fn stop_stale(dir: &Path) {
    let pid_file = dir.join(PID_FILE);
    let Some(pid) = fs::read_to_string(&pid_file).ok().and_then(|s| s.trim().parse::<i32>().ok()) else { return };
    let _ = fs::remove_file(&pid_file);
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
    if pid > 1 && exe.is_some_and(|e| e.file_name().is_some_and(|n| n.to_string_lossy().starts_with(PROGRAM))) {
        unsafe { kill(pid, SIGINT) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("convergence-spotify-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn release_for_this_machine() {
        let body = br#"{"tag_name": "v0.4.2", "assets": [
            {"name": "spotifyd-linux-aarch64-full.tar.gz", "size": 5, "digest": "sha256:AA", "browser_download_url": "https://x/arm"},
            {"name": "spotifyd-linux-x86_64-slim.tar.gz", "size": 6, "digest": "sha256:BB", "browser_download_url": "https://x/slim"},
            {"name": "spotifyd-linux-x86_64-full.tar.gz", "size": 7, "digest": "sha256:CC", "browser_download_url": "https://x/full"}]}"#;
        let r = parse_release(body, "x86_64").unwrap();
        assert_eq!(r, Release { version: "0.4.2".into(), url: "https://x/full".into(), size: 7, sha256: "cc".into() });
        assert_eq!(parse_release(body, "aarch64").unwrap().url, "https://x/arm");
        assert!(parse_release(body, "arm").is_err(), "no armv7 build in this release");
        assert!(parse_release(body, "riscv64").is_err());
    }

    #[test]
    fn command_line() {
        let a = args("Salon", Path::new("/c"), true);
        assert_eq!(
            a,
            ["--no-daemon", "--device-name=Salon", "--device-type=tv", "--cache-path=/c", "--no-audio-cache", "--backend=pulseaudio"]
        );
        assert!(!args("Salon", Path::new("/c"), false).iter().any(|x| x.starts_with("--backend")));
    }

    /// A fake spotifyd (a shell script): started while wanted, stopped
    /// when not, restarted later after quitting by itself.
    #[test]
    fn runs_only_while_wanted() {
        let dir = tmp("run");
        let program = dir.join(PROGRAM);
        fs::write(&program, "#!/bin/sh\nexec sleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find(&dir), Some(program.clone()));

        let mut r = Receiver::new(dir.clone(), "  ");
        assert_eq!(r.name, "Convergence");
        r.sync(false);
        assert!(!r.is_running());
        r.sync(true);
        assert!(r.is_running());
        let pid = r.child.as_ref().unwrap().id();
        assert_eq!(fs::read_to_string(dir.join(PID_FILE)).unwrap(), pid.to_string());
        r.sync(true);
        assert_eq!(r.child.as_ref().unwrap().id(), pid, "kept running");

        // An app opens: SIGINT, gone within the grace period.
        r.sync(false);
        assert!(!r.is_running());
        let until = Instant::now() + Duration::from_secs(3);
        while r.child.is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            r.sync(false);
        }
        assert!(r.child.is_none());
        assert!(!dir.join(PID_FILE).exists());

        // Back home: started again at once (a stop isn't a failure).
        r.sync(true);
        assert!(r.is_running());

        // It dies by itself: not restarted straight away.
        unsafe { kill(r.child.as_ref().unwrap().id() as i32, 9) };
        std::thread::sleep(Duration::from_millis(100));
        r.sync(true);
        assert!(!r.is_running() && r.retry_at.is_some());
        r.shutdown();
        fs::remove_dir_all(dir).unwrap();
    }

    /// Downloads the real thing: `cargo test -- --ignored spotify`.
    #[test]
    #[ignore]
    fn online_install() {
        let dir = tmp("online");
        let rel = latest().unwrap();
        install(&dir, &rel).unwrap();
        assert_eq!(installed_version(&dir), Some(rel.version.clone()));
        let out = Command::new(dir.join(PROGRAM)).arg("--version").output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains(&rel.version));
        assert!(!dir.join(".staging").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn installed_version_needs_the_program() {
        let dir = tmp("version");
        assert_eq!(installed_version(&dir), None);
        fs::write(dir.join(VERSION_FILE), "0.4.2\n").unwrap();
        assert_eq!(installed_version(&dir), None);
        fs::write(dir.join(PROGRAM), "").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join(PROGRAM), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(installed_version(&dir).as_deref(), Some("0.4.2"));
        fs::remove_dir_all(dir).unwrap();
    }
}
