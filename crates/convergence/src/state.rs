//! State shared between the UI thread, the gamepad thread and the IPC thread.

use std::sync::Mutex;
use std::time::Duration;

use convergence_core::input::{Mode, UiAction};
use convergence_core::ipc::Command;
use convergence_core::supervisor::Supervisor;

pub struct Shared {
    /// What the controller currently drives.
    pub mode: Mutex<Mode>,
    pub supervisor: Mutex<Supervisor>,
}

impl Shared {
    pub fn new() -> Self {
        // Close windows cleanly first (keeps web app logins), signals after 5 s.
        let supervisor = Supervisor::new().with_close_hook(Box::new(crate::wmclose::request_close), Duration::from_secs(5));
        Shared { mode: Mutex::new(Mode::Launcher), supervisor: Mutex::new(supervisor) }
    }

    pub fn set_mode(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    /// Close the foreground app (if any) and give the pad back to the launcher.
    /// Callable from any thread.
    pub fn go_home(&self) {
        self.supervisor.lock().unwrap().stop();
        self.set_mode(Mode::Launcher);
    }
}

/// Messages to the UI thread.
#[derive(Debug)]
pub enum UiEvent {
    Action(UiAction),
    /// The foreground app was closed by the home chord / `convergence home`.
    Home,
    Ipc(Command),
    PadConnected(String),
    PadDisconnected,
    BridgeUnavailable(String),
    /// Result of an extension check / install started from the settings screen.
    Extension(crate::ui::settings::ExtEvent),
    /// A machine translation of a language file ended.
    Translated { code: String, result: Result<crate::translate::Summary, String> },
}
