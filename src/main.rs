#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod asio;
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
mod sdi;
mod settings;
mod social;
mod sources;
mod streamcfg;
mod browser;
mod loudness;
mod vcam;
mod files;
mod pool;
mod tie;
mod vst;
mod warp;
mod web;

use std::path::PathBuf;

#[global_allocator]
static MEMORY: pool::Pool = pool::Pool::new();

/// TakeDeck starts itself once more for drivers of other makers, so that their crashes stay outside.
fn helper(args: &[String]) -> bool {
    match (args.first().map(|a| a.as_str()), args.get(1)) {
        (Some("--sdi"), Some(_)) => sdi::host(&args[1..]),
        (Some("--sdi-list"), _) => sdi::list(),
        (Some("--asio"), Some(name)) => asio::host(name, false),
        (Some("--asio-info"), Some(name)) => asio::host(name, true),
        (Some("--vst"), Some(file)) => vst::host(file, Some(args.get(2).map_or("", |c| c.as_str()))),
        (Some("--vst-list"), Some(file)) => vst::host(file, None),
        _ => return false,
    }
    true
}

/// Lets the test program play the helper as well (see `tie::own_exe`).
#[test]
#[ignore]
fn helper_program() {
    let Ok(a) = std::env::var("TAKEDECK_HELPER") else { return };
    helper(&a.split('\u{1}').map(String::from).collect::<Vec<_>>());
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if helper(&args[1..]) {
        return Ok(());
    }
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

    stay_awake();
    eframe::run_native(
        "TakeDeck",
        options,
        Box::new(move |cc| {
            if let Some(gl) = &cc.gl {
                eframe::egui_glow::takedeck::init(gl);
            }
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

/// Windows slows programs down that are minimised or covered. A broadcast must go on at full speed.
#[cfg(windows)]
fn stay_awake() {
    #[repr(C)]
    struct Throttling {
        version: u32,
        control: u32,
        state: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetPriorityClass(process: isize, class: u32) -> i32;
        fn SetProcessInformation(process: isize, what: i32, data: *const core::ffi::c_void, size: u32) -> i32;
    }
    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(ms: u32) -> u32;
    }
    // SAFETY: plain calls about the own process; the structure lives long enough
    unsafe {
        let p = GetCurrentProcess();
        // ABOVE_NORMAL_PRIORITY_CLASS; the ffmpeg helpers get the same (see ffmpeg_cmd)
        SetPriorityClass(p, 0x8000);
        // ProcessPowerThrottling: neither slower cores nor coarser timers
        let t = Throttling { version: 1, control: 1 | 4, state: 0 };
        SetProcessInformation(p, 4, (&t as *const Throttling).cast(), std::mem::size_of::<Throttling>() as u32);
        timeBeginPeriod(1);
    }
}

#[cfg(not(windows))]
fn stay_awake() {}
