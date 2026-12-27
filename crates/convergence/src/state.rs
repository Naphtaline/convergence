//! State shared between the UI thread, the gamepad thread and the IPC thread.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use convergence_core::input::{Mode, UiAction};
use convergence_core::ipc::Command;
use convergence_core::supervisor::Supervisor;

/// How long the zoom out back home lasts: the app is closed after it.
pub const CLOSE_DELAY: Duration = Duration::from_millis(450);

pub struct Shared {
    /// What the controller currently drives.
    pub mode: Mutex<Mode>,
    pub supervisor: Mutex<Supervisor>,
    /// Clean way to quit the foreground app, if it has one (`steam
    /// -shutdown`); set at each launch. Tried before closing its windows.
    pub stop_command: Arc<Mutex<Option<Vec<String>>>>,
    /// The app's pad mode while "Quit this app?" is shown (the pad answers
    /// the question meanwhile; the app keeps running).
    pub asking: Mutex<Option<Mode>>,
}

impl Shared {
    pub fn new() -> Self {
        // The app's own stop command, else close its windows cleanly (keeps
        // web app logins); signals after 5 s.
        let stop_command: Arc<Mutex<Option<Vec<String>>>> = Arc::default();
        let stop = Arc::clone(&stop_command);
        let hook = Box::new(move |pgid| match stop.lock().unwrap().clone() {
            Some(cmd) => crate::systemapps::run_detached(&cmd) || crate::wmclose::request_close(pgid),
            None => crate::wmclose::request_close(pgid),
        });
        let supervisor = Supervisor::new().with_close_hook(hook, Duration::from_secs(5));
        Shared {
            mode: Mutex::new(Mode::Launcher),
            supervisor: Mutex::new(supervisor),
            stop_command,
            asking: Mutex::new(None),
        }
    }

    pub fn set_mode(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    /// Close the foreground app (if any) and give the pad back to the launcher.
    /// Callable from any thread.
    /// Home is back at once. The app is closed in the background once its
    /// picture has zoomed out ([`CLOSE_DELAY`]); its sound fades out meanwhile.
    pub fn go_home(&self) {
        let mut supervisor = self.supervisor.lock().unwrap();
        if let Some(pgid) = supervisor.pgid() {
            crate::audiofade::fade_out(pgid, CLOSE_DELAY);
        }
        supervisor.stop_in_background(CLOSE_DELAY);
        drop(supervisor);
        *self.asking.lock().unwrap() = None;
        self.set_mode(Mode::Launcher);
    }

    /// Back home with the foreground app left open in the background;
    /// returns its process group.
    pub fn keep_open(&self) -> Option<i32> {
        let pgid = self.supervisor.lock().unwrap().suspend()?;
        *self.asking.lock().unwrap() = None;
        self.set_mode(Mode::Launcher);
        Some(pgid)
    }

    /// Escape / Guide in an app: the pad goes to the launcher, which asks
    /// whether to quit. False when no app is in front (or already asking).
    pub fn ask_quit(&self) -> bool {
        let mut mode = self.mode.lock().unwrap();
        if *mode == Mode::Launcher {
            return false;
        }
        *self.asking.lock().unwrap() = Some(*mode);
        *mode = Mode::Launcher;
        true
    }

    /// The question is answered "back to the app": the pad drives it again.
    pub fn resume(&self) {
        if let Some(mode) = self.asking.lock().unwrap().take() {
            self.set_mode(mode);
        }
    }

    /// "Quit this app?" is on screen.
    pub fn is_asking(&self) -> bool {
        self.asking.lock().unwrap().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use convergence_core::apps::BackKey;

    #[test]
    fn ask_then_resume_or_home() {
        let s = Shared::new();
        assert!(!s.ask_quit(), "nothing open: no question");
        let app = Mode::Keyboard { back: BackKey::Escape };
        s.set_mode(app);
        assert!(s.ask_quit());
        assert_eq!(*s.mode.lock().unwrap(), Mode::Launcher, "the pad answers the question");
        assert!(!s.ask_quit(), "asked once");
        assert!(s.is_asking(), "Guide again answers \"back to the app\"");
        s.resume();
        assert_eq!(*s.mode.lock().unwrap(), app, "back to the app's mode");
        assert!(s.ask_quit());
        s.go_home();
        assert!(!s.is_asking());
        s.resume();
        assert_eq!(*s.mode.lock().unwrap(), Mode::Launcher, "quit: nothing to resume");
    }
}

/// Messages to the UI thread.
#[derive(Debug)]
pub enum UiEvent {
    Action(UiAction),
    /// The foreground app was closed by the home chord / `convergence home`.
    Home,
    /// Escape / Guide in an app: ask whether to quit it (see [`Shared::ask_quit`]).
    AskQuit { pad: bool },
    Ipc(Command),
    /// A short message for the toast (the volume after a volume key).
    Notice(String),
    PadConnected(String),
    PadDisconnected,
    BridgeUnavailable(String),
    /// Result of an extension check / install started from the settings screen.
    Extension(crate::ui::settings::ExtEvent),
    /// A machine translation of a language file ended.
    Translated { code: String, result: Result<crate::translate::Summary, String> },
}
