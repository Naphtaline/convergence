//! Controller routing.
//!
//! The [`Router`] receives raw gamepad state (buttons + sticks) and, depending
//! on the current [`Mode`], produces either launcher actions or synthetic
//! keyboard/mouse events for the foreground app:
//!
//! | Pad            | Launcher        | Keyboard mode (web apps…)        |
//! |----------------|-----------------|----------------------------------|
//! | D-pad / L-stick| move focus      | arrow keys                       |
//! | A              | open            | Enter                            |
//! | B              | back            | Escape (or Alt+Left in browser)  |
//! | X              | –               | Space                            |
//! | Y              | –               | Backspace                        |
//! | LB / RB        | –               | Page Up / Page Down              |
//! | R-stick        | –               | mouse pointer                    |
//! | RT / R3        | –               | left click                       |
//! | LT             | –               | right click                      |
//! | Start          | open            | Play/Pause media key             |
//! | Guide, or Back held + Start | home | home (asks to quit the app)  |
//!
//! In [`Mode::Passthrough`] nothing is handled, Guide and the home chord
//! included: the app reads the gamepad itself (Steam, Kodi) and has its own
//! use for them. Its own menu, or Escape on a keyboard, leads back home.

use std::time::{Duration, Instant};

use crate::apps::BackKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadButton {
    South,
    East,
    West,
    North,
    LeftBumper,
    RightBumper,
    LeftTrigger,
    RightTrigger,
    Select,
    Start,
    Mode,
    LeftThumb,
    RightThumb,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    Move(Dir),
    Activate,
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// For the launcher UI.
    Ui(UiAction),
    /// Linux evdev key/button code (see [`keys`]), pressed or released.
    Key { code: u16, down: bool },
    /// Relative pointer motion, in pixels.
    Motion { dx: i32, dy: i32 },
    /// Close the foreground app and show the launcher.
    Home,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Launcher,
    Keyboard { back: BackKey },
    Passthrough,
}

/// Linux input event codes (linux/input-event-codes.h).
pub mod keys {
    pub const KEY_ESC: u16 = 1;
    pub const KEY_BACKSPACE: u16 = 14;
    pub const KEY_TAB: u16 = 15;
    pub const KEY_ENTER: u16 = 28;
    pub const KEY_LEFTALT: u16 = 56;
    pub const KEY_SPACE: u16 = 57;
    pub const KEY_UP: u16 = 103;
    pub const KEY_PAGEUP: u16 = 104;
    pub const KEY_LEFT: u16 = 105;
    pub const KEY_RIGHT: u16 = 106;
    pub const KEY_DOWN: u16 = 108;
    pub const KEY_PAGEDOWN: u16 = 109;
    pub const KEY_PLAYPAUSE: u16 = 164;
    pub const BTN_LEFT: u16 = 0x110;
    pub const BTN_RIGHT: u16 = 0x111;

    /// Keys the virtual keyboard must declare.
    pub const KEYBOARD: &[u16] = &[
        KEY_ESC, KEY_BACKSPACE, KEY_TAB, KEY_ENTER, KEY_LEFTALT, KEY_SPACE, KEY_UP, KEY_PAGEUP,
        KEY_LEFT, KEY_RIGHT, KEY_DOWN, KEY_PAGEDOWN, KEY_PLAYPAUSE,
    ];
    /// Buttons the virtual mouse must declare.
    pub const MOUSE: &[u16] = &[BTN_LEFT, BTN_RIGHT];

    pub fn is_mouse_button(code: u16) -> bool {
        MOUSE.contains(&code)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Tuning {
    pub repeat_delay: Duration,
    pub repeat_interval: Duration,
    /// Stick deflection that counts as a direction…
    pub stick_on: f32,
    /// …and the level under which it is released (hysteresis).
    pub stick_off: f32,
    pub mouse_deadzone: f32,
    /// Pointer speed at full deflection, px/s.
    pub mouse_speed: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            repeat_delay: Duration::from_millis(380),
            repeat_interval: Duration::from_millis(110),
            stick_on: 0.6,
            stick_off: 0.35,
            mouse_deadzone: 0.15,
            mouse_speed: 1400.0,
        }
    }
}

pub struct Router {
    mode: Mode,
    tuning: Tuning,
    /// D-pad directions currently held, most recent last.
    dpad: Vec<Dir>,
    stick_dir: Option<Dir>,
    current: Option<Dir>,
    next_repeat: Option<Instant>,
    held_dir_key: Option<u16>,
    held: Vec<(PadButton, Vec<u16>)>,
    select_down: bool,
    mouse_acc: (f32, f32),
    last_update: Option<Instant>,
}

impl Default for Router {
    fn default() -> Self {
        Self::new(Tuning::default())
    }
}

