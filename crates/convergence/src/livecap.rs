//! Live picture of the app's window while the launcher is in front of it:
//! behind "Quit YouTube?", and shrinking into its tile when going home.
//!
//! The window is redirected with the Composite extension (automatic: the
//! X server still draws it on screen as usual), so its picture is kept, and
//! keeps playing, once the launcher covers it. A thread reads it about 30
//! times a second, at half size.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};

use crate::wmclose::Conn;

const FRAME: Duration = Duration::from_millis(33);

pub struct LiveCapture {
    frame: Arc<Mutex<Option<egui::ColorImage>>>,
    stop: Arc<AtomicBool>,
    texture: Option<egui::TextureHandle>,
}

impl LiveCapture {
    /// Follow the app's window (process group `pgid`, else titled `title`).
    /// To call while the app is still in front: what is covered before the
    /// redirection isn't kept. `None`: no such window, or no Composite.
    pub fn start(pgid: Option<i32>, title: Option<&str>, ctx: &egui::Context) -> Option<Self> {
        std::env::var_os("DISPLAY")?;
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[screen].root;
        let w = crate::wmclose::app_window(&conn, root, pgid, title)?;
        conn.composite_query_version(0, 4).ok()?.reply().ok()?;
        conn.composite_redirect_window(w, Redirect::AUTOMATIC).ok()?.check().ok()?;
        let frame = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (f, s, ctx) = (Arc::clone(&frame), Arc::clone(&stop), ctx.clone());
        thread::Builder::new().name("live-capture".into()).spawn(move || run(&conn, w, &f, &s, &ctx)).ok()?;
        Some(LiveCapture { frame, stop, texture: None })
    }

    /// The latest picture of the app (the last one once its window is gone).
    pub fn texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if let Some(img) = self.frame.lock().unwrap().take() {
            match &mut self.texture {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.texture = Some(ctx.load_texture("live-app", img, egui::TextureOptions::LINEAR)),
            }
        }
        self.texture.clone()
    }
}

impl Drop for LiveCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(conn: &Conn, w: Window, frame: &Mutex<Option<egui::ColorImage>>, stop: &AtomicBool, ctx: &egui::Context) {
    while !stop.load(Ordering::Relaxed) {
        let t = Instant::now();
        // None: the window is gone (the app closed).
        let Some(img) = grab(conn, w) else { break };
        *frame.lock().unwrap() = Some(img);
        ctx.request_repaint();
        thread::sleep(FRAME.saturating_sub(t.elapsed()));
    }
    // Back to the app: drawn straight to the screen again.
    let _ = conn.composite_unredirect_window(w, Redirect::AUTOMATIC);
    let _ = conn.flush();
}

fn grab(conn: &Conn, w: Window) -> Option<egui::ColorImage> {
    let geo = conn.get_geometry(w).ok()?.reply().ok()?;
    if geo.depth < 24 {
        return None;
    }
    // Named again each time: a resized window gets a new pixmap.
    let pixmap = conn.generate_id().ok()?;
    conn.composite_name_window_pixmap(w, pixmap).ok()?.check().ok()?;
    let img = conn.get_image(ImageFormat::Z_PIXMAP, pixmap, 0, 0, geo.width, geo.height, !0).ok().and_then(|c| c.reply().ok());
    let _ = conn.free_pixmap(pixmap);
    crate::wmclose::half_size(&img?.data, geo.width as usize, geo.height as usize)
}
