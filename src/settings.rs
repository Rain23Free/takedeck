//! Program settings ("Einstellungen") and the pages of the settings window.

use std::path::PathBuf;

use egui::{vec2, Color32, RichText, Ui};
use serde::{Deserialize, Serialize};

pub const STYLES: [&str; 3] = ["Graphit (Standard)", "Nacht", "Stahlblau"];
pub const FRAME_RATES: [(&str, f32); 7] = [
    ("PAL 25p", 25.0),
    ("PAL 50p", 50.0),
    ("NTSC 29.97p", 29.97),
    ("NTSC 30p", 30.0),
    ("NTSC 59.94p", 59.94),
    ("60p", 60.0),
    ("24p", 24.0),
];
pub const OUTPUT_SIZES: [(&str, u32, u32); 4] = [
    ("1280x720", 1280, 720),
    ("1920x1080", 1920, 1080),
    ("2560x1440", 2560, 1440),
    ("3840x2160", 3840, 2160),
];
pub const ASPECTS: [(&str, f32); 3] = [
    ("Widescreen", 16.0 / 9.0),
    ("Standard 4:3", 4.0 / 3.0),
    ("Hochformat 9:16", 9.0 / 16.0),
];
/// (label, thumbnail width in the source tiles)
pub const INPUT_SIZES: [(&str, f32); 4] = [
    ("160x120", 132.0),
    ("208x156", 178.0),
    ("256x192", 226.0),
    ("320x240", 290.0),
];
pub const DISPLAYS: [&str; 4] = ["Normales Fenster", "Vollbild auf Bildschirm 1", "Vollbild auf Bildschirm 2", "Vollbild auf Bildschirm 3"];
pub const OUT_SOURCES: [&str; 6] = ["Sendung", "Vorschau", "Sendung ohne Einblendungen", "Multiansicht 1", "Multiansicht 2", "Eine bestimmte Quelle"];
pub const NET_KINDS: [&str; 5] = ["Sendung", "Vorschau", "Eine bestimmte Quelle", "Multiansicht 1", "Multiansicht 2"];
/// Picture height sources are played with (label, lines).
pub const FEED_SIZES: [(&str, u32); 5] = [("540p (sparsam)", 540), ("720p", 720), ("1080p (Standard)", 1080), ("1440p", 1440), ("2160p (4K)", 2160)];
/// Own multiview arrangements (see `mv_tiles`).
pub const MV_LAYOUTS: [&str; 8] = [
    "Vorschau + Sendung, 8 Quellen",
    "Vorschau + Sendung, 4 Quellen",
    "Vorschau + Sendung, 12 Quellen",
    "Sendung groß, 6 Quellen",
    "Raster 3 × 3",
    "Raster 4 × 4",
    "Nur Vorschau + Sendung",
    "Alle Quellen (passt sich an)",
];

/// One field of a multiview: -1 = preview, -2 = broadcast, 0.. = source field number.
pub fn mv_tiles(layout: usize, area: egui::Rect, ar: f32) -> Vec<(egui::Rect, i32)> {
    use egui::{pos2, Rect};
    let gap = (area.width() * 0.006).max(1.0);
    let mut out = Vec::new();
    // a row/grid of equal fields inside `r`
    let grid = |r: Rect, cols: usize, rows: usize, first: i32, out: &mut Vec<(Rect, i32)>| {
        let cw = (r.width() - gap * (cols as f32 - 1.0)) / cols as f32;
        let ch = ((r.height() - gap * (rows as f32 - 1.0)) / rows as f32).min(cw / ar);
        let cw = ch * ar;
        let x0 = r.center().x - (cols as f32 * cw + (cols as f32 - 1.0) * gap) / 2.0;
        let mut k = first;
        for y in 0..rows {
            for x in 0..cols {
                out.push((Rect::from_min_size(pos2(x0 + x as f32 * (cw + gap), r.top() + y as f32 * (ch + gap)), vec2(cw, ch)), k));
                k += 1;
            }
        }
    };
    let top_two = |r: Rect, share: f32, out: &mut Vec<(Rect, i32)>| -> f32 {
        let h = (r.height() * share).min((r.width() - gap) / 2.0 / ar);
        let w = h * ar;
        let x0 = r.center().x - w - gap / 2.0;
        out.push((Rect::from_min_size(pos2(x0, r.top()), vec2(w, h)), -1));
        out.push((Rect::from_min_size(pos2(x0 + w + gap, r.top()), vec2(w, h)), -2));
        r.top() + h + gap
    };
    match layout {
        0 | 1 | 2 => {
            let (share, cols, rows) = match layout {
                1 => (0.7, 4, 1),
                2 => (0.5, 6, 2),
                _ => (0.55, 4, 2),
            };
            let y = top_two(area, share, &mut out);
            grid(Rect::from_min_max(pos2(area.left(), y), area.max), cols, rows, 0, &mut out);
        }
        3 => {
            let bh = (area.height() * 0.68).min(area.width() * 0.72 / ar);
            let big = Rect::from_min_size(area.min, vec2(bh * ar, bh));
            out.push((big, -2));
            let side = Rect::from_min_max(pos2(big.right() + gap, area.top()), pos2(area.right(), big.bottom()));
            let sh = (side.height() - gap) / 2.0;
            out.push((Rect::from_min_size(side.min, vec2((sh * ar).min(side.width()), sh)), -1));
            out.push((Rect::from_min_size(pos2(side.left(), side.top() + sh + gap), vec2((sh * ar).min(side.width()), sh)), 0));
            grid(Rect::from_min_max(pos2(area.left(), big.bottom() + gap), area.max), 5, 1, 1, &mut out);
        }
        4 | 5 => {
            let n = if layout == 4 { 3 } else { 4 };
            let mut cells = Vec::new();
            grid(area, n, n, 0, &mut cells);
            for (k, (r, _)) in cells.into_iter().enumerate() {
                let what = match k {
                    0 => -1,
                    1 => -2,
                    k => k as i32 - 2,
                };
                out.push((r, what));
            }
        }
        6 => {
            let h = ((area.width() - gap) / 2.0 / ar).min(area.height());
            let y = area.center().y - h / 2.0;
            top_two(egui::Rect::from_min_max(egui::pos2(area.left(), y), area.max), 1.0, &mut out);
        }
        _ => {}
    }
    out
}

/// Number of source fields a multiview layout has.
pub fn mv_slots(layout: usize) -> usize {
    mv_tiles(layout, egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1600.0, 900.0)), 16.0 / 9.0).iter().filter(|t| t.1 >= 0).count()
}

/// Settings of one multiview.
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MvCfg {
    pub layout: usize,
    /// Source (id) for each field; 0 = automatic (sources in order).
    pub slots: Vec<u32>,
}
pub const UI_RATES: [(&str, f32); 3] = [("Voll (Bildschirm)", 0.0), ("30 Bilder/s", 30.0), ("15 Bilder/s", 15.0)];
/// Multi recording (every chosen output and source as its own file).
pub const MC_FORMATS: [&str; 5] = ["MP4", "MKV", "MOV (ProRes, für den Schnitt)", "AVI (MJPEG)", "Eigene ffmpeg-Optionen"];
pub const MC_SAFE: [&str; 3] = ["Normal", "Erst als MKV sichern, danach in MP4 umwandeln (empfohlen)", "Fragmentiertes MP4 (bleibt bei Absturz lesbar)"];
pub const MC_SOUND: [&str; 10] = ["Eigener Ton der Spur", "Summe", "Bus A", "Bus B", "Ohne Ton", "Bus C", "Bus D", "Bus E", "Bus F", "Bus G"];
pub const MC_CODECS: [&str; 2] = ["H.264", "H.265 / HEVC"];

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct McCfg {
    pub format: usize,
    pub codec: usize,
    pub mbps: u32,
    /// 0 baseline, 1 main, 2 high.
    pub profile: usize,
    pub hw: bool,
    pub safe: usize,
    pub akbps: u32,
    pub sound: usize,
    /// Start a new file every so many minutes (0 = never).
    pub split_min: u32,
    pub custom: String,
    pub custom_ext: String,
    /// "" = the normal recording folder.
    pub folder: String,
    pub show_audio_only: bool,
    /// Every track's sound also as a WAV file.
    pub wav: bool,
    /// Outputs 1-8 chosen.
    pub outputs: Vec<bool>,
}

impl Default for McCfg {
    fn default() -> Self {
        McCfg {
            format: 0,
            codec: 0,
            mbps: 12,
            profile: 2,
            hw: false,
            safe: 1,
            akbps: 192,
            sound: 0,
            split_min: 0,
            custom: "-c:v libx264 -preset veryfast -crf 20 -pix_fmt yuv420p -c:a aac -b:a 192k".into(),
            custom_ext: "mp4".into(),
            folder: String::new(),
            show_audio_only: false,
            wav: false,
            outputs: vec![false; 8],
        }
    }
}

impl McCfg {
    /// ffmpeg output options, file ending, whether the file is turned into MP4 afterwards,
    /// and the container name for splitting.
    pub fn args(&self, fps: f32, hw: Option<(&str, &str)>, with_sound: bool) -> (Vec<String>, String, bool) {
        let mut a: Vec<String> = Vec::new();
        if self.format == 4 {
            a.extend(self.custom.split_whitespace().map(String::from));
            if !with_sound {
                a.push("-an".into());
            }
            let ext = self.custom_ext.trim().trim_start_matches('.');
            return (a, if ext.is_empty() { "mp4".into() } else { ext.to_string() }, false);
        }
        let (ext, remux, container) = match self.format {
            1 => ("mkv", false, "matroska"),
            2 => ("mov", false, "mov"),
            3 => ("avi", false, "avi"),
            _ if self.safe == 1 => ("mkv", true, "matroska"),
            _ => ("mp4", false, "mp4"),
        };
        match self.format {
            2 => a.extend(["-c:v", "prores_ks", "-profile:v", "2", "-pix_fmt", "yuv422p10le"].map(String::from)),
            3 => a.extend(["-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p"].map(String::from)),
            _ => {
                let hevc = self.codec == 1;
                let hw = if self.hw { hw } else { None };
                let codec = match (hw, hevc) {
                    (Some(h), false) => h.0,
                    (Some(h), true) => h.1,
                    (None, false) => "libx264",
                    (None, true) => "libx265",
                };
                let br = format!("{}M", self.mbps.clamp(1, 400));
                let gop = format!("{}", (fps * 2.0).round().max(1.0) as u32);
                a.extend(["-c:v", codec, "-pix_fmt", "yuv420p", "-b:v", &br, "-maxrate", &br, "-bufsize", &format!("{}M", self.mbps.clamp(1, 400) * 2), "-g", &gop].map(String::from));
                if hevc {
                    a.extend(["-tag:v", "hvc1"].map(String::from));
                } else {
                    a.extend(["-profile:v".to_string(), ["baseline", "main", "high"][self.profile.min(2)].to_string()]);
                }
                if codec.starts_with("lib") {
                    a.extend(["-preset", if hevc { "fast" } else { "veryfast" }].map(String::from));
                }
            }
        }
        if with_sound {
            if matches!(self.format, 2 | 3) {
                a.extend(["-c:a", "pcm_s16le"].map(String::from));
            } else {
                a.extend(["-c:a".to_string(), "aac".to_string(), "-b:a".to_string(), format!("{}k", self.akbps.clamp(32, 512))]);
            }
        }
        let frag = self.format == 0 && self.safe == 2;
        if self.split_min > 0 {
            a.extend(["-f".into(), "segment".into(), "-segment_time".into(), format!("{}", self.split_min * 60), "-reset_timestamps".into(), "1".into()]);
            a.extend(["-segment_format".into(), container.into()]);
            if frag {
                a.extend(["-segment_format_options".into(), "movflags=+frag_keyframe+empty_moov+default_base_moof".into()]);
            }
        } else if frag {
            a.extend(["-movflags".into(), "+frag_keyframe+empty_moov+default_base_moof".into()]);
        }
        (a, ext.to_string(), remux)
    }
}

/// File types of the two recordings.
pub const REC_KINDS: [&str; 8] = [
    "MP4 (H.264)",
    "MP4 (H.265 / HEVC)",
    "MOV (ProRes 422, für den Schnitt)",
    "AVI (MJPEG)",
    "WMV (Windows Media)",
    "MKV (H.264, übersteht Abstürze)",
    "Eigene ffmpeg-Einstellungen",
    "WMV + gleichzeitig live ins Netzwerk",
];

/// Encoder speed (slower = smaller files at the same quality).
pub const REC_SPEEDS: [&str; 5] = ["sehr schnell", "schnell (Standard)", "ausgewogen", "gründlich", "sehr gründlich"];
pub const REC_PRESETS: [&str; 5] = ["ultrafast", "veryfast", "fast", "medium", "slow"];
pub const REC_PROFILES: [&str; 3] = ["Einfach (Baseline)", "Standard (Main)", "Hoch (High)"];
pub const REC_AUDIO: [&str; 8] = ["Summe", "Bus A", "Bus B", "Bus C", "Bus D", "Bus E", "Bus F", "Bus G"];
pub const REC_SOURCES: [&str; 2] = ["Sendung", "Vorschau"];

/// Settings of one recording (there are two that can run at the same time).
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RecCfg {
    /// Recording 2 runs only when switched on; recording 1 always.
    pub on: bool,
    pub source: usize,
    pub kind: usize,
    pub name: String,
    /// 0 = like the broadcast, otherwise OUTPUT_SIZES[n-1].
    pub size: usize,
    /// 0 = like the broadcast, otherwise FRAME_RATES[n-1].
    pub rate: usize,
    pub mbps: u32,
    pub profile: usize,
    pub hw: bool,
    /// Write the file so that it stays readable after a crash.
    pub safe: bool,
    pub audio: bool,
    pub audio_src: usize,
    pub audio_delay_ms: i32,
    pub audio_kbps: u32,
    pub split_min: u32,
    /// For "Eigene ffmpeg-Einstellungen": output options and file ending.
    pub custom: String,
    pub custom_ext: String,
    /// "WMV + live": port where viewers in the network watch.
    pub stream_port: u16,
    /// More options: encoder speed (REC_SPEEDS) and seconds between full pictures.
    pub speed: usize,
    pub gop_secs: u32,
}

impl Default for RecCfg {
    fn default() -> Self {
        RecCfg {
            on: false,
            source: 0,
            kind: 0,
            name: "Aufnahme_{datum}_{zeit}".into(),
            size: 0,
            rate: 0,
            mbps: 20,
            profile: 2,
            hw: false,
            safe: false,
            audio: true,
            audio_src: 0,
            audio_delay_ms: 0,
            audio_kbps: 192,
            split_min: 0,
            custom: "-c:v libx264 -crf 20 -preset veryfast -pix_fmt yuv420p -c:a aac -b:a 192k".into(),
            custom_ext: "mp4".into(),
            stream_port: 8090,
            speed: 1,
            gop_secs: 2,
        }
    }
}
pub const DEINTERLACE: [&str; 3] = ["Aus", "Schnell", "Hochwertig"];
pub const TALLY_HW: [&str; 2] = ["Nur auf dem Bildschirm", "Zusätzlich Handys als Signallicht (Fernsteuerung)"];
pub const ACT_EVENTS: [&str; 11] = [
    "Quelle geht auf Sendung",
    "Quelle verlässt Sendung",
    "Quelle kommt in Vorschau",
    "Aufnahme startet",
    "Stream startet",
    "Video ist zu Ende",
    "Aufnahme endet",
    "Stream endet",
    "Quelle wird eingeblendet",
    "Quelle wird ausgeblendet",
    "TakeDeck ist gestartet",
];
pub const ACT_ACTIONS: [&str; 13] = [
    "Einblendung an",
    "Einblendung aus",
    "Aufnahme starten",
    "Aufnahme stoppen",
    "Ablauf starten",
    "Ton der Quelle an",
    "Quelle senden (Übergang 1)",
    "Schnitt auf Quelle",
    "Video abspielen",
    "Video anhalten",
    "Livestream starten",
    "Livestream stoppen",
    "Eigener Befehl",
];

