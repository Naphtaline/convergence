# Convergence

A lightweight Smart-TV shell for Linux, written in Rust. Plug a small PC into a
TV and pick apps from a full-screen home screen with a game controller, or a
keyboard and trackpad.

![Home screen](docs/home.png)

| Settings | System apps |
|---|---|
| ![Settings](docs/settings.png) | ![System apps](docs/system-apps.png) |

## What it does

- **Web apps**: any site becomes a tile, opened full screen in Chromium with
  its own profile, so logins are kept.
- **Several web apps at once**: go home and a web app can stay open, paused
  and muted, to be picked up where you left it. When memory runs low, the
  one left the longest ago is closed.
- **YouTube without ads**: the YouTube tile opens the TV interface, made for
  a controller. Convergence's own filter removes its video ads and the
  sponsored tiles on its home screens, with nothing to install.
- **Spotify Connect**: while no app is open, phones on the local network
  see the TV in Spotify › Devices and can play music on it. It is turned on
  from Settings, which downloads the receiver
  ([spotifyd](https://github.com/Spotifyd/spotifyd)) the first time. It
  needs Spotify Premium.
- **System apps**: Steam and Kodi are built in: shown once installed, and
  installed from Settings when they're not. Steam opens in Big Picture and
  closes when you go home. Add any other program by typing its name. Every
  tile can leave the home screen from Settings: the ones added there are
  removed, the ones written in `config.toml` are hidden (shown again with
  **A**).
- **Updates**: at start-up, Convergence itself (its GitHub releases), browser
  extensions and system apps (Flatpak or apt) are checked for updates. An
  orange dot leads to them in Settings, where **A** installs them. Convergence
  shows a progress bar, then restarts into the new version.
- **Controller everywhere**: inside apps, the pad works as a keyboard and
  mouse. The central **Guide** button (or **Esc** on a keyboard) offers to go
  home or quit the app; press it again to carry on where you were. Apps that support a pad themselves (Steam, Kodi) have it all to
  themselves.

Everything is set up from the **Settings** tile:

| Page | |
|---|---|
| Display | tiles in a row or a grid |
| Resolution | the TV's native one by default; another is kept only if you confirm it within 15 s |
| Language | English, French, Spanish, or ~30 more translated by DeepL |
| System apps | Steam, Kodi, and any program installed on the computer; hide or remove tiles |
| Web apps | add a site from its link, hide or remove tiles |
| Spotify Connect | the TV as a Spotify device for phones, while no app is open |
| Browser extensions | install from the Chrome Web Store or GitHub, with updates |
| Software update | new versions of Convergence: download, install, restart |
| Terminal | opens a terminal, in case something needs fixing by hand |
| Turn off | shuts the computer down, after a second **A** |

## Install

Debian, Ubuntu or Linux Mint on a 64-bit PC (amd64): download the `.deb` from
the [releases](https://github.com/Naphtaline/convergence/releases) and install
it.

```sh
wget -O /tmp/convergence.deb https://github.com/Naphtaline/convergence/releases/download/1.0.7/convergence_1.0.7-1_amd64.deb
sudo apt install /tmp/convergence.deb      # apt pulls the libraries it needs
```

Then choose **Convergence TV** at the login screen, or [start it on
boot](#start-on-boot). `sudo apt remove convergence` uninstalls it and keeps
your settings.

Later versions install from **Settings › Software update**, without a
password: the package lets the user at the TV install official releases only
(the file must match the SHA-256 GitHub publishes for a release of this
repository, and be newer than the one installed).

To build the `.deb` yourself (Raspberry Pi OS and other architectures, or the
latest code), with
Rust, `dpkg-dev` and the packages listed under [Build from
source](#build-from-source):

```sh
git clone https://github.com/Naphtaline/convergence.git && cd convergence
packaging/build-deb.sh                                  # add --small for low-power boxes
sudo apt install ./target/debian/convergence_*.deb
```

## Build from source

For other distributions, or to hack on it. Rust ≥ 1.80, plus:

```sh
# Debian / Ubuntu / Linux Mint / Raspberry Pi OS
sudo apt install build-essential pkg-config libudev-dev libx11-dev libxcursor-dev \
     libxrandr-dev libxi-dev libxkbcommon-dev libgl1-mesa-dev libwayland-dev chromium
# Fedora
sudo dnf install gcc pkgconf systemd-devel libX11-devel libXcursor-devel libXrandr-devel \
     libXi-devel libxkbcommon-devel mesa-libGL-devel wayland-devel chromium
# Arch
sudo pacman -S base-devel systemd libx11 libxcursor libxrandr libxi libxkbcommon mesa wayland chromium
```

```sh
cargo run --release -- --windowed     # try it in a window
cargo test
```

To install it by hand (what the `.deb` does), from the source folder:

```sh
cargo build --release
# The shell and the Convergence TV login session
sudo install -m755 target/release/convergence packaging/convergence-session /usr/local/bin/
sudo cp packaging/convergence.desktop /usr/share/xsessions/
# Let the pad drive apps (uinput)
sudo cp packaging/99-convergence-uinput.rules /etc/udev/rules.d/
echo uinput | sudo tee /etc/modules-load.d/uinput.conf
sudo modprobe uinput && sudo udevadm control --reload && sudo udevadm trigger
```

Then choose **Convergence TV** at the login screen, or start it on boot.

## Start on boot

For a TV box: log in automatically, straight into Convergence, on Ubuntu,
Linux Mint, Fedora or Arch. This uses LightDM, a login manager that starts
X11 sessions on every distribution (GDM, Ubuntu's and Fedora's default, is
phasing them out).

**1. Install LightDM**, and Openbox (a small window manager that keeps
focus and full-screen apps in order):

```sh
# Ubuntu
sudo apt install lightdm lightdm-gtk-greeter openbox    # pick "lightdm" when asked
# Linux Mint (already uses LightDM)
sudo apt install openbox
# Fedora
sudo dnf install lightdm lightdm-gtk xorg-x11-server-Xorg xrandr openbox
sudo systemctl enable --force lightdm
# Arch
sudo pacman -S lightdm lightdm-gtk-greeter xorg-server xorg-xrandr openbox
sudo systemctl enable --force lightdm
```

**2. Log in automatically into Convergence TV** (the same everywhere; run it as
the user who will watch TV):

```sh
sudo groupadd -rf autologin && sudo gpasswd -a "$USER" autologin
sudo mkdir -p /etc/lightdm/lightdm.conf.d
printf '[Seat:*]\nautologin-user=%s\nautologin-session=convergence\nuser-session=convergence\n' "$USER" \
    | sudo tee /etc/lightdm/lightdm.conf.d/90-convergence.conf
sudo reboot
```

The file is named `90-…` so it loads after the distribution's own settings
(Mint's `70-linuxmint.conf` picks Cinnamon). To undo it, delete that file and
reboot. To go back to GDM: `sudo dpkg-reconfigure lightdm` on Ubuntu,
`sudo systemctl enable --force gdm` on Fedora.

## Controls

| | Home screen | Inside an app |
|---|---|---|
| D-pad / left stick | move | arrow keys |
| **A** | open | Enter |
| **B** | back | Escape |
| Right stick · RT / LT | – | mouse · left / right click |
| **Guide**, or **Back** + **Start** | – | **asks to quit the app** (see below) |

Over an app, the question has these buttons: **Home** (web apps only),
**Quit** and **Back to the app** (also Guide or B again, Esc again). The app
keeps running, untouched, until you choose, and keeps playing behind the
question.

**Home** leaves the web app open in the background: its videos and music are
paused, its tabs muted, and its tile says "Paused". Open the tile again to
carry on. As many web apps stay open as memory allows: when an app needs
room to open, or memory runs low, those left the longest ago are closed.

**Quit** zooms out of the app, still playing, into its tile while its sound
fades out; home is back at once, the app finishes closing in the background,
and no other app opens until it is closed.

Steam, Kodi and tiles with `controller = "passthrough"` read the pad
themselves: Convergence ignores it completely there, Guide included. Go home
by quitting from the app's own menu, or with Esc on a keyboard.

On a keyboard: arrows, Enter and Esc; in an app, Esc asks to quit it (the app
never sees that key). The volume keys work everywhere and show a volume
slider over the screen. At home, the play /
pause, next and previous keys drive Spotify Connect; in an app, they go to
the app. From a script: `convergence home` (quits at once),
`convergence launch <id>`.

## Configuration

Settings are saved for you. To change the default tiles, edit
`~/.config/convergence/config.toml` (written on first run):

```toml
[[app]]
name = "YouTube"
kind = "webapp"                  # native | webapp | browser | settings
url = "https://www.youtube.com/tv"

[[app]]
name = "Kodi"
kind = "native"
command = ["kodi"]
controller = "passthrough"       # Kodi reads the pad itself
```

Optional keys: `icon`, `color`, `subtitle`, `extensions`, `args`.
`convergence --print-default-config` prints the default file, with every key
explained. The DeepL key for translations goes in `[translation] key = "…"`.

## Translating

Language files are in [`crates/convergence/locales/`](crates/convergence/locales/).
Add one from **Settings › Language** (DeepL translates it), or copy
[`en.toml`](crates/convergence/locales/en.toml) to
`~/.config/convergence/locales/<code>.toml` and translate it by hand.

## How it works

Web apps run in Chromium in kiosk mode, as a separate process, so the shell
stays at a few MB while you watch something.

Ad blockers such as uBlock Origin Lite target YouTube's desktop site and leave
its TV interface alone. Convergence therefore ships a small extension,
[`assets/youtube-tv-ad-filter`](crates/convergence/assets/youtube-tv-ad-filter/),
inside the binary. It is written to
`~/.local/share/convergence/builtin-extensions/` at start-up, and every web
app tile on youtube.com loads it. It runs in the page before YouTube's
scripts and removes the ad schedule from the player data (`adPlacements`,
`playerAds`, `adSlots`). It also drops the ad tiles (`adSlotRenderer`) from
the screens listing videos. Chromium's log
(`--enable-logging=stderr`) shows how many entries it removed. The controller is read on its
own thread, so Guide works whatever web app is in front.

Web apps in the background are paused by another small extension,
[`assets/background-pause`](crates/convergence/assets/background-pause/),
loaded by every Chromium window. The shell tells it when through Chromium's
native messaging: Chromium starts `convergence` as a relay, declared in the
app's profile for this extension only, so nothing listens on the network.
Browsers that refuse `--load-extension` (Google Chrome) only get **Quit**.

Spotify Connect is spotifyd, run by the shell while the home screen is on
screen and stopped (SIGINT) as soon as an app opens, so only one of them
plays. It sits in `~/.local/share/convergence/spotifyd/` with its login
cache. Phones find it on the local network by zeroconf (mDNS), with no
login on the TV. Its sound goes through PulseAudio or PipeWire when there
is one.

`convergence-core` holds the logic (tiles, launching, process supervision,
pad input, uinput). `convergence` is the egui interface, Settings and its
helpers. `packaging/` builds the `.deb`.

## License

MIT OR Apache-2.0
