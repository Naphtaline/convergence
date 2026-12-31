//! Over a web app while it starts: its splash stays in front until its page
//! shows something.
//!
//! Chromium opens its window at once, white, and leaves it so until the site
//! answers: a flash, on a TV in the dark. No option of its own avoids it. So
//! a window over everything mirrors the launcher's (where the splash is
//! drawn, now hidden behind the app) meanwhile. The Composite extension keeps
//! the pictures of both hidden windows: the launcher's is copied from there,
//! the app's looked at.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::xproto::{
    ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, ImageFormat, SubwindowMode, Window, WindowClass,
};

use crate::wmclose::Conn;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A page still blank by then is shown as it is: one being loaded, and one
/// brought back (already loaded: plain for good, then).
pub const LOADING: Duration = Duration::from_secs(10);
pub const BACK: Duration = Duration::from_millis(1200);
const FRAME: Duration = Duration::from_millis(16);
/// How often the app's window is looked at.
const LOOK: Duration = Duration::from_millis(60);
/// Lines of it looked at.
const LINES: u32 = 48;

pub struct Curtain {
    /// The app's process group, once it is started.
    pgid: Arc<AtomicI32>,
    up: Arc<AtomicBool>,
}

impl Curtain {
    /// To call before the app is started. `toolbar`: the app has one, which
    /// isn't the page. `None`: no X display, no Composite.
    pub fn start(longest: Duration, toolbar: bool) -> Option<Curtain> {
        std::env::var_os("DISPLAY")?;
        let (conn, screen) = x11rb::connect(None).ok()?;
        let hung = hang(&conn, screen).ok()?;
        let curtain = Curtain { pgid: Arc::new(AtomicI32::new(0)), up: Arc::new(AtomicBool::new(true)) };
        let (pgid, up) = (curtain.pgid.clone(), curtain.up.clone());
        // (The connection ends with the thread, and the window with it.)
        let run = move || {
            let _ = run(&conn, screen, &hung, (longest, toolbar), &pgid, &up);
            up.store(false, Ordering::Relaxed);
        };
        thread::Builder::new().name("curtain".into()).spawn(run).ok()?;
        Some(curtain)
    }

    pub fn over(&self, pgid: Option<i32>) {
        self.pgid.store(pgid.unwrap_or(0), Ordering::Relaxed);
    }

    pub fn up(&self) -> bool {
        self.up.load(Ordering::Relaxed)
    }
}

impl Drop for Curtain {
    fn drop(&mut self) {
        self.up.store(false, Ordering::Relaxed);
    }
}

struct Hung {
    window: Window,
    /// The launcher's.
    own: Window,
    gc: u32,
    size: (u16, u16),
}

fn hang(conn: &Conn, screen: usize) -> Res<Hung> {
    let s = &conn.setup().roots[screen];
    conn.composite_query_version(0, 4)?.reply()?;
    let own = crate::wmclose::own_window(conn, s.root).ok_or("no window")?;
    let geo = conn.get_geometry(own)?.reply()?;
    if geo.depth != s.root_depth {
        return Err("launcher window of another depth".into());
    }
    let at = conn.translate_coordinates(own, s.root, 0, 0)?.reply()?;
    conn.composite_redirect_window(own, Redirect::AUTOMATIC)?.check()?;
    // No pointer over it, like over the splash.
    let (dot, cursor) = (conn.generate_id()?, conn.generate_id()?);
    conn.create_pixmap(1, dot, s.root, 1, 1)?;
    let blank = conn.generate_id()?;
    conn.create_gc(blank, dot, &CreateGCAux::new().foreground(0))?;
    conn.poly_fill_rectangle(dot, blank, &[x11rb::protocol::xproto::Rectangle { x: 0, y: 0, width: 1, height: 1 }])?;
    conn.create_cursor(cursor, dot, dot, 0, 0, 0, 0, 0, 0, 0, 0)?;
    // No background: nothing is drawn before the first copy.
    let aux = CreateWindowAux::new().override_redirect(1).cursor(cursor).event_mask(EventMask::NO_EVENT);
    let (window, gc) = (conn.generate_id()?, conn.generate_id()?);
    let (w, h) = (geo.width, geo.height);
    conn.create_window(s.root_depth, window, s.root, at.dst_x, at.dst_y, w, h, 0, WindowClass::INPUT_OUTPUT, s.root_visual, &aux)?;
    conn.create_gc(gc, window, &CreateGCAux::new().graphics_exposures(0).subwindow_mode(SubwindowMode::INCLUDE_INFERIORS))?;
    conn.map_window(window)?;
    let hung = Hung { window, own, gc, size: (w, h) };
    mirror(conn, &hung)?;
    Ok(hung)
}

