//! The mixer: state, switching logic, Abläufe, Automatik-Regeln, Ablaufliste,
//! drawing of the broadcast picture and the per-frame work.
//! The panels and the extra windows live in the two child modules.

mod panels;
mod windows;
mod fxwin;
mod streamwin;
mod multirec;
mod playlistwin;
mod replaywin;
mod tools;
mod service;
mod convwin;
mod datawin;
mod socialwin;
mod overlaywin;
mod flow;
mod scopes;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::audio;
use crate::warp;
use crate::web;
use crate::media::{self, AudioFeed, Encoder, Feed, Stinger};
use std::sync::mpsc::{channel, Receiver, Sender};

use egui::{pos2, vec2, Color32, FontId, Frame, Key, Margin, Painter, Rect, RichText, Sense, Stroke, UiBuilder};
use serde::{Deserialize, Serialize};

use crate::settings::{self, Page, Settings, ShortAction};
use crate::sources::{self, checker, draw_input, Input, SourceKind};

const RED: Color32 = Color32::from_rgb(214, 48, 49);
const ORANGE: Color32 = Color32::from_rgb(230, 140, 30);
const ACCENT: Color32 = Color32::from_rgb(45, 95, 160);
const BTN: Color32 = Color32::from_rgb(66, 66, 70);

static STYLE: AtomicUsize = AtomicUsize::new(0);

