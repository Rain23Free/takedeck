//! Video sources: every input knows how to draw itself into any rectangle
//! (thumbnail, preview, program and external output all use the same code).

use egui::{pos2, vec2, Align2, Color32, FontId, Mesh, Painter, Rect, Shape, Stroke, StrokeKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub enum SourceKind {
    /// Simulated studio camera (animated picture, with sound).
    Camera { hue: f32 },
    /// Colour bars test pattern with a test tone.
    Bars,
    /// Plain colour.
    Color { color: [u8; 3] },
    /// Title: full screen or lower third (transparent background).
    Title {
        text: String,
        sub: String,
        bg: [u8; 3],
        fg: [u8; 3],
        lower_third: bool,
    },
    /// Clock showing the current time.
    Clock { bg: [u8; 3] },
    /// Picture file from disk.
    Image { path: String },
    /// Video file, played by ffmpeg.
    Video {
        path: String,
        #[serde(default)]
        looping: bool,
    },
    /// Real camera or capture device.
    Device { name: String },
    /// Microphone or other sound input (sound only).
    AudioIn { name: String },
    /// The computer's screen (whole desktop).
    Screen {
        #[serde(default = "thirty")]
        fps: u32,
        /// Only this window (its title); empty = whole desktop.
        #[serde(default)]
        window: String,
    },
    /// Network stream (RTMP, SRT, HLS, RTSP, http …).
    Stream { url: String },
    /// Counts down from a set time.
    Countdown {
        secs: u32,
        text: String,
        bg: [u8; 3],
        fg: [u8; 3],
    },
    /// Scrolling text band at the bottom.
    Ticker {
        text: String,
        speed: f32,
        bg: [u8; 3],
        fg: [u8; 3],
    },
    /// Several sources in one picture (picture in picture, side by side, 2×2 …).
    Combo { layers: Vec<Layer> },
    /// Plays the last seconds of the broadcast again (slow motion).
    Replay { speed: f32, secs: f32 },
    /// Pictures of a folder one after another.
    Slides { folder: String, secs: f32 },
    /// A web page (scores, social media walls, graphics …), refreshed regularly.
    Web { url: String, secs: f32, transparent: bool },
    /// Several video/music files played one after another.
    List { files: Vec<String>, looping: bool },
    /// Numbered pictures of a folder played as a video (also with transparency).
    Sequence { folder: String, fps: f32, looping: bool },
    /// Another source, shown a set time later.
    Delay { input: u32, secs: f32 },
    /// Virtual studio: drawn set, presenter (keyed source) and a wall screen.
    Studio { style: usize, person: u32, screen: u32 },
    /// Drawing over the picture (pointing out things live).
    Drawing { lines: Vec<Line> },
    /// Picture and sound from the network: proto 0 = NDI, 1 = OMT; name of the sender.
    Net { proto: u8, name: String },
    /// Video-call guest who joins over the browser (place 1–4).
    Guest { slot: u8 },
    /// Title made in the own designer; `data` = lines from a text file / name list.
    Design {
        elems: Vec<crate::designer::Elem>,
        #[serde(skip)]
        data: Vec<String>,
    },
    /// An extra picture mix with its own preview, broadcast and transitions.
    Mix {
        program: u32,
        preview: u32,
        /// Running transition: from which source, since when (app time), how long (s).
        #[serde(skip)]
        from: u32,
        #[serde(skip)]
        since: f64,
        #[serde(skip)]
        fade: f32,
    },
}

/// One drawn line; points as parts of the picture (0..1).
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Line {
    pub pts: Vec<[f32; 2]>,
    pub color: [u8; 3],
    pub width: f32,
}

/// Looks of the virtual studios.
pub const STUDIO_STYLES: [&str; 3] = ["Nachrichten (blau)", "Gesprächsrunde (warm)", "Bühne (Scheinwerfer)"];

/// Looks for lower thirds.
pub const TITLE_STYLES: [&str; 4] = ["Balken", "Zwei Zeilen farbig", "Schlicht unterstrichen", "Abgerundet"];

/// Sound files are shown as a moving sound wave.
pub fn is_sound_file(path: &str) -> bool {
    let p = path.to_lowercase();
    [".mp3", ".wav", ".aac", ".m4a", ".flac", ".ogg", ".opus", ".wma"].iter().any(|e| p.ends_with(e))
}

pub const PICTURE_EXT: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "gif", "webp"];

fn thirty() -> u32 {
    30
}
fn gate_default() -> f32 {
    -45.0
}
fn comp_default() -> f32 {
    -18.0
}
fn ratio_default() -> f32 {
    3.0
}

/// Stored sound processing of an output (sum, Bus A, Bus B) – the same choices a source has.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct FxCfg {
    pub gain_db: f32,
    pub agc: bool,
    pub denoise: bool,
    pub eq: [f32; 3],
    pub gate_on: bool,
    pub gate_db: f32,
    pub comp_on: bool,
    pub comp_db: f32,
    pub comp_ratio: f32,
    /// Built-in effects: (number in audio::PLUGINS, amount 0..1).
    pub plugins: Vec<(u8, f32)>,
}

impl Default for FxCfg {
    fn default() -> Self {
        FxCfg {
            gain_db: 0.0,
            agc: false,
            denoise: false,
            eq: [0.0; 3],
            gate_on: false,
            gate_db: gate_default(),
            comp_on: false,
            comp_db: comp_default(),
            comp_ratio: ratio_default(),
            plugins: Vec::new(),
        }
    }
}

impl FxCfg {
    pub fn to_fx(&self) -> crate::audio::Fx {
        crate::audio::Fx {
            gain_db: self.gain_db.clamp(-24.0, 24.0),
            denoise: self.denoise,
            agc: self.agc,
            eq: self.eq,
            gate_db: self.gate_on.then_some(self.gate_db),
            comp: self.comp_on.then_some((self.comp_db, self.comp_ratio)),
            plugins: self.plugins.clone(),
        }
    }

    /// Short description for the "i" button.
    pub fn summary(&self) -> String {
        let mut v = Vec::new();
        if self.gain_db.abs() > 0.05 {
            v.push(format!("Verstärkung {:+.1} dB", self.gain_db));
        }
        if self.denoise {
            v.push("Lärmunterdrückung".to_string());
        }
        if self.gate_on {
            v.push(format!("Rauschsperre {:.0} dB", self.gate_db));
        }
        if self.eq.iter().any(|e| e.abs() > 0.05) {
            v.push(format!("Klang {:+.0}/{:+.0}/{:+.0} dB", self.eq[0], self.eq[1], self.eq[2]));
        }
        for (k, a) in &self.plugins {
            v.push(format!("{} {:.0} %", crate::audio::PLUGINS[(*k as usize).min(7)], a * 100.0));
        }
        if self.agc {
            v.push("automatische Lautstärke".to_string());
        }
        if self.comp_on {
            v.push(format!("Kompressor {:.0} dB 1:{:.1}", self.comp_db, self.comp_ratio));
        }
        if v.is_empty() {
            "keine Bearbeitung".to_string()
        } else {
            v.join(" · ")
        }
    }
}

/// Faders and processing of the sound outputs (stored with the project).
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct AudioOuts {
    /// 0 = sum, 1 = Bus A … 7 = Bus G.
    pub fx: Vec<FxCfg>,
    pub bus_volume: Vec<f32>,
    pub bus_muted: Vec<bool>,
    /// Own names of the buses ("" = Bus A …).
    pub bus_names: Vec<String>,
    /// Buses shown as strips in the sound mixer.
    pub bus_shown: Vec<bool>,
}

impl Default for AudioOuts {
    fn default() -> Self {
        let n = crate::audio::N_BUS;
        AudioOuts {
            fx: vec![FxCfg::default(); n + 1],
            bus_volume: vec![1.0; n],
            bus_muted: vec![false; n],
            bus_names: vec![String::new(); n],
            bus_shown: (0..n).map(|k| k < 2).collect(),
        }
    }
}

impl AudioOuts {
    /// Older projects had only two buses: fill up to all of them.
    pub fn complete(&mut self) {
        let n = crate::audio::N_BUS;
        self.fx.resize(n + 1, FxCfg::default());
        self.bus_volume.resize(n, 1.0);
        self.bus_muted.resize(n, false);
        self.bus_names.resize(n, String::new());
        let shown = self.bus_shown.len();
        self.bus_shown.extend((shown..n).map(|k| k < 2));
    }

