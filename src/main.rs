#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod convert;
mod datasrc;
mod delay;
mod designer;
mod extras;
mod guests;
mod lut;
mod media;
mod midi;
mod mixer;
mod netvideo;
mod ptz;
mod settings;
mod social;
mod sources;
mod streamcfg;
mod browser;
mod loudness;
mod vcam;
mod files;
mod warp;
mod web;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut screenshot: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--screenshot" && i + 1 < args.len() {
            screenshot = Some(PathBuf::from(&args[i + 1]));
            i += 1;
        }
        i += 1;
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1600.0, 900.0])
        .with_min_inner_size([1100.0, 680.0])
        .with_title("TakeDeck – Live-Bildmischer");
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport,
        // the mixer keeps its own steady pace (a multiple of the broadcast's frame rate)
        vsync: false,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }

    eframe::run_native(
        "TakeDeck",
        options,
        Box::new(move |cc| {
            more_signs(&cc.egui_ctx);
            Ok(Box::new(mixer::MixerApp::new(cc, screenshot)))
        }),
    )
}

/// Arrows, dots and other signs the built-in letters lack come from the Windows symbol font.
fn more_signs(ctx: &egui::Context) {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let Ok(data) = std::fs::read(std::path::Path::new(&dir).join("Fonts").join("seguisym.ttf")) else { return };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("zeichen".into(), std::sync::Arc::new(egui::FontData::from_owned(data)));
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(fam).or_default().push("zeichen".into());
    }
    ctx.set_fonts(fonts);
}