fn bg() -> Color32 {
    match STYLE.load(Ordering::Relaxed) {
        1 => Color32::from_rgb(10, 10, 12),
        2 => Color32::from_rgb(20, 26, 36),
        _ => Color32::from_rgb(24, 24, 27),
    }
}
fn panel() -> Color32 {
    match STYLE.load(Ordering::Relaxed) {
        1 => Color32::from_rgb(20, 20, 22),
        2 => Color32::from_rgb(30, 38, 52),
        _ => Color32::from_rgb(34, 35, 39),
    }
}
fn card() -> Color32 {
    match STYLE.load(Ordering::Relaxed) {
        1 => Color32::from_rgb(30, 30, 33),
        2 => Color32::from_rgb(40, 50, 66),
        _ => Color32::from_rgb(44, 45, 50),
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
enum TransKind {
    Fade,
    Zoom,
    Wipe,
    Slide,
    Doors,
    Dip,
    WipeDown,
    SlideUp,
    Box,
    Stinger,
    WipeLeft,
    WipeUp,
    WipeSlant,
    SlideRight,
    SlideDown,
    Cover,
    Fly,
    FlyTurn,
    CrossZoom,
    Cube,
    CubeBack,
    CubeZoom,
    Circle,
    Blinds,
    Merge,
}

pub fn trans_count() -> usize {
    TransKind::ALL.len()
}

impl TransKind {
    const ALL: [TransKind; 25] = [
        TransKind::Fade,
        TransKind::Dip,
        TransKind::Zoom,
        TransKind::CrossZoom,
        TransKind::Merge,
        TransKind::Wipe,
        TransKind::WipeLeft,
        TransKind::WipeDown,
        TransKind::WipeUp,
        TransKind::WipeSlant,
        TransKind::Slide,
        TransKind::SlideRight,
        TransKind::SlideUp,
        TransKind::SlideDown,
        TransKind::Cover,
        TransKind::Fly,
        TransKind::FlyTurn,
        TransKind::Cube,
        TransKind::CubeBack,
        TransKind::CubeZoom,
        TransKind::Circle,
        TransKind::Doors,
        TransKind::Box,
        TransKind::Blinds,
        TransKind::Stinger,
    ];
    fn name(self) -> &'static str {
        match self {
            TransKind::Fade => "Blende",
            TransKind::Zoom => "Zoom",
            TransKind::Wipe => "Wischen",
            TransKind::Slide => "Schieben",
            TransKind::Doors => "Tür",
            TransKind::Dip => "Über Schwarz",
            TransKind::WipeDown => "Wischen ↓",
            TransKind::SlideUp => "Schieben ↑",
            TransKind::Box => "Rahmen",
            TransKind::Stinger => "Stinger-Video",
            TransKind::WipeLeft => "Wischen ←",
            TransKind::WipeUp => "Wischen ↑",
            TransKind::WipeSlant => "Wischen schräg",
            TransKind::SlideRight => "Schieben →",
            TransKind::SlideDown => "Schieben ↓",
            TransKind::Cover => "Überdecken",
            TransKind::Fly => "Einfliegen",
            TransKind::FlyTurn => "Einfliegen mit Drehung",
            TransKind::CrossZoom => "Kreuzzoom",
            TransKind::Cube => "Würfel",
            TransKind::CubeBack => "Würfel rückwärts",
            TransKind::CubeZoom => "Würfel mit Zoom",
            TransKind::Circle => "Kreis",
            TransKind::Blinds => "Jalousie",
            TransKind::Merge => "Verwandeln (Ebenen wandern)",
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Slot {
    kind: TransKind,
    ms: u32,
    /// Which stinger video (0-7) the kind "Stinger-Video" plays.
    #[serde(default)]
    stinger: u8,
}

struct AutoTrans {
    kind: TransKind,
    stinger: usize,
    start: f64,
    dur: f64,
    from: Option<u32>,
    to: Option<u32>,
}

#[derive(Default, Clone, Copy)]
struct Overlay {
    id: Option<u32>,
    since: f64,
    leaving: Option<(u32, f64)>,
}

#[derive(PartialEq)]
enum StreamState {
    Off,
    Connecting(f64),
    Live(f64),
}

#[derive(Clone, Serialize, Deserialize)]
struct PlayItem {
    input: u32,
    secs: f32,
}

/// A named run-down list with its own options.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct NamedList {
    name: String,
    items: Vec<PlayItem>,
    looping: bool,
    slot: usize,
    /// Start with the item chosen in the list instead of the first one.
    from_selected: bool,
    /// Switch all overlays off when the list starts.
    clear_overlays: bool,
    /// Only go on with "Nächste" (no timing).
    manual: bool,
}

impl Default for NamedList {
    fn default() -> Self {
        NamedList { name: "Ablaufliste 1".into(), items: Vec::new(), looping: true, slot: 0, from_selected: false, clear_overlays: false, manual: false }
    }
}

fn default_slots() -> [Slot; 4] {
    [
        Slot { kind: TransKind::Fade, ms: 800, stinger: 0 },
        Slot { kind: TransKind::Zoom, ms: 600, stinger: 0 },
        Slot { kind: TransKind::Wipe, ms: 700, stinger: 1 },
        Slot { kind: TransKind::Slide, ms: 600, stinger: 2 },
    ]
}

#[derive(Serialize, Deserialize)]
struct Project {
    inputs: Vec<Input>,
    program: Option<u32>,
    preview: Option<u32>,
    #[serde(default = "default_slots")]
    slots: [Slot; 4],
    next_id: u32,
    #[serde(default)]
    master_volume: f32,
    #[serde(default)]
    playlist: Vec<PlayItem>,
    #[serde(default)]
    playlist_loop: bool,
    #[serde(default)]
    playlist_slot: usize,
    #[serde(default)]
    single_inputs: Vec<u32>,
    #[serde(default)]
    audio_outs: sources::AudioOuts,
    #[serde(default)]
    playlists: Vec<NamedList>,
    #[serde(default)]
    playlist_sel: usize,
    #[serde(default)]
    data_sources: Vec<crate::datasrc::DataSource>,
    #[serde(default)]
    replay_cams: Vec<u32>,
}

/// Whose sound settings the sound window shows.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FxTarget {
    /// 0 = sum, 1 = Bus A, 2 = Bus B.
    Out(usize),
    Input(u32),
}

enum Action {
    Preview(u32),
    /// A click on the source in the source bar (does what the source is set to).
    Click(u32),
    Send(u32),
    CutTo(u32),
    Close(u32),
    Edit(u32),
    Overlay(usize, u32),
    ToggleAudio(u32),
}

enum ConfirmAct {
    Quit,
    Remove(u32),
}

struct Confirm {
    text: String,
    act: ConfirmAct,
}

struct PlayRun {
    idx: usize,
    start: f64,
}

const CHOICE_KEY: &str = "neue_quelle";

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Camera,
    Video,
    Device,
    Image,
    Lower,
    Title,
    Color,
    Bars,
    Clock,
    Screen,
    Stream,
    Countdown,
    Ticker,
    Combo,
    Replay,
    Slides,
    Web,
    List,
    Sequence,
    Delay,
    Studio,
    Drawing,
    Dvd,
    PowerPoint,
    Window,
    Music,
    Ndi,
    Omt,
    Mix,
    Design,
    Guest,
    Conference,
    PcSound,
}

/// Search for NDI/OMT senders (runs in the background).
pub(crate) struct NetPick {
    pub proto: crate::netvideo::Proto,
    pub rx: Option<std::sync::mpsc::Receiver<Result<Vec<String>, String>>>,
    pub list: Option<Result<Vec<String>, String>>,
    pub manual: String,
}

pub struct MixerApp {
    settings: Settings,
    inputs: Vec<Input>,
    next_id: u32,
    program: Option<u32>,
    preview: Option<u32>,
    slots: [Slot; 4],
    auto: Option<AutoTrans>,
    tbar: f32,
    overlays: [Overlay; 8],
    ftb_on: bool,
    ftb: f32,
    master_volume: f32,
    master_muted: bool,
    master_level: f32,
    audio_outs: sources::AudioOuts,
    bus_levels: [f32; audio::N_BUS],
    pub(crate) fx_window: Option<FxTarget>,
    pub(crate) fx_tab: usize,
    pub(crate) vst_pick: fxwin::VstPick,
    pub(crate) mixer_open: [bool; 2],
    pub(crate) tools: tools::Tools,
    pub(crate) conv: convwin::ConvState,
    pub(crate) data: datawin::DataState,
    pub(crate) social: socialwin::SocialState,
    pub(crate) ovwin: overlaywin::OvWin,
    data_sources: Vec<crate::datasrc::DataSource>,
    recording: Option<f64>,
    stream: StreamState,
    single_rec: Option<f64>,
    single_inputs: Vec<u32>,
    playlist: Vec<PlayItem>,
    playlist_loop: bool,
    playlist_slot: usize,
    play: Option<PlayRun>,
    /// All run-down lists; the chosen one is worked on in the fields above.
    playlists: Vec<NamedList>,
    playlist_sel: usize,
    playlist_name: String,
    pl_from_sel: bool,
    pl_clear: bool,
    pl_manual: bool,
    pl_pick: Option<usize>,
    pl_avail: Option<u32>,
    scripts_running: Vec<flow::ScriptRun>,
    /// Asked to stop: name of the Ablauf ("" = all).
    script_stop: Option<String>,
    vars: HashMap<String, String>,
    /// Kinds whose file window is open.
    open_choices: Vec<Choice>,
    scopes: scopes::Scopes,
    /// Virtual camera and what it was started with.
    vcam: Option<(OffKey, crate::vcam::VCam)>,
    /// Slow changes: source, field, from, to, start, seconds.
    look_moves: Vec<(u32, usize, f32, f32, f64, f64)>,
    prev_overlays: [Option<u32>; 8],
    started: bool,
    fullscreen_on: [bool; 2],
    want_minimize: bool,
    show_add: bool,
    show_help: bool,
    show_stream: bool,
    show_single: bool,
    show_playlist: bool,
    editing: Option<u32>,
    confirm: Option<Confirm>,
    allow_close: bool,
    /// Clicks played by tests: place, pressed or let go.
    test_clicks: std::collections::VecDeque<Option<(egui::Pos2, bool)>>,
    service: service::Service,
    draft: Option<Settings>,
    page: Page,
    capture_key: Option<usize>,
    fs_tab: usize,
    script_sel: usize,
    prev_program: Option<u32>,
    prev_preview: Option<u32>,
    prev_rec: bool,
    prev_live: bool,
    last_autosave: f64,
    /// Running time of the program; `now` is its value for the current drawing.
    clock: std::time::Instant,
    now: f64,
    dt: f32,
    img_tx: Sender<(u32, Result<egui::ColorImage, String>)>,
    img_rx: Receiver<(u32, Result<egui::ColorImage, String>)>,
    want_snapshot: bool,
    test_photo: bool,
    snapshot_wait: Option<f64>,
    saving: Option<Receiver<Result<PathBuf, String>>>,
    toast: Option<(String, f64)>,
    program_rect: Rect,
    /// What the big broadcast picture shows: 0 = broadcast, 1/2 = like output window A/B, 3/4 = multiview 1/2.
    program_view: usize,
    /// Source editor: open tab, preview width, file facts of the edited video.
    edit_tab: usize,
    edit_pv: f32,
    edit_info: Option<(u32, std::sync::Arc<std::sync::Mutex<Option<String>>>)>,
    preview_rect: Rect,
    screenshot: Option<PathBuf>,
    frame: u32,
    shot_requested: bool,
    // real video via ffmpeg
    feeds: HashMap<u32, Feed>,
    /// Since when a live source is gone.
    feed_seen: HashMap<u32, f64>,
    feed_failed: HashSet<u32>,
    rec_enc: Option<Encoder>,
    /// Second recording (own settings) and sound-only recording.
    rec_enc2: Option<Encoder>,
    wav_rec: Option<(crate::extras::WavRecorder, f64)>,
    rec_tab: usize,
    out_tab: usize,
    mv_tab: usize,
    stream_encs: Vec<Encoder>,
    /// Stream delay / network buffer per destination and the output pictures streams use.
    stream_relays: Vec<crate::delay::DelayRelay>,
    stream_off: Vec<OffKey>,
    /// Fine settings window of a stream destination (number, draft destination, draft profile).
    pub(crate) stream_fine: Option<(usize, settings::StreamDest, settings::StreamProfile)>,
    /// Last problem per stream address.
    stream_errors: HashMap<String, String>,
    pub(crate) stream_tab: usize,
    pub(crate) stream_status: bool,
    mc_tracks: Vec<multirec::McTrack>,
    mc_off: Vec<OffKey>,
    mc_msgs: (Sender<String>, Receiver<String>),
    finishing: Vec<(String, Encoder)>,
    cam_rx: Option<Receiver<DeviceList>>,
    cam_list: Option<DeviceList>,
    show_devices: bool,
    // real sound
    audio: audio::Engine,
    afeeds: HashMap<u32, AudioFeed>,
    feed_looks: HashMap<u32, String>,
    probing: HashSet<u32>,
    dur_tx: Sender<(u32, Option<f64>)>,
    dur_rx: Receiver<(u32, Option<f64>)>,
    // replay (slow motion of the last seconds)
    replays: replaywin::Replays,
    /// Sources recorded for replays (besides the broadcast) and the angle chosen.
    replay_cams: Vec<u32>,
    replay_cam: u32,
    // remote control in the browser
    web: Option<web::WebServer>,
    web_state: std::sync::Arc<std::sync::Mutex<web::WebState>>,
    web_tx: Sender<web::Cmd>,
    web_rx: Receiver<web::Cmd>,
    // network outputs (SRT)
    net_outs: Vec<Option<NetOut>>,
    /// Pictures the running recordings 1/2 take (kept even if the output size changes meanwhile).
    rec_keys: [Option<OffKey>; 2],
    /// Pictures of the single-source network senders.
    net_off: Vec<OffKey>,
    /// Picture for a snapshot being made.
    snap_key: Option<OffKey>,
    last_warn_check: f64,
    warn_counts: (u64, u64),
    last_text_poll: f64,
    stingers: Vec<Option<Stinger>>,
    asio_in: HashMap<u32, (crate::asio::Tap, audio::AudioBuf)>,
    web_pages: HashMap<u32, (String, std::sync::Arc<std::sync::atomic::AtomicBool>, audio::AudioBuf)>,
    midi: Option<crate::midi::Desk>,
    /// NDI/OMT sources being received (settings key, receiver, last picture number).
    net_recvs: HashMap<u32, (String, crate::netvideo::NetRecv, u64)>,
    /// NDI/OMT outputs: (output, 0 = NDI / 1 = OMT) → (settings key, sender).
    net_sends: HashMap<(usize, u8), (String, crate::netvideo::NetSend)>,
    pub(crate) net_pick: Option<NetPick>,
    pub(crate) show_mixes: bool,
    /// Single sources and sound outputs sent on their own: key -> (settings key, sender).
    net_extra: HashMap<String, (String, crate::netvideo::NetSend)>,
    /// Setting up the free NDI runtime (download + install), once per start unless asked again.
    pub(crate) ndi_install: Option<crate::extras::NdiInstall>,
    ndi_install_tried: bool,
    ndi_was_ready: bool,
    /// Output pictures drawn away from the screen.
    off_jobs: HashMap<OffKey, media::FrameSlot>,
    /// The graphics-card side of the output pictures.
    off_targets: HashMap<OffKey, (std::sync::Arc<std::sync::Mutex<eframe::egui_glow::takedeck::OffTarget>>, Sender<(media::FrameSlot, eframe::egui_glow::takedeck::Shot)>)>,
    /// Output pictures that are needed as ordinary pixels.
    off_plain: Vec<OffKey>,
    /// When the next output pictures are due.
    next_off: f64,
    /// When the next drawing is due (steady pace instead of the screen's).
    next_tick: Option<std::time::Instant>,
    clock_feeds: HashMap<u32, crate::netvideo::ClockFeed>,
    /// Newest picture of each video-call guest input (FEED_W x FEED_H RGBA).
    guest_frames: HashMap<u32, media::FrameSlot>,
    /// "WMV + live" recordings: the stream for viewers; finished ones stay a little longer.
    rec_relays: [Option<crate::extras::AsfRelay>; 2],
    relays_closing: Vec<(f64, crate::extras::AsfRelay)>,
    /// Video-call guests: shared state, the HTTPS server, sound back to each guest input.
    pub(crate) guest_shared: std::sync::Arc<crate::guests::GuestShared>,
    pub(crate) guest_server: Option<crate::guests::GuestServer>,
    guest_backs: HashMap<u32, (u8, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    guest_seqs: HashMap<u32, u64>,
    guest_pgm_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    last_guest_pgm: f64,
    /// "PC-Ton" sources (what the computer plays).
    loopbacks: HashMap<u32, crate::extras::Loopback>,
    pub(crate) designing: Option<u32>,
    pub(crate) designer_state: crate::designer::DesignerState,
    /// Delayed sources: buffer of the source's pictures and the last shown time.
    /// Delayed sources: source, picture it is made from, newest picture put in, line.
    delay_bufs: HashMap<u32, (u32, OffKey, Option<std::sync::Arc<Vec<u8>>>, media::DelayLine)>,
    /// Presentations being turned into pictures.
    slide_jobs: Vec<crate::extras::SlideExport>,
    /// Diashow: pending step (+1 next, -1 previous).
    slide_steps: HashMap<u32, i64>,
    midi_status: String,
    midi_ports: Vec<String>,
    midi_learn: Option<usize>,
    midi_tried: f64,
    midi_last: HashMap<u32, u8>,
    /// The lever on the desk was pushed all the way: now it works the other way round.
    midi_flip: bool,
    stinger_rx: Vec<Option<Receiver<(String, Option<f32>)>>>,
}

/// What an output picture shows: the broadcast (with which overlays/stingers), the preview or one source.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum OffWhat {
    Program(u16),
    Preview,
    Input(u32),
    Multi(u8),
}

/// Rendered output picture: what, width, height, with transparency.
type OffKey = (OffWhat, u32, u32, bool);

/// Pixels from the graphics card are premultiplied: make them straight.
fn finish_pixels(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        if p[3] > 0 && p[3] < 255 {
            let a = p[3] as u32;
            for c in p.iter_mut().take(3) {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

struct NetOut {
    key: String,
    enc: Option<Encoder>,
    retry_at: f64,
    state: String,
}


/// Cameras and microphones, or why the search failed.
type DeviceList = Result<(Vec<String>, Vec<String>), String>;

impl MixerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>, crash: Option<String>) -> Self {
        // the check picture always uses the built-in defaults
        let settings = if screenshot.is_some() { Settings::default() } else { Settings::load() };
        setup_style(&cc.egui_ctx, settings.style);
        let (img_tx, img_rx) = channel();
        // no speaker output while the check picture is taken
        let audio = audio::Engine::new(screenshot.is_none(), &settings.monitor_device);
        if screenshot.is_none() {
            crate::extras::probe_hw_encoders(settings.ffmpeg_path.clone());
        }
        let (dur_tx, dur_rx) = channel();
        let (web_tx, web_rx) = channel();
        let mut app = MixerApp {
            audio,
            afeeds: HashMap::new(),
            feed_looks: HashMap::new(),
            probing: HashSet::new(),
            dur_tx,
            dur_rx,
            replays: Default::default(),
            replay_cams: Vec::new(),
            replay_cam: 0,
            web: None,
            web_state: Default::default(),
            web_tx,
            web_rx,
            net_outs: Vec::new(),
            rec_keys: [None; 2],
            net_off: Vec::new(),
            snap_key: None,
            last_warn_check: 0.0,
            warn_counts: (0, 0),
            last_text_poll: 0.0,
            stingers: (0..8).map(|_| None).collect(),
            stinger_rx: (0..8).map(|_| None).collect(),
            asio_in: HashMap::new(),
            web_pages: HashMap::new(),
            midi: None,
            net_recvs: HashMap::new(),
            net_sends: HashMap::new(),
            net_pick: None,
            show_mixes: false,
            net_extra: HashMap::new(),
            ndi_install: None,
            ndi_install_tried: false,
            ndi_was_ready: false,
            off_jobs: HashMap::new(),
            off_targets: HashMap::new(),
            off_plain: Vec::new(),
            next_off: 0.0,
            next_tick: None,
            clock_feeds: HashMap::new(),
            guest_frames: HashMap::new(),
            rec_relays: [None, None],
            relays_closing: Vec::new(),
            guest_shared: crate::guests::GuestShared::new(),
            guest_server: None,
            guest_backs: HashMap::new(),
            guest_seqs: HashMap::new(),
            guest_pgm_busy: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_guest_pgm: 0.0,
            loopbacks: HashMap::new(),
            designing: None,
            designer_state: Default::default(),
            delay_bufs: HashMap::new(),
            slide_jobs: Vec::new(),
            slide_steps: HashMap::new(),
            midi_status: String::new(),
            midi_ports: Vec::new(),
            midi_learn: None,
            midi_tried: -10.0,
            midi_last: HashMap::new(),
            midi_flip: false,
            settings,
            inputs: Vec::new(),
            next_id: 1,
            program: None,
            preview: None,
            slots: default_slots(),
            auto: None,
            tbar: 0.0,
            overlays: [Overlay::default(); 8],
            ftb_on: false,
            ftb: 0.0,
            master_volume: 0.8,
            master_muted: false,
            master_level: 0.0,
            recording: None,
            stream: StreamState::Off,
            single_rec: None,
            single_inputs: Vec::new(),
            playlist: Vec::new(),
            playlist_loop: true,
            playlist_slot: 0,
            play: None,
            scripts_running: Vec::new(),
            script_stop: None,
            vars: HashMap::new(),
            open_choices: Vec::new(),
            scopes: Default::default(),
            vcam: None,
            look_moves: Vec::new(),
            prev_overlays: [None; 8],
            started: false,
            fullscreen_on: [false; 2],
            want_minimize: false,
            show_add: false,
            show_help: false,
            show_stream: false,
            show_single: false,
            show_playlist: false,
            playlists: Vec::new(),
            playlist_sel: 0,
            playlist_name: "Ablaufliste 1".into(),
            pl_from_sel: false,
            pl_clear: false,
            pl_manual: false,
            pl_pick: None,
            pl_avail: None,
            audio_outs: sources::AudioOuts::default(),
            bus_levels: [0.0; audio::N_BUS],
            fx_window: None,
            fx_tab: 0,
            vst_pick: Default::default(),
            mixer_open: [true, true],
            tools: tools::Tools::default(),
            conv: convwin::ConvState::default(),
            data: datawin::DataState::default(),
            social: socialwin::SocialState::default(),
            ovwin: overlaywin::OvWin::default(),
            data_sources: Vec::new(),
            editing: None,
            confirm: None,
            allow_close: false,
            test_clicks: Default::default(),
            service: service::Service { crash_hint: crash.is_some(), crash, ..Default::default() },
            draft: None,
            page: Page::Darstellung,
            capture_key: None,
            fs_tab: 0,
            script_sel: 0,
            prev_program: None,
            prev_preview: None,
            prev_rec: false,
            prev_live: false,
            last_autosave: 0.0,
            clock: std::time::Instant::now(),
            now: 0.0,
            dt: 1.0 / 60.0,
            img_tx,
            img_rx,
            want_snapshot: false,
            test_photo: false,
            snapshot_wait: None,
            saving: None,
            toast: None,
            program_rect: Rect::NOTHING,
            program_view: 0,
            edit_tab: 0,
            edit_pv: 300.0,
            edit_info: None,
            preview_rect: Rect::NOTHING,
            screenshot,
            frame: 0,
            shot_requested: false,
            feeds: HashMap::new(),
            feed_seen: HashMap::new(),
            feed_failed: HashSet::new(),
            rec_enc: None,
            rec_enc2: None,
            wav_rec: None,
            rec_tab: 0,
            out_tab: 0,
            mv_tab: 0,
            stream_encs: Vec::new(),
            stream_relays: Vec::new(),
            stream_off: Vec::new(),
            stream_fine: None,
            stream_errors: HashMap::new(),
            stream_tab: 0,
            stream_status: false,
            mc_tracks: Vec::new(),
            mc_off: Vec::new(),
            mc_msgs: channel(),
            finishing: Vec::new(),
            cam_rx: None,
            cam_list: None,
            show_devices: false,
        };
        app.default_inputs();
        if app.screenshot.is_none() && app.settings.open_last_project {
            let p = settings::config_dir().join("autosave.takedeck");
            if p.exists() {
                app.load_project_from(&p);
            }
        }
        app.prev_program = app.program;
        app.prev_preview = app.preview;
        app
    }

    fn new_input(&self, name: &str, kind: SourceKind) -> Input {
        let mut i = Input::new(0, name, kind);
        if matches!(i.kind, SourceKind::AudioIn { .. }) {
            // a microphone has no picture that could go on air: always in the sum
            i.audio_auto = false;
            i.audio_on = true;
        } else if i.kind.has_audio() {
            i.audio_auto = self.settings.audio_follow_default;
            i.audio_on = !i.audio_auto;
        }
        i
    }

    fn default_inputs(&mut self) {
        self.afeeds.clear();
        self.feeds.clear();
        self.feed_seen.clear();
        self.feed_failed.clear();
        self.inputs.clear();
        self.next_id = 1;
        let list = vec![
            ("Kamera 1", SourceKind::Camera { hue: 0.58 }),
            ("Kamera 2", SourceKind::Camera { hue: 0.08 }),
            ("Testbild", SourceKind::Bars),
            (
                "Bauchbinde",
                SourceKind::Title {
                    text: "Anna Beispiel".into(),
                    sub: "Moderation".into(),
                    bg: [20, 40, 80],
                    fg: [255, 255, 255],
                    lower_third: true,
                },
            ),
            (
                "Titel",
                SourceKind::Title {
                    text: "Gleich geht's los".into(),
                    sub: "Live-Übertragung".into(),
                    bg: [30, 60, 120],
                    fg: [255, 255, 255],
                    lower_third: false,
                },
            ),
            ("Uhr", SourceKind::Clock { bg: [25, 25, 35] }),
            ("Farbe", SourceKind::Color { color: [0, 90, 160] }),
        ];
        for (n, k) in list {
            let i = self.new_input(n, k);
            self.add(i);
        }
        self.program = Some(1);
        self.preview = Some(2);
        self.overlays = [Overlay::default(); 8];
        self.auto = None;
        self.tbar = 0.0;
        self.playlist = vec![
            PlayItem { input: 1, secs: 8.0 },
            PlayItem { input: 2, secs: 8.0 },
            PlayItem { input: 5, secs: 5.0 },
        ];
        self.play = None;
        self.single_inputs = vec![1, 2];
        self.playlists.clear();
        self.playlist_sel = 0;
        self.playlist_name = "Ablaufliste 1".into();
    }

    fn add(&mut self, mut inp: Input) -> u32 {
        inp.id = self.next_id;
        self.next_id += 1;
        let id = inp.id;
        self.inputs.push(inp);
        id
    }

    fn get(&self, id: Option<u32>) -> Option<&Input> {
        id.and_then(|id| self.inputs.iter().find(|i| i.id == id))
    }

    fn name_of(&self, id: Option<u32>) -> String {
        self.get(id).map(|i| i.name.clone()).unwrap_or_else(|| "—".into())
    }

    fn say(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        crate::report::said(&msg);
        self.toast = Some((msg, self.now));
    }

    fn load_image(&mut self, id: u32, path: String) {
        if let Some(inp) = self.inputs.iter_mut().find(|i| i.id == id) {
            inp.loading = true;
            inp.load_error = None;
            inp.texture = None;
        }
        let tx = self.img_tx.clone();
        std::thread::spawn(move || {
            let res = image::open(&path)
                .map(|img| {
                    let img = img.to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw())
                })
                .map_err(|e| format!("Bild nicht lesbar: {e}"));
            let _ = tx.send((id, res));
        });
    }

    fn pick_image_file(key: &str, hit: bool) -> Option<PathBuf> {
        crate::files::file(key, hit, "Bild auswählen", ("Bilder", &sources::PICTURE_EXT))
    }

    /// New source; kinds that need a file first show their file window and go on when it is closed.
    fn make_choice(&mut self, c: Choice) {
        if crate::files::busy(CHOICE_KEY) {
            self.say("Es ist noch ein Auswahlfenster offen – vielleicht liegt es hinter dem Programm. Bitte erst dort wählen oder abbrechen.");
            return;
        }
        self.run_choice(c, true);
        if crate::files::busy(CHOICE_KEY) && !self.open_choices.contains(&c) {
            self.open_choices = vec![c];
        }
    }

    fn poll_choices(&mut self) {
        for c in std::mem::take(&mut self.open_choices) {
            self.run_choice(c, false);
            if crate::files::busy(CHOICE_KEY) {
                self.open_choices.push(c);
            }
        }
        if let Some(n) = crate::files::take_note() {
            self.say(n);
        }
    }

    fn run_choice(&mut self, c: Choice, hit: bool) {
        let n = self.inputs.len() + 1;
        let inp = match c {
            Choice::Camera => {
                let hue = (n as f32 * 0.17).fract();
                self.new_input(&format!("Kamera {n}"), SourceKind::Camera { hue })
            }
            Choice::Video => {
                let Some(path) = crate::files::file(CHOICE_KEY, hit, "Videodatei auswählen", ("Videos und Musik", &["mp4", "mov", "mxf", "avi", "mkv", "webm", "m4v", "mts", "m2ts", "mpg", "wmv", "gif", "mp3", "wav", "aac", "m4a", "flac", "ogg", "opus", "wma"]))
                else {
                    return;
                };
                let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Video".into());
                let i = self.new_input(&name, SourceKind::Video { path: path.to_string_lossy().to_string(), looping: true });
                let id = self.add(i);
                self.preview = Some(id);
                return;
            }
            Choice::Device => {
                self.find_cameras();
                return;
            }
            Choice::Image => {
                let Some(path) = Self::pick_image_file(CHOICE_KEY, hit) else { return };
                let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Bild".into());
                let ps = path.to_string_lossy().to_string();
                let i = self.new_input(&name, SourceKind::Image { path: ps.clone() });
                let id = self.add(i);
                self.load_image(id, ps);
                self.preview = Some(id);
                return;
            }
            Choice::Lower => self.new_input(
                "Bauchbinde",
                SourceKind::Title {
                    text: "Vorname Nachname".into(),
                    sub: "Funktion".into(),
                    bg: [20, 40, 80],
                    fg: [255, 255, 255],
                    lower_third: true,
                },
            ),
            Choice::Title => self.new_input(
                "Titel",
                SourceKind::Title {
                    text: "Überschrift".into(),
                    sub: "Untertitel".into(),
                    bg: [40, 40, 60],
                    fg: [255, 255, 255],
                    lower_third: false,
                },
            ),
            Choice::Color => self.new_input("Farbe", SourceKind::Color { color: [0, 0, 0] }),
            Choice::Bars => self.new_input("Testbild", SourceKind::Bars),
            Choice::Clock => self.new_input("Uhr", SourceKind::Clock { bg: [25, 25, 35] }),
            Choice::Screen => self.new_input("Bildschirm", SourceKind::Screen { fps: 30, window: String::new() }),
            Choice::Design => {
                let i = self.new_input("Eigener Titel", SourceKind::Design { elems: crate::designer::starter(), data: Vec::new() });
                let id = self.add(i);
                self.preview = Some(id);
                self.designing = Some(id);
                self.designer_state = Default::default();
                return;
            }
            Choice::Mix => {
                let n = self.inputs.iter().filter(|i| matches!(i.kind, SourceKind::Mix { .. })).count() + 2;
                let i = self.new_input(&format!("Bildmischung {n}"), SourceKind::Mix { program: self.program.unwrap_or(0), preview: self.preview.unwrap_or(0), from: 0, since: 0.0, fade: 0.0 });
                self.add(i);
                self.show_mixes = true;
                return;
            }
            Choice::Guest => {
                let used: Vec<u8> = self.inputs.iter().filter_map(|i| if let SourceKind::Guest { slot } = i.kind { Some(slot) } else { None }).collect();
                let slot = (1..=4u8).find(|k| !used.contains(k)).unwrap_or(1);
                if !self.settings.guest_enabled {
                    self.settings.guest_enabled = true;
                    let _ = self.settings.save();
                }
                let i = self.new_input(&format!("Gast {slot}"), SourceKind::Guest { slot });
                let id = self.add(i);
                self.preview = Some(id);
                self.editing = Some(id); // shows the link for the guest
                return;
            }
            Choice::PcSound => {
                self.add_pc_sound();
                return;
            }
            Choice::Conference => {
                // the meeting window (Zoom, Teams, Meet, Webex …) plus everything the computer plays
                let titles = crate::extras::window_titles();
                let window = titles
                    .iter()
                    .find(|t| {
                        let l = t.to_lowercase();
                        ["zoom", "teams", "meet", "webex", "skype", "jitsi"].iter().any(|k| l.contains(k))
                    })
                    .cloned()
                    .unwrap_or_default();
                let found = !window.is_empty();
                let i = self.new_input("Konferenz", SourceKind::Screen { fps: 30, window });
                let id = self.add(i);
                self.preview = Some(id);
                if !found {
                    self.editing = Some(id); // pick the window
                }
                let had = self.inputs.iter().any(|i| matches!(&i.kind, SourceKind::AudioIn { name } if name == crate::extras::PC_SOUND));
                if !had {
                    self.add_pc_sound();
                }
                self.say(if found {
                    "Konferenz-Fenster und PC-Ton sind als Quellen da."
                } else {
                    "Kein Konferenz-Fenster gefunden – bitte das Fenster wählen. PC-Ton ist da."
                });
                return;
            }
            Choice::Ndi | Choice::Omt => {
                let proto = if c == Choice::Omt { crate::netvideo::Proto::Omt } else { crate::netvideo::Proto::Ndi };
                self.search_net(proto);
                return;
            }
            Choice::Window => {
                let i = self.new_input("Fenster", SourceKind::Screen { fps: 30, window: String::new() });
                let id = self.add(i);
                self.preview = Some(id);
                self.editing = Some(id); // pick the window right away
                return;
            }
            Choice::Music => {
                let Some(path) = crate::files::file(CHOICE_KEY, hit, "Musik- oder Tondatei auswählen", ("Ton", &["mp3", "wav", "aac", "m4a", "flac", "ogg", "opus", "wma"]))
                else {
                    return;
                };
                let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Musik".into());
                self.new_input(&name, SourceKind::Video { path: path.to_string_lossy().to_string(), looping: false })
            }
            Choice::Sequence => {
                let Some(folder) = crate::files::folder(CHOICE_KEY, hit, "Ordner mit nummerierten Bildern (Bildfolge)") else { return };
                let name = folder.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Bildfolge".into());
                self.new_input(&name, SourceKind::Sequence { folder: folder.to_string_lossy().to_string(), fps: 25.0, looping: true })
            }
            Choice::Delay => {
                let src = self.program.or(self.preview).unwrap_or(0);
                let i = self.new_input("Verzögert", SourceKind::Delay { input: src, secs: 3.0 });
                let id = self.add(i);
                self.preview = Some(id);
                self.editing = Some(id);
                return;
            }
            Choice::Studio => {
                let i = self.new_input("Virtuelles Studio", SourceKind::Studio { style: 0, person: self.preview.unwrap_or(0), screen: self.program.unwrap_or(0) });
                let id = self.add(i);
                self.preview = Some(id);
                self.editing = Some(id);
                return;
            }
            Choice::Drawing => {
                let i = self.new_input("Zeichnung", SourceKind::Drawing { lines: Vec::new() });
                let id = self.add(i);
                self.editing = Some(id);
                return;
            }
            Choice::Dvd => {
                let Some(folder) = crate::files::folder(CHOICE_KEY, hit, "DVD-Laufwerk oder Ordner VIDEO_TS wählen") else { return };
                match crate::extras::dvd_path(&folder) {
                    Ok(path) => self.new_input("DVD", SourceKind::Video { path, looping: false }),
                    Err(e) => {
                        self.say(e);
                        return;
                    }
                }
            }
            Choice::PowerPoint => {
                let Some(file) = crate::files::file(CHOICE_KEY, hit, "Präsentation wählen", ("Präsentation", &["pptx", "ppt", "pps", "ppsx", "odp"])) else { return };
                let name = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Präsentation".into());
                let mut i = self.new_input(&name, SourceKind::Slides { folder: String::new(), secs: 0.0 });
                i.loading = true;
                let id = self.add(i);
                self.preview = Some(id);
                match crate::extras::SlideExport::start(&file, id) {
                    Ok(job) => {
                        self.slide_jobs.push(job);
                        self.say("Präsentation wird in Bilder umgewandelt …");
                    }
                    Err(e) => {
                        if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                            i.loading = false;
                            i.load_error = Some(e);
                        }
                    }
                }
                return;
            }
            Choice::Stream => {
                let i = self.new_input("Netzwerk-Stream", SourceKind::Stream { url: String::new() });
                let id = self.add(i);
                self.preview = Some(id);
                self.editing = Some(id); // the address is entered right away
                return;
            }
            Choice::Countdown => self.new_input(
                "Countdown",
                SourceKind::Countdown { secs: 300, text: "Wir beginnen in".into(), bg: [24, 30, 48], fg: [255, 255, 255] },
            ),
            Choice::Ticker => self.new_input(
                "Laufschrift",
                SourceKind::Ticker { text: "Hier steht Ihre Laufschrift".into(), speed: 1.0, bg: [150, 20, 30], fg: [255, 255, 255] },
            ),
            Choice::Combo => {
                // start with the broadcast and the preview source as picture in picture
                let mut layers = Vec::new();
                let picks: Vec<u32> = self.program.into_iter().chain(self.preview).collect();
                for (k, b) in sources::COMBO_PRESETS[0].1.iter().enumerate() {
                    if let Some(id) = picks.get(k) {
                        layers.push(sources::Layer { input: *id, x: b[0], y: b[1], w: b[2], h: b[3] });
                    }
                }
                let i = self.new_input("Bild-im-Bild", SourceKind::Combo { layers });
                let id = self.add(i);
                self.preview = Some(id);
                self.editing = Some(id);
                return;
            }
            Choice::Replay => self.new_input("Wiederholung", SourceKind::Replay { speed: 0.5, secs: 8.0 }),
            Choice::Web => {
                let i = self.new_input("Webseite", SourceKind::Web { url: String::new(), secs: 10.0, transparent: false, live: true, zoom: 1.5 });
                let id = self.add(i);
                self.preview = Some(id);
                self.editing = Some(id);
                return;
            }
            Choice::List => {
                let Some(ps) = crate::files::files(CHOICE_KEY, hit, "Dateien für die Videoliste", Some(("Videos und Musik", &["mp4", "mov", "mxf", "avi", "mkv", "webm", "m4v", "mts", "mpg", "wmv", "mp3", "wav", "aac", "m4a", "flac", "ogg"])))
                else {
                    return;
                };
                let files: Vec<String> = ps.into_iter().map(|p| p.to_string_lossy().to_string()).collect();
                self.new_input("Videoliste", SourceKind::List { files, looping: true })
            }
            Choice::Slides => {
                let Some(folder) = crate::files::folder(CHOICE_KEY, hit, "Ordner mit Bildern für die Diashow") else { return };
                let name = folder.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Diashow".into());
                self.new_input(&name, SourceKind::Slides { folder: folder.to_string_lossy().to_string(), secs: 5.0 })
            }
        };
        let id = self.add(inp);
        self.preview = Some(id);
    }

    // ---------------------------------------------------------------- real video (ffmpeg)

    fn ffmpeg(&self) -> String {
        self.settings.ffmpeg_path.clone()
    }

    /// Ask Windows for cameras in the background; the window shows a spinner meanwhile.
    fn find_cameras(&mut self) {
        self.show_devices = true;
        self.cam_list = None;
        let (tx, rx) = channel();
        let ff = self.ffmpeg();
        std::thread::spawn(move || {
            let _ = tx.send(media::list_devices(&ff));
        });
        self.cam_rx = Some(rx);
    }

    fn add_device(&mut self, name: &str) {
        let i = self.new_input(name, SourceKind::Device { name: name.to_string(), mode: String::new(), audio: String::new() });
        let id = self.add(i);
        self.preview = Some(id);
    }

    fn add_microphone(&mut self, name: &str) {
        let i = self.new_input(name, SourceKind::AudioIn { name: name.to_string() });
        self.add(i);
    }

    /// Start the player again from scratch (new file, reconnect).
    fn restart_feed(&mut self, id: u32) {
        self.stop_feed(id);
        self.net_recvs.remove(&id);
        self.loopbacks.remove(&id);
        self.asio_in.remove(&id);
        if let Some((_, stop, _)) = self.web_pages.remove(&id) {
            stop.store(true, Ordering::Relaxed);
        }
        self.probing.remove(&id);
        if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
            i.load_error = None;
            i.texture = None;
            i.pos_start = 0.0;
            i.pos_since = None;
            i.duration = None;
            i.paused = false;
            i.slide_at = None;
            i.slide = 0;
        }
    }

    /// Stop the player but keep the last picture (pause, jump, new filters).
    fn stop_feed(&mut self, id: u32) {
        self.afeeds.remove(&id);
        self.feeds.remove(&id);
        self.feed_failed.remove(&id);
        self.feed_seen.remove(&id);
        self.feed_looks.remove(&id);
    }

    fn video_pause(&mut self, id: u32) {
        let now = self.now;
        let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) else { return };
        if i.paused || !matches!(i.kind, SourceKind::Video { .. }) {
            return;
        }
        i.pos_start = i.position(now);
        i.pos_since = None;
        i.paused = true;
    }

    fn video_play(&mut self, id: u32) {
        let over = self.feeds.get(&id).is_some_and(|f| f.ended());
        if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
            if let Some(d) = i.duration {
                if i.pos_start >= d - 0.1 {
                    i.pos_start = 0.0;
                }
            }
            i.paused = false;
        }
        if over {
            // played to the end: a new player from the beginning
            self.stop_feed(id);
        }
    }

    fn video_toggle(&mut self, id: u32) {
        if self.get(Some(id)).is_some_and(|i| i.paused) {
            self.video_play(id);
        } else {
            self.video_pause(id);
        }
    }

    /// Check-picture mode: no devices, players, servers.
    fn still(&self) -> bool {
        self.screenshot.is_some()
    }

    /// Browser remote control: start/stop the server, publish the state, run its commands.
    fn sync_web(&mut self) {
        let want = (self.settings.web_enabled || self.settings.tally_hw >= 1) && !self.still();
        let fits = self.web.as_ref().is_some_and(|w| w.port == self.settings.web_port && w.line_port == self.settings.line_port && w.password == self.settings.web_password);
        if !want {
            self.web = None;
        } else if !fits {
            self.web = Some(web::WebServer::start(self.settings.web_port, self.settings.line_port, self.settings.web_password.clone(), self.web_state.clone(), self.web_tx.clone()));
        }
        if self.web.is_none() {
            return;
        }
        let num = |id: Option<u32>| id.and_then(|id| self.inputs.iter().position(|i| i.id == id)).map_or(0, |p| p + 1);
        let on_air = self.on_air();
        let st = web::WebState {
            inputs: self
                .inputs
                .iter()
                .enumerate()
                .map(|(k, i)| web::WebInput {
                    n: k + 1,
                    name: i.name.clone(),
                    kind: i.kind.type_name().to_string(),
                    program: on_air.contains(&i.id),
                    preview: self.preview == Some(i.id),
                    sound: i.audio_on || i.audio_auto,
                    volume: (i.volume * 100.0).round(),
                    paused: i.paused,
                    position: if i.duration.is_some() { i.position(self.now) } else { 0.0 },
                    duration: i.duration.unwrap_or(0.0),
                })
                .collect(),
            recording: self.recording.is_some(),
            streaming: self.stream != StreamState::Off,
            black: self.ftb_on,
            overlays: std::array::from_fn(|k| num(self.overlays[k].id)),
            transitions: self.slots.iter().map(|s| s.kind.name().to_string()).collect(),
            scripts: self.settings.scripts.iter().map(|s| s.name.clone()).collect(),
            master: (self.master_volume * 100.0).round(),
            variables: self.vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        };
        *self.web_state.lock().unwrap() = st;
        while let Ok(c) = self.web_rx.try_recv() {
            let line = self.fill_in(c.line.trim());
            let res = self.exec_line(&line).map(|_| ());
            if let Err(e) = &res {
                self.say(format!("Fernsteuerung: {e}"));
            }
            let _ = c.reply.send(res);
        }
    }

    /// Titles linked to a text file: take over changes (checked every half second).
    fn poll_text_files(&mut self) {
        if self.now - self.last_text_poll < 0.5 {
            return;
        }
        self.last_text_poll = self.now;
        for inp in &mut self.inputs {
            if inp.text_file.is_empty() {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&inp.text_file) else { continue };
            // name list: one "Name;Funktion" per line, the shown one is chosen with Nächster/Voriger
            let entries: Vec<&str> = text.lines().map(|l| l.trim()).filter(|l| l.contains(';')).collect();
            if let SourceKind::Design { data, .. } = &mut inp.kind {
                // name list: the chosen entry split at ";", otherwise all lines
                let new: Vec<String> = if entries.is_empty() {
                    text.lines().map(|l| l.trim().to_string()).collect()
                } else {
                    let k = inp.slide.min(entries.len() - 1);
                    inp.slide = k;
                    entries[k].split(';').map(|s| s.trim().to_string()).collect()
                };
                if *data != new {
                    *data = new;
                }
                continue;
            }
            if !entries.is_empty() {
                if let SourceKind::Title { text: t1, sub, .. } = &mut inp.kind {
                    if inp.slide >= entries.len() {
                        inp.slide = entries.len() - 1;
                    }
                    let mut parts = entries[inp.slide].splitn(2, ';');
                    let (a, b) = (parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").trim().to_string());
                    if *t1 != a || *sub != b {
                        *t1 = a;
                        *sub = b;
                    }
                    continue;
                }
            }
            let mut lines = text.lines().map(|l| l.trim().replace(';', "  ").replace('\t', "  "));
            let l1 = lines.next().unwrap_or_default();
            let l2 = lines.next().unwrap_or_default();
            match &mut inp.kind {
                SourceKind::Title { text, sub, .. } => {
                    if *text != l1 || *sub != l2 {
                        *text = l1;
                        *sub = l2;
                    }
                }
                SourceKind::Ticker { text: t, .. } => {
                    let all: Vec<String> = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                    let joined = all.join("   ·   ");
                    if *t != joined {
                        *t = joined;
                    }
                }
                SourceKind::Countdown { text, .. } => {
                    if *text != l1 {
                        *text = l1;
                    }
                }
                _ => {}
            }
        }
    }

    /// Diashow: next picture after the set time (loaded in the background).
    fn poll_slides(&mut self) {
        let now = self.now;
        let mut load = Vec::new();
        for inp in &mut self.inputs {
            let SourceKind::Slides { folder, secs } = &inp.kind else { continue };
            let step = self.slide_steps.remove(&inp.id);
            let due = step.is_some() || inp.slide_at.is_none_or(|t| *secs > 0.0 && now - t >= *secs as f64) || (inp.texture.is_none() && inp.slide_at.is_none());
            if !due || folder.is_empty() {
                continue;
            }
            let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
                .map(|d| {
                    d.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|e| sources::PICTURE_EXT.contains(&e.to_string_lossy().to_lowercase().as_str())))
                        .collect()
                })
                .unwrap_or_default();
            files.sort();
            inp.slide_at = Some(now);
            if files.is_empty() {
                inp.load_error = Some("Keine Bilder im Ordner".into());
                continue;
            }
            let k = if inp.texture.is_none() && step.is_none() { 0 } else { (inp.slide as i64 + step.unwrap_or(1)).rem_euclid(files.len() as i64) as usize };
            inp.slide = k;
            load.push((inp.id, files[k].to_string_lossy().to_string()));
        }
        for (id, path) in load {
            let tx = self.img_tx.clone();
            std::thread::spawn(move || {
                let res = image::open(&path)
                    .map(|img| {
                        // big photos are made smaller: saves memory, looks the same
                        let img = if img.width() > 1920 || img.height() > 1080 { img.resize(1920, 1080, image::imageops::FilterType::Triangle) } else { img };
                        let img = img.to_rgba8();
                        egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
                    })
                    .map_err(|e| format!("Bild nicht lesbar: {e}"));
                let _ = tx.send((id, res));
            });
        }
    }

    /// Stinger videos 1-8: load when chosen, show the right picture during the transition.
    fn sync_stinger(&mut self, ctx: &egui::Context) {
        for k in 0..8 {
            let path = self.settings.stingers.get(k).map(|s| s.path.trim().to_string()).unwrap_or_default();
            if path.is_empty() {
                self.stingers[k] = None;
            }
            let loaded = self.stingers[k].as_ref().map(|s| s.path.clone());
            if !path.is_empty() && loaded.as_deref() != Some(path.as_str()) && self.stinger_rx[k].is_none() && !self.still() {
                let (tx, rx) = channel();
                let ff = self.ffmpeg();
                std::thread::spawn(move || {
                    let d = media::probe_duration(&ff, &path);
                    let _ = tx.send((path, d.map(|d| d as f32)));
                });
                self.stinger_rx[k] = Some(rx);
            }
            if let Some((p, d)) = self.stinger_rx[k].as_ref().and_then(|rx| rx.try_recv().ok()) {
                self.stinger_rx[k] = None;
                if d.is_none() {
                    self.say(format!("Stinger {}: Das Video lässt sich nicht lesen. Bitte eine andere Datei wählen (Einstellungen → Bedienung).", k + 1));
                }
                let fps = self.fps() as f64;
                self.stingers[k] = Some(Stinger::new(&self.ffmpeg(), &p, fps, d.unwrap_or(0.0) as f64));
            }
        }
        let running = self.auto.as_ref().filter(|a| a.kind == TransKind::Stinger).map(|a| (a.stinger, self.now - a.start));
        if let Some((k, t)) = running {
            if let Some(st) = self.stingers.get_mut(k).and_then(|s| s.as_mut()) {
                st.show(ctx, t);
            }
        }
        let overlay = self.overlay_stinger();
        for (k, st) in self.stingers.iter_mut().enumerate() {
            if let Some(st) = st.as_mut().filter(|_| running.is_none_or(|r| r.0 != k) && overlay != Some(k)) {
                st.rest();
            }
        }
    }

    /// Picture filters a player gets (interlace removal + the source's own look).
    fn feed_filters(&self, i: &Input) -> String {
        filters_for(i, &self.settings)
    }

    /// Videoliste: next/previous file; title with name list: next/previous entry.
    fn step_list(&mut self, id: u32, d: i64) {
        let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) else { return };
        match &i.kind {
            SourceKind::List { files, .. } => {
                let n = files.len().max(1) as i64;
                i.slide = (i.slide as i64 + d).rem_euclid(n) as usize;
                i.pos_start = 0.0;
                i.pos_since = None;
                i.paused = false;
                self.stop_feed(id);
            }
            SourceKind::Title { .. } | SourceKind::Design { .. } => {
                i.slide = (i.slide as i64 + d).max(0) as usize;
                self.last_text_poll = -1.0;
            }
            SourceKind::Slides { .. } => {
                *self.slide_steps.entry(id).or_insert(0) += d;
            }
            _ => {}
        }
    }

    /// Delayed sources: keep the source's pictures for a while and show the old ones.
    fn sync_delays(&mut self, ctx: &egui::Context) {
        if self.still() {
            return;
        }
        let wanted: Vec<(u32, u32, f32)> = self
            .inputs
            .iter()
            .filter_map(|i| match i.kind {
                SourceKind::Delay { input, secs } => Some((i.id, input, secs)),
                _ => None,
            })
            .collect();
        self.delay_bufs.retain(|id, b| wanted.iter().any(|w| w.0 == *id && w.1 == b.0));
        for (id, src, secs) in wanted {
            if self.get(Some(src)).is_none() || src == id {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.load_error = Some("Quelle zum Verzögern wählen (⚙)".into());
                }
                continue;
            }
            // any source can be delayed: it is drawn once more just for this
            let (w, h) = self.out_size();
            let key = (OffWhat::Input(src), w, h, false);
            let slot = self.off_slot(key);
            if self.delay_bufs.get(&id).is_some_and(|b| b.1 != key) {
                self.delay_bufs.remove(&id);
            }
            let b = self.delay_bufs.entry(id).or_insert_with(|| (src, key, None, media::DelayLine::new(w, h)));
            b.3.set_delay(secs);
            let frame = slot.lock().unwrap().clone();
            if let Some(f) = frame.filter(|f| b.2.as_ref().is_none_or(|l| !std::sync::Arc::ptr_eq(l, f))) {
                b.2 = Some(f.clone());
                b.3.push(f);
            }
            let img = b.3.pic.lock().unwrap().take();
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.load_error = None;
                if let Some(img) = img {
                    match &mut i.texture {
                        Some(t) => media::show_on(t, img),
                        None => i.texture = Some(ctx.load_texture(format!("delay{id}"), img, media::TEX)),
                    }
                }
            }
        }
    }

    /// Presentations: when PowerPoint is done, the pictures become a Diashow.
    fn poll_slide_jobs(&mut self) {
        let mut done = Vec::new();
        for (k, job) in self.slide_jobs.iter_mut().enumerate() {
            if let Some(res) = job.poll() {
                done.push((k, job.id, res));
            }
        }
        for (k, id, res) in done.into_iter().rev() {
            self.slide_jobs.remove(k);
            let msg = match &res {
                Ok(_) => "Präsentation ist bereit – „Nächste“/„Vorige“ im Zahnrad oder per Taste/Pult weiterschalten".to_string(),
                Err(e) => e.clone(),
            };
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.loading = false;
                match res {
                    Ok(folder) => {
                        if let SourceKind::Slides { folder: f, .. } = &mut i.kind {
                            *f = folder.to_string_lossy().to_string();
                        }
                        i.slide_at = None;
                        i.load_error = None;
                    }
                    Err(e) => i.load_error = Some(e),
                }
            }
            self.say(msg);
        }
    }

    /// Stops converting a presentation.
    pub(crate) fn cancel_slide_job(&mut self, k: usize) {
        if k < self.slide_jobs.len() {
            let mut job = self.slide_jobs.remove(k);
            job.cancel();
            let id = job.id;
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.loading = false;
                i.load_error = Some("Umwandlung abgebrochen".into());
            }
        }
    }

    /// MIDI desk: keep the chosen device connected and carry out what it sends.
    fn sync_midi(&mut self) {
        if self.still() {
            return;
        }
        // while the settings window is open, its (not yet applied) choice counts
        let wanted = self.draft.as_ref().map(|d| d.midi_device.clone()).unwrap_or_else(|| self.settings.midi_device.clone());
        if self.midi.as_ref().is_some_and(|d| d.name != wanted) {
            self.midi = None;
            self.midi_status.clear();
        }
        if self.now - self.midi_tried > 3.0 && (self.draft.is_some() || (self.midi.is_none() && !wanted.is_empty())) {
            self.midi_tried = self.now;
            if self.draft.is_some() {
                self.midi_ports = crate::midi::ports();
            }
            if self.midi.is_none() && !wanted.is_empty() {
                match crate::midi::Desk::open(&wanted) {
                    Ok(d) => {
                        self.midi_status = if d.has_lamps() || !self.settings.midi_lamps { String::new() } else { "verbunden – dieses Gerät hat keinen Rückweg, Lämpchen bleiben daher aus".into() };
                        self.midi = Some(d);
                    }
                    Err(e) => self.midi_status = e,
                }
            }
        }
        if wanted.is_empty() {
            self.midi_status.clear();
        }
        let msgs: Vec<crate::midi::Msg> = match &self.midi {
            Some(d) => d.rx.try_iter().collect(),
            None => return,
        };
        let lamps: Vec<(u32, u8)> = if self.settings.midi_lamps {
            let [off, on, air] = self.settings.midi_lamp;
            let mut l: Vec<(u32, u8)> = Vec::new();
            for m in self.settings.midi_map.iter().filter(|m| m.key != 0) {
                let v = [off, on, air][self.action_state(m.action, &m.cmd) as usize];
                // several functions on one key: it shines as soon as one of them is on
                match l.iter_mut().find(|e| e.0 == m.key) {
                    Some(e) if e.1 == off => e.1 = v,
                    Some(_) => {}
                    None => l.push((m.key, v)),
                }
            }
            l
        } else {
            vec![]
        };
        if let Some(d) = &mut self.midi {
            for m in &msgs {
                d.touched(m.key);
            }
            d.lights(&lamps);
        }
        for m in msgs {
            let last = self.midi_last.insert(m.key, m.value).unwrap_or(0);
            let ctrl = crate::midi::is_controller(m.key);
            // a key counts when it is pressed; a controller button when it goes from "off" to "on"
            let pressed = if ctrl { m.value >= 64 && last < 64 } else { m.value > 0 };
            if let Some(slot) = self.midi_learn {
                if !(pressed || ctrl) {
                    continue;
                }
                if let Some(d) = self.draft.as_mut() {
                    match slot {
                        usize::MAX => d.midi_tbar = m.key,
                        x if x == usize::MAX - 1 => d.midi_master = m.key,
                        i => {
                            if let Some(e) = d.midi_map.get_mut(i) {
                                e.key = m.key;
                            }
                        }
                    }
                }
                self.midi_learn = None;
                continue;
            }
            let v = m.value as f32 / 127.0;
            if m.key == self.settings.midi_tbar && self.auto.is_none() {
                self.tbar = if self.midi_flip { 1.0 - v } else { v };
                if self.tbar >= 0.97 {
                    let (from, to) = (self.program, self.preview);
                    self.complete_switch(from, to);
                    self.tbar = 0.0;
                    self.midi_flip = !self.midi_flip;
                }
                continue;
            }
            if m.key == self.settings.midi_master {
                self.master_volume = v;
                continue;
            }
            if pressed {
                let acts: Vec<settings::MidiMap> = self.settings.midi_map.iter().filter(|e| e.key == m.key).cloned().collect();
                for a in acts {
                    self.run_action(a.action, &a.cmd);
                }
            }
        }
    }

    /// Web pages: one background worker per page; restarted when the settings change.
    fn sync_webpages(&mut self) {
        if self.still() {
            return;
        }
        let mut wanted: HashMap<u32, (String, String, f32, bool, bool, f32)> = HashMap::new();
        for i in &self.inputs {
            if let SourceKind::Web { url, secs, transparent, live, zoom } = &i.kind {
                if !url.trim().is_empty() {
                    wanted.insert(i.id, (format!("{url}|{}|{transparent}|{live}|{zoom}|{}", if *live { 0.0 } else { *secs }, self.feed_failed.contains(&i.id)), web::full_address(url.trim()), *secs, *transparent, *live, *zoom));
                }
            }
        }
        self.web_pages.retain(|id, (key, stop, _)| {
            let keep = wanted.get(id).is_some_and(|w| w.0 == *key);
            if !keep {
                stop.store(true, Ordering::Relaxed);
            }
            keep
        });
        for (id, (key, url, secs, tr, live, zoom)) in wanted {
            if !self.web_pages.contains_key(&id) {
                let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let sound = audio::new_buf();
                if live {
                    crate::browser::live(id, url, zoom, tr, stop.clone(), self.img_tx.clone(), sound.clone());
                } else {
                    media::web_worker(id, url, secs, tr, zoom, stop.clone(), self.img_tx.clone());
                }
                self.web_pages.insert(id, (key, stop, sound));
            }
        }
    }

    /// Countdown: 0 = start, 1 = stop, 2 = back to the beginning.
    fn timer(&mut self, id: u32, what: u8) {
        let now = self.now;
        let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) else { return };
        match what {
            0 => {
                if i.timer_since.is_none() {
                    if i.time_left(now) <= 0.0 {
                        i.timer_used = 0.0;
                    }
                    i.timer_since = Some(now);
                }
            }
            1 => {
                if let Some(s) = i.timer_since.take() {
                    i.timer_used += now - s;
                }
            }
            _ => {
                i.timer_used = 0.0;
                if i.timer_since.is_some() {
                    i.timer_since = Some(now);
                }
            }
        }
    }

    fn video_seek(&mut self, id: u32, secs: f64) {
        let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) else { return };
        if !matches!(i.kind, SourceKind::Video { .. }) {
            return;
        }
        let max = i.duration.map_or(f64::MAX, |d| (d - 0.05).max(0.0));
        i.pos_start = secs.clamp(0.0, max);
        i.pos_since = None;
        self.stop_feed(id);
    }

    /// Start players for video files, cameras, screen and streams; take over their newest frames.
    fn sync_feeds(&mut self, ctx: &egui::Context) {
        if self.still() {
            return;
        }
        let now = self.now;
        // other working size for all pictures: start the players again (never during a multi recording)
        let lines = settings::FEED_SIZES.get(self.settings.feed_size).map_or(1080, |s| s.1);
        if lines != media::feed_h() && self.mc_tracks.is_empty() {
            media::set_feed_lines(lines);
            let ids: Vec<u32> = self.feeds.keys().copied().collect();
            for id in ids {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.pos_start = i.position(now);
                    i.pos_since = None;
                }
                self.stop_feed(id);
            }
            self.net_recvs.clear();
            self.delay_bufs.clear();
            self.stingers.iter_mut().for_each(|s| *s = None);
        }
        let ff = self.ffmpeg();
        // new colour / green-screen settings: restart the player once the mouse is released
        if !ctx.input(|i| i.pointer.any_down()) {
            let changed: Vec<u32> = self
                .inputs
                .iter()
                .filter(|i| i.kind.is_feed() && self.feed_looks.get(&i.id).is_some_and(|f| *f != self.feed_filters(i)))
                .map(|i| i.id)
                .collect();
            for id in changed {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.pos_start = i.position(now);
                    i.pos_since = None;
                }
                self.stop_feed(id);
            }
        }
        // length of video files (asked once in the background)
        for inp in &self.inputs {
            if let SourceKind::Video { path, .. } = &inp.kind {
                if inp.duration.is_none() && !self.probing.contains(&inp.id) {
                    self.probing.insert(inp.id);
                    let (tx, id, path, ff) = (self.dur_tx.clone(), inp.id, path.clone(), ff.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send((id, media::probe_duration(&ff, &path)));
                    });
                }
            }
        }
        while let Ok((id, d)) = self.dur_rx.try_recv() {
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.duration = d;
            }
        }
        let mut start: Vec<(u32, Result<Feed, String>, String)> = Vec::new();
        for inp in &mut self.inputs {
            if let SourceKind::AudioIn { name } = &inp.kind {
                if name == crate::extras::PC_SOUND {
                    let lb = self.loopbacks.entry(inp.id).or_insert_with(|| crate::extras::Loopback::start(""));
                    inp.load_error = lb.error.lock().unwrap().clone();
                    continue;
                }
                if let Some((driver, first)) = crate::asio::parse(name) {
                    let t = self.asio_in.entry(inp.id).or_insert_with(|| {
                        let buf = audio::new_buf();
                        (crate::asio::input(driver, first, buf.clone()), buf)
                    });
                    inp.load_error = Some(t.0.state()).filter(|s| !s.is_empty());
                    continue;
                }
                if !self.afeeds.contains_key(&inp.id) && !self.feed_failed.contains(&inp.id) {
                    match AudioFeed::device(&ff, name) {
                        Ok(a) => {
                            self.afeeds.insert(inp.id, a);
                        }
                        Err(e) => {
                            self.feed_failed.insert(inp.id);
                            inp.load_error = Some(e);
                        }
                    }
                }
                if let Some(a) = self.afeeds.get(&inp.id) {
                    inp.load_error = a.error();
                }
                continue;
            }
            if self.feeds.contains_key(&inp.id) || self.feed_failed.contains(&inp.id) || matches!(&inp.kind, SourceKind::Replay { .. }) {
                continue;
            }
            let look = filters_for(inp, &self.settings);
            let res = match &inp.kind {
                SourceKind::Video { path, looping } if sources::is_sound_file(path) => Feed::music(&ff, path, *looping, inp.pos_start),
                SourceKind::Video { path, looping } => Feed::video(&ff, path, *looping, inp.pos_start, &look),
                SourceKind::Device { name, mode, audio } => Feed::device(&ff, name, mode, audio, &look),
                SourceKind::Screen { fps, window } => Feed::screen(&ff, *fps, window, &look),
                SourceKind::Sequence { folder, fps, looping } => Feed::sequence(&ff, folder, *fps, *looping, &look),
                SourceKind::Stream { url } => Feed::stream(&ff, url, &look),
                SourceKind::List { files, .. } if files.is_empty() => continue,
                SourceKind::List { files, .. } => {
                    let f = &files[inp.slide % files.len()];
                    if sources::is_sound_file(f) {
                        Feed::music(&ff, f, false, inp.pos_start)
                    } else {
                        Feed::video(&ff, f, false, inp.pos_start, &look)
                    }
                }
                _ => continue,
            };
            inp.pos_since = None;
            start.push((inp.id, res, look));
        }
        for (id, res, look) in start {
            match res {
                Ok(f) => {
                    self.feeds.insert(id, f);
                    self.feed_looks.insert(id, look);
                }
                Err(e) => {
                    self.feed_failed.insert(id);
                    if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                        i.load_error = Some(e);
                    }
                }
            }
        }
        let mut finished = Vec::new();
        let mut list_next = Vec::new();
        let mut again = Vec::new();
        for inp in &mut self.inputs {
            let Some(f) = self.feeds.get_mut(&inp.id) else { continue };
            if f.found_alpha() {
                inp.has_alpha = true;
            }
            if let Some(img) = f.pull(now, inp.paused).filter(|_| !inp.frozen) {
                let id = inp.id;
                media::show_in(ctx, &mut inp.texture, || format!("feed{id}"), img);
            }
            if f.running() && !inp.paused && inp.pos_since.is_none() {
                inp.pos_since = Some(now);
            }
            inp.load_error = f.error();
            // a video without repeat has reached its end: stop at the last picture
            if f.ended() && !inp.paused && inp.load_error.is_none() && matches!(inp.kind, SourceKind::Video { looping: false, .. } | SourceKind::Sequence { looping: false, .. }) {
                finished.push(inp.id);
            }
            if f.ended() && !inp.paused && matches!(inp.kind, SourceKind::List { .. }) {
                list_next.push(inp.id);
            }
            // connection lost or device unplugged: try again by itself
            if f.ended() && matches!(inp.kind, SourceKind::Device { .. } | SourceKind::Stream { .. } | SourceKind::Screen { .. }) {
                let why = inp.load_error.take().unwrap_or_else(|| "Verbindung getrennt".into());
                inp.load_error = Some(format!("{why} – neuer Versuch läuft …"));
                let since = *self.feed_seen.entry(inp.id).or_insert(now);
                if now - since > 3.0 {
                    again.push(inp.id);
                }
            } else {
                self.feed_seen.remove(&inp.id);
            }
        }
        for id in again {
            self.feeds.remove(&id);
            self.feed_seen.remove(&id);
        }
        for id in list_next {
            // next file of the list (at the end: from the start or stop)
            let (n, at_end, looping) = match self.get(Some(id)).map(|i| (&i.kind, i.slide)) {
                Some((SourceKind::List { files, looping }, k)) => (files.len(), k + 1 >= files.len(), *looping),
                _ => continue,
            };
            if n == 0 {
                continue;
            }
            if at_end && !looping {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.paused = true;
                    i.pos_since = None;
                }
                self.fire(5, id);
            } else {
                self.step_list(id, 1);
            }
        }
        for id in finished {
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.pos_start = i.duration.unwrap_or_else(|| i.position(now));
                i.pos_since = None;
                i.paused = true;
            }
            self.fire(5, id);
        }
    }

    fn out_size(&self) -> (u32, u32) {
        let w = settings::OUTPUT_SIZES.get(self.settings.output_size).map_or(1920, |s| s.1);
        let h = ((w as f32 / self.settings.aspect()) / 2.0).round() as u32 * 2;
        (w, h)
    }

    fn fps(&self) -> f32 {
        settings::FRAME_RATES.get(self.settings.frame_rate).map_or(25.0, |f| f.1)
    }

    /// The broadcast picture as recordings, livestreams and guests get it.
    fn pgm_key(&self) -> OffKey {
        let (w, h) = self.out_size();
        (OffWhat::Program(0xFFFF), w, h, false)
    }

    /// Picture slot of an output picture (it is rendered as long as something needs it).
    fn off_slot(&mut self, key: OffKey) -> media::FrameSlot {
        self.off_jobs.entry(key).or_default().clone()
    }

    /// Is NDI switched on anywhere (outputs, single sources, sound outputs, sources, search)?
    fn wants_ndi(&self) -> bool {
        self.settings.outputs.iter().any(|o| o.ndi)
            || self.settings.net_inputs[0]
            || self.settings.net_audio_outs[0]
            || self.inputs.iter().any(|i| matches!(i.kind, SourceKind::Net { proto: 0, .. }))
            || self.net_pick.as_ref().is_some_and(|p| p.proto == crate::netvideo::Proto::Ndi)
    }

    pub(crate) fn start_ndi_install(&mut self) {
        if self.ndi_install.is_some() || self.still() {
            return;
        }
        self.ndi_install_tried = true;
        self.ndi_install = Some(crate::extras::NdiInstall::start());
    }

    /// NDI needed but missing: install it by itself; once ready, restart everything that uses NDI.
    fn sync_ndi(&mut self) {
        if self.still() {
            return;
        }
        let ready = crate::netvideo::available(crate::netvideo::Proto::Ndi).is_ok();
        if !ready && !self.ndi_install_tried && self.wants_ndi() {
            self.start_ndi_install();
        }
        if ready && !self.ndi_was_ready {
            // senders/receivers that failed without NDI start again now
            self.net_sends.retain(|k, _| k.1 != 0);
            self.net_extra.retain(|k, _| !k.starts_with("0|"));
            self.net_recvs.retain(|_, r| !r.0.starts_with("0|"));
            if self.ndi_install_tried {
                self.say("NDI ist eingerichtet – NDI-Quellen und -Ausgänge laufen jetzt.");
            }
        }
        self.ndi_was_ready = ready;
    }

    fn vcam_key(&self) -> Option<OffKey> {
        let what = match self.settings.vcam_source {
            1 => OffWhat::Preview,
            2 => OffWhat::Multi(0),
            3 => OffWhat::Multi(1),
            _ => OffWhat::Program(0xFFFF),
        };
        self.settings.vcam_on.then_some((what, [1280, 1920][self.settings.vcam_hd as usize], [720, 1080][self.settings.vcam_hd as usize], false))
    }

    /// Virtual camera: started, stopped or changed as set.
    fn sync_vcam(&mut self) {
        let want = if self.still() { None } else { self.vcam_key() };
        if self.vcam.as_ref().map(|v| v.0) == want {
            return;
        }
        if self.vcam.take().is_some() && want.is_some() {
            return; // the old one needs a moment to let go
        }
        if let Some(k) = want {
            let slot = self.off_slot(k);
            self.vcam = Some((k, crate::vcam::VCam::start(k.1, k.2, self.fps(), slot)));
        }
    }

    fn toggle_vcam(&mut self) {
        self.settings.vcam_on = !self.settings.vcam_on;
        if self.settings.vcam_on && !crate::vcam::installed() {
            self.settings.vcam_on = false;
            self.say("Virtuelle Kamera: Es fehlt der Kamera-Treiber. Er kommt kostenlos mit OBS Studio (obsproject.com): einmal installieren, dann hier wieder einschalten.");
            return;
        }
        let _ = self.settings.save();
        self.say(if self.settings.vcam_on { "Virtuelle Kamera an – im anderen Programm als Kamera „OBS Virtual Camera“ wählen." } else { "Virtuelle Kamera aus." });
    }

    /// What an output shows, rendered for it alone.
    fn out_what(o: &settings::OutputCfg) -> OffWhat {
        match o.source {
            1 => OffWhat::Preview,
            2 => OffWhat::Input(o.input),
            3 => OffWhat::Multi(0),
            4 => OffWhat::Multi(1),
            _ => OffWhat::Program(o.overlays),
        }
    }

    /// Picture size of an output in pixels.
    fn out_px(&self, o: &settings::OutputCfg) -> (u32, u32) {
        let w = if o.size == 0 { self.out_size().0 } else { settings::OUTPUT_SIZES.get(o.size - 1).map_or(1920, |s| s.1) };
        let w = (w / 2) * 2;
        let h = ((w as f32 / self.settings.aspect()) / 2.0).round() as u32 * 2;
        (w, h)
    }

    fn out_key(&self, o: &settings::OutputCfg) -> OffKey {
        let (w, h) = self.out_px(o);
        (Self::out_what(o), w, h, o.alpha == 1)
    }

    /// The pictures rendered for outputs: start/stop with the outputs that need them.
    fn sync_off_jobs(&mut self) {
        let mut wanted: Vec<OffKey> = Vec::new();
        wanted.extend(self.snap_key);
        if self.guest_server.is_some() && self.guest_shared.any_connected() {
            wanted.push(self.pgm_key());
        }
        wanted.extend(self.delay_bufs.values().map(|b| b.1));
        wanted.extend(self.scope_key());
        self.off_plain = wanted.clone();
        wanted.extend(self.settings.outputs.iter().filter(|o| o.ndi || o.omt || o.srt || o.sdi).map(|o| self.out_key(o)));
        wanted.extend(self.stream_off.iter().copied());
        wanted.extend(self.mc_off.iter().copied());
        let recs = [self.rec_enc.is_some(), self.rec_enc2.is_some()];
        wanted.extend((0..2).filter(|k| recs[*k]).filter_map(|k| self.rec_keys[k]));
        wanted.extend(self.replays.keys());
        wanted.extend(self.net_off.iter().copied());
        wanted.extend(self.vcam_key());
        self.off_jobs.retain(|k, _| wanted.contains(k));
        self.off_targets.retain(|k, _| wanted.contains(k));
        for k in wanted {
            self.off_jobs.entry(k).or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(None)));
        }
    }

    /// Sound of an output: its choice, optionally 20 dB louder.
    fn out_sound(&self, o: &settings::OutputCfg) -> Receiver<Vec<f32>> {
        let silence = Some(u32::MAX - 7);
        let rx = match o.audio {
            1 => self.audio.add_sink(None),
            c @ (2 | 3 | 5..=9) => self.audio.add_bus_sink(settings::bus_of_choice(c).unwrap_or(0)),
            4 => self.audio.add_sink(silence),
            _ if o.source == 2 => {
                let has = self.get(Some(o.input)).is_some_and(|i| i.kind.has_audio());
                self.audio.add_sink(if has { Some(o.input) } else { silence })
            }
            _ => self.audio.add_sink(None),
        };
        if !o.boost {
            return rx;
        }
        let (tx, out) = channel::<Vec<f32>>();
        std::thread::spawn(move || {
            while let Ok(mut b) = rx.recv() {
                for v in b.iter_mut() {
                    *v = (*v * 10.0).clamp(-1.0, 1.0);
                }
                if tx.send(b).is_err() {
                    break;
                }
            }
        });
        out
    }

    /// Network outputs (SRT): start, restart on changes, retry after a lost connection.
    fn sync_outputs(&mut self) {
        if self.still() {
            return;
        }
        self.sync_off_jobs();
        let count = self.settings.outputs.len();
        // first all outputs by SRT, then all by SDI card
        self.net_outs.resize_with(count * 2, || None);
        for i in 0..count * 2 {
            let o = self.settings.outputs[i % count].clone();
            let card = i >= count;
            if !(if card { o.sdi } else { o.srt }) {
                if let Some(old) = self.net_outs[i].take() {
                    if let Some(e) = old.enc {
                        e.stop();
                    }
                }
                continue;
            }
            let target = match card {
                true if o.sdi_device.is_empty() => Err("Bitte unter ⚙ die SDI-Karte wählen".to_string()),
                true => Ok(crate::sdi::target(&o.sdi_device, o.sdi_mode)),
                false => o.srt_target(),
            };
            let ok = self.out_key(&o);
            let key = if card { format!("{ok:?}|{target:?}|{}|{}|{}", o.audio, o.boost, self.fps()) } else { format!("{ok:?}|{target:?}|{}|{}|{}|{}|{}", o.srt_quality, o.srt_hw, o.srt_lowpower, o.audio, o.boost) };
            if self.net_outs[i].as_ref().is_some_and(|x| x.key != key) {
                if let Some(e) = self.net_outs[i].take().and_then(|x| x.enc) {
                    e.stop();
                }
            }
            if self.net_outs[i].is_none() {
                self.net_outs[i] = Some(NetOut { key: key.clone(), enc: None, retry_at: 0.0, state: "startet …".into() });
            }
            let target = match target {
                Ok(t) => t,
                Err(e) => {
                    if let Some(x) = &mut self.net_outs[i] {
                        x.state = e;
                    }
                    continue;
                }
            };
            // ended (no receiver, connection lost): show why and try again in 5 s
            let now = self.now;
            let mut need_start = false;
            if let Some(x) = &mut self.net_outs[i] {
                if x.enc.as_ref().is_some_and(|e| e.is_done()) {
                    let msg = x.enc.take().map(|e| e.message()).unwrap_or_default();
                    x.state = format!("getrennt – neuer Versuch in 5 s ({msg})");
                    x.retry_at = now + 5.0;
                }
                if let Some(e) = &x.enc {
                    if e.progress.load(Ordering::Relaxed) {
                        x.state = "sendet".into();
                    }
                }
                need_start = x.enc.is_none() && now >= x.retry_at;
            }
            if need_start {
                let res = self.start_net_out(&o, &target);
                if let Some(x) = &mut self.net_outs[i] {
                    match res {
                        Ok(e) => {
                            x.enc = Some(e);
                            x.state = "verbindet …".into();
                        }
                        Err(e) => {
                            x.state = e;
                            x.retry_at = now + 5.0;
                        }
                    }
                }
            }
        }
        self.sync_net_sends();
    }

    fn start_net_out(&mut self, o: &settings::OutputCfg, target: &str) -> Result<Encoder, String> {
        let key = self.out_key(o);
        let slot = self.off_jobs.get(&key).cloned().ok_or("Bild wird vorbereitet …")?;
        if let OffWhat::Input(id) = key.0 {
            self.get(Some(id)).ok_or("Quelle wählen")?;
        }
        let (w, h) = (key.1, key.2);
        let fps = self.fps();
        if target.starts_with("sdi:") {
            let sound = self.out_sound(o);
            return Encoder::start("", w, h, fps, slot, Some(sound), vec!["-pix_fmt".into(), "yuv420p".into()], target.to_string());
        }
        let gop = format!("{}", (fps * 2.0).round() as u32);
        let (_, vk, ak, hevc) = settings::SRT_QUALITY[o.srt_quality.min(settings::SRT_QUALITY.len() - 1)];
        let hw = if o.srt_hw { crate::extras::hw_encoders().flatten() } else { None };
        let codec = match (hw, hevc) {
            (Some(h), false) => h.0,
            (Some(h), true) => h.1,
            (None, false) => "libx264",
            (None, true) => "libx265",
        };
        let vb = format!("{vk}k");
        let mut a: Vec<String> = ["-c:v", codec, "-pix_fmt", "yuv420p", "-b:v", &vb, "-maxrate", &vb, "-bufsize", &vb, "-g", &gop].map(String::from).to_vec();
        match codec {
            "libx264" => a.extend(["-preset", "veryfast", "-tune", "zerolatency"].map(String::from)),
            "libx265" => a.extend(["-preset", "ultrafast", "-tune", "zerolatency"].map(String::from)),
            c if c.contains("qsv") && o.srt_lowpower => a.extend(["-low_power", "1"].map(String::from)),
            _ => {}
        }
        if hevc && codec.contains("hevc") || codec == "libx265" {
            a.extend(["-tag:v", "hvc1"].map(String::from));
        }
        a.extend(["-c:a".to_string(), "aac".to_string(), "-b:a".to_string(), format!("{ak}k"), "-f".to_string(), "mpegts".to_string()]);
        let sound = self.out_sound(o);
        Encoder::start(&self.ffmpeg(), w, h, fps, slot, Some(sound), a, target.to_string())
    }

    /// Draws the pictures of the outputs away from the screen (own size, own overlays, transparency).
    fn render_offscreen(&mut self, ctx: &egui::Context) {
        if self.off_jobs.is_empty() || self.still() {
            return;
        }
        let step = 1.0 / self.fps().clamp(5.0, 60.0) as f64;
        let due = self.now >= self.next_off - 0.003;
        if due {
            // steady steps; after a hold-up start counting anew
            self.next_off = if self.now - self.next_off > step { self.now + step } else { self.next_off + step };
        }
        let ppp = ctx.pixels_per_point();
        let jobs: Vec<(OffKey, media::FrameSlot)> = self.off_jobs.iter().map(|(k, v)| (*k, v.clone())).collect();
        for (key, slot) in jobs {
            let (what, w, h, alpha) = key;
            // encoders take the video form; the ordinary one only if somebody looks at it
            // (two holders are the list itself and this loop)
            let twin = if alpha { None } else { media::used_twin(&slot) };
            let want = [twin.is_none() || self.off_plain.contains(&key) || std::sync::Arc::strong_count(&slot) > 2, twin.is_some()];
            let (target, copier) = self
                .off_targets
                .entry(key)
                .or_insert_with(|| {
                    // copying the pictures out of the graphics card's buffers is a job of its own
                    let (tx, rx) = channel::<(media::FrameSlot, eframe::egui_glow::takedeck::Shot)>();
                    std::thread::spawn(move || {
                        while let Ok((slot, shot)) = rx.recv() {
                            let mut px = shot.into_vec();
                            if alpha {
                                finish_pixels(&mut px);
                            }
                            *slot.lock().unwrap() = Some(std::sync::Arc::new(px));
                        }
                    });
                    (std::sync::Arc::new(std::sync::Mutex::new(eframe::egui_glow::takedeck::OffTarget::new(w, h))), tx)
                })
                .clone();
            let prims = due.then(|| {
                let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(w as f32 / ppp, h as f32 / ppp));
                let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new(("lm_off", format!("{key:?}"))));
                let p = Painter::new(ctx.clone(), layer, rect);
                match what {
                    OffWhat::Program(mask) => self.draw_program_ex(&p, rect, mask, alpha),
                    OffWhat::Preview => self.draw_preview_pic(&p, rect),
                    OffWhat::Multi(k) => self.draw_multiview_n(&p, rect, k as usize),
                    OffWhat::Input(id) => {
                        if !alpha {
                            p.rect_filled(rect, 0.0, Color32::BLACK);
                        }
                        if let Some(i) = self.get(Some(id)) {
                            draw_input(&p, rect, i, 1.0, self.now, &self.inputs);
                        }
                    }
                }
                let shapes: Vec<egui::epaint::ClippedShape> = ctx.graphics_mut(|g| std::mem::take(g.entry(layer))).all_entries().cloned().collect();
                ctx.tessellate(shapes, ppp)
            });
            // finished pictures are fetched on every drawing, new ones started when due
            let cb = eframe::egui_glow::CallbackFn::new(move |_info, painter| {
                let clear = [0.0, 0.0, 0.0, if alpha { 0.0 } else { 1.0 }];
                painter.render_target(&mut target.lock().unwrap(), ppp, prims.as_deref(), clear, want, &mut |form, shot| {
                    let to = if form == eframe::egui_glow::takedeck::NV12 { twin.as_ref() } else { Some(&slot) };
                    if let Some(to) = to {
                        let _ = copier.send((to.clone(), shot));
                    }
                });
            });
            ctx.layer_painter(egui::LayerId::background())
                .add(egui::PaintCallback { rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(1.0, 1.0)), callback: std::sync::Arc::new(cb) });
        }
    }

    /// Colour correction, key and LUT of every source, for the graphics card.
    fn sync_looks(&mut self) {
        let all = self.inputs.iter().filter_map(|i| Some((i.texture.as_ref()?.id(), i.look.gpu()?))).collect();
        eframe::egui_glow::takedeck::set_looks(all);
    }

    /// Drawing runs at a multiple of the broadcast's frame rate, so every output picture is new
    /// and none is shown twice.
    fn keep_pace(&mut self) {
        let fps = self.fps().clamp(5.0, 60.0) as f64;
        let ui = settings::UI_RATES.get(self.settings.ui_rate).map_or(0.0, |r| r.1) as f64;
        let rate = if ui > 0.0 && self.off_jobs.is_empty() { ui } else { fps * (50.0 / fps).ceil().max(1.0) };
        let step = std::time::Duration::from_secs_f64(1.0 / rate);
        let mut real = std::time::Instant::now();
        let due = self.next_tick.unwrap_or(real);
        if due > real {
            std::thread::sleep((due - real).min(step));
            real = std::time::Instant::now();
        }
        // The program lives in exact steps, not in the moment the computer got round to drawing:
        // movements and videos stay even. After a short hold-up the missed steps are made up for,
        // after a long one counting starts anew.
        let due = if real > due + std::time::Duration::from_millis(250) || due > real + step { real } else { due };
        self.now = due.duration_since(self.clock).as_secs_f64();
        self.next_tick = Some(due + step);
    }

    fn out_states(&self) -> Vec<String> {
        (0..self.settings.outputs.len())
            .map(|i| {
                let mut parts: Vec<String> = Vec::new();
                if let Some(o) = self.net_outs.get(i).and_then(|o| o.as_ref()) {
                    parts.push(format!("SRT {}", o.state));
                }
                if let Some(o) = self.net_outs.get(self.settings.outputs.len() + i).and_then(|o| o.as_ref()) {
                    parts.push(format!("SDI {}", o.state));
                }
                for p in 0..2u8 {
                    if let Some((_, s)) = self.net_sends.get(&(i, p)) {
                        parts.push(s.state.lock().unwrap().clone());
                    }
                }
                if parts.is_empty() {
                    "aus".to_string()
                } else {
                    parts.join(" · ")
                }
            })
            .collect()
    }

    /// State lines of the single-source and sound-only senders.
    pub(crate) fn net_extra_states(&self) -> Vec<String> {
        let mut v: Vec<String> = self.net_extra.values().map(|(_, s)| s.state.lock().unwrap().clone()).collect();
        v.sort();
        v
    }

    /// Cameras / video calls / microphones / clocks one by one, and the sound outputs, as NDI/OMT sources.
    fn sync_net_extra(&mut self) {
        let prefix = if self.settings.net_prefix.trim().is_empty() { "TakeDeck".to_string() } else { self.settings.net_prefix.trim().to_string() };
        // (key, name, input id or sound output, kind) ; kind: 0 picture+sound, 1 sound only, 2 clock
        let mut wanted: Vec<(String, String, u8, Option<u32>, Option<usize>, u8)> = Vec::new();
        for p in 0..2u8 {
            if self.settings.net_inputs[p as usize] {
                for i in &self.inputs {
                    let kind = match i.kind {
                        SourceKind::Device { .. } | SourceKind::Guest { .. } => 0,
                        SourceKind::AudioIn { .. } => 1,
                        SourceKind::Clock { .. } => 2,
                        _ => continue,
                    };
                    wanted.push((format!("{p}|q{}|{:?}|{}", i.id, self.out_size(), self.fps()), format!("{prefix} {}", i.name.trim()), p, Some(i.id), None, kind));
                }
            }
            if self.settings.net_audio_outs[p as usize] {
                for k in 0..=audio::N_BUS {
                    let n = if k == 0 { "Summe".to_string() } else { self.audio_outs.name(k - 1) };
                    wanted.push((format!("{p}|a{k}"), format!("{prefix} Ton {n}"), p, None, Some(k), 1));
                }
            }
        }
        let fps = self.fps();
        self.net_extra.retain(|k, v| wanted.iter().any(|w| w.0 == *k && w.1 == v.0));
        let clocks: Vec<u32> = wanted.iter().filter(|w| w.5 == 2).filter_map(|w| w.3).collect();
        self.clock_feeds.retain(|id, _| clocks.contains(id));
        let (ow, oh) = self.out_size();
        self.net_off = wanted.iter().filter(|w| w.5 == 0).filter_map(|w| Some((OffWhat::Input(w.3?), ow, oh, false))).collect();
        for (key, name, p, input, out, kind) in wanted {
            if self.net_extra.contains_key(&key) {
                continue;
            }
            let proto = crate::netvideo::Proto::from_u8(p);
            let (w, h, slot): (u32, u32, media::FrameSlot) = match (kind, input) {
                (1, _) => (0, 0, std::sync::Arc::new(std::sync::Mutex::new(None))),
                (2, Some(id)) => {
                    let c = self.clock_feeds.entry(id).or_insert_with(crate::netvideo::ClockFeed::start);
                    (crate::netvideo::CLOCK_W, crate::netvideo::CLOCK_H, c.slot.clone())
                }
                (_, Some(id)) => (ow, oh, self.off_slot((OffWhat::Input(id), ow, oh, false))),
                _ => continue,
            };
            let sound = match (out, input) {
                (Some(0), _) => self.audio.add_sink(None),
                (Some(k), _) => self.audio.add_bus_sink(k - 1),
                (None, Some(id)) if self.get(Some(id)).is_some_and(|i| i.kind.has_audio()) => self.audio.add_sink(Some(id)),
                _ => self.audio.add_sink(Some(u32::MAX - 7)),
            };
            let s = crate::netvideo::NetSend::start(proto, &name, w, h, fps, slot, sound).unwrap_or_else(|e| crate::netvideo::NetSend::failed(format!("{} „{name}“: {e}", proto.name())));
            self.net_extra.insert(key, (name, s));
        }
    }

    /// NDI/OMT outputs: start, restart on changes, stop when switched off.
    fn sync_net_sends(&mut self) {
        self.sync_net_extra();
        let prefix = if self.settings.net_prefix.trim().is_empty() { "TakeDeck".to_string() } else { self.settings.net_prefix.trim().to_string() };
        let mut wanted: Vec<((usize, u8), String)> = Vec::new();
        for (i, o) in self.settings.outputs.iter().enumerate() {
            let name = if o.label.trim().is_empty() { format!("{prefix} Ausgang {}", i + 1) } else { format!("{prefix} {}", o.label.trim()) };
            let ok = self.out_key(o);
            for (p, on) in [(0u8, o.ndi), (1u8, o.omt)] {
                if on {
                    wanted.push(((i, p), format!("{name}|{ok:?}|{}|{}|{}|{}", self.fps(), o.omt_quality, o.audio, o.boost)));
                }
            }
        }
        self.net_sends.retain(|k, v| wanted.iter().any(|w| w.0 == *k && w.1 == v.0));
        for (k, key) in wanted {
            if self.net_sends.contains_key(&k) {
                continue;
            }
            let o = self.settings.outputs[k.0].clone();
            let name = key.split('|').next().unwrap_or("TakeDeck").to_string();
            let ok = self.out_key(&o);
            let Some(slot) = self.off_jobs.get(&ok).cloned() else { continue };
            let sound = self.out_sound(&o);
            let proto = crate::netvideo::Proto::from_u8(k.1);
            let opts = crate::netvideo::SendOpts { alpha: ok.3, omt_quality: settings::OMT_QUALITY_VALUES[o.omt_quality.min(3)] };
            let s = crate::netvideo::NetSend::start_with(proto, &name, ok.1, ok.2, self.fps(), slot, sound, opts).unwrap_or_else(crate::netvideo::NetSend::failed);
            // a problem is remembered so the page can show it, without retrying every frame
            self.net_sends.insert(k, (key, s));
        }
    }

    /// NDI/OMT sources: connect, show their pictures, report problems.
    fn sync_net_inputs(&mut self, ctx: &egui::Context) {
        if self.still() {
            return;
        }
        let wanted: Vec<(u32, String, u8, String)> = self
            .inputs
            .iter()
            .filter_map(|i| match &i.kind {
                SourceKind::Net { proto, name } => Some((i.id, format!("{proto}|{name}"), *proto, name.clone())),
                _ => None,
            })
            .collect();
        self.net_recvs.retain(|id, r| wanted.iter().any(|w| w.0 == *id && w.1 == r.0));
        for (id, key, proto, name) in wanted {
            if name.trim().is_empty() {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.load_error = Some("Sender wählen (⚙)".into());
                }
                continue;
            }
            let r = self.net_recvs.entry(id).or_insert_with(|| (key, crate::netvideo::NetRecv::start(crate::netvideo::Proto::from_u8(proto), &name), 0));
            let seq = r.1.seq.load(Ordering::Relaxed);
            let err = r.1.error.lock().unwrap().clone();
            let mut img = None;
            if seq != r.2 {
                r.2 = seq;
                img = r.1.pic.lock().unwrap().clone();
            }
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.load_error = if i.texture.is_some() && err.as_deref().is_some_and(|e| e.ends_with("…")) { None } else { err };
                if let Some(img) = img {
                    if !i.frozen {
                        match &mut i.texture {
                            Some(t) => media::show_on(t, img),
                            None => i.texture = Some(ctx.load_texture(format!("net{id}"), img, media::TEX)),
                        }
                    }
                }
            }
        }
    }

    /// Link a guest opens (place `slot`; 0 = placeholder).
    pub(crate) fn guest_link(&self, slot: u8) -> String {
        let mut url = format!("https://{}:{}/?gast={slot}", web::local_ip(), self.settings.guest_port);
        if !self.settings.guest_password.is_empty() {
            url.push_str(&format!("&pw={}", web::url_encode(&self.settings.guest_password)));
        }
        url
    }

    fn add_pc_sound(&mut self) {
        let i = self.new_input("PC-Ton", SourceKind::AudioIn { name: crate::extras::PC_SOUND.to_string() });
        self.add(i);
        if self.settings.monitor_on && self.settings.monitor_device.is_empty() {
            self.say("Tipp: Mithören über einen anderen Lautsprecher/Kopfhörer stellen, sonst nimmt der PC-Ton die eigene Mischung mit auf (Echo).");
        }
    }

    /// Video-call guests: server on/off, their pictures, sound back, broadcast picture for them.
    fn sync_guests(&mut self, ctx: &egui::Context) {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        if self.still() {
            return;
        }
        if !self.settings.guest_enabled {
            self.guest_server = None;
        } else if self.guest_server.as_ref().is_none_or(|g| g.port != self.settings.guest_port) {
            self.guest_server = None; // free the old port first
            self.guest_server = Some(crate::guests::GuestServer::start(self.settings.guest_port, self.guest_shared.clone()));
        }
        {
            let mut pw = self.guest_shared.password.lock().unwrap();
            if *pw != self.settings.guest_password {
                *pw = self.settings.guest_password.clone();
            }
        }
        let wanted: Vec<(u32, u8)> = self.inputs.iter().filter_map(|i| if let SourceKind::Guest { slot } = i.kind { Some((i.id, slot.clamp(1, 4))) } else { None }).collect();
        self.guest_backs.retain(|id, (slot, stop)| {
            let keep = wanted.contains(&(*id, *slot));
            if !keep {
                stop.store(true, Ordering::Relaxed);
            }
            keep
        });
        self.guest_seqs.retain(|id, _| wanted.iter().any(|w| w.0 == *id));
        self.guest_frames.retain(|id, _| wanted.iter().any(|w| w.0 == *id));
        let server_on = self.guest_server.is_some();
        for (id, slot) in wanted {
            let k = (slot - 1) as usize;
            // what the guest hears: everything except themselves
            if server_on && !self.guest_backs.contains_key(&id) {
                let rx = self.audio.add_sink_except(id);
                let stop = Arc::new(AtomicBool::new(false));
                let (st, sh) = (stop.clone(), self.guest_shared.clone());
                std::thread::spawn(move || {
                    while !st.load(Ordering::Relaxed) {
                        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
                            Ok(b) => sh.slots[k].push_back(&b),
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            Err(_) => break,
                        }
                    }
                });
                self.guest_backs.insert(id, (slot, stop));
            }
            let gs = &self.guest_shared.slots[k];
            let seq = gs.seq.load(Ordering::Relaxed);
            let last = self.guest_seqs.entry(id).or_insert(0);
            let mut img = None;
            if seq != *last {
                *last = seq;
                if let Some(j) = gs.jpeg.lock().unwrap().clone() {
                    if let Ok(d) = image::load_from_memory_with_format(&j, image::ImageFormat::Jpeg) {
                        let rgba = d.to_rgba8();
                        let fitted = crate::netvideo::fit_frame(rgba.as_raw(), rgba.width() as usize, rgba.height() as usize, rgba.width() as usize * 4, false, false);
                        *self.guest_frames.entry(id).or_insert_with(|| Arc::new(std::sync::Mutex::new(None))).lock().unwrap() = Some(Arc::new(fitted));
                        img = Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()));
                    }
                }
            }
            let connected = gs.connected();
            let who = gs.name.lock().unwrap().clone();
            let err = self.guest_server.as_ref().map(|g| g.error.lock().unwrap().clone()).unwrap_or_default();
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.load_error = if !self.settings.guest_enabled {
                    Some("Videoanruf ist aus – einschalten (⚙)".into())
                } else if !err.is_empty() {
                    Some(err)
                } else if !connected {
                    Some(format!("Gast {slot}: wartet – Link schicken (⚙)"))
                } else {
                    None
                };
                if connected && !who.trim().is_empty() && i.name == format!("Gast {slot}") {
                    i.name = format!("Gast {slot}: {}", who.trim());
                }
                if let Some(img) = img {
                    if !i.frozen {
                        match &mut i.texture {
                            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                            None => i.texture = Some(ctx.load_texture(format!("gast{id}"), img, egui::TextureOptions::LINEAR)),
                        }
                    }
                }
            }
        }
        // the broadcast for the guests, five pictures a second
        if server_on && self.guest_shared.any_connected() && self.now - self.last_guest_pgm > 0.2 && !self.guest_pgm_busy.load(Ordering::Relaxed) {
            self.last_guest_pgm = self.now;
            let key = self.pgm_key();
            let (w, h, slot) = (key.1, key.2, self.off_slot(key));
            let frame = slot.lock().unwrap().clone();
            if let Some(frame) = frame {
                self.guest_pgm_busy.store(true, Ordering::Relaxed);
                let (busy, sh) = (self.guest_pgm_busy.clone(), self.guest_shared.clone());
                std::thread::spawn(move || {
                    if let Some(j) = crate::guests::program_jpeg(&frame, w, h) {
                        *sh.program.lock().unwrap() = Some(Arc::new(j));
                    }
                    busy.store(false, Ordering::Relaxed);
                });
            }
        }
    }

    /// Extra picture mix: set its preview and/or broadcast directly.
    pub(crate) fn mix_set(&mut self, id: u32, preview: Option<u32>, program: Option<u32>) {
        let now = self.now;
        if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
            if let SourceKind::Mix { program: pg, preview: pv, from, since, fade } = &mut i.kind {
                if let Some(p) = preview {
                    *pv = p;
                }
                if let Some(p) = program {
                    *from = *pg;
                    *pg = p;
                    *since = now;
                    *fade = 0.0;
                }
            }
        }
    }

    /// Extra picture mix: preview goes on air (cut when `secs` = 0), the old picture goes to its preview.
    pub(crate) fn mix_take(&mut self, id: u32, secs: f32) {
        let now = self.now;
        if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
            if let SourceKind::Mix { program, preview, from, since, fade } = &mut i.kind {
                *from = *program;
                std::mem::swap(program, preview);
                *since = now;
                *fade = secs.max(0.0);
            }
        }
    }

    /// Looks for NDI or OMT senders in the background.
    pub(crate) fn search_net(&mut self, proto: crate::netvideo::Proto) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::netvideo::find_sources(proto));
        });
        let manual = self.net_pick.take().map(|p| p.manual).unwrap_or_default();
        self.net_pick = Some(NetPick { proto, rx: Some(rx), list: None, manual });
    }

    pub(crate) fn add_net_source(&mut self, proto: crate::netvideo::Proto, name: &str) {
        let short = name.rsplit(['(', '/']).next().unwrap_or(name).trim_end_matches(')').trim();
        let label = if short.is_empty() { proto.name().to_string() } else { short.to_string() };
        let i = self.new_input(&label, SourceKind::Net { proto: (proto == crate::netvideo::Proto::Omt) as u8, name: name.to_string() });
        let id = self.add(i);
        self.preview = Some(id);
    }

    fn target_dir(&self) -> PathBuf {
        if self.settings.rec_folder.is_empty() {
            videos_dir().join("TakeDeck")
        } else {
            PathBuf::from(&self.settings.rec_folder)
        }
    }

    fn file_name(&self, extra: &str) -> String {
        self.file_name_from(&self.settings.recs[0].name.clone(), extra)
    }

    fn file_name_from(&self, template: &str, extra: &str) -> String {
        let now = chrono::Local::now();
        let base = if template.trim().is_empty() { "Aufnahme_{datum}_{zeit}".to_string() } else { template.to_string() };
        let mut n = base
            .replace("{datum}", &now.format("%Y-%m-%d").to_string())
            .replace("{zeit}", &now.format("%H-%M-%S").to_string());
        if !extra.is_empty() {
            n = format!("{n}_{extra}");
        }
        n.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect()
    }

    /// Output options of recording `k` (video, sound, container) and the file ending.
    fn rec_cfg_args(&self, k: usize, w: u32, h: u32) -> (Vec<String>, String) {
        let r = &self.settings.recs[k];
        let mut a: Vec<String> = Vec::new();
        if r.kind == 6 {
            a.extend(r.custom.split_whitespace().map(String::from));
            if !r.audio {
                a.push("-an".into());
            } else if r.audio_delay_ms != 0 {
                a.extend(["-af".into(), audio_shift(r.audio_delay_ms)]);
            }
            let ext = r.custom_ext.trim().trim_start_matches('.');
            return (a, if ext.is_empty() { "mp4".into() } else { ext.to_string() });
        }
        let out = if r.size == 0 {
            self.out_size()
        } else {
            let w = settings::OUTPUT_SIZES.get(r.size - 1).map_or(1920, |o| o.1);
            (w, ((w as f32 / self.settings.aspect()) / 2.0).round() as u32 * 2)
        };
        if out != (w, h) {
            a.extend(["-vf".into(), format!("scale={}:{}:flags=bicubic", out.0, out.1)]);
        }
        if r.rate > 0 {
            if let Some(fr) = settings::FRAME_RATES.get(r.rate - 1) {
                a.extend(["-r".into(), format!("{}", fr.1)]);
            }
        }
        let br = format!("{}M", r.mbps.clamp(1, 200));
        let hw = if r.hw { crate::extras::hw_encoders().flatten() } else { None };
        let profile = ["baseline", "main", "high"][r.profile.min(2)];
        let fps = if r.rate > 0 { settings::FRAME_RATES.get(r.rate - 1).map_or(self.fps(), |f| f.1) } else { self.fps() };
        let gop = format!("{}", (fps * r.gop_secs.clamp(1, 10) as f32).round() as u32);
        let preset = settings::REC_PRESETS[r.speed.min(4)];
        let ext: &str = match r.kind {
            1 => {
                let codec = hw.map_or("libx265", |h| h.1);
                a.extend(["-c:v", codec, "-pix_fmt", "yuv420p", "-b:v", &br, "-g", &gop, "-tag:v", "hvc1"].map(String::from));
                if codec == "libx265" {
                    a.extend(["-preset", if r.speed == 1 { "fast" } else { preset }].map(String::from));
                }
                "mp4"
            }
            2 => {
                a.extend(["-c:v", "prores_ks", "-profile:v", "2", "-pix_fmt", "yuv422p10le"].map(String::from));
                "mov"
            }
            3 => {
                a.extend(["-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p"].map(String::from));
                "avi"
            }
            4 | 7 => {
                a.extend(["-c:v", "wmv2", "-b:v", &br, "-g", &gop].map(String::from));
                "wmv"
            }
            _ => {
                let codec = hw.map_or("libx264", |h| h.0);
                a.extend(["-c:v", codec, "-pix_fmt", "yuv420p", "-b:v", &br, "-g", &gop, "-profile:v", profile].map(String::from));
                if codec == "libx264" {
                    a.extend(["-preset", preset].map(String::from));
                }
                if r.kind == 5 {
                    "mkv"
                } else {
                    "mp4"
                }
            }
        };
        if r.audio {
            if r.audio_delay_ms != 0 {
                a.extend(["-af".into(), audio_shift(r.audio_delay_ms)]);
            }
            let kb = format!("{}k", r.audio_kbps.clamp(64, 512));
            match r.kind {
                2 | 3 => a.extend(["-c:a", "pcm_s16le"].map(String::from)),
                4 | 7 => a.extend(["-c:a", "wmav2", "-b:a", &kb].map(String::from)),
                _ => a.extend(["-c:a", "aac", "-b:a", &kb].map(String::from)),
            }
        } else {
            a.push("-an".into());
        }
        if r.safe && matches!(r.kind, 0 | 1) && r.split_min == 0 {
            a.extend(["-movflags", "+frag_keyframe+empty_moov+default_base_moof"].map(String::from));
        }
        (a, ext.to_string())
    }

    /// Starts recording `k` (0 or 1) with its own settings.
    fn start_one_record(&mut self, k: usize) -> Result<Encoder, String> {
        let r = self.settings.recs[k].clone();
        let (w, h) = self.out_size();
        let key = if r.source == 1 { (OffWhat::Preview, w, h, false) } else { self.pgm_key() };
        self.rec_keys[k] = Some(key);
        let (cw, ch, slot) = (key.1, key.2, self.off_slot(key));
        let dir = self.target_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("Ordner nicht anlegbar: {e}"))?;
        let (mut args, ext) = self.rec_cfg_args(k, cw, ch);
        let name = self.file_name_from(&r.name, "");
        if r.kind == 7 {
            // same pictures twice: once to the viewers in the network, once into the file
            let relay = crate::extras::AsfRelay::start(r.stream_port)?;
            let mut out = args.clone();
            out.extend(relay.ffmpeg_target());
            out.extend(args);
            let target = dir.join(format!("{name}.wmv")).to_string_lossy().to_string();
            let sound = r.audio.then(|| match r.audio_src {
                0 => self.audio.add_sink(None),
                k => self.audio.add_bus_sink(k - 1),
            });
            let enc = Encoder::start(&self.ffmpeg(), cw, ch, self.fps(), slot, sound, out, target)?;
            self.rec_relays[k] = Some(relay);
            return Ok(enc);
        }
        let target = if r.split_min > 0 {
            // one file per part: name_001.mp4, name_002.mp4 …
            let secs = (r.split_min as u64 * 60).to_string();
            args.extend(["-force_key_frames".to_string(), format!("expr:gte(t,n_forced*{secs})")]);
            let fmt = match ext.as_str() {
                "avi" => "avi",
                "mov" => "mov",
                "mkv" => "matroska",
                "wmv" => "asf",
                _ => "mp4",
            };
            for a in ["-f", "segment", "-segment_time", &secs, "-reset_timestamps", "1", "-segment_format", fmt] {
                args.push(a.to_string());
            }
            dir.join(format!("{name}_%03d.{ext}")).to_string_lossy().to_string()
        } else {
            dir.join(format!("{name}.{ext}")).to_string_lossy().to_string()
        };
        let sound = r.audio.then(|| match r.audio_src {
            0 => self.audio.add_sink(None),
            k => self.audio.add_bus_sink(k - 1),
        });
        Encoder::start(&self.ffmpeg(), cw, ch, self.fps(), slot, sound, args, target)
    }

    fn start_record(&mut self) {
        if self.rec_enc.is_some() || self.rec_enc2.is_some() {
            return;
        }
        let dir = self.target_dir();
        if self.settings.warn_disk && media::free_bytes(&dir).is_some_and(|b| b < 2_000_000_000) {
            self.say("Achtung: weniger als 2 GB frei am Speicherort – die Aufnahme kann abbrechen.");
        }
        if self.settings.recs.iter().any(|r| r.hw) && crate::extras::hw_encoders().flatten().is_none() {
            self.say(format!("Grafikkarten-Encoder: {}", crate::extras::hw_encoder_text()));
        }
        let mut msgs = Vec::new();
        match self.start_one_record(0) {
            Ok(e) => {
                msgs.push(format!("Aufnahme läuft → {}", e.target));
                if let Some(r) = &self.rec_relays[0] {
                    msgs.push(format!("live zuschauen: http://{}:{}/", web::local_ip(), r.port));
                }
                self.rec_enc = Some(e);
            }
            Err(e) => msgs.push(format!("Aufnahme 1: {e}")),
        }
        if self.settings.recs[1].on {
            match self.start_one_record(1) {
                Ok(e) => {
                    msgs.push(format!("Aufnahme 2 → {}", e.target));
                    if let Some(r) = &self.rec_relays[1] {
                        msgs.push(format!("live zuschauen: http://{}:{}/", web::local_ip(), r.port));
                    }
                    self.rec_enc2 = Some(e);
                }
                Err(e) => msgs.push(format!("Aufnahme 2: {e}")),
            }
        }
        if self.rec_enc.is_some() || self.rec_enc2.is_some() {
            self.recording = Some(self.now);
        } else {
            }
        self.say(msgs.join(" · "));
    }

    fn stop_record(&mut self) {
        if let Some(e) = self.rec_enc.take() {
            e.stop();
            self.finishing.push(("Aufnahme".into(), e));
        }
        if let Some(e) = self.rec_enc2.take() {
            e.stop();
            self.finishing.push(("Aufnahme 2".into(), e));
        }
        self.recording = None;
        // the stream stays open a moment, so the file can be finished cleanly
        for r in self.rec_relays.iter_mut() {
            if let Some(r) = r.take() {
                self.relays_closing.push((self.now, r));
            }
        }
    }

    /// Sound only (WAV, 48 kHz, 32 bit): the sum, as heard on air.
    fn toggle_wav(&mut self) {
        if let Some((w, _)) = self.wav_rec.take() {
            w.stop();
            self.say(format!("Ton gespeichert: {}", w.path));
            return;
        }
        let dir = self.target_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.say(format!("Ordner nicht anlegbar: {e}"));
            return;
        }
        let path = dir.join(format!("{}.wav", self.file_name_from("Ton_{datum}_{zeit}", ""))).to_string_lossy().to_string();
        let rx = self.audio.add_sink(None);
        match crate::extras::WavRecorder::start(path.clone(), rx) {
            Ok(w) => {
                self.wav_rec = Some((w, self.now));
                self.say(format!("Tonaufnahme läuft → {path}"));
            }
            Err(e) => self.say(e),
        }
    }

    fn start_stream(&mut self) {
        let prof = self.settings.profile().clone();
        let dests: Vec<settings::StreamDest> = prof.dests.iter().filter(|d| d.enabled && !d.target().is_empty()).cloned().collect();
        if dests.is_empty() {
            self.say("Kein Livestream-Ziel mit Adresse eingeschaltet – bitte in den Livestream-Optionen eintragen.");
            self.show_stream = true;
            return;
        }
        self.stream_errors.clear();
        self.stream_off.clear();
        let fps = self.fps();
        let hw = crate::extras::hw_encoders().flatten();
        let mut errors = Vec::new();
        for d in dests {
            let srt = d.is_srt();
            let target = d.target();
            let fmt = if srt { "mpegts" } else { "flv" };
            let own = prof.app == 1;
            let (mut a, kbps, source, sound) = if own {
                (prof.custom.split_whitespace().map(String::from).collect::<Vec<_>>(), 6000, 0, 0)
            } else {
                let pl = crate::streamcfg::plan(&d, &prof, fps, self.settings.aspect(), hw);
                (pl.args, pl.vkbps + pl.akbps, pl.source, pl.sound)
            };
            // picture: the broadcast or one of the outputs
            let (cw, ch, slot) = if source > 0 && source <= self.settings.outputs.len() {
                let o = self.settings.outputs[source - 1].clone();
                let key = self.out_key(&o);
                self.stream_off.push(key);
                let slot = self.off_jobs.entry(key).or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(None))).clone();
                (key.1, key.2, slot)
            } else {
                let key = self.pgm_key();
                self.stream_off.push(key);
                (key.1, key.2, self.off_slot(key))
            };
            let rx = match sound {
                0 => self.audio.add_sink(None),
                k => self.audio.add_bus_sink(k - 1),
            };
            let delayed = !own && (prof.delay_secs > 0.0 || prof.net_buffer > 0.0);
            if !own {
                a.extend(["-f".to_string(), if delayed { "mpegts".to_string() } else { fmt.to_string() }]);
            }
            let mut enc_target = target.clone();
            if delayed {
                match crate::delay::DelayRelay::start(&self.ffmpeg(), prof.delay_secs, prof.net_buffer, kbps, vec!["-f".into(), fmt.into()], target.clone()) {
                    Ok(r) => {
                        enc_target = r.local.clone();
                        self.stream_relays.push(r);
                    }
                    Err(e) => {
                        self.stream_errors.insert(target, e.clone());
                        errors.push(e);
                        continue;
                    }
                }
            }
            match Encoder::start(&self.ffmpeg(), cw, ch, fps, slot, Some(rx), a, enc_target) {
                Ok(mut e) => {
                    e.target = target;
                    self.stream_encs.push(e)
                }
                Err(e) => {
                    self.stream_relays.retain(|r| {
                        let keep = r.target != target;
                        if !keep {
                            r.stop();
                        }
                        keep
                    });
                    self.stream_errors.insert(target, e.clone());
                    errors.push(e)
                }
            }
        }
        if self.stream_encs.is_empty() {
            self.say(errors.join(" · "));
            self.stream_off.clear();
                return;
        }
        self.stream = StreamState::Connecting(self.now);
    }

    /// State of each destination of the stream profile in use.
    pub(crate) fn stream_states(&self) -> Vec<(String, String, bool)> {
        let prof = self.settings.profile();
        prof.dests
            .iter()
            .enumerate()
            .map(|(k, d)| {
                let name = format!("Ziel {} · {}", k + 1, settings::STREAM_SERVICES.get(d.service).copied().unwrap_or("—"));
                let t = d.target();
                if !d.enabled || t.is_empty() {
                    return (name, if t.is_empty() { "keine Adresse".into() } else { "aus".into() }, false);
                }
                if let Some(e) = self.stream_encs.iter().find(|e| e.target == t) {
                    let frames = e.frames.load(Ordering::Relaxed);
                    let fps = self.fps().max(1.0);
                    let secs = frames as f64 / fps as f64;
                    if let Some(r) = self.stream_relays.iter().find(|r| r.target == t) {
                        let err = r.error.lock().unwrap().clone();
                        let sent = r.sent.load(Ordering::Relaxed) > 0;
                        let wait = *r.waiting.lock().unwrap();
                        let lost = r.dropped.load(Ordering::Relaxed);
                        let mut txt = if !err.is_empty() {
                            err
                        } else if sent {
                            format!("sendet · {} · {:.0} s verzögert", hms(secs), wait.max(r.delay))
                        } else if r.delay > 0.0 {
                            format!("wartet {:.0} von {:.0} s Verzögerung …", wait.min(r.delay), r.delay)
                        } else {
                            "verbindet …".into()
                        };
                        if lost > 0 {
                            txt.push_str(&format!(" · {:.1} MB verworfen (Puffer voll)", lost as f64 / 1e6));
                        }
                        return (name, txt, sent);
                    }
                    let live = e.progress.load(Ordering::Relaxed);
                    return (name, if live { format!("sendet · {}", hms(secs)) } else { "verbindet …".into() }, live);
                }
                if let Some(msg) = self.stream_errors.get(&t) {
                    return (name, format!("Fehler: {msg}"), false);
                }
                (name, "bereit".into(), false)
            })
            .collect()
    }

    fn stop_stream(&mut self) {
        for e in self.stream_encs.drain(..) {
            e.stop();
        }
        // the delayed part still waiting is not sent any more
        for r in self.stream_relays.drain(..) {
            r.stop();
        }
        self.stream_off.clear();
        self.stream = StreamState::Off;
    }

    /// Every 10 s while recording: free space and skipped pictures.
    fn check_warnings(&mut self) {
        if self.now - self.last_warn_check < 10.0 {
            return;
        }
        self.last_warn_check = self.now;
        if self.rec_enc.is_some() && self.settings.warn_disk {
            if let Some(b) = media::free_bytes(&self.target_dir()) {
                if b < 1_000_000_000 {
                    self.say(format!("Achtung: nur noch {:.1} GB frei am Aufnahme-Ort!", b as f64 / 1e9));
                }
            }
        }
        if self.settings.warn_dropped {
            let all: Vec<&Encoder> = self.rec_enc.iter().chain(self.rec_enc2.iter()).chain(self.stream_encs.iter()).collect();
            let (f, r) = all.iter().fold((0u64, 0u64), |a, e| (a.0 + e.frames.load(Ordering::Relaxed), a.1 + e.repeats.load(Ordering::Relaxed)));
            let (df, dr) = (f.saturating_sub(self.warn_counts.0), r.saturating_sub(self.warn_counts.1));
            self.warn_counts = (f, r);
            if df > 50 && dr * 5 > df {
                self.say(format!("Achtung: {} % der Bilder wurden wiederholt – der Rechner kommt nicht hinterher (Bildrate oder Auflösung senken).", dr * 100 / df));
            }
        }
    }

    /// Watch running ffmpeg jobs: finished files, connection, errors.
    fn poll_encoders(&mut self) {
        self.check_warnings();
        let mut msgs = Vec::new();
        self.finishing.retain(|(label, e)| {
            if e.is_done() {
                if e.succeeded() {
                    msgs.push(format!("{label} gespeichert: {}", e.target));
                } else {
                    msgs.push(format!("{label} fehlerhaft: {}", e.message()));
                }
                false
            } else {
                true
            }
        });
        if let Some(e) = &self.rec_enc {
            if e.is_done() {
                msgs.push(format!("Aufnahme abgebrochen: {}", e.message()));
                self.rec_enc = None;
            }
        }
        if let Some(e) = &self.rec_enc2 {
            if e.is_done() {
                msgs.push(format!("Aufnahme 2 abgebrochen: {}", e.message()));
                self.rec_enc2 = None;
            }
        }
        if self.recording.is_some() && self.rec_enc.is_none() && self.rec_enc2.is_none() {
            self.recording = None;
        }
        if !self.stream_encs.is_empty() {
            if let StreamState::Connecting(_) = self.stream {
                if self.stream_encs.iter().any(|e| e.progress.load(std::sync::atomic::Ordering::Relaxed) && !e.is_done()) {
                    self.stream = StreamState::Live(self.now);
                }
            }
            let mut failed = Vec::new();
            let errs = &mut self.stream_errors;
            let mut gone = Vec::new();
            self.stream_encs.retain(|e| {
                if e.is_done() {
                    failed.push(e.message());
                    errs.insert(e.target.clone(), e.message());
                    gone.push(e.target.clone());
                    false
                } else {
                    true
                }
            });
            self.stream_relays.retain(|r| {
                let keep = !gone.contains(&r.target);
                if !keep {
                    r.stop();
                }
                keep
            });
            if !failed.is_empty() {
                msgs.push(format!("Livestream-Ziel getrennt: {}", failed.join(" · ")));
            }
            if self.stream_encs.is_empty() {
                self.stream = StreamState::Off;
            }
        }
        self.poll_multi(&mut msgs);
        if let Some(m) = msgs.pop() {
            self.say(m);
        }
        // camera list arrived?
        if let Some(rx) = &self.cam_rx {
            if let Ok(r) = rx.try_recv() {
                self.cam_list = Some(r);
                self.cam_rx = None;
            }
        }
    }

    // ---------------------------------------------------------------- switching

    fn start_transition(&mut self, slot: usize) {
        if self.auto.is_some() {
            return;
        }
        self.start_trans(self.slots[slot.min(3)]);
    }

    fn start_trans(&mut self, s: Slot) {
        if self.auto.is_some() {
            return;
        }
        let mut dur = (s.ms as f64 / 1000.0).max(0.05);
        // sources set to start playing with the transition start right away
        if let Some(n) = self.preview {
            if self.get(Some(n)).is_some_and(|i| i.auto_play) {
                self.video_play(n);
            }
        }
        if s.kind == TransKind::Stinger {
            // the video decides the length
            match self.stingers.get(s.stinger.min(7) as usize).and_then(|x| x.as_ref()).filter(|st| st.dur > 0.0) {
                Some(st) => dur = st.dur,
                None => {
                    self.say(format!("Stinger-Übergang: Stinger {} hat kein Video (Einstellungen → Bedienung) – es wird geschnitten.", s.stinger.min(7) + 1));
                    dur = 0.05;
                }
            }
        }
        self.auto = Some(AutoTrans {
            kind: s.kind,
            stinger: s.stinger.min(7) as usize,
            start: self.now,
            dur,
            from: self.program,
            to: self.preview,
        });
        self.tbar = 0.0;
    }

    fn complete_switch(&mut self, from: Option<u32>, to: Option<u32>) {
        self.program = to;
        if self.settings.swap_after_transition && from.is_some() {
            self.preview = from;
        }
    }

    fn cut(&mut self) {
        if self.auto.is_some() {
            return;
        }
        let (from, to) = (self.program, self.preview);
        self.complete_switch(from, to);
        self.tbar = 0.0;
    }

    fn finish_auto(&mut self, force: bool) {
        if let Some(a) = &self.auto {
            if force || self.now - a.start >= a.dur {
                let (from, to) = (a.from, a.to);
                self.auto = None;
                self.complete_switch(from, to);
            }
        }
    }

    fn set_overlay(&mut self, n: usize, id: Option<u32>) {
        let now = self.now;
        let o = &mut self.overlays[n.min(7)];
        if o.id == id {
            return;
        }
        if let Some(old) = o.id {
            o.leaving = Some((old, now));
        }
        o.id = id;
        if id.is_some() {
            o.since = now;
        }
    }

    fn toggle_overlay(&mut self, n: usize, id: u32) {
        if self.overlays[n.min(7)].id == Some(id) {
            self.set_overlay(n, None);
        } else {
            self.set_overlay(n, Some(id));
        }
    }

    fn remove_input(&mut self, id: u32) {
        self.inputs.retain(|i| i.id != id);
        if self.program == Some(id) {
            self.program = None;
        }
        if self.preview == Some(id) {
            self.preview = None;
        }
        for o in &mut self.overlays {
            if o.id == Some(id) {
                o.id = None;
            }
            if matches!(o.leaving, Some((l, _)) if l == id) {
                o.leaving = None;
            }
        }
        if self.auto.as_ref().map_or(false, |t| t.from == Some(id) || t.to == Some(id)) {
            self.auto = None;
        }
        if self.editing == Some(id) {
            self.editing = None;
        }
        self.playlist.retain(|p| p.input != id);
        self.single_inputs.retain(|i| *i != id);
        self.afeeds.remove(&id);
        self.feeds.remove(&id);
        self.feed_seen.remove(&id);
        self.feed_failed.remove(&id);
    }

    fn apply(&mut self, a: Action) {
        match a {
            Action::Preview(id) => self.preview = Some(id),
            Action::Click(id) => {
                let act = self.get(Some(id)).map_or(0, |i| i.click_action);
                match act {
                    1 => self.apply(Action::CutTo(id)),
                    2 => self.apply(Action::Send(id)),
                    n @ 3..=10 => self.toggle_overlay(n as usize - 3, id),
                    _ => self.preview = Some(id),
                }
            }
            Action::Send(id) => {
                if self.auto.is_none() {
                    self.preview = Some(id);
                    let own = self.get(Some(id)).map_or(0, |i| i.go_slot);
                    let slot = if own > 0 { own as usize - 1 } else { self.settings.sendnow_slot };
                    self.start_transition(slot);
                }
            }
            Action::CutTo(id) => {
                if self.auto.is_none() {
                    let old = self.program;
                    self.program = Some(id);
                    if self.preview == Some(id) {
                        self.preview = old;
                    }
                }
            }
            Action::Close(id) => {
                if self.settings.warn_remove_live && self.on_air().contains(&id) {
                    self.confirm = Some(Confirm {
                        text: format!("„{}“ ist gerade auf Sendung. Trotzdem entfernen?", self.name_of(Some(id))),
                        act: ConfirmAct::Remove(id),
                    });
                } else {
                    self.remove_input(id);
                }
            }
            Action::Edit(id) => self.editing = Some(id),
            Action::Overlay(n, id) => self.toggle_overlay(n, id),
            Action::ToggleAudio(id) => {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    if i.audio_auto {
                        i.audio_auto = false;
                        i.audio_on = false;
                    } else {
                        i.audio_on = !i.audio_on;
                    }
                }
            }
        }
    }

    fn toggle_record(&mut self) {
        if self.rec_enc.is_some() || self.rec_enc2.is_some() {
            self.stop_record();
        } else {
            self.start_record();
        }
    }

    fn toggle_stream(&mut self) {
        if self.stream != StreamState::Off {
            self.stop_stream();
        } else {
            self.start_stream();
        }
    }

    fn toggle_single(&mut self) {
        if self.single_rec.is_some() {
            self.stop_single();
        } else if self.single_inputs.is_empty() && !self.settings.mc.outputs.iter().any(|o| *o) {
            self.say("Nichts für die Mehrfach-Aufnahme gewählt.");
            self.show_single = true;
        } else {
            self.start_single();
        }
    }

    fn toggle_fullscreen(&mut self, t: usize) {
        self.fullscreen_on[t] = !self.fullscreen_on[t];
        if self.fullscreen_on[t] && self.settings.fullscreen[t].minimize {
            self.want_minimize = true;
        }
    }

    fn open_settings(&mut self, page: Page) {
        self.draft = Some(self.settings.clone());
        self.page = page;
        self.capture_key = None;
    }

    /// Only when trying things out (own settings folder): opens a window without the mouse.
    fn show_for_test(&mut self, what: &str, n: usize) {
        match what {
            "zu" => {
                self.draft = None;
                self.editing = None;
                self.designing = None;
                self.fx_window = None;
                (self.show_add, self.show_help, self.show_stream, self.show_single, self.show_playlist, self.show_mixes) = Default::default();
                self.tools.show_shortcuts = false;
                self.tools.show_stats = false;
                self.tools.show_diag = false;
                self.service.show_update = false;
                self.service.show_report = false;
                self.tools.show_buses = false;
                self.conv.show_convert = false;
                self.conv.show_tools = false;
                self.data.show = false;
                self.social.show = false;
                self.scopes.show = false;
                self.replays.show = false;
            }
            "seite" => {
                if let Some(p) = Page::ALL.get(n) {
                    self.open_settings(*p);
                }
            }
            "ausgang" => {
                self.open_settings(Page::Ausgaenge);
                if let Some(o) = self.draft.as_mut().and_then(|d| d.outputs.get_mut(n)) {
                    o.open = true;
                }
            }
            "quelle" => {
                self.editing = self.preview;
                self.edit_tab = n;
            }
            "ton" => self.fx_window = Some(FxTarget::Out(0)),
            "effekte" => {
                self.fx_window = Some(FxTarget::Input(n as u32));
                self.fx_tab = 1;
            }
            // the own window of an input's first VST3 effect
            "effekt" => {
                if let Some(h) = self.get(Some(n as u32)).and_then(|i| i.vst.first()).and_then(|v| crate::vst::get(v.uid)) {
                    h.show("Effekt");
                }
            }
            "neu" => self.show_add = true,
            "hilfe" => self.show_help = true,
            "update" => self.open_update(),
            "bericht" => self.open_report(),
            "stream" => self.show_stream = true,
            "mehrfach" => self.show_single = true,
            "ablauf" => self.show_playlist = true,
            "mischungen" => self.show_mixes = true,
            "kurz" => self.tools.show_shortcuts = true,
            "statistik" => self.tools.show_stats = true,
            "diagnose" => self.tools.show_diag = true,
            "busse" => self.tools.show_buses = true,
            "umwandeln" => self.conv.show_convert = true,
            "werkzeuge" => self.conv.show_tools = true,
            "daten" => self.data.show = true,
            "kommentare" => self.social.show = true,
            "messen" => self.scopes.show = true,
            "szenen" => self.replays.show = true,
            "titel" => self.designing = self.preview,
            "kanal" => self.open_overlay_cfg(n),
            _ => {}
        }
    }

    fn run_action(&mut self, a: ShortAction, cmd: &str) {
        match a {
            ShortAction::Command => self.run_commands(cmd),
            a => self.run_short(a),
        }
    }

    /// Is the function of a key on at the moment? 0 = no, 1 = yes, 2 = on air.
    fn action_state(&self, a: ShortAction, cmd: &str) -> u8 {
        let source = |i: Option<&Input>| match i {
            Some(i) if self.on_air().contains(&i.id) => 2,
            Some(i) if self.preview == Some(i.id) => 1,
            _ => 0,
        };
        let live = |on: bool| if on { 2 } else { 0 };
        match a {
            ShortAction::Transition(_) => self.auto.is_some() as u8,
            ShortAction::Ftb => live(self.ftb_on),
            ShortAction::OverlayPreview(n) => live(self.overlays.get(n as usize).is_some_and(|o| o.id.is_some())),
            ShortAction::Record => live(self.recording.is_some()),
            ShortAction::Stream => live(self.stream != StreamState::Off),
            ShortAction::Preview(n) => source(self.inputs.get(n as usize)),
            ShortAction::Script(n) => self.settings.scripts.get(n as usize).is_some_and(|s| self.scripts_running.iter().any(|r| r.name == s.name)) as u8,
            ShortAction::PlayPause => self.get(self.preview).is_some_and(|i| i.kind.is_feed() && !i.paused) as u8,
            ShortAction::Cut | ShortAction::OverlaysOff | ShortAction::Snapshot | ShortAction::Replay => 0,
            ShortAction::Command => {
                // the first command that has a state decides
                for line in cmd.split([';', '\n']) {
                    let w: Vec<String> = line.split_whitespace().map(|w| w.to_lowercase()).collect();
                    let n = |k: usize| w.get(k).and_then(|v| v.parse::<usize>().ok());
                    let nth = |k: usize| n(k).and_then(|n| self.inputs.get(n.wrapping_sub(1)));
                    return match w.first().map(|s| s.as_str()) {
                        Some("sendung" | "vorschau") => source(nth(1)),
                        Some("einblendung") => {
                            let shown = n(1).and_then(|k| self.overlays.get(k.wrapping_sub(1))).and_then(|o| o.id);
                            live(shown.is_some() && nth(2).is_none_or(|i| shown == Some(i.id)))
                        }
                        Some("schwarzblende") => live(self.ftb_on),
                        Some("aufnahme") => live(self.recording.is_some()),
                        Some("stream") => live(self.stream != StreamState::Off),
                        Some("mehrfach") => live(self.single_rec.is_some()),
                        Some("ton") => nth(1).is_some_and(|i| i.audio_on) as u8,
                        Some("vorhören") => nth(1).is_some_and(|i| i.solo) as u8,
                        _ => continue,
                    };
                }
                0
            }
        }
    }

    fn run_short(&mut self, a: ShortAction) {
        match a {
            ShortAction::Transition(n) => self.start_transition(n as usize),
            ShortAction::Cut => self.cut(),
            ShortAction::Ftb => self.ftb_on = !self.ftb_on,
            ShortAction::OverlayPreview(n) => {
                if let Some(id) = self.preview {
                    self.toggle_overlay(n as usize, id);
                }
            }
            ShortAction::OverlaysOff => {
                for n in 0..8 {
                    self.set_overlay(n, None);
                }
            }
            ShortAction::Record => self.toggle_record(),
            ShortAction::Stream => self.toggle_stream(),
            ShortAction::Snapshot => self.want_snapshot = true,
            ShortAction::Replay => self.start_replay(None),
            ShortAction::PlayPause => {
                if let Some(id) = self.preview {
                    self.video_toggle(id);
                }
            }
            ShortAction::Preview(n) => {
                if let Some(i) = self.inputs.get(n as usize) {
                    self.preview = Some(i.id);
                }
            }
            ShortAction::Command => {}
            ShortAction::Script(n) => {
                if let Some(sc) = self.settings.scripts.get(n as usize).cloned() {
                    self.start_script(&sc.name, &sc.text);
                }
            }
        }
    }

    // ---------------------------------------------------------------- Abläufe

    /// Runs one line of an Ablauf; returns how long to wait afterwards.
    fn exec_line(&mut self, line: &str) -> Result<Option<f64>, String> {
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            return Ok(None);
        }
        let low: Vec<String> = flow::words(line).into_iter().map(|w| w.0.to_lowercase()).collect();
        let w: Vec<&str> = low.iter().map(|s| s.as_str()).collect();
        if w.is_empty() {
            return Ok(None);
        }
        let num = |i: usize| -> Result<usize, String> {
            w.get(i).and_then(|s| s.parse::<usize>().ok()).ok_or_else(|| format!("Zahl fehlt in „{line}“"))
        };
        let input_at = |s: &Self, k: usize| s.input_by(w.get(k).copied());
        match w[0] {
            "schnitt" => {
                self.finish_auto(true);
                self.cut();
            }
            "übergang" | "uebergang" => {
                self.finish_auto(true);
                if let Ok(n) = num(1) {
                    self.start_transition(n.clamp(1, 4) - 1);
                } else {
                    // übergang ART [MS]
                    let art = w.get(1).copied().ok_or("Nummer (1–4) oder Art des Übergangs fehlt")?;
                    let kind = TransKind::ALL
                        .into_iter()
                        .find(|k| k.name().to_lowercase() == art)
                        .or_else(|| TransKind::ALL.into_iter().find(|k| k.name().to_lowercase().starts_with(art)))
                        .ok_or_else(|| format!("Übergang „{art}“ gibt es nicht. Möglich: {}", TransKind::ALL.map(|k| k.name()).join(", ")))?;
                    let ms = num(2).unwrap_or(800).clamp(50, 10_000) as u32;
                    self.start_trans(Slot { kind, ms, stinger: 0 });
                }
                return Ok(Some(self.auto.as_ref().map_or(0.0, |a| a.dur)));
            }
            "vorschau" => {
                let step = match w.get(1).copied() {
                    Some("weiter") => 1,
                    Some("zurück" | "zurueck") => -1,
                    _ => 0,
                };
                let id = if step != 0 && !self.inputs.is_empty() {
                    let at = self.preview.and_then(|p| self.inputs.iter().position(|i| i.id == p)).map_or(-1, |p| p as i64);
                    self.inputs[(at + step).rem_euclid(self.inputs.len() as i64) as usize].id
                } else {
                    input_at(self, 1)?
                };
                self.preview = Some(id);
            }
            "sendung" => {
                let id = input_at(self, 1)?;
                self.finish_auto(true);
                self.apply(Action::CutTo(id));
            }
            "warten" => return Ok(Some(num(1)? as f64 / 1000.0)),
            "einblendung" => {
                let n = num(1)?.clamp(1, 8) - 1;
                if w.get(2) == Some(&"aus") {
                    self.set_overlay(n, None);
                } else {
                    let id = input_at(self, 2)?;
                    self.set_overlay(n, Some(id));
                }
            }
            "schwarzblende" => {
                self.ftb_on = match w.get(1).copied() {
                    Some("an") => true,
                    Some("aus") => false,
                    _ => !self.ftb_on,
                }
            }
            "aufnahme" => match w.get(1).copied() {
                Some("an" | "start") if self.rec_enc.is_some() || self.rec_enc2.is_some() => {}
                Some("aus" | "stopp") => self.stop_record(),
                _ => self.toggle_record(),
            },
            "stream" | "livestream" => match w.get(1).copied() {
                Some("an" | "start") if self.stream != StreamState::Off => {}
                Some("aus" | "stopp") => self.stop_stream(),
                _ => self.toggle_stream(),
            },
            "mehrfach" | "mehrfachaufnahme" => self.toggle_single(),
            "daten" | "datenquelle" => {
                let k = num(1)?.max(1) - 1;
                match w.get(2).copied() {
                    Some("zurück" | "zurueck" | "voriger") => self.data_step(k, -1, None),
                    Some("zeile") => self.data_step(k, 0, Some(num(3)?.max(1) - 1)),
                    Some("neu" | "laden") => self.data_reload(k),
                    _ => self.data_step(k, 1, None),
                }
            }
            "ablaufliste" => match w.get(1).copied() {
                Some("weiter" | "nächster" | "naechster") => self.playlist_step(false),
                Some("zurück" | "zurueck" | "voriger") => self.playlist_step(true),
                Some(n) if n.parse::<usize>().is_ok() => {
                    let k = n.parse::<usize>().unwrap().max(1) - 1;
                    self.load_playlist(k);
                    self.toggle_playlist();
                }
                _ => self.toggle_playlist(),
            },
            "momentaufnahme" => self.want_snapshot = true,
            // only when trying things out: picture of the program window
            "_foto" if std::env::var("TAKEDECK_CONFIG_DIR").is_ok() => self.test_photo = true,
            "_zeige" if std::env::var("TAKEDECK_CONFIG_DIR").is_ok() => self.show_for_test(w.get(1).copied().unwrap_or(""), num(2).unwrap_or(0)),
            "_klick" if std::env::var("TAKEDECK_CONFIG_DIR").is_ok() => {
                let p = pos2(num(1).unwrap_or(0) as f32, num(2).unwrap_or(0) as f32);
                self.test_clicks.extend([None, Some((p, true)), Some((p, false))]);
            }
            "wiederholung" => self.replay_cmd(&w[1..])?,
            "mischung" => {
                // mischung N schnitt | blende [ms] | vorschau Q | sendung Q
                let id = input_at(self, 1)?;
                match w.get(2).copied() {
                    Some("schnitt") => self.mix_take(id, 0.0),
                    Some("blende") => self.mix_take(id, num(3).unwrap_or(800) as f32 / 1000.0),
                    Some("vorschau") => {
                        let src = input_at(self, 3)?;
                        self.mix_set(id, Some(src), None);
                    }
                    Some("sendung") => {
                        let src = input_at(self, 3)?;
                        self.mix_set(id, None, Some(src));
                    }
                    _ => return Err(format!("„{line}“: schnitt, blende, vorschau N oder sendung N")),
                }
            }
            "liste" | "name" => {
                let id = input_at(self, 1)?;
                let d = if matches!(w.get(2).copied(), Some("zurück" | "zurueck" | "voriger" | "vorige")) { -1 } else { 1 };
                self.step_list(id, d);
            }
            "kamera" | "ptz" => {
                let id = input_at(self, 1)?;
                let addr = self.get(Some(id)).map(|i| i.ptz.clone()).unwrap_or_default();
                let p = num(3).unwrap_or(1).clamp(1, 16) as u8 - 1;
                match w.get(2).copied().unwrap_or("") {
                    "position" | "preset" => crate::ptz::recall(&addr, p)?,
                    "speichern" => crate::ptz::store(&addr, p)?,
                    "grundstellung" | "home" => crate::ptz::home(&addr)?,
                    other => return Err(format!("Kamera: unbekannt „{other}“ (position N, speichern N, grundstellung)")),
                }
            }
            "video" => {
                let id = input_at(self, 1)?;
                match w.get(2).copied().unwrap_or("") {
                    "play" | "abspielen" | "start" => self.video_play(id),
                    "pause" | "anhalten" | "stopp" => self.video_pause(id),
                    "umschalten" => self.video_toggle(id),
                    "anfang" | "vonvorn" => self.video_seek(id, 0.0),
                    "sprung" => {
                        let s: f64 = w.get(3).and_then(|v| v.replace(',', ".").parse().ok()).ok_or("Sekunden fehlen")?;
                        self.video_seek(id, s);
                    }
                    other => return Err(format!("Video: unbekannt „{other}“ (play, pause, anfang, sprung SEK)")),
                }
            }
            "countdown" => {
                let id = input_at(self, 1)?;
                match w.get(2).copied().unwrap_or("start") {
                    "start" => self.timer(id, 0),
                    "stopp" | "stop" | "pause" => self.timer(id, 1),
                    "zurück" | "zurueck" | "reset" => self.timer(id, 2),
                    other => return Err(format!("Countdown: unbekannt „{other}“ (start, stopp, zurück)")),
                }
            }
            "lautstärke" | "lautstaerke" => {
                let id = input_at(self, 1)?;
                let v = num(2)?.min(100) as f32 / 100.0;
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.volume = v;
                }
            }
            "summe" => self.master_volume = num(1)?.min(100) as f32 / 100.0,
            "ton" => {
                let id = input_at(self, 1)?;
                let on = !matches!(w.get(2).copied(), Some("aus"));
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.audio_auto = matches!(w.get(2).copied(), Some("auto"));
                    i.audio_on = on;
                }
            }
            "text" => {
                let id = input_at(self, 1)?;
                // keep upper/lower case of the original line
                let rest: String = flow::words(line).get(1).map_or("", |x| &line[x.1..]).trim().to_string();
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    match &mut i.kind {
                        SourceKind::Title { text, .. } | SourceKind::Ticker { text, .. } | SourceKind::Countdown { text, .. } => *text = rest,
                        // own titles: "text N Zeile 1 | Zeile 2 | …" fills {1}, {2} …
                        SourceKind::Design { data, .. } => *data = rest.split('|').map(|s| s.trim().to_string()).collect(),
                        _ => return Err("Diese Quelle hat keinen Text".into()),
                    }
                }
            }
            other => return self.exec_more(line, &w).unwrap_or_else(|| Err(format!("unbekannter Befehl „{other}“"))),
        }
        Ok(None)
    }

    // ---------------------------------------------------------------- Automatik-Regeln

    fn fire(&mut self, event: usize, id: u32) {
        let rules = self.settings.activators.clone();
        for a in rules {
            if a.event != event || (settings::event_has_input(event) && a.input != 0 && a.input != id) {
                continue;
            }
            match a.action {
                0 => {
                    if a.target != 0 {
                        self.set_overlay(a.n, Some(a.target));
                    }
                }
                1 => self.set_overlay(a.n, None),
                2 => self.start_record(),
                3 => self.stop_record(),
                4 => {
                    if let Some(sc) = self.settings.scripts.get(a.n).cloned() {
                        self.start_script(&sc.name, &sc.text);
                    }
                }
                5 => {
                    if let Some(i) = self.inputs.iter_mut().find(|i| i.id == a.target) {
                        i.audio_auto = false;
                        i.audio_on = true;
                    }
                }
                6 if self.get(Some(a.target)).is_some() => {
                    self.finish_auto(true);
                    self.preview = Some(a.target);
                    self.start_transition(0);
                }
                7 if self.get(Some(a.target)).is_some() => {
                    self.finish_auto(true);
                    self.apply(Action::CutTo(a.target));
                }
                8 => self.video_play(a.target),
                9 => self.video_pause(a.target),
                10 => {
                    if self.stream == StreamState::Off {
                        self.start_stream();
                    }
                }
                11 => self.stop_stream(),
                12 => self.run_commands(&a.cmd),
                _ => {}
            }
        }
    }

    fn check_events(&mut self) {
        if self.program != self.prev_program {
            let (old, new) = (self.prev_program, self.program);
            self.prev_program = self.program;
            if let Some(o) = old {
                self.fire(1, o);
                let (pause, restart) = self.get(Some(o)).map_or((false, false), |i| (i.auto_pause, i.auto_restart));
                if pause && self.program != Some(o) {
                    self.video_pause(o);
                }
                if restart && self.program != Some(o) {
                    self.video_seek(o, 0.0);
                }
            }
            if let Some(n) = new {
                self.fire(0, n);
                if self.get(Some(n)).is_some_and(|i| i.auto_play) {
                    self.video_play(n);
                }
            }
        }
        if self.preview != self.prev_preview {
            self.prev_preview = self.preview;
            if let Some(n) = self.preview {
                self.fire(2, n);
            }
        }
        let rec = self.recording.is_some();
        if rec && !self.prev_rec {
            self.fire(3, 0);
        }
        if !rec && self.prev_rec {
            self.fire(6, 0);
        }
        self.prev_rec = rec;
        let live = matches!(self.stream, StreamState::Live(_));
        if live && !self.prev_live {
            self.fire(4, 0);
        }
        if !live && self.prev_live {
            self.fire(7, 0);
        }
        self.prev_live = live;
        let now: [Option<u32>; 8] = std::array::from_fn(|k| self.overlays[k].id);
        if now != self.prev_overlays {
            let old = std::mem::replace(&mut self.prev_overlays, now);
            for (o, n) in old.into_iter().zip(now).filter(|(o, n)| o != n) {
                if let Some(o) = o {
                    self.fire(9, o);
                }
                if let Some(n) = n {
                    self.fire(8, n);
                }
            }
        }
        if !self.started {
            self.started = true;
            self.fire(10, 0);
        }
    }

    // ---------------------------------------------------------------- Ablaufliste

    fn play_item(&mut self, idx: usize) {
        if let Some(item) = self.playlist.get(idx) {
            let id = item.input;
            if self.get(Some(id)).is_some() {
                self.finish_auto(true);
                self.preview = Some(id);
                self.start_transition(self.playlist_slot);
            }
            self.play = Some(PlayRun { idx, start: self.now });
        } else {
            self.play = None;
        }
    }

    fn toggle_playlist(&mut self) {
        if self.play.is_some() {
            self.play = None;
        } else if self.playlist.is_empty() {
            self.say("Die Ablaufliste ist leer.");
            self.show_playlist = true;
        } else {
            if self.pl_clear {
                for n in 0..8 {
                    self.set_overlay(n, None);
                }
            }
            let first = if self.pl_from_sel { self.pl_pick.unwrap_or(0).min(self.playlist.len() - 1) } else { 0 };
            self.play_item(first);
        }
    }

    /// One step back or on in the running list (also starts it).
    fn playlist_step(&mut self, back: bool) {
        let len = self.playlist.len();
        if len == 0 {
            return;
        }
        let cur = self.play.as_ref().map(|r| r.idx);
        let next = match (cur, back) {
            (None, _) => self.pl_pick.unwrap_or(0).min(len - 1),
            (Some(i), true) => {
                if i == 0 {
                    if self.playlist_loop { len - 1 } else { 0 }
                } else {
                    i - 1
                }
            }
            (Some(i), false) => {
                if i + 1 >= len {
                    if self.playlist_loop { 0 } else { len - 1 }
                } else {
                    i + 1
                }
            }
        };
        self.play_item(next);
    }

    /// The working list written back into the list of all lists.
    fn all_playlists(&self) -> Vec<NamedList> {
        let mut v = self.playlists.clone();
        let cur = NamedList {
            name: self.playlist_name.clone(),
            items: self.playlist.clone(),
            looping: self.playlist_loop,
            slot: self.playlist_slot,
            from_selected: self.pl_from_sel,
            clear_overlays: self.pl_clear,
            manual: self.pl_manual,
        };
        if self.playlist_sel < v.len() {
            v[self.playlist_sel] = cur;
        } else {
            v.push(cur);
        }
        v
    }

    /// Switch to list `k` (the current one is kept).
    fn load_playlist(&mut self, k: usize) {
        if self.playlist_sel != usize::MAX {
            self.playlists = self.all_playlists();
        }
        if self.playlists.is_empty() {
            self.playlists.push(NamedList::default());
        }
        let k = k.min(self.playlists.len() - 1);
        let l = self.playlists[k].clone();
        self.playlist_sel = k;
        self.playlist_name = l.name;
        self.playlist = l.items;
        self.playlist_loop = l.looping;
        self.playlist_slot = l.slot.min(3);
        self.pl_from_sel = l.from_selected;
        self.pl_clear = l.clear_overlays;
        self.pl_manual = l.manual;
        self.pl_pick = None;
        self.play = None;
    }

    fn step_playlist(&mut self) {
        let Some(run) = &self.play else { return };
        let len = self.playlist.len();
        if len == 0 {
            self.play = None;
            return;
        }
        let idx = run.idx.min(len - 1);
        if !self.pl_manual && self.now - run.start >= self.playlist[idx].secs.max(0.5) as f64 {
            let mut next = idx + 1;
            if next >= len {
                if self.playlist_loop {
                    next = 0;
                } else {
                    self.play = None;
                    return;
                }
            }
            self.play_item(next);
        }
    }

    fn on_air(&self) -> Vec<u32> {
        let mut v = Vec::new();
        if let Some(a) = &self.auto {
            v.extend(a.from);
            v.extend(a.to);
        } else {
            v.extend(self.program);
            if self.tbar > 0.0 {
                v.extend(self.preview);
            }
        }
        for o in &self.overlays {
            v.extend(o.id);
        }
        v
    }

    // ---------------------------------------------------------------- drawing

    fn draw_mix(&self, p: &Painter, rect: Rect, a: Option<u32>, b: Option<u32>, kind: TransKind, x: f32, show_stinger: bool) {
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        let t = self.now;
        let ia = self.get(a);
        let ib = self.get(b);
        let draw = |p: &Painter, r: Rect, i: Option<&Input>, al: f32| {
            if let Some(i) = i {
                draw_input(p, r, i, al, t, &self.inputs);
            }
        };
        let x = x.clamp(0.0, 1.0);
        let (w, h) = (rect.width(), rect.height());
        match kind {
            TransKind::Fade => {
                draw(&p, rect, ia, 1.0);
                draw(&p, rect, ib, x);
            }
            TransKind::Wipe => {
                draw(&p, rect, ia, 1.0);
                let r = Rect::from_min_max(rect.min, pos2(rect.left() + w * x, rect.bottom()));
                let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                pb.rect_filled(r, 0.0, Color32::BLACK);
                draw(&pb, rect, ib, 1.0);
                p.line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.bottom())], Stroke::new(2.0_f32, Color32::from_white_alpha(140)));
            }
            TransKind::Slide => {
                let ra = rect.translate(vec2(-w * x, 0.0));
                let rb = rect.translate(vec2(w * (1.0 - x), 0.0));
                p.rect_filled(rb, 0.0, Color32::BLACK);
                draw(&p, ra, ia, 1.0);
                draw(&p, rb, ib, 1.0);
            }
            TransKind::Zoom => {
                draw(&p, rect, ia, 1.0 - x * 0.3);
                let r = Rect::from_center_size(rect.center(), vec2(w, h) * x.max(0.001));
                draw(&p, r, ib, x.sqrt());
            }
            TransKind::Doors => {
                draw(&p, rect, ia, 1.0);
                let r = Rect::from_center_size(rect.center(), vec2(w * x, h));
                let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                pb.rect_filled(r, 0.0, Color32::BLACK);
                draw(&pb, rect, ib, 1.0);
            }
            TransKind::Stinger => {
                // under the video the picture switches at the set moment
                let k = self.auto.as_ref().map_or(0, |a| a.stinger);
                let cut_ms = self.settings.stingers.get(k).map_or(500, |s| s.cut_ms);
                let cut = (cut_ms as f32 / 1000.0 / self.auto.as_ref().map_or(1.0, |a| a.dur as f32)).clamp(0.0, 1.0);
                if x < cut {
                    draw(&p, rect, ia, 1.0);
                } else {
                    draw(&p, rect, ib, 1.0);
                }
                if show_stinger {
                    if let Some(t) = self.stingers.get(k).and_then(|s| s.as_ref()).and_then(|s| s.tex.as_ref()) {
                        p.image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                }
            }
            TransKind::Box => {
                draw(&p, rect, ia, 1.0);
                let r = Rect::from_center_size(rect.center(), vec2(w * x, h * x));
                let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                pb.rect_filled(r, 0.0, Color32::BLACK);
                draw(&pb, rect, ib, 1.0);
                p.rect_stroke(r, 0.0, Stroke::new(2.0_f32, Color32::from_white_alpha(160)), egui::StrokeKind::Outside);
            }
            TransKind::Dip => {
                // first down to black, then up into the new picture
                if x < 0.5 {
                    draw(&p, rect, ia, 1.0);
                    p.rect_filled(rect, 0.0, Color32::BLACK.gamma_multiply(x * 2.0));
                } else {
                    p.rect_filled(rect, 0.0, Color32::BLACK);
                    draw(&p, rect, ib, (x - 0.5) * 2.0);
                }
            }
            TransKind::WipeDown => {
                draw(&p, rect, ia, 1.0);
                let r = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + h * x));
                let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                pb.rect_filled(r, 0.0, Color32::BLACK);
                draw(&pb, rect, ib, 1.0);
                p.line_segment([pos2(rect.left(), r.bottom()), pos2(rect.right(), r.bottom())], Stroke::new(2.0_f32, Color32::from_white_alpha(140)));
            }
            TransKind::WipeLeft | TransKind::WipeUp => {
                draw(&p, rect, ia, 1.0);
                let r = if kind == TransKind::WipeLeft {
                    Rect::from_min_max(pos2(rect.right() - w * x, rect.top()), rect.max)
                } else {
                    Rect::from_min_max(pos2(rect.left(), rect.bottom() - h * x), rect.max)
                };
                let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                pb.rect_filled(r, 0.0, Color32::BLACK);
                draw(&pb, rect, ib, 1.0);
                let edge = if kind == TransKind::WipeLeft { [r.left_top(), r.left_bottom()] } else { [r.left_top(), r.right_top()] };
                p.line_segment(edge, Stroke::new(2.0_f32, Color32::from_white_alpha(140)));
            }
            TransKind::WipeSlant | TransKind::Circle => {
                draw(&p, rect, ia, 1.0);
                let outline = if kind == TransKind::Circle {
                    warp::circle(rect.center(), (w * w + h * h).sqrt() / 2.0 * x.max(0.001))
                } else {
                    let e = rect.left() - h * 0.5 + (w + h * 0.5) * x;
                    vec![pos2(rect.left() - h, rect.top()), pos2(e + h * 0.5, rect.top()), pos2(e, rect.bottom()), pos2(rect.left() - h, rect.bottom())]
                };
                let start = warp::mark(&p);
                p.rect_filled(rect, 0.0, Color32::BLACK);
                draw(&p, rect, ib, 1.0);
                warp::warp(&p, start, Some(&outline), 0.0, p.clip_rect(), &|q| q);
            }
            TransKind::SlideRight | TransKind::SlideDown => {
                let (ra, rb) = if kind == TransKind::SlideRight {
                    (rect.translate(vec2(w * x, 0.0)), rect.translate(vec2(-w * (1.0 - x), 0.0)))
                } else {
                    (rect.translate(vec2(0.0, h * x)), rect.translate(vec2(0.0, -h * (1.0 - x))))
                };
                p.rect_filled(rb, 0.0, Color32::BLACK);
                draw(&p, ra, ia, 1.0);
                draw(&p, rb, ib, 1.0);
            }
            TransKind::Cover => {
                draw(&p, rect, ia, 1.0);
                let rb = rect.translate(vec2(w * (1.0 - x), 0.0));
                p.rect_filled(rb, 0.0, Color32::BLACK);
                draw(&p, rb, ib, 1.0);
            }
            TransKind::Fly | TransKind::FlyTurn => {
                draw(&p, rect, ia, 1.0);
                if x > 0.001 {
                    // comes small from the upper right corner and settles over the old picture
                    let c = rect.center() + vec2(w * 0.55, -h * 0.55) * (1.0 - x);
                    let r = Rect::from_center_size(c, vec2(w, h) * x);
                    let start = warp::mark(&p);
                    p.rect_filled(r, 0.0, Color32::BLACK);
                    draw(&p.with_clip_rect(r), r, ib, 1.0);
                    if kind == TransKind::FlyTurn {
                        let (sn, cs) = ((1.0 - x) * -std::f32::consts::TAU).sin_cos();
                        warp::warp(&p, start, None, 0.0, p.clip_rect(), &|q| {
                            let d = q - c;
                            c + vec2(d.x * cs - d.y * sn, d.x * sn + d.y * cs)
                        });
                    }
                }
            }
            TransKind::CrossZoom => {
                // into the old picture, out of the new one
                let k = (x - 0.5) * 2.0;
                let grow = |z: f32| Rect::from_center_size(rect.center(), vec2(w, h) * z);
                draw(&p, grow(1.0 + x * 2.5), ia, 1.0);
                draw(&p, grow(3.5 - x * 2.5), ib, ((k + 0.4) / 0.8).clamp(0.0, 1.0));
            }
            TransKind::Cube | TransKind::CubeBack | TransKind::CubeZoom => {
                p.rect_filled(rect, 0.0, Color32::BLACK);
                let back = kind == TransKind::CubeBack;
                let size = if kind == TransKind::CubeZoom { 1.0 - 0.45 * (x * std::f32::consts::PI).sin() } else { 1.0 };
                let dir = if back { -1.0 } else { 1.0 };
                let mut sides = [(ia, x * dir), (ib, (x - 1.0) * dir)];
                // the side turned further away first
                if x < 0.5 {
                    sides.swap(0, 1);
                }
                for (i, turn) in sides {
                    if turn.abs() > 0.97 {
                        continue;
                    }
                    let start = warp::mark(&p);
                    p.rect_filled(rect, 0.0, Color32::BLACK);
                    draw(&p, rect, i, 1.0);
                    p.rect_filled(rect, 0.0, Color32::BLACK.gamma_multiply(turn.abs() * 0.55));
                    warp::warp(&p, start, Some(&warp::corners(rect)), w / 16.0, p.clip_rect(), &warp::cube_side(rect, turn, size));
                }
            }
            TransKind::Blinds => {
                draw(&p, rect, ia, 1.0);
                for k in 0..10 {
                    let top = rect.top() + h * k as f32 / 10.0;
                    let r = Rect::from_min_size(pos2(rect.left(), top), vec2(w, h / 10.0 * x));
                    let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                    pb.rect_filled(r, 0.0, Color32::BLACK);
                    draw(&pb, rect, ib, 1.0);
                }
            }
            TransKind::Merge => self.draw_merge(&p, rect, a, b, x),
            TransKind::SlideUp => {
                let ra = rect.translate(vec2(0.0, -h * x));
                let rb = rect.translate(vec2(0.0, h * (1.0 - x)));
                p.rect_filled(rb, 0.0, Color32::BLACK);
                draw(&p, ra, ia, 1.0);
                draw(&p, rb, ib, 1.0);
            }
        }
    }

    /// Sources seen in both pictures wander from their old place to the new one.
    fn draw_merge(&self, p: &Painter, rect: Rect, a: Option<u32>, b: Option<u32>, x: f32) {
        let full = [0.0, 0.0, 1.0, 1.0];
        // which sources a picture is made of, from back to front
        let parts = |id: Option<u32>| -> Vec<(u32, [f32; 4])> {
            let Some(i) = self.get(id) else { return Vec::new() };
            let mut v = match &i.kind {
                SourceKind::Combo { layers } => layers.iter().map(|l| (l.input, [l.x, l.y, l.w, l.h])).collect(),
                _ => vec![(i.id, full)],
            };
            v.extend(i.layers.iter().map(|l| (l.input, [l.x, l.y, l.w, l.h])));
            v
        };
        let (pa, pb) = (parts(a), parts(b));
        if !pa.iter().any(|(i, _)| pb.iter().any(|(k, _)| k == i)) {
            // nothing in common: an ordinary fade
            return self.draw_mix(p, rect, a, b, TransKind::Fade, x, false);
        }
        let own = |id: u32, box_: [f32; 4], al: f32| {
            let Some(i) = self.get(Some(id)) else { return };
            let r = Rect::from_min_size(rect.min + vec2(box_[0] * rect.width(), box_[1] * rect.height()), vec2(box_[2] * rect.width(), box_[3] * rect.height()));
            // the main source with further sources on top: those are drawn on their own here
            if i.layers.is_empty() || !(Some(id) == a || Some(id) == b) {
                draw_input(p, r, i, al, self.now, &self.inputs);
            } else {
                let mut plain = i.clone();
                plain.layers.clear();
                draw_input(p, r, &plain, al, self.now, &self.inputs);
            }
        };
        let mut rest = pb.clone();
        let mut list: Vec<(u32, [f32; 4], f32)> = Vec::new();
        for (id, f) in &pa {
            match rest.iter().position(|(k, _)| k == id) {
                Some(k) => {
                    let to = rest[k].1;
                    list.push((*id, std::array::from_fn(|n| f[n] + (to[n] - f[n]) * x), 1.0));
                    rest[k].0 = u32::MAX;
                }
                None => list.push((*id, *f, 1.0 - x)),
            }
        }
        list.extend(rest.iter().filter(|r| r.0 != u32::MAX).map(|r| (r.0, r.1, x)));
        // the larger ones lie behind
        list.sort_by(|l, r| (r.1[2] * r.1[3]).total_cmp(&(l.1[2] * l.1[3])));
        for (id, f, al) in list {
            own(id, f, al);
        }
    }

    /// The finished broadcast picture: main source / transition, overlays, fade to black.
    /// `overlays`: which overlay channels are drawn (bit 0 = 1 … bit 3 = 4).
    /// The broadcast picture. `overlays`: bits 0-7 = overlay channels, bits 8-15 = stinger videos shown.
    fn draw_program(&self, p: &Painter, rect: Rect, overlays: u16) {
        self.draw_program_ex(p, rect, overlays, false);
    }

    /// Like `draw_program`; `see_through` leaves out the black background (for outputs with transparency).
    fn draw_program_ex(&self, p: &Painter, rect: Rect, overlays: u16, see_through: bool) {
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        if !see_through {
            p.rect_filled(rect, 0.0, Color32::BLACK);
        }
        if let Some(a) = &self.auto {
            let x = ((self.now - a.start) / a.dur) as f32;
            let show = overlays & (1 << (8 + a.stinger.min(7))) != 0;
            self.draw_mix(&p, rect, a.from, a.to, a.kind, ease(x), show);
        } else if self.tbar > 0.0 {
            self.draw_mix(&p, rect, self.program, self.preview, self.slots[0].kind, self.tbar, true);
        } else if let Some(i) = self.get(self.program) {
            draw_input(&p, rect, i, 1.0, self.now, &self.inputs);
        }
        if overlays & 0xFF != 0 {
            self.draw_overlays(&p, rect, overlays);
        }
        if self.ftb > 0.0 {
            p.rect_filled(rect, 0.0, Color32::BLACK.gamma_multiply(self.ftb));
        }
    }

    /// Multiview `k` (0/1) with its chosen layout and field contents.
    fn draw_multiview_n(&self, p: &Painter, area: Rect, k: usize) {
        let cfg = &self.settings.multiviews[k.min(1)];
        let tiles = settings::mv_tiles(cfg.layout, area.shrink(6.0), self.settings.aspect());
        if tiles.is_empty() {
            self.draw_multiview(p, area);
            return;
        }
        p.rect_filled(area, 0.0, Color32::from_rgb(12, 12, 14));
        let on_air = self.on_air();
        let label = |r: Rect, text: &str, col: Color32| {
            let bh = (r.height() * 0.12).clamp(12.0, 24.0);
            let band = Rect::from_min_max(pos2(r.left(), r.bottom() - bh), r.max);
            p.rect_filled(band, 0.0, Color32::from_black_alpha(170));
            p.with_clip_rect(band).text(band.left_center() + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, text, FontId::proportional(bh * 0.62), Color32::WHITE);
            p.rect_stroke(r, 0.0, Stroke::new(3.0_f32, col), egui::StrokeKind::Inside);
        };
        for (r, what) in tiles {
            match what {
                -1 => {
                    self.draw_preview_pic(&p.with_clip_rect(r), r);
                    label(r, &format!("Vorschau · {}", self.get(self.preview).map_or("—", |i| i.name.as_str())), self.settings.preview_col());
                }
                -2 => {
                    self.draw_program(&p.with_clip_rect(r), r, 0xFFFF);
                    label(r, &format!("Sendung · {}", self.get(self.program).map_or("—", |i| i.name.as_str())), self.settings.output_col());
                }
                n => {
                    let n = n as usize;
                    let chosen = cfg.slots.get(n).copied().filter(|id| *id != 0);
                    let inp = match chosen {
                        Some(id) => self.get(Some(id)),
                        None => self.inputs.get(n),
                    };
                    let pc = p.with_clip_rect(r);
                    pc.rect_filled(r, 0.0, Color32::BLACK);
                    let Some(inp) = inp else {
                        p.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::from_gray(40)), egui::StrokeKind::Inside);
                        continue;
                    };
                    if inp.see_through() {
                        checker(&pc, r);
                    }
                    draw_input(&pc, r, inp, 1.0, self.now, &self.inputs);
                    let col = if on_air.contains(&inp.id) {
                        self.settings.output_col()
                    } else if self.preview == Some(inp.id) {
                        self.settings.preview_col()
                    } else {
                        Color32::from_gray(60)
                    };
                    let num = self.inputs.iter().position(|i| i.id == inp.id).map_or(0, |k| k + 1);
                    label(r, &format!("{num}  {}", inp.name), col);
                }
            }
        }
    }

    /// Everything at a glance: preview, broadcast and all sources with their state.
    fn draw_multiview(&self, p: &Painter, area: Rect) {
        let ar = self.settings.aspect();
        p.rect_filled(area, 0.0, Color32::from_rgb(12, 12, 14));
        let gap = 6.0;
        let top_h = (area.height() * 0.55).min((area.width() / 2.0 - gap * 1.5) / ar);
        let half = vec2(top_h * ar, top_h);
        let left = Rect::from_min_size(pos2(area.center().x - gap * 0.5 - half.x, area.top() + gap), half);
        let right = Rect::from_min_size(pos2(area.center().x + gap * 0.5, area.top() + gap), half);
        let label = |r: Rect, text: &str, col: Color32| {
            let band = Rect::from_min_max(pos2(r.left(), r.bottom() - 22.0), r.max);
            p.rect_filled(band, 0.0, Color32::from_black_alpha(170));
            p.text(band.left_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, text, FontId::proportional(14.0), Color32::WHITE);
            p.rect_stroke(r, 0.0, Stroke::new(3.0_f32, col), egui::StrokeKind::Inside);
        };
        self.draw_preview_pic(&p.with_clip_rect(left), left);
        label(left, &format!("Vorschau · {}", self.get(self.preview).map_or("—", |i| i.name.as_str())), self.settings.preview_col());
        self.draw_program(&p.with_clip_rect(right), right, 0xFFFF);
        label(right, &format!("Sendung · {}", self.get(self.program).map_or("—", |i| i.name.as_str())), self.settings.output_col());
        let n = self.inputs.len().max(1);
        let cols = if n <= 4 { 4 } else if n <= 10 { 5 } else { 6 };
        let rows = n.div_ceil(cols);
        let gy = left.bottom() + gap;
        let cell_w = (area.width() - gap * (cols as f32 + 1.0)) / cols as f32;
        let cell_h = ((area.bottom() - gy - gap * rows as f32) / rows as f32).min(cell_w / ar);
        let cell_w = cell_h * ar;
        let x0 = area.center().x - (cols as f32 * cell_w + (cols as f32 - 1.0) * gap) / 2.0;
        let on_air = self.on_air();
        for (k, inp) in self.inputs.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x0 + (k % cols) as f32 * (cell_w + gap), gy + (k / cols) as f32 * (cell_h + gap)), vec2(cell_w, cell_h));
            let pc = p.with_clip_rect(r);
            pc.rect_filled(r, 0.0, Color32::BLACK);
            if inp.see_through() {
                checker(&pc, r);
            }
            draw_input(&pc, r, inp, 1.0, self.now, &self.inputs);
            let col = if on_air.contains(&inp.id) {
                self.settings.output_col()
            } else if self.preview == Some(inp.id) {
                self.settings.preview_col()
            } else {
                Color32::from_gray(60)
            };
            label(r, &format!("{}  {}", k + 1, inp.name), col);
        }
    }

    fn draw_preview_pic(&self, p: &Painter, rect: Rect) {
        p.rect_filled(rect, 0.0, Color32::BLACK);
        if let Some(i) = self.get(self.preview) {
            if i.see_through() {
                checker(p, rect);
            }
            draw_input(p, rect, i, 1.0, self.now, &self.inputs);
        }
    }

    // ---------------------------------------------------------------- files

    fn project(&self) -> Project {
        Project {
            inputs: self.inputs.clone(),
            program: self.program,
            preview: self.preview,
            slots: self.slots,
            next_id: self.next_id,
            master_volume: self.master_volume,
            playlist: self.playlist.clone(),
            playlist_loop: self.playlist_loop,
            playlist_slot: self.playlist_slot,
            single_inputs: self.single_inputs.clone(),
            audio_outs: self.audio_outs.clone(),
            playlists: self.all_playlists(),
            playlist_sel: self.playlist_sel,
            data_sources: self.data_sources.clone(),
            replay_cams: self.replay_cams.clone(),
        }
    }

    fn save_project(&mut self, hit: bool) {
        let Some(path) = crate::files::save("projekt_sichern", hit, "Projekt speichern", ("TakeDeck-Projekt", &["takedeck"]), "Projekt.takedeck")
        else {
            return;
        };
        let res = serde_json::to_string_pretty(&self.project())
            .map_err(|e| e.to_string())
            .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()));
        self.say(match res {
            Ok(_) => format!("Projekt gespeichert: {}", path.display()),
            Err(e) => format!("Speichern fehlgeschlagen: {e}"),
        });
    }

    fn load_project_from(&mut self, path: &std::path::Path) {
        let res: Result<Project, String> = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()));
        match res {
            Ok(p) => {
                self.afeeds.clear();
                self.feeds.clear();
                self.feed_seen.clear();
                self.feed_failed.clear();
                self.inputs = p.inputs;
                self.replay_cams = p.replay_cams;
                self.replay_cam = 0;
                self.program = p.program;
                self.preview = p.preview;
                self.slots = p.slots;
                self.next_id = p.next_id.max(self.inputs.iter().map(|i| i.id + 1).max().unwrap_or(1));
                self.master_volume = if p.master_volume > 0.0 { p.master_volume } else { 0.8 };
                self.playlists = if p.playlists.is_empty() {
                    vec![NamedList { items: p.playlist, looping: p.playlist_loop, slot: p.playlist_slot.min(3), ..NamedList::default() }]
                } else {
                    p.playlists
                };
                self.playlist_sel = usize::MAX;
                self.load_playlist(p.playlist_sel);
                self.single_inputs = p.single_inputs;
                self.audio_outs = p.audio_outs;
                self.audio_outs.complete();
                self.data_sources = p.data_sources;
                self.data = datawin::DataState::default();
                self.overlays = [Overlay::default(); 8];
                self.auto = None;
                self.play = None;
                self.tbar = 0.0;
                let imgs: Vec<(u32, String)> = self
                    .inputs
                    .iter()
                    .filter_map(|i| match &i.kind {
                        SourceKind::Image { path } => Some((i.id, path.clone())),
                        _ => None,
                    })
                    .collect();
                for (id, p) in imgs {
                    self.load_image(id, p);
                }
                self.say("Projekt geöffnet");
            }
            Err(e) => self.say(format!("Öffnen fehlgeschlagen: {e}")),
        }
    }

    fn open_project(&mut self, hit: bool) {
        if let Some(path) = crate::files::file("projekt_oeffnen", hit, "Projekt öffnen", ("TakeDeck-Projekt", &["takedeck"]))
        {
            self.load_project_from(&path);
        }
    }

    fn autosave(&mut self) {
        if !self.settings.autosave || self.screenshot.is_some() {
            return;
        }
        if self.now - self.last_autosave < self.settings.autosave_min.max(1) as f64 * 60.0 {
            return;
        }
        let _ = self.save_backup();
    }

    /// Writes the safety copy of the project now.
    fn save_backup(&mut self) -> Result<(), String> {
        self.last_autosave = self.now;
        let dir = settings::config_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let s = serde_json::to_string(&self.project()).map_err(|e| e.to_string())?;
        // first beside, then swapped: a crash in between leaves the old copy
        let new = dir.join("autosave.neu");
        std::fs::write(&new, s).and_then(|_| std::fs::rename(&new, dir.join("autosave.takedeck"))).map_err(|e| e.to_string())
    }

    // ---------------------------------------------------------------- per frame

    fn tick(&mut self, ctx: &egui::Context) {
        let dt = ctx.input(|i| i.unstable_dt).clamp(0.0005, 0.25);
        self.dt = self.dt * 0.95 + dt * 0.05;

        self.finish_auto(false);
        let target = if self.ftb_on { 1.0 } else { 0.0 };
        let step = dt / 0.6;
        self.ftb = if self.ftb < target { (self.ftb + step).min(target) } else { (self.ftb - step).max(target) };

        media::HW_DECODE.store(self.settings.hw_decoder, Ordering::Relaxed);
        self.sync_feeds(ctx);
        self.sync_stinger(ctx);
        self.tick_overlays(ctx);
        self.sync_webpages();
        self.sync_midi();
        self.sync_vst();
        self.sync_delays(ctx);
        self.sync_net_inputs(ctx);
        self.sync_guests(ctx);
        self.sync_ndi();
        let now = self.now;
        self.relays_closing.retain(|(t, _)| now - *t < 30.0);
        self.poll_slide_jobs();
        if !self.still() {
            self.poll_slides();
        }
        self.poll_text_files();
        self.sync_web();
        self.sync_outputs();
        self.sync_vcam();
        self.poll_encoders();
        if let StreamState::Connecting(s) = self.stream {
            if self.now - s > 20.0 {
                self.stop_stream();
                self.say("Livestream: keine Verbindung zum Ziel (nach 20 s abgebrochen).");
            }
        }

        while let Ok((id, res)) = self.img_rx.try_recv() {
            if let Some(inp) = self.inputs.iter_mut().find(|i| i.id == id) {
                inp.loading = false;
                match res {
                    Ok(img) => {
                        inp.load_error = None;
                        match &mut inp.texture {
                            Some(t) => media::show_on(t, img),
                            None => inp.texture = Some(ctx.load_texture(format!("img{id}"), img, media::TEX)),
                        }
                    }
                    Err(e) => inp.load_error = Some(e),
                }
            }
        }

        self.poll_choices();
        self.save_project(false);
        self.open_project(false);
        self.step_script();
        self.step_moves();
        self.step_playlist();
        self.count_stats();
        self.tick_data();
        self.tick_social();
        self.check_events();
        self.autosave();

        // real sound: tell the mixing thread what to mix, read back the levels
        let on_air = self.on_air();
        let mut strips = Vec::new();
        for inp in &self.inputs {
            if !inp.kind.has_audio() {
                continue;
            }
            let src = match &inp.kind {
                SourceKind::Bars => Some(audio::StripSrc::Tone),
                k if k.is_feed() || matches!(k, SourceKind::Replay { .. }) => self.feeds.get(&inp.id).and_then(|f| f.sound()),
                SourceKind::Net { .. } => self.net_recvs.get(&inp.id).map(|r| audio::StripSrc::Buf(r.1.audio.clone())),
                SourceKind::AudioIn { .. } => self
                    .afeeds
                    .get(&inp.id)
                    .map(|a| audio::StripSrc::Buf(a.buf.clone()))
                    .or_else(|| self.loopbacks.get(&inp.id).map(|l| audio::StripSrc::Buf(l.buf.clone())))
                    .or_else(|| self.asio_in.get(&inp.id).map(|a| audio::StripSrc::Buf(a.1.clone()))),
                SourceKind::Web { .. } => self.web_pages.get(&inp.id).map(|w| audio::StripSrc::Buf(w.2.clone())),
                SourceKind::Guest { slot } => Some(audio::StripSrc::Buf(self.guest_shared.slots[((*slot).clamp(1, 4) - 1) as usize].audio.clone())),
                _ => None,
            };
            if let Some(src) = src {
                let on_master = if inp.audio_auto { on_air.contains(&inp.id) } else { inp.audio_on };
                let buses = inp.bus_bits();
                strips.push(audio::Strip {
                    id: inp.id,
                    src,
                    volume: inp.volume,
                    on_master,
                    buses,
                    solo: inp.solo,
                    delay_ms: inp.delay_ms,
                    pan: inp.pan,
                    channels: inp.channels,
                    fx: inp.fx_cfg().to_fx(),
                });
            }
        }
        let master_gain = if self.master_muted { 0.0 } else { self.master_volume * (1.0 - self.ftb) };
        let monitor = if self.settings.monitor_on { self.settings.monitor_volume } else { 0.0 };
        let bus_out: [bool; audio::N_BUS] = std::array::from_fn(|k| self.settings.bus_devices.get(k).is_some_and(|d| !d.is_empty()));
        let ao = &self.audio_outs;
        let bus_gain: [f32; audio::N_BUS] = std::array::from_fn(|k| if ao.bus_muted.get(k).copied().unwrap_or(false) { 0.0 } else { ao.bus_volume.get(k).copied().unwrap_or(1.0) });
        self.audio.set(audio::Params {
            strips,
            master: master_gain,
            monitor,
            bus_out,
            out_fx: std::array::from_fn(|k| ao.fx.get(k).map(|f| f.to_fx()).unwrap_or_default()),
            bus_gain,
            monitor_post: self.settings.headphones_post,
        });
        if !self.still() {
            let dev = self.settings.monitor_device.clone();
            self.audio.set_monitor_device(&dev);
            for k in 0..audio::N_BUS {
                let d = self.settings.bus_devices.get(k).cloned().unwrap_or_default();
                self.audio.set_bus_device(k, &d);
            }
        }
        let lv = self.audio.take_levels();
        let fall = self.settings.meter_falloff.max(0.1);
        for inp in &mut self.inputs {
            let raw = meter_pos(lv.inputs.get(&inp.id).copied().unwrap_or(0.0));
            inp.level = if raw > inp.level { raw } else { (inp.level - dt * fall).max(raw) };
        }
        let master = meter_pos(lv.master);
        self.master_level = if master > self.master_level { master } else { (self.master_level - dt * fall).max(master) };
        for k in 0..audio::N_BUS {
            let b = meter_pos(lv.buses[k]);
            self.bus_levels[k] = if b > self.bus_levels[k] { b } else { (self.bus_levels[k] - dt * fall).max(b) };
        }

        if let Some(rx) = &self.saving {
            if let Ok(res) = rx.try_recv() {
                self.saving = None;
                self.say(match res {
                    Ok(p) => format!("Gespeichert: {}", p.display()),
                    Err(e) => format!("Fehler: {e}"),
                });
            }
        }
        if let Some(at) = self.snapshot_wait {
            if self.now - at > 3.0 {
                self.snapshot_wait = None;
                self.snap_key = None;
                self.say("Momentaufnahme fehlgeschlagen: Es kam kein Bild von der Grafikkarte. Bitte noch einmal versuchen.");
            }
        }

        // keyboard
        let blocked = self.draft.is_some() || self.confirm.is_some() || ctx.wants_keyboard_input();
        if !blocked {
            let keys: Vec<String> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } => Some(flow::key_name(*key, *physical_key, *modifiers)),
                        _ => None,
                    })
                    .collect()
            });
            for k in keys {
                let acts: Vec<settings::Shortcut> = self.settings.shortcuts.iter().filter(|s| s.key == k).cloned().collect();
                if acts.is_empty() && k == format!("Strg+{}", Key::Comma.name()) {
                    self.open_settings(self.page);
                }
                for a in acts {
                    self.run_action(a.action, &a.cmd);
                }
            }
        }

        // closing while live
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            let live = self.recording.is_some() || self.stream != StreamState::Off || self.single_rec.is_some();
            if self.settings.warn_close_recording && live {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm = Some(Confirm {
                    text: "Aufnahme oder Livestream laufen noch. Wirklich beenden?".into(),
                    act: ConfirmAct::Quit,
                });
            }
        }
    }

    fn handle_screenshots(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.raw.events.clone());
        for ev in events {
            if let egui::Event::Screenshot { image, .. } = ev {
                if self.screenshot.is_none() {
                    let _ = save_color_image(&image, None, None, &settings::config_dir().join("_foto.png"));
                    continue;
                }
                let empty = image.size[0] == 0 || image.size[1] == 0;
                if empty && self.screenshot.is_some() && self.shot_requested {
                    self.shot_requested = false; // window was hidden: try again
                } else if empty {
                } else if let Some(path) = self.screenshot.clone().filter(|_| self.shot_requested) {
                    let _ = save_color_image(&image, None, None, &path);
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// Momentaufnahme: the broadcast picture in full output size as a PNG.
    fn sync_snapshot(&mut self) {
        if std::mem::take(&mut self.want_snapshot) && self.snap_key.is_none() && self.saving.is_none() {
            let mut key = self.pgm_key();
            if !self.settings.snapshot_full_size && key.1 > 1280 {
                key.2 = (key.2 * 1280 / key.1) / 2 * 2;
                key.1 = 1280;
            }
            self.snap_key = Some(key);
            self.snapshot_wait = Some(self.now);
        }
        let Some(key) = self.snap_key else { return };
        // a recording may use the same picture: take the first one that is there
        let Some(px) = self.off_jobs.get(&key).and_then(|s| s.lock().unwrap().clone()) else { return };
        self.snap_key = None;
        self.snapshot_wait = None;
        let (tx, rx) = channel();
        self.saving = Some(rx);
        let dir = if self.settings.rec_folder.is_empty() { pictures_dir().join("TakeDeck") } else { PathBuf::from(&self.settings.rec_folder) };
        std::thread::spawn(move || {
            let file = dir.join(format!("Momentaufnahme_{}.png", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S-%3f")));
            let res = std::fs::create_dir_all(&dir)
                .map_err(|e| e.to_string())
                .and_then(|_| image::save_buffer(&file, &px, key.1, key.2, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string()))
                .map(|_| file);
            let _ = tx.send(res);
        });
    }
}

impl Drop for MixerApp {
    /// On closing: let running recordings finish their files.
    fn drop(&mut self) {
        let mut all: Vec<&Encoder> = Vec::new();
        all.extend(self.rec_enc.iter());
        all.extend(self.rec_enc2.iter());
        all.extend(self.stream_encs.iter());
        all.extend(self.replays.encoders());
        all.extend(self.mc_tracks.iter().filter_map(|t| t.enc.as_ref()));
        all.extend(self.finishing.iter().map(|(_, e)| e));
        all.extend(self.net_outs.iter().flatten().filter_map(|o| o.enc.as_ref()));
        for e in &all {
            e.stop();
        }
        for e in &all {
            e.finish_blocking(5.0);
        }
        self.afeeds.clear();
        self.feeds.clear();
    }
}

impl eframe::App for MixerApp {
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(Some((pos, pressed))) = self.test_clicks.pop_front() {
            raw.events.push(egui::Event::PointerMoved(pos));
            raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.keep_pace();
        self.tick(ctx);
        self.handle_screenshots(ctx);

        egui::TopBottomPanel::top("menu")
            .frame(Frame::new().fill(panel()).inner_margin(Margin::symmetric(10, 5)))
            .show(ctx, |ui| self.ui_menu(ui));

        egui::TopBottomPanel::bottom("status")
            .exact_height(50.0)
            .frame(Frame::new().fill(panel()).inner_margin(Margin::symmetric(10, 7)))
            .show(ctx, |ui| self.ui_status(ui));

        let mut actions = Vec::new();
        egui::TopBottomPanel::bottom("bottom")
            .resizable(true)
            .default_height(340.0)
            .height_range(200.0..=600.0)
            .frame(Frame::new().fill(bg()).inner_margin(Margin::same(8)))
            .show(ctx, |ui| {
                egui::SidePanel::right("mixer")
                    .resizable(true)
                    .default_width(330.0)
                    .width_range(200.0..=700.0)
                    .frame(Frame::new().fill(panel()).corner_radius(12).inner_margin(Margin::same(10)))
                    .show_inside(ui, |ui| self.ui_mixer(ui));
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(bg()).inner_margin(Margin { right: 8, ..Default::default() }))
                    .show_inside(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Quellen").strong().size(15.0).color(Color32::from_gray(220)));
                            ui.label(
                                RichText::new("Klick = Vorschau · Doppelklick = senden · E1–E4 = Einblendung")
                                    .small()
                                    .color(Color32::from_gray(140)),
                            );
                        });
                        ui.add_space(2.0);
                        self.ui_inputs(ui, &mut actions);
                    });
            });

        egui::CentralPanel::default()
            .frame(Frame::new().fill(bg()).inner_margin(Margin::same(10)))
            .show(ctx, |ui| {
                let avail = ui.available_rect_before_wrap();
                let col_w = 190.0;
                let gap = 14.0;
                let head = 32.0;
                let foot = 46.0;
                let side_w = ((avail.width() - col_w - 2.0 * gap) / 2.0).max(120.0);
                let area_h = (avail.height() - head - foot).max(60.0);
                let left = Rect::from_min_size(avail.min, vec2(side_w, avail.height()));
                let mid = Rect::from_min_size(pos2(left.right() + gap, avail.top()), vec2(col_w, avail.height()));
                let right = Rect::from_min_size(pos2(mid.right() + gap, avail.top()), vec2(side_w, avail.height()));
                let aspect = self.settings.aspect();
                let view_of = |col: Rect| {
                    let area = Rect::from_min_size(pos2(col.left(), col.top() + head), vec2(col.width(), area_h));
                    let v = fit(area, aspect);
                    Rect::from_min_size(pos2(v.left(), area.top()), v.size())
                };
                let lv = view_of(left);
                let rv = view_of(right);
                ui.scope_builder(UiBuilder::new().max_rect(left), |ui| self.ui_preview(ui, lv));
                ui.scope_builder(UiBuilder::new().max_rect(mid), |ui| self.ui_transitions(ui));
                ui.scope_builder(UiBuilder::new().max_rect(right), |ui| self.ui_program(ui, rv));
            });

        for a in actions {
            self.apply(a);
        }

        self.ui_add_window(ctx);
        self.ui_slide_jobs(ctx);
        self.ui_net_pick(ctx);
        self.ui_ndi_install(ctx);
        self.ui_mixes(ctx);
        self.ui_designer(ctx);
        self.ui_devices_window(ctx);
        self.ui_edit_window(ctx);
        self.ui_help(ctx);
        self.ui_stream_window(ctx);
        self.ui_single_window(ctx);
        self.ui_playlist_window(ctx);
        self.ui_fx_window(ctx);
        self.ui_stream_fine(ctx);
        self.ui_tools(ctx);
        self.ui_convert(ctx);
        self.ui_data_window(ctx);
        self.ui_social(ctx);
        self.ui_replays(ctx);
        self.ui_overlay_cfg(ctx);
        self.ui_settings(ctx);
        self.ui_confirm(ctx);
        self.ui_fullscreen_outputs(ctx);

        if self.want_minimize {
            self.want_minimize = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }

        self.sync_snapshot();
        self.sync_replay();
        self.sync_looks();
        self.render_offscreen(ctx);

        if std::mem::take(&mut self.test_photo) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }

        // --screenshot: draw ~120 frames, then grab the window and quit
        if self.screenshot.is_some() {
            let shot_at = 120;
            self.frame += 1;
            // for checking the look: TAKEDECK_SHOW=ton|stream|mehrfach|ablauf opens that window in the picture
            if self.frame == 2 {
                match std::env::var("TAKEDECK_SHOW").unwrap_or_default().as_str() {
                    "ton" => self.fx_window = Some(FxTarget::Out(0)),
                    "stream" => {
                        let p = self.settings.profile();
                        self.stream_fine = Some((0, settings::StreamDest { use_fine: true, ..p.dests[0].clone() }, p));
                    }
                    "mehrfach" => self.show_single = true,
                    "ablauf" => self.show_playlist = true,
                    "kanal" => {
                        self.open_overlay_cfg(1);
                        self.settings.overlay_cfg[1] = settings::OverlayCfg { fullscreen: false, turn: 1, border: 8.0, shadow: true, ..Default::default() };
                        if let Some(id) = self.preview {
                            self.set_overlay(1, Some(id));
                        }
                    }
                    "kommentare" => {
                        self.social.show = true;
                        self.demo_comments();
                    }
                    v if v.starts_with("quelle") => {
                        self.editing = self.program;
                        self.edit_tab = v.trim_start_matches("quelle").parse().unwrap_or(0);
                        if let Some(i) = self.inputs.iter_mut().find(|i| Some(i.id) == self.program) {
                            i.look.rotate = 12.0;
                            i.look.flip_h = true;
                            i.category = 6;
                        }
                    }
                    _ => {}
                }
            }
            if self.frame >= shot_at && !self.shot_requested && !can_grab(ctx) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            } else if self.frame >= shot_at && !self.shot_requested {
                self.shot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            ctx.request_repaint();
        } else {
            // the pace is kept at the start of the next drawing
            ctx.request_repaint();
        }
    }
}