/// Events that belong to one source.
pub fn event_has_input(e: usize) -> bool {
    e <= 2 || e == 5 || e == 8 || e == 9
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Darstellung,
    Ausgaenge,
    Optionen,
    Leistung,
    Decoder,
    Recorder,
    ExternerOutput,
    Audio,
    AudioOutputs,
    WebController,
    Tally,
    Tastenkuerzel,
    Midi,
    Activators,
    Skripte,
    Warnungen,
    Ueber,
}

impl Page {
    pub const ALL: [Page; 17] = [
        Page::Darstellung,
        Page::Ausgaenge,
        Page::Optionen,
        Page::Leistung,
        Page::Decoder,
        Page::Recorder,
        Page::ExternerOutput,
        Page::Audio,
        Page::AudioOutputs,
        Page::WebController,
        Page::Tally,
        Page::Tastenkuerzel,
        Page::Midi,
        Page::Activators,
        Page::Skripte,
        Page::Warnungen,
        Page::Ueber,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Page::Darstellung => "Bild & Farben",
            Page::Ausgaenge => "Ausgänge",
            Page::Optionen => "Bedienung",
            Page::Leistung => "Leistung",
            Page::Decoder => "Wiedergabe",
            Page::Recorder => "Aufnahme",
            Page::ExternerOutput => "Zweitausgabe",
            Page::Audio => "Ton",
            Page::AudioOutputs => "Ton-Wege",
            Page::WebController => "Fernsteuerung",
            Page::Tally => "Signallichter",
            Page::Tastenkuerzel => "Tasten",
            Page::Midi => "MIDI-Pult",
            Page::Activators => "Automatik-Regeln",
            Page::Skripte => "Abläufe",
            Page::Warnungen => "Hinweise",
            Page::Ueber => "Info",
        }
    }
    /// Own grouping: the settings window shows groups as tabs, pages below.
    pub fn group(self) -> usize {
        match self {
            Page::Darstellung | Page::Ausgaenge | Page::ExternerOutput | Page::Decoder => 0,
            Page::Audio | Page::AudioOutputs => 1,
            Page::Optionen | Page::Tastenkuerzel | Page::Midi | Page::Activators | Page::Skripte | Page::WebController | Page::Tally => 2,
            Page::Leistung | Page::Recorder | Page::Warnungen | Page::Ueber => 3,
        }
    }
}

pub const GROUPS: [&str; 4] = ["Bild", "Ton", "Steuerung", "System"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FullscreenCfg {
    pub display: usize,
    pub source: usize,
    pub custom_pos: bool,
    pub pos: [i32; 4],
    pub hide_mouse: bool,
    pub on_top: bool,
    pub minimize: bool,
    /// Shown source when `source` is "Eine bestimmte Quelle".
    pub input: u32,
    /// Which overlay channels appear (bit 0 = 1 … bit 3 = 4).
    /// Bits 0-7 = overlay channels 1-8, bits 8-15 = stinger videos 1-8.
    pub overlays: u16,
}

impl Default for FullscreenCfg {
    fn default() -> Self {
        FullscreenCfg {
            display: 0,
            source: 0,
            custom_pos: false,
            pos: [0, 0, 1280, 720],
            hide_mouse: false,
            on_top: false,
            minimize: false,
            input: 0,
            overlays: 0xFFFF,
        }
    }
}

/// One stinger video and the moment the picture switches under it.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StingerCfg {
    pub path: String,
    pub cut_ms: u32,
}

impl Default for StingerCfg {
    fn default() -> Self {
        StingerCfg { path: String::new(), cut_ms: 500 }
    }
}

/// Sound of a network output.
pub const OUT_AUDIO: [&str; 10] = ["passend zum Bild", "Summe", "Bus A", "Bus B", "kein Ton", "Bus C", "Bus D", "Bus E", "Bus F", "Bus G"];

