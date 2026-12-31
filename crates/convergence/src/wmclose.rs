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
    delivered(&conn)?;
    Ok(asked)
}

/// Wait until the X server has handled what was sent. Without it, closing the
/// connection right after a message may lose the message.
fn delivered(conn: &Conn) -> Result<(), Box<dyn std::error::Error>> {
    conn.get_input_focus()?.reply()?;
    Ok(())
}

/// Process group of `pid`, from `/proc/<pid>/stat` (5th field, after the command name).
pub(crate) fn process_group(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// Minimize the windows of process group `pgid` (an app kept open in the
/// background), so that they never show between two other apps; whether there
/// was one. [`activate_app`] brings them back.
pub fn minimize(pgid: i32) -> bool {
    let run = || -> Result<bool, Box<dyn std::error::Error>> {
        std::env::var_os("DISPLAY").ok_or("no display")?;
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atoms = atoms(&conn)?;
        let change_state = conn.intern_atom(false, b"WM_CHANGE_STATE")?.reply()?.atom;
        let mut found = false;
        for w in top_windows(&conn, root, atoms.0)? {
            if pid_of(&conn, w, atoms.1).is_some_and(|pid| process_group(pid as i32) == Some(pgid)) {
                const ICONIC: u32 = 3;
                let msg = ClientMessageEvent::new(32, w, change_state, [ICONIC, 0, 0, 0, 0]);
                conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, msg)?;
                found = true;
            }
        }
        delivered(&conn)?;
        Ok(found)
    };
    run().unwrap_or(false)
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
        delivered(conn)
    });
    sent.unwrap_or(0) > 0
}

pub(crate) type Conn = x11rb::rust_connection::RustConnection;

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

// ── the "Quit this app?" question ───────────────────────────────────────

/// What is on screen (the app), half size, for the question's background.
pub fn screenshot() -> Option<eframe::egui::ColorImage> {
    use x11rb::protocol::xproto::ImageFormat;
    std::env::var_os("DISPLAY")?;
    let (conn, screen) = x11rb::connect(None).ok()?;
    let s = &conn.setup().roots[screen];
    let (x, y, w, h) = screen_area()?;
    let (w, h) = (w.min(u16::MAX as u32) as u16, h.min(u16::MAX as u32) as u16);
    // 24/32-bit TrueColor only (every TV box): BGRX bytes.
    if s.root_depth < 24 {
        return None;
    }
    let img = conn
        .get_image(ImageFormat::Z_PIXMAP, s.root, x as i16, y as i16, w, h, !0)
        .ok()?
        .reply()
        .ok()?;
    half_size(&img.data, w as usize, h as usize)
}

/// A `w`×`h` BGRX image (X's Z pixmap, 24/32 bits), at half size.
pub(crate) fn half_size(data: &[u8], w: usize, h: usize) -> Option<eframe::egui::ColorImage> {
    let stride = data.len() / h.max(1);
    if stride < w * 4 || w < 2 || h < 2 {
        return None;
    }
    let (hw, hh) = (w / 2, h / 2);
    let mut rgba = Vec::with_capacity(hw * hh * 4);
    for yy in 0..hh {
        let row = &data[yy * 2 * stride..];
        for xx in 0..hw {
            let p = &row[xx * 8..xx * 8 + 4];
            rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Some(eframe::egui::ColorImage::from_rgba_unmultiplied([hw, hh], &rgba))
}

/// The launcher's own window.
pub(crate) fn own_window(conn: &Conn, root: Window) -> Option<Window> {
    let atoms = atoms(conn).ok()?;
    let me = std::process::id();
    top_windows(conn, root, atoms.0).ok()?.into_iter().find(|w| pid_of(conn, *w, atoms.1) == Some(me))
}

/// The app's biggest window on screen: owned by a process of group `pgid`,
/// else titled `title` (an app that handed over, like Steam).
pub(crate) fn app_window(conn: &Conn, root: Window, pgid: Option<i32>, title: Option<&str>) -> Option<Window> {
    use x11rb::protocol::xproto::MapState;
    let atoms = atoms(conn).ok()?;
    let me = std::process::id();
    let mut best = None;
    let mut best_area = 0u32;
    for w in top_windows(conn, root, atoms.0).ok()? {
        let ours = match pid_of(conn, w, atoms.1) {
            Some(pid) if pid == me => false,
            Some(pid) if pgid.is_some() && process_group(pid as i32) == pgid => true,
            _ => title.is_some_and(|t| title_of(conn, w, atoms.2, atoms.3).contains(t)),
        };
        if !ours {
            continue;
        }
        let Some(attrs) = conn.get_window_attributes(w).ok().and_then(|c| c.reply().ok()) else { continue };
        let Some(geo) = conn.get_geometry(w).ok().and_then(|c| c.reply().ok()) else { continue };
        let area = geo.width as u32 * geo.height as u32;
        if attrs.map_state == MapState::VIEWABLE && area > best_area {
            best = Some(w);
            best_area = area;
        }
    }
    best
}

/// Bring the launcher in front of the app (to ask the question).
pub fn raise_own() {
    let me = std::process::id();
    let _ = activate_where(|conn, w, atoms| pid_of(conn, w, atoms.1) == Some(me));
}

/// Back to the app: its windows in front, with the keyboard (process group
/// `pgid`, or titled `title` for an app that handed over, like Steam).
pub fn activate_app(pgid: Option<i32>, title: Option<&str>) {
    let me = std::process::id();
    let found = activate_where(|conn, w, atoms| match pid_of(conn, w, atoms.1) {
        Some(pid) if pid == me => false,
        Some(pid) if pgid.is_some() && process_group(pid as i32) == pgid => true,
        _ => title.is_some_and(|t| title_of(conn, w, atoms.2, atoms.3).contains(t)),
    });
    if !found.unwrap_or(false) {
        // Not found (a window that doesn't say its process): step aside,
        // the keyboard going to the window under the pointer (the app).
        let _ = lower_own();
    }
}

fn lower_own() -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::protocol::xproto::{ConfigureWindowAux, StackMode};
    let me = std::process::id();
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atoms = atoms(&conn)?;
    for w in top_windows(&conn, root, atoms.0)? {
        if pid_of(&conn, w, atoms.1) == Some(me) {
            conn.configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::BELOW))?;
        }
    }
    use x11rb::protocol::xproto::InputFocus;
    conn.set_input_focus(InputFocus::POINTER_ROOT, InputFocus::POINTER_ROOT, x11rb::CURRENT_TIME)?.check()?;
    Ok(())
}

