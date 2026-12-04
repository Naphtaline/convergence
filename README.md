# Convergence

A lightweight Smart-TV shell for Linux, written in Rust. It turns any small PC
plugged into a TV into a "salon" box: a full-screen home screen you drive with
a game controller (Xbox 360 layout) **or** a couch keyboard + trackpad, which
opens native apps (Kodi, Spotify…) and web apps that look and behave like
installed applications.

![mockup](docs/maquette-smart-tv.svg)

## Status — v0.1 "basic UI"

- ✅ Home screen matching the mockup: SALON header, clock and date, "Home", tile carousel, A/B hint footer
- ✅ Interface in English (default), French or Spanish, switchable live; any other language is one TOML file away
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
    supervisor.rs     one foreground app, process groups, clean close→SIGTERM→SIGKILL
    input.rs          Router: pad → launcher actions OR key/mouse events
    uinput.rs         virtual keyboard + virtual mouse (/dev/uinput)
    ipc.rs            unix socket: show | home | quit | launch <id>
    nav.rs, clock.rs, paths.rs
  convergence/        the binary
    ui/               egui home screen (1280×720 design grid, scaled to the screen)
    gamepad.rs        gilrs thread → Router → UI or uinput
    config.rs         ~/.config/convergence/config.toml
    i18n.rs           translations: tr!("key"), plurals, fallback to English
    translate.rs      machine translation of added languages (DeepL)
    extensions.rs     extension list, search, install/update (Web Store, GitHub)
    ui/settings.rs    Settings menu and its pages
    hotkey.rs         Esc on a real keyboard → home (XInput2 raw events)
    webapps.rs        web app tiles added from Settings (webapps.toml)
    wmclose.rs        clean close (WM_DELETE_WINDOW) so browsers save logins
    locales/          en.toml, fr.toml, es.toml (built into the binary)
```

Threads: **UI** (egui, repaints only when needed: ~1 fps when idle, for the
clock), **gamepad** (gilrs at 60–120 Hz; also handles "home" while an app is
in front), **ipc** (socket).

## Install

Debian, Ubuntu, Mint, Raspberry Pi OS: install the `.deb`.

```sh
sudo apt install ./convergence_0.1.0-1_amd64.deb
sudo apt remove convergence            # your settings in ~/.config/convergence stay
```

It installs `/usr/bin/convergence`, the **Convergence TV** login session and
the uinput rule (the controller drives apps without a reboot). Apt pulls the
libraries it needs and recommends Chromium.

### Building the .deb

Needs Rust ≥ 1.80, the build packages below and `dpkg-dev`. No root needed.

```sh
packaging/build-deb.sh                 # → target/debian/convergence_<version>-1_<arch>.deb
packaging/build-deb.sh --small         # smaller binary for low-power boxes
```

The package's Maintainer is `$DEBFULLNAME <$DEBEMAIL>`, or your git name and
email. Build on the oldest release you target (the package requires at least
the glibc it was built with) and on each architecture (amd64, arm64…).

Other distributions: build and install by hand as described below.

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
In an app, **Esc** on a real keyboard closes it and goes back home (X11; the
pad's B button still sends Escape *to* the app).
Mouse: hover to focus, click to open. For a keyboard "home" key, bind
`convergence home` to a shortcut in your window manager (e.g. Super+Esc).

## Configuration

`~/.config/convergence/config.toml` is written on first run (see
`convergence --print-default-config`). Each `[[app]]` block is one tile:

```toml
[[app]]
name = "YouTube"
subtitle = "TV interface"                # optional (web app: its site)
kind = "webapp"                         # native | webapp | browser | settings
url = "https://www.youtube.com/tv"
user_agent = "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) …"   # optional
icon = "youtube"                        # film music play globe tv gamepad folder app,
                                        # or a logo: youtube spotify kodi crunchyroll
color = "rose"                          # cyan green rose indigo amber violet
controller = "keyboard"                 # or "passthrough" (app reads the pad itself)
back = "escape"                         # or "browser" (Alt+Left)
args = []                               # extra command-line args
extensions = ["ublock-origin-lite"]     # webapp/browser: unpacked extensions in
                                        # ~/.local/share/convergence/extensions/
