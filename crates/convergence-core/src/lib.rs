//! Core of the Convergence TV shell.
//!
//! Everything here is GUI-agnostic and dependency-free so it can be unit
//! tested headless and reused by other front-ends.
//!
//! * [`apps`]       – what a launcher tile is (native app, Chromium web app, browser)
//! * [`launch`]     – turns an app into a concrete command (Chromium `--app` kiosk windows)
//! * [`supervisor`] – runs one foreground app at a time and can always bring you home
//! * [`input`]      – controller routing: launcher navigation or keyboard/mouse emulation
//! * [`uinput`]     – virtual keyboard + mouse used to drive web apps with a gamepad
//! * [`ipc`]        – `convergence home` & friends, over a unix socket
//! * [`nav`]        – carousel focus / scrolling maths
//! * [`clock`], [`paths`] – small helpers

pub mod apps;
pub mod clock;
pub mod input;
pub mod ipc;
pub mod launch;
pub mod leftovers;
pub mod nav;
pub mod paths;
pub mod supervisor;
mod sys;
#[cfg(target_os = "linux")]
pub mod uinput;