// -------------------------------------------------------------------- helpers

fn source_menu(ui: &mut egui::Ui) -> Option<Choice> {
    let bw = vec2(250.0, 28.0);
    let mut c = None;
    let items = [
        ("Kamera / Mikrofon …", Choice::Device),
        ("Video- oder Musikdatei …", Choice::Video),
        ("Bild-Datei …", Choice::Image),
        ("Diashow (Bilder-Ordner) …", Choice::Slides),
        ("Videoliste (mehrere Dateien) …", Choice::List),
        ("Webseite …", Choice::Web),
        ("Musik / Tondatei …", Choice::Music),
        ("DVD (Ordner VIDEO_TS) …", Choice::Dvd),
        ("Präsentation (PowerPoint) …", Choice::PowerPoint),
        ("Bildfolge (nummerierte Bilder) …", Choice::Sequence),
        ("Bauchbinde (Name + Funktion)", Choice::Lower),
        ("Vollbild-Titel", Choice::Title),
        ("Eigener Titel (Titel-Designer)", Choice::Design),
        ("Farbfläche", Choice::Color),
        ("Testbild mit Testton", Choice::Bars),
        ("Uhr", Choice::Clock),
        ("Countdown", Choice::Countdown),
        ("Laufschrift", Choice::Ticker),
        ("Bild-im-Bild / Kombination", Choice::Combo),
        ("Virtuelles Studio", Choice::Studio),
        ("Zeichenfläche (ins Bild malen)", Choice::Drawing),
        ("Verzögerte Quelle", Choice::Delay),
        ("Einzelnes Fenster aufnehmen", Choice::Window),
        ("Zusätzliche Bildmischung", Choice::Mix),
        ("NDI-Quelle im Netzwerk …", Choice::Ndi),
        ("OMT-Quelle im Netzwerk …", Choice::Omt),
        ("Videoanruf-Gast (Browser-Link)", Choice::Guest),
        ("Zoom / Teams / Meet (Fenster + Ton)", Choice::Conference),
        ("PC-Ton (alles, was der Rechner spielt)", Choice::PcSound),
        ("Bildschirm aufnehmen", Choice::Screen),
        ("Netzwerk-Stream (Adresse) …", Choice::Stream),
        ("Wiederholung (Zeitlupe)", Choice::Replay),
        ("Demo-Kamera (ohne Gerät)", Choice::Camera),
    ];
    // two columns so the list fits on the screen
    let half = items.len().div_ceil(2);
    ui.horizontal_top(|ui| {
        for col in items.chunks(half) {
            ui.vertical(|ui| {
                for (label, ch) in col {
                    if ui.add(egui::Button::new(*label).min_size(bw)).clicked() {
                        c = Some(*ch);
                    }
                }
            });
        }
    });
    c
}

