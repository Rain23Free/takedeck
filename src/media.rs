//! Real video in and out, done by the ffmpeg program:
//! - `Feed`: plays a video file or a camera and delivers RGBA frames,
//! - `Encoder`: takes RGBA frames and writes a file or sends a livestream,
//! - `Capture`: turns screenshots of the broadcast picture into frames of a fixed size.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::audio::{self, AudioBuf};

pub type FrameSlot = Arc<Mutex<Option<Arc<Vec<u8>>>>>;

/// Slots that also exist in video form (NV12): the ordinary one and its twin.
static TWINS: Mutex<Vec<(std::sync::Weak<Mutex<Option<Arc<Vec<u8>>>>>, FrameSlot)>> = Mutex::new(Vec::new());

/// The same pictures in video form, for everything that wants 4:2:0 anyway. None: not possible here.
pub fn video_twin(slot: &FrameSlot, w: u32, h: u32) -> Option<FrameSlot> {
    if !eframe::egui_glow::takedeck::video_form(w, h) {
        return None;
    }
    let mut all = TWINS.lock().unwrap();
    all.retain(|t| t.0.strong_count() > 0);
    if let Some(t) = all.iter().find(|t| std::ptr::eq(t.0.as_ptr(), Arc::as_ptr(slot))) {
        return Some(t.1.clone());
    }
    let twin = FrameSlot::default();
    all.push((Arc::downgrade(slot), twin.clone()));
    Some(twin)
}

/// The twin of a slot while somebody uses it.
pub fn used_twin(slot: &FrameSlot) -> Option<FrameSlot> {
    let all = TWINS.lock().unwrap();
    all.iter().find(|t| std::ptr::eq(t.0.as_ptr(), Arc::as_ptr(slot))).filter(|t| Arc::strong_count(&t.1) > 1).map(|t| t.1.clone())
}
type Log = Arc<Mutex<Vec<String>>>;

/// Decode video files and streams with the graphics card (set from the settings).
pub static HW_DECODE: AtomicBool = AtomicBool::new(false);

/// Frame height of video files, cameras and network sources inside TakeDeck (16:9; from the settings).
static FEED_LINES: AtomicU32 = AtomicU32::new(1080);

pub fn feed_h() -> u32 {
    FEED_LINES.load(Ordering::Relaxed)
}
pub fn feed_w() -> u32 {
    feed_h() * 16 / 9
}
/// Returns true if the size is a new one (players have to start again).
pub fn set_feed_lines(h: u32) -> bool {
    FEED_LINES.swap(h.clamp(360, 2160) / 9 * 9, Ordering::Relaxed) != h.clamp(360, 2160) / 9 * 9
}

/// Newest picture ready for the graphics card.
pub type PicSlot = Arc<Mutex<Option<Arc<egui::ColorImage>>>>;

/// RGBA bytes → picture for the graphics card (fast way for pictures without transparency).
pub fn to_image(rgba: &[u8], w: u32, h: u32) -> Arc<egui::ColorImage> {
    let size = [w as usize, h as usize];
    let solid = rgba.chunks_exact(4).fold(255u8, |a, p| a & p[3]) == 255;
    let img = Arc::new(if solid { egui::ColorImage::from_rgba_premultiplied(size, rgba) } else { egui::ColorImage::from_rgba_unmultiplied(size, rgba) });
    eframe::egui_glow::takedeck::stage(&img);
    img
}

/// New picture for a texture (without creating it anew when the size is the same).
pub fn show_on(t: &mut egui::TextureHandle, img: impl Into<Arc<egui::ColorImage>>) {
    let img: Arc<egui::ColorImage> = img.into();
    let whole = eframe::egui_glow::takedeck::wrapped(&img);
    if let Some(size) = whole.filter(|s| *s != t.size()) {
        t.set(egui::ColorImage::filled(size, egui::Color32::TRANSPARENT), TEX);
    }
    if whole.is_some() || t.size() == img.size {
        t.set_partial([0, 0], img, TEX);
    } else {
        t.set(img, TEX);
    }
}

/// The same for a source that may have no texture yet.
pub fn show_in(ctx: &egui::Context, t: &mut Option<egui::TextureHandle>, name: impl FnOnce() -> String, img: impl Into<Arc<egui::ColorImage>>) {
    let t = t.get_or_insert_with(|| ctx.load_texture(name(), egui::ColorImage::filled([1, 1], egui::Color32::TRANSPARENT), TEX));
    show_on(t, img);
}

/// Smooth when shown small as well.
pub const TEX: egui::TextureOptions = egui::TextureOptions {
    magnification: egui::TextureFilter::Linear,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(egui::TextureFilter::Linear),
};

pub fn ffmpeg_cmd(path: &str) -> Command {
    let exe = if path.trim().is_empty() { "ffmpeg" } else { path.trim() };
    #[allow(unused_mut)]
    let mut c = Command::new(exe);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000 | 0x8000); // no console window, runs before ordinary programs
    c
}

fn spawn_err(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "Das Videowerkzeug ffmpeg wurde nicht gefunden (Einstellungen → System → Aufnahme).".into()
    } else {
        format!("ffmpeg ließ sich nicht starten: {e}")
    }
}

/// Reads ffmpeg's messages; keeps the last lines and notices progress reports.
fn read_messages(mut err: impl Read + Send + 'static, log: Log, progress: Option<Arc<AtomicBool>>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut line = Vec::new();
        loop {
            let n = match err.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for &b in &buf[..n] {
                if b == b'\n' || b == b'\r' {
                    if !line.is_empty() {
                        let s = String::from_utf8_lossy(&line).trim().to_string();
                        line.clear();
                        if s.starts_with("frame=") || s.starts_with("progress=") {
                            if let Some(p) = &progress {
                                p.store(true, Ordering::Relaxed);
                            }
                            continue;
                        }
                        if s.contains('=') && !s.contains(' ') {
                            continue; // other progress keys
                        }
                        let mut l = log.lock().unwrap();
                        l.push(s);
                        if l.len() > 30 {
                            l.remove(0);
                        }
                    }
                } else {
                    line.push(b);
                }
            }
        }
    });
}

fn last_message(log: &Log) -> Option<String> {
    let l = log.lock().unwrap();
    l.iter().rev().find(|s| !s.is_empty()).cloned()
}

// ------------------------------------------------------------------ Feed

/// What ffmpeg says about a file.
#[derive(Default, Clone, Debug)]
pub struct Facts {
    pub audio: bool,
    pub fps: f64,
    /// Colour matrix is written in the file.
    pub tagged: bool,
    pub lines: u32,
    /// Parts of the picture may be see-through.
    pub alpha: bool,
    /// WebM with transparency: the decoder that reads it.
    pub webm_alpha: Option<&'static str>,
}

pub fn facts(ffmpeg: &str, path: &str) -> Facts {
    let Ok(out) = ffmpeg_cmd(ffmpeg).args(["-hide_banner", "-i", path]).stdin(Stdio::null()).output() else { return Facts::default() };
    parse_facts(&String::from_utf8_lossy(&out.stderr))
}

fn parse_facts(text: &str) -> Facts {
    let mut f = Facts { alpha: text.contains("alpha_mode"), ..Default::default() };
    for l in text.lines().filter(|l| l.trim_start().starts_with("Stream #")) {
        if l.contains(" Audio: ") {
            f.audio = true;
        }
        if l.contains(" Video: ") && !l.contains("attached pic") && f.fps == 0.0 {
            f.alpha |= ["yuva", "rgba", "argb", "bgra", "abgr", "gbrap", "pal8", "ya8", "ya16"].iter().any(|t| l.contains(t));
            f.tagged = ["bt709", "bt470", "smpte", "bt2020", "gbr"].iter().any(|t| l.contains(t));
            for part in l.split(',') {
                let p = part.trim();
                if let Some(v) = p.strip_suffix(" fps") {
                    f.fps = v.parse().unwrap_or(0.0);
                }
                let size = p.split_whitespace().next().unwrap_or("");
                if let Some((w, h)) = size.split_once('x') {
                    if w.parse::<u32>().is_ok() {
                        f.lines = h.parse().unwrap_or(0);
                    }
                }
            }
        }
    }
    if text.contains("alpha_mode") {
        f.webm_alpha = if text.contains("Video: vp9") { Some("libvpx-vp9") } else if text.contains("Video: vp8") { Some("libvpx") } else { None };
    }
    f
}