    pub fn name(&self, k: usize) -> String {
        match self.bus_names.get(k).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(n) => n.to_string(),
            None => crate::audio::BUS_NAMES.get(k).copied().unwrap_or("Bus").to_string(),
        }
    }
}

/// One source inside a combined picture; position and size as parts of the picture (0..1).
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Layer {
    pub input: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Ready-made arrangements for combined pictures (name, boxes).
pub const COMBO_PRESETS: [(&str, &[[f32; 4]]); 5] = [
    ("Bild im Bild (rechts oben)", &[[0.0, 0.0, 1.0, 1.0], [0.64, 0.05, 0.32, 0.32]]),
    ("Bild im Bild (links unten)", &[[0.0, 0.0, 1.0, 1.0], [0.04, 0.63, 0.32, 0.32]]),
    ("Nebeneinander", &[[0.0, 0.25, 0.5, 0.5], [0.5, 0.25, 0.5, 0.5]]),
    ("Vier Felder", &[[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 0.5, 0.5], [0.0, 0.5, 0.5, 0.5], [0.5, 0.5, 0.5, 0.5]]),
    ("Interview (groß + klein)", &[[0.0, 0.0, 0.7, 1.0], [0.7, 0.3, 0.3, 0.4]]),
];

/// Picture settings every source has.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Look {
    /// 1 = normal size.
    pub zoom: f32,
    /// Shift as part of the picture (-1..1).
    pub x: f32,
    pub y: f32,
    /// Cut away at left, top, right, bottom (0..0.45).
    pub crop: [f32; 4],
    /// Colour correction (video files, cameras, screen, streams).
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    /// Green screen: make a colour transparent.
    pub key: bool,
    pub key_color: [u8; 3],
    pub key_amount: f32,
    /// Luma key: make dark parts transparent (e.g. graphics on black).
    #[serde(default)]
    pub luma: bool,
    #[serde(default)]
    pub luma_amount: f32,
    /// Colour adjust: gamma (1 = normal), hue turn in degrees, sharpen (0 = off).
    pub gamma: f32,
    pub hue: f32,
    pub sharpen: f32,
    /// Colour correction: shadows / mid tones / highlights, each red-green-blue shift (-1..1).
    pub balance: [[f32; 3]; 3],
    /// Turn in degrees (clockwise) and mirror.
    pub rotate: f32,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look { zoom: 1.0, x: 0.0, y: 0.0, crop: [0.0; 4], brightness: 0.0, contrast: 1.0, saturation: 1.0, key: false, key_color: [0, 177, 64], key_amount: 0.3, luma: false, luma_amount: 0.1, gamma: 1.0, hue: 0.0, sharpen: 0.0, balance: [[0.0; 3]; 3], rotate: 0.0, flip_h: false, flip_v: false }
    }
}

impl Look {
    /// ffmpeg picture filters for colour correction and green screen ("" = none).
    pub fn filters(&self) -> String {
        let mut f = Vec::new();
        if self.brightness != 0.0 || self.contrast != 1.0 || self.saturation != 1.0 || (self.gamma - 1.0).abs() > 0.001 {
            f.push(format!("eq=brightness={:.3}:contrast={:.3}:saturation={:.3}:gamma={:.3}", self.brightness, self.contrast, self.saturation, self.gamma.clamp(0.1, 10.0)));
        }
        if self.hue.abs() > 0.05 {
            f.push(format!("hue=h={:.1}", self.hue));
        }
        if self.balance.iter().flatten().any(|v| v.abs() > 0.001) {
            let b = self.balance;
            f.push(format!(
                "colorbalance=rs={:.3}:gs={:.3}:bs={:.3}:rm={:.3}:gm={:.3}:bm={:.3}:rh={:.3}:gh={:.3}:bh={:.3}",
                b[0][0], b[0][1], b[0][2], b[1][0], b[1][1], b[1][2], b[2][0], b[2][1], b[2][2]
            ));
        }
        if self.sharpen > 0.01 {
            f.push(format!("unsharp=5:5:{:.2}:5:5:0", self.sharpen.min(3.0)));
        }
        if self.key {
            let [r, g, b] = self.key_color;
            f.push(format!("format=rgba,colorkey=0x{r:02X}{g:02X}{b:02X}:{:.3}:0.08", self.key_amount.clamp(0.01, 0.9)));
        }
        if self.luma {
            f.push(format!("format=rgba,lumakey=threshold=0:tolerance={:.3}:softness=0.05", self.luma_amount.clamp(0.01, 0.6)));
        }
        f.join(",")
    }
}

impl SourceKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            SourceKind::Camera { .. } => "Demo-Kamera",
            SourceKind::Device { .. } => "Kamera live",
            SourceKind::AudioIn { .. } => "Mikrofon",
            SourceKind::Screen { .. } => "Bildschirm",
            SourceKind::Stream { .. } => "Netzwerk-Stream",
            SourceKind::Countdown { .. } => "Countdown",
            SourceKind::Ticker { .. } => "Laufschrift",
            SourceKind::Combo { .. } => "Bild-im-Bild",
            SourceKind::Replay { .. } => "Wiederholung",
            SourceKind::Slides { .. } => "Diashow",
            SourceKind::Web { .. } => "Webseite",
            SourceKind::List { .. } => "Videoliste",
            SourceKind::Sequence { .. } => "Bildfolge",
            SourceKind::Delay { .. } => "Verzögert",
            SourceKind::Studio { .. } => "Virt. Studio",
            SourceKind::Drawing { .. } => "Zeichnung",
            SourceKind::Mix { .. } => "Bildmischung",
            SourceKind::Design { .. } => "Eigener Titel",
            SourceKind::Net { proto: 1, .. } => "OMT",
            SourceKind::Guest { .. } => "Videoanruf",
            SourceKind::Net { .. } => "NDI",
            SourceKind::Video { path, .. } if path.starts_with("concat:") => "DVD",
            SourceKind::Video { path, .. } if is_sound_file(path) => "Musik",
            SourceKind::Video { .. } => "Video",
            SourceKind::Bars => "Testbild",
            SourceKind::Color { .. } => "Farbe",
            SourceKind::Title { lower_third: true, .. } => "Bauchbinde",
            SourceKind::Title { .. } => "Titel",
            SourceKind::Clock { .. } => "Uhr",
            SourceKind::Image { .. } => "Bild",
        }
    }
    pub fn has_audio(&self) -> bool {
        matches!(self, SourceKind::Video { .. } | SourceKind::AudioIn { .. } | SourceKind::Bars | SourceKind::Stream { .. } | SourceKind::List { .. } | SourceKind::Net { .. } | SourceKind::Guest { .. })
    }
    /// Sources with see-through parts (good for overlays).
    pub fn is_transparent(&self) -> bool {
        matches!(
            self,
            SourceKind::Title { lower_third: true, .. } | SourceKind::Image { .. } | SourceKind::Ticker { .. } | SourceKind::Web { transparent: true, .. } | SourceKind::Drawing { .. } | SourceKind::Sequence { .. } | SourceKind::Design { .. }
        )
    }
    /// Pictures that come from ffmpeg (players, devices).
    pub fn is_feed(&self) -> bool {
        matches!(self, SourceKind::Video { .. } | SourceKind::Device { .. } | SourceKind::Screen { .. } | SourceKind::Stream { .. } | SourceKind::List { .. } | SourceKind::Sequence { .. })
    }
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Input {
    pub id: u32,
    pub name: String,
    pub kind: SourceKind,
    #[serde(default = "one")]
    pub volume: f32,
    #[serde(default)]
    pub audio_on: bool,
    #[serde(default)]
    pub audio_auto: bool,
    #[serde(skip)]
    pub texture: Option<egui::TextureHandle>,
    #[serde(skip)]
    pub loading: bool,
    #[serde(skip)]
    pub load_error: Option<String>,
    #[serde(skip)]
    pub level: f32,
    #[serde(default)]
    pub look: Look,
    /// Sound also goes to Bus A / Bus B.
    #[serde(default)]
    pub bus_a: bool,
    #[serde(default)]
    pub bus_b: bool,
    /// Bus C … G (bit 0 = C).
    #[serde(default)]
    pub bus_more: u8,
    /// Extra gain in dB (0..24) and sound delay in ms (lip sync).
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub delay_ms: u32,
    /// Balance: -1 = only left, 1 = only right.
    #[serde(default)]
    pub pan: f32,
    /// Pre-listening on the headphones.
    #[serde(skip)]
    pub solo: bool,
    /// Noise gate and compressor.
    #[serde(default)]
    pub gate_on: bool,
    #[serde(default = "gate_default")]
    pub gate_db: f32,
    #[serde(default)]
    pub comp_on: bool,
    #[serde(default = "comp_default")]
    pub comp_db: f32,
    #[serde(default = "ratio_default")]
    pub comp_ratio: f32,
    /// Look of a lower third (see TITLE_STYLES).
    #[serde(default)]
    pub title_style: usize,
    /// 3-band equaliser in dB (low, middle, high).
    #[serde(default)]
    pub eq: [f32; 3],
    /// Automatic level, noise removal and built-in effects.
    #[serde(default)]
    pub agc: bool,
    #[serde(default)]
    pub denoise: bool,
    #[serde(default)]
    pub plugins: Vec<(u8, f32)>,
    /// Text from a data source (see Extras → Datenquellen).
    #[serde(default)]
    pub data: crate::datasrc::DataLink,
    /// Network address of a remote-controlled camera (PTZ), e.g. 192.168.1.50.
    #[serde(default)]
    pub ptz: String,
    /// Text comes from this file (line 1, line 2 …) and updates by itself.
    #[serde(default)]
    pub text_file: String,
    /// Video contains transparency (alpha) / is interlaced (half pictures).
    #[serde(default)]
    pub has_alpha: bool,
    #[serde(default)]
    pub interlaced: bool,
    /// Keep showing the current picture (players keep running).
    #[serde(skip)]
    pub frozen: bool,
    /// Diashow: shown picture number and when it was switched.
    #[serde(skip)]
    pub slide: usize,
    #[serde(skip)]
    pub slide_at: Option<f64>,
    /// Countdown: running since (app time) and time used before.
    #[serde(skip)]
    pub timer_since: Option<f64>,
    #[serde(skip)]
    pub timer_used: f64,
    /// Video files: paused, where the current player started (seconds in the file),
    /// when it started (app time) and the file's length.
    #[serde(skip)]
    pub paused: bool,
    #[serde(skip)]
    pub pos_start: f64,
    #[serde(skip)]
    pub pos_since: Option<f64>,
    #[serde(skip)]
    pub duration: Option<f64>,
    /// Picture shape: index into ASPECT_MODES.
    #[serde(default)]
    pub aspect: u8,
    /// Colour label in the source bar (0 = none, index into CATEGORY_COLOURS).
    #[serde(default)]
    pub category: u8,
    /// Videos: start playing when sent, pause after leaving, back to the start after leaving.
    #[serde(default)]
    pub auto_play: bool,
    #[serde(default)]
    pub auto_pause: bool,
    #[serde(default)]
    pub auto_restart: bool,
    /// What a click on the source does (index into CLICK_ACTIONS).
    #[serde(default)]
    pub click_action: u8,
    /// Which transition "Senden" uses for this source (0 = as set, 1-4 = transition N).
    #[serde(default)]
    pub go_slot: u8,
    /// Further sources drawn on top of this one (up to 10).
    #[serde(default)]
    pub layers: Vec<Layer>,
}

