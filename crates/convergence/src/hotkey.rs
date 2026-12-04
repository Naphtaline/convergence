//! Keyboard "home" key: Escape on a real keyboard, in an app, asks whether
//! to quit it (see `ui::Ask`); the app keeps running meanwhile.
//!
//! While an app is open the launcher window is behind it, so it gets no key
//! events. This thread then holds a *passive grab* of Escape on the
//! keyboard: a press comes to us, not to the app, and the question is
//! shown. The grab is released as soon as the launcher is in front again
//! (the question, the home screen), where Escape is the launcher's own key.
//!
//! The gamepad's B reaches apps as Escape too, typed by our uinput keyboard
//! ("Convergence virtual …" devices). The grab catches it like any Escape,
//! so it is handed on: grab released, the same Escape typed again (XTest),
//! grab back.
//!
//! A program holding the whole keyboard (some games) keeps the grab from
//! firing; XInput *raw* events still tell us about the press, so the
//! question shows anyway (the app then sees that Escape too).
//!
//! X11 only (the shipped session is X11); on Wayland this is a no-op and
//! `convergence home` bound in the compositor remains the way.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use convergence_core::input::Mode;
use eframe::egui;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{
    self, ConnectionExt as _, DeviceId, EventMask, GrabMode22, GrabOwner, GrabType, KeyEventFlags, ModifierMask,
    XIEventMask,
};
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, Window, KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use crate::state::{Shared, UiEvent};

/// X keycode of Escape (evdev KEY_ESC = 1, X keycodes are evdev + 8).
const X_KEY_ESCAPE: u8 = 9;
/// XIAllMasterDevices: raw events still carry the physical device in `sourceid`.
const ALL_MASTER_DEVICES: DeviceId = 1;
/// Name prefix of the virtual devices created in `convergence_core::uinput`.
const VIRTUAL_PREFIX: &str = "Convergence virtual";
/// How often the grab follows the mode (app in front or not).
const FOLLOW: Duration = Duration::from_millis(50);
/// How long a raw press waits for the grabbed one before counting alone.
const GRAB_WAIT: Duration = Duration::from_millis(80);
/// After handing B's Escape on: its raw twin is ours, not a keyboard's.
const FORWARD_QUIET: Duration = Duration::from_millis(150);
/// A raw press counts alone only once the grab has been on this long: the
/// Escape that just answered "back to the app" mustn't ask again.
const GRAB_SETTLED: Duration = Duration::from_millis(200);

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
    let in_app = || *shared.mode.lock().unwrap() != Mode::Launcher;
    let ask = || {
        if shared.ask_quit() {
            let _ = tx.send(UiEvent::AskQuit { pad: false });
            ctx.request_repaint();
        }
    };
    let mut grabbed = false;
    let mut grabbed_at = Instant::now();
    // A raw press from a real keyboard in an app, waiting for the grabbed one.
    let mut pending: Option<Instant> = None;
    let mut forwarded_at: Option<Instant> = None;
    let mut next_follow = Instant::now();
    loop {
        if Instant::now() >= next_follow {
            next_follow = Instant::now() + FOLLOW;
            let want = in_app();
            if want != grabbed {
                grabbed = set_grab(&conn, root, want)? && want;
                grabbed_at = Instant::now();
            }
        }
        if pending.is_some_and(|since| since.elapsed() >= GRAB_WAIT) {
            // The grab didn't fire: something else holds the keyboard.
            pending = None;
            ask();
        }
        let Some(event) = conn.poll_for_event()? else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        match event {
            Event::XinputRawKeyPress(ev) => {
                let repeat = u32::from(ev.flags) & u32::from(KeyEventFlags::KEY_REPEAT) != 0;
                let ours = forwarded_at.is_some_and(|t| t.elapsed() < FORWARD_QUIET);
                if ev.detail == u32::from(X_KEY_ESCAPE)
                    && !repeat
                    && !ours
                    && grabbed
                    && grabbed_at.elapsed() >= GRAB_SETTLED
                    && in_app()
                    && !virt(&conn, &mut is_virtual, ev.sourceid)
                {
                    pending = Some(Instant::now());
                }
            }
            // Grabbed: an Escape while an app is in front.
            Event::XinputKeyPress(ev) if ev.detail == u32::from(X_KEY_ESCAPE) => {
                pending = None;
                if virt(&conn, &mut is_virtual, ev.sourceid) {
                    // The pad's B: on to the app.
                    forwarded_at = Some(Instant::now());
                    forward_escape(&conn, root, ev.deviceid)?;
                    continue;
                }
                let repeat = u32::from(ev.flags) & u32::from(KeyEventFlags::KEY_REPEAT) != 0;
                if !repeat {
                    ask();
                }
            }
            _ => {}
        }
    }
}

fn virt(conn: &RustConnection, cache: &mut HashMap<DeviceId, bool>, id: DeviceId) -> bool {
    *cache.entry(id).or_insert_with(|| device_name(conn, id).is_some_and(|n| n.starts_with(VIRTUAL_PREFIX)))
}

/// Grab (`on`) or release Escape on the keyboard; whether it is grabbed.
fn set_grab(conn: &RustConnection, root: Window, on: bool) -> Result<bool, Box<dyn std::error::Error>> {
    let modifiers = [u32::from(ModifierMask::ANY)];
    if !on {
        conn.xinput_xi_passive_ungrab_device(root, X_KEY_ESCAPE.into(), ALL_MASTER_DEVICES, GrabType::KEYCODE, &modifiers)?;
        conn.flush()?;
        return Ok(false);
    }
    let reply = conn
        .xinput_xi_passive_grab_device(
            x11rb::CURRENT_TIME,
            root,
            x11rb::NONE,
            X_KEY_ESCAPE.into(),
            ALL_MASTER_DEVICES,
            GrabType::KEYCODE,
            GrabMode22::ASYNC,
            GrabMode::ASYNC,
            GrabOwner::NO_OWNER,
            &[u32::from(XIEventMask::KEY_PRESS) | u32::from(XIEventMask::KEY_RELEASE)],
            &modifiers,
        )?
        .reply()?;
    // The modifiers listed back are the ones that couldn't be grabbed.
    Ok(reply.modifiers.is_empty())
}

/// Type the grabbed Escape again for the app: grab released, Escape pressed
/// and released (XTest), grab back.
fn forward_escape(conn: &RustConnection, root: Window, master: DeviceId) -> Result<(), Box<dyn std::error::Error>> {
    // The press made the passive grab active (until the key is released).
    conn.xinput_xi_ungrab_device(x11rb::CURRENT_TIME, master)?;
    set_grab(conn, root, false)?;
    conn.xtest_fake_input(KEY_PRESS_EVENT, X_KEY_ESCAPE, x11rb::CURRENT_TIME, root, 0, 0, 0)?;
    conn.xtest_fake_input(KEY_RELEASE_EVENT, X_KEY_ESCAPE, x11rb::CURRENT_TIME, root, 0, 0, 0)?;
    // A round trip: the server has handled both keys before the grab is back.
    conn.get_input_focus()?.reply()?;
    set_grab(conn, root, true)?;
    Ok(())
}

fn device_name(conn: &impl Connection, id: DeviceId) -> Option<String> {
    let reply = conn.xinput_xi_query_device(id).ok()?.reply().ok()?;
    let info: &xinput::XIDeviceInfo = reply.infos.first()?;
    Some(String::from_utf8_lossy(&info.name).into_owned())
}
