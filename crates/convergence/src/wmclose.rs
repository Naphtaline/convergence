//! Clean close of an app: the X11 equivalent of clicking each window's ✕.
//!
//! Every top-level window owned by a process of the app's group gets a
//! `WM_DELETE_WINDOW` message. Chromium then shuts down normally and writes
//! its cookies to disk; when it is just killed, logins made in the last ~30 s
//! (its cookie save interval) are lost.
//!
//! Used as the supervisor's close hook; signals remain the fallback.
//!
//! [`window_titled`] tells whether a window is open, for apps that hand over
//! to an instance already running (Steam's Big Picture).

use std::fs;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window};

/// Returns whether at least one window was asked to close.
pub fn request_close(pgid: i32) -> bool {
    if std::env::var_os("DISPLAY").is_none() {
        return false;
    }
    match close_windows(pgid) {
        Ok(n) => n > 0,
        Err(e) => {
            eprintln!("convergence: clean close unavailable: {e}");
            false
        }
    }
}

fn close_windows(pgid: i32) -> Result<usize, Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atom = |name: &[u8]| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(conn.intern_atom(false, name)?.reply()?.atom)
    };
    let (client_list, wm_pid) = (atom(b"_NET_CLIENT_LIST")?, atom(b"_NET_WM_PID")?);
    let (wm_protocols, wm_delete) = (atom(b"WM_PROTOCOLS")?, atom(b"WM_DELETE_WINDOW")?);

    let windows: Vec<Window> = conn
        .get_property(false, root, client_list, AtomEnum::WINDOW, 0, 4096)?
        .reply()?
        .value32()
        .map(|v| v.collect())
        .unwrap_or_default();

    let mut asked = 0;
    for w in windows {
        let Some(pid) = conn
            .get_property(false, w, wm_pid, AtomEnum::CARDINAL, 0, 1)?
            .reply()?
            .value32()
            .and_then(|mut v| v.next())
        else {
            continue;
        };
        if process_group(pid as i32) != Some(pgid) {
            continue;
        }
        let protocols: Vec<u32> = conn
            .get_property(false, w, wm_protocols, AtomEnum::ATOM, 0, 64)?
            .reply()?
            .value32()
            .map(|v| v.collect())
            .unwrap_or_default();
        if !protocols.contains(&wm_delete) {
            continue;
        }
        let msg = ClientMessageEvent::new(32, w, wm_protocols, [wm_delete, x11rb::CURRENT_TIME, 0, 0, 0]);
        conn.send_event(false, w, EventMask::NO_EVENT, msg)?;
        asked += 1;
    }
    conn.flush()?;
    Ok(asked)
}

/// Process group of `pid`, from `/proc/<pid>/stat` (5th field, after the command name).
fn process_group(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// Is a window whose title contains `part` on screen? (Windows the window
/// manager lists; without one, the mapped top-level windows.)
pub fn window_titled(part: &str) -> bool {
    std::env::var_os("DISPLAY").is_some() && with_titled(part, |_, _| Ok(())).unwrap_or(0) > 0
}

/// Ask the windows whose title contains `part` to close (their ✕).
pub fn close_titled(part: &str) -> bool {
    if std::env::var_os("DISPLAY").is_none() {
        return false;
    }
    let sent = with_titled(part, |conn, w| {
        let atom = |name: &[u8]| -> Result<u32, Box<dyn std::error::Error>> {
            Ok(conn.intern_atom(false, name)?.reply()?.atom)
        };
        let (wm_protocols, wm_delete) = (atom(b"WM_PROTOCOLS")?, atom(b"WM_DELETE_WINDOW")?);
        let msg = ClientMessageEvent::new(32, w, wm_protocols, [wm_delete, x11rb::CURRENT_TIME, 0, 0, 0]);
        conn.send_event(false, w, EventMask::NO_EVENT, msg)?;
        conn.flush()?;
        Ok(())
    });
    sent.unwrap_or(0) > 0
}

type Conn = x11rb::rust_connection::RustConnection;

/// Runs `f` on each window titled `part`; how many there were.
fn with_titled(
    part: &str,
    mut f: impl FnMut(&Conn, Window) -> Result<(), Box<dyn std::error::Error>>,
) -> Result<usize, Box<dyn std::error::Error>> {
    use x11rb::protocol::xproto::MapState;
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atom = |name: &[u8]| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(conn.intern_atom(false, name)?.reply()?.atom)
    };
    let (client_list, net_name, utf8) = (atom(b"_NET_CLIENT_LIST")?, atom(b"_NET_WM_NAME")?, atom(b"UTF8_STRING")?);
    let mut windows: Vec<Window> = conn
        .get_property(false, root, client_list, AtomEnum::WINDOW, 0, 4096)?
        .reply()?
        .value32()
        .map(|v| v.collect())
        .unwrap_or_default();
    if windows.is_empty() {
        for w in conn.query_tree(root)?.reply()?.children {
            if conn.get_window_attributes(w)?.reply()?.map_state == MapState::VIEWABLE {
                windows.push(w);
            }
        }
    }
    let mut n = 0;
    for w in windows {
        let mut title = conn.get_property(false, w, net_name, utf8, 0, 1024)?.reply()?.value;
        if title.is_empty() {
            title = conn.get_property(false, w, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 1024)?.reply()?.value;
        }
        if String::from_utf8_lossy(&title).contains(part) {
            f(&conn, w)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Where the TV picture is, in pixels: the primary monitor (RandR), else
/// the first one, else the whole screen. `(x, y, width, height)`.
pub fn screen_area() -> Option<(i32, i32, u32, u32)> {
    std::env::var_os("DISPLAY")?;
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = &conn.setup().roots[screen];
    let whole = (0, 0, root.width_in_pixels as u32, root.height_in_pixels as u32);
    use x11rb::protocol::randr::ConnectionExt as _;
    let monitors = match conn.randr_get_monitors(root.root, true).ok().and_then(|c| c.reply().ok()) {
        Some(r) => r.monitors,
        None => return Some(whole),
    };
    let m = monitors.iter().find(|m| m.primary).or(monitors.first());
    Some(m.map_or(whole, |m| (m.x as i32, m.y as i32, m.width as u32, m.height as u32)))
}