pub const ASPECT_MODES: [&str; 5] = ["wie die Quelle (einpassen)", "auf ganze Fläche strecken", "Fläche füllen (Ränder abschneiden)", "als 4:3 zeigen", "als 16:9 zeigen"];
pub const CATEGORY_COLOURS: [(&str, [u8; 3]); 9] = [
    ("keine", [0, 0, 0]),
    ("Rot", [220, 60, 60]),
    ("Orange", [235, 140, 40]),
    ("Gelb", [230, 200, 50]),
    ("Grün", [70, 180, 90]),
    ("Türkis", [50, 180, 190]),
    ("Blau", [60, 120, 230]),
    ("Lila", [150, 90, 220]),
    ("Rosa", [230, 110, 170]),
];
pub const CLICK_ACTIONS: [&str; 11] = [
    "in die Vorschau",
    "sofort senden (Schnitt)",
    "senden mit Übergang",
    "Einblendung 1 an/aus",
    "Einblendung 2 an/aus",
    "Einblendung 3 an/aus",
    "Einblendung 4 an/aus",
    "Einblendung 5 an/aus",
    "Einblendung 6 an/aus",
    "Einblendung 7 an/aus",
    "Einblendung 8 an/aus",
];

impl Input {
    /// Seconds into the video file now.
    pub fn position(&self, now: f64) -> f64 {
        let mut p = self.pos_start + self.pos_since.map_or(0.0, |s| (now - s).max(0.0));
        if let (Some(d), SourceKind::Video { looping, .. }) = (self.duration, &self.kind) {
            if d > 0.0 {
                p = if *looping { p % d } else { p.min(d) };
            }
        }
        p
    }
    /// Countdown: seconds left.
    pub fn time_left(&self, now: f64) -> f64 {
        if let SourceKind::Countdown { secs, .. } = &self.kind {
            let used = self.timer_used + self.timer_since.map_or(0.0, |s| now - s);
            (*secs as f64 - used).max(0.0)
        } else {
            0.0
        }
    }

    /// Buses this source feeds (bit 0 = A … bit 6 = G).
    pub fn bus_bits(&self) -> u8 {
        (self.bus_a as u8) | ((self.bus_b as u8) << 1) | (self.bus_more << 2)
    }

    pub fn set_bus(&mut self, k: usize, on: bool) {
        match k {
            0 => self.bus_a = on,
            1 => self.bus_b = on,
            _ => {
                let bit = 1u8 << (k - 2);
                if on {
                    self.bus_more |= bit;
                } else {
                    self.bus_more &= !bit;
                }
            }
        }
    }

    /// The sound processing of this source in the shape the settings window edits.
    pub fn fx_cfg(&self) -> FxCfg {
        FxCfg {
            gain_db: self.gain_db,
            agc: self.agc,
            denoise: self.denoise,
            eq: self.eq,
            gate_on: self.gate_on,
            gate_db: self.gate_db,
            comp_on: self.comp_on,
            comp_db: self.comp_db,
            comp_ratio: self.comp_ratio,
            plugins: self.plugins.clone(),
        }
    }

    pub fn set_fx_cfg(&mut self, c: FxCfg) {
        self.gain_db = c.gain_db;
        self.agc = c.agc;
        self.denoise = c.denoise;
        self.eq = c.eq;
        self.gate_on = c.gate_on;
        self.gate_db = c.gate_db;
        self.comp_on = c.comp_on;
        self.comp_db = c.comp_db;
        self.comp_ratio = c.comp_ratio;
        self.plugins = c.plugins;
    }
}

impl Input {
    pub fn new(id: u32, name: &str, kind: SourceKind) -> Self {
        let audio = kind.has_audio();
        Input {
            id,
            name: name.to_string(),
            kind,
            volume: 0.8,
            audio_on: false,
            audio_auto: audio,
            texture: None,
            loading: false,
            load_error: None,
            level: 0.0,
            look: Look::default(),
            bus_a: false,
            bus_b: false,
            bus_more: 0,
            gain_db: 0.0,
            pan: 0.0,
            delay_ms: 0,
            solo: false,
            gate_on: false,
            gate_db: gate_default(),
            comp_on: false,
            comp_db: comp_default(),
            comp_ratio: ratio_default(),
            text_file: String::new(),
            has_alpha: false,
            interlaced: false,
            ptz: String::new(),
            title_style: 0,
            eq: [0.0; 3],
            agc: false,
            denoise: false,
            plugins: Vec::new(),
            data: Default::default(),
            frozen: false,
            slide: 0,
            slide_at: None,
            timer_since: None,
            timer_used: 0.0,
            paused: false,
            pos_start: 0.0,
            pos_since: None,
            duration: None,
            aspect: 0,
            category: 0,
            auto_play: false,
            auto_pause: false,
            auto_restart: false,
            click_action: 0,
            go_slot: 0,
            layers: Vec::new(),
        }
    }
}

pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn hsv(h: f32, s: f32, v: f32) -> Color32 {
    egui::ecolor::Hsva::new(h.rem_euclid(1.0), s, v, 1.0).into()
}

pub fn vgrad(p: &Painter, r: Rect, top: Color32, bot: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bot);
    m.colored_vertex(r.left_bottom(), bot);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// Grey checkerboard, shown behind see-through sources in thumbnails.
pub fn checker(p: &Painter, r: Rect) {
    p.rect_filled(r, 0.0, Color32::from_gray(52));
    let s = (r.height() / 9.0).max(4.0);
    let cols = (r.width() / s).ceil() as i32;
    let rows = (r.height() / s).ceil() as i32;
    for y in 0..rows {
        for x in 0..cols {
            if (x + y) % 2 == 0 {
                let cell = Rect::from_min_size(
                    pos2(r.left() + x as f32 * s, r.top() + y as f32 * s),
                    vec2(s, s),
                )
                .intersect(r);
                p.rect_filled(cell, 0.0, Color32::from_gray(66));
            }
        }
    }
}

