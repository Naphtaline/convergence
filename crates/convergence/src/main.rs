//! Convergence — a lightweight Smart-TV shell for Linux.
//!
//! ```text
//! convergence                 start the shell (full screen)
//! convergence --windowed      start in a 1280×720 window (development)
//! convergence home            close the foreground app, show the launcher
//! convergence launch <id>     open an app by id
//! convergence show | quit
//! ```

// First: the `tr!` macro is used by every module below.
#[macro_use]
mod i18n;
mod adfilter;
mod background;
mod config;
mod display;
mod extensions;
mod gamepad;
mod prefs;
mod selfupdate;
mod siteicon;
mod spotify;
mod hotkey;
mod audiofade;
mod curtain;
mod livecap;
mod mediakeys;
mod memory;
mod osd;
mod state;
mod systemapps;
mod terminal;
mod translate;
mod ui;
mod webapps;
mod wmclose;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{mpsc, Arc};

use convergence_core::ipc::{self, Command};
use convergence_core::launch::{discover_browser, BrowserSettings};
use convergence_core::paths;
use eframe::egui;

use state::{Shared, UiEvent};

const HELP: &str = "\
Convergence — Smart-TV shell

USAGE:
    convergence [--windowed] [--config <file>]
    convergence home | show | quit | launch <app-id>
    convergence --print-default-config

Bind `convergence home` to a key in your window manager for a keyboard
\"home\" button. Config: ~/.config/convergence/config.toml";

struct Args {
    windowed: bool,
    config: Option<PathBuf>,
    command: Option<Command>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args { windowed: false, config: None, command: None };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("convergence {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--print-default-config" => {
                print!("{}", config::DEFAULT_CONFIG);
                std::process::exit(0);
            }
            "--windowed" | "-w" => args.windowed = true,
            "--config" | "-c" => {
                args.config = Some(it.next().ok_or("--config needs a path")?.into());
            }
            "home" => args.command = Some(Command::Home),
            "show" => args.command = Some(Command::Show),
            "quit" => args.command = Some(Command::Quit),
            "launch" => {
                args.command = Some(Command::Launch(it.next().ok_or("launch needs an app id")?));
            }
            other => return Err(format!("unknown argument {other:?} (see --help)")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    // Started by Chromium for the extension that pauses background apps.
    if std::env::args().nth(1).is_some_and(|a| a.starts_with("chrome-extension://")) {
        return background::native_host();
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("convergence: {e}");
            return ExitCode::from(2);
        }
    };
    let socket = paths::socket_path();

    // Client mode: talk to the running shell.
    if let Some(cmd) = &args.command {
        return match ipc::send(&socket, cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("convergence: shell not reachable at {} ({e})", socket.display());
                ExitCode::FAILURE
            }
        };
    }
    // Single instance: a second start just raises the first one.
    if ipc::is_running(&socket) {
        let _ = ipc::send(&socket, &Command::Show);
        eprintln!("convergence: already running");
        return ExitCode::SUCCESS;
    }

    // The previous shell may have ended without closing its web apps.
    let left = convergence_core::leftovers::close(&paths::profiles_dir(), wmclose::request_close);
    if left > 0 {
        eprintln!("convergence: closed {left} web app(s) left by the previous run");
    }

    // The language first: the config's default texts are in it.
    let prefs_path = paths::preferences_file();
    let prefs = prefs::Preferences::load(&prefs_path);
    let language_warnings = i18n::init(Some(&paths::config_dir().join("locales")), &prefs.language);

    let config_path = args.config.unwrap_or_else(paths::config_file);
    let loaded = config::load(&config_path);
    let mut warnings = loaded.warnings;
    warnings.extend(language_warnings);
    // The TV's resolution before the window opens (it covers the screen).
    // Not in a window: that's a desktop's screen, not the TV's.
    if !args.windowed {
        if let Some(e) = display::startup(&prefs.resolution) {
            warnings.push(tr!("resolution.failed", error = e));
        }
    }
    for w in &warnings {
        eprintln!("convergence: {w}");
    }