/// Which bus (0 = A …) a choice in OUT_AUDIO / MC_SOUND means (indices 2, 3, 5–9).
pub fn bus_of_choice(c: usize) -> Option<usize> {
    match c {
        2 => Some(0),
        3 => Some(1),
        5..=9 => Some(c - 3),
        _ => None,
    }
}
pub const OUT_ALPHA: [&str; 2] = ["keine (deckend)", "mit Transparenz"];
pub const OMT_QUALITY: [&str; 4] = ["Standard", "niedrig (wenig Netz)", "mittel", "hoch"];
pub const OMT_QUALITY_VALUES: [i32; 4] = [0, 1, 50, 100];
pub const SRT_MODES: [&str; 3] = ["anrufen (Caller)", "warten (Listener)", "treffen (Rendezvous)"];
pub const SRT_KEYLENS: [&str; 3] = ["128 Bit", "192 Bit", "256 Bit"];
/// SRT picture/sound quality: name, video kbit/s, sound kbit/s, H.265 instead of H.264.
pub const SRT_QUALITY: [(&str, u32, u32, bool); 8] = [
    ("H.264 · 2 Mbit/s · AAC 96 kbit/s", 2000, 96, false),
    ("H.264 · 3,5 Mbit/s · AAC 128 kbit/s", 3500, 128, false),
    ("H.264 · 5 Mbit/s · AAC 128 kbit/s", 5000, 128, false),
    ("H.264 · 8 Mbit/s · AAC 160 kbit/s", 8000, 160, false),
    ("H.264 · 12 Mbit/s · AAC 192 kbit/s", 12000, 192, false),
    ("H.264 · 20 Mbit/s · AAC 256 kbit/s", 20000, 256, false),
    ("H.265 · 4 Mbit/s · AAC 128 kbit/s", 4000, 128, true),
    ("H.265 · 10 Mbit/s · AAC 192 kbit/s", 10000, 192, true),
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputCfg {
    pub source: usize,
    pub ndi: bool,
    pub omt: bool,
    pub srt: bool,
    /// Out of an SDI card (see `sdi`).
    pub sdi: bool,
    pub sdi_device: String,
    pub sdi_mode: usize,
    /// Own SRT address (older settings / experts); used when no port is set.
    pub srt_url: String,
    pub srt_latency: u32,
    /// Shown source when `source` is "Eine bestimmte Quelle".
    pub input: u32,
    /// Own description (e.g. "Regie-Monitor").
    pub label: String,
    /// Sound (OUT_AUDIO) and +20 dB louder.
    pub audio: usize,
    pub boost: bool,
    /// Picture with transparency (NDI/OMT).
    pub alpha: usize,
    /// 0 = like the broadcast, otherwise OUTPUT_SIZES[n-1].
    pub size: usize,
    pub omt_quality: usize,
    /// Which overlays (bits 0-7) and stinger videos (bits 8-15) this output shows.
    pub overlays: u16,
    pub srt_mode: usize,
    pub srt_host: String,
    pub srt_port: u16,
    pub srt_pass: String,
    pub srt_keylen: usize,
    pub srt_streamid: String,
    pub srt_quality: usize,
    pub srt_hw: bool,
    pub srt_lowpower: bool,
    /// Extra settings row is open.
    #[serde(skip)]
    pub open: bool,
}

impl Default for OutputCfg {
    fn default() -> Self {
        OutputCfg {
            source: 0,
            ndi: false,
            omt: false,
            srt: false,
            sdi: false,
            sdi_device: String::new(),
            sdi_mode: 0,
            srt_url: String::new(),
            srt_latency: 120,
            input: 0,
            label: String::new(),
            audio: 0,
            boost: false,
            alpha: 0,
            size: 0,
            omt_quality: 0,
            overlays: 0xFFFF,
            srt_mode: 1,
            srt_host: String::new(),
            srt_port: 9000,
            srt_pass: String::new(),
            srt_keylen: 0,
            srt_streamid: String::new(),
            srt_quality: 2,
            srt_hw: false,
            srt_lowpower: false,
            open: false,
        }
    }
}

impl OutputCfg {
    /// Older settings kept the SRT address as one text: take it apart.
    pub fn srt_migrate(&mut self) {
        let url = self.srt_url.trim().to_string();
        let Some(rest) = url.strip_prefix("srt://") else { return };
        let (hp, query) = rest.split_once('?').unwrap_or((rest, ""));
        let Some((host, port)) = hp.rsplit_once(':') else { return };
        let Ok(port) = port.trim_end_matches('/').parse::<u16>() else { return };
        self.srt_port = port;
        self.srt_host = if host == "0.0.0.0" { String::new() } else { host.to_string() };
        self.srt_mode = if query.contains("mode=listener") || (host == "0.0.0.0" && !query.contains("mode=")) {
            1
        } else if query.contains("mode=rendezvous") {
            2
        } else {
            0
        };
        self.srt_url.clear();
    }

    /// The SRT address ffmpeg sends to.
    pub fn srt_target(&self) -> Result<String, String> {
        if self.srt_port == 0 {
            let u = self.srt_url.trim();
            if u.is_empty() {
                return Err("SRT: Port eintragen".into());
            }
            let sep = if u.contains('?') { '&' } else { '?' };
            return Ok(if u.contains("latency=") { u.to_string() } else { format!("{u}{sep}latency={}", self.srt_latency.max(20) as u64 * 1000) });
        }
        let host = if self.srt_mode == 1 {
            if self.srt_host.trim().is_empty() { "0.0.0.0".to_string() } else { self.srt_host.trim().to_string() }
        } else {
            let h = self.srt_host.trim();
            if h.is_empty() {
                return Err("SRT: Zieladresse eintragen".into());
            }
            h.to_string()
        };
        let mode = ["caller", "listener", "rendezvous"][self.srt_mode.min(2)];
        let mut url = format!("srt://{host}:{}?mode={mode}&latency={}", self.srt_port, self.srt_latency.max(20) as u64 * 1000);
        let pass = self.srt_pass.trim();
        if !pass.is_empty() {
            if !(10..=79).contains(&pass.chars().count()) {
                return Err("SRT: Kennwort muss 10 bis 79 Zeichen lang sein".into());
            }
            url.push_str(&format!("&passphrase={}&pbkeylen={}", crate::web::url_encode(pass), [16, 24, 32][self.srt_keylen.min(2)]));
        }
        if !self.srt_streamid.trim().is_empty() {
            url.push_str(&format!("&streamid={}", crate::web::url_encode(self.srt_streamid.trim())));
        }
        Ok(url)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
pub enum ShortAction {
    Transition(u8),
    Cut,
    Ftb,
    OverlayPreview(u8),
    OverlaysOff,
    Record,
    Stream,
    Snapshot,
    Preview(u8),
    Script(u8),
    Replay,
    PlayPause,
    /// Own commands (see Abläufe).
    Command,
}

impl ShortAction {
    pub fn label(self) -> String {
        match self {
            ShortAction::Transition(n) => format!("Übergang {}", n + 1),
            ShortAction::Cut => "Schnitt".into(),
            ShortAction::Ftb => "Schwarzblende an/aus".into(),
            ShortAction::OverlayPreview(n) => format!("Vorschau-Quelle als Einblendung {}", n + 1),
            ShortAction::OverlaysOff => "Alle Einblendungen aus".into(),
            ShortAction::Record => "Aufnahme an/aus".into(),
            ShortAction::Stream => "Stream an/aus".into(),
            ShortAction::Snapshot => "Momentaufnahme".into(),
            ShortAction::Preview(n) => format!("Quelle {} in die Vorschau", n + 1),
            ShortAction::Script(n) => format!("Ablauf {} starten", n + 1),
            ShortAction::Replay => "Wiederholung zeigen".into(),
            ShortAction::Command => "Eigener Befehl …".into(),
            ShortAction::PlayPause => "Video in der Vorschau abspielen/anhalten".into(),
        }
    }
    pub fn all() -> Vec<ShortAction> {
        let mut v = vec![];
        for n in 0..4 {
            v.push(ShortAction::Transition(n));
        }
        v.push(ShortAction::Cut);
        v.push(ShortAction::Ftb);
        for n in 0..8 {
            v.push(ShortAction::OverlayPreview(n));
        }
        v.push(ShortAction::OverlaysOff);
        v.push(ShortAction::Record);
        v.push(ShortAction::Stream);
        v.push(ShortAction::Snapshot);
        for n in 0..9 {
            v.push(ShortAction::Preview(n));
        }
        for n in 0..4 {
            v.push(ShortAction::Script(n));
        }
        v.push(ShortAction::Replay);
        v.push(ShortAction::PlayPause);
        v.push(ShortAction::Command);
        v
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Shortcut {
    pub key: String,
    pub action: ShortAction,
    #[serde(default)]
    pub cmd: String,
}

impl Shortcut {
    pub fn what(&self) -> String {
        if self.action == ShortAction::Command {
            self.cmd.clone()
        } else {
            self.action.label()
        }
    }
}

/// One MIDI key/knob and what it does.
#[derive(Clone, Serialize, Deserialize)]
pub struct MidiMap {
    pub key: u32,
    pub action: ShortAction,
    #[serde(default)]
    pub cmd: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Activator {
    pub event: usize,
    /// 0 = any source, otherwise the source's id
    pub input: u32,
    pub action: usize,
    pub n: usize,
    pub target: u32,
    pub cmd: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Script {
    pub name: String,
    pub text: String,
}

pub const STREAM_SERVICES: [&str; 8] = [
    "Eigener Server (RTMP)",
    "Eigener Server (SRT)",
    "Andere Plattform (RTMP)",
    "YouTube Live",
    "Facebook Live",
    "Twitch",
    "Restream",
    "Vimeo",
];
/// Server address the known platforms use ("" = enter it yourself).
pub const STREAM_SERVERS: [&str; 8] = [
    "",
    "",
    "",
    "rtmp://a.rtmp.youtube.com/live2",
    "rtmps://live-api-s.facebook.com:443/rtmp",
    "rtmp://live.twitch.tv/app",
    "rtmp://live.restream.io/live",
    "rtmps://rtmp-global.cloud.vimeo.com:443/live",
];
pub const STREAM_QUALITY: [&str; 8] = [
    "720p · 3 Mbit/s · AAC 128 kbit/s",
    "1080p · 6 Mbit/s · AAC 160 kbit/s",
    "1080p · 10 Mbit/s · AAC 192 kbit/s",
    "2160p · 25 Mbit/s · AAC 192 kbit/s",
    "480p · 1,5 Mbit/s · AAC 96 kbit/s",
    "720p · 4,5 Mbit/s · AAC 128 kbit/s",
    "1080p · 4,5 Mbit/s · AAC 128 kbit/s",
    "1440p · 12 Mbit/s · AAC 192 kbit/s",
];
/// Width, video kbit/s and sound kbit/s of STREAM_QUALITY.
pub const STREAM_QUALITY_VALUES: [(u32, u32, u32); 8] = [
    (1280, 3000, 128),
    (1920, 6000, 160),
    (1920, 10000, 192),
    (3840, 25000, 192),
    (854, 1500, 96),
    (1280, 4500, 128),
    (1920, 4500, 128),
    (2560, 12000, 192),
];
pub const STREAM_CODECS: [&str; 2] = ["H.264 (überall abspielbar)", "H.265 / HEVC (halbe Datenmenge, neuere Geräte)"];
pub const STREAM_PROFILES: [&str; 3] = ["Einfach (Baseline – alte Geräte)", "Standard (Main)", "Hoch (High – beste Qualität)"];
pub const STREAM_PROFILE_NAMES: [&str; 3] = ["baseline", "main", "high"];
pub const STREAM_LEVELS: [&str; 9] = ["automatisch", "3.1", "4.0", "4.1", "4.2", "5.0", "5.1", "5.2", "6.0"];
pub const STREAM_PRESETS: [&str; 4] = ["Wenig Verzögerung, gute Qualität", "Möglichst wenig Verzögerung", "Ausgewogen", "Beste Qualität (mehr Rechenleistung)"];
pub const STREAM_FITS: [&str; 3] = ["Original (Seitenverhältnis halten, Ränder)", "Auf Größe strecken", "Zuschneiden (füllt das Bild)"];
pub const STREAM_SOUND: [&str; 8] = ["Summe", "Bus A", "Bus B", "Bus C", "Bus D", "Bus E", "Bus F", "Bus G"];

/// Fine settings of one stream destination (⚙ next to the quality).
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct StreamFine {
    pub vkbps: u32,
    pub akbps: u32,
    pub width: u32,
    pub height: u32,
    /// 0 = program, 1..=8 = output k.
    pub source: usize,
    pub codec: usize,
    pub profile: usize,
    pub level: usize,
    pub preset: usize,
    pub fit: usize,
    pub sound: usize,
}

impl Default for StreamFine {
    fn default() -> Self {
        StreamFine { vkbps: 6000, akbps: 160, width: 1920, height: 1080, source: 0, codec: 0, profile: 2, level: 0, preset: 0, fit: 0, sound: 0 }
    }
}

pub const STREAM_APPS: [&str; 2] = ["ffmpeg (eingebaut)", "ffmpeg mit eigenen Ausgabe-Optionen"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamDest {
    pub enabled: bool,
    pub service: usize,
    pub url: String,
    pub key: String,
    pub quality: usize,
    /// Encode with the graphics card.
    pub hw: bool,
    /// Use the fine settings instead of the quality choice.
    pub use_fine: bool,
    pub fine: StreamFine,
}

impl Default for StreamDest {
    fn default() -> Self {
        StreamDest { enabled: false, service: 0, url: String::new(), key: String::new(), quality: 1, hw: false, use_fine: false, fine: StreamFine::default() }
    }
}

impl StreamDest {
    /// Full address with the stream key, "" when nothing is entered.
    pub fn target(&self) -> String {
        let base = if self.url.trim().is_empty() { STREAM_SERVERS.get(self.service).copied().unwrap_or("").to_string() } else { self.url.trim().to_string() };
        if base.is_empty() {
            return String::new();
        }
        let key = self.key.trim();
        if key.is_empty() {
            return base;
        }
        if self.is_srt() {
            let sep = if base.contains('?') { '&' } else { '?' };
            format!("{base}{sep}streamid={key}")
        } else {
            format!("{}/{key}", base.trim_end_matches('/'))
        }
    }
    pub fn is_srt(&self) -> bool {
        self.service == 1 || self.url.trim().starts_with("srt://")
    }
}

/// A named set of up to five stream destinations.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamProfile {
    pub name: String,
    pub dests: Vec<StreamDest>,
    pub app: usize,
    /// Output options for "eigene Ausgabe-Optionen".
    pub custom: String,
    /// For all destinations: seconds between key pictures, stream delay, encoder threads
    /// (0 = automatic), network buffer in seconds (0 = off) and bit rate rules.
    pub key_secs: f32,
    pub delay_secs: f32,
    pub threads: u32,
    pub net_buffer: f32,
    pub strict_cbr: bool,
    pub nal_cbr: bool,
    pub key_aligned: bool,
}

impl Default for StreamProfile {
    fn default() -> Self {
        StreamProfile {
            name: "Standard".into(),
            dests: vec![StreamDest::default(); 5],
            app: 0,
            custom: "-c:v libx264 -preset veryfast -b:v 6M -maxrate 6M -bufsize 12M -g 50 -pix_fmt yuv420p -c:a aac -b:a 160k -f flv".into(),
            key_secs: 2.0,
            delay_secs: 0.0,
            threads: 0,
            net_buffer: 0.0,
            strict_cbr: false,
            nal_cbr: false,
            key_aligned: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Stream (Zahnrad am Stream-Knopf)
    pub streams: [StreamDest; 3],
    pub stream_quality: usize,
    /// Stream profiles (each with up to 5 destinations) and the one in use.
    pub stream_profiles: Vec<StreamProfile>,
    pub stream_profile: usize,
    // Mehrfachaufnahme (Zahnrad am Mehrfachaufnahme-Knopf)
    pub multirec_format: usize,
    pub mc: McCfg,
    // Darstellung
    pub style: usize,
    pub preview_color: [u8; 3],
    pub output_color: [u8; 3],
    pub frame_rate: usize,
    pub output_size: usize,
    /// Replays: how long recordings are kept, go on air by themselves.
    pub replay_minutes: u32,
    pub replay_auto: bool,
    /// Index into FEED_SIZES.
    pub feed_size: usize,
    pub aspect: usize,
    pub fullscreen: [FullscreenCfg; 2],
    pub input_size: usize,
    // Ausgänge
    pub outputs: Vec<OutputCfg>,
    /// The two multiviews.
    pub multiviews: [MvCfg; 2],
    // Optionen
    pub swap_after_transition: bool,
    pub sendnow_slot: usize,
    pub autosave: bool,
    pub autosave_min: u32,
    pub open_last_project: bool,
    pub doubleclick_sendnow: bool,
    // Leistung
    pub ui_rate: usize,
    pub live_thumbnails: bool,
    pub gpu: bool,
    // Decoder
    pub hw_decoder: bool,
    pub decoder_buffer_ms: u32,
    pub deinterlace: usize,
    // Recorder
    pub ffmpeg_path: String,
    pub rec_folder: String,
    pub rec_format: usize,
    pub rec_quality: usize,
    pub rec_name: String,
    pub rec_split_min: u32,
    /// The two recordings (replace the single settings above).
    pub recs: [RecCfg; 2],
    /// Missing in older settings files → false → their choices are taken over once.
    #[serde(default)]
    pub rec_migrated: bool,
    pub snapshot_full_size: bool,
    // Externer Output
    pub ext_device: usize,
    pub ext_source: usize,
    pub ext_format: usize,
    // Audio
    pub audio_device: usize,
    pub sample_rate: usize,
    pub audio_follow_default: bool,
    pub meter_falloff: f32,
    /// Hear the sum on speakers/headphones.
    pub monitor_on: bool,
    pub monitor_volume: f32,
    /// Headphones hear the sum after the sum fader (otherwise before it).
    pub headphones_post: bool,
    /// Viewer comments: Twitch channel, YouTube broadcast and API key.
    pub social_twitch: String,
    pub social_yt_video: String,
    pub social_yt_key: String,
    /// Sound output by name ("" = Windows standard).
    pub monitor_device: String,
    /// Sound outputs for Bus A … G ("" = off).
    pub bus_devices: Vec<String>,
    /// How overlays come in and go out, and how long that takes.
    pub overlay_anim: usize,
    /// Own settings of the 8 overlay channels (effect, time, place, look).
    pub overlay_cfg: Vec<OverlayCfg>,
    pub overlay_ms: u32,
    /// Video for the stinger transition and the moment the picture switches under it.
    pub stinger_path: String,
    pub stinger_cut_ms: u32,
    /// Stinger videos 1-8 (each with the moment the picture switches under it).
    pub stingers: Vec<StingerCfg>,
    /// Overlay masks already use 8 channels + stingers (missing in older files = false).
    #[serde(default)]
    pub masks_v2: bool,
    // Audio Outputs
    pub audio_out: [usize; 3],
    // Web-Controller
    pub web_enabled: bool,
    /// Virtual camera: on, what it shows (0 broadcast, 1 preview, 2/3 multiview), 1080 lines.
    pub vcam_on: bool,
    pub vcam_source: usize,
    pub vcam_hd: bool,
    pub web_port: u16,
    /// Port for the simple text control (0 = off).
    pub line_port: u16,
    pub web_password: String,
    // Video call guests (browser)
    pub guest_enabled: bool,
    pub guest_port: u16,
    pub guest_password: String,
    /// Send cameras / video calls / microphones / clock one by one (NDI, OMT).
    pub net_inputs: [bool; 2],
    /// Send the sound outputs (sum, bus A, bus B) as sound-only sources (NDI, OMT).
    pub net_audio_outs: [bool; 2],
    /// First part of every name TakeDeck sends under.
    pub net_prefix: String,
    /// Settings window shows the options for experts.
    pub show_advanced: bool,
    // Tally
    pub tally_borders: bool,
    pub tally_preview: bool,
    pub tally_hw: usize,
    // Tastenkürzel
    pub shortcuts: Vec<Shortcut>,
    // MIDI desk
    pub midi_device: String,
    pub midi_map: Vec<MidiMap>,
    /// Controller that moves the transition lever (0 = none).
    pub midi_tbar: u32,
    /// Controller that moves the master volume (0 = none).
    pub midi_master: u32,
    /// Lamps of the desk: switched at all; values for off, on and on air (many desks: colours).
    pub midi_lamps: bool,
    pub midi_lamp: [u8; 3],
    // Activators
    pub activators: Vec<Activator>,
    // Skripte
    pub scripts: Vec<Script>,
    // Warnungen
    pub warn_close_recording: bool,
    pub warn_remove_live: bool,
    pub warn_disk: bool,
    /// Ask for a new version at the start.
    pub update_check: bool,
    pub warn_dropped: bool,
}

impl Default for Settings {
    fn default() -> Self {
        use egui::Key;
        let mut shortcuts = vec![
            Shortcut { key: Key::Space.name().into(), action: ShortAction::Transition(0), cmd: String::new() },
            Shortcut { key: Key::Enter.name().into(), action: ShortAction::Cut, cmd: String::new() },
            Shortcut { key: Key::B.name().into(), action: ShortAction::Ftb, cmd: String::new() },
            Shortcut { key: Key::F1.name().into(), action: ShortAction::OverlayPreview(0), cmd: String::new() },
            Shortcut { key: Key::F2.name().into(), action: ShortAction::OverlayPreview(1), cmd: String::new() },
            Shortcut { key: Key::F3.name().into(), action: ShortAction::OverlayPreview(2), cmd: String::new() },
            Shortcut { key: Key::F4.name().into(), action: ShortAction::OverlayPreview(3), cmd: String::new() },
            Shortcut { key: Key::Escape.name().into(), action: ShortAction::OverlaysOff, cmd: String::new() },
        ];
        let nums = [
            Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9,
        ];
        for (i, k) in nums.iter().enumerate() {
            shortcuts.push(Shortcut { key: k.name().into(), action: ShortAction::Preview(i as u8), cmd: String::new() });
        }
        Settings {
            streams: [
                StreamDest::default(),
                StreamDest::default(),
                StreamDest::default(),
            ],
            stream_quality: 1,
            stream_profiles: vec![StreamProfile::default()],
            stream_profile: 0,
            multirec_format: 2,
            mc: McCfg::default(),
            style: 0,
            preview_color: [46, 170, 86],
            output_color: [214, 48, 49],
            frame_rate: 0,
            output_size: 1,
            feed_size: 2,
            replay_minutes: 10,
            replay_auto: true,
            aspect: 0,
            fullscreen: [FullscreenCfg::default(), FullscreenCfg::default()],
            input_size: 1,
            outputs: (0..8)
                .map(|k| OutputCfg { srt_port: 9000 + k as u16, ..Default::default() })
                .collect(),
            multiviews: [MvCfg { layout: 0, slots: vec![] }, MvCfg { layout: 4, slots: vec![] }],
            swap_after_transition: true,
            sendnow_slot: 0,
            autosave: false,
            autosave_min: 5,
            open_last_project: false,
            doubleclick_sendnow: true,
            ui_rate: 0,
            live_thumbnails: true,
            gpu: true,
            hw_decoder: true,
            decoder_buffer_ms: 200,
            deinterlace: 0,
            ffmpeg_path: String::new(),
            rec_folder: String::new(),
            rec_format: 0,
            rec_quality: 2,
            rec_name: "Aufnahme_{datum}_{zeit}".into(),
            rec_split_min: 0,
            recs: [RecCfg::default(), RecCfg { name: "Aufnahme2_{datum}_{zeit}".into(), ..RecCfg::default() }],
            rec_migrated: true,
            snapshot_full_size: true,
            ext_device: 0,
            ext_source: 0,
            ext_format: 1,
            audio_device: 0,
            sample_rate: 0,
            audio_follow_default: true,
            meter_falloff: 1.2,
            monitor_on: true,
            monitor_volume: 0.8,
            headphones_post: true,
            social_twitch: String::new(),
            social_yt_video: String::new(),
            social_yt_key: String::new(),
            monitor_device: String::new(),
            bus_devices: vec![String::new(); crate::audio::N_BUS],
            overlay_anim: 0,
            overlay_cfg: vec![OverlayCfg::default(); 8],
            overlay_ms: 300,
            stinger_path: String::new(),
            stinger_cut_ms: 500,
            stingers: vec![StingerCfg::default(); 8],
            masks_v2: true,
            audio_out: [0, 0, 0],
            web_enabled: false,
            vcam_on: false,
            vcam_source: 0,
            vcam_hd: true,
            web_port: 8088,
            line_port: 8089,
            web_password: String::new(),
            guest_enabled: false,
            guest_port: 8443,
            guest_password: String::new(),
            net_inputs: [false; 2],
            net_audio_outs: [false; 2],
            net_prefix: "TakeDeck".into(),
            show_advanced: false,
            tally_borders: true,
            tally_preview: true,
            tally_hw: 0,
            shortcuts,
            midi_device: String::new(),
            midi_map: vec![],
            midi_tbar: 0,
            midi_master: 0,
            midi_lamps: true,
            midi_lamp: [0, 127, 127],
            activators: vec![],
            scripts: vec![Script {
                name: "Sendestart".into(),
                text: "Vorschau 5\nÜbergang 1\nWarten 3000\nVorschau 1\nÜbergang 1\nEinblendung 1 4\nWarten 4000\nEinblendung 1 aus".into(),
            }],
            warn_close_recording: true,
            warn_remove_live: true,
            warn_disk: true,
            update_check: true,
            warn_dropped: false,
        }
    }
}

impl Settings {
    pub fn file() -> PathBuf {
        config_dir().join("einstellungen.json")
    }
    pub fn load() -> Settings {
        Self::from_json(&std::fs::read_to_string(Self::file()).unwrap_or_default())
    }

    /// Reads saved settings and brings older ones up to date.
    pub fn from_json(text: &str) -> Settings {
        let mut s: Settings = serde_json::from_str(text).unwrap_or_default();
        // older settings had 2 sound buses: now there are 7
        s.bus_devices.resize(crate::audio::N_BUS, String::new());
        s.overlay_cfg.resize(8, OverlayCfg::default());
        // older settings had 4 network outputs: now there are 8
        let defaults = Settings::default();
        while s.outputs.len() < 8 {
            let k = s.outputs.len();
            s.outputs.push(defaults.outputs[k].clone());
        }
        if s.stream_profiles.is_empty() || (s.stream_profiles.len() == 1 && s.stream_profiles[0].dests.iter().all(|d| d.url.is_empty() && d.key.is_empty()) && s.streams.iter().any(|d| !d.url.is_empty())) {
            // older settings: three destinations with one quality
            let mut p = StreamProfile::default();
            for (k, d) in s.streams.iter().enumerate() {
                p.dests[k] = StreamDest { quality: s.stream_quality.min(3), ..d.clone() };
            }
            s.stream_profiles = vec![p];
            s.stream_profile = 0;
        }
        for p in s.stream_profiles.iter_mut() {
            p.dests.resize(5, StreamDest::default());
        }
        for o in s.outputs.iter_mut() {
            if o.srt_port == 0 || (o.srt_port == 9000 && !o.srt_url.is_empty()) {
                o.srt_migrate();
            }
        }
        if !s.masks_v2 {
            // older settings: 4 overlay channels (0x0F = all) and one stinger
            for f in s.fullscreen.iter_mut() {
                f.overlays = if f.overlays & 0x0F == 0x0F { 0xFFFF } else { f.overlays | 0xFF00 };
            }
            s.masks_v2 = true;
        }
        if s.stingers.iter().all(|x| x.path.is_empty()) && !s.stinger_path.is_empty() {
            s.stingers[0] = StingerCfg { path: s.stinger_path.clone(), cut_ms: s.stinger_cut_ms };
        }
        s.stingers.resize(8, StingerCfg::default());
        if !s.rec_migrated {
            // older settings: take over the single recording's choices
            let r = &mut s.recs[0];
            r.kind = s.rec_format.min(3);
            r.mbps = [6, 12, 20, 50][s.rec_quality.min(3)];
            r.split_min = s.rec_split_min;
            if !s.rec_name.trim().is_empty() {
                r.name = s.rec_name.clone();
            }
            s.rec_migrated = true;
        }
        s
    }
    pub fn save(&self) -> Result<(), String> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(Self::file(), s).map_err(|e| e.to_string())
    }
    /// The stream profile in use (there is always at least one).
    pub fn profile_mut(&mut self) -> &mut StreamProfile {
        if self.stream_profiles.is_empty() {
            self.stream_profiles.push(StreamProfile::default());
        }
        let k = self.stream_profile.min(self.stream_profiles.len() - 1);
        self.stream_profile = k;
        &mut self.stream_profiles[k]
    }
    pub fn profile(&self) -> StreamProfile {
        self.stream_profiles.get(self.stream_profile).or(self.stream_profiles.first()).cloned().unwrap_or_default()
    }
    pub fn aspect(&self) -> f32 {
        ASPECTS.get(self.aspect).map_or(16.0 / 9.0, |a| a.1)
    }
    pub fn preview_col(&self) -> Color32 {
        crate::sources::rgb(self.preview_color)
    }
    pub fn output_col(&self) -> Color32 {
        crate::sources::rgb(self.output_color)
    }
}

pub fn config_dir() -> PathBuf {
    // a separate folder for trying things out (tests), without touching the real settings
    if let Ok(d) = std::env::var("TAKEDECK_CONFIG_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    let base = std::env::var("APPDATA")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("TakeDeck")
}

/// What a page asks the app to do (things the page can't do itself).
#[derive(Default)]
pub struct PageRequests {
    pub capture_key: Option<usize>,
    pub run_script: Option<usize>,
    pub stop_script: bool,
    pub pick_rec_folder: bool,
    /// Fetch and install the free NDI runtime now.
    pub install_ndi: bool,
    /// Learn the next MIDI message for this row (usize::MAX = lever, MAX-1 = master volume).
    pub midi_learn: Option<usize>,
}

/// Things from the app that the pages show.
pub struct PageInfo<'a> {
    pub inputs: &'a [(u32, String)],
    pub capturing: Option<usize>,
    pub script_running: Option<String>,
    pub fs_tab: &'a mut usize,
    pub script_sel: &'a mut usize,
    /// Sound outputs Windows offers.
    pub audio_outs: &'a [String],
    /// Problem with the speaker output ("" = fine).
    pub monitor_status: &'a str,
    /// This computer's address in the network.
    pub ip: &'a str,
    /// Problem of the browser remote control ("" = fine).
    pub web_error: &'a str,
    /// State of the network outputs.
    pub out_states: &'a [String],
    /// State of the single-source and sound-only network senders.
    pub net_extra: &'a [String],
    /// MIDI inputs Windows offers.
    pub midi_ports: &'a [String],
    /// State of the MIDI desk ("" = fine).
    pub midi_status: &'a str,
    pub midi_learning: Option<usize>,
    pub out_tab: &'a mut usize,
    /// "" = NDI / OMT usable, otherwise why not.
    pub net_avail: [&'a str; 2],
    pub mv_tab: &'a mut usize,
    /// Which recording is shown on the recorder page.
    pub rec_tab: &'a mut usize,
    /// Which graphics-card encoder was found.
    pub hw_encoder: &'a str,
    /// Problem of the video-call server ("" = fine) and which guest places are connected.
    pub guest_error: &'a str,
    pub guests_live: [bool; 4],
}

/// The settings of one network output (opened with ⚙).
fn output_details(ui: &mut Ui, i: usize, o: &mut OutputCfg, advanced: bool, hw_text: &str) {
    egui::Frame::new().fill(Color32::from_rgb(38, 40, 48)).corner_radius(10).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(520.0);
        ui.label(RichText::new(format!("Ausgang {} – Einstellungen", i + 1)).strong());
        egui::Grid::new(("odet", i)).num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
            rlabel(ui, "Ton:");
            ui.horizontal(|ui| {
                combo(ui, &format!("oaud{i}"), &mut o.audio, &OUT_AUDIO, 170.0);
                ui.checkbox(&mut o.boost, "+20 dB lauter");
            });
            ui.end_row();
            rlabel(ui, "Transparenz:");
            combo(ui, &format!("oalp{i}"), &mut o.alpha, &OUT_ALPHA, 170.0);
            ui.end_row();
            rlabel(ui, "Auflösung:");
            let mut sizes: Vec<&str> = vec!["wie die Sendung"];
            sizes.extend(OUTPUT_SIZES.iter().map(|s| s.0));
            combo(ui, &format!("osz{i}"), &mut o.size, &sizes, 170.0);
            ui.end_row();
            rlabel(ui, "OMT-Qualität:");
            combo(ui, &format!("oomq{i}"), &mut o.omt_quality, &OMT_QUALITY, 170.0);
            ui.end_row();
        });
        ui.add_space(6.0);
        ui.separator();
        ui.checkbox(&mut o.sdi, RichText::new("SDI-Karte").strong());
        if o.sdi {
            crate::sdi::ui(ui, i, &mut o.sdi_device, &mut o.sdi_mode);
        }
        ui.separator();
        ui.checkbox(&mut o.srt, RichText::new("SRT senden").strong());
        ui.add_enabled_ui(o.srt, |ui| {
            egui::Grid::new(("osrt", i)).num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                rlabel(ui, "Art:");
                combo(ui, &format!("osm{i}"), &mut o.srt_mode, &SRT_MODES, 200.0);
                ui.end_row();
                rlabel(ui, if o.srt_mode == 1 { "Eigene Adresse:" } else { "Zieladresse:" });
                ui.add(egui::TextEdit::singleline(&mut o.srt_host).desired_width(200.0).hint_text(if o.srt_mode == 1 { "leer = alle Netzwerkkarten" } else { "z. B. 192.168.1.20" }));
                ui.end_row();
                rlabel(ui, "Port:");
                ui.add(egui::DragValue::new(&mut o.srt_port).range(0..=65535));
                ui.end_row();
                rlabel(ui, "Puffer:");
                ui.add(egui::DragValue::new(&mut o.srt_latency).range(20..=8000).suffix(" ms"));
                ui.end_row();
                rlabel(ui, "Kennwort:");
                ui.add(egui::TextEdit::singleline(&mut o.srt_pass).password(true).desired_width(200.0).hint_text("ohne Verschlüsselung"));
                ui.end_row();
                rlabel(ui, "Schlüssellänge:");
                combo(ui, &format!("okl{i}"), &mut o.srt_keylen, &SRT_KEYLENS, 120.0);
                ui.end_row();
                rlabel(ui, "Stream-Kennung:");
                ui.add(egui::TextEdit::singleline(&mut o.srt_streamid).desired_width(200.0).hint_text("optional"));
                ui.end_row();
                rlabel(ui, "Qualität:");
                let q: Vec<&str> = SRT_QUALITY.iter().map(|q| q.0).collect();
                combo(ui, &format!("osq{i}"), &mut o.srt_quality, &q, 260.0);
                ui.end_row();
                rlabel(ui, "Grafikkarte:");
                ui.vertical(|ui| {
                    ui.checkbox(&mut o.srt_hw, "Grafikkarten-Encoder verwenden");
                    ui.add_enabled(o.srt_hw, egui::Checkbox::new(&mut o.srt_lowpower, "Stromspar-Encoder (Intel)"));
                    if o.srt_hw {
                        ui.label(RichText::new(hw_text).small().color(Color32::from_gray(160)));
                    }
                });
                ui.end_row();
                if advanced || o.srt_port == 0 {
                    rlabel(ui, "Eigene SRT-Adresse:");
                    ui.add(egui::TextEdit::singleline(&mut o.srt_url).desired_width(260.0).hint_text("nur wenn Port = 0"));
                    ui.end_row();
                }
                rlabel(ui, "Ergibt:");
                match o.srt_target() {
                    Ok(u) => ui.label(RichText::new(u).monospace().small()),
                    Err(e) => ui.colored_label(Color32::from_rgb(240, 150, 110), e),
                };
                ui.end_row();
            });
        });
    });
}

/// How one overlay channel shows its source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayCfg {
    /// Whole picture, or the own place below.
    pub fullscreen: bool,
    /// Index into OV_EFFECTS (0 = as on the page "Bedienung").
    pub effect: usize,
    /// Length of the effect (0 = as on the page "Bedienung").
    pub effect_ms: u32,
    /// Switch off by itself after this time (0 = stays).
    pub auto_off_ms: u32,
    /// Stinger video (0-7) and the moment the overlay switches under it (0 = as set for the stinger).
    pub stinger: usize,
    pub stinger_cut_ms: u32,
    /// 255 = solid.
    pub alpha: u8,
    /// Place as part of the picture (left, top, width, height).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Cut away at left, top, right, bottom (0..0.45).
    pub crop: [f32; 4],
    /// Quarter turns clockwise (0-3), mirror left-right / top-bottom.
    pub turn: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Frame around (thickness in pixels of a 1080 picture, 0 = none), its colour, shadow.
    pub border: f32,
    pub border_rgb: [u8; 3],
    pub shadow: bool,
}

impl Default for OverlayCfg {
    fn default() -> Self {
        OverlayCfg { fullscreen: true, effect: 0, effect_ms: 0, auto_off_ms: 0, stinger: 0, stinger_cut_ms: 0, alpha: 255, x: 0.6, y: 0.06, w: 0.35, h: 0.35, crop: [0.0; 4], turn: 0, flip_h: false, flip_v: false, border: 0.0, border_rgb: [255, 255, 255], shadow: false }
    }
}

pub const OV_EFFECTS: [&str; 7] = ["wie unter „Bedienung“", "Weich einblenden", "Sofort (Schnitt)", "Von links hereinschieben", "Von unten hereinschieben", "Heranzoomen", "Stinger-Video"];

pub const OVERLAY_NAMES: [&str; 8] = ["Einblendung 1", "Einblendung 2", "Einblendung 3", "Einblendung 4", "Einblendung 5", "Einblendung 6", "Einblendung 7", "Einblendung 8"];

/// Short text for an overlay/stinger mask: "alle", "keine" or e.g. "E1 E3 · S2".
pub fn mask_text(mask: u16) -> String {
    if mask == 0xFFFF {
        return "alle".into();
    }
    if mask == 0 {
        return "keine".into();
    }
    let e: Vec<String> = (0..8).filter(|k| mask & (1 << k) != 0).map(|k| format!("E{}", k + 1)).collect();
    let st: Vec<String> = (0..8).filter(|k| mask & (1 << (k + 8)) != 0).map(|k| format!("S{}", k + 1)).collect();
    match (e.is_empty(), st.is_empty()) {
        (false, false) => format!("{} · {}", e.join(" "), st.join(" ")),
        (false, true) => e.join(" "),
        _ => st.join(" "),
    }
}

/// Drop-down with switches for overlays 1-8 and stinger videos 1-8, plus all on/off.
pub fn overlay_menu(ui: &mut Ui, id: impl std::hash::Hash, mask: &mut u16, width: f32) {
    egui::ComboBox::from_id_salt(id).selected_text(mask_text(*mask)).width(width).height(420.0).show_ui(ui, |ui| {
        for k in 0..16u16 {
            let mut on = *mask & (1 << k) != 0;
            let label = if k < 8 { format!("Einblendung {}", k + 1) } else { format!("Stinger {}", k - 7) };
            if k == 8 {
                ui.separator();
            }
            if ui.checkbox(&mut on, label).changed() {
                if on {
                    *mask |= 1 << k;
                } else {
                    *mask &= !(1 << k);
                }
            }
        }
        ui.separator();
        if ui.button("Alle an").clicked() {
            *mask = 0xFFFF;
        }
        if ui.button("Alle aus").clicked() {
            *mask = 0;
        }
    });
}

/// Four switches for the overlay channels 1–4 (older pages).
#[allow(dead_code)]
fn overlay_mask(ui: &mut Ui, mask: &mut u8) {
    ui.horizontal(|ui| {
        for k in 0..4u8 {
            let mut on = *mask & (1 << k) != 0;
            if ui.checkbox(&mut on, format!("E{}", k + 1)).changed() {
                if on {
                    *mask |= 1 << k;
                } else {
                    *mask &= !(1 << k);
                }
            }
        }
    });
}

fn combo(ui: &mut Ui, id: &str, value: &mut usize, items: &[&str], width: f32) {
    let sel = items.get(*value).copied().unwrap_or("—");
    egui::ComboBox::from_id_salt(id)
        .selected_text(sel)
        .width(width)
        .show_ui(ui, |ui| {
            for (i, it) in items.iter().enumerate() {
                ui.selectable_value(value, i, *it);
            }
        });
}

fn input_combo(ui: &mut Ui, id: impl std::hash::Hash, value: &mut u32, inputs: &[(u32, String)], any: &str, width: f32) {
    let sel = if *value == 0 {
        any.to_string()
    } else {
        inputs
            .iter()
            .position(|(i, _)| *i == *value)
            .map(|p| format!("{}  {}", p + 1, inputs[p].1))
            .unwrap_or_else(|| "(entfernt)".into())
    };
    egui::ComboBox::from_id_salt(id).selected_text(sel).width(width).show_ui(ui, |ui| {
        ui.selectable_value(value, 0, any);
        for (n, (id, name)) in inputs.iter().enumerate() {
            ui.selectable_value(value, *id, format!("{}  {}", n + 1, name));
        }
    });
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(Color32::from_gray(150)));
}


fn grid(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing(vec2(14.0, 9.0))
        .min_col_width(170.0)
        .show(ui, add);
}

fn rlabel(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text.trim_end_matches(':')).color(Color32::from_gray(185)));
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title.to_uppercase()).small().strong().color(Color32::from_rgb(120, 180, 255)));
    ui.add_space(2.0);
}

