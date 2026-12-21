//! Real video in and out, done by the ffmpeg program:
//! - `Feed`: plays a video file or a camera and delivers RGBA frames,
//! - `Encoder`: takes RGBA frames and writes a file or sends a livestream,
//! - `Capture`: turns screenshots of the broadcast picture into frames of a fixed size.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::audio::{self, AudioBuf};

pub type FrameSlot = Arc<Mutex<Option<Arc<Vec<u8>>>>>;
type Log = Arc<Mutex<Vec<String>>>;

/// Decode video files and streams with the graphics card (set from the settings).
pub static HW_DECODE: AtomicBool = AtomicBool::new(false);

/// Frame size of video files and cameras inside TakeDeck.
pub const FEED_W: u32 = 960;
pub const FEED_H: u32 = 540;

pub fn ffmpeg_cmd(path: &str) -> Command {
    let exe = if path.trim().is_empty() { "ffmpeg" } else { path.trim() };
    #[allow(unused_mut)]
    let mut c = Command::new(exe);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // no console window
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

pub struct Feed {
    child: Child,
    pub slot: FrameSlot,
    pub seq: Arc<AtomicU64>,
    log: Log,
    ended: Arc<AtomicBool>,
    /// Sound track (video files).
    pub audio: Option<AudioFeed>,
}

impl Feed {
    /// `look`: extra picture filters (colour correction, green screen), may be empty.
    fn start(ffmpeg: &str, input: Vec<String>, look: &str) -> Result<Feed, String> {
        let (w, h) = (FEED_W, FEED_H);
        let extra = if look.is_empty() { String::new() } else { format!("{look},") };
        let vf = format!("scale={w}:{h}:force_original_aspect_ratio=decrease,{extra}format=rgba,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black@0");
        let mut full = input;
        full.extend(["-an".to_string(), "-vf".to_string(), vf]);
        Feed::spawn(ffmpeg, full)
    }

    /// Runs ffmpeg with `args` (inputs and picture options) and reads 960×540 RGBA pictures.
    fn spawn(ffmpeg: &str, args: Vec<String>) -> Result<Feed, String> {
        let (w, h) = (FEED_W, FEED_H);
        let mut cmd = ffmpeg_cmd(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error"])
            .args(&args)
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(spawn_err)?;
        let mut out = child.stdout.take().ok_or("keine Bilddaten")?;
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        if let Some(err) = child.stderr.take() {
            read_messages(err, log.clone(), None);
        }
        let slot: FrameSlot = Arc::new(Mutex::new(None));
        let seq = Arc::new(AtomicU64::new(0));
        let ended = Arc::new(AtomicBool::new(false));
        {
            let (slot, seq, ended) = (slot.clone(), seq.clone(), ended.clone());
            std::thread::spawn(move || {
                let mut buf = vec![0u8; (w * h * 4) as usize];
                loop {
                    if out.read_exact(&mut buf).is_err() {
                        ended.store(true, Ordering::Relaxed);
                        break;
                    }
                    *slot.lock().unwrap() = Some(Arc::new(buf.clone()));
                    seq.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        Ok(Feed { child, slot, seq, log, ended, audio: None })
    }

    /// Plays a video file from `from` seconds on.
    pub fn video(ffmpeg: &str, path: &str, looping: bool, from: f64, look: &str) -> Result<Feed, String> {
        if !path.starts_with("concat:") && !std::path::Path::new(path).exists() {
            return Err("Videodatei nicht gefunden".into());
        }
        let mut a: Vec<String> = vec!["-re".into()];
        if HW_DECODE.load(Ordering::Relaxed) {
            a.extend(["-hwaccel".into(), "auto".into()]);
        }
        if looping {
            a.extend(["-stream_loop".into(), "-1".into()]);
        }
        if from > 0.05 {
            a.extend(["-ss".into(), format!("{from:.3}")]);
        }
        a.extend(["-i".into(), path.into()]);
        // picture and sound start together; the sound player stays silent if there is no sound track
        let audio = AudioFeed::start(ffmpeg, a.clone(), 2.0).ok();
        let mut f = Feed::start(ffmpeg, a, look)?;
        f.audio = audio;
        Ok(f)
    }

    /// Sound file: plays the sound and shows its moving sound wave.
    pub fn music(ffmpeg: &str, path: &str, looping: bool, from: f64) -> Result<Feed, String> {
        if !std::path::Path::new(path).exists() {
            return Err("Datei nicht gefunden".into());
        }
        let mut a: Vec<String> = vec!["-re".into()];
        if looping {
            a.extend(["-stream_loop".into(), "-1".into()]);
        }
        if from > 0.05 {
            a.extend(["-ss".into(), format!("{from:.3}")]);
        }
        a.extend(["-i".into(), path.into()]);
        let audio = AudioFeed::start(ffmpeg, a.clone(), 2.0).ok();
        let (w, h) = (FEED_W, FEED_H);
        let mut full = a;
        full.extend([
            "-filter_complex".into(),
            format!("[0:a:0]showwaves=s={w}x{h}:mode=cline:rate=25:colors=0x7aa7e6|0xb48ce0,format=rgba[v]"),
            "-map".into(),
            "[v]".into(),
        ]);
        let mut f = Feed::spawn(ffmpeg, full)?;
        f.audio = audio;
        Ok(f)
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
        let audio = AudioFeed::start(ffmpeg, a.clone(), 1.0).ok();
        let mut f = Feed::start(ffmpeg, a, look)?;
        f.audio = audio;
        Ok(f)
    }

    /// Numbered pictures of a folder (name_0001.png, name_0002.png …) played as a video.
    pub fn sequence(ffmpeg: &str, folder: &str, fps: f32, looping: bool, look: &str) -> Result<Feed, String> {
        let (pattern, start) = crate::extras::sequence_pattern(folder)?;
        let mut a: Vec<String> = vec!["-re".into(), "-framerate".into(), format!("{:.3}", fps.clamp(1.0, 120.0))];
        if looping {
            a.extend(["-loop".into(), "1".into()]);
        }
        a.extend(["-start_number".into(), start.to_string(), "-i".into(), pattern]);
        Feed::start(ffmpeg, a, look)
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
        Feed::start(ffmpeg, a, look)
    }

    pub fn device(ffmpeg: &str, name: &str, look: &str) -> Result<Feed, String> {
        #[cfg(windows)]
        let a: Vec<String> = vec!["-f".into(), "dshow".into(), "-rtbufsize".into(), "200M".into(), "-i".into(), format!("video={name}")];
        #[cfg(target_os = "macos")]
        let a: Vec<String> = vec!["-f".into(), "avfoundation".into(), "-i".into(), name.into()];
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let a: Vec<String> = vec!["-f".into(), "v4l2".into(), "-i".into(), name.into()];
        Feed::start(ffmpeg, a, look)
    }

    /// The player has stopped (end of file, error or connection lost).
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    /// Ended with an error (a video that simply finished returns None).
    pub fn error(&self) -> Option<String> {
        if self.ended.load(Ordering::Relaxed) {
            last_message(&self.log)
        } else {
            None
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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

pub struct Encoder {
    pub target: String,
    /// Frames written and frames that had to repeat the previous picture.
    pub frames: Arc<AtomicU64>,
    pub repeats: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    pub progress: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    ok: Arc<AtomicBool>,
    log: Log,
}

impl Encoder {
    /// `out` are ffmpeg's output options (codec etc.), the target comes last.
    /// `sound`: the mixed sound (48 kHz stereo blocks) that goes into the file/stream.
    pub fn start(ffmpeg: &str, w: u32, h: u32, fps: f32, slot: FrameSlot, sound: Option<Receiver<Vec<f32>>>, out: Vec<String>, target: String) -> Result<Encoder, String> {
        let mut cmd = ffmpeg_cmd(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostats", "-progress", "pipe:2"])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-framerate", &format!("{fps:.3}"), "-i", "pipe:0"]);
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
        cmd.args(&out).arg("-y").arg(&target).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(spawn_err)?;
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
        if let (Some(l), Some(rx)) = (listener, sound) {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let _ = l.set_nonblocking(true);
                let until = Instant::now() + Duration::from_secs(15);
                let mut sock = loop {
                    match l.accept() {
                        Ok((s, _)) => break s,
                        Err(_) if Instant::now() < until && !stop.load(Ordering::Relaxed) => std::thread::sleep(Duration::from_millis(5)),
                        Err(_) => return,
                    }
                };
                let _ = sock.set_nonblocking(false);
                let _ = sock.set_nodelay(true);
                let mut bytes = Vec::new();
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
                let _ = sock.shutdown(std::net::Shutdown::Both);
            });
        }
        {
            let (stop, done, ok, frames, repeats) = (stop.clone(), done.clone(), ok.clone(), frames.clone(), repeats.clone());
            std::thread::spawn(move || {
                let mut last: Option<Arc<Vec<u8>>> = None;
                let size = (w * h * 4) as usize;
                let mut black = vec![0u8; size];
                for px in black.chunks_mut(4) {
                    px[3] = 255;
                }
                let black = Arc::new(black);
                let step = Duration::from_secs_f32(1.0 / fps.max(1.0));
                let mut next = Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    let frame = slot.lock().unwrap().clone().filter(|f| f.len() == size).unwrap_or_else(|| black.clone());
                    frames.fetch_add(1, Ordering::Relaxed);
                    if last.as_ref().is_some_and(|l| Arc::ptr_eq(l, &frame)) {
                        repeats.fetch_add(1, Ordering::Relaxed);
                    }
                    if stdin.write_all(&frame).is_err() {
                        break;
                    }
                    last = Some(frame);
                    next += step;
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else if now - next > Duration::from_secs(1) {
                        next = now;
                    }
                }
                drop(stdin);
                let status = child.wait();
                ok.store(status.map(|s| s.success()).unwrap_or(false), Ordering::Relaxed);
                done.store(true, Ordering::Relaxed);
            });
        }
        Ok(Encoder { target, frames, repeats, stop, progress, done, ok, log })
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

// ------------------------------------------------------------------ Capture

pub struct Capture {
    tx: Sender<(Arc<egui::ColorImage>, [usize; 4])>,
    busy: Arc<AtomicBool>,
    pub slot: FrameSlot,
    pub w: u32,
    pub h: u32,
}

impl Capture {
    pub fn new(w: u32, h: u32) -> Capture {
        let (tx, rx) = channel::<(Arc<egui::ColorImage>, [usize; 4])>();
        let busy = Arc::new(AtomicBool::new(false));
        let slot: FrameSlot = Arc::new(Mutex::new(None));
        {
            let (busy, slot) = (busy.clone(), slot.clone());
            std::thread::spawn(move || {
                while let Ok((img, [x0, y0, x1, y1])) = rx.recv() {
                    let iw = img.size[0];
                    let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
                    if cw > 1 && ch > 1 {
                        let mut buf = Vec::with_capacity(cw * ch * 4);
                        for y in y0..y1 {
                            for x in x0..x1 {
                                let c = img.pixels[y * iw + x];
                                buf.extend_from_slice(&[c.r(), c.g(), c.b(), 255]);
                            }
                        }
                        if let Some(im) = image::RgbaImage::from_raw(cw as u32, ch as u32, buf) {
                            let out = if cw as u32 == w && ch as u32 == h {
                                im
                            } else {
                                image::imageops::resize(&im, w, h, image::imageops::FilterType::Triangle)
                            };
                            *slot.lock().unwrap() = Some(Arc::new(out.into_raw()));
                        }
                    }
                    busy.store(false, Ordering::Relaxed);
                }
            });
        }
        Capture { tx, busy, slot, w, h }
    }

    /// Hand over a window picture and the part (in pixels) that shows the broadcast.
    pub fn submit(&self, img: Arc<egui::ColorImage>, crop: [usize; 4]) {
        // empty picture (window minimised) or nothing to cut out: keep the last frame
        if img.size[0] == 0 || img.size[1] == 0 || crop[2] <= crop[0] + 1 || crop[3] <= crop[1] + 1 {
            return;
        }
        if self.busy.swap(true, Ordering::Relaxed) {
            return; // still working on the last one: skip this frame
        }
        if self.tx.send((img, crop)).is_err() {
            self.busy.store(false, Ordering::Relaxed);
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

// ------------------------------------------------------------------ Replay

/// Keeps the last seconds of the broadcast (small JPEG pictures) for replays.
pub struct ReplayBuffer {
    tx: Sender<(f64, Arc<Vec<u8>>)>,
    ring: Arc<Mutex<std::collections::VecDeque<(f64, Arc<Vec<u8>>)>>>,
}

impl ReplayBuffer {
    pub fn new(w: u32, h: u32, keep_secs: f64) -> ReplayBuffer {
        let (tx, rx) = channel::<(f64, Arc<Vec<u8>>)>();
        let ring: Arc<Mutex<std::collections::VecDeque<(f64, Arc<Vec<u8>>)>>> = Arc::new(Mutex::new(Default::default()));
        {
            let ring = ring.clone();
            std::thread::spawn(move || {
                while let Ok((t, rgba)) = rx.recv() {
                    if rgba.len() != (w * h * 4) as usize {
                        continue;
                    }
                    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                    let mut out = Vec::new();
                    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
                    if image::ImageEncoder::write_image(enc, &rgb, w, h, image::ExtendedColorType::Rgb8).is_err() {
                        continue;
                    }
                    let mut r = ring.lock().unwrap();
                    r.push_back((t, Arc::new(out)));
                    while r.front().is_some_and(|f| f.0 < t - keep_secs) {
                        r.pop_front();
                    }
                }
            });
        }
        ReplayBuffer { tx, ring }
    }

    pub fn push(&self, t: f64, frame: Arc<Vec<u8>>) {
        let _ = self.tx.send((t, frame));
    }

    /// The newest picture taken at or before `t` (for delayed sources).
    pub fn at(&self, t: f64) -> Option<(f64, Arc<Vec<u8>>)> {
        let r = self.ring.lock().unwrap();
        r.iter().rev().find(|f| f.0 <= t).cloned()
    }

    /// Pictures of the last `secs` seconds (oldest first).
    pub fn last(&self, secs: f64) -> Vec<(f64, Arc<Vec<u8>>)> {
        let r = self.ring.lock().unwrap();
        let end = r.back().map_or(0.0, |b| b.0);
        r.iter().filter(|f| f.0 >= end - secs).cloned().collect()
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

/// Decodes a short video completely (with transparency) into pictures of 960×540,
/// at most `max_secs` long, `fps` pictures per second.
pub fn decode_all(ffmpeg: &str, path: &str, fps: f32, max_secs: f32) -> Result<Vec<egui::ColorImage>, String> {
    if !std::path::Path::new(path).exists() {
        return Err("Datei nicht gefunden".into());
    }
    let (w, h) = (FEED_W, FEED_H);
    let mut cmd = ffmpeg_cmd(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    // WebM videos keep their transparency only with this decoder
    if path.to_lowercase().ends_with(".webm") {
        cmd.args(["-c:v", "libvpx-vp9"]);
    }
    let out = cmd
        .args(["-i", path, "-t", &format!("{max_secs}"), "-an"])
        .args(["-vf", &format!("fps={fps},scale={w}:{h}:force_original_aspect_ratio=decrease,format=rgba,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black@0")])
        .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null())
        .output()
        .map_err(spawn_err)?;
    let size = (w * h * 4) as usize;
    if out.stdout.len() < size {
        let msg = String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("keine Bilder").to_string();
        return Err(msg);
    }
    Ok(out.stdout.chunks_exact(size).map(|c| egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], c)).collect())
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
pub fn web_worker(id: u32, url: String, secs: f32, transparent: bool, stop: Arc<AtomicBool>, tx: Sender<(u32, Result<egui::ColorImage, String>)>) {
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
            cmd.args(["--headless=new", "--disable-gpu", "--hide-scrollbars", "--mute-audio", "--no-first-run", "--window-size=1280,720", "--virtual-time-budget=2500"])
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