    let mut cfg = loaded.config;
    let cfg_extensions = std::mem::take(&mut cfg.extensions);
    let browser = discover_browser(cfg.browser.as_deref()).map(|executable| BrowserSettings {
        executable,
        profiles_dir: paths::profiles_dir(),
        extensions_dir: paths::extensions_dir(),
        extra_args: cfg.chromium_args.clone(),
        youtube_ad_filter: adfilter::install(&paths::builtin_extensions_dir()),
        background_pause: background::install(&paths::builtin_extensions_dir()),
    });
    let webapps_path = paths::webapps_file();
    let (added, webapps_warning) = webapps::load(&webapps_path);
    warnings.extend(webapps_warning);
    let (merged, merge_warnings) = webapps::merge(systemapps::without_missing(&loaded.apps), &added, systemapps::installed_tiles(&loaded.apps));
    warnings.extend(merge_warnings);
    let needs_browser = merged.iter().any(|a| a.kind.uses_browser());
    if browser.is_none() && needs_browser {
        warnings.push(tr!("launch.no_browser_warning"));
    }
    let labels = ui::Labels {
        room: cfg.room,
        title: cfg.title,
        subtitle: cfg.subtitle,
        controller_label: cfg.controller_label,
    };

    audiofade::recover();
    let shared = Arc::new(Shared::new());
    let links = background::serve(paths::background_socket_path());
    let (tx, rx) = mpsc::channel::<UiEvent>();

    let viewport = egui::ViewportBuilder::default()
        .with_title("Convergence")
        .with_app_id("convergence")
        .with_inner_size([1280.0, 720.0])
        .with_min_inner_size([640.0, 360.0])
        .with_fullscreen(!args.windowed)
        .with_decorations(args.windowed);
    let options = eframe::NativeOptions { viewport, vsync: true, ..Default::default() };

    let apps = loaded.apps;
    let ext_sources = cfg_extensions;
    let translation = cfg.translation.clone();
    let shared_for_ui = shared.clone();
    let result = eframe::run_native(
        "Convergence",
        options,
        Box::new(move |cc| {
            ui::install_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());

            gamepad::spawn(shared.clone(), tx.clone(), cc.egui_ctx.clone());
            hotkey::spawn(shared.clone(), tx.clone(), cc.egui_ctx.clone());
            mediakeys::spawn(shared.clone(), tx.clone(), cc.egui_ctx.clone());

            let (ipc_shared, ipc_tx, ipc_ctx) = (shared.clone(), tx.clone(), cc.egui_ctx.clone());
            if let Err(e) = ipc::serve(socket, move |cmd| {
                // Stop right here: works even if the UI isn't being drawn.
                if cmd == Command::Home {
                    ipc_shared.go_home();
                }
                let _ = ipc_tx.send(UiEvent::Ipc(cmd));
                ipc_ctx.request_repaint();
            }) {
                eprintln!("convergence: control socket unavailable: {e}");
            }

            let ext = ui::ExtensionSettings { dir: paths::extensions_dir(), sources: ext_sources, translation };
            let prefs = ui::PrefsFile { path: prefs_path, prefs };
            let config = ui::ConfigFile { path: config_path, apps };
            let webapps = ui::WebAppsFile { path: webapps_path, saved: added };
            Ok(Box::new(
                ui::LauncherApp::new(labels, config, webapps, browser, ext, prefs, shared_for_ui, tx, rx, warnings)
                    .background_links(links)
                    .fill_screen(!args.windowed),
            ))
        }),
    );
    if selfupdate::RESTART.load(std::sync::atomic::Ordering::SeqCst) {
        restart();
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("convergence: {e}");
            ExitCode::FAILURE
        }
    }
}

/// After an update: replace this process with the new version, same
/// arguments. Only returns if that failed; the session script then starts
/// the shell again (it restarts it after a failure exit).
fn restart() {
    use std::os::unix::process::CommandExt;
    let program = selfupdate::restart_program();
    let err = std::process::Command::new(&program).args(std::env::args_os().skip(1)).exec();
    eprintln!("convergence: can't restart {}: {err}", program.display());
    std::process::exit(1);
}