pub fn page_ui(ui: &mut Ui, page: Page, s: &mut Settings, advanced: bool, info: PageInfo, req: &mut PageRequests) {
    const W: f32 = 290.0;
    match page {
        Page::Darstellung => {
            section(ui, "Aussehen");
            grid(ui, "g_look", |ui| {
                rlabel(ui, "Farbschema");
                combo(ui, "style", &mut s.style, &STYLES, W);
                ui.end_row();
                rlabel(ui, "Markierung Vorschau");
                ui.color_edit_button_srgb(&mut s.preview_color);
                ui.end_row();
                rlabel(ui, "Markierung Sendung");
                ui.color_edit_button_srgb(&mut s.output_color);
                ui.end_row();
                rlabel(ui, "Größe der Quellen-Kacheln");
                let is: Vec<&str> = INPUT_SIZES.iter().map(|f| f.0).collect();
                combo(ui, "is", &mut s.input_size, &is, W);
                ui.end_row();
            });
            section(ui, "Bildformat der Sendung");
            grid(ui, "g_fmt", |ui| {
                rlabel(ui, "Bildrate");
                let fr: Vec<&str> = FRAME_RATES.iter().map(|f| f.0).collect();
                combo(ui, "fr", &mut s.frame_rate, &fr, W);
                ui.end_row();
                rlabel(ui, "Auflösung");
                let os: Vec<&str> = OUTPUT_SIZES.iter().map(|f| f.0).collect();
                combo(ui, "os", &mut s.output_size, &os, W);
                ui.end_row();
                rlabel(ui, "Auflösung der Quellen");
                let fs: Vec<&str> = FEED_SIZES.iter().map(|f| f.0).collect();
                combo(ui, "fsz", &mut s.feed_size, &fs, W);
                ui.end_row();
                rlabel(ui, "Seitenverhältnis");
                let asp: Vec<&str> = ASPECTS.iter().map(|f| f.0).collect();
                combo(ui, "asp", &mut s.aspect, &asp, W);
                ui.end_row();
            });
            section(ui, "Ausgabe-Fenster");
            ui.horizontal(|ui| {
                for t in 0..2 {
                    ui.selectable_value(info.fs_tab, t, format!("Fenster {}", ["A", "B"][t]));
                }
            });
            ui.add_space(4.0);
            let f = &mut s.fullscreen[*info.fs_tab];
            grid(ui, "g_fs", |ui| {
                rlabel(ui, "Bildschirm");
                combo(ui, "disp", &mut f.display, &DISPLAYS, W);
                ui.end_row();
                rlabel(ui, "Zeigt");
                combo(ui, "fsrc", &mut f.source, &OUT_SOURCES, W);
                ui.end_row();
                if f.source == 5 {
                    rlabel(ui, "Quelle");
                    input_combo(ui, "fsinp", &mut f.input, info.inputs, "(wählen)", W);
                    ui.end_row();
                }
                if f.source == 0 {
                    rlabel(ui, "Einblendungen");
                    overlay_menu(ui, "fsov", &mut f.overlays, 220.0);
                    ui.end_row();
                }
                rlabel(ui, "Eigene Lage und Größe");
                ui.checkbox(&mut f.custom_pos, "verwenden");
                ui.end_row();
                if f.custom_pos {
                    rlabel(ui, "X / Y / Breite / Höhe");
                    ui.horizontal(|ui| {
                        for (i, v) in f.pos.iter_mut().enumerate() {
                            let range = if i < 2 { -10000..=10000 } else { 64..=10000 };
                            ui.add(egui::DragValue::new(v).range(range).speed(1.0));
                        }
                    });
                    ui.end_row();
                }
                rlabel(ui, "Verhalten");
                ui.vertical(|ui| {
                    ui.checkbox(&mut f.hide_mouse, "Mauszeiger darüber verstecken");
                    ui.checkbox(&mut f.on_top, "Immer über anderen Fenstern");
                    ui.checkbox(&mut f.minimize, "Hauptfenster beim Öffnen ablegen");
                });
                ui.end_row();
            });
            if advanced {
                ui.add_space(10.0);
                note(ui, "Bildschirm 2/3 setzt einen weiteren Bildschirm rechts neben dem ersten voraus (geschätzt). Esc schließt ein Vollbild-Fenster.");
            }
        }
        Page::Ausgaenge => {
            note(ui, "Acht Ausgänge senden dauerhaft Bild und Ton über eine SDI-Karte oder per NDI, OMT und SRT – an einen zweiten Rechner, Regie-Monitor, Streaming-Gerät oder in OBS/VLC. Ein Ausgang kann die Sendung, die Vorschau oder eine einzelne Quelle (z. B. eine Kamera ohne Einblendungen) zeigen.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (t, name) in ["Ausgänge 1–4", "Ausgänge 5–8"].iter().enumerate() {
                    let on = *info.out_tab == t;
                    let b = egui::Button::new(RichText::new(*name).strong()).fill(if on { Color32::from_rgb(60, 110, 200) } else { Color32::from_gray(50) }).corner_radius(12);
                    if ui.add(b).clicked() {
                        *info.out_tab = t;
                    }
                }
            });
            ui.add_space(4.0);
            let first = (*info.out_tab).min(1) * 4;
            egui::Grid::new("g_out").num_columns(6).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                ui.label(RichText::new("Ausgang").strong());
                ui.label(RichText::new("Zeigt").strong());
                ui.label(RichText::new("Senden über").strong());
                ui.label("");
                ui.label(RichText::new("Beschreibung").strong());
                ui.label(RichText::new("Zustand").strong());
                ui.end_row();
                for i in first..(first + 4).min(s.outputs.len()) {
                    let o = &mut s.outputs[i];
                    ui.label(RichText::new(format!("{}", i + 1)).strong().size(16.0));
                    ui.vertical(|ui| {
                        if o.source >= NET_KINDS.len() {
                            o.source = 0;
                        }
                        combo(ui, &format!("osrc{i}"), &mut o.source, &NET_KINDS, 170.0);
                        if o.source == 2 {
                            input_combo(ui, ("oinp", i), &mut o.input, info.inputs, "(wählen)", 170.0);
                        }
                        if o.source == 0 {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Einbl.:").small());
                                overlay_menu(ui, ("oov", i), &mut o.overlays, 118.0);
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        for (k, name) in ["NDI", "OMT"].iter().enumerate() {
                            let flag = if k == 0 { &mut o.ndi } else { &mut o.omt };
                            let why = info.net_avail[k];
                            let b = egui::Button::new(RichText::new(*name).strong()).min_size(vec2(44.0, 24.0)).fill(if *flag { Color32::from_rgb(40, 150, 90) } else { Color32::from_gray(55) });
                            let tip = if why.is_empty() { format!("Als {name}-Quelle im Netzwerk senden (in OBS, anderen Mischern, Monitor-Programmen sichtbar)") } else { why.to_string() };
                            if ui.add(b).on_hover_text(tip).clicked() {
                                *flag = !*flag;
                            }
                        }
                        let srt = egui::Button::new(RichText::new("SRT").strong()).min_size(vec2(44.0, 24.0)).fill(if o.srt { Color32::from_rgb(40, 150, 90) } else { Color32::from_gray(55) });
                        if ui.add(srt).on_hover_text("Senden per SRT ein-/ausschalten").clicked() {
                            o.srt = !o.srt;
                        }
                        let sdi = egui::Button::new(RichText::new("SDI").strong()).min_size(vec2(44.0, 24.0)).fill(if o.sdi { Color32::from_rgb(40, 150, 90) } else { Color32::from_gray(55) });
                        if ui.add(sdi).on_hover_text("Über eine SDI-/HDMI-Karte (DeckLink-Familie) ausgeben. Karte und Format stehen unter ⚙.").clicked() {
                            o.sdi = !o.sdi;
                            // choose the card right away
                            o.open |= o.sdi;
                            if o.open {
                                ui.data_mut(|d| d.insert_temp(egui::Id::new("ausgang_zeigen"), i));
                            }
                        }
                    });
                    if ui.button("⚙").on_hover_text("Ton, Transparenz, Auflösung, OMT-Qualität, SDI- und SRT-Einstellungen").clicked() {
                        o.open = !o.open;
                        if o.open {
                            ui.data_mut(|d| d.insert_temp(egui::Id::new("ausgang_zeigen"), i));
                        }
                    }
                    ui.add(egui::TextEdit::singleline(&mut o.label).desired_width(130.0).hint_text("z. B. Regie"));
                    let st = info.out_states.get(i).map_or("", |s| s.as_str());
                    ui.label(RichText::new(st).small());
                    ui.end_row();
                }
            });
            // below the table: inside a row they would push it apart
            for (i, o) in s.outputs.iter_mut().enumerate().skip(first).take(4).filter(|(_, o)| o.open) {
                ui.add_space(6.0);
                let top = ui.cursor().top();
                output_details(ui, i, o, advanced, info.hw_encoder);
                let id = egui::Id::new("ausgang_zeigen");
                if ui.data(|d| d.get_temp::<usize>(id)) == Some(i) {
                    ui.data_mut(|d| d.remove::<usize>(id));
                    let r = egui::Rect::from_min_max(egui::pos2(ui.min_rect().left(), top), ui.min_rect().right_bottom());
                    ui.scroll_to_rect(r, Some(egui::Align::TOP));
                }
            }
            ui.add_space(8.0);
            egui::Grid::new("g_out_extra").num_columns(3).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                ui.label("");
                ui.label(RichText::new("einzeln senden über").strong());
                ui.label("");
                ui.end_row();
                let rows: [(&str, &str, &mut [bool; 2]); 2] = [
                    ("Kameras, Videoanrufe, Mikrofone, Uhr", "Jede Kamera, jeder Videoanruf-Gast, jedes Mikrofon und jede Uhr erscheint als eigene Quelle im Netzwerk", &mut s.net_inputs),
                    ("Ton-Ausgänge (Summe, Bus A, Bus B)", "Summe, Bus A und Bus B erscheinen als reine Ton-Quellen im Netzwerk", &mut s.net_audio_outs),
                ];
                for (label, tip, flags) in rows {
                    ui.label(RichText::new(label).strong());
                    ui.horizontal(|ui| {
                        for (k, name) in ["NDI", "OMT"].iter().enumerate() {
                            let why = info.net_avail[k];
                            let b = egui::Button::new(RichText::new(*name).strong()).min_size(vec2(44.0, 24.0)).fill(if flags[k] { Color32::from_rgb(40, 150, 90) } else { Color32::from_gray(55) });
                            let t = if why.is_empty() { tip.to_string() } else { why.to_string() };
                            if ui.add(b).on_hover_text(t).clicked() {
                                flags[k] = !flags[k];
                            }
                        }
                    });
                    ui.label("");
                    ui.end_row();
                }
                if advanced {
                    ui.label(RichText::new("Name im Netzwerk beginnt mit").strong());
                    ui.add(egui::TextEdit::singleline(&mut s.net_prefix).desired_width(160.0).hint_text("TakeDeck"));
                    ui.label("");
                    ui.end_row();
                }
            });
            if !info.net_extra.is_empty() {
                for st in info.net_extra.iter().take(12) {
                    ui.label(RichText::new(st).small());
                }
                if info.net_extra.len() > 12 {
                    ui.label(RichText::new(format!("… und {} weitere", info.net_extra.len() - 12)).small());
                }
            }
            ui.add_space(6.0);
            note(ui, "SRT – als Empfänger warten: srt://0.0.0.0:9000?mode=listener · zu einem Empfänger senden: srt://adresse:9000. OMT ist eingebaut. NDI braucht die kostenlose NDI-Laufzeit des Herstellers – TakeDeck lädt und installiert sie automatisch, sobald NDI eingeschaltet wird.");
            if !info.net_avail[0].is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("NDI: {}", info.net_avail[0])).small().color(Color32::from_rgb(240, 170, 80)));
                    if ui.button("NDI jetzt einrichten").on_hover_text("Lädt die kostenlose NDI-Laufzeit vom Hersteller und installiert sie (Windows fragt einmal um Erlaubnis)").clicked() {
                        req.install_ndi = true;
                    }
                });
            }
            ui.add_space(10.0);
            section(ui, "Multiansicht-Layouts");
            ui.horizontal(|ui| {
                for t in 0..2 {
                    let on = *info.mv_tab == t;
                    let b = egui::Button::new(RichText::new(format!("Multiansicht {}", t + 1)).strong()).fill(if on { Color32::from_rgb(60, 110, 200) } else { Color32::from_gray(50) }).corner_radius(12);
                    if ui.add(b).clicked() {
                        *info.mv_tab = t;
                    }
                }
            });
            ui.add_space(4.0);
            let mv = &mut s.multiviews[(*info.mv_tab).min(1)];
            ui.horizontal_wrapped(|ui| {
                for (k, name) in MV_LAYOUTS.iter().enumerate() {
                    let (resp, p) = ui.allocate_painter(vec2(92.0, 60.0), egui::Sense::click());
                    let on = mv.layout == k;
                    p.rect_filled(resp.rect, 8.0, if on { Color32::from_rgb(50, 90, 170) } else if resp.hovered() { Color32::from_gray(60) } else { Color32::from_gray(42) });
                    let inner = resp.rect.shrink(8.0);
                    if k == 7 {
                        p.text(inner.center(), egui::Align2::CENTER_CENTER, "automatisch", egui::FontId::proportional(12.0), Color32::from_gray(220));
                    }
                    for (r, what) in mv_tiles(k, inner, 16.0 / 9.0) {
                        let col = match what {
                            -1 => Color32::from_rgb(90, 200, 120),
                            -2 => Color32::from_rgb(230, 90, 80),
                            _ => Color32::from_gray(200),
                        };
                        p.rect_filled(r, 1.0, col.gamma_multiply(0.85));
                    }
                    if resp.on_hover_text(*name).clicked() {
                        mv.layout = k;
                    }
                }
            });
            ui.add_space(4.0);
            let n = mv_slots(mv.layout);
            if n > 0 {
                ui.label(RichText::new("Felder belegen (grün = Vorschau, rot = Sendung):").small());
                if mv.slots.len() < n {
                    mv.slots.resize(n, 0);
                }
                egui::Grid::new("g_mvslots").num_columns(4).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
                    for k in 0..n {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{:>2}", k + 1)).monospace());
                            let shown = if mv.slots[k] == 0 { "automatisch".to_string() } else { info.inputs.iter().find(|i| i.0 == mv.slots[k]).map_or("(fehlt)".to_string(), |i| i.1.clone()) };
                            egui::ComboBox::from_id_salt(("mvslot", k)).selected_text(shown).width(120.0).show_ui(ui, |ui| {
                                ui.selectable_value(&mut mv.slots[k], 0, "automatisch");
                                for (id, name) in info.inputs {
                                    ui.selectable_value(&mut mv.slots[k], *id, name);
                                }
                            });
                        });
                        if k % 4 == 3 {
                            ui.end_row();
                        }
                    }
                });
            } else {
                ui.label(RichText::new("Zeigt Vorschau, Sendung und alle Quellen – die Felder ordnen sich selbst an.").small());
            }
            ui.add_space(4.0);
            note(ui, "Eine Multiansicht zeigst du in einem Ausgabe-Fenster (Seite „Bild & Farben“ → „Zeigt: Multiansicht 1/2“) oder über Menü „Ansicht“.");
        }
        Page::Optionen => {
            grid(ui, "g_opt", |ui| {
                rlabel(ui, "Einblendungen erscheinen:");
                combo(ui, "ovan", &mut s.overlay_anim, &["Weich einblenden", "Von links hereinschieben", "Von unten hereinschieben", "Heranzoomen"], W);
                ui.end_row();
                rlabel(ui, "Dauer der Einblendung:");
                ui.add(egui::DragValue::new(&mut s.overlay_ms).range(50..=3000).suffix(" ms"));
                ui.end_row();
                for (k, sc) in s.stingers.iter_mut().enumerate().take(8) {
                    rlabel(ui, &format!("Stinger {}:", k + 1));
                    ui.horizontal(|ui| {
                        let shown = if sc.path.is_empty() { "(kein Video)".to_string() } else { sc.path.clone() };
                        ui.add_sized([230.0, 18.0], egui::Label::new(RichText::new(shown).small()).truncate());
                        {
                            let hit = ui.button("Wählen …").on_hover_text("Kurzes Video, am besten mit Transparenz (WebM/MOV) – läuft beim Übergang „Stinger-Video“ über den Wechsel").clicked();
                            if let Some(p) = crate::files::file(&format!("stinger{k}"), hit, "", ("Videos", &["webm", "mov", "mp4", "mkv", "avi", "gif"])) {
                                sc.path = p.to_string_lossy().to_string();
                            }
                        }
                        if !sc.path.is_empty() && ui.small_button("✖").clicked() {
                            sc.path.clear();
                        }
                        ui.add(egui::DragValue::new(&mut sc.cut_ms).range(0..=10000).prefix("Wechsel nach ").suffix(" ms"));
                    });
                    ui.end_row();
                }
                rlabel(ui, "„Senden“ nutzt:");
                combo(ui, "qp", &mut s.sendnow_slot, &["Übergang 1", "Übergang 2", "Übergang 3", "Übergang 4"], W);
                ui.end_row();
                rlabel(ui, "Nach dem Übergang:");
                ui.checkbox(&mut s.swap_after_transition, "Alte Ausgabe in die Vorschau legen");
                ui.end_row();
                rlabel(ui, "Doppelklick auf Quelle:");
                ui.checkbox(&mut s.doubleclick_sendnow, "Direkt auf Sendung schicken");
                ui.end_row();
                rlabel(ui, "Automatisch sichern:");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.autosave, "alle");
                    ui.add_enabled(s.autosave, egui::DragValue::new(&mut s.autosave_min).range(1..=60).suffix(" min"));
                });
                ui.end_row();
                rlabel(ui, "Beim Start:");
                ui.checkbox(&mut s.open_last_project, "Zuletzt automatisch gesichertes Projekt laden");
                ui.end_row();
            });
            ui.add_space(8.0);
            note(ui, &format!("Automatische Sicherung: {}", config_dir().join("autosave.takedeck").display()));
        }
        Page::Leistung => {
            grid(ui, "g_perf", |ui| {
                rlabel(ui, "Bildrate der Oberfläche:");
                let r: Vec<&str> = UI_RATES.iter().map(|f| f.0).collect();
                combo(ui, "uir", &mut s.ui_rate, &r, W);
                ui.end_row();
                rlabel(ui, "Kacheln:");
                ui.checkbox(&mut s.live_thumbnails, "Bewegte Vorschaubilder in den Quellen");
                ui.end_row();
                if advanced {
                    rlabel(ui, "Grafikkarte:");
                    ui.checkbox(&mut s.gpu, "Grafikkarte zum Zeichnen nutzen (immer an)");
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            note(ui, "Weniger Bilder pro Sekunde und stehende Vorschaubilder entlasten schwache Rechner.");
        }
        Page::Decoder => {
            grid(ui, "g_dec", |ui| {
                rlabel(ui, "Hardware-Decoder:");
                ui.checkbox(&mut s.hw_decoder, "Videos und Streams mit der Grafikkarte entschlüsseln");
                ui.end_row();
                rlabel(ui, "Zeilensprung entfernen:");
                combo(ui, "deint", &mut s.deinterlace, &DEINTERLACE, W);
                ui.end_row();
            });
            ui.add_space(8.0);
            note(ui, "Gilt für Videodateien, Kameras, Bildschirm und Netzwerk-Streams; laufende Quellen starten dafür kurz neu. Zeilensprung wird nur bei Halbbild-Material entfernt.");
        }
        Page::Recorder => {
            note(ui, "Zwei Aufnahmen können gleichzeitig laufen (z. B. eine fürs Archiv, eine für den Schnitt). Der Knopf „Aufnahme“ startet beide; Aufnahme 2 nur, wenn eingeschaltet.");
            ui.add_space(6.0);
            grid(ui, "g_rec0", |ui| {
                rlabel(ui, "Speicherort:");
                ui.horizontal(|ui| {
                    let shown = if s.rec_folder.is_empty() { "Videos\\TakeDeck bzw. Bilder\\TakeDeck (Standard)".to_string() } else { s.rec_folder.clone() };
                    ui.add_sized([300.0, 18.0], egui::Label::new(shown).truncate()).on_hover_text(&s.rec_folder);
                    if ui.button("Ordner wählen …").clicked() {
                        req.pick_rec_folder = true;
                    }
                    if !s.rec_folder.is_empty() && ui.button("Standard").clicked() {
                        s.rec_folder.clear();
                    }
                });
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for t in 0..2 {
                    let on = *info.rec_tab == t;
                    let b = egui::Button::new(RichText::new(format!("Aufnahme {}", t + 1)).strong()).fill(if on { Color32::from_rgb(60, 110, 200) } else { Color32::from_gray(50) }).corner_radius(12);
                    if ui.add(b).clicked() {
                        *info.rec_tab = t;
                    }
                }
            });
            ui.add_space(4.0);
            let t = (*info.rec_tab).min(1);
            let r = &mut s.recs[t];
            grid(ui, "g_rec1", |ui| {
                if t == 1 {
                    rlabel(ui, "Aufnahme 2:");
                    ui.checkbox(&mut r.on, "mit dem Aufnahme-Knopf mitstarten");
                    ui.end_row();
                }
                rlabel(ui, "Bild von:");
                combo(ui, &format!("rsrc{t}"), &mut r.source, &REC_SOURCES, W);
                ui.end_row();
                rlabel(ui, "Dateiart:");
                combo(ui, &format!("rkind{t}"), &mut r.kind, &REC_KINDS, W);
                ui.end_row();
                rlabel(ui, "Dateiname:");
                ui.add(egui::TextEdit::singleline(&mut r.name).desired_width(W)).on_hover_text("{datum} und {zeit} werden ersetzt");
                ui.end_row();
                if r.kind == 6 {
                    rlabel(ui, "ffmpeg-Ausgabe:");
                    ui.add(egui::TextEdit::multiline(&mut r.custom).desired_rows(2).desired_width(W + 120.0).font(egui::TextStyle::Monospace));
                    ui.end_row();
                    rlabel(ui, "Dateiendung:");
                    ui.add(egui::TextEdit::singleline(&mut r.custom_ext).desired_width(80.0));
                    ui.end_row();
                } else {
                    rlabel(ui, "Größe:");
                    let mut sizes: Vec<&str> = vec!["wie die Sendung"];
                    sizes.extend(OUTPUT_SIZES.iter().map(|o| o.0));
                    combo(ui, &format!("rsize{t}"), &mut r.size, &sizes, W);
                    ui.end_row();
                    rlabel(ui, "Bildrate:");
                    let mut rates: Vec<&str> = vec!["wie die Sendung"];
                    rates.extend(FRAME_RATES.iter().map(|f| f.0));
                    combo(ui, &format!("rrate{t}"), &mut r.rate, &rates, W);
                    ui.end_row();
                    if !matches!(r.kind, 2 | 3) {
                        rlabel(ui, "Datenrate:");
                        ui.add(egui::DragValue::new(&mut r.mbps).range(1..=200).suffix(" Mbit/s"));
                        ui.end_row();
                    }
                    if matches!(r.kind, 0 | 5) {
                        rlabel(ui, "Profil:");
                        combo(ui, &format!("rprof{t}"), &mut r.profile, &REC_PROFILES, W);
                        ui.end_row();
                    }
                    if matches!(r.kind, 0 | 1 | 5) {
                        rlabel(ui, "Grafikkarte:");
                        ui.vertical(|ui| {
                            ui.checkbox(&mut r.hw, "Grafikkarten-Encoder verwenden (entlastet den Prozessor)");
                            if r.hw {
                                ui.label(RichText::new(info.hw_encoder).small().color(Color32::from_gray(160)));
                            }
                        });
                        ui.end_row();
                    }
                    if r.kind == 7 {
                        rlabel(ui, "Live im Netzwerk:");
                        ui.vertical(|ui| {
                            ui.add(egui::DragValue::new(&mut r.stream_port).range(1024..=65535).prefix("Anschluss "));
                            let url = format!("http://{}:{}/", info.ip, r.stream_port);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&url).monospace());
                                if ui.small_button("Kopieren").clicked() {
                                    ui.ctx().copy_text(url.clone());
                                }
                            });
                            ui.label(RichText::new("Während der Aufnahme können andere Rechner diese Adresse in VLC oder dem Windows Media Player öffnen und live zuschauen.").small());
                        });
                        ui.end_row();
                    }
                    if advanced && matches!(r.kind, 0 | 1 | 5) {
                        rlabel(ui, "Tempo des Encoders:");
                        combo(ui, &format!("rspeed{t}"), &mut r.speed, &REC_SPEEDS, W);
                        ui.end_row();
                        rlabel(ui, "Vollbild alle:");
                        ui.add(egui::DragValue::new(&mut r.gop_secs).range(1..=10).suffix(" s")).on_hover_text("Abstand der Schlüsselbilder – kleiner = leichter zu schneiden, größer = kleinere Datei");
                        ui.end_row();
                    }
                    if matches!(r.kind, 0 | 1) {
                        rlabel(ui, "Absturzsicher:");
                        ui.checkbox(&mut r.safe, "Datei bleibt lesbar, auch wenn der Rechner abstürzt");
                        ui.end_row();
                    }
                }
                rlabel(ui, "Ton:");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut r.audio, "");
                    ui.add_enabled_ui(r.audio, |ui| combo(ui, &format!("raud{t}"), &mut r.audio_src, &REC_AUDIO, 180.0));
                });
                ui.end_row();
                if r.audio {
                    rlabel(ui, "Ton verschieben:");
                    ui.add(egui::DragValue::new(&mut r.audio_delay_ms).range(-2000..=2000).suffix(" ms")).on_hover_text("Positiv = Ton kommt später (wenn er dem Bild vorauseilt)");
                    ui.end_row();
                    if r.kind != 6 && !matches!(r.kind, 2 | 3) {
                        rlabel(ui, "Ton-Datenrate:");
                        egui::ComboBox::from_id_salt(format!("rakb{t}")).selected_text(format!("{} kbit/s", r.audio_kbps)).width(120.0).show_ui(ui, |ui| {
                            for k in [96u32, 128, 160, 192, 256, 320, 384] {
                                ui.selectable_value(&mut r.audio_kbps, k, format!("{k} kbit/s"));
                            }
                        });
                        ui.end_row();
                    }
                }
                if r.kind != 7 {
                    rlabel(ui, "Neue Datei alle:");
                    ui.add(egui::DragValue::new(&mut r.split_min).range(0..=600).suffix(" min (0 = nie)"));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            grid(ui, "g_rec2", |ui| {
                rlabel(ui, "Nur Ton:");
                ui.label(RichText::new("Im Menü „Sendung“ → „Nur Ton aufnehmen (WAV)“").small());
                ui.end_row();
                rlabel(ui, "Momentaufnahme:");
                ui.checkbox(&mut s.snapshot_full_size, "In voller Sendungs-Auflösung speichern");
                ui.end_row();
                if advanced {
                    rlabel(ui, "Videowerkzeug (ffmpeg)");
                    ui.add(egui::TextEdit::singleline(&mut s.ffmpeg_path).desired_width(W).hint_text("leer = automatisch suchen"));
                    ui.end_row();
                }
            });
        }
        Page::ExternerOutput => {
            note(ui, "Ausgabe auf Bildschirme, Beamer und Ausgabekarten: Die meisten Karten (z. B. für SDI oder HDMI) erscheinen in Windows als weiterer Bildschirm. Dort legst du ein Ausgabe-Fenster im Vollbild ab (Seite „Bild & Farben“ → Ausgabe-Fenster A/B, Menü „Ansicht“). Alternativ geht das Bild per Netzwerk-Ausgang (SRT) an Geräte im Netzwerk.");
            ui.add_space(8.0);
            grid(ui, "g_ext", |ui| {
                rlabel(ui, "Ausgabe-Fenster B zeigt:");
                combo(ui, "exts", &mut s.fullscreen[1].source, &OUT_SOURCES, W);
                ui.end_row();
                rlabel(ui, "auf:");
                combo(ui, "extd", &mut s.fullscreen[1].display, &DISPLAYS, W);
                ui.end_row();
            });
        }
        Page::Audio => {
            grid(ui, "g_aud", |ui| {
                rlabel(ui, "Mithören:");
                ui.checkbox(&mut s.monitor_on, "Summe über Lautsprecher / Kopfhörer hören");
                ui.end_row();
                rlabel(ui, "Mithör-Lautstärke:");
                ui.add(egui::Slider::new(&mut s.monitor_volume, 0.0..=1.0).show_value(false));
                ui.end_row();
                rlabel(ui, "Abhör-Gerät:");
                let shown = if s.monitor_device.is_empty() { "Windows-Standard".to_string() } else { s.monitor_device.clone() };
                egui::ComboBox::from_id_salt("adev").selected_text(shown).width(W).show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.monitor_device, String::new(), "Windows-Standard");
                    for d in info.audio_outs {
                        ui.selectable_value(&mut s.monitor_device, d.clone(), d.as_str());
                    }
                });
                ui.end_row();
                rlabel(ui, "Neue Videos:");
                ui.checkbox(&mut s.audio_follow_default, "Ton folgt der Sendung (Auto)");
                ui.end_row();
                if advanced {
                    rlabel(ui, "Rücklauf der Pegelanzeige:");
                    ui.add(egui::Slider::new(&mut s.meter_falloff, 0.3..=4.0).suffix(" /s"));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            note(ui, "Ton kommt aus Videodateien, Mikrofonen (+ Quelle → Kamera / Mikrofon) und dem Testton. Gemischt wird mit 48 kHz Stereo; die Summe geht in Aufnahme und Livestream.");
            crate::asio::ui(ui);
            if !info.monitor_status.is_empty() {
                ui.colored_label(Color32::from_rgb(240, 130, 130), info.monitor_status);
            }
        }
        Page::AudioOutputs => {
            note(ui, "Ton-Wege: Neben der Summe gibt es die Busse A bis G – z. B. für einen Rückkanal ohne eigene Stimme, eine Saal-Beschallung oder Übersetzungen. Welche Quelle auf welchen Bus geht, stellst du bei der Quelle ein (⚙ → Ton) oder in der Bus-Verwaltung (Extras).");
            ui.add_space(6.0);
            grid(ui, "g_aout", |ui| {
                rlabel(ui, "Summe:");
                ui.label("geht zum Abhör-Gerät (Seite „Ton“), in Aufnahme und Livestream");
                ui.end_row();
                s.bus_devices.resize(crate::audio::N_BUS, String::new());
                for k in 0..crate::audio::N_BUS {
                    rlabel(ui, &format!("{}:", crate::audio::BUS_NAMES[k]));
                    let shown = if s.bus_devices[k].is_empty() { "aus".to_string() } else { s.bus_devices[k].clone() };
                    egui::ComboBox::from_id_salt(("busdev", k)).selected_text(shown).width(W).show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.bus_devices[k], String::new(), "aus");
                        for d in info.audio_outs {
                            ui.selectable_value(&mut s.bus_devices[k], d.clone(), d.as_str());
                        }
                    });
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            crate::asio::ui(ui);
            if !info.monitor_status.is_empty() {
                ui.colored_label(Color32::from_rgb(240, 130, 130), info.monitor_status);
            }
        }
        Page::WebController => {
            note(ui, "Steuern per Handy, Tablet oder zweitem Rechner im selben Netzwerk: Adresse im Browser öffnen. Unter /tally zeigt ein Handy als Signallicht, ob seine Kamera auf Sendung ist. Befehle von außen: /api/cmd?c=Sendung%202");
            ui.add_space(6.0);
            grid(ui, "g_web", |ui| {
                rlabel(ui, "Web-Controller:");
                ui.checkbox(&mut s.web_enabled, "Fernsteuerung über den Browser erlauben");
                ui.end_row();
                rlabel(ui, "Port:");
                ui.add(egui::DragValue::new(&mut s.web_port).range(1024..=65535));
                ui.end_row();
                rlabel(ui, "Passwort:");
                ui.add(egui::TextEdit::singleline(&mut s.web_password).password(true).desired_width(W));
                ui.end_row();
                rlabel(ui, "Adresse:");
                let url = format!("http://{}:{}", info.ip, s.web_port);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&url).monospace());
                    if ui.small_button("Kopieren").clicked() {
                        ui.ctx().copy_text(url.clone());
                    }
                });
                ui.end_row();
                rlabel(ui, "Signallicht:");
                ui.label(RichText::new(format!("{url}/tally")).monospace());
                ui.end_row();
                rlabel(ui, "Text-Steuerung:");
                ui.horizontal(|ui| {
                    let mut on = s.line_port > 0;
                    if ui.checkbox(&mut on, "für Tastenpulte und eigene Programme").on_hover_text("Eine Zeile je Befehl über eine Netzwerk-Verbindung (TCP). ABO meldet jede Änderung von selbst, ZUSTAND gibt alles als JSON aus.").changed() {
                        s.line_port = if on { 8089 } else { 0 };
                    }
                    if on {
                        ui.label("Port");
                        ui.add(egui::DragValue::new(&mut s.line_port).range(1024..=65535));
                    }
                });
                ui.end_row();
                if !info.web_error.is_empty() {
                    rlabel(ui, "Problem:");
                    ui.colored_label(Color32::from_rgb(240, 130, 130), info.web_error);
                    ui.end_row();
                }
            });
            ui.add_space(14.0);
            ui.label(RichText::new("Videoanruf-Gäste").strong());
            note(ui, "Gäste machen ohne eigenes Programm mit: Sie öffnen ihren Link im Browser (Chrome, Edge, Firefox, Safari), erlauben Kamera und Mikrofon und sind dann als Quelle „Videoanruf“ im Mischpult. Sie sehen die Sendung und hören alles außer sich selbst. Beim ersten Öffnen warnt der Browser vor dem Zertifikat – dort „Erweitert → Trotzdem fortfahren“ wählen. Für Gäste außerhalb des eigenen Netzwerks muss der Anschluss im Router weitergeleitet werden.");
            ui.add_space(6.0);
            grid(ui, "g_guest", |ui| {
                rlabel(ui, "Videoanruf:");
                ui.checkbox(&mut s.guest_enabled, "Gäste über den Browser zulassen");
                ui.end_row();
                rlabel(ui, "Anschluss (Port):");
                ui.add(egui::DragValue::new(&mut s.guest_port).range(1024..=65535));
                ui.end_row();
                rlabel(ui, "Kennwort:");
                ui.add(egui::TextEdit::singleline(&mut s.guest_password).password(true).desired_width(W).hint_text("ohne Kennwort"));
                ui.end_row();
                for k in 0..4usize {
                    rlabel(ui, &format!("Gast {}:", k + 1));
                    let mut url = format!("https://{}:{}/?gast={}", info.ip, s.guest_port, k + 1);
                    if !s.guest_password.is_empty() {
                        url.push_str(&format!("&pw={}", crate::web::url_encode(&s.guest_password)));
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&url).monospace());
                        if ui.small_button("Kopieren").clicked() {
                            ui.ctx().copy_text(url.clone());
                        }
                        if info.guests_live[k] {
                            ui.colored_label(Color32::from_rgb(110, 210, 140), "● verbunden");
                        } else if s.guest_enabled {
                            ui.weak("wartet");
                        }
                    });
                    ui.end_row();
                }
                if !info.guest_error.is_empty() {
                    rlabel(ui, "Problem:");
                    ui.colored_label(Color32::from_rgb(240, 130, 130), info.guest_error);
                    ui.end_row();
                }
            });
        }
        Page::Tally => {
            grid(ui, "g_tally", |ui| {
                rlabel(ui, "Rahmen der Quellen:");
                ui.checkbox(&mut s.tally_borders, "Quellen auf Sendung farbig umranden");
                ui.end_row();
                rlabel(ui, "Vorschau:");
                ui.checkbox(&mut s.tally_preview, "Auch die Quelle in der Vorschau markieren");
                ui.end_row();
                rlabel(ui, "Tally-Lichter:");
                combo(ui, "tallyhw", &mut s.tally_hw, &TALLY_HW, W);
                ui.end_row();
            });
            ui.add_space(8.0);
            note(ui, "Die Farben stellst du unter „Darstellung“ ein. Als Signallicht für Kameraleute dient jedes Handy: unter „Fernsteuerung“ die Adresse mit /tally öffnen.");
        }
        Page::Tastenkuerzel => {
            note(ui, "„Ändern“ klicken und dann die gewünschte Taste drücken – auch zusammen mit Strg, Umschalt oder Alt. „Eigener Befehl“ kann alles, was Abläufe können.");
            ui.add_space(6.0);
            let mut remove = None;
            let acts = ShortAction::all();
            egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                egui::Grid::new("g_keys").num_columns(5).striped(true).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                    ui.label(RichText::new("Taste").strong());
                    ui.label(RichText::new("Funktion").strong());
                    ui.label("");
                    ui.label("");
                    ui.label("");
                    ui.end_row();
                    for (i, sc) in s.shortcuts.iter_mut().enumerate() {
                        let k = if info.capturing == Some(i) { "Taste drücken …".to_string() } else { key_label(&sc.key) };
                        ui.label(RichText::new(k).monospace().strong());
                        egui::ComboBox::from_id_salt(("scact", i))
                            .selected_text(sc.action.label())
                            .width(280.0)
                            .show_ui(ui, |ui| {
                                for a in &acts {
                                    ui.selectable_value(&mut sc.action, *a, a.label());
                                }
                            });
                        command_field(ui, sc.action, &mut sc.cmd);
                        if ui.button("Ändern").clicked() {
                            req.capture_key = Some(i);
                        }
                        if ui.button("✖").on_hover_text("Löschen").clicked() {
                            remove = Some(i);
                        }
                        ui.end_row();
                    }
                });
            });
            if let Some(i) = remove {
                s.shortcuts.remove(i);
            }
            ui.add_space(6.0);
            if ui.button("+ Neues Tastenkürzel").clicked() {
                s.shortcuts.push(Shortcut { key: String::new(), action: ShortAction::Cut, cmd: String::new() });
                req.capture_key = Some(s.shortcuts.len() - 1);
            }
        }
        Page::Midi => {
            note(ui, "Ein MIDI-Pult (z. B. Tasten- oder Reglerpult per USB) kann TakeDeck bedienen. Gerät wählen, eine Zeile anlegen, „Anlernen“ klicken und dann die Taste am Pult drücken.");
            ui.add_space(6.0);
            egui::Grid::new("g_midi").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
                rlabel(ui, "MIDI-Gerät:");
                let sel = if s.midi_device.is_empty() { "– keins –".to_string() } else { s.midi_device.clone() };
                egui::ComboBox::from_id_salt("midi_dev").selected_text(sel).width(W).show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.midi_device, String::new(), "– keins –");
                    for p in info.midi_ports {
                        ui.selectable_value(&mut s.midi_device, p.clone(), p);
                    }
                });
                ui.end_row();
                rlabel(ui, "Zustand:");
                if info.midi_status.is_empty() {
                    ui.label(RichText::new(if s.midi_device.is_empty() { "kein Gerät gewählt" } else { "verbunden" }).color(Color32::from_gray(170)));
                } else {
                    ui.label(RichText::new(info.midi_status).color(Color32::from_rgb(240, 170, 80)));
                }
                ui.end_row();
                if info.midi_ports.is_empty() {
                    rlabel(ui, "");
                    ui.label(RichText::new("Windows meldet gerade kein MIDI-Gerät.").color(Color32::from_gray(150)));
                    ui.end_row();
                }
                rlabel(ui, "Lämpchen:");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.midi_lamps, "Tasten am Pult leuchten lassen").on_hover_text("Eine Taste leuchtet, solange ihre Funktion an ist: Quelle in der Vorschau oder auf Sendung, Einblendung, Aufnahme, Stream, Schwarzblende …");
                });
                ui.end_row();
                if s.midi_lamps {
                    rlabel(ui, "Werte:");
                    ui.horizontal(|ui| {
                        for (k, t) in ["aus ", "an ", "auf Sendung "].iter().enumerate() {
                            ui.add(egui::DragValue::new(&mut s.midi_lamp[k]).range(0..=127).prefix(*t)).on_hover_text("0 bis 127. Bei Pulten mit farbigen Tasten steht jeder Wert für eine Farbe – welche, sagt die Anleitung des Pults.");
                        }
                    });
                    ui.end_row();
                }
                for (label, slot, value) in [("Überblend-Hebel:", usize::MAX, s.midi_tbar), ("Summen-Lautstärke:", usize::MAX - 1, s.midi_master)] {
                    rlabel(ui, label);
                    ui.horizontal(|ui| {
                        let t = if info.midi_learning == Some(slot) { "Regler bewegen …".to_string() } else { crate::midi::key_label(value) };
                        ui.label(RichText::new(t).monospace().strong());
                        if ui.button("Anlernen").clicked() {
                            req.midi_learn = Some(slot);
                        }
                        if value != 0 && ui.button("✖").on_hover_text("Nicht mehr verwenden").clicked() {
                            if slot == usize::MAX {
                                s.midi_tbar = 0;
                            } else {
                                s.midi_master = 0;
                            }
                        }
                    });
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            let mut remove = None;
            let acts = ShortAction::all();
            egui::Grid::new("g_midimap").num_columns(5).striped(true).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                ui.label(RichText::new("Taste am Pult").strong());
                ui.label(RichText::new("Funktion").strong());
                ui.label("");
                ui.label("");
                ui.label("");
                ui.end_row();
                for (i, m) in s.midi_map.iter_mut().enumerate() {
                    let k = if info.midi_learning == Some(i) { "Taste drücken …".to_string() } else { crate::midi::key_label(m.key) };
                    ui.label(RichText::new(k).monospace().strong());
                    egui::ComboBox::from_id_salt(("midiact", i)).selected_text(m.action.label()).width(280.0).show_ui(ui, |ui| {
                        for a in &acts {
                            ui.selectable_value(&mut m.action, *a, a.label());
                        }
                    });
                    command_field(ui, m.action, &mut m.cmd);
                    if ui.button("Anlernen").clicked() {
                        req.midi_learn = Some(i);
                    }
                    if ui.button("✖").on_hover_text("Löschen").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
            if let Some(i) = remove {
                s.midi_map.remove(i);
            }
            ui.add_space(6.0);
            if ui.button("+ Neue Pult-Taste").clicked() {
                s.midi_map.push(MidiMap { key: 0, action: ShortAction::Cut, cmd: String::new() });
                req.midi_learn = Some(s.midi_map.len() - 1);
            }
        }
        Page::Activators => {
            note(ui, "Automatik-Regeln lösen selbst etwas aus, wenn etwas passiert – z. B. Bauchbinde einblenden, sobald Kamera 1 auf Sendung geht.");
            ui.add_space(6.0);
            let mut remove = None;
            let script_names: Vec<String> = s.scripts.iter().enumerate().map(|(i, sc)| format!("{}  {}", i + 1, sc.name)).collect();
            egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                for (i, a) in s.activators.iter_mut().enumerate() {
                    egui::Frame::new().fill(Color32::from_gray(40)).corner_radius(3).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Wenn");
                            combo(ui, &format!("aev{i}"), &mut a.event, &ACT_EVENTS, 190.0);
                            if event_has_input(a.event) {
                                input_combo(ui, ("ain", i), &mut a.input, info.inputs, "beliebige Quelle", 140.0);
                            }
                            if ui.button("✖").on_hover_text("Löschen").clicked() {
                                remove = Some(i);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("dann");
                            combo(ui, &format!("aact{i}"), &mut a.action, &ACT_ACTIONS, 190.0);
                            match a.action {
                                0 => {
                                    combo(ui, &format!("an{i}"), &mut a.n, &OVERLAY_NAMES, 110.0);
                                    ui.label("mit");
                                    input_combo(ui, ("at", i), &mut a.target, info.inputs, "(wählen)", 140.0);
                                }
                                1 => combo(ui, &format!("an{i}"), &mut a.n, &OVERLAY_NAMES, 110.0),
                                4 => {
                                    let names: Vec<&str> = script_names.iter().map(|s| s.as_str()).collect();
                                    combo(ui, &format!("an{i}"), &mut a.n, &names, 160.0);
                                }
                                12 => {
                                    ui.add(egui::TextEdit::singleline(&mut a.cmd).desired_width(260.0).hint_text(CMD_HINT)).on_hover_text(CMD_TIP);
                                }
                                5..=9 => input_combo(ui, ("at", i), &mut a.target, info.inputs, "(wählen)", 140.0),
                                _ => {}
                            }
                        });
                    });
                }
            });
            if let Some(i) = remove {
                s.activators.remove(i);
            }
            ui.add_space(6.0);
            if ui.button("+ Neue Regel").clicked() {
                s.activators.push(Activator::default());
            }
        }
        Page::Skripte => {
            note(ui, "Ein Ablauf führt Befehle nacheinander aus, einen pro Zeile. Mehrere Abläufe können gleichzeitig laufen. N ist die Nummer der Quelle oder ihr Name in Anführungszeichen.");
            egui::CollapsingHeader::new("Alle Befehle").id_salt("allcmds").show(ui, |ui| {
                ui.label(RichText::new("Klick kopiert den Befehl.").small().color(Color32::from_gray(160)));
                egui::ScrollArea::vertical().id_salt("cmdscroll").max_height(190.0).show(ui, |ui| {
                    egui::Grid::new("g_cmds").num_columns(2).striped(true).spacing(vec2(14.0, 4.0)).show(ui, |ui| {
                        for (c, what) in COMMANDS {
                            if ui.add(egui::Button::new(RichText::new(c).monospace().size(12.0)).frame(false)).on_hover_text("Klick kopiert").clicked() {
                                ui.ctx().copy_text(c.to_string());
                            }
                            ui.label(RichText::new(what).size(12.0));
                            ui.end_row();
                        }
                    });
                });
            });
            ui.add_space(6.0);
            let sel = info.script_sel;
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    egui::ScrollArea::vertical().id_salt("scrl").max_height(260.0).show(ui, |ui| {
                        for (i, sc) in s.scripts.iter().enumerate() {
                            let label = format!("{}  {}", i + 1, if sc.name.is_empty() { "(ohne Namen)" } else { &sc.name });
                            if ui.selectable_label(*sel == i, label).clicked() {
                                *sel = i;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("+ Neu").clicked() {
                            s.scripts.push(Script { name: format!("Ablauf {}", s.scripts.len() + 1), text: String::new() });
                            *sel = s.scripts.len() - 1;
                        }
                        if !s.scripts.is_empty() && ui.button("Löschen").clicked() {
                            s.scripts.remove((*sel).min(s.scripts.len() - 1));
                            *sel = sel.saturating_sub(1);
                        }
                    });
                });
                ui.separator();
                ui.vertical(|ui| {
                    if let Some(sc) = s.scripts.get_mut(*sel) {
                        ui.horizontal(|ui| {
                            ui.label("Name:");
                            ui.add(egui::TextEdit::singleline(&mut sc.name).desired_width(240.0));
                        });
                        ui.add(
                            egui::TextEdit::multiline(&mut sc.text)
                                .code_editor()
                                .desired_rows(9)
                                .desired_width(f32::INFINITY),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("▶ Starten").on_hover_text("Startet den Ablauf mit dem Stand in diesem Fenster").clicked() {
                                req.run_script = Some(*sel);
                            }
                            if info.script_running.is_some() && ui.button("Stoppen").clicked() {
                                req.stop_script = true;
                            }
                            if let Some(r) = &info.script_running {
                                ui.add(egui::Spinner::new());
                                ui.label(format!("läuft: {r}"));
                            }
                        });
                    } else {
                        ui.label("Noch kein Ablauf. Mit „+ Neu“ anlegen.");
                    }
                });
            });
        }
        Page::Warnungen => {
            grid(ui, "g_warn", |ui| {
                rlabel(ui, "Beim Beenden:");
                ui.checkbox(&mut s.warn_close_recording, "Warnen, wenn Aufnahme oder Stream laufen");
                ui.end_row();
                rlabel(ui, "Beim Entfernen:");
                ui.checkbox(&mut s.warn_remove_live, "Warnen, wenn die Quelle gerade auf Sendung ist");
                ui.end_row();
                rlabel(ui, "Speicherplatz:");
                ui.checkbox(&mut s.warn_disk, "Warnen bei wenig freiem Speicher am Aufnahme-Ort");
                ui.end_row();
                rlabel(ui, "Ausgelassene Bilder:");
                ui.checkbox(&mut s.warn_dropped, "Warnen, wenn Aufnahme/Stream Bilder wiederholen müssen");
                ui.end_row();
            });
        }
        Page::Ueber => {
            ui.add_space(10.0);
            ui.label(RichText::new("TakeDeck").size(26.0).strong().color(Color32::from_rgb(120, 180, 255)));
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.add_space(8.0);
            ui.label(format!("Eigener Live-Bildmischer: Kameras, Mikrofone, Video- und Musikdateien, Bildschirm, bewegte Webseiten mit Ton, Netzwerk-Streams, Bilder, Diashow, Titel, Laufschrift, Countdown, Bild-im-Bild · {} Übergänge und 8 Stinger · 8 Einblendungen · Wiederholung mit mehreren Kameras und Zeitlupe · Greenscreen, Farbkorrektur und Farbtabellen (LUT) · Tonmischer mit 7 Bussen, Rauschsperre, Kompressor, Lärmunterdrückung und Lautheitsmessung, VST3-Effekte, ASIO · Messgeräte für Bild und Ton · Aufnahme, Mehrfach-Aufnahme, Livestream an 5 Ziele, 8 Ausgänge (SDI-Karte, NDI, OMT, SRT), virtuelle Kamera · Fernsteuerung und Signallicht im Browser, Text-Steuerung, MIDI mit Lämpchen · Schwenkkameras (VISCA) · Abläufe mit Bedingungen, Automatik-Regeln, Ablaufliste.", crate::mixer::trans_count()));
            ui.label("Gebaut mit Rust und egui.");
            ui.add_space(8.0);
            note(ui, &format!("Einstellungen liegen in: {}", Settings::file().display()));
        }
    }
}