fn font(r: Rect, frac: f32) -> FontId {
    FontId::proportional((r.height() * frac).max(3.0))
}

impl Input {
    /// Has see-through parts (titles, pictures with transparency, green screen).
    pub fn see_through(&self) -> bool {
        self.kind.is_transparent() || self.has_alpha || self.look.key || self.look.luma || self.look.zoom < 1.0 || self.look.crop.iter().any(|c| *c > 0.0) || matches!(self.kind, SourceKind::Combo { .. })
    }
}

/// Draw one input into `r` with the given opacity; applies zoom, position and
/// cropping and builds combined pictures from other inputs (`all`).
pub fn draw_input(p: &Painter, r: Rect, inp: &Input, alpha: f32, t: f64, all: &[Input]) {
    draw_depth(p, r, inp, alpha, t, all, 0);
}

/// Index of the first shape the painter adds next.
pub fn shapes_mark(p: &Painter) -> usize {
    p.ctx().graphics_mut(|g| g.entry(p.layer_id()).next_idx().0)
}

/// Turns (degrees clockwise) and mirrors everything painted since `start` around `c`; `bound` limits the result.
pub fn turn_shapes(p: &Painter, start: usize, c: egui::Pos2, degrees: f32, flip_h: bool, flip_v: bool, bound: Rect) {
    let rad = degrees.to_radians();
    if rad.abs() < 1e-4 && !flip_h && !flip_v {
        return;
    }
    let (sn, cs) = rad.sin_cos();
    let map = move |q: egui::Pos2| -> egui::Pos2 {
        let mut d = q - c;
        if flip_h {
            d.x = -d.x;
        }
        if flip_v {
            d.y = -d.y;
        }
        c + vec2(d.x * cs - d.y * sn, d.x * sn + d.y * cs)
    };
    let ctx = p.ctx();
    let ppp = ctx.pixels_per_point();
    let opts = ctx.tessellation_options(|o| *o);
    let (tex, discs) = ctx.fonts(|f| (f.font_image_size(), f.texture_atlas().lock().prepared_discs()));
    let mut tess = egui::epaint::Tessellator::new(ppp, opts, tex, discs);
    ctx.graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        let end = list.next_idx().0;
        for i in start..end {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs: &mut egui::epaint::ClippedShape| {
                let mut parts = Vec::new();
                let mut todo = vec![std::mem::replace(&mut cs.shape, Shape::Noop)];
                while let Some(s) = todo.pop() {
                    match s {
                        Shape::Vec(v) => todo.extend(v),
                        Shape::Noop | Shape::Callback(_) => {}
                        s => parts.push(s),
                    }
                }
                let meshes: Vec<Shape> = parts
                    .into_iter()
                    .map(|s| {
                        let mut m = Mesh::default();
                        tess.tessellate_shape(s, &mut m);
                        for v in &mut m.vertices {
                            v.pos = map(v.pos);
                        }
                        Shape::mesh(m)
                    })
                    .collect();
                cs.shape = Shape::Vec(meshes);
                let r = cs.clip_rect;
                let pts = [map(r.left_top()), map(r.right_top()), map(r.left_bottom()), map(r.right_bottom())];
                cs.clip_rect = Rect::from_points(&pts).intersect(bound);
            });
        }
    });
}

/// Where a picture of shape `ar` (width/height) goes in `r` for aspect mode `mode`, and which part of it is shown.
pub fn fit_mode(r: Rect, ar: f32, mode: u8) -> (Rect, Rect) {
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let (w, h) = (r.width(), r.height());
    let ar = match mode {
        3 => 4.0 / 3.0,
        4 => 16.0 / 9.0,
        _ => ar.max(0.01),
    };
    match mode {
        1 => (r, full),
        2 => {
            // cover: cut away what sticks out
            if w / h > ar {
                let v = (h / (w / ar)).min(1.0);
                (r, Rect::from_min_max(pos2(0.0, (1.0 - v) / 2.0), pos2(1.0, (1.0 + v) / 2.0)))
            } else {
                let u = ((w / h) / ar).min(1.0);
                (r, Rect::from_min_max(pos2((1.0 - u) / 2.0, 0.0), pos2((1.0 + u) / 2.0, 1.0)))
            }
        }
        _ => {
            let fit = if w / h > ar { vec2(h * ar, h) } else { vec2(w, w / ar) };
            (Rect::from_center_size(r.center(), fit), full)
        }
    }
}

fn draw_depth(p: &Painter, r: Rect, inp: &Input, alpha: f32, t: f64, all: &[Input], depth: u32) {
    if alpha <= 0.0 || depth > 3 || !r.is_positive() {
        return;
    }
    let lk = &inp.look;
    let placed = Rect::from_center_size(r.center() + vec2(lk.x * r.width(), lk.y * r.height()), r.size() * lk.zoom.clamp(0.05, 8.0));
    let turned = lk.rotate.abs() > 0.01 || lk.flip_h || lk.flip_v;
    let start = if turned { shapes_mark(p) } else { 0 };
    draw_body(p, r, inp, alpha, t, all, depth);
    if !inp.layers.is_empty() {
        let pl = p.with_clip_rect(r.intersect(p.clip_rect()));
        for l in inp.layers.iter().take(10) {
            let Some(src) = all.iter().find(|i| i.id == l.input && i.id != inp.id) else { continue };
            let lr = Rect::from_min_size(pos2(placed.left() + placed.width() * l.x, placed.top() + placed.height() * l.y), vec2(placed.width() * l.w, placed.height() * l.h));
            draw_depth(&pl, lr, src, alpha, t, all, depth + 1);
        }
    }
    if turned {
        turn_shapes(p, start, placed.center(), lk.rotate, lk.flip_h, lk.flip_v, r.intersect(p.clip_rect()));
    }
}

fn draw_body(p: &Painter, r: Rect, inp: &Input, alpha: f32, t: f64, all: &[Input], depth: u32) {
    let lk = &inp.look;
    let placed = Rect::from_center_size(r.center() + vec2(lk.x * r.width(), lk.y * r.height()), r.size() * lk.zoom.clamp(0.05, 8.0));
    let c = lk.crop.map(|v| v.clamp(0.0, 0.45));
    let kept = Rect::from_min_max(
        pos2(placed.left() + placed.width() * c[0], placed.top() + placed.height() * c[1]),
        pos2(placed.right() - placed.width() * c[2], placed.bottom() - placed.height() * c[3]),
    );
    let clip = kept.intersect(r).intersect(p.clip_rect());
    if !clip.is_positive() {
        return;
    }
    let pc = p.with_clip_rect(clip);
    if let SourceKind::Mix { program, from, since, fade, .. } = &inp.kind {
        pc.rect_filled(placed, 0.0, Color32::BLACK.gamma_multiply(alpha));
        let x = if *fade > 0.0 { ((t - since) / *fade as f64) as f32 } else { 1.0 };
        let find = |id: u32| all.iter().find(|i| i.id == id && i.id != inp.id);
        if x < 1.0 {
            if let Some(src) = find(*from) {
                draw_depth(&pc, placed, src, alpha, t, all, depth + 1);
            }
            if let Some(src) = find(*program) {
                draw_depth(&pc, placed, src, alpha * x.clamp(0.0, 1.0), t, all, depth + 1);
            }
        } else if let Some(src) = find(*program) {
            draw_depth(&pc, placed, src, alpha, t, all, depth + 1);
        } else {
            pc.text(placed.center(), Align2::CENTER_CENTER, "Bildmischung: Quelle wählen", font(placed, 0.06), Color32::LIGHT_GRAY.gamma_multiply(alpha));
        }
        return;
    }
    if let SourceKind::Studio { style, person, screen } = &inp.kind {
        studio(&pc, placed, *style, alpha, t, |p, r| {
            if let Some(src) = all.iter().find(|i| i.id == *screen && i.id != inp.id) {
                draw_depth(p, r, src, alpha, t, all, depth + 1);
            }
        }, |p, r| {
            if let Some(src) = all.iter().find(|i| i.id == *person && i.id != inp.id) {
                draw_depth(p, r, src, alpha, t, all, depth + 1);
            }
        });
        return;
    }
    if let SourceKind::Combo { layers } = &inp.kind {
        if layers.is_empty() {
            pc.text(placed.center(), Align2::CENTER_CENTER, "Keine Quellen gewählt (⚙)", font(placed, 0.06), Color32::LIGHT_GRAY.gamma_multiply(alpha));
        }
        for l in layers {
            let Some(src) = all.iter().find(|i| i.id == l.input && i.id != inp.id) else { continue };
            let lr = Rect::from_min_size(
                pos2(placed.left() + placed.width() * l.x, placed.top() + placed.height() * l.y),
                vec2(placed.width() * l.w, placed.height() * l.h),
            );
            draw_depth(&pc, lr, src, alpha, t, all, depth + 1);
        }
        return;
    }
    draw_kind(&pc, placed, inp, alpha, t);
}

