//! Use the system's sans-serif (regular + bold) via fontconfig, so the shell
//! matches the desktop and gets a real bold weight for titles.

use std::path::PathBuf;
use std::process::Command;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

/// Font family name for bold text.
pub const BOLD: &str = "bold";

fn fc_match(pattern: &str) -> Option<PathBuf> {
    let out = Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
    let path = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    path.is_file().then_some(path)
}

fn first_existing(paths: &[&str]) -> Option<PathBuf> {
    paths.iter().map(PathBuf::from).find(|p| p.is_file())
}

fn load(path: Option<PathBuf>) -> Option<Vec<u8>> {
    std::fs::read(path?).ok()
}

/// The system's bold sans-serif (also drawn by the volume slider).
pub fn bold_bytes() -> Option<Vec<u8>> {
    load(fc_match("sans:bold").or_else(|| {
        first_existing(&[
            "/usr/share/fonts/opentype/inter/Inter-Bold.otf",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ])
    }))
}

pub fn install(ctx: &egui::Context) {
    let regular = load(fc_match("sans:regular").or_else(|| {
        first_existing(&[
            "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ])
    }));
    let bold = bold_bytes();

    let mut defs = FontDefinitions::default();
    if let Some(bytes) = regular {
        defs.font_data.insert("system-regular".into(), FontData::from_owned(bytes));
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "system-regular".into());
    }
    let mut bold_family = Vec::new();
    if let Some(bytes) = bold {
        defs.font_data.insert("system-bold".into(), FontData::from_owned(bytes));
        bold_family.push("system-bold".to_string());
    }
    // Fallbacks (emoji, missing glyphs) come from the proportional stack.
    bold_family.extend(defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    defs.families.insert(FontFamily::Name(BOLD.into()), bold_family);
    ctx.set_fonts(defs);
}