impl Router {
    pub fn new(tuning: Tuning) -> Self {
        Router {
            mode: Mode::Launcher,
            tuning,
            dpad: Vec::new(),
            stick_dir: None,
            current: None,
            next_repeat: None,
            held_dir_key: None,
            held: Vec::new(),
            select_down: false,
            mouse_acc: (0.0, 0.0),
            last_update: None,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Switch mode; returns key releases for anything still held.
    pub fn set_mode(&mut self, mode: Mode) -> Vec<Output> {
        if mode == self.mode {
            return Vec::new();
        }
        let out = self.release_all();
        self.mode = mode;
        self.mouse_acc = (0.0, 0.0);
        out
    }

    fn release_all(&mut self) -> Vec<Output> {
        let mut out = Vec::new();
        if let Some(code) = self.held_dir_key.take() {
            out.push(Output::Key { code, down: false });
        }
        for (_, codes) in self.held.drain(..) {
            out.extend(codes.iter().rev().map(|&code| Output::Key { code, down: false }));
        }
        self.current = None;
        self.next_repeat = None;
        out
    }

    pub fn button(&mut self, b: PadButton, pressed: bool, now: Instant) -> Vec<Output> {
        let mut out = Vec::new();
        if let Some(d) = dpad_dir(b) {
            self.dpad.retain(|x| *x != d);
            if pressed {
                self.dpad.push(d);
            }
            self.refresh_dir(now, &mut out);
            return out;
        }
        if b == PadButton::Select {
            self.select_down = pressed;
        }
        if self.mode == Mode::Passthrough {
            return out;
        }
        if pressed && (b == PadButton::Mode || (b == PadButton::Start && self.select_down)) {
            out.extend(self.release_all());
            out.push(Output::Home);
            return out;
        }
        match self.mode {
            Mode::Launcher => {
                if pressed {
                    match b {
                        PadButton::South | PadButton::Start => out.push(Output::Ui(UiAction::Activate)),
                        PadButton::East => out.push(Output::Ui(UiAction::Back)),
                        PadButton::LeftBumper => out.push(Output::Ui(UiAction::Move(Dir::Left))),
                        PadButton::RightBumper => out.push(Output::Ui(UiAction::Move(Dir::Right))),
                        _ => {}
                    }
                }
            }
            Mode::Keyboard { back } => {
                if pressed {
                    let codes = keyboard_codes(b, back);
                    if !codes.is_empty() && !self.held.iter().any(|(h, _)| *h == b) {
                        out.extend(codes.iter().map(|&code| Output::Key { code, down: true }));
                        self.held.push((b, codes));
                    }
                } else if let Some(i) = self.held.iter().position(|(h, _)| *h == b) {
                    let (_, codes) = self.held.remove(i);
                    out.extend(codes.iter().rev().map(|&code| Output::Key { code, down: false }));
                }
            }
            Mode::Passthrough => {}
        }
        out
    }

    /// Call regularly (every few ms) with the current stick positions,
    /// x right-positive, y **up**-positive, each in -1..=1.
    pub fn update(&mut self, now: Instant, left: (f32, f32), right: (f32, f32)) -> Vec<Output> {
        let mut out = Vec::new();
        let dt = self
            .last_update
            .map(|t| now.saturating_duration_since(t).as_secs_f32())
            .unwrap_or(0.0)
            .min(0.1);
        self.last_update = Some(now);

        self.stick_dir = stick_direction(left, self.stick_dir, &self.tuning);
        self.refresh_dir(now, &mut out);

        match self.mode {
            Mode::Launcher => {
                if let (Some(d), Some(t)) = (self.current, self.next_repeat) {
                    if now >= t {
                        out.push(Output::Ui(UiAction::Move(d)));
                        self.next_repeat = Some(now + self.tuning.repeat_interval);
                    }
                }
            }
            Mode::Keyboard { .. } => {
                let dz = self.tuning.mouse_deadzone;
                let curve = |v: f32| {
                    let a = v.abs().min(1.0);
                    if a < dz {
                        0.0
                    } else {
                        let n = (a - dz) / (1.0 - dz);
                        n * n * v.signum()
                    }
                };
                let speed = self.tuning.mouse_speed * dt;
                self.mouse_acc.0 += curve(right.0) * speed;
                self.mouse_acc.1 -= curve(right.1) * speed;
                let dx = self.mouse_acc.0.trunc();
                let dy = self.mouse_acc.1.trunc();
                self.mouse_acc.0 -= dx;
                self.mouse_acc.1 -= dy;
                if dx != 0.0 || dy != 0.0 {
                    out.push(Output::Motion { dx: dx as i32, dy: dy as i32 });
                }
            }
            Mode::Passthrough => {}
        }
        out
    }

    /// Whether `update` needs to be called soon (repeat or pointer motion pending).
    pub fn wants_ticks(&self) -> bool {
        self.current.is_some() || matches!(self.mode, Mode::Keyboard { .. })
    }

    fn refresh_dir(&mut self, now: Instant, out: &mut Vec<Output>) {
        let new = self.dpad.last().copied().or(self.stick_dir);
        if new == self.current {
            return;
        }
        if let Some(code) = self.held_dir_key.take() {
            out.push(Output::Key { code, down: false });
        }
        self.current = new;
        self.next_repeat = None;
        let Some(d) = new else { return };
        match self.mode {
            Mode::Launcher => {
                out.push(Output::Ui(UiAction::Move(d)));
                self.next_repeat = Some(now + self.tuning.repeat_delay);
            }
            Mode::Keyboard { .. } => {
                // Held down for real: the display server handles key repeat.
                let code = arrow_key(d);
                out.push(Output::Key { code, down: true });
                self.held_dir_key = Some(code);
            }
            Mode::Passthrough => {}
        }
    }
}

fn dpad_dir(b: PadButton) -> Option<Dir> {
    Some(match b {
        PadButton::DPadUp => Dir::Up,
        PadButton::DPadDown => Dir::Down,
        PadButton::DPadLeft => Dir::Left,
        PadButton::DPadRight => Dir::Right,
        _ => return None,
    })
}

fn arrow_key(d: Dir) -> u16 {
    match d {
        Dir::Up => keys::KEY_UP,
        Dir::Down => keys::KEY_DOWN,
        Dir::Left => keys::KEY_LEFT,
        Dir::Right => keys::KEY_RIGHT,
    }
}

fn keyboard_codes(b: PadButton, back: BackKey) -> Vec<u16> {
    use keys::*;
    match b {
        PadButton::South => vec![KEY_ENTER],
        PadButton::East => match back {
            BackKey::Escape => vec![KEY_ESC],
            BackKey::BrowserBack => vec![KEY_LEFTALT, KEY_LEFT],
        },
        PadButton::West => vec![KEY_SPACE],
        PadButton::North => vec![KEY_BACKSPACE],
        PadButton::LeftBumper => vec![KEY_PAGEUP],
        PadButton::RightBumper => vec![KEY_PAGEDOWN],
        PadButton::LeftTrigger => vec![BTN_RIGHT],
        PadButton::RightTrigger | PadButton::RightThumb => vec![BTN_LEFT],
        PadButton::Start => vec![KEY_PLAYPAUSE],
        _ => Vec::new(),
    }
}

/// Dominant direction of a stick, with hysteresis around `prev`.
fn stick_direction((x, y): (f32, f32), prev: Option<Dir>, t: &Tuning) -> Option<Dir> {
    let (ax, ay) = (x.abs(), y.abs());
    let fresh = if ax.max(ay) >= t.stick_on {
        Some(if ax >= ay {
            if x > 0.0 { Dir::Right } else { Dir::Left }
        } else if y > 0.0 {
            Dir::Up
        } else {
            Dir::Down
        })
    } else {
        None
    };
    if let Some(p) = prev {
        let along = match p {
            Dir::Left => -x,
            Dir::Right => x,
            Dir::Up => y,
            Dir::Down => -y,
        };
        let other = match p {
            Dir::Left | Dir::Right => ay,
            Dir::Up | Dir::Down => ax,
        };
        // Keep the previous direction unless the stick clearly moved elsewhere.
        if along > t.stick_off && !(fresh.is_some() && fresh != Some(p) && other > along + 0.2) {
            return Some(p);
        }
    }
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;
    use keys::*;
    use PadButton::*;
    use super::Mode;

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    #[test]
    fn launcher_buttons() {
        let mut r = Router::default();
        let t = Instant::now();
        assert_eq!(r.button(South, true, t), [Output::Ui(UiAction::Activate)]);
        assert_eq!(r.button(South, false, t), []);
        assert_eq!(r.button(East, true, t), [Output::Ui(UiAction::Back)]);
        assert_eq!(r.button(PadButton::Mode, true, t), [Output::Home]);
    }

    #[test]
    fn dpad_repeats_in_launcher() {
        let mut r = Router::default();
        let t0 = Instant::now();
        let mv = Output::Ui(UiAction::Move(Dir::Right));
        assert_eq!(r.button(DPadRight, true, t0), [mv]);
        assert_eq!(r.update(ms(t0, 100), (0.0, 0.0), (0.0, 0.0)), []);
        assert_eq!(r.update(ms(t0, 400), (0.0, 0.0), (0.0, 0.0)), [mv]);
        assert_eq!(r.update(ms(t0, 450), (0.0, 0.0), (0.0, 0.0)), []);
        assert_eq!(r.update(ms(t0, 520), (0.0, 0.0), (0.0, 0.0)), [mv]);
        assert_eq!(r.button(DPadRight, false, ms(t0, 530)), []);
        assert_eq!(r.update(ms(t0, 900), (0.0, 0.0), (0.0, 0.0)), []);
    }

    #[test]
    fn stick_has_hysteresis() {
        let mut r = Router::default();
        let t0 = Instant::now();
        assert_eq!(r.update(t0, (0.5, 0.0), (0.0, 0.0)), []);
        assert_eq!(r.update(ms(t0, 10), (0.7, 0.1), (0.0, 0.0)), [Output::Ui(UiAction::Move(Dir::Right))]);
        // Dropping to 0.4 keeps the direction held (no new press).
        assert_eq!(r.update(ms(t0, 20), (0.4, 0.0), (0.0, 0.0)), []);
        assert!(r.wants_ticks());
        assert_eq!(r.update(ms(t0, 30), (0.1, 0.0), (0.0, 0.0)), []);
        assert!(!r.wants_ticks());
        // Up is positive y.
        assert_eq!(r.update(ms(t0, 40), (0.0, 0.9), (0.0, 0.0)), [Output::Ui(UiAction::Move(Dir::Up))]);
    }

    #[test]
    fn keyboard_mode_maps_and_releases() {
        let mut r = Router::default();
        let t = Instant::now();
        r.set_mode(Mode::Keyboard { back: BackKey::Escape });
        assert_eq!(r.button(South, true, t), [Output::Key { code: KEY_ENTER, down: true }]);
        assert_eq!(r.button(South, false, t), [Output::Key { code: KEY_ENTER, down: false }]);
        assert_eq!(r.button(DPadUp, true, t), [Output::Key { code: KEY_UP, down: true }]);
        // Switching direction releases the previous arrow first.
        assert_eq!(
            r.button(DPadLeft, true, t),
            [Output::Key { code: KEY_UP, down: false }, Output::Key { code: KEY_LEFT, down: true }]
        );
        assert_eq!(
            r.button(DPadLeft, false, t),
            [Output::Key { code: KEY_LEFT, down: false }, Output::Key { code: KEY_UP, down: true }]
        );
        // Leaving the mode releases what is still held.
        r.button(West, true, t);
        let released = r.set_mode(Mode::Launcher);
        assert!(released.contains(&Output::Key { code: KEY_UP, down: false }));
        assert!(released.contains(&Output::Key { code: KEY_SPACE, down: false }));
    }

    #[test]
    fn browser_back_is_alt_left() {
        let mut r = Router::default();
        let t = Instant::now();
        r.set_mode(Mode::Keyboard { back: BackKey::BrowserBack });
        assert_eq!(
            r.button(East, true, t),
            [Output::Key { code: KEY_LEFTALT, down: true }, Output::Key { code: KEY_LEFT, down: true }]
        );
        assert_eq!(
            r.button(East, false, t),
            [Output::Key { code: KEY_LEFT, down: false }, Output::Key { code: KEY_LEFTALT, down: false }]
        );
    }

    #[test]
    fn home_chord_works_unless_the_app_has_the_pad() {
        for mode in [Mode::Launcher, Mode::Keyboard { back: BackKey::Escape }] {
            let mut r = Router::default();
            let t = Instant::now();
            r.set_mode(mode);
            r.button(Select, true, t);
            assert_eq!(r.button(Start, true, t).last(), Some(&Output::Home), "{mode:?}");
        }
    }

    #[test]
    fn passthrough_is_silent() {
        let mut r = Router::default();
        let t = Instant::now();
        r.set_mode(Mode::Passthrough);
        assert_eq!(r.button(South, true, t), []);
        assert_eq!(r.button(DPadUp, true, t), []);
        assert_eq!(r.update(ms(t, 10), (1.0, 0.0), (1.0, 1.0)), []);
        // Guide and Back + Start are the app's too (Steam's own menu).
        assert_eq!(r.button(PadButton::Mode, true, t), []);
        assert_eq!(r.button(Select, true, t), []);
        assert_eq!(r.button(Start, true, t), []);
    }

    #[test]
    fn right_stick_moves_pointer() {
        let mut r = Router::default();
        let t0 = Instant::now();
        r.set_mode(Mode::Keyboard { back: BackKey::Escape });
        r.update(t0, (0.0, 0.0), (0.0, 0.0));
        let out = r.update(ms(t0, 10), (0.0, 0.0), (1.0, 1.0));
        // Full deflection for 10 ms at 1400 px/s = 14 px; up => negative dy.
        assert_eq!(out, [Output::Motion { dx: 14, dy: -14 }]);
        // Inside the dead zone: nothing.
        assert_eq!(r.update(ms(t0, 20), (0.0, 0.0), (0.1, -0.1)), []);
    }
}
