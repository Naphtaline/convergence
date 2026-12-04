//! Screen resolution of the TV (X11 RandR).
//!
//! The modes are read with RandR, from the primary output (else the first
//! one connected and on), and switched with `xrandr`, which also resizes
//! the X screen. At start-up the shell switches to the resolution saved in
//! Settings › Resolution, else to the screen's native one (its preferred
//! mode); see [`startup`].

#[cfg(not(test))]
use std::process::Command;

#[cfg(not(test))]
use x11rb::connection::Connection;
#[cfg(not(test))]
use x11rb::protocol::randr::{self, ConnectionExt as _};

/// One resolution the output offers.
#[derive(Debug, Clone, PartialEq)]
pub struct Mode {
    /// RandR mode name ("1920x1080"), for `xrandr --mode`.
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Refresh rate in Hz (0 when the server doesn't say, like Xephyr).
    pub rate: f64,
}

impl Mode {
    /// "1920x1080": how a resolution is saved in preferences.toml.
    pub fn key(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }

    pub fn same_size(&self, other: &Mode) -> bool {
        (self.width, self.height) == (other.width, other.height)
    }
}

/// The TV output and its resolutions, one per size, largest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    /// "HDMI-1", for `xrandr --output`.
    pub name: String,
    pub modes: Vec<Mode>,
    /// The screen's native resolution (its preferred mode).
    pub native: Option<usize>,
    /// The resolution in use.
    pub current: Option<usize>,
}

impl Output {
    /// The mode saved as `key` ("1920x1080"); `""`: the native one.
    pub fn find(&self, key: &str) -> Option<usize> {
        if key.is_empty() {
            return self.native;
        }
        self.modes.iter().position(|m| m.key() == key)
    }
}

// Tests: a made-up screen instead of the real one, which `apply` changes.
#[cfg(test)]
thread_local! {
    pub static FAKE: std::cell::RefCell<Option<Output>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn output() -> Option<Output> {
    FAKE.with(|f| f.borrow().clone())
}

#[cfg(test)]
pub fn apply(_output: &str, mode: &Mode) -> Result<(), String> {
    FAKE.with(|f| {
        let mut f = f.borrow_mut();
        let out = f.as_mut().ok_or("no screen")?;
        out.current = Some(out.modes.iter().position(|m| m.same_size(mode)).ok_or("no such mode")?);
        Ok(())
    })
}

/// The TV output, if the X server has RandR and a screen is connected.
#[cfg(not(test))]
pub fn output() -> Option<Output> {
    std::env::var_os("DISPLAY")?;
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen].root;
    let res = conn.randr_get_screen_resources_current(root).ok()?.reply().ok()?;
    let primary = conn.randr_get_output_primary(root).ok().and_then(|c| c.reply().ok()).map_or(0, |r| r.output);

    let mut connected = Vec::new();
    for &id in &res.outputs {
        let Some(info) = conn.randr_get_output_info(id, res.config_timestamp).ok().and_then(|c| c.reply().ok()) else {
            continue;
        };
        if info.connection == randr::Connection::CONNECTED && !info.modes.is_empty() {
            connected.push((id, info));
        }
    }
    let pick = connected
        .iter()
        .position(|(id, _)| *id == primary)
        .or_else(|| connected.iter().position(|(_, i)| i.crtc != 0))
        .unwrap_or(0);
    let (_, info) = connected.into_iter().nth(pick)?;

    // Mode names are one byte string, cut in the order of res.modes.
    let mut names = Vec::new();
    let mut at = 0;
    for m in &res.modes {
        let end = (at + m.name_len as usize).min(res.names.len());
        names.push(String::from_utf8_lossy(&res.names[at..end]).into_owned());
        at = end;
    }
    let all: Vec<(u32, Mode)> = res
        .modes
        .iter()
        .zip(names)
        .map(|(m, name)| {
            let mut rate = if m.htotal > 0 && m.vtotal > 0 {
                m.dot_clock as f64 / (m.htotal as f64 * m.vtotal as f64)
            } else {
                0.0
            };
            let flags = u32::from(m.mode_flags);
            if flags & u32::from(randr::ModeFlag::DOUBLE_SCAN) != 0 {
                rate /= 2.0;
            }
            if flags & u32::from(randr::ModeFlag::INTERLACE) != 0 {
                rate *= 2.0;
            }
            (m.id, Mode { name, width: m.width.into(), height: m.height.into(), rate })
        })
        .collect();
    let mode_of = |id: u32| all.iter().find(|(i, _)| *i == id).map(|(_, m)| m.clone());

    let offered: Vec<Mode> = info.modes.iter().filter_map(|&id| mode_of(id)).collect();
    let native = (info.num_preferred > 0).then(|| offered.first().cloned()).flatten();
    let current = (info.crtc != 0)
        .then(|| conn.randr_get_crtc_info(info.crtc, res.config_timestamp).ok()?.reply().ok())
        .flatten()
        .and_then(|c| mode_of(c.mode));

    let modes = one_per_size(&offered, native.as_ref(), current.as_ref());
    let index = |m: Option<&Mode>| m.and_then(|m| modes.iter().position(|x| x.same_size(m)));
    Some(Output {
        name: String::from_utf8_lossy(&info.name).into_owned(),
        native: index(native.as_ref()),
        current: index(current.as_ref()),
        modes,
    })
}