fn draw_kind(p: &Painter, r: Rect, inp: &Input, alpha: f32, t: f64) {
    if alpha <= 0.0 {
        return;
    }
    let a = |c: Color32| c.gamma_multiply(alpha);
    let (w, h) = (r.width(), r.height());
    let at = |fx: f32, fy: f32| pos2(r.left() + w * fx, r.top() + h * fy);
    match &inp.kind {
        SourceKind::Camera { hue } => {
            let hue = *hue;
            vgrad(p, r, a(hsv(hue, 0.35, 0.42)), a(hsv(hue + 0.05, 0.45, 0.16)));
            // soft studio light
            p.circle_filled(at(0.78, 0.25), h * 0.28, a(hsv(hue, 0.2, 0.55).gamma_multiply(0.35)));
            p.circle_filled(at(0.18, 0.35), h * 0.18, a(hsv(hue + 0.5, 0.2, 0.5).gamma_multiply(0.25)));
            // presenter, gently moving
            let sway = (t * 0.7 + inp.id as f64).sin() as f32 * w * 0.012;
            let nod = (t * 1.3 + inp.id as f64 * 2.0).sin() as f32 * h * 0.006;
            let cx = r.left() + w * 0.5 + sway;
            let body = Rect::from_min_max(
                pos2(cx - w * 0.17, r.top() + h * 0.62),
                pos2(cx + w * 0.17, r.bottom() + h * 0.1),
            );
            p.rect_filled(body, h * 0.12, a(hsv(hue + 0.55, 0.35, 0.3)));
            p.rect_filled(
                Rect::from_center_size(pos2(cx, r.top() + h * 0.6), vec2(w * 0.05, h * 0.08)),
                h * 0.01,
                a(Color32::from_rgb(196, 152, 124)),
            );
            p.circle_filled(pos2(cx, r.top() + h * 0.43 + nod), h * 0.15, a(Color32::from_rgb(205, 160, 130)));
            p.circle_filled(pos2(cx, r.top() + h * 0.36 + nod), h * 0.135, a(Color32::from_rgb(60, 44, 36)));
            p.circle_filled(pos2(cx, r.top() + h * 0.46 + nod), h * 0.12, a(Color32::from_rgb(205, 160, 130)));
            // desk
            let desk = Rect::from_min_max(at(0.0, 0.86), at(1.0, 1.0));
            vgrad(p, desk, a(Color32::from_rgb(70, 60, 55)), a(Color32::from_rgb(35, 30, 28)));
            // timecode
            let secs = t.max(0.0);
            let tc = format!(
                "{:02}:{:02}:{:02}:{:02}",
                (secs / 3600.0) as u32,
                (secs / 60.0) as u32 % 60,
                secs as u32 % 60,
                ((secs.fract()) * 25.0) as u32
            );
            p.text(
                at(0.97, 0.06),
                Align2::RIGHT_TOP,
                tc,
                FontId::monospace((h * 0.045).max(3.0)),
                a(Color32::from_white_alpha(200)),
            );
        }
        SourceKind::Bars => {
            let bars = [
                (192, 192, 192),
                (192, 192, 0),
                (0, 192, 192),
                (0, 192, 0),
                (192, 0, 192),
                (192, 0, 0),
                (0, 0, 192),
            ];
            let bw = w / 7.0;
            for (i, c) in bars.iter().enumerate() {
                let br = Rect::from_min_size(pos2(r.left() + bw * i as f32, r.top()), vec2(bw + 0.5, h * 0.67));
                p.rect_filled(br, 0.0, a(Color32::from_rgb(c.0, c.1, c.2)));
            }
            let rev = [(0, 0, 192), (19, 19, 19), (192, 0, 192), (19, 19, 19), (0, 192, 192), (19, 19, 19), (192, 192, 192)];
            for (i, c) in rev.iter().enumerate() {
                let br = Rect::from_min_size(pos2(r.left() + bw * i as f32, r.top() + h * 0.67), vec2(bw + 0.5, h * 0.08));
                p.rect_filled(br, 0.0, a(Color32::from_rgb(c.0, c.1, c.2)));
            }
            let low = Rect::from_min_max(at(0.0, 0.75), at(1.0, 1.0));
            p.rect_filled(low, 0.0, a(Color32::from_rgb(19, 19, 19)));
            p.rect_filled(Rect::from_min_max(at(0.0, 0.75), at(0.18, 1.0)), 0.0, a(Color32::from_rgb(0, 33, 76)));
            p.rect_filled(Rect::from_min_max(at(0.18, 0.75), at(0.36, 1.0)), 0.0, a(Color32::WHITE));
            p.rect_filled(Rect::from_min_max(at(0.36, 0.75), at(0.54, 1.0)), 0.0, a(Color32::from_rgb(50, 0, 106)));
            // moving marker so you can see the picture is live
            let x = ((t * 0.25).fract()) as f32;
            p.rect_filled(
                Rect::from_min_max(at(0.6 + 0.38 * x, 0.8), at(0.6 + 0.38 * x + 0.015, 0.95)),
                0.0,
                a(Color32::from_gray(200)),
            );
        }
        SourceKind::Color { color } => {
            p.rect_filled(r, 0.0, a(rgb(*color)));
        }
        SourceKind::Title { text, sub, bg, fg, lower_third } => {
            if *lower_third && inp.title_style > 0 {
                lower_third_style(p, r, inp.title_style, text, sub, rgb(*bg), rgb(*fg), alpha);
            } else if *lower_third {
                let bar = Rect::from_min_max(at(0.06, 0.73), at(0.62, 0.89));
                p.rect_filled(bar, h * 0.008, a(rgb(*bg).gamma_multiply(0.92)));
                let accent = Rect::from_min_max(bar.left_top(), pos2(bar.left() + w * 0.008, bar.bottom()));
                p.rect_filled(accent, 0.0, a(rgb(*fg)));
                let tp = painter_clip(p, bar);
                tp.text(
                    pos2(bar.left() + w * 0.025, bar.top() + bar.height() * 0.32),
                    Align2::LEFT_CENTER,
                    text,
                    font(r, 0.05),
                    a(rgb(*fg)),
                );
                tp.text(
                    pos2(bar.left() + w * 0.025, bar.top() + bar.height() * 0.72),
                    Align2::LEFT_CENTER,
                    sub,
                    font(r, 0.034),
                    a(rgb(*fg).gamma_multiply(0.8)),
                );
            } else {
                vgrad(p, r, a(rgb(*bg)), a(rgb(*bg).gamma_multiply(0.55)));
                p.text(at(0.5, 0.45), Align2::CENTER_CENTER, text, font(r, 0.1), a(rgb(*fg)));
                p.text(at(0.5, 0.58), Align2::CENTER_CENTER, sub, font(r, 0.05), a(rgb(*fg).gamma_multiply(0.75)));
            }
        }
        SourceKind::Clock { bg } => {
            vgrad(p, r, a(rgb(*bg)), a(rgb(*bg).gamma_multiply(0.5)));
            let now = chrono::Local::now();
            p.text(
                at(0.5, 0.46),
                Align2::CENTER_CENTER,
                now.format("%H:%M:%S").to_string(),
                FontId::monospace((h * 0.2).max(3.0)),
                a(Color32::WHITE),
            );
            p.text(
                at(0.5, 0.64),
                Align2::CENTER_CENTER,
                now.format("%d.%m.%Y").to_string(),
                font(r, 0.06),
                a(Color32::from_gray(200)),
            );
        }
        SourceKind::Countdown { text, bg, fg, .. } => {
            vgrad(p, r, a(rgb(*bg)), a(rgb(*bg).gamma_multiply(0.5)));
            let left = inp.time_left(t);
            let s = left.ceil() as u64;
            let txt = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) };
            let col = if left <= 0.0 && (t * 2.0).fract() < 0.5 { Color32::from_rgb(240, 90, 80) } else { rgb(*fg) };
            p.text(at(0.5, 0.3), Align2::CENTER_CENTER, text, font(r, 0.07), a(rgb(*fg).gamma_multiply(0.85)));
            p.text(at(0.5, 0.55), Align2::CENTER_CENTER, txt, FontId::monospace((h * 0.26).max(3.0)), a(col));
        }
        SourceKind::Ticker { text, speed, bg, fg } => {
            let band = Rect::from_min_max(at(0.0, 0.875), at(1.0, 0.965));
            p.rect_filled(band, 0.0, a(rgb(*bg).gamma_multiply(0.92)));
            let pc = painter_clip(p, band);
            let shown = format!("{}      +++      ", text.trim());
            let g = pc.layout_no_wrap(shown, font(r, 0.05), a(rgb(*fg)));
            let tw = g.size().x.max(1.0);
            let off = ((t * *speed as f64 * w as f64 * 0.08) % tw as f64) as f32;
            let mut x = band.left() - off;
            while x < band.right() {
                pc.galley(pos2(x, band.center().y - g.size().y * 0.5), g.clone(), a(rgb(*fg)));
                x += tw;
            }
        }
        SourceKind::Combo { .. } | SourceKind::Studio { .. } | SourceKind::Mix { .. } => {}
        SourceKind::Design { elems, data } => crate::designer::draw(p, r, elems, data, alpha, t),
        SourceKind::Drawing { lines } => {
            for l in lines {
                let pts: Vec<egui::Pos2> = l.pts.iter().map(|q| at(q[0], q[1])).collect();
                let st = Stroke::new((l.width * h / 400.0).max(1.0), a(rgb(l.color)));
                if pts.len() == 1 {
                    p.circle_filled(pts[0], st.width * 0.5, st.color);
                } else {
                    p.add(Shape::line(pts, st));
                }
            }
        }
        SourceKind::Delay { secs, .. } => {
            p.rect_filled(r, 0.0, a(Color32::BLACK));
            if let Some(tex) = &inp.texture {
                let fit = if w / h > 16.0 / 9.0 { vec2(h * 16.0 / 9.0, h) } else { vec2(w, w * 9.0 / 16.0) };
                p.image(tex.id(), Rect::from_center_size(r.center(), fit), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(alpha));
            } else {
                let msg = inp.load_error.clone().unwrap_or_else(|| format!("Bild kommt in {secs:.1} s …"));
                let pc = painter_clip(p, r.shrink(4.0));
                pc.text(r.center(), Align2::CENTER_CENTER, msg, font(r, 0.05), a(Color32::LIGHT_GRAY));
            }
        }
        SourceKind::Replay { speed, .. } => {
            p.rect_filled(r, 0.0, a(Color32::BLACK));
            if let Some(tex) = &inp.texture {
                p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(alpha));
                let badge = Rect::from_min_size(at(0.03, 0.05), vec2(w * 0.3, h * 0.09));
                p.rect_filled(badge, h * 0.02, a(Color32::from_rgb(200, 40, 40).gamma_multiply(0.9)));
                p.text(badge.center(), Align2::CENTER_CENTER, format!("WIEDERHOLUNG  {:.0} %", speed * 100.0), font(r, 0.045), a(Color32::WHITE));
            } else {
                p.text(at(0.5, 0.45), Align2::CENTER_CENTER, "Wiederholung", font(r, 0.09), a(Color32::from_gray(200)));
                p.text(at(0.5, 0.58), Align2::CENTER_CENTER, "„Wiederholung“ drücken: die letzten Sekunden der Sendung laufen langsam noch einmal", font(r, 0.035), a(Color32::from_gray(150)));
            }
        }
        SourceKind::Web { url, .. } if inp.texture.is_none() => {
            if !matches!(inp.kind, SourceKind::Web { transparent: true, .. }) {
                p.rect_filled(r, 0.0, a(Color32::from_rgb(20, 22, 30)));
            }
            let msg = inp.load_error.clone().unwrap_or_else(|| if url.trim().is_empty() { "Webseite: Adresse eintragen (⚙)".into() } else { "Webseite wird geladen …".into() });
            let pc = painter_clip(p, r.shrink(4.0));
            pc.text(r.center(), Align2::CENTER_CENTER, msg, font(r, 0.05), a(Color32::LIGHT_GRAY));
        }
        SourceKind::Web { .. } => {
            let tex = inp.texture.as_ref().unwrap();
            p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(alpha));
        }
        SourceKind::Video { .. } | SourceKind::Device { .. } | SourceKind::Screen { .. } | SourceKind::Stream { .. } | SourceKind::List { .. } | SourceKind::Sequence { .. } | SourceKind::Net { .. } | SourceKind::Guest { .. } => {
            if !inp.look.key && !inp.look.luma && !inp.has_alpha && !matches!(inp.kind, SourceKind::Sequence { .. }) {
                p.rect_filled(r, 0.0, a(Color32::BLACK));
            }
            if let Some(tex) = &inp.texture {
                let fit = if w / h > 16.0 / 9.0 { vec2(h * 16.0 / 9.0, h) } else { vec2(w, w * 9.0 / 16.0) };
                let ir = Rect::from_center_size(r.center(), fit);
                p.image(tex.id(), ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(alpha));
            }
            if let Some(err) = &inp.load_error {
                let band = Rect::from_min_max(at(0.0, 0.38), at(1.0, 0.62));
                p.rect_filled(band, 0.0, a(Color32::from_black_alpha(200)));
                let pc = painter_clip(p, band.shrink(4.0));
                pc.text(band.center(), Align2::CENTER_CENTER, err, font(r, 0.05), a(Color32::from_rgb(240, 130, 130)));
            } else if inp.texture.is_none() {
                let c = pos2(r.center().x, r.top() + h * 0.4);
                let rad = h * 0.1;
                for k in 0..10 {
                    let ang = k as f32 / 10.0 * std::f32::consts::TAU + (t * 4.0) as f32;
                    let fade = (k as f32 + 1.0) / 10.0;
                    p.circle_filled(c + vec2(ang.cos(), ang.sin()) * rad, (h * 0.015).max(1.0), a(Color32::from_white_alpha((255.0 * fade) as u8)));
                }
                let msg = match inp.kind {
                    SourceKind::Video { .. } if inp.paused => "Angehalten",
                    SourceKind::Video { .. } => "Video wird geöffnet …",
                    SourceKind::Screen { .. } => "Bildschirm wird aufgenommen …",
                    SourceKind::Stream { .. } => "Stream wird verbunden …",
                    SourceKind::List { ref files, .. } if files.is_empty() => "Videoliste: Dateien hinzufügen (⚙)",
                    SourceKind::List { .. } => "Video wird geöffnet …",
                    SourceKind::Sequence { .. } => "Bildfolge wird geladen …",
                    SourceKind::Net { .. } => "Netzwerkquelle wird verbunden …",
                    SourceKind::Guest { .. } => "Gast wird erwartet …",
                    _ => "Kamera wird verbunden …",
                };
                p.text(at(0.5, 0.65), Align2::CENTER_CENTER, msg, font(r, 0.07), a(Color32::LIGHT_GRAY));
            }
        }
        SourceKind::AudioIn { name } => {
            vgrad(p, r, a(Color32::from_rgb(38, 30, 52)), a(Color32::from_rgb(16, 14, 22)));
            // microphone symbol
            let c = at(0.5, 0.36);
            let s = h * 0.1;
            p.rect_filled(Rect::from_center_size(c, vec2(s * 1.1, s * 2.0)), s * 0.55, a(Color32::from_rgb(200, 190, 230)));
            let arc: Vec<egui::Pos2> = (0..=16)
                .map(|k| {
                    let ang = std::f32::consts::PI * k as f32 / 16.0;
                    pos2(c.x + ang.cos() * s * 1.0, c.y + s * 0.3 + ang.sin() * s * 1.0)
                })
                .collect();
            p.add(Shape::line(arc, Stroke::new((h * 0.012).max(1.0), a(Color32::from_rgb(200, 190, 230)))));
            p.line_segment([pos2(c.x, c.y + s * 1.3), pos2(c.x, c.y + s * 1.7)], Stroke::new((h * 0.012).max(1.0), a(Color32::from_rgb(200, 190, 230))));
            // live level
            let bar = Rect::from_min_max(at(0.15, 0.62), at(0.85, 0.68));
            p.rect_filled(bar, bar.height() * 0.5, a(Color32::from_black_alpha(160)));
            let lv = inp.level.clamp(0.0, 1.0);
            if lv > 0.0 {
                let fill = Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * lv, bar.bottom()));
                let col = if lv > 0.9 { Color32::from_rgb(230, 70, 60) } else if lv > 0.75 { Color32::from_rgb(230, 190, 60) } else { Color32::from_rgb(80, 200, 110) };
                p.rect_filled(fill, bar.height() * 0.5, a(col));
            }
            let pc = painter_clip(p, r.shrink(4.0));
            let msg = inp.load_error.clone().unwrap_or_else(|| name.clone());
            let col = if inp.load_error.is_some() { Color32::from_rgb(240, 130, 130) } else { Color32::from_gray(210) };
            pc.text(at(0.5, 0.8), Align2::CENTER_CENTER, msg, font(r, 0.06), a(col));
        }
        SourceKind::Slides { folder, .. } if inp.texture.is_none() => {
            p.rect_filled(r, 0.0, a(Color32::from_rgb(20, 20, 26)));
            if inp.loading {
                let c = pos2(r.center().x, r.top() + h * 0.35);
                for k in 0..10 {
                    let ang = k as f32 / 10.0 * std::f32::consts::TAU + (t * 4.0) as f32;
                    p.circle_filled(c + vec2(ang.cos(), ang.sin()) * h * 0.09, (h * 0.014).max(1.0), a(Color32::from_white_alpha((25.0 * (k + 1) as f32) as u8)));
                }
            }
            let msg = inp.load_error.clone().unwrap_or_else(|| {
                if inp.loading {
                    "Präsentation wird umgewandelt …".into()
                } else if folder.is_empty() {
                    "Diashow: Ordner wählen (⚙)".into()
                } else {
                    "Bilder werden geladen …".into()
                }
            });
            p.text(r.center(), Align2::CENTER_CENTER, msg, font(r, 0.06), a(Color32::LIGHT_GRAY));
        }
        SourceKind::Image { .. } | SourceKind::Slides { .. } if inp.texture.is_some() => {
            let tex = inp.texture.as_ref().unwrap();
            let [tw, th] = tex.size();
            let (ir, uv) = fit_mode(r, tw as f32 / th.max(1) as f32, inp.aspect);
            p.image(tex.id(), ir, uv, Color32::WHITE.gamma_multiply(alpha));
        }
        SourceKind::Slides { .. } => {}
        SourceKind::Image { path } => {
            if let Some(tex) = &inp.texture {
                let [tw, th] = tex.size();
                let ar = tw as f32 / th.max(1) as f32;
                let fit = if w / h > ar { vec2(h * ar, h) } else { vec2(w, w / ar) };
                let ir = Rect::from_center_size(r.center(), fit);
                p.image(
                    tex.id(),
                    ir,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE.gamma_multiply(alpha),
                );
            } else if inp.loading {
                // turning ring of dots, so it's visible that work is going on
                let c = pos2(r.center().x, r.top() + h * 0.4);
                let rad = h * 0.1;
                for k in 0..10 {
                    let ang = k as f32 / 10.0 * std::f32::consts::TAU + (t * 4.0) as f32;
                    let fade = (k as f32 + 1.0) / 10.0;
                    p.circle_filled(c + vec2(ang.cos(), ang.sin()) * rad, (h * 0.015).max(1.0), a(Color32::from_white_alpha((255.0 * fade) as u8)));
                }
                p.text(at(0.5, 0.65), Align2::CENTER_CENTER, "Bild wird geladen …", font(r, 0.07), a(Color32::LIGHT_GRAY));
            } else {
                let msg = inp.load_error.clone().unwrap_or_else(|| {
                    if path.is_empty() { "Keine Datei gewählt".into() } else { "Bild fehlt".into() }
                });
                p.rect_stroke(r.shrink(2.0), 0.0, Stroke::new(1.0_f32,a(Color32::from_rgb(200, 80, 80))), StrokeKind::Inside);
                p.text(r.center(), Align2::CENTER_CENTER, msg, font(r, 0.06), a(Color32::from_rgb(230, 120, 120)));
            }
        }
    }
}