/// Frame rate as an exact fraction for ffmpeg (29.97 → 30000/1001) and as a number.
fn exact_rate(fps: f64) -> (String, f64) {
    for n in [24000.0f64, 30000.0, 60000.0] {
        if (fps - n / 1001.0).abs() < 0.012 {
            return (format!("{n:.0}/1001"), n / 1001.0);
        }
    }
    let f = if (1.0..=60.0).contains(&fps) { fps } else if fps > 60.0 { 60.0 } else { 25.0 };
    (format!("{f:.3}"), f)
}

/// Picture size from the header of an AVI stream.
fn avi_size(h: &[u8]) -> Option<(usize, usize)> {
    let v = h.windows(8).position(|a| a.starts_with(b"strh"))?;
    let f = v + h[v..].windows(4).position(|a| a == b"strf")?;
    let n = |at: usize| h.get(at..at + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]).unsigned_abs() as usize);
    Some((n(f + 12)?, n(f + 16)?))
}

struct FeedShared {
    /// Pictures waiting to be shown.
    q: Mutex<std::collections::VecDeque<Arc<egui::ColorImage>>>,
    fps: Mutex<f64>,
    child: Mutex<Option<Child>>,
    stop: AtomicBool,
    ended: AtomicBool,
    has_audio: AtomicBool,
    /// The file contains transparency.
    alpha: AtomicBool,
    audio: AudioBuf,
    log: Log,
}

/// What to play.
struct Job {
    /// ffmpeg options up to and including the input.
    input: Vec<String>,
    /// File that is examined before playing (sound track, frame rate, colours).
    probe: Option<String>,
    /// Picture filters (interlace removal, picture shape).
    look: String,
    /// Own picture graph instead of the normal one (sound wave, replay), must end in [v].
    graph: Option<String>,
    audio: bool,
    audio_filter: String,
    /// Files keep to their own clock; live sources show the newest picture.
    paced: bool,
    fps: f64,
    /// Second input that follows without a gap: the whole file again and again (looping after a jump).
    then: bool,
}

/// A player: ffmpeg delivers picture and sound together, the mixer shows every picture exactly
/// when it is due.
pub struct Feed {
    sh: Arc<FeedShared>,
    /// Pictures received so far.
    pub seq: Arc<AtomicU64>,
    /// Pictures left out because the next one was already due.
    pub missed: u64,
    paced: bool,
    /// Mixer time of the first picture; when it was stopped; number of the picture shown.
    t0: Option<f64>,
    hold: Option<f64>,
    shown: u64,
    started: Instant,
}

/// Pictures kept ready for files.
const AHEAD: usize = 6;

impl Feed {
    fn play(ffmpeg: &str, job: Job) -> Feed {
        let sh = Arc::new(FeedShared {
            q: Default::default(),
            fps: Mutex::new(job.fps),
            child: Mutex::new(None),
            stop: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            has_audio: AtomicBool::new(false),
            alpha: AtomicBool::new(false),
            audio: audio::new_buf(),
            log: Default::default(),
        });
        let seq = Arc::new(AtomicU64::new(0));
        let paced = job.paced;
        {
            let (sh, seq, ff) = (sh.clone(), seq.clone(), ffmpeg.to_string());
            std::thread::spawn(move || {
                if let Err(e) = Feed::run(&ff, job, &sh, &seq) {
                    sh.log.lock().unwrap().push(e);
                }
                if let Some(mut c) = sh.child.lock().unwrap().take() {
                    if sh.stop.load(Ordering::Relaxed) {
                        let _ = c.kill();
                    }
                    let _ = c.wait();
                }
                sh.ended.store(true, Ordering::Relaxed);
            });
        }
        Feed { sh, seq, missed: 0, paced, t0: None, hold: None, shown: 0, started: Instant::now() }
    }