/// The launcher's picture, copied over the app.
fn mirror(conn: &Conn, h: &Hung) -> Res<()> {
    let pixmap = conn.generate_id()?;
    conn.composite_name_window_pixmap(h.own, pixmap)?.check()?;
    conn.copy_area(pixmap, h.window, h.gc, 0, 0, 0, 0, h.size.0, h.size.1)?;
    conn.free_pixmap(pixmap)?;
    // Waited for: no more copies than the X server can take.
    conn.get_input_focus()?.reply()?;
    Ok(())
}

fn run(conn: &Conn, screen: usize, hung: &Hung, (longest, toolbar): (Duration, bool), pgid: &AtomicI32, up: &AtomicBool) -> Res<()> {
    let root = conn.setup().roots[screen].root;
    let start = Instant::now();
    let mut looked = start;
    let mut app = None;
    let mut seen = 0;
    while up.load(Ordering::Relaxed) && start.elapsed() < longest {
        let t = Instant::now();
        mirror(conn, hung)?;
        let group = pgid.load(Ordering::Relaxed);
        if group > 0 && looked.elapsed() >= LOOK {
            looked = t;
            // Looked for again each time: Chromium may replace its window.
            let found = crate::wmclose::app_window(conn, root, Some(group), None);
            if found != app {
                (app, seen) = (found, 0);
                if let Some(w) = found {
                    let _ = conn.composite_redirect_window(w, Redirect::AUTOMATIC)?.check();
                }
            }
            // Twice in a row: not a picture half drawn.
            seen = if app.is_some_and(|w| shows_something(conn, w, toolbar).unwrap_or(false)) { seen + 1 } else { 0 };
            if seen >= 2 {
                break;
            }
        }
        thread::sleep(FRAME.saturating_sub(t.elapsed()));
    }
    Ok(())
}

/// Whether the page in window `w` is more than a plain colour.
fn shows_something(conn: &Conn, w: Window, toolbar: bool) -> Res<bool> {
    let geo = conn.get_geometry(w)?.reply()?;
    let pixmap = conn.generate_id()?;
    conn.composite_name_window_pixmap(w, pixmap)?.check()?;
    let top = if toolbar { geo.height as u32 / 5 } else { 0 };
    let height = geo.height as u32 - top;
    let mut data = Vec::new();
    let mut lines = Vec::new();
    for i in 0..LINES {
        let y = (top + height * i / LINES) as i16;
        lines.push(conn.get_image(ImageFormat::Z_PIXMAP, pixmap, 0, y, geo.width, 1, !0)?);
    }
    for line in lines {
        data.extend(line.reply()?.data);
    }
    conn.free_pixmap(pixmap)?;
    Ok(!plain(&data))
}

/// All of (nearly) the same colour? `data`: 4 bytes a pixel, the last unused.
fn plain(data: &[u8]) -> bool {
    let Some(first) = data.get(..3) else { return true };
    data.chunks_exact(4).all(|p| p[..3].iter().zip(first).all(|(a, b)| a.abs_diff(*b) <= 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_pages_are_told_from_drawn_ones() {
        let mut page = [255, 255, 255, 0].repeat(1000);
        assert!(plain(&page));
        page[2000] = 250; // a hint of colour
        assert!(plain(&page));
        page[2000] = 40;
        assert!(!plain(&page));
        assert!(plain(&[]));
    }
}