const CMD_HINT: &str = "z. B. Vorschau 2; Übergang Würfel 800";
const CMD_TIP: &str = "Ein oder mehrere Befehle, getrennt durch „;“. Alle Befehle stehen unter Einstellungen → Abläufe.";

fn command_field(ui: &mut egui::Ui, action: ShortAction, cmd: &mut String) {
    if action == ShortAction::Command {
        ui.add(egui::TextEdit::singleline(cmd).desired_width(230.0).min_size(vec2(230.0, 0.0)).hint_text(CMD_HINT)).on_hover_text(CMD_TIP);
    } else {
        ui.label("");
    }
}

/// All commands: how they are written and what they do.
pub const COMMANDS: [(&str, &str); 47] = [
    ("Schnitt", "Vorschau hart auf Sendung schneiden"),
    ("Übergang 1–4", "eingestellten Übergang starten (wartet, bis er fertig ist)"),
    ("Übergang ART [MS]", "bestimmten Übergang starten, z. B. Übergang Würfel 800"),
    ("Hebel PROZENT", "Überblend-Hebel stellen (100 = umgeschaltet)"),
    ("Vorschau N", "Quelle in die Vorschau (auch: Vorschau weiter / zurück)"),
    ("Sendung N", "Quelle sofort auf Sendung"),
    ("Einblendung 1–8 N", "Quelle einblenden; Einblendung 1 aus nimmt sie heraus"),
    ("Einblendungen aus", "alle Einblendungen herausnehmen"),
    ("Schwarzblende [an/aus]", "auf Schwarz blenden und zurück"),
    ("Aufnahme [an/aus]", "Aufnahme starten / beenden"),
    ("Stream [an/aus]", "Livestream starten / beenden"),
    ("Mehrfach", "Mehrfach-Aufnahme starten / beenden"),
    ("Momentaufnahme", "Bild der Sendung speichern"),
    ("Ausgabefenster 1–2 [an/aus]", "Vollbild-Ausgabe schalten"),
    ("Video N play/pause/umschalten/anfang", "Video steuern"),
    ("Video N sprung SEK", "an eine Stelle springen"),
    ("Liste N weiter/zurück", "nächstes Video, Bild oder Namen zeigen"),
    ("Standbild N [an/aus]", "Bild der Quelle anhalten"),
    ("Countdown N start/stopp/zurück", "Countdown steuern"),
    ("Text N NEUER TEXT", "Text eines Titels setzen (eigene Titel: Zeile 1 | Zeile 2)"),
    ("Feld N NR TEXT", "nur Zeile NR eines Titels setzen"),
    ("Zähler N +1 [NR]", "Punktestand in Zeile NR ändern; Zähler N 0 setzt auf 0"),
    ("Umbenennen N NAME", "Quelle umbenennen"),
    ("Bild N zoom PROZENT [MS]", "Bildgröße; mit MS als weiche Fahrt"),
    ("Bild N x/y PROZENT [MS]", "Bild verschieben"),
    ("Bild N drehung GRAD [MS]", "Bild drehen"),
    ("Bild N helligkeit/kontrast/sättigung/gamma/farbton WERT", "Farbe ändern"),
    ("Bild N zurück", "Größe, Lage und Farbe zurücksetzen"),
    ("Lautstärke N PROZENT", "Regler einer Quelle"),
    ("Tonblende N PROZENT MS", "Regler langsam bewegen"),
    ("Summe PROZENT", "Summenregler"),
    ("Ton N an/aus/auto", "Ton einer Quelle schalten"),
    ("Vorhören N [an/aus]", "Quelle auf dem Kopfhörer abhören"),
    ("Wiederholung", "Wiederholung zeigen (weitere: anfang, ende, letzte SEK, kamera N, tempo PROZENT)"),
    ("Mischung N schnitt/blende/vorschau Q/sendung Q", "zusätzliche Bildmischung steuern"),
    ("Kamera N position P", "Schwenkkamera auf Position fahren (auch speichern P, grundstellung)"),
    ("Daten K weiter/zurück/zeile Z/neu", "Datenquelle weiterschalten"),
    ("Ablaufliste [N/weiter/zurück]", "Ablaufliste starten, weiterschalten"),
    ("Ablauf NAME", "anderen Ablauf starten; Ablauf stopp [NAME] beendet"),
    ("Meldung TEXT", "Hinweis im Programm zeigen"),
    ("Warten MS", "so viele Millisekunden warten"),
    ("Setze NAME = WERT", "Wert merken; auch Setze NAME + 1. Mit {NAME} einsetzen"),
    ("Wenn A = B … Sonst … Ende", "nur ausführen, wenn es stimmt (=, !=, <, >, <=, >=, enthält, und, oder)"),
    ("Wiederhole 5 … Ende", "mehrmals ausführen; Wiederhole immer läuft bis zum Stopp"),
    ("Solange A < B … Ende", "wiederholen, solange es stimmt"),
    ("Abbruch / Schluss", "Wiederholung verlassen / Ablauf beenden"),
    ("{sendung} {vorschau} {aufnahme} {stream} {uhr} {rest N} {text N NR} {zufall 1 6}", "Werte des Programms, überall einsetzbar"),
];

