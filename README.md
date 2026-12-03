# Convergence

A lightweight Smart-TV shell for Linux, written in Rust. It turns any small PC
plugged into a TV into a "salon" box: a full-screen home screen you drive with
a game controller (Xbox 360 layout) **or** a couch keyboard + trackpad, which
opens native apps (Kodi, Spotify…) and web apps that look and behave like
installed applications.

![mockup](docs/maquette-smart-tv.svg)

## Status — v0.1 "basic UI"

- ✅ Home screen matching the mockup: SALON header, clock and date, "Accueil", tile carousel, A/B hint footer
- ✅ Controller, keyboard and mouse navigation (the hints follow the last input used; the cursor hides itself)
- ✅ Three app kinds: `native`, `webapp` (chrome-less Chromium window), `browser`
- ✅ Gamepad → keyboard/mouse bridge inside apps (uinput), per-app opt-out for apps with native pad support (Kodi)
- ✅ A "home" button that always works: Guide, Back+Start, or `convergence home`
- ✅ One app at a time, closed cleanly (whole process group), crash/exit detection
- ✅ TOML config, created on first run; a bad config never leaves the TV on a blank screen
- ✅ Single instance + control socket (`convergence launch youtube`)

## How the "embedded browser" works

Web apps are rendered by **Chromium in app + kiosk mode** (`--app=URL --kiosk`):
one full-screen window with no tabs, address bar, menus or infobars, so the page
looks and behaves like an installed app. Each web app gets **its own profile**
(`~/.local/share/convergence/profiles/<id>`), so logins stay separate, and launching
never "hands off" to a browser that is already open.

Why not embed Chromium inside the launcher process (CEF)? CEF adds ~200 MB of
binaries, a C++ toolchain, and a renderer that never stops running. With a separate
Chromium process the shell itself stays at a few MB of RAM while you watch
something. When you return home, the web app is closed completely. The trade-off:
the launcher doesn't draw *inside* the web page (no overlay on top of YouTube).
The Guide button still works, because the shell reads the controller from its own
thread at all times. An in-process CEF backend can be added later behind
`AppKind::WebApp` without touching the UI.

## Architecture

```
crates/
  convergence-core/   std-only, unit-tested, no GUI
    apps.rs           tile model + validation (native | webapp | browser)
    launch.rs         AppEntry → command line (Chromium flags, browser discovery)
    supervisor.rs     one foreground app, process groups, SIGTERM→SIGKILL
    input.rs          Router: pad → launcher actions OR key/mouse events
    uinput.rs         virtual keyboard + virtual mouse (/dev/uinput)
    ipc.rs            unix socket: show | home | quit | launch <id>
    nav.rs, clock.rs, paths.rs
  convergence/        the binary
    ui/               egui home screen (1280×720 design grid, scaled to the screen)
    gamepad.rs        gilrs thread → Router → UI or uinput
    config.rs         ~/.config/convergence/config.toml
```

Threads: **UI** (egui, repaints only when needed: ~1 fps when idle, for the
clock), **gamepad** (gilrs at 60–120 Hz; also handles "home" while an app is
in front), **ipc** (socket).

## Build

Rust ≥ 1.80. System packages:

```sh
# Debian / Ubuntu / Raspberry Pi OS
sudo apt install build-essential pkg-config libudev-dev \
     libx11-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-dev \
     libgl1-mesa-dev libwayland-dev chromium
# Fedora
sudo dnf install gcc pkgconf systemd-devel libX11-devel libXcursor-devel libXrandr-devel \
     libXi-devel libxkbcommon-devel mesa-libGL-devel wayland-devel chromium
# Arch
sudo pacman -S base-devel systemd libx11 libxcursor libxrandr libxi libxkbcommon mesa wayland chromium
```

```sh
cargo build --release                 # target/release/convergence
cargo run --release -- --windowed     # try it in a 1280×720 window
cargo build --profile small           # smaller binary for low-power boxes
cargo test -p convergence-core        # core logic tests
```

Try the web-app launcher alone (opens a kiosk window for 10 s, then closes it):

```sh
cargo run -p convergence-core --example webapp -- https://www.youtube.com/tv 10
```

### Controller inside apps (uinput)

To drive web apps with the pad, the shell creates a virtual keyboard and mouse.
Allow it once:

```sh
sudo cp packaging/99-convergence-uinput.rules /etc/udev/rules.d/
echo uinput | sudo tee /etc/modules-load.d/uinput.conf
sudo modprobe uinput && sudo udevadm control --reload && sudo udevadm trigger
```

Without this, everything else works and the shell shows a notice: use the
keyboard and trackpad inside apps, and Guide still brings you home.

### Boot straight into TV mode

```sh
sudo install -m755 target/release/convergence /usr/local/bin/
sudo install -m755 packaging/convergence-session /usr/local/bin/
sudo cp packaging/convergence.desktop /usr/share/xsessions/
```

Then choose **Convergence TV** in your display manager (enable auto-login for a
real TV box). The session starts `openbox`, if installed, for clean focus and
stacking, and restarts the shell if it crashes.

## Controls

| | Home screen | Inside an app (keyboard mode) |
|---|---|---|
| D-pad / left stick | move | arrow keys |
| **A** | open | Enter |
| **B** | back to first tile | Escape (web apps) · Alt+← (browser) |
| X / Y | – | Space / Backspace |
| LB / RB | previous / next tile | Page Up / Page Down |
| Right stick | – | mouse pointer |
| RT · R3 / LT | – | left click / right click |
| Start | open | Play/Pause |
| **Guide**, or hold **Back** + press **Start** | – | **close app, back home** |

Keyboard on the home screen: arrows, Enter/Space, Esc/Backspace, Ctrl+Q to quit.
Mouse: hover to focus, click to open. For a keyboard "home" key, bind
`convergence home` to a shortcut in your window manager (e.g. Super+Esc).

## Configuration

`~/.config/convergence/config.toml` is written on first run (see
`convergence --print-default-config`). Each `[[app]]` block is one tile:

```toml
[[app]]
name = "YouTube"
subtitle = "Vue web intégrée"
kind = "webapp"                         # native | webapp | browser
url = "https://www.youtube.com/tv"
user_agent = "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) …"   # optional
icon = "play"                           # film music play globe tv gamepad folder app
color = "rose"                          # cyan green rose indigo amber violet
controller = "keyboard"                 # or "passthrough" (app reads the pad itself)
back = "escape"                         # or "browser" (Alt+Left)
args = []                               # extra command-line args
# id = "youtube"                        # defaults to a slug of the name
```

Global keys: `room`, `title`, `subtitle`, `controller_label`, `browser`
(executable name or path; auto-detects chromium / google-chrome / brave / edge),
`chromium_args` (e.g. `["--enable-features=VaapiVideoDecodeLinuxGL"]` for
hardware video decoding).

Invalid tiles are skipped and reported on screen; a broken file falls back to
the default layout.

## Roadmap ideas

On-screen keyboard (pad text input in web apps) · settings screen (Wi-Fi,
audio output, resolution) · power menu · custom tile images · HDMI-CEC remote
(libcec) · optional in-process CEF web view · per-app pad mappings in config.

## License

MIT OR Apache-2.0