fn setup_style(ctx: &egui::Context, style: usize) {
    STYLE.store(style, Ordering::Relaxed);
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    v.widgets.inactive.fg_stroke.color = Color32::from_gray(225);
    v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(210);
    v.panel_fill = bg();
    v.window_fill = Color32::from_rgb(38, 39, 44);
    v.window_corner_radius = egui::CornerRadius::same(12);
    v.extreme_bg_color = Color32::from_rgb(18, 18, 20);
    v.widgets.inactive.weak_bg_fill = Color32::from_gray(62);
    v.widgets.inactive.bg_fill = Color32::from_gray(62);
    v.widgets.hovered.weak_bg_fill = Color32::from_gray(82);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(6);
    }
    v.selection.bg_fill = ACCENT;
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.button_padding = vec2(9.0, 4.0);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
    });
}

fn big_button(text: &str, fill: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::WHITE))
        .fill(fill)
        .corner_radius(15)
        .min_size(vec2(0.0, 30.0))
}

fn pill_button(text: &str, fill: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::WHITE))
        .fill(fill)
        .corner_radius(14)
        .min_size(vec2(0.0, 30.0))
}

fn small_button(text: &str, fill: Color32, w: f32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(11.5).color(Color32::WHITE))
        .fill(fill)
        .corner_radius(8)
        .min_size(vec2(w, 22.0))
}

