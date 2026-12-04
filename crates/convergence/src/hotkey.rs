//! Keyboard "home" key: Escape on a real keyboard closes the foreground app.
//!
//! While an app is open the launcher window is hidden, so it gets no key
//! events. Instead this thread listens to XInput2 *raw* key events on the
//! root window: they reach us whatever window has the focus, without grabbing
//! the key (the app still sees it, which doesn't matter since it is closed).
//!
//! The gamepad's B button is turned into Escape by our own uinput keyboard,
//! so presses coming from "Convergence virtual …" devices are ignored —
//! otherwise B would close the app instead of going back.
//!
//! X11 only (the shipped session is X11); on Wayland this is a no-op and
//! `convergence home` bound in the compositor remains the way.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;

use convergence_core::input::Mode;
use eframe::egui;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _, DeviceId, EventMask, XIEventMask};
use x11rb::protocol::Event;

use crate::state::{Shared, UiEvent};

/// X keycode of Escape (evdev KEY_ESC = 1, X keycodes are evdev + 8).
const X_KEY_ESCAPE: u32 = 9;
/// XIAllMasterDevices: raw events still carry the physical device in `sourceid`.
const ALL_MASTER_DEVICES: DeviceId = 1;
/// Name prefix of the virtual devices created in `convergence_core::uinput`.
const VIRTUAL_PREFIX: &str = "Convergence virtual";

pub fn spawn(shared: Arc<Shared>, tx: Sender<UiEvent>, ctx: egui::Context) {
    if std::env::var_os("DISPLAY").is_none() {
        return;
    }
    let r = thread::Builder::new().name("hotkey".into()).spawn(move || {
        if let Err(e) = run(&shared, &tx, &ctx) {
            eprintln!("convergence: Escape hotkey unavailable: {e}");
        }
    });
    if let Err(e) = r {
        eprintln!("convergence: cannot start hotkey thread: {e}");
    }
}

fn run(shared: &Shared, tx: &Sender<UiEvent>, ctx: &egui::Context) -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    // 2.1+ delivers raw events to the root window even while another client grabs the keyboard.
    let v = conn.xinput_xi_query_version(2, 2)?.reply()?;
    if (v.major_version, v.minor_version) < (2, 1) {
        return Err(format!("XInput {}.{} too old", v.major_version, v.minor_version).into());
    }
    conn.xinput_xi_select_events(
        root,
        &[EventMask { deviceid: ALL_MASTER_DEVICES, mask: vec![XIEventMask::RAW_KEY_PRESS] }],
    )?
    .check()?;
    conn.flush()?;

    // sourceid → is it one of our virtual devices? Ids get reused after
    // hot-plugging, but the virtual devices live as long as we do.
    let mut is_virtual: HashMap<DeviceId, bool> = HashMap::new();
    loop {
        let Event::XinputRawKeyPress(ev) = conn.wait_for_event()? else { continue };
        if ev.detail != X_KEY_ESCAPE || *shared.mode.lock().unwrap() == Mode::Launcher {
            continue;
        }
        let virt = match is_virtual.get(&ev.sourceid) {
            Some(&v) => v,
            None => {
                let v = device_name(&conn, ev.sourceid).is_some_and(|n| n.starts_with(VIRTUAL_PREFIX));
                is_virtual.insert(ev.sourceid, v);
                v
            }
        };
        if virt {
            continue;
        }
        shared.go_home();
        let _ = tx.send(UiEvent::Home);
        ctx.request_repaint();
    }
}

fn device_name(conn: &impl Connection, id: DeviceId) -> Option<String> {
    let reply = conn.xinput_xi_query_device(id).ok()?.reply().ok()?;
    let info: &xinput::XIDeviceInfo = reply.infos.first()?;
    Some(String::from_utf8_lossy(&info.name).into_owned())
}