pub fn key_label(name: &str) -> String {
    if let Some((mods, key)) = name.rsplit_once('+').filter(|(m, k)| !m.is_empty() && !k.is_empty()) {
        return format!("{} + {}", mods.replace('+', " + "), key_label(key));
    }
    if name.is_empty() {
        return "—".into();
    }
    match name {
        "Space" => "Leertaste".into(),
        "Enter" => "Enter".into(),
        "Escape" => "Esc".into(),
        n => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_channels_from_old_settings() {
        let s = Settings::from_json(r#"{"overlay_ms":400}"#);
        assert_eq!(s.overlay_cfg.len(), 8);
        assert!(s.overlay_cfg.iter().all(|c| c.fullscreen && c.alpha == 255 && c.effect == 0 && c.auto_off_ms == 0));
        let mut t = Settings::default();
        t.overlay_cfg[3] = OverlayCfg { fullscreen: false, effect: 6, auto_off_ms: 5000, turn: 1, ..Default::default() };
        let back = Settings::from_json(&serde_json::to_string(&t).unwrap());
        assert_eq!(back.overlay_cfg[3], t.overlay_cfg[3]);
    }

    #[test]
    fn multiview_layouts() {
        assert_eq!(mv_slots(0), 8);
        assert_eq!(mv_slots(1), 4);
        assert_eq!(mv_slots(2), 12);
        assert_eq!(mv_slots(3), 6);
        assert_eq!(mv_slots(4), 7);
        assert_eq!(mv_slots(5), 14);
        assert_eq!(mv_slots(6), 0);
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1080.0));
        for l in 0..7 {
            let t = mv_tiles(l, area, 16.0 / 9.0);
            assert!(t.iter().any(|x| x.1 == -1) && t.iter().any(|x| x.1 == -2), "layout {l}");
            // every field lies inside the picture and fields don't overlap
            for (i, a) in t.iter().enumerate() {
                assert!(area.expand(0.5).contains_rect(a.0), "layout {l} field {i}");
                for b in &t[i + 1..] {
                    assert!(a.0.intersect(b.0).area() < 1.0, "layout {l} overlap");
                }
            }
        }
    }

    #[test]
    fn old_settings_get_eight_outputs_and_two_recordings() {
        let old = r#"{"outputs":[{"source":0,"srt":true,"srt_url":"srt://x:1"}],"rec_format":1,"rec_quality":3,"rec_split_min":15}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.outputs.len(), 1);
        // the same steps as load()
        let d = Settings::default();
        while s.outputs.len() < 8 {
            let k = s.outputs.len();
            s.outputs.push(d.outputs[k].clone());
        }
        assert_eq!(s.outputs.len(), 8);
        assert_eq!(s.outputs[0].srt_url, "srt://x:1");
        assert!(!s.rec_migrated);
    }

    #[test]
    fn older_outputs_streams_and_overlays_are_taken_over() {
        let old = r#"{"outputs":[{"source":0,"srt":true,"srt_url":"srt://0.0.0.0:9003?mode=listener","srt_latency":200},{"srt_url":"srt://studio.local:7001"}],
            "fullscreen":[{"overlays":15},{"overlays":5}],
            "streams":[{"enabled":true,"service":2,"url":"rtmp://server/app","key":"abc"},{},{}],"stream_quality":2,
            "stinger_path":"C:/x.webm","stinger_cut_ms":700}"#;
        let s = Settings::from_json(old);
        // SRT text address taken apart
        assert_eq!((s.outputs[0].srt_mode, s.outputs[0].srt_port, s.outputs[0].srt_host.as_str()), (1, 9003, ""));
        assert_eq!(s.outputs[0].srt_target().unwrap(), "srt://0.0.0.0:9003?mode=listener&latency=200000");
        assert_eq!((s.outputs[1].srt_mode, s.outputs[1].srt_port, s.outputs[1].srt_host.as_str()), (0, 7001, "studio.local"));
        assert_eq!(s.outputs[0].overlays, 0xFFFF);
        // overlays: "all four" becomes all, a choice keeps its channels and shows the stingers
        assert_eq!(s.fullscreen[0].overlays, 0xFFFF);
        assert_eq!(s.fullscreen[1].overlays, 0xFF05);
        // streams become profile "Standard" with 5 destinations
        assert_eq!(s.stream_profiles.len(), 1);
        let d = &s.stream_profiles[0].dests;
        assert_eq!(d.len(), 5);
        assert!(d[0].enabled && d[0].quality == 2);
        assert_eq!(d[0].target(), "rtmp://server/app/abc");
        // the single stinger becomes stinger 1
        assert_eq!(s.stingers.len(), 8);
        assert_eq!((s.stingers[0].path.as_str(), s.stingers[0].cut_ms), ("C:/x.webm", 700));
    }

    #[test]
    fn srt_addresses() {
        let mut o = OutputCfg { srt_mode: 0, srt_host: "10.0.0.5".into(), srt_port: 9100, srt_latency: 300, ..Default::default() };
        assert_eq!(o.srt_target().unwrap(), "srt://10.0.0.5:9100?mode=caller&latency=300000");
        o.srt_pass = "kurz".into();
        assert!(o.srt_target().is_err());
        o.srt_pass = "geheim und lang".into();
        o.srt_keylen = 2;
        o.srt_streamid = "kamera 1".into();
        assert_eq!(o.srt_target().unwrap(), "srt://10.0.0.5:9100?mode=caller&latency=300000&passphrase=geheim%20und%20lang&pbkeylen=32&streamid=kamera%201");
        o.srt_host.clear();
        assert!(o.srt_target().is_err(), "caller without address");
        o.srt_mode = 1;
        assert!(o.srt_target().unwrap().starts_with("srt://0.0.0.0:9100?mode=listener"));
        // platform with fixed server
        let d = StreamDest { service: 3, key: "k-1".into(), ..Default::default() };
        assert_eq!(d.target(), "rtmp://a.rtmp.youtube.com/live2/k-1");
        let srt = StreamDest { service: 1, url: "srt://x:5000?latency=1".into(), key: "id".into(), ..Default::default() };
        assert_eq!(srt.target(), "srt://x:5000?latency=1&streamid=id");
        assert_eq!(mask_text(0xFFFF), "alle");
        assert_eq!(mask_text(0x0205), "E1 E3 · S2");
    }
}
