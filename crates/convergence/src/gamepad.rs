//! Gamepad thread: reads every controller with gilrs, feeds the core
//! [`Router`], and dispatches its output to the UI or to the virtual
//! keyboard/mouse (when an app is in the foreground).
//!
//! It runs independently of the UI so the home chord works even while the
//! launcher window is hidden behind a full-screen app.

use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use convergence_core::input::{Mode, Output, PadButton, Router, UiAction};
use convergence_core::uinput::VirtualInput;
use eframe::egui;
use gilrs::{Axis, Button, EventType, GamepadId, Gilrs};

use crate::state::{Shared, UiEvent};

pub fn spawn(shared: Arc<Shared>, tx: Sender<UiEvent>, ctx: egui::Context) {
    let r = thread::Builder::new().name("gamepad".into()).spawn(move || run(shared, tx, ctx));
    if let Err(e) = r {
        eprintln!("convergence: cannot start gamepad thread: {e}");
    }
}

fn map_button(b: Button) -> Option<PadButton> {
    // gilrs: LeftTrigger = LB (bumper), LeftTrigger2 = LT (analog trigger).
    Some(match b {
        Button::South => PadButton::South,
        Button::East => PadButton::East,
        Button::West => PadButton::West,
        Button::North => PadButton::North,
        Button::LeftTrigger => PadButton::LeftBumper,
        Button::RightTrigger => PadButton::RightBumper,
        Button::LeftTrigger2 => PadButton::LeftTrigger,
        Button::RightTrigger2 => PadButton::RightTrigger,
        Button::Select => PadButton::Select,
        Button::Start => PadButton::Start,
        Button::Mode => PadButton::Mode,
        Button::LeftThumb => PadButton::LeftThumb,
        Button::RightThumb => PadButton::RightThumb,
        Button::DPadUp => PadButton::DPadUp,
        Button::DPadDown => PadButton::DPadDown,
        Button::DPadLeft => PadButton::DPadLeft,
        Button::DPadRight => PadButton::DPadRight,
        _ => return None,
    })
}

fn run(shared: Arc<Shared>, tx: Sender<UiEvent>, ctx: egui::Context) {
    let mut gilrs = match Gilrs::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("convergence: gamepad support unavailable: {e}");
            return;
        }
    };
    for (_, pad) in gilrs.gamepads() {
        let _ = tx.send(UiEvent::PadConnected(pad.name().to_string()));
    }
    ctx.request_repaint();

    let mut router = Router::default();
    let mut virt: Option<VirtualInput> = None;
    let mut virt_failed = false;
    let mut active: Option<GamepadId> = None;

    loop {
        let now = Instant::now();
        let mut out: Vec<Output> = Vec::new();

        // Follow the mode chosen by the UI (launcher vs. app in foreground).
        let wanted = *shared.mode.lock().unwrap();
        if wanted != router.mode() {
            out.extend(router.set_mode(wanted));
            if matches!(wanted, Mode::Keyboard { .. }) && virt.is_none() && !virt_failed {
                match VirtualInput::create() {
                    Ok(v) => virt = Some(v),
                    Err(e) => {
                        virt_failed = true;
                        let _ = tx.send(UiEvent::BridgeUnavailable(format!("/dev/uinput : {e}")));
                        ctx.request_repaint();
                    }
                }
            }
        }

        while let Some(ev) = gilrs.next_event() {
            match ev.event {
                EventType::ButtonPressed(b, _) => {
                    active = Some(ev.id);
                    if let Some(pb) = map_button(b) {
                        out.extend(router.button(pb, true, now));
                    }
                }
                EventType::ButtonReleased(b, _) => {
                    if let Some(pb) = map_button(b) {
                        out.extend(router.button(pb, false, now));
                    }
                }
                EventType::Connected => {
                    let name = gilrs.gamepad(ev.id).name().to_string();
                    let _ = tx.send(UiEvent::PadConnected(name));
                    ctx.request_repaint();
                }
                EventType::Disconnected => {
                    if active == Some(ev.id) {
                        active = None;
                    }
                    if gilrs.gamepads().next().is_none() {
                        let _ = tx.send(UiEvent::PadDisconnected);
                    }
                    ctx.request_repaint();
                }
                _ => {}
            }
        }

        let pad = active
            .filter(|id| gilrs.connected_gamepad(*id).is_some())
            .or_else(|| gilrs.gamepads().next().map(|(id, _)| id));
        let (left, right) = match pad {
            Some(id) => {
                let g = gilrs.gamepad(id);
                (
                    (g.value(Axis::LeftStickX), g.value(Axis::LeftStickY)),
                    (g.value(Axis::RightStickX), g.value(Axis::RightStickY)),
                )
            }
            None => ((0.0, 0.0), (0.0, 0.0)),
        };
        out.extend(router.update(now, left, right));

        if !out.is_empty() {
            dispatch(&out, &shared, &tx, &ctx, &mut virt, &mut router);
        }

        let idle = if router.wants_ticks() { 8 } else { 16 };
        thread::sleep(Duration::from_millis(idle));
    }
}

fn dispatch(
    out: &[Output],
    shared: &Shared,
    tx: &Sender<UiEvent>,
    ctx: &egui::Context,
    virt: &mut Option<VirtualInput>,
    router: &mut Router,
) {
    let mut device = Vec::with_capacity(out.len());
    let mut ui = false;
    for o in out {
        match *o {
            Output::Ui(a) => {
                let _ = tx.send(UiEvent::Action(a));
                ui = true;
            }
            Output::Home => {
                // Release anything held before the app disappears.
                if let Some(v) = virt.as_mut() {
                    let _ = v.send(&device);
                }
                device.clear();
                // In an app: ask first (A quits). Guide again while asking:
                // back to the app, like Escape on a keyboard. Nothing open:
                // home right away.
                if shared.ask_quit() {
                    let _ = tx.send(UiEvent::AskQuit { pad: true });
                } else if shared.is_asking() {
                    let _ = tx.send(UiEvent::Action(UiAction::Back));
                } else {
                    shared.go_home();
                    let _ = tx.send(UiEvent::Home);
                }
                device.extend(router.set_mode(Mode::Launcher));
                ui = true;
            }
            Output::Key { .. } | Output::Motion { .. } => device.push(*o),
        }
    }
    if let Some(v) = virt.as_mut() {
        if let Err(e) = v.send(&device) {
            eprintln!("convergence: uinput write failed: {e}");
        }
    }
    if ui {
        ctx.request_repaint();
    }
}
