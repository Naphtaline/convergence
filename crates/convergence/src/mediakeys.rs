//! Multimedia keys of the keyboard (volume, play / pause…).
//!
//! On a desktop, the desktop environment handles them. The Convergence
//! session has none (X and openbox), so they did nothing. This thread
//! grabs them on the root window:
//!
//! - **Volume up / down / mute**, always: the default output's volume
//!   changes (`wpctl`, else `pactl`, else `amixer`), shown at home as a
//!   toast;
//! - **Play / pause, next, previous, stop**, only while the home screen is
//!   in front: sent over MPRIS to the player there is (Spotify Connect's
//!   spotifyd, once a phone plays on the TV). In an app they are left to
//!   the app, which knows them (YouTube, Kodi…).
//!
//! A key some other program already grabbed (a desktop environment, when
//! Convergence runs in a window) is left to it. X11 only.

use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use convergence_core::input::Mode;
use eframe::egui;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, Keycode, ModMask, Window};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use crate::state::{Shared, UiEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    VolumeUp,
    VolumeDown,
    Mute,
    PlayPause,
    Pause,
    Stop,
    Next,
    Previous,
}

impl Key {
    /// Left to the app in front (only ours at home).
    fn is_player(self) -> bool {
        !matches!(self, Key::VolumeUp | Key::VolumeDown | Key::Mute)
    }
}

/// XF86 keysyms (X11/XF86keysym.h).
const KEYSYMS: &[(u32, Key)] = &[
    (0x1008_FF13, Key::VolumeUp),
    (0x1008_FF11, Key::VolumeDown),
    (0x1008_FF12, Key::Mute),
    (0x1008_FF14, Key::PlayPause), // XF86AudioPlay: the play / pause key
    (0x1008_FF31, Key::Pause),
    (0x1008_FF15, Key::Stop),
    (0x1008_FF17, Key::Next),
    (0x1008_FF16, Key::Previous),
];

/// Volume step, in percent.
const STEP: u32 = 5;
/// How often the player keys' grab follows the mode (home in front or not).
const FOLLOW: Duration = Duration::from_millis(50);
/// A player key held down repeats: one action per press.
const PLAYER_REPEAT: Duration = Duration::from_millis(400);

pub fn spawn(shared: Arc<Shared>, tx: Sender<UiEvent>, ctx: egui::Context) {
    if std::env::var_os("DISPLAY").is_none() {
        return;
    }
    let r = thread::Builder::new().name("mediakeys".into()).spawn(move || {
        if let Err(e) = run(&shared, &tx, &ctx) {
            eprintln!("convergence: multimedia keys unavailable: {e}");
        }
    });
    if let Err(e) = r {
        eprintln!("convergence: cannot start the multimedia keys thread: {e}");
    }
}

fn run(shared: &Shared, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let keys = keycodes(&conn)?;
    let volume: Vec<Keycode> = keys.iter().filter(|(_, k)| !k.is_player()).map(|(c, _)| *c).collect();
    let player: Vec<Keycode> = keys.iter().filter(|(_, k)| k.is_player()).map(|(c, _)| *c).collect();
    for &code in &volume {
        grab(&conn, root, code);
    }
    let at_home = || *shared.mode.lock().unwrap() == Mode::Launcher;
    let osd = crate::osd::spawn();
    let mut player_grabbed = false;
    let mut next_follow = Instant::now();
    let mut last_player: Option<(Key, Instant)> = None;
    loop {
        if Instant::now() >= next_follow {
            next_follow = Instant::now() + FOLLOW;
            let want = at_home();
            if want != player_grabbed {
                for &code in &player {
                    if want {
                        grab(&conn, root, code);
                    } else {
                        conn.ungrab_key(code, root, ModMask::ANY)?;
                    }
                }
                conn.flush()?;
                player_grabbed = want;
            }
        }
        let Some(event) = conn.poll_for_event()? else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        let Event::KeyPress(ev) = event else { continue };
        let Some(&(_, key)) = keys.iter().find(|(c, _)| *c == ev.detail) else { continue };
        if key.is_player() {
            if last_player.is_some_and(|(k, t)| k == key && t.elapsed() < PLAYER_REPEAT) {
                continue;
            }
            last_player = Some((key, Instant::now()));
        }
        let (tx, ctx, osd) = (tx.clone(), ctx.clone(), osd.clone());
        // Commands can take a moment: the next key isn't kept waiting.
        thread::spawn(move || {
            let notice = if key.is_player() { player_key(key) } else { volume_key(key, osd.as_ref()) };
            if let Some(text) = notice {
                let _ = tx.send(UiEvent::Notice(text));
                ctx.request_repaint();
            }
        });
    }
}