    fn run(ffmpeg: &str, mut job: Job, sh: &FeedShared, seq: &AtomicU64) -> Result<(), String> {
        let (w, h) = (feed_w(), feed_h());
        let mut fps = job.fps;
        let mut audio = job.audio;
        let mut matrix = "";
        // Files and cameras come in video form (less than half the data, converted by the graphics card).
        // What can be see-through or carries fine coloured writing (screens) comes as ordinary pixels.
        let mut video = eframe::egui_glow::takedeck::video_form(w, h) && job.graph.is_none() && !job.look.contains("@0") && (job.probe.is_some() || !job.paced) && !job.input.iter().any(|a| a == "gdigrab");
        if let Some(p) = &job.probe {
            let f = facts(ffmpeg, p);
            audio = f.audio;
            video &= !f.alpha;
            sh.alpha.store(f.alpha, Ordering::Relaxed);
            // only these decoders know about transparency in WebM
            if let Some(c) = f.webm_alpha {
                job.input = job.input.into_iter().flat_map(|a| if a == "-i" { vec!["-c:v".to_string(), c.to_string(), a] } else { vec![a] }).collect();
            }
            if fps <= 0.0 {
                fps = f.fps;
            }
            // HD without colour note is meant as HD colour
            if !f.tagged && f.lines >= 700 {
                matrix = ":in_color_matrix=bt709";
            }
        }
        // interlace removal needs the original lines, everything else the finished size
        let (deint, rest): (Vec<&str>, Vec<&str>) = job.look.split(',').filter(|s| !s.is_empty()).partition(|s| s.contains("dif="));
        if deint.iter().any(|d| d.contains("dif=1")) {
            fps *= 2.0;
        }
        let (rate, fps) = exact_rate(fps);
        *sh.fps.lock().unwrap() = fps;
        sh.has_audio.store(audio, Ordering::Relaxed);
        let mut a = job.input;
        match &job.graph {
            Some(g) => a.extend(["-filter_complex".into(), g.replace("{size}", &format!("{w}x{h}")).replace("{w}", &w.to_string()).replace("{h}", &h.to_string()), "-map".into(), "[v]".into()]),
            None => {
                let mut f: Vec<String> = deint.iter().map(|s| s.to_string()).collect();
                if job.paced {
                    f.push(format!("fps={rate}"));
                }
                if video {
                    f.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=4{matrix}:out_color_matrix=bt709:out_range=tv"));
                    f.push("format=nv12".into());
                } else {
                    f.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease{matrix}"));
                }
                f.extend(rest.iter().map(|s| s.to_string()));
                f.push(if video { "crop=trunc(iw/4)*4:trunc(ih/2)*2:exact=1,format=nv12".into() } else { format!("format=rgba,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black@0") });
                if job.then {
                    let (from, sound, to) = if audio { ("[0:v:0][0:a:0][1:v:0][1:a:0]", 1, "[whole][sound]") } else { ("[0:v:0][1:v:0]", 0, "[whole]") };
                    a.extend(["-filter_complex".into(), format!("{from}concat=n=2:v=1:a={sound}{to};[whole]{}[v]", f.join(",")), "-map".into(), "[v]".into()]);
                } else {
                    a.extend(["-map".into(), "0:v:0?".into(), "-vf".into(), f.join(",")]);
                }
            }
        }
        if audio && job.then {
            a.extend(["-map".into(), "[sound]".into()]);
        } else if audio {
            a.extend(["-map".into(), "0:a:0?".into()]);
            if !job.audio_filter.is_empty() {
                a.extend(["-af".into(), job.audio_filter.clone()]);
            }
        }
        if !job.paced {
            a.extend(["-max_interleave_delta", "150000", "-flush_packets", "1", "-fpsmax", "60"].map(String::from));
        }
        let mut cmd = ffmpeg_cmd(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error"])
            .args(&a)
            .args(["-c:v", "rawvideo", "-pix_fmt", if video { "nv12" } else { "rgba" }, "-c:a", "pcm_f32le", "-ac", "2", "-ar", &audio::RATE.to_string(), "-f", "avi", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(spawn_err)?;
        let mut out = std::io::BufReader::with_capacity(1 << 16, child.stdout.take().ok_or("keine Bilddaten")?);
        if let Some(err) = child.stderr.take() {
            read_messages(err, sh.log.clone(), None);
        }
        *sh.child.lock().unwrap() = Some(child);
        let stopped = || sh.stop.load(Ordering::Relaxed);
        // walk through the container: "movi" list, then picture ("00dc") and sound ("01wb") blocks
        let mut head = [0u8; 12];
        if stopped() || out.read_exact(&mut head).is_err() {
            return Ok(());
        }
        let mut id = [0u8; 8];
        let mut last: Option<Arc<egui::ColorImage>> = None;
        let mut raw = Vec::new();
        // in video form the pictures have their own size, told in the header
        let mut own = (0usize, 0usize);
        let audio_cap = if job.paced { audio::RATE as usize * 2 * 10 } else { audio::RATE as usize * 2 / 2 };
        while !stopped() && out.read_exact(&mut id).is_ok() {
            let size = u32::from_le_bytes([id[4], id[5], id[6], id[7]]) as usize;
            let pad = size & 1;
            match &id[..4] {
                b"LIST" | b"RIFF" => {
                    let mut kind = [0u8; 4];
                    if out.read_exact(&mut kind).is_err() {
                        break;
                    }
                    if &kind == b"hdrl" && size > 4 {
                        let mut h = vec![0u8; size + pad - 4];
                        if out.read_exact(&mut h).is_err() {
                            break;
                        }
                        own = avi_size(&h).unwrap_or(own);
                    } else if &kind != b"movi" && &kind != b"AVIX" && std::io::copy(&mut out.by_ref().take((size + pad).saturating_sub(4) as u64), &mut std::io::sink()).is_err() {
                        break;
                    }
                }
                b"00dc" | b"00db" => {
                    if video && own.0 > 0 && size == own.0 * own.1 * 3 / 2 {
                        let mut px = vec![egui::Color32::TRANSPARENT; size / 4];
                        // SAFETY: Color32 is four plain bytes without padding
                        let bytes = unsafe { std::slice::from_raw_parts_mut(px.as_mut_ptr() as *mut u8, size / 4 * 4) };
                        if out.read_exact(bytes).is_err() {
                            break;
                        }
                        let img = Arc::new(eframe::egui_glow::takedeck::wrap_video(px, own.0, own.1, [w as usize, h as usize]));
                        eframe::egui_glow::takedeck::stage(&img);
                        last = Some(img);
                    } else if !video && size == (w * h * 4) as usize {
                        let mut px = vec![egui::Color32::TRANSPARENT; (w * h) as usize];
                        {
                            // SAFETY: Color32 is four plain bytes (RGBA) without padding
                            let bytes = unsafe { std::slice::from_raw_parts_mut(px.as_mut_ptr() as *mut u8, size) };
                            if out.read_exact(bytes).is_err() {
                                break;
                            }
                        }
                        if px.iter().fold(255u8, |a, p| a & p.a()) != 255 {
                            for p in px.iter_mut() {
                                let [r, g, b, a] = p.to_array();
                                *p = egui::Color32::from_rgba_unmultiplied(r, g, b, a);
                            }
                        }
                        let img = Arc::new(egui::ColorImage::new([w as usize, h as usize], px));
                        eframe::egui_glow::takedeck::stage(&img);
                        last = Some(img);
                    } else if std::io::copy(&mut out.by_ref().take((size + pad) as u64), &mut std::io::sink()).is_err() {
                        break;
                    }
                    // an empty block means: the same picture again
                    let Some(img) = &last else { continue };
                    if job.paced {
                        while sh.q.lock().unwrap().len() >= AHEAD && !stopped() {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                    let mut q = sh.q.lock().unwrap();
                    q.push_back(img.clone());
                    while !job.paced && q.len() > 3 {
                        q.pop_front();
                    }
                    seq.fetch_add(1, Ordering::Relaxed);
                }
                b"01wb" | b"00wb" => {
                    raw.resize(size + pad, 0);
                    if out.read_exact(&mut raw).is_err() {
                        break;
                    }
                    let s: Vec<f32> = raw[..size].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                    sh.has_audio.store(true, Ordering::Relaxed);
                    if job.paced {
                        while sh.audio.lock().unwrap().len() > audio_cap && !stopped() {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        sh.audio.lock().unwrap().extend(s);
                    } else {
                        audio::push_samples(&sh.audio, &s, 0.5);
                    }
                }
                _ => {
                    if std::io::copy(&mut out.by_ref().take((size + pad) as u64), &mut std::io::sink()).is_err() {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// The picture for the moment `now` (None = nothing new). Paused files stand still on their picture.
    /// Tells once that the file contains transparency.
    pub fn found_alpha(&self) -> bool {
        self.sh.alpha.swap(false, Ordering::Relaxed)
    }

    pub fn pull(&mut self, now: f64, paused: bool) -> Option<Arc<egui::ColorImage>> {
        let mut q = self.sh.q.lock().unwrap();
        if !self.paced {
            // live: one after the other, but never fall behind
            while q.len() > 2 {
                q.pop_front();
                self.missed += 1;
            }
            let img = q.pop_front();
            if img.is_some() && self.t0.is_none() {
                self.t0 = Some(now);
            }
            return img;
        }
        let ended = self.sh.ended.load(Ordering::Relaxed);
        let Some(t0) = self.t0 else {
            // start when some pictures and the sound are ready, so both run together
            let sound = !self.sh.has_audio.load(Ordering::Relaxed) || self.sh.audio.lock().unwrap().len() >= 4800 || self.started.elapsed().as_secs_f32() > 3.0;
            if (q.len() < 3 || !sound) && !ended && q.len() < AHEAD {
                return None;
            }
            let img = q.pop_front()?;
            self.t0 = Some(now);
            self.hold = paused.then_some(now);
            return Some(img);
        };
        if paused {
            self.hold.get_or_insert(now);
            return None;
        }
        let t0 = match self.hold.take() {
            Some(h) => t0 + now - h,
            None => t0,
        };
        self.t0 = Some(t0);
        let want = ((now - t0) * *self.sh.fps.lock().unwrap() + 0.05).floor().max(0.0) as u64;
        let mut img = None;
        while self.shown < want {
            let Some(i) = q.pop_front() else { break };
            self.shown += 1;
            self.missed += img.is_some() as u64;
            img = Some(i);
        }
        img
    }

    /// The first picture has been shown.
    pub fn running(&self) -> bool {
        self.t0.is_some()
    }

    /// Seconds of the file shown since the start of the player.
    pub fn played(&self) -> f64 {
        self.shown as f64 / self.sh.fps.lock().unwrap().max(1.0)
    }

    /// Sound of the player (None while it stands still).
    pub fn sound(&self) -> Option<audio::StripSrc> {
        if !self.sh.has_audio.load(Ordering::Relaxed) || self.t0.is_none() || self.hold.is_some() {
            return None;
        }
        Some(if self.paced { audio::StripSrc::File(self.sh.audio.clone()) } else { audio::StripSrc::Buf(self.sh.audio.clone()) })
    }

    fn file(ffmpeg: &str, path: &str, looping: bool, from: f64, look: &str) -> Job {
        let _ = ffmpeg;
        let mut a: Vec<String> = Vec::new();
        if HW_DECODE.load(Ordering::Relaxed) {
            a.extend(["-hwaccel".into(), "auto".into()]);
        }
        // ffmpeg would repeat only the part after the jump, so the whole file follows as a second input
        let then = looping && from > 0.05;
        let start = a.clone();
        if from > 0.05 {
            a.extend(["-ss".into(), format!("{from:.3}")]);
        }
        if then {
            a.extend(["-i".into(), path.into()]);
            a.extend(start);
        }
        if looping {
            a.extend(["-stream_loop".into(), "-1".into()]);
        }
        a.extend(["-i".into(), path.into()]);
        Job { input: a, probe: Some(path.into()), look: look.into(), graph: None, audio: true, audio_filter: String::new(), paced: true, fps: 0.0, then }
    }

    /// Plays a video file from `from` seconds on.
    pub fn video(ffmpeg: &str, path: &str, looping: bool, from: f64, look: &str) -> Result<Feed, String> {
        if !path.starts_with("concat:") && !std::path::Path::new(path).exists() {
            return Err("Videodatei nicht gefunden. Bitte die Datei neu wählen (⚙).".into());
        }
        Ok(Feed::play(ffmpeg, Feed::file(ffmpeg, path, looping, from, look)))
    }

    /// Sound file: plays the sound and shows its moving sound wave.
    pub fn music(ffmpeg: &str, path: &str, looping: bool, from: f64) -> Result<Feed, String> {
        if !std::path::Path::new(path).exists() {
            return Err("Tondatei nicht gefunden. Bitte die Datei neu wählen (⚙).".into());
        }
        let mut j = Feed::file(ffmpeg, path, looping, from, "");
        j.probe = None;
        j.fps = 25.0;
        let head = if j.then { "[0:a:0][1:a:0]concat=n=2:v=0:a=1,asplit[sound][wave];[wave]" } else { "[0:a:0]" };
        j.graph = Some(format!("{head}showwaves=s=SIZE:mode=cline:rate=25:colors=0x7aa7e6|0xb48ce0,format=rgba[v]").replace("SIZE", "{size}"));
        Ok(Feed::play(ffmpeg, j))
    }

    /// Part of a replay recording at another speed.
    pub fn replay(ffmpeg: &str, files: &[String], from: f64, secs: f64, speed: f64, fps: f64) -> Feed {
        let (rate, fps) = exact_rate(fps);
        let a = vec!["-ss".into(), format!("{:.3}", from.max(0.0)), "-t".into(), format!("{secs:.3}"), "-i".into(), format!("concat:{}", files.join("|"))];
        // slower than half speed has no useful sound
        let audio = speed >= 0.5;
        let graph = format!("[0:v:0]setpts=(PTS-STARTPTS)/{speed:.4},fps={rate},scale={{w}}:{{h}}:force_original_aspect_ratio=decrease,format=rgba,pad={{w}}:{{h}}:(ow-iw)/2:(oh-ih)/2[v]");
        Feed::play(ffmpeg, Job { input: a, probe: None, look: String::new(), graph: Some(graph), audio, audio_filter: format!("atempo={speed:.4}"), paced: true, fps, then: false })
    }

    fn live(ffmpeg: &str, input: Vec<String>, audio: bool, look: &str) -> Feed {
        Feed::play(ffmpeg, Job { input, probe: None, look: look.into(), graph: None, audio, audio_filter: String::new(), paced: false, fps: 25.0, then: false })
    }

    /// Network stream (RTMP, SRT, HLS, RTSP, http …) with its sound.
    pub fn stream(ffmpeg: &str, url: &str, look: &str) -> Result<Feed, String> {
        if url.trim().is_empty() {
            return Err("Keine Adresse eingetragen (⚙)".into());
        }
        let mut a: Vec<String> = vec!["-fflags".into(), "nobuffer".into()];
        if HW_DECODE.load(Ordering::Relaxed) {
            a.extend(["-hwaccel".into(), "auto".into()]);
        }
        a.extend(["-i".into(), url.trim().into()]);
        Ok(Feed::live(ffmpeg, a, true, look))
    }

    /// Numbered pictures of a folder (name_0001.png, name_0002.png …) played as a video.
    pub fn sequence(ffmpeg: &str, folder: &str, fps: f32, looping: bool, look: &str) -> Result<Feed, String> {
        let (pattern, start) = crate::extras::sequence_pattern(folder)?;
        let fps = fps.clamp(1.0, 60.0) as f64;
        let mut a: Vec<String> = vec!["-framerate".into(), format!("{fps:.3}")];
        if looping {
            a.extend(["-loop".into(), "1".into()]);
        }
        a.extend(["-start_number".into(), start.to_string(), "-i".into(), pattern]);
        Ok(Feed::play(ffmpeg, Job { input: a, probe: None, look: look.into(), graph: None, audio: false, audio_filter: String::new(), paced: true, fps, then: false }))
    }

    /// The whole desktop or one window (by its title).
    pub fn screen(ffmpeg: &str, fps: u32, window: &str, look: &str) -> Result<Feed, String> {
        #[cfg(windows)]
        let a: Vec<String> = {
            let what = if window.trim().is_empty() { "desktop".to_string() } else { format!("title={}", window.trim()) };
            vec!["-f".into(), "gdigrab".into(), "-framerate".into(), fps.clamp(5, 60).to_string(), "-draw_mouse".into(), "1".into(), "-i".into(), what]
        };
        #[cfg(not(windows))]
        let _ = window;
        #[cfg(target_os = "macos")]
        let a: Vec<String> = vec!["-f".into(), "avfoundation".into(), "-framerate".into(), fps.clamp(5, 60).to_string(), "-i".into(), "1".into()];
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let a: Vec<String> = vec!["-f".into(), "x11grab".into(), "-framerate".into(), fps.clamp(5, 60).to_string(), "-i".into(), ":0.0".into()];
        Ok(Feed::live(ffmpeg, a, false, look))
    }

    /// Camera or capture card; `mode` = "codec|size|fps" ("" = the device decides), `sound` = its sound input.
    pub fn device(ffmpeg: &str, name: &str, mode: &str, sound: &str, look: &str) -> Result<Feed, String> {
        if name.trim().is_empty() {
            return Err("Kamera wählen (⚙)".into());
        }
        #[cfg(windows)]
        let a: Vec<String> = {
            let mut a: Vec<String> = ["-f", "dshow", "-rtbufsize", "600M"].map(String::from).to_vec();
            let m: Vec<&str> = mode.split('|').collect();
            if let [codec, size, fps] = m[..] {
                if let Some(v) = codec.strip_prefix("vcodec=") {
                    a.extend(["-vcodec".into(), v.into()]);
                } else if let Some(p) = codec.strip_prefix("pixel_format=") {
                    a.extend(["-pixel_format".into(), p.into()]);
                }
                a.extend(["-video_size".into(), size.into(), "-framerate".into(), fps.into()]);
            }
            if !sound.is_empty() {
                a.extend(["-audio_buffer_size".into(), "40".into()]);
            }
            a.extend(["-i".into(), if sound.is_empty() { format!("video={name}") } else { format!("video={name}:audio={sound}") }]);
            a
        };
        #[cfg(not(windows))]
        let _ = (mode, sound);
        #[cfg(target_os = "macos")]
        let a: Vec<String> = vec!["-f".into(), "avfoundation".into(), "-i".into(), name.into()];
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let a: Vec<String> = vec!["-f".into(), "v4l2".into(), "-i".into(), name.into()];
        Ok(Feed::live(ffmpeg, a, !sound.is_empty(), look))
    }

    /// Everything has been shown (end of file, error or connection lost).
    pub fn ended(&self) -> bool {
        self.sh.ended.load(Ordering::Relaxed) && self.sh.q.lock().unwrap().is_empty()
    }

    /// Ended with an error (a video that simply finished returns None).
    pub fn error(&self) -> Option<String> {
        if self.sh.ended.load(Ordering::Relaxed) {
            last_message(&self.sh.log)
        } else {
            None
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.sh.stop.store(true, Ordering::Relaxed);
        if let Some(c) = self.sh.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
    }
}

// ------------------------------------------------------------------ AudioFeed

/// Sound of a video file or a microphone, as 48 kHz stereo samples.
pub struct AudioFeed {
    child: Child,
    pub buf: AudioBuf,
    log: Log,
    ended: Arc<AtomicBool>,
}

impl AudioFeed {
    fn start(ffmpeg: &str, input: Vec<String>, max_secs: f32) -> Result<AudioFeed, String> {
        let mut cmd = ffmpeg_cmd(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error"])
            .args(&input)
            .args(["-vn", "-map", "0:a:0?", "-ac", "2", "-ar", &audio::RATE.to_string(), "-f", "f32le", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(spawn_err)?;
        let mut out = child.stdout.take().ok_or("keine Tondaten")?;
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        if let Some(err) = child.stderr.take() {
            read_messages(err, log.clone(), None);
        }
        let buf = audio::new_buf();
        let ended = Arc::new(AtomicBool::new(false));
        {
            let (buf, ended) = (buf.clone(), ended.clone());
            std::thread::spawn(move || {
                let mut raw = [0u8; 3840]; // 10 ms
                let mut rest: Vec<u8> = Vec::new();
                loop {
                    let n = match out.read(&mut raw) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    rest.extend_from_slice(&raw[..n]);
                    let whole = rest.len() / 4 * 4;
                    let s: Vec<f32> = rest[..whole].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                    rest.drain(..whole);
                    audio::push_samples(&buf, &s, max_secs);
                }
                ended.store(true, Ordering::Relaxed);
            });
        }
        Ok(AudioFeed { child, buf, log, ended })
    }

    /// Microphone or other sound input.
    pub fn device(ffmpeg: &str, name: &str) -> Result<AudioFeed, String> {
        #[cfg(windows)]
        let a: Vec<String> = vec!["-f".into(), "dshow".into(), "-audio_buffer_size".into(), "40".into(), "-i".into(), format!("audio={name}")];
        #[cfg(target_os = "macos")]
        let a: Vec<String> = vec!["-f".into(), "avfoundation".into(), "-i".into(), format!(":{name}")];
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let a: Vec<String> = vec!["-f".into(), "pulse".into(), "-i".into(), name.into()];
        AudioFeed::start(ffmpeg, a, 0.5)
    }

    pub fn error(&self) -> Option<String> {
        if self.ended.load(Ordering::Relaxed) {
            Some(last_message(&self.log).unwrap_or_else(|| "Tonquelle beendet".into()))
        } else {
            None
        }
    }
}

impl Drop for AudioFeed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Picture sizes and frame rates a camera offers, best first: (setting, label).
pub fn device_modes(ffmpeg: &str, name: &str) -> Vec<(String, String)> {
    let Ok(out) = ffmpeg_cmd(ffmpeg).args(["-hide_banner", "-f", "dshow", "-list_options", "true", "-i", &format!("video={name}")]).stdin(Stdio::null()).output() else {
        return Vec::new();
    };
    parse_modes(&String::from_utf8_lossy(&out.stderr))
}

/// The list for the source window: read once in the background (None = still reading).
pub fn modes_of(ffmpeg: &str, name: &str) -> Option<Vec<(String, String)>> {
    type Known = Mutex<std::collections::HashMap<String, Option<Vec<(String, String)>>>>;
    static K: std::sync::OnceLock<Known> = std::sync::OnceLock::new();
    let mut k = K.get_or_init(Default::default).lock().unwrap();
    if let Some(v) = k.get(name) {
        return v.clone();
    }
    k.insert(name.to_string(), None);
    let (ff, n) = (ffmpeg.to_string(), name.to_string());
    std::thread::spawn(move || {
        let v = device_modes(&ff, &n);
        K.get_or_init(Default::default).lock().unwrap().insert(n, Some(v));
    });
    None
}

/// Sound inputs of the computer, read once in the background.
pub fn sound_inputs(ffmpeg: &str) -> Option<Vec<String>> {
    static L: std::sync::OnceLock<Mutex<(bool, Option<Vec<String>>)>> = std::sync::OnceLock::new();
    let mut l = L.get_or_init(Default::default).lock().unwrap();
    if !l.0 {
        l.0 = true;
        let ff = ffmpeg.to_string();
        std::thread::spawn(move || {
            let v = list_devices(&ff).map(|d| d.1).unwrap_or_default();
            L.get_or_init(Default::default).lock().unwrap().1 = Some(v);
        });
    }
    l.1.clone()
}

fn parse_modes(text: &str) -> Vec<(String, String)> {
    let mut v: Vec<(u64, f64, String, String)> = Vec::new();
    for l in text.lines() {
        // e.g. "  vcodec=mjpeg  min s=1920x1080 fps=5 max s=1920x1080 fps=30 (tv, …)"
        let Some(k) = l.find("vcodec=").or_else(|| l.find("pixel_format=")) else { continue };
        let codec = l[k..].split_whitespace().next().unwrap_or("").to_string();
        let Some(max) = l[k..].split(" max ").nth(1) else { continue };
        let get = |key: &str| max.split_whitespace().find_map(|p| p.strip_prefix(key)).map(str::to_string);
        let (Some(size), Some(fps)) = (get("s="), get("fps=")) else { continue };
        let Some((w, h)) = size.split_once('x').and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?))) else { continue };
        let f: f64 = fps.parse().unwrap_or(0.0);
        let id = format!("{codec}|{size}|{fps}");
        let label = format!("{w} × {h} · {f:.4} B/s · {}", codec.split('=').nth(1).unwrap_or("")).replace(".0000", "").replace("00 B/s", " B/s");
        if !v.iter().any(|x| x.2 == id) {
            v.push((w * h, f, id, label));
        }
    }
    v.sort_by(|a, b| (b.0, b.1).partial_cmp(&(a.0, a.1)).unwrap_or(std::cmp::Ordering::Equal));
    v.into_iter().map(|x| (x.2, x.3)).collect()
}

/// Cameras (video) and microphones (audio) Windows reports (takes about a second).
pub fn list_devices(ffmpeg: &str) -> Result<(Vec<String>, Vec<String>), String> {
    #[cfg(windows)]
    {
        let out = ffmpeg_cmd(ffmpeg)
            .args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"])
            .stdin(Stdio::null())
            .output()
            .map_err(spawn_err)?;
        let text = String::from_utf8_lossy(&out.stderr);
        let (mut v, mut a) = (Vec::new(), Vec::new());
        for l in text.lines() {
            let list = if l.contains("(video)") {
                &mut v
            } else if l.contains("(audio)") {
                &mut a
            } else {
                continue;
            };
            if let (Some(x), Some(y)) = (l.find('"'), l.rfind('"')) {
                if y > x {
                    list.push(l[x + 1..y].to_string());
                }
            }
        }
        Ok((v, a))
    }
    #[cfg(not(windows))]
    {
        let _ = ffmpeg;
        Ok((vec!["0".into()], vec!["0".into()]))
    }
}

// ------------------------------------------------------------------ Encoder

/// Collects the pictures of a slot in their order, so that a short delay of the graphics card
/// neither loses a picture nor shows one twice.
pub struct InOrder {
    q: Arc<Mutex<std::collections::VecDeque<Arc<Vec<u8>>>>>,
    stop: Arc<AtomicBool>,
}

impl InOrder {
    pub fn new(slot: FrameSlot, size: usize) -> InOrder {
        let o = InOrder { q: Default::default(), stop: Default::default() };
        let (q, stop) = (o.q.clone(), o.stop.clone());
        std::thread::spawn(move || {
            let mut seen: Option<Arc<Vec<u8>>> = None;
            while !stop.load(Ordering::Relaxed) {
                let f = slot.lock().unwrap().clone();
                if let Some(f) = f.filter(|f| f.len() == size && !seen.as_ref().is_some_and(|l| Arc::ptr_eq(l, f))) {
                    seen = Some(f.clone());
                    let mut q = q.lock().unwrap();
                    q.push_back(f);
                    // the receiver is far behind: keep to the newest ones
                    if q.len() > (200_000_000 / size.max(1)).clamp(6, 40) {
                        q.drain(..4);
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        o
    }

    pub fn len(&self) -> usize {
        self.q.lock().unwrap().len()
    }

    /// Two pictures in stock (or the time is over).
    pub fn wait_ready(&self, max: Duration, stop: &AtomicBool) {
        let until = Instant::now() + max;
        while self.q.lock().unwrap().len() < 2 && Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Leaves only the newest `n` pictures in stock; returns how many went.
    pub fn keep(&self, n: usize) -> usize {
        let mut q = self.q.lock().unwrap();
        let gone = q.len().saturating_sub(n);
        q.drain(..gone);
        gone
    }

    /// The next picture; waits for it at most until `latest`.
    pub fn next(&self, latest: Instant) -> Option<Arc<Vec<u8>>> {
        loop {
            if let Some(f) = self.q.lock().unwrap().pop_front() {
                return Some(f);
            }
            if Instant::now() >= latest {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for InOrder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub struct Encoder {
    pub target: String,
    /// Frames written and frames that had to repeat the previous picture.
    pub frames: Arc<AtomicU64>,
    pub repeats: Arc<AtomicU64>,
    /// When the first picture was written.
    pub began: Arc<std::sync::OnceLock<Instant>>,
    stop: Arc<AtomicBool>,
    pub progress: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    ok: Arc<AtomicBool>,
    log: Log,
}

/// Pictures come as RGB: convert with the HD colour matrix and say so in the file, otherwise
/// players show slightly wrong colours.
fn hd_colors(mut out: Vec<String>) -> Vec<String> {
    let codec = out.iter().position(|a| a == "-c:v" || a == "-vcodec").and_then(|k| out.get(k + 1)).cloned().unwrap_or_default();
    if codec == "mjpeg" || codec.contains("rgb") || out.iter().any(|a| a.contains("filter_complex") || a == "-colorspace") {
        return out;
    }
    const F: &str = "scale=out_color_matrix=bt709:out_range=tv";
    match out.iter().position(|a| a == "-vf" || a == "-filter:v") {
        Some(k) if k + 1 < out.len() => out[k + 1] = format!("{},{F}", out[k + 1]),
        _ => out.splice(0..0, ["-vf".to_string(), F.to_string()]).for_each(drop),
    }
    let tags = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"];
    out.splice(0..0, tags.map(String::from)).for_each(drop);
    out
}

impl Encoder {
    /// `out` are ffmpeg's output options (codec etc.), the target comes last.
    /// `sound`: the mixed sound (48 kHz stereo blocks) that goes into the file/stream.
    pub fn start(ffmpeg: &str, w: u32, h: u32, fps: f32, slot: FrameSlot, sound: Option<Receiver<Vec<f32>>>, out: Vec<String>, target: String) -> Result<Encoder, String> {
        let mut cmd = ffmpeg_cmd(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostats", "-progress", "pipe:2"]);
        // outputs with halved colour resolution get their pictures ready converted from the graphics card
        let halved = out.windows(2).filter(|a| a[0] == "-pix_fmt").all(|a| a[1] == "yuv420p") && out.iter().any(|a| a == "yuv420p");
        let twin = if halved { video_twin(&slot, w, h) } else { None };
        let video = twin.is_some();
        let slot = twin.unwrap_or(slot);
        if video {
            cmd.args(["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]);
        }
        cmd.args(["-f", "rawvideo", "-pix_fmt", if video { "nv12" } else { "rgba" }, "-s", &format!("{w}x{h}"), "-framerate", &format!("{fps:.3}"), "-i", "pipe:0"]);
        // the sound comes over a local network connection (the only free channel besides stdin)
        let listener = match &sound {
            Some(_) => {
                let l = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Ton-Verbindung: {e}"))?;
                let port = l.local_addr().map_err(|e| e.to_string())?.port();
                cmd.args(["-f", "f32le", "-ar", &audio::RATE.to_string(), "-ac", "2", "-i", &format!("tcp://127.0.0.1:{port}")]);
                Some(l)
            }
            None => None,
        };
        cmd.args(hd_colors(out)).arg("-y").arg(&target).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        if let Some(mut c) = crate::sdi::command(&target, w, h, fps, video, listener.as_ref().and_then(|l| l.local_addr().ok()).map_or(0, |a| a.port())) {
            #[cfg(windows)]
            c.creation_flags(0x0800_0000 | 0x8000);
            c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
            cmd = c;
        }
        let mut child = cmd.spawn().map_err(spawn_err)?;
        crate::tie::tie(&child);
        let mut stdin = child.stdin.take().ok_or("keine Verbindung zu ffmpeg")?;
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let progress = Arc::new(AtomicBool::new(false));
        if let Some(err) = child.stderr.take() {
            read_messages(err, log.clone(), Some(progress.clone()));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let ok = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicU64::new(0));
        let repeats = Arc::new(AtomicU64::new(0));
        // set when the first picture goes out: sound from before is dropped, so both start together
        let go = Arc::new(AtomicBool::new(false));
        let began: Arc<std::sync::OnceLock<Instant>> = Default::default();
        let began2 = began.clone();
        if let (Some(l), Some(rx)) = (listener, sound) {
            let (stop, go) = (stop.clone(), go.clone());
            std::thread::spawn(move || {
                let _ = l.set_nonblocking(true);
                let until = Instant::now() + Duration::from_secs(15);
                let mut early: Vec<Vec<f32>> = Vec::new();
                let mut sock = loop {
                    match l.accept() {
                        Ok((s, _)) => break s,
                        Err(_) if Instant::now() < until && !stop.load(Ordering::Relaxed) => {
                            let block = rx.recv_timeout(Duration::from_millis(5));
                            if let (Ok(b), true) = (block, go.load(Ordering::Relaxed)) {
                                early.push(b);
                            }
                        }
                        Err(_) => return,
                    }
                };
                let _ = sock.set_nonblocking(false);
                let _ = sock.set_nodelay(true);
                // the picture needs one step from drawing to here and one lies in stock:
                // the sound waits just as long
                let wait = (audio::RATE as f32 / fps.max(1.0) * 2.0) as usize * 8;
                let mut bytes = vec![0u8; wait];
                for b in early.drain(..) {
                    bytes.extend(b.iter().flat_map(|v| v.to_le_bytes()));
                }
                if !bytes.is_empty() && sock.write_all(&bytes).is_err() {
                    return;
                }
                while !stop.load(Ordering::Relaxed) {
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(block) => {
                            bytes.clear();
                            for v in block {
                                bytes.extend_from_slice(&v.to_le_bytes());
                            }
                            if sock.write_all(&bytes).is_err() {
                                break;
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(_) => break,
                    }
                }
                // sound that still waits belongs to pictures already written
                for block in rx.try_iter() {
                    bytes.clear();
                    bytes.extend(block.iter().flat_map(|v| v.to_le_bytes()));
                    if sock.write_all(&bytes).is_err() {
                        break;
                    }
                }
                let _ = sock.shutdown(std::net::Shutdown::Write);
            });
        }
        {
            let (stop, done, ok, frames, repeats) = (stop.clone(), done.clone(), ok.clone(), frames.clone(), repeats.clone());
            std::thread::spawn(move || {
                let mut last: Option<Arc<Vec<u8>>> = None;
                let size = if video { (w * h * 3 / 2) as usize } else { (w * h * 4) as usize };
                let mut black = vec![0u8; size];
                if video {
                    let (y, c) = black.split_at_mut((w * h) as usize);
                    y.fill(16);
                    c.fill(128);
                } else {
                    for px in black.chunks_mut(4) {
                        px[3] = 255;
                    }
                }
                let black = Arc::new(black);
                let step = Duration::from_secs_f64(1.0 / fps.max(1.0) as f64);
                let queue = InOrder::new(slot, size);
                // a freshly started output needs a moment for its first pictures
                queue.wait_ready(Duration::from_millis(1500), &stop);
                queue.keep(2);
                // pictures shown twice because the next one was late: the late ones are left out,
                // so that the picture never falls behind the sound
                let mut owed = 0usize;
                go.store(true, Ordering::Relaxed);
                let start = Instant::now();
                let _ = began2.set(start);
                let mut count = 0u32;
                let mut next = start;
                while !stop.load(Ordering::Relaxed) {
                    while owed > 0 && queue.len() > 2 {
                        queue.next(Instant::now());
                        owed -= 1;
                    }
                    let frame = queue.next(next + step.mul_f32(0.6)).or_else(|| last.clone()).unwrap_or_else(|| black.clone());
                    frames.fetch_add(1, Ordering::Relaxed);
                    if last.as_ref().is_some_and(|l| Arc::ptr_eq(l, &frame)) {
                        repeats.fetch_add(1, Ordering::Relaxed);
                        owed += 1;
                    }
                    if stdin.write_all(&frame).is_err() {
                        break;
                    }
                    last = Some(frame);
                    // counted from the start: no drift against the sound, and pictures lost
                    // during a hold-up are made up for
                    count += 1;
                    next = start + step.mul_f64(count as f64);
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    }
                }
                drop(stdin);
                let status = child.wait();
                ok.store(status.map(|s| s.success()).unwrap_or(false), Ordering::Relaxed);
                done.store(true, Ordering::Relaxed);
            });
        }
        Ok(Encoder { target, frames, repeats, stop, progress, done, ok, began, log })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
    pub fn succeeded(&self) -> bool {
        self.ok.load(Ordering::Relaxed)
    }
    pub fn message(&self) -> String {
        last_message(&self.log).unwrap_or_else(|| "ffmpeg hat sich beendet".into())
    }
    /// Stop and wait (max. `secs`) until the file is finished.
    pub fn finish_blocking(&self, secs: f32) {
        self.stop();
        let until = Instant::now() + Duration::from_secs_f32(secs);
        while !self.is_done() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Length of a media file in seconds (asks ffmpeg; takes a moment).
pub fn probe_duration(ffmpeg: &str, path: &str) -> Option<f64> {
    let out = ffmpeg_cmd(ffmpeg).args(["-hide_banner", "-i", path]).stdin(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let l = text.lines().find(|l| l.trim_start().starts_with("Duration:"))?;
    let v = l.trim_start().trim_start_matches("Duration:").trim().split(',').next()?.trim().to_string();
    let parts: Vec<f64> = v.split(':').filter_map(|x| x.parse().ok()).collect();
    if parts.len() == 3 {
        Some(parts[0] * 3600.0 + parts[1] * 60.0 + parts[2])
    } else {
        None
    }
}

// ------------------------------------------------------------------ Delay

/// Shows a source a set time later: pictures wait as JPEGs in memory.
pub struct DelayLine {
    tx: Sender<(Instant, Arc<Vec<u8>>)>,
    delay_ms: Arc<AtomicU32>,
    pub pic: PicSlot,
    stop: Arc<AtomicBool>,
}

impl DelayLine {
    pub fn new(w: u32, h: u32) -> DelayLine {
        type Ring = Arc<Mutex<std::collections::BTreeMap<Instant, Arc<Vec<u8>>>>>;
        let (tx, rx) = channel::<(Instant, Arc<Vec<u8>>)>();
        let rx = Arc::new(Mutex::new(rx));
        let ring: Ring = Default::default();
        let delay_ms = Arc::new(AtomicU32::new(0));
        let pic: PicSlot = Default::default();
        let stop = Arc::new(AtomicBool::new(false));
        // several threads: one alone is too slow for full HD
        for _ in 0..5 {
            let (rx, ring, delay) = (rx.clone(), ring.clone(), delay_ms.clone());
            std::thread::spawn(move || loop {
                let Ok((t, rgba)) = rx.lock().unwrap().recv() else { return };
                if rgba.len() != (w * h * 4) as usize {
                    continue;
                }
                let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                let mut out = Vec::new();
                let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
                if image::ImageEncoder::write_image(enc, &rgb, w, h, image::ExtendedColorType::Rgb8).is_ok() {
                    let mut r = ring.lock().unwrap();
                    r.insert(t, Arc::new(out));
                    let keep = Duration::from_millis(delay.load(Ordering::Relaxed) as u64 + 2000);
                    while r.first_key_value().is_some_and(|f| f.0.elapsed() > keep) {
                        r.pop_first();
                    }
                }
            });
        }
        {
            let (ring, delay, pic, stop) = (ring, delay_ms.clone(), pic.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut last = None;
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(3));
                    let d = Duration::from_millis(delay.load(Ordering::Relaxed) as u64);
                    let Some(at) = Instant::now().checked_sub(d) else { continue };
                    let found = ring.lock().unwrap().range(..=at).next_back().map(|(t, j)| (*t, j.clone()));
                    if let Some((t, jpg)) = found.filter(|f| last != Some(f.0)) {
                        last = Some(t);
                        if let Some(img) = decode_jpeg(&jpg) {
                            *pic.lock().unwrap() = Some(Arc::new(img));
                        }
                    }
                }
            });
        }
        DelayLine { tx, delay_ms, pic, stop }
    }

    pub fn set_delay(&self, secs: f32) {
        self.delay_ms.store((secs.max(0.0) * 1000.0) as u32, Ordering::Relaxed);
    }

    pub fn push(&self, frame: Arc<Vec<u8>>) {
        let _ = self.tx.send((Instant::now(), frame));
    }
}

impl Drop for DelayLine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn decode_jpeg(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}

/// Free space on the drive of `path` in bytes.
#[cfg(windows)]
pub fn free_bytes(path: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut avail = 0u64;
    // SAFETY: valid zero-terminated wide string and a valid out pointer; the others may be null
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(avail)
}

#[cfg(not(windows))]
pub fn free_bytes(_path: &std::path::Path) -> Option<u64> {
    None
}

/// Plays a short video exactly when it is needed: the next pictures wait decoded in a small
/// queue, so it starts without delay and may be any length (with transparency).
pub struct Stinger {
    pub path: String,
    pub fps: f64,
    /// Length in seconds (0 = unusable).
    pub dur: f64,
    ffmpeg: String,
    run: Option<(Child, Receiver<Arc<egui::ColorImage>>)>,
    /// Number of the picture shown last (usize::MAX = none yet).
    shown: usize,
    pub tex: Option<egui::TextureHandle>,
}

impl Stinger {
    pub fn new(ffmpeg: &str, path: &str, fps: f64, dur: f64) -> Stinger {
        let mut s = Stinger { path: path.into(), fps, dur, ffmpeg: ffmpeg.into(), run: None, shown: usize::MAX, tex: None };
        s.arm();
        s
    }

    /// Starts the decoder; it stops by itself when the queue is full.
    fn arm(&mut self) {
        self.stop();
        self.shown = usize::MAX;
        if self.dur <= 0.0 {
            return;
        }
        let (w, h) = (feed_w(), feed_h());
        let mut cmd = ffmpeg_cmd(&self.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        // WebM videos keep their transparency only with this decoder
        if self.path.to_lowercase().ends_with(".webm") {
            cmd.args(["-c:v", "libvpx-vp9"]);
        }
        cmd.args(["-i", &self.path, "-an"])
            .args(["-vf", &format!("fps={},scale={w}:{h}:force_original_aspect_ratio=decrease,format=rgba,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black@0", self.fps)])
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let Ok(mut child) = cmd.spawn() else { return };
        let Some(mut out) = child.stdout.take() else { return };
        let (tx, rx) = std::sync::mpsc::sync_channel(12);
        std::thread::spawn(move || {
            let size = (w * h * 4) as usize;
            loop {
                let mut buf = Vec::with_capacity(size);
                if out.by_ref().take(size as u64).read_to_end(&mut buf).is_err() || buf.len() < size {
                    break;
                }
                if tx.send(to_image(&buf, w, h)).is_err() {
                    break;
                }
            }
        });
        self.run = Some((child, rx));
    }

    fn stop(&mut self) {
        if let Some((mut c, rx)) = self.run.take() {
            drop(rx);
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Shows the picture for `t` seconds after the start.
    pub fn show(&mut self, ctx: &egui::Context, t: f64) {
        let want = (t.max(0.0) * self.fps) as usize;
        // running again from the start although pictures were already used
        if self.shown != usize::MAX && want + 5 < self.shown {
            self.arm();
        }
        let mut newest = None;
        if let Some((_, rx)) = &self.run {
            while self.shown == usize::MAX || self.shown < want {
                let Ok(img) = rx.try_recv() else { break };
                self.shown = if self.shown == usize::MAX { 0 } else { self.shown + 1 };
                newest = Some(img);
            }
        }
        if let Some(img) = newest {
            match &mut self.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("stinger", img, egui::TextureOptions::LINEAR)),
            }
        }
    }

    /// After use: get ready for the next time.
    pub fn rest(&mut self) {
        if self.shown != usize::MAX {
            self.tex = None;
            self.arm();
        }
    }
}

impl Drop for Stinger {
    fn drop(&mut self) {
        self.stop();
    }
}

// ------------------------------------------------------------------ Web pages

/// Edge or Chrome (used without a window to take pictures of web pages).
pub fn find_browser() -> Option<std::path::PathBuf> {
    let mut c: Vec<std::path::PathBuf> = Vec::new();
    for base in [std::env::var("ProgramFiles(x86)").ok(), std::env::var("ProgramFiles").ok(), std::env::var("LOCALAPPDATA").ok()].into_iter().flatten() {
        c.push(std::path::Path::new(&base).join("Microsoft\\Edge\\Application\\msedge.exe"));
        c.push(std::path::Path::new(&base).join("Google\\Chrome\\Application\\chrome.exe"));
    }
    c.into_iter().find(|p| p.exists())
}

/// Takes a picture of the web page every `secs` seconds until `stop` is set.
pub fn web_worker(id: u32, url: String, secs: f32, transparent: bool, zoom: f32, stop: Arc<AtomicBool>, tx: Sender<(u32, Result<egui::ColorImage, String>)>) {
    std::thread::spawn(move || {
        let Some(browser) = find_browser() else {
            let _ = tx.send((id, Err("Kein Edge oder Chrome gefunden – wird für Webseiten gebraucht".into())));
            return;
        };
        let dir = std::env::temp_dir().join("takedeck_browser");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(format!("seite_{id}.png"));
        while !stop.load(Ordering::Relaxed) {
            let mut cmd = Command::new(&browser);
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000);
            cmd.args(["--headless=new", "--disable-gpu", "--hide-scrollbars", "--mute-audio", "--no-first-run", "--virtual-time-budget=2500"])
                .arg(format!("--window-size={:.0},{:.0}", 1920.0 / zoom.clamp(0.25, 5.0), 1080.0 / zoom.clamp(0.25, 5.0)))
                .arg(format!("--force-device-scale-factor={}", zoom.clamp(0.25, 5.0)))
                .arg(format!("--user-data-dir={}", dir.join("profil").display()))
                .arg(format!("--screenshot={}", file.display()));
            if transparent {
                cmd.arg("--default-background-color=00000000");
            }
            cmd.arg(&url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            let res = match cmd.spawn() {
                Ok(mut ch) => {
                    // a page that never finishes loading must not block forever
                    let until = Instant::now() + Duration::from_secs(25);
                    loop {
                        match ch.try_wait() {
                            Ok(Some(_)) => break,
                            _ if Instant::now() > until => {
                                let _ = ch.kill();
                                break;
                            }
                            _ => std::thread::sleep(Duration::from_millis(100)),
                        }
                    }
                    image::open(&file)
                        .map(|img| {
                            let img = img.to_rgba8();
                            egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
                        })
                        .map_err(|_| "Webseite ließ sich nicht laden".to_string())
                }
                Err(e) => Err(format!("Browser ließ sich nicht starten: {e}")),
            };
            if stop.load(Ordering::Relaxed) || tx.send((id, res)).is_err() {
                break;
            }
            let until = Instant::now() + Duration::from_secs_f32(secs.max(2.0));
            while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
}

#[cfg(test)]
mod feed_tests {
    use super::*;

    #[test]
    fn what_ffmpeg_says_about_files() {
        let f = parse_facts("  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 8000 kb/s, 50 fps, 50 tbr\n  Stream #0:1(und): Audio: aac (LC), 48000 Hz, stereo");
        assert!(f.audio && f.tagged && !f.alpha && f.fps == 50.0 && f.lines == 1080 && f.webm_alpha.is_none());
        let f = parse_facts("  Stream #0:0(eng): Video: vp9 (Profile 0), yuv420p(tv), 640x360, 25 fps\n    Metadata:\n      alpha_mode      : 1");
        assert!(f.alpha && !f.audio && f.webm_alpha == Some("libvpx-vp9"));
        assert!(parse_facts("  Stream #0:0: Video: prores (4444) (ap4h), yuva444p12le(bt709), 640x360, 25 fps").alpha);
    }

    #[test]
    fn size_from_the_avi_header() {
        let mut h = b"avih".to_vec();
        h.extend([0u8; 60]);
        h.extend(b"strh");
        h.extend([0u8; 60]);
        h.extend(b"strf");
        h.extend(40u32.to_le_bytes());
        h.extend(40u32.to_le_bytes());
        h.extend(1920i32.to_le_bytes());
        h.extend((-1080i32).to_le_bytes());
        assert_eq!(avi_size(&h), Some((1920, 1080)));
        assert_eq!(avi_size(b"nichts"), None);
    }

    #[test]
    fn pictures_in_order() {
        let slot: FrameSlot = Default::default();
        let q = InOrder::new(slot.clone(), 4);
        for k in 0..5u8 {
            *slot.lock().unwrap() = Some(Arc::new(vec![k; 4]));
            std::thread::sleep(Duration::from_millis(40));
        }
        assert_eq!(q.keep(3), 2);
        for k in 2..5u8 {
            assert_eq!(q.next(Instant::now()).unwrap()[0], k);
        }
        assert!(q.next(Instant::now()).is_none());
    }
}