/// One mode per size, largest first: the native one for its size, else the
/// one in use, else the highest refresh rate.
fn one_per_size(offered: &[Mode], native: Option<&Mode>, current: Option<&Mode>) -> Vec<Mode> {
    let mut modes: Vec<Mode> = Vec::new();
    for m in offered {
        let better = |old: &Mode| {
            let pinned = |x: Option<&Mode>| x.is_some_and(|x| x == m);
            let old_pinned = |x: Option<&Mode>| x.is_some_and(|x| x == old);
            if pinned(native) || (pinned(current) && !old_pinned(native)) {
                return true;
            }
            !old_pinned(native) && !old_pinned(current) && m.rate > old.rate
        };
        match modes.iter_mut().find(|x| x.same_size(m)) {
            Some(old) if better(old) => *old = m.clone(),
            Some(_) => {}
            None => modes.push(m.clone()),
        }
    }
    modes.sort_by_key(|m| std::cmp::Reverse((m.width * m.height, m.width)));
    modes
}

/// Switch `output` to `mode` (`xrandr --output … --mode … --rate …`).
#[cfg(not(test))]
pub fn apply(output: &str, mode: &Mode) -> Result<(), String> {
    let mut cmd = Command::new("xrandr");
    cmd.args(["--output", output, "--mode", &mode.name]);
    if mode.rate > 0.0 {
        cmd.args(["--rate", &format!("{:.2}", mode.rate)]);
    }
    match cmd.output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if err.is_empty() { format!("xrandr: {}", out.status) } else { err })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(tr!("resolution.no_xrandr")),
        Err(e) => Err(format!("xrandr: {e}")),
    }
}

/// Start-up: the saved resolution (`saved`, "1920x1080"), else the native
/// one. Nothing changes when the screen doesn't say which is native (and
/// nothing is saved), or when it is already in use.
pub fn startup(saved: &str) -> Option<String> {
    let out = output()?;
    let target = out.find(saved).or(out.native)?;
    if out.current == Some(target) {
        return None;
    }
    apply(&out.name, &out.modes[target]).err()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(w: u32, h: u32, rate: f64) -> Mode {
        Mode { name: format!("{w}x{h}"), width: w, height: h, rate }
    }

    #[test]
    fn one_mode_per_size_largest_first() {
        let offered = [mode(1920, 1080, 60.0), mode(1920, 1080, 50.0), mode(3840, 2160, 30.0), mode(1280, 720, 60.0)];
        let modes = one_per_size(&offered, None, None);
        assert_eq!(modes, [mode(3840, 2160, 30.0), mode(1920, 1080, 60.0), mode(1280, 720, 60.0)]);

        // The native mode and the one in use keep their own rate.
        let modes = one_per_size(&offered, Some(&offered[1]), Some(&offered[0]));
        assert_eq!(modes[1].rate, 50.0, "native wins");
        let modes = one_per_size(&offered, None, Some(&offered[1]));
        assert_eq!(modes[1].rate, 50.0, "then the one in use");
    }

    #[test]
    fn saved_key_or_native() {
        let out = Output {
            name: "HDMI-1".into(),
            modes: vec![mode(3840, 2160, 30.0), mode(1920, 1080, 60.0)],
            native: Some(0),
            current: Some(1),
        };
        assert_eq!(out.find(""), Some(0));
        assert_eq!(out.find("1920x1080"), Some(1));
        assert_eq!(out.find("800x600"), None);
        assert_eq!(out.modes[1].key(), "1920x1080");
    }
}