/// Every keycode giving one of [`KEYSYMS`] (Play is often on several).
fn keycodes(conn: &RustConnection) -> Result<Vec<(Keycode, Key)>, Box<dyn std::error::Error>> {
    let setup = conn.setup();
    let (min, max) = (setup.min_keycode, setup.max_keycode);
    let map = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
    let per = usize::from(map.keysyms_per_keycode.max(1));
    let mut out = Vec::new();
    for (i, syms) in map.keysyms.chunks(per).enumerate() {
        // The unshifted symbol: XF86AudioPlay's shifted one is Pause.
        if let Some(&(_, key)) = KEYSYMS.iter().find(|(s, _)| Some(s) == syms.first()) {
            out.push((min + i as u8, key));
        }
    }
    Ok(out)
}

/// Grab `code` on the root window, whatever the modifiers. Taken already
/// (a desktop environment): left to its owner.
fn grab(conn: &RustConnection, root: Window, code: Keycode) {
    let r = conn.grab_key(false, root, ModMask::ANY, code, GrabMode::ASYNC, GrabMode::ASYNC);
    if let Ok(cookie) = r {
        let _ = cookie.check();
    }
}

// ── volume ──────────────────────────────────────────────────────────────

/// Change the volume and show it on the slider (`osd`), else say it in a
/// toast (returned).
fn volume_key(key: Key, osd: Option<&std::sync::mpsc::Sender<(u32, bool)>>) -> Option<String> {
    let state = if which("wpctl") {
        wpctl(key)
    } else if which("pactl") {
        pactl(key)
    } else if which("amixer") {
        amixer(key)
    } else {
        return Some(tr!("volume.no_mixer"));
    }?;
    if osd.is_some_and(|o| o.send(state).is_ok()) {
        return None;
    }
    Some(match state {
        (_, true) => tr!("volume.muted"),
        (n, false) => tr!("volume.level", n = n),
    })
}

fn which(program: &str) -> bool {
    convergence_core::launch::find_in_path(program, std::env::var_os("PATH").as_deref()).is_some()
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// PipeWire (WirePlumber); up to 100 %.
fn wpctl(key: Key) -> Option<(u32, bool)> {
    const SINK: &str = "@DEFAULT_AUDIO_SINK@";
    let (up, down) = (format!("{STEP}%+"), format!("{STEP}%-"));
    match key {
        Key::VolumeUp => run_cmd("wpctl", &["set-volume", "-l", "1.0", SINK, &up]),
        Key::VolumeDown => run_cmd("wpctl", &["set-volume", SINK, &down]),
        _ => run_cmd("wpctl", &["set-mute", SINK, "toggle"]),
    }?;
    if key != Key::Mute {
        // Changing the volume turns the sound back on, as on a TV.
        run_cmd("wpctl", &["set-mute", SINK, "0"]);
    }
    parse_wpctl(&run_cmd("wpctl", &["get-volume", SINK])?)
}

/// "Volume: 0.45 [MUTED]" → (45, true).
fn parse_wpctl(out: &str) -> Option<(u32, bool)> {
    let v: f32 = out.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.0).round() as u32, out.contains("[MUTED]")))
}

/// PulseAudio (or PipeWire's Pulse server); up to 100 %.
fn pactl(key: Key) -> Option<(u32, bool)> {
    const SINK: &str = "@DEFAULT_SINK@";
    let get = || parse_pactl_volume(&run_cmd("pactl", &["get-sink-volume", SINK])?);
    match key {
        Key::VolumeUp => {
            let n = (get()? + STEP).min(100);
            run_cmd("pactl", &["set-sink-volume", SINK, &format!("{n}%")])?;
        }
        Key::VolumeDown => {
            run_cmd("pactl", &["set-sink-volume", SINK, &format!("-{STEP}%")])?;
        }
        _ => {
            run_cmd("pactl", &["set-sink-mute", SINK, "toggle"])?;
        }
    }
    if key != Key::Mute {
        run_cmd("pactl", &["set-sink-mute", SINK, "0"]);
    }
    let muted = run_cmd("pactl", &["get-sink-mute", SINK])?.contains("yes");
    Some((get()?, muted))
}

/// "Volume: front-left: 29491 /  45% / … , front-right: …" → 45.
fn parse_pactl_volume(out: &str) -> Option<u32> {
    out.split('/').nth(1)?.trim().trim_end_matches('%').parse().ok()
}

/// ALSA's Master control.
fn amixer(key: Key) -> Option<(u32, bool)> {
    let (up, down) = (format!("{STEP}%+"), format!("{STEP}%-"));
    let out = match key {
        Key::VolumeUp => run_cmd("amixer", &["sset", "Master", &up, "unmute"]),
        Key::VolumeDown => run_cmd("amixer", &["sset", "Master", &down, "unmute"]),
        _ => run_cmd("amixer", &["sset", "Master", "toggle"]),
    }?;
    parse_amixer(&out)
}

/// "  Front Left: Playback 45 [69%] [-21.00dB] [off]" → (69, true).
fn parse_amixer(out: &str) -> Option<(u32, bool)> {
    let line = out.lines().find(|l| l.contains('%'))?;
    let pct = line.split('[').find_map(|p| p.split_once("%]").and_then(|(n, _)| n.parse().ok()))?;
    Some((pct, line.contains("[off]")))
}

