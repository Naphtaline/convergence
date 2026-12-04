# Convergence

A lightweight Smart-TV shell for Linux, written in Rust. Plug a small PC into
a TV and get a full-screen home screen driven by a game controller (Xbox
layout) or a couch keyboard and trackpad. It opens native programs (Kodi,
Steam…) and web apps (YouTube, Spotify…) that look like installed apps.

![Home screen](docs/home.png)

| Settings | System apps |
|---|---|
| ![Settings](docs/settings.png) | ![System apps](docs/system-apps.png) |

## Features

- **Home screen** as a row or a grid of tiles, driven by pad, keyboard or mouse.
- **Web apps**: any site becomes a tile, opened full screen in Chromium with its
  own profile (logins kept). The site's icon and colour are fetched for the tile.
- **System apps**: Steam is built in. It shows up once installed, opens in Big
  Picture and is shut down when you go home. If it's missing, Settings installs
  it (Flatpak, else apt). Any other program can be added, with autocompletion
  from the applications menu.
- **Browser extensions** from the Chrome Web Store or GitHub, with update checks.
- **Languages**: English, French, Spanish built in. More can be added from
  Settings and translated automatically with DeepL.
- **Controller everywhere**: inside apps, the pad drives a virtual keyboard
  and mouse (uinput). **Guide** (or Back+Start) always brings you home.
- **Robust**: one app at a time, closed cleanly, crash detection, and a bad
  config never leaves the TV blank.

## Install

Debian, Ubuntu, Mint, Raspberry Pi OS:

```sh
sudo apt install ./convergence_0.1.0-1_amd64.deb
```

This adds `/usr/bin/convergence`, a **Convergence TV** login session (choose it
in your display manager, with auto-login for a TV box) and the udev rule that
lets the controller drive apps. Removing the package keeps your settings in
`~/.config/convergence`.

To build the package yourself (Rust ≥ 1.80, the build packages below and
`dpkg-dev`):

```sh
packaging/build-deb.sh            # → target/debian/convergence_<version>-1_<arch>.deb
packaging/build-deb.sh --small    # smaller binary for low-power boxes
```

Build on the oldest release you target, once per architecture.

## Build from source

```sh
# Debian / Ubuntu
sudo apt install build-essential pkg-config libudev-dev libx11-dev libxcursor-dev \
     libxrandr-dev libxi-dev libxkbcommon-dev libgl1-mesa-dev libwayland-dev chromium
# Fedora
sudo dnf install gcc pkgconf systemd-devel libX11-devel libXcursor-devel libXrandr-devel \
     libXi-devel libxkbcommon-devel mesa-libGL-devel wayland-devel chromium
# Arch
sudo pacman -S base-devel systemd libx11 libxcursor libxrandr libxi libxkbcommon mesa wayland chromium
```

```sh
cargo run --release -- --windowed     # try it in a 1280×720 window
cargo test                            # all tests
```

Without the package, two steps are manual:

- **Controller inside apps**:

  ```sh
  sudo cp packaging/99-convergence-uinput.rules /etc/udev/rules.d/
  echo uinput | sudo tee /etc/modules-load.d/uinput.conf
  sudo modprobe uinput && sudo udevadm control --reload && sudo udevadm trigger
  ```

- **TV login session**:

  ```sh
  sudo install -m755 target/release/convergence packaging/convergence-session /usr/local/bin/
  sudo cp packaging/convergence.desktop /usr/share/xsessions/
  ```

## Controls

| | Home screen | Inside an app |
|---|---|---|
| D-pad / left stick | move | arrow keys |
| **A** | open | Enter |
| **B** | back | Escape (web apps) · Alt+← (browser) |
| X / Y | – | Space / Backspace |
| LB / RB | previous / next tile | Page Up / Page Down |
| Right stick · RT / LT | – | mouse pointer · left / right click |
| **Guide**, or **Back** + **Start** | – | **close the app, back home** |

On a keyboard: arrows, Enter and Esc. In an app, Esc on a real keyboard goes
home too. `convergence home`, `convergence launch <id>` and `convergence quit`
control a running shell.

## Settings

The **Settings** tile has five pages and a terminal:

- **Display**: tiles as a row or a grid.
- **Language**: switch at once, or *Add a language…* (~30 more, translated by DeepL).
- **System apps**:
  - Steam: installed → tile shown; missing → **A** installs it. **A** hides or shows the tile.
  - *Add a system app…*: type a name and pick from the matching programs, or type a full command.
- **Web apps**: *Add* takes a link (`netflix.com`), optionally after a name.
  **A** removes an added site or hides a built-in one.
- **Browser extensions**: search the Chrome Web Store, paste a store link or a
  GitHub `owner/repo`, and install updates.
- **Terminal**: opens a terminal (`$TERMINAL`, else the system default), in
  case something needs fixing by hand. Guide closes it like any app.

Choices are saved in `~/.config/convergence/preferences.toml` and
`webapps.toml`. Convergence never rewrites `config.toml`.

## Configuration

`~/.config/convergence/config.toml` is written on first run
(`convergence --print-default-config` shows it). Each `[[app]]` is a tile:

```toml
[[app]]
name = "YouTube"
kind = "webapp"                      # native | webapp | browser | settings
url = "https://www.youtube.com/tv"
icon = "youtube"                     # film music play globe tv gamepad folder app,
                                     # or a logo: youtube spotify kodi crunchyroll steam
color = "rose"                       # cyan green rose indigo amber violet, or #rrggbb
controller = "keyboard"              # or "passthrough": the app reads the pad itself
extensions = ["ublock-origin-lite"]  # webapp/browser only

[[app]]
name = "Kodi"
kind = "native"
command = ["kodi"]
controller = "passthrough"
```

Other keys: `subtitle`, `user_agent`, `back = "browser"`, `args`, `id`.
Top-level keys:

- `title`, `subtitle`, `room`: home screen texts.
- `browser`: auto-detects Chromium, Chrome, Brave or Edge.
- `chromium_args`: extra Chromium flags, e.g. for hardware video decoding.
- `[translation] key`: your DeepL key (a free one is enough).

Invalid tiles are skipped and reported on screen. A broken file falls back to
the default layout.

## Translating

Texts live in `crates/convergence/locales/<code>.toml`; anything missing shows
in English. To add a language without rebuilding, use **Settings › Language ›
Add a language…**. DeepL fills it in the background, needing only a free key
in `config.toml`:

```toml
[translation]
key = "…:fx"
```

Alternatively, copy [`en.toml`](crates/convergence/locales/en.toml) to
`~/.config/convergence/locales/<code>.toml` and translate it by hand.
Hand-made corrections are kept when DeepL runs again. To ship a language with
the program, add its file to `locales/` and to `BUILT_IN` in `i18n.rs`.
`cargo test` checks it.

## How it works

Web apps run in **Chromium in app + kiosk mode**: one full-screen window, no
browser UI, one profile per app. Chromium is a separate process rather than
embedded (CEF), so while you watch something, the shell itself uses only a
few MB. It still catches the Guide button, because the controller is read on
its own thread.

```
crates/
  convergence-core/   std-only, no GUI, unit-tested
    apps.rs           tile model and validation
    launch.rs         tile → command line (Chromium flags, browser discovery)
    supervisor.rs     one foreground app, clean close → SIGTERM → SIGKILL
    input.rs          pad → launcher actions, or keys/mouse inside apps
    uinput.rs         virtual keyboard and mouse
    ipc.rs            control socket (home, launch, quit)
  convergence/        the binary (egui)
    ui/               home screen, Settings pages, drawn logos
    config.rs         config.toml        prefs.rs     preferences.toml
    webapps.rs        added tiles        siteicon.rs  site icons and colours
    systemapps.rs     Steam, programs from the applications menu
    terminal.rs       Settings › Terminal
    extensions.rs     extension install and updates
    i18n.rs           translations       translate.rs DeepL
    gamepad.rs, hotkey.rs, wmclose.rs, state.rs
    locales/          en.toml, fr.toml, es.toml
packaging/            build-deb.sh, login session, udev rule
```

## Roadmap ideas

On-screen keyboard · Wi-Fi, audio and resolution settings · power menu ·
custom tile images · HDMI-CEC remote · more built-in system apps.

## License

MIT OR Apache-2.0