/// Draws a virtual studio: back wall, a screen on the wall, the presenter and a desk in front.
pub fn studio(p: &Painter, r: Rect, style: usize, alpha: f32, t: f64, screen: impl FnOnce(&Painter, Rect), person: impl FnOnce(&Painter, Rect)) {
    let a = |c: Color32| c.gamma_multiply(alpha);
    let (w, h) = (r.width(), r.height());
    let at = |fx: f32, fy: f32| pos2(r.left() + w * fx, r.top() + h * fy);
    let floor_y = 0.72;
    let (wall_a, wall_b, floor_a, floor_b, desk_a, desk_b, glow) = match style {
        1 => (
            Color32::from_rgb(120, 70, 40), Color32::from_rgb(60, 32, 20),
            Color32::from_rgb(70, 48, 36), Color32::from_rgb(30, 20, 16),
            Color32::from_rgb(210, 170, 120), Color32::from_rgb(120, 86, 56),
            Color32::from_rgb(255, 190, 120),
        ),
        2 => (
            Color32::from_rgb(28, 24, 40), Color32::from_rgb(8, 8, 14),
            Color32::from_rgb(30, 28, 36), Color32::from_rgb(6, 6, 10),
            Color32::from_rgb(60, 60, 70), Color32::from_rgb(25, 25, 30),
            Color32::from_rgb(200, 200, 255),
        ),
        _ => (
            Color32::from_rgb(24, 60, 120), Color32::from_rgb(10, 24, 56),
            Color32::from_rgb(30, 44, 70), Color32::from_rgb(10, 14, 26),
            Color32::from_rgb(200, 215, 235), Color32::from_rgb(90, 110, 140),
            Color32::from_rgb(90, 180, 255),
        ),
    };
    vgrad(p, Rect::from_min_max(r.min, at(1.0, floor_y)), a(wall_a), a(wall_b));
    vgrad(p, Rect::from_min_max(at(0.0, floor_y), r.max), a(floor_a), a(floor_b));
    match style {
        1 => {
            // warm light stripes on the back wall
            for k in 0..7 {
                let x = 0.08 + k as f32 * 0.14;
                p.rect_filled(Rect::from_min_max(at(x, 0.05), at(x + 0.012, floor_y - 0.03)), 0.0, a(glow.gamma_multiply(0.35)));
            }
        }
        2 => {
            // spotlights sweeping slowly
            for k in 0..3 {
                let sway = ((t * 0.4 + k as f64 * 2.1).sin() as f32) * 0.08;
                let top = at(0.2 + k as f32 * 0.3, 0.0);
                let mut m = Mesh::default();
                m.colored_vertex(top, a(glow.gamma_multiply(0.25)));
                m.colored_vertex(at(0.08 + k as f32 * 0.3 + sway, 1.0), Color32::TRANSPARENT);
                m.colored_vertex(at(0.32 + k as f32 * 0.3 + sway, 1.0), Color32::TRANSPARENT);
                m.add_triangle(0, 1, 2);
                p.add(Shape::mesh(m));
            }
        }
        _ => {
            // floor lines running to the back
            for k in 0..9 {
                let x = k as f32 / 8.0;
                p.line_segment([at(0.5 + (x - 0.5) * 0.5, floor_y), at(x * 1.6 - 0.3, 1.0)], Stroke::new(1.0_f32, a(glow.gamma_multiply(0.18))));
            }
            p.line_segment([at(0.0, floor_y), at(1.0, floor_y)], Stroke::new((h * 0.004).max(1.0), a(glow.gamma_multiply(0.6))));
        }
    }
    // screen on the wall
    let scr = Rect::from_min_size(at(0.05, 0.1), vec2(w * 0.4, w * 0.4 * 9.0 / 16.0));
    let frame = scr.expand(h * 0.012);
    p.rect_filled(frame, h * 0.01, a(Color32::from_gray(20)));
    p.rect_filled(scr, 0.0, a(Color32::BLACK));
    screen(&p.with_clip_rect(scr.intersect(p.clip_rect())), scr);
    p.rect_stroke(frame, h * 0.01, Stroke::new((h * 0.004).max(1.0), a(glow.gamma_multiply(0.7))), StrokeKind::Inside);
    // presenter (keyed source) on the right half
    let pr = Rect::from_min_max(at(0.4, 0.08), at(1.0, 1.0));
    let pr = Rect::from_center_size(pr.center(), vec2(pr.height() * 16.0 / 9.0, pr.height()));
    person(&p.with_clip_rect(r.intersect(p.clip_rect())), pr);
    // desk in front
    let desk = Rect::from_min_max(at(0.5, 0.8), at(0.98, 1.0));
    vgrad(p, desk, a(desk_a), a(desk_b));
    p.rect_filled(Rect::from_min_max(desk.left_top(), pos2(desk.right(), desk.top() + h * 0.012)), 0.0, a(glow.gamma_multiply(0.8)));
}