// ── players (MPRIS) ─────────────────────────────────────────────────────

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";

/// Not the browsers: at home, they are web apps paused in the background.
fn is_home_player(name: &str) -> bool {
    const BROWSERS: [&str; 5] = ["chrom", "brave", "edge", "vivaldi", "msedge"];
    name.strip_prefix(MPRIS_PREFIX).is_some_and(|n| !BROWSERS.iter().any(|b| n.to_ascii_lowercase().starts_with(b)))
}

/// Send the key to the player playing (else paused, else any).
fn player_key(key: Key) -> Option<String> {
    let method = match key {
        Key::PlayPause => "PlayPause",
        Key::Pause => "Pause",
        Key::Stop => "Stop",
        Key::Next => "Next",
        Key::Previous => "Previous",
        _ => return None,
    };
    let names = run_cmd(
        "dbus-send",
        &["--session", "--print-reply", "--dest=org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus.ListNames"],
    )?;
    let players: Vec<String> = parse_names(&names).into_iter().filter(|n| is_home_player(n)).collect();
    let status = |name: &str| {
        run_cmd(
            "dbus-send",
            &[
                "--session",
                "--print-reply",
                &format!("--dest={name}"),
                "/org/mpris/MediaPlayer2",
                "org.freedesktop.DBus.Properties.Get",
                "string:org.mpris.MediaPlayer2.Player",
                "string:PlaybackStatus",
            ],
        )
        .unwrap_or_default()
    };
    let statuses: Vec<(String, String)> = players.into_iter().map(|p| (status(&p), p)).collect();
    let target = pick_player(&statuses)?;
    run_cmd(
        "dbus-send",
        &[
            "--session",
            "--type=method_call",
            &format!("--dest={target}"),
            "/org/mpris/MediaPlayer2",
            &format!("org.mpris.MediaPlayer2.Player.{method}"),
        ],
    );
    None
}

/// Bus names in `dbus-send --print-reply` output: `string "org.…"` lines.
fn parse_names(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("string \"")?.strip_suffix('"').map(str::to_string))
        .collect()
}

/// (PlaybackStatus reply, bus name) → the player to send the key to.
fn pick_player(players: &[(String, String)]) -> Option<&str> {
    ["\"Playing\"", "\"Paused\""]
        .iter()
        .find_map(|s| players.iter().find(|(status, _)| status.contains(s)))
        .or(players.first())
        .map(|(_, name)| name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_outputs() {
        assert_eq!(parse_wpctl("Volume: 0.45\n"), Some((45, false)));
        assert_eq!(parse_wpctl("Volume: 1.00 [MUTED]\n"), Some((100, true)));
        assert_eq!(parse_wpctl("nothing"), None);
        let pactl = "Volume: front-left: 29491 /  45% / -20.81 dB,   front-right: 29491 /  45% / -20.81 dB\n        balance 0.00\n";
        assert_eq!(parse_pactl_volume(pactl), Some(45));
        let amixer = "Simple mixer control 'Master',0\n  Capabilities: pvolume pswitch\n  Mono: Playback 45 [69%] [-21.00dB] [off]\n";
        assert_eq!(parse_amixer(amixer), Some((69, true)));
        assert_eq!(parse_amixer("  Front Left: Playback 65536 [100%] [on]\n"), Some((100, false)));
    }

    #[test]
    fn players() {
        let names = "method return time=1 sender=org.freedesktop.DBus\n   array [\n      string \"org.freedesktop.DBus\"\n      string \":1.7\"\n      string \"org.mpris.MediaPlayer2.spotifyd.instance42\"\n   ]\n";
        assert_eq!(parse_names(names), ["org.freedesktop.DBus", ":1.7", "org.mpris.MediaPlayer2.spotifyd.instance42"]);
        assert!(is_home_player("org.mpris.MediaPlayer2.spotifyd.instance42"));
        assert!(!is_home_player("org.mpris.MediaPlayer2.chromium.instance1234"));
        assert!(!is_home_player("org.freedesktop.DBus"));
        let reply = |s: &str| format!("method return\n   variant       string \"{s}\"\n");
        let p = |v: &[(&str, &str)]| v.iter().map(|(s, n)| (reply(s), n.to_string())).collect::<Vec<_>>();
        assert_eq!(pick_player(&p(&[("Stopped", "a"), ("Playing", "b"), ("Paused", "c")])), Some("b"));
        assert_eq!(pick_player(&p(&[("Stopped", "a"), ("Paused", "c")])), Some("c"));
        assert_eq!(pick_player(&p(&[("Stopped", "a")])), Some("a"));
        assert_eq!(pick_player(&[]), None);
    }

    #[test]
    fn keysym_kinds() {
        assert!(!Key::Mute.is_player() && Key::PlayPause.is_player());
        assert_eq!(KEYSYMS.len(), 8);
    }
}