/// A rounded group in the bottom bar.
fn pill(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(Color32::from_rgb(26, 27, 31))
        .corner_radius(18)
        .inner_margin(Margin::symmetric(3, 2))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_height(30.0);
                ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                ui.spacing_mut().interact_size.y = 30.0;
                add(ui);
            });
        });
}

/// One channel strip in the sound mixer.
#[allow(clippy::too_many_arguments)]
fn strip(
    ui: &mut egui::Ui,
    name: &str,
    level: f32,
    volume: &mut f32,
    muted: &mut bool,
    auto: Option<&mut bool>,
    solo: Option<&mut bool>,
    master: bool,
    tools: &mut dyn FnMut(&mut egui::Ui),
) {
    Frame::new()
        .fill(if master { Color32::from_rgb(40, 44, 54) } else { card() })
        .corner_radius(8)
        .inner_margin(Margin::same(5))
        .show(ui, |ui| {
            ui.set_width(62.0);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 3.0);
                let mut n = name.to_string();
                if n.chars().count() > 9 {
                    n = n.chars().take(8).collect::<String>() + "…";
                }
                ui.label(RichText::new(n).small().strong());
                let h = (ui.available_height() - 118.0).clamp(40.0, 300.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
                    let (mr, _) = ui.allocate_exact_size(vec2(16.0, h), Sense::hover());
                    meter(ui.painter(), Rect::from_min_size(mr.min, vec2(7.0, h)), level);
                    meter(ui.painter(), Rect::from_min_size(pos2(mr.left() + 9.0, mr.top()), vec2(7.0, h)), level * 0.94);
                    ui.spacing_mut().slider_width = h;
                    ui.add(egui::Slider::new(volume, 0.0..=1.0).vertical().show_value(false));
                });
                let db = if *volume <= 0.001 { "-∞".to_string() } else { format!("{:.0} dB", 20.0 * volume.log10()) };
                ui.label(RichText::new(db).small().color(Color32::from_gray(170)));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                    let m = small_button("M", if *muted { RED } else { BTN }, 28.0);
                    if ui.add(m).on_hover_text("Stumm").clicked() {
                        *muted = !*muted;
                    }
                    if let Some(so) = solo {
                        let b = small_button("S", if *so { Color32::from_rgb(200, 160, 30) } else { BTN }, 28.0);
                        if ui.add(b).on_hover_text("Vorhören: im Kopfhörer nur diese Quelle(n) hören – die Sendung bleibt unverändert").clicked() {
                            *so = !*so;
                        }
                    }
                });
                if let Some(a) = auto {
                    let b = small_button("Auto", if *a { Color32::from_rgb(40, 110, 160) } else { BTN }, 58.0);
                    if ui.add(b).on_hover_text("Auto: Ton nur, wenn die Quelle auf Sendung ist").clicked() {
                        *a = !*a;
                    }
                }
                tools(ui);
            });
        });
}

