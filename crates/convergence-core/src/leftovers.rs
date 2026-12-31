//! Web apps left running by a shell that ended without closing them (crash,
//! killed): nothing would follow them any more, a video could play on with no
//! way to stop it from the TV, and a second Chromium can't use their profile.
//!
//! Only browsers on one of our profiles: other apps (a terminal, a program
//! someone is working in) are left alone.

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use crate::sys;

/// How long they have to close by themselves, then once told to end.
const CLOSE: Duration = Duration::from_secs(3);
const END: Duration = Duration::from_secs(2);

/// Close those using a profile in `profiles_dir`, and wait until they are
/// gone. `close` asks the windows of a process group to close, cleanly (the
/// logins are saved then). How many there were.
pub fn close(profiles_dir: &Path, close: fn(i32) -> bool) -> usize {
    let found = find(profiles_dir);
    let mut left = found.clone();
    let mut wait = |over: Duration| {
        let deadline = Instant::now() + over;
        loop {
            left.retain(|g| sys::group_alive(*g));
            if left.is_empty() || Instant::now() >= deadline {
                return left.clone();
            }
            thread::sleep(Duration::from_millis(30));
        }
    };
    let asked = found.iter().filter(|g| close(**g)).count();
    for group in wait(if asked > 0 { CLOSE } else { Duration::ZERO }) {
        sys::signal_group(group, sys::SIGTERM);
    }
    for group in wait(END) {
        sys::signal_group(group, sys::SIGKILL);
    }
    wait(Duration::from_millis(500));
    found.len()
}

/// Their process groups: each app leads its own (see [`crate::supervisor`]).
fn find(profiles_dir: &Path) -> Vec<i32> {
    let Ok(dir) = fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| is_app(&c, profiles_dir)))
        .filter(|pid| group_of(*pid) == Some(*pid))
        .collect()
}

/// `cmdline`: arguments separated by NUL, or by spaces once Chromium has
/// rewritten them. The browser itself, not its helpers (`--type=renderer`…),
/// which it ends.
fn is_app(cmdline: &[u8], profiles_dir: &Path) -> bool {
    let line = String::from_utf8_lossy(cmdline).replace('\0', " ");
    // (With the "/": a folder in it, whatever its name.)
    line.contains(&format!(" --user-data-dir={}/", profiles_dir.display())) && !line.contains(" --type=")
}

/// From `/proc/<pid>/stat` (5th field, after the command name).
fn group_of(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(2)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    #[test]
    fn only_browsers_on_our_profiles() {
        let ours = Path::new("/home/tv/.local/share/convergence/profiles");
        let line = |args: &[&str]| args.join("\0").into_bytes();
        let profile = "--user-data-dir=/home/tv/.local/share/convergence/profiles/youtube";
        assert!(is_app(&line(&["/usr/lib/chromium/chromium", profile, "--kiosk", ""]), ours));
        let spaces = format!("/usr/lib/chromium/chromium --no-pings {profile} --kiosk\0");
        assert!(is_app(spaces.as_bytes(), ours), "as Chromium rewrites it");
        assert!(!is_app(&line(&["chromium", "--type=renderer", profile]), ours), "a helper");
        assert!(!is_app(format!("chromium --type=gpu-process {profile}").as_bytes(), ours), "a helper");
        assert!(!is_app(&line(&["chromium", "--user-data-dir=/home/tv/.config/chromium"]), ours), "someone's browser");
        assert!(!is_app(&line(&["chromium"]), ours));
        assert!(!is_app(&line(&["claude-desktop"]), ours));
        assert!(!is_app(b"", ours));
    }

    #[test]
    fn closes_the_app_left_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("conv-left-{}", std::process::id()));
        let start = |arg: String| {
            // (`sh` keeps the extra argument in its command line.)
            Command::new("sh").args(["-c", "sleep 30; true", "app", &arg]).process_group(0).spawn().unwrap()
        };
        let mut app = start(format!("--user-data-dir={}", dir.join("a").display()));
        let mut other = start("--user-data-dir=/elsewhere/a".into());
        // Reaped as it ends, like by init.
        let reaper = thread::spawn(move || app.wait().unwrap());
        thread::sleep(Duration::from_millis(100));
        assert_eq!(close(&dir, |_| false), 1);
        assert!(!reaper.join().unwrap().success());
        assert!(other.try_wait().unwrap().is_none(), "left alone");
        assert_eq!(close(&dir, |_| false), 0);
        sys::signal_group(other.id() as i32, sys::SIGKILL);
        other.wait().unwrap();
    }
}
