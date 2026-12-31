# Changelog

## 1.0.7

- **Several web apps open at once.** Guide / Esc in a web app now offers
  **Home** next to Quit: the app stays open in the background, its videos and
  music paused and its tabs muted, and carries on from there when its tile is
  opened again. When memory runs low, the app left the longest ago is closed.
- **The controller is left entirely to apps that support it** (Steam, Kodi,
  and tiles with `controller = "passthrough"`). Guide and Back + Start no
  longer ask to quit them: they reach the app only, like Steam's own menu.
  To go home, quit from the app's menu, or press Esc on a keyboard.
- **Settings › Turn off** shuts the computer down, after a second **A**. Web
  apps left open are closed cleanly first.
- **The time over apps.** Guide / Esc in an app also shows the time, at the
  top right.
- **No more white flash when a web app opens.** The colours of its tile stay
  on screen until the page shows something (10 s at most).
- **Web apps no longer stay silent.** Stopped while the sound of an app was
  fading out, Convergence left every web app at 0 % for good. The volume is
  now set back at the next start.
- **Nothing plays on after a crash.** Web apps left open by a Convergence
  that ended abruptly are closed when it starts again.
- **The version** is shown in small after the name, at the top left.
- **Spotify Connect is gone.** Spotify now refuses its decryption keys to a
  growing number of accounts using open-source receivers such as spotifyd:
  phones saw the TV, but nothing played. The Spotify tile (web app) stays.
  The receiver downloaded by an earlier version can be deleted:
  `~/.local/share/convergence/spotifyd/`.

## 1.0.6

- **Steam opens again under a desktop's window manager** (Cinnamon…).
  Its Big Picture window opened behind Convergence, which stayed on
  "Steam is open". Convergence now brings it to the front as soon as it
  appears.

## 1.0.5

- **Volume slider.** The volume keys show a slider at the top of the
  screen, with the level in percent (crossed-out speaker when muted), over
  the home screen and over apps alike. It goes away 1.5 s after the last
  key.

## 1.0.4

- **Multimedia keys of the keyboard.** The Convergence session has no
  desktop environment, so nothing handled them. The volume keys (up,
  down, mute) now change the volume everywhere, up to 100 %, through
  PipeWire, PulseAudio or ALSA. At home, a toast shows the new volume.
  At home, play / pause, next, previous and stop drive Spotify Connect
  (any MPRIS player). In an app they are left to the app, which handles
  them itself (YouTube, Kodi…).
- **Home comes back at once when you quit an app.** The app closes in the
  background (a browser may take a few seconds to save its logins); its
  tile says "Closing…" meanwhile. You can move around the home screen, but
  no app opens until it is closed.
- **Animated transitions.** Opening an app zooms into its tile, which fills
  the screen while the app starts. Quitting zooms out of the app, back into
  its tile: the app keeps playing as it shrinks, and its sound fades out at
  the same pace (only the app's sound: the TV's volume doesn't change).
- **"Quit YouTube?" over the app as it plays**, instead of a still picture.

## 1.0.3

- **Spotify Connect in the background.** While no app is open, the TV can
  show up in the Spotify app of every phone on the local network
  (Spotify › Devices): pick it there and the music plays on the TV, driven
  from the phone. It stops as soon as an app opens. Turn it on from
  **Settings › Spotify Connect**: the first time, **A** downloads
  [spotifyd](https://github.com/Spotifyd/spotifyd), a small open-source
  receiver (about 6 MB, checked against GitHub's checksum). The TV is listed
  under the room's name. Spotify Premium is needed, as for any Connect
  device.

## 1.0.2

- **YouTube without ads, for real.** uBlock Origin Lite and SponsorBlock
  don't act on YouTube's TV interface, so the ads still played. Convergence
  now ships its own filter. It removes the ads before a video, the
  sponsored banner at the top of the home screen and the sponsored tiles
  in the video rows. It works with any `config.toml`: every web app tile
  that opens youtube.com loads it, with nothing to install or configure.
  SponsorBlock stays useful for sponsor segments inside videos.
- **Kodi installed as a Flatpak** now opens from a `config.toml` tile that
  runs `kodi` (it said "kodi not found"): with no `kodi` command, the tile
  runs `flatpak run tv.kodi.Kodi`. The same goes for Steam.
- **Hide program tiles from `config.toml`.** Settings › System apps now
  lists them too; **A** twice hides one from the home screen, **A** shows it
  again, like the `config.toml` web apps. Tiles added from Settings are
  still removed for good.

## 1.0.1

- **Ask before quitting an app.** In an app, **Esc** on the keyboard or the
  central **Guide** button on the controller shows "Quit YouTube?" over the
  app, which keeps running meanwhile. **Enter** / **A** quits; **Esc**,
  **Guide** or **B** again goes back to the app, right where you were.
  The app never sees that Escape, so it doesn't go back a page behind the
  question.
- **Ad blocking in YouTube.** The default YouTube tile now loads
  uBlock Origin Lite and SponsorBlock once they are installed from
  Settings › Browser extensions. Existing installs keep their own
  `config.toml`: add `extensions = ["ublock-origin-lite", "sponsorblock"]`
  to the YouTube tile to get it.

## 1.0 — 2026-12-04

First stable release.

- **Software update** in Settings: new releases are found at start-up,
  downloaded with a progress bar, checked against GitHub's checksum and
  installed without a password; Convergence then restarts by itself.
- **Full screen** at the TV's native resolution, even without a window
  manager, and **Settings › Resolution** to pick another one (kept only if
  confirmed within 15 s).
- **Kodi** built in next to Steam: hidden until installed, installable
  from Settings.
- **Updates for system apps**: Steam, Kodi and added programs (Flatpak or
  apt) are checked at start-up, with the same orange dots as browser
  extensions.

## 0.1_rc

First public build: home screen of web apps and programs driven by a game
controller, Steam in Big Picture, browser extensions (uBlock Origin Lite…),
English / French / Spanish and DeepL translations, and Settings › Terminal.