# id = "youtube"                        # defaults to a slug of the name
```

### Settings tile and extensions

A tile with `kind = "settings"` opens **Settings**, a menu of sections
(the top-left label shows the path, e.g. `CONVERGENCE UI › SETTINGS › EXTENSIONS`):

- **Display**: home screen tiles as one horizontal row, or a grid 4 tiles
  wide scrolling vertically (the welcome title scrolls with it). Both layouts
  are cards: move between them like home tiles, A picks one, and the one in
  use is marked *Active*. Saved in `~/.config/convergence/preferences.toml`
  (written by the shell; `config.toml` is never rewritten).
- **Language**: English, Français, Español, plus any language added as a
  file (see *Translating* below). A switches at once; saved in
  `preferences.toml`. *Add a language…* at the end of the list offers ~30
  more (Deutsch, Italiano, Português, Polski, Русский…): picking one creates
  `~/.config/convergence/locales/<code>.toml` holding the English texts and
  has DeepL translate it in the background (see below). Reopening the
  page re-reads the files and shows how much of each is translated;
  untranslated texts show in English.
- **System apps**: programs installed on the computer.
  - **Steam** is built in. When it is installed (system package, e.g.
    `steam-installer`, or the Flathub Flatpak), its tile appears on the home
    screen by itself, with the Steam logo, and opens Big Picture
    (`steam -bigpicture steam://open/bigpicture`: the flag for a fresh start,
    the link for a Steam already running). Steam reads the controller itself.
  - Convergence follows the Big Picture window. Leaving Big Picture from
    inside Steam brings the home screen back, so Steam's desktop window never
    shows on the TV.
  - Steam may already be running (in the tray, say). The command then hands
    over and quits at once. Convergence still follows the window: the
    controller stays with Steam while it is open, and Convergence gives up
    after 30 s if it never shows.
  - **Back home, Steam is stopped**, whichever way you go back: Guide, A on
    the "Steam is open" screen, `convergence home`, or leaving Big Picture.
    Convergence runs `steam -shutdown` (Steam's clean exit;
    `flatpak run com.valvesoftware.Steam -shutdown` for the Flatpak).
    - A Steam that isn't running is left alone, so the command can't start
      it instead.
    - If Steam is still there 5 s later, the usual fallback applies:
      SIGTERM, then kill.
  - When Steam is missing, the list shows it as *Disabled*, and **A** twice
    installs it in the background. With Flatpak available, that is
    `flatpak install --user flathub com.valvesoftware.Steam`: no password,
    about a gigabyte to download. Otherwise it runs
    `pkexec apt-get install steam-installer`, which asks for the
    administrator password in a desktop session's password dialog.
  - Installed, **A** twice hides its tile and **A** shows it again.
  - A Steam tile written in `config.toml` takes precedence over the built-in one.
  - *Add a system app…* lists the programs of the applications menu (their
    `.desktop` files, Flatpak ones included). Typing filters the list as you
    go: names starting with the text come first, then words of the name,
    generic names, keywords and executables. A or Enter adds the program as
    a native tile, with its icon when the theme has a PNG. A command typed in
    full (`retroarch -f`) works too, if its program is on `$PATH`.
  - Added programs are saved in `webapps.toml` (`[[system]]`), and **A**
    twice removes one.
- **Web apps**: turn any site into a home tile. *Add* takes a
  link (`https://www.arte.tv`, `netflix.com`…), optionally after a name
  (`Ma radio https://radio.example.org`); otherwise the name comes from the
  address. Right after, the site's icon is fetched in the background (the
  page's `apple-touch-icon` / `icon` links, its web manifest, then
  `/favicon.ico`; SVG is skipped), saved in
  `~/.local/share/convergence/icons/`, and the tile takes it and its main
  colour (known services keep their drawn logo); added apps still without
  an icon get theirs at the next start, with the update check. The tile is
  an ordinary web app (full screen, own profile so logins are kept, B = back
  in history), placed before Settings. The list shows every web app tile, those from
  `config.toml` included. **A** twice on an added site removes its tile (its
  browser profile is kept); on a `config.toml` one it hides the tile from the
  home screen, and **A** on a hidden one shows it again (`config.toml` itself
  is left untouched). Saved in `~/.config/convergence/webapps.toml`.