/// (_NET_CLIENT_LIST, _NET_WM_PID, _NET_WM_NAME, UTF8_STRING, _NET_ACTIVE_WINDOW)
type Atoms = (u32, u32, u32, u32, u32);

fn atoms(conn: &Conn) -> Result<Atoms, Box<dyn std::error::Error>> {
    let atom = |name: &[u8]| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(conn.intern_atom(false, name)?.reply()?.atom)
    };
    Ok((
        atom(b"_NET_CLIENT_LIST")?,
        atom(b"_NET_WM_PID")?,
        atom(b"_NET_WM_NAME")?,
        atom(b"UTF8_STRING")?,
        atom(b"_NET_ACTIVE_WINDOW")?,
    ))
}

/// Raise and focus the windows `pick` chooses; whether there was one.
fn activate_where(pick: impl Fn(&Conn, Window, Atoms) -> bool) -> Result<bool, Box<dyn std::error::Error>> {
    use x11rb::protocol::xproto::{ConfigureWindowAux, InputFocus, StackMode};
    std::env::var_os("DISPLAY").ok_or("no display")?;
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atoms = atoms(&conn)?;
    let mut last = None;
    for w in top_windows(&conn, root, atoms.0)? {
        if pick(&conn, w, atoms) {
            conn.configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
            last = Some(w);
        }
    }
    let Some(w) = last else { return Ok(false) };
    // A window manager focuses on _NET_ACTIVE_WINDOW (source 2: a pager,
    // which it obeys); without one, focus it directly.
    let msg = ClientMessageEvent::new(32, w, atoms.4, [2, x11rb::CURRENT_TIME, 0, 0, 0]);
    conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, msg)?;
    // Checked: waits for the server, so the focus is set before we go on.
    let focused = conn.set_input_focus(InputFocus::PARENT, w, x11rb::CURRENT_TIME)?.check();
    if focused.is_err() {
        // A minimized window can't have the focus yet: the window manager
        // gives it along with the window. Any other failure is one.
        use x11rb::protocol::xproto::MapState;
        if conn.get_window_attributes(w)?.reply()?.map_state == MapState::VIEWABLE {
            conn.set_input_focus(InputFocus::PARENT, w, x11rb::CURRENT_TIME)?.check()?;
        }
    }
    Ok(true)
}

/// The windows the window manager lists; without one, the mapped
/// top-level windows.
fn top_windows(conn: &Conn, root: Window, client_list: u32) -> Result<Vec<Window>, Box<dyn std::error::Error>> {
    use x11rb::protocol::xproto::MapState;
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
    Ok(windows)
}

fn pid_of(conn: &Conn, w: Window, wm_pid: u32) -> Option<u32> {
    conn.get_property(false, w, wm_pid, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?.value32()?.next()
}

fn title_of(conn: &Conn, w: Window, net_name: u32, utf8: u32) -> String {
    let get = |prop: u32, ty: u32| {
        conn.get_property(false, w, prop, ty, 0, 1024).ok().and_then(|c| c.reply().ok()).map(|r| r.value).unwrap_or_default()
    };
    let mut title = get(net_name, utf8);
    if title.is_empty() {
        title = get(AtomEnum::WM_NAME.into(), AtomEnum::STRING.into());
    }
    String::from_utf8_lossy(&title).into_owned()
}