fn painter_clip(p: &Painter, r: Rect) -> Painter {
    p.with_clip_rect(r.intersect(p.clip_rect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_shape_turn_and_colour() {
        // aspect modes
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(160.0, 90.0));
        let (ir, uv) = fit_mode(r, 1.0, 0);
        assert_eq!((ir.width(), ir.height()), (90.0, 90.0));
        assert_eq!(uv, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        assert_eq!(fit_mode(r, 1.0, 1).0, r);
        let (ir, uv) = fit_mode(r, 1.0, 2);
        assert_eq!(ir, r);
        assert!((uv.height() - 90.0 / 160.0).abs() < 1e-4 && uv.width() == 1.0);
        assert_eq!(fit_mode(r, 1.0, 3).0.width(), 120.0);
        // older saved looks get neutral new values
        let old: Look = serde_json::from_str(r#"{"zoom":1.0,"brightness":0.1}"#).unwrap();
        assert_eq!((old.gamma, old.hue, old.sharpen, old.rotate, old.flip_h), (1.0, 0.0, 0.0, 0.0, false));
        // the colour filters are accepted by ffmpeg
        let lk = Look { gamma: 1.4, hue: 30.0, sharpen: 0.8, balance: [[0.1, 0.0, -0.1], [0.0, 0.05, 0.0], [-0.05, 0.0, 0.1]], key: true, ..Look::default() };
        let f = lk.filters();
        for part in ["gamma=1.400", "hue=h=30.0", "colorbalance=rs=0.100", "unsharp=5:5:0.80"] {
            assert!(f.contains(part), "{f}");
        }
        let out = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=5", "-frames:v", "3", "-vf", &format!("scale=960:540:force_original_aspect_ratio=increase,crop=960:540,{f}"), "-f", "null", "-"])
            .output()
            .expect("ffmpeg");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        // turning: a wide bar turned by 90° stands upright, mirrored it swaps sides
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("turn_test"));
            let p = Painter::new(ctx.clone(), layer, Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0)));
            let start = shapes_mark(&p);
            p.rect_filled(Rect::from_min_max(pos2(100.0, 180.0), pos2(300.0, 220.0)), 0.0, Color32::RED);
            turn_shapes(&p, start, pos2(200.0, 200.0), 90.0, false, false, Rect::EVERYTHING);
            let start2 = shapes_mark(&p);
            p.rect_filled(Rect::from_min_max(pos2(10.0, 10.0), pos2(50.0, 30.0)), 0.0, Color32::BLUE);
            turn_shapes(&p, start2, pos2(100.0, 20.0), 0.0, true, false, Rect::EVERYTHING);
            let shapes: Vec<egui::epaint::ClippedShape> = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().cloned().collect()).unwrap_or_default());
            let bounds = |s: &Shape| {
                let mut b = Rect::NOTHING;
                if let Shape::Vec(v) = s {
                    for m in v {
                        if let Shape::Mesh(m) = m {
                            for vx in &m.vertices {
                                b.extend_with(vx.pos);
                            }
                        }
                    }
                }
                b
            };
            let a = bounds(&shapes[0].shape);
            assert!((a.width() - 40.0).abs() < 2.0 && (a.height() - 200.0).abs() < 2.0, "{a:?}");
            let b = bounds(&shapes[1].shape);
            assert!((b.left() - 150.0).abs() < 2.0 && (b.right() - 190.0).abs() < 2.0, "{b:?}");
        });
    }

    #[test]
    fn video_position_and_countdown() {
        let mut v = Input::new(1, "v", SourceKind::Video { path: "a.mp4".into(), looping: true });
        v.duration = Some(10.0);
        v.pos_start = 4.0;
        v.pos_since = Some(100.0);
        assert!((v.position(103.0) - 7.0).abs() < 1e-9);
        assert!((v.position(108.0) - 2.0).abs() < 1e-9); // wraps around when repeating
        let mut c = Input::new(2, "c", SourceKind::Countdown { secs: 60, text: String::new(), bg: [0; 3], fg: [0; 3] });
        assert_eq!(c.time_left(5.0), 60.0);
        c.timer_since = Some(10.0);
        assert_eq!(c.time_left(25.0), 45.0);
        assert_eq!(c.time_left(100.0), 0.0);
    }

    #[test]
    fn look_filters() {
        let mut l = Look::default();
        assert_eq!(l.filters(), "");
        l.key = true;
        l.key_color = [0, 255, 0];
        assert!(l.filters().contains("colorkey=0x00FF00"));
        l.brightness = 0.1;
        assert!(l.filters().starts_with("eq=brightness=0.100"));
        assert!(is_sound_file("C:/x/Lied.MP3") && !is_sound_file("film.mp4"));
    }
}

