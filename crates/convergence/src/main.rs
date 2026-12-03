//! Convergence — a lightweight Smart-TV shell for Linux.
//!
//! ```text
//! convergence                 start the shell (full screen)
//! convergence --windowed      start in a 1280×720 window (development)
//! convergence home            close the foreground app, show the launcher
//! convergence launch <id>     open an app by id
//! convergence show | quit
//! ```

mod config;
mod gamepad;
mod state;
mod ui;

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

    let config_path = args.config.unwrap_or_else(paths::config_file);
    let loaded = config::load(&config_path);
    let mut warnings = loaded.warnings;
    for w in &warnings {
        eprintln!("convergence: {w}");
    }

    let cfg = loaded.config;
    let browser = discover_browser(cfg.browser.as_deref()).map(|executable| BrowserSettings {
        executable,
        profiles_dir: paths::profiles_dir(),
        extra_args: cfg.chromium_args.clone(),
    });
    let needs_browser = loaded.apps.iter().any(|a| !matches!(a.kind, convergence_core::apps::AppKind::Native { .. }));
    if browser.is_none() && needs_browser {
        warnings.push("Aucun navigateur Chromium trouvé : les applis web ne pourront pas s'ouvrir.".into());
    }
    let labels = ui::Labels {
        room: cfg.room,
        title: cfg.title,
        subtitle: cfg.subtitle,
        controller_label: cfg.controller_label,
    };

    let shared = Arc::new(Shared::new());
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
    let shared_for_ui = shared.clone();
    let result = eframe::run_native(
        "Convergence",
        options,
        Box::new(move |cc| {
            ui::install_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());

            gamepad::spawn(shared.clone(), tx.clone(), cc.egui_ctx.clone());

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

            Ok(Box::new(ui::LauncherApp::new(labels, apps, browser, shared_for_ui, rx, warnings)))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("convergence: {e}");
            ExitCode::FAILURE
        }
    }
}