fn meter(p: &Painter, r: Rect, level: f32) {
    p.rect_filled(r, 3.0, Color32::from_gray(14));
    let l = level.clamp(0.0, 1.0);
    let seg = |from: f32, to: f32, c: Color32| {
        if l > from {
            let top = l.min(to);
            let rr = Rect::from_min_max(pos2(r.left(), r.bottom() - r.height() * top), pos2(r.right(), r.bottom() - r.height() * from));
            p.rect_filled(rr, 0.0, c);
        }
    };
    seg(0.0, 0.7, Color32::from_rgb(60, 200, 90));
    seg(0.7, 0.88, Color32::from_rgb(230, 200, 40));
    seg(0.88, 1.0, Color32::from_rgb(230, 60, 50));
}

fn fit(area: Rect, aspect: f32) -> Rect {
    let (w, h) = (area.width(), area.height().max(1.0));
    let size = if w / h > aspect { vec2(h * aspect, h) } else { vec2(w, w / aspect) };
    Rect::from_center_size(area.center(), size)
}


fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn hms(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// Interlace removal (settings) followed by colour correction / green screen (source).
fn filters_for(i: &Input, s: &Settings) -> String {
    let mut f = Vec::new();
    match s.deinterlace {
        1 => f.push("yadif=0:-1:1".to_string()),
        2 => f.push("bwdif=0:-1:1".to_string()),
        // this source is marked as interlaced: always remove the combing
        _ if i.interlaced => f.push("yadif=0:-1:0".to_string()),
        _ => {}
    }
    // picture shape (the player first fits the picture into the frame)
    let (w, h) = (media::feed_w(), media::feed_h());
    match i.aspect {
        1 | 4 => f.push(format!("scale={w}:{h}")),
        2 => f.push(format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")),
        3 => f.push(format!("scale={}:{h}", h * 4 / 3)),
        _ => {}
    }
    // the graphics-card setting is part of the key so a change restarts the players
    if s.hw_decoder && matches!(i.kind, SourceKind::Video { .. } | SourceKind::Stream { .. }) {
        f.push("null".into());
    }
    f.join(",")
}

/// Seconds as m:ss.
fn mmss(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Sound codec that fits the file format (MP4: AAC, MOV/AVI: uncompressed).
/// ffmpeg sound filter: positive = later, negative = earlier.
fn audio_shift(ms: i32) -> String {
    if ms > 0 {
        format!("adelay={ms}:all=1")
    } else {
        format!("atrim=start={:.3},asetpts=PTS-STARTPTS", (-ms) as f64 / 1000.0)
    }
}

/// Where a level in dBFS sits on a meter (0 = bottom, 1 = top).
fn db_pos(db: f32) -> f32 {
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Sample peak (0..1) → meter position (0..1) on a 60 dB scale.
fn meter_pos(peak: f32) -> f32 {
    if peak <= 0.001 {
        0.0
    } else {
        ((20.0 * peak.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
    }
}

/// A window picture can only be taken when the window is shown with a real size
/// (a minimised window has no pixels and the graphics driver would fail).
pub(crate) fn can_grab(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let v = i.viewport();
        let min_ok = v.minimized != Some(true);
        let size_ok = v.inner_rect.map_or(true, |r| r.width() >= 2.0 && r.height() >= 2.0);
        min_ok && size_ok && i.screen_rect().width() >= 2.0 && i.screen_rect().height() >= 2.0
    })
}

fn videos_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Videos")
}

fn pictures_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Pictures")
}

fn save_color_image(img: &egui::ColorImage, crop: Option<(Rect, f32)>, size: Option<(u32, u32)>, path: &std::path::Path) -> Result<(), String> {
    let [w, h] = img.size;
    let (x0, y0, x1, y1) = match crop {
        Some((r, ppp)) => (
            ((r.left() * ppp).round().max(0.0) as usize).min(w),
            ((r.top() * ppp).round().max(0.0) as usize).min(h),
            ((r.right() * ppp).round().max(0.0) as usize).min(w),
            ((r.bottom() * ppp).round().max(0.0) as usize).min(h),
        ),
        None => (0, 0, w, h),
    };
    let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    if cw == 0 || ch == 0 {
        return Err("leeres Bild".into());
    }
    let mut buf = Vec::with_capacity(cw * ch * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            let c = img.pixels[y * w + x];
            buf.extend_from_slice(&[c.r(), c.g(), c.b(), 255]);
        }
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    let mut out = image::RgbaImage::from_raw(cw as u32, ch as u32, buf).ok_or("Bildpuffer ungültig")?;
    if let Some((tw, th)) = size {
        out = image::imageops::resize(&out, tw.max(1), th.max(1), image::imageops::FilterType::Triangle);
    }
    out.save(path).map_err(|e| e.to_string())
}