- **Browser extensions**: the extensions in
  `~/.local/share/convergence/extensions/` with their version, origin and the
  tiles using them. *Check for updates* asks the Chrome Web Store /
  GitHub for the latest versions; **A** on an extension installs its update.
  A few seconds after the shell starts, it checks for updates in the
  background (retried a few times if the network isn't up yet, no messages).
  Updates found are marked with an orange dot on the Settings tile, the
  *Browser extensions* menu entry and the extension itself, which the
  page opens on.
- **› Add an extension**: one field (keyboard needed). Type a **name**
  to search the Chrome Web Store and pick a result with **A** (each result
  shows its publisher: the verified site at once, then the name from the
  extension's store page, fetched in the background), or paste a Web
  Store link / id or a GitHub `owner/repo` to install directly. The search
  reads the store's public search page (there is no search API), in the
  interface language: if Google changes it, links and ids keep working.

The **browser** tile loads every installed extension; **web app** tiles only
load those listed in their `extensions = [...]`. Installs and updates are
staged and swapped in only when complete, so a failed download leaves the
current version untouched; each folder remembers its origin in
`.convergence-source.json`. Needs `curl` and `unzip`. Only Manifest V3
extensions work in current Chromium.

Origins can also be pinned in the config:

```toml
[[extension]]
id = "ublock-origin-lite"               # folder name, used in `extensions = [...]`
name = "uBlock Origin Lite"             # optional, else read from manifest.json
github = "uBlockOrigin/uBOL-home"       # repository publishing releases…
asset = ".chromium.zip"                 # …and the end of the release file name
# webstore = "ddkjiahejlhfcafbddmgiahcphecmpfh"   # or a Chrome Web Store id
```

Global keys: `room` (top-left label, default "Convergence UI"), `title`, `subtitle`, `controller_label`
(left out: in the interface language), `browser`
(executable name or path; auto-detects chromium / google-chrome / brave / edge),
`chromium_args` (e.g. `["--enable-features=VaapiVideoDecodeLinuxGL"]` for
hardware video decoding).

Invalid tiles are skipped and reported on screen; a broken file falls back to
the default layout.

Texts left out of `config.toml` follow the interface language: the home
title and subtitle, the browser and settings tiles' names (`name` is
optional for those two; their `id` stays `browser` / `settings`, so the
browser profile doesn't change with the language) and tile subtitles (a web
app's is its site). Texts written in the file are shown as written.

## Translating

Every text on screen except names (apps, extensions, sites) comes from a
language file. English, French and Spanish are built in
(`crates/convergence/locales/`); English is the default, and any text
missing in a language shows in English.

To add a language without recompiling, use **Settings › Language › Add a
language…**, or copy [`en.toml`](crates/convergence/locales/en.toml) to
`~/.config/convergence/locales/<code>.toml` (e.g. `de.toml`) and set
`[meta] name` to the language's own name ("Deutsch"). Translate the texts,
reopen **Settings › Language** (no restart needed) and pick it. Plurals
have two forms, `one` and `other`: languages with more (Polish, Russian…)
have to make do with those two. A file named after a built-in
language (`fr.toml`) changes only the texts it contains. The format:

```toml
[meta]
name = "Deutsch"
plural = "0-1"        # only if 0 takes the singular, as in French

[home]
title = "Startseite"
empty_hint = "Füge [[app]]-Blöcke in {file} hinzu"     # {file}: keep, move freely
updates = { one = "Update", other = "{n} Updates" }   # forms for the number {n}
```

### Automatic translation

A language added from **Settings › Language › Add a language…** is
translated by [DeepL](https://www.deepl.com/pro-api), in the background,
with its progress on the language's row (about a minute). The list says
which languages DeepL offers; the others (Basque, Breton, Catalan,
Croatian, Galician, Icelandic, Occitan, Serbian, Swahili, Vietnamese) are
created in English, to translate by hand. A free DeepL key (500,000
characters a month; a language uses about 10,000) goes in `config.toml`:

```toml
[translation]
key = "…:fx"     # free keys end in :fx; paid keys work too
pause = 1        # seconds between requests
```

Texts go in batches of up to 50 with a pause in between, described to
DeepL as TV interface texts, in the informal register. `{placeholders}`
travel as XML tags DeepL leaves in place, and a translation that still
loses one stays in English. Only texts still identical to English are sent,
so corrections made by hand are kept, and the file is saved after each
batch. When done, `[meta] translated_by = "DeepL"` is written; if a run
stops (no key, quota used up, offline), choosing the language again
resumes it. A busy server or a network hiccup is retried after 30 s, a few
times. The key is passed to `curl` through stdin, never on its command line.

A file with a mistake is reported on screen at start-up and skipped. To ship
a language with the program, add the file to `locales/` and to `BUILT_IN` in
`i18n.rs`; `cargo test` checks that it has every key with the same
`{placeholders}` as English.

## Roadmap ideas

On-screen keyboard (pad text input in web apps) · settings screen (Wi-Fi,
audio output, resolution) · power menu · custom tile images · HDMI-CEC remote
(libcec) · optional in-process CEF web view · per-app pad mappings in config.

## License

MIT OR Apache-2.0