/// Other looks for lower thirds (style 1..3).
#[allow(clippy::too_many_arguments)]
fn lower_third_style(p: &Painter, r: Rect, style: usize, text: &str, sub: &str, bg: Color32, fg: Color32, alpha: f32) {
    let a = |c: Color32| c.gamma_multiply(alpha);
    let (w, h) = (r.width(), r.height());
    let at = |fx: f32, fy: f32| pos2(r.left() + w * fx, r.top() + h * fy);
    let f1 = FontId::proportional((h * 0.05).max(3.0));
    let f2 = FontId::proportional((h * 0.034).max(3.0));
    match style {
        1 => {
            // name on the colour, function on a light bar below
            let g1 = p.layout_no_wrap(text.to_string(), f1.clone(), a(fg));
            let g2 = p.layout_no_wrap(sub.to_string(), f2.clone(), a(Color32::from_gray(30)));
            let top = Rect::from_min_size(at(0.06, 0.72), vec2(g1.size().x + w * 0.04, h * 0.09));
            let bot = Rect::from_min_size(pos2(top.left(), top.bottom()), vec2(g2.size().x + w * 0.04, h * 0.065));
            p.rect_filled(top, 0.0, a(bg));
            p.rect_filled(bot, 0.0, a(Color32::from_gray(240)));
            p.galley(pos2(top.left() + w * 0.02, top.center().y - g1.size().y * 0.5), g1, a(fg));
            p.galley(pos2(bot.left() + w * 0.02, bot.center().y - g2.size().y * 0.5), g2, a(Color32::from_gray(30)));
        }
        2 => {
            // only text with a coloured line, slight shadow for readability
            let x = r.left() + w * 0.07;
            let y = r.top() + h * 0.78;
            p.text(pos2(x + 2.0, y + 2.0), Align2::LEFT_CENTER, text, f1.clone(), a(Color32::from_black_alpha(160)));
            p.text(pos2(x, y), Align2::LEFT_CENTER, text, f1, a(fg));
            p.rect_filled(Rect::from_min_size(pos2(x, y + h * 0.035), vec2(w * 0.22, h * 0.006)), 0.0, a(bg));
            p.text(pos2(x + 1.5, y + h * 0.075 + 1.5), Align2::LEFT_CENTER, sub, f2.clone(), a(Color32::from_black_alpha(160)));
            p.text(pos2(x, y + h * 0.075), Align2::LEFT_CENTER, sub, f2, a(fg.gamma_multiply(0.85)));
        }
        _ => {
            // rounded box with a round colour mark
            let g1 = p.layout_no_wrap(text.to_string(), f1.clone(), a(fg));
            let g2 = p.layout_no_wrap(sub.to_string(), f2.clone(), a(fg));
            let bw = g1.size().x.max(g2.size().x) + w * 0.09;
            let bx = Rect::from_min_size(at(0.05, 0.73), vec2(bw, h * 0.15));
            p.rect_filled(bx, bx.height() * 0.5, a(bg.gamma_multiply(0.95)));
            let c = pos2(bx.left() + bx.height() * 0.5, bx.center().y);
            p.circle_filled(c, bx.height() * 0.28, a(fg));
            let tx = bx.left() + bx.height() * 0.95;
            p.galley(pos2(tx, bx.top() + bx.height() * 0.12), g1, a(fg));
            p.galley(pos2(tx, bx.top() + bx.height() * 0.56), g2, a(fg.gamma_multiply(0.8)));
        }
    }
}
