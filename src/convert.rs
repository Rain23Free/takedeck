//! File jobs with ffmpeg in the background: converting media files and simple video tools
//! (cut, join, remove sound, still picture). Each job reports real progress and can be stopped.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const TARGETS: [&str; 8] = [
    "MP4 (H.264) – läuft überall, auch in TakeDeck",
    "MP4 (H.265) – kleinere Dateien",
    "MOV (ProRes) – für den Schnitt",
    "WebM (VP9)",
    "MP3 – nur Ton",
    "WAV – nur Ton",
    "GIF – kurze Bewegtbilder",
    "PNG-Bilderfolge",
];
pub const SIZES: [(&str, u32); 5] = [("wie das Original", 0), ("2160p", 2160), ("1080p", 1080), ("720p", 720), ("480p", 480)];

/// ffmpeg output options and file ending for a conversion target.
pub fn target_args(target: usize, height: u32) -> (Vec<String>, &'static str) {
    let scale = |v: &mut Vec<String>| {
        if height > 0 {
            v.extend(["-vf".into(), format!("scale=-2:{height}:flags=bicubic")]);
        }
    };
    let mut a: Vec<String> = Vec::new();
    let ext = match target {
        1 => {
            scale(&mut a);
            a.extend(["-c:v", "libx265", "-preset", "medium", "-crf", "24", "-tag:v", "hvc1", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
            "mp4"
        }
        2 => {
            scale(&mut a);
            a.extend(["-c:v", "prores_ks", "-profile:v", "2", "-pix_fmt", "yuv422p10le", "-c:a", "pcm_s16le"].map(String::from));
            "mov"
        }
        3 => {
            scale(&mut a);
            a.extend(["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "32", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4", "-c:a", "libopus", "-b:a", "128k"].map(String::from));
            "webm"
        }
        4 => {
            a.extend(["-vn", "-c:a", "libmp3lame", "-b:a", "256k"].map(String::from));
            "mp3"
        }
        5 => {
            a.extend(["-vn", "-c:a", "pcm_s16le", "-ar", "48000"].map(String::from));
            "wav"
        }
        6 => {
            let h = if height > 0 { height.min(480) } else { 360 };
            a.extend(["-vf".into(), format!("fps=12,scale=-2:{h}:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse"), "-an".into()]);
            "gif"
        }
        7 => {
            scale(&mut a);
            a.extend(["-an".into()]);
            "png"
        }
        _ => {
            scale(&mut a);
            a.extend(["-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
            "mp4"
        }
    };
    (a, ext)
}

/// Free file name next to `src` (or in `dir`) with a new ending: "Name (umgewandelt).mp4".
pub fn out_name(src: &Path, dir: Option<&Path>, tag: &str, ext: &str) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Datei".into());
    let dir = dir.map(Path::to_path_buf).or_else(|| src.parent().map(Path::to_path_buf)).unwrap_or_default();
    if ext == "png" {
        let folder = dir.join(format!("{stem} ({tag})"));
        return folder.join("Bild_%05d.png");
    }
    let mut p = dir.join(format!("{stem} ({tag}).{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({tag} {n}).{ext}"));
        n += 1;
    }
    p
}

/// Length of a media file in seconds.
pub fn duration(ffmpeg: &str, file: &Path) -> Option<f64> {
    let probe = ffprobe_of(ffmpeg);
    let mut cmd = std::process::Command::new(probe);
    cmd.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(file);
    hide(&mut cmd);
    let out = cmd.output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// Picture size, frame rate and scan type of the first video track, e.g. "1920 × 1080 · 25 B/s · Vollbilder".
pub fn video_info(ffmpeg: &str, file: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(ffprobe_of(ffmpeg));
    cmd.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,r_frame_rate,field_order,codec_name", "-of", "default=noprint_wrappers=1"]).arg(file);
    hide(&mut cmd);
    let out = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{k}=")).map(|v| v.trim().to_string()));
    let (w, h) = (get("width")?, get("height")?);
    let fps = get("r_frame_rate").and_then(|r| {
        let (a, b) = r.split_once('/')?;
        let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
        (b > 0.0).then(|| a / b)
    });
    let scan = match get("field_order").as_deref() {
        Some("tt") | Some("bb") | Some("tb") | Some("bt") => "Halbbilder",
        _ => "Vollbilder",
    };
    let fps = fps.map_or("?".to_string(), |f| if (f - f.round()).abs() < 0.01 { format!("{f:.0}") } else { format!("{f:.2}") });
    Some(format!("{w} × {h} · {fps} B/s · {scan} · {}", get("codec_name").unwrap_or_default()))
}

fn ffprobe_of(ffmpeg: &str) -> String {
    let p = Path::new(ffmpeg);
    match p.parent().filter(|d| !d.as_os_str().is_empty()) {
        Some(d) => d.join(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" }).to_string_lossy().to_string(),
        None => "ffprobe".into(),
    }
}

fn hide(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd;
}

/// One step: ffmpeg arguments (inputs and outputs) and how long its result will be (seconds).
pub struct Step {
    pub label: String,
    pub args: Vec<String>,
    pub secs: f64,
    pub output: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Running { step: usize, of: usize, part: f32, label: String },
    Done(Vec<PathBuf>),
    Failed(String),
    Cancelled,
}

pub struct Job {
    pub state: Arc<Mutex<JobState>>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn start(ffmpeg: &str, steps: Vec<Step>) -> Job {
        let n = steps.len();
        let state = Arc::new(Mutex::new(JobState::Running { step: 0, of: n, part: 0.0, label: steps.first().map(|s| s.label.clone()).unwrap_or_default() }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (st, cc, ffmpeg) = (state.clone(), cancel.clone(), ffmpeg.to_string());
        std::thread::spawn(move || {
            let mut made = Vec::new();
            for (i, s) in steps.into_iter().enumerate() {
                *st.lock().unwrap() = JobState::Running { step: i, of: n, part: 0.0, label: s.label.clone() };
                if let Some(dir) = s.output.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let mut cmd = crate::media::ffmpeg_cmd(&ffmpeg);
                cmd.args(["-hide_banner", "-loglevel", "error", "-nostats", "-progress", "pipe:1", "-y"]).args(&s.args).arg(&s.output);
                cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        *st.lock().unwrap() = JobState::Failed(format!("ffmpeg startet nicht: {e}"));
                        return;
                    }
                };
                let err_text = Arc::new(Mutex::new(String::new()));
                if let Some(mut e) = child.stderr.take() {
                    let et = err_text.clone();
                    std::thread::spawn(move || {
                        let mut t = String::new();
                        let _ = std::io::Read::read_to_string(&mut e, &mut t);
                        *et.lock().unwrap() = t;
                    });
                }
                let out = child.stdout.take().unwrap();
                let (st2, cc2, label, total) = (st.clone(), cc.clone(), s.label.clone(), s.secs.max(0.01));
                let reader = std::thread::spawn(move || {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        if cc2.load(Ordering::Relaxed) {
                            break;
                        }
                        if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                            if let Ok(us) = v.trim().parse::<f64>() {
                                let part = ((us / 1e6) / total).clamp(0.0, 1.0) as f32;
                                *st2.lock().unwrap() = JobState::Running { step: i, of: n, part, label: label.clone() };
                            }
                        }
                    }
                });
                let status = loop {
                    if cc.load(Ordering::Relaxed) {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = reader.join();
                        // half-written file is of no use
                        if s.output.extension().is_some_and(|e| e != "png") {
                            let _ = std::fs::remove_file(&s.output);
                        }
                        *st.lock().unwrap() = JobState::Cancelled;
                        return;
                    }
                    match child.try_wait() {
                        Ok(Some(x)) => break x,
                        Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                        Err(e) => {
                            *st.lock().unwrap() = JobState::Failed(e.to_string());
                            return;
                        }
                    }
                };
                let _ = reader.join();
                if !status.success() {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    let t = err_text.lock().unwrap().clone();
                    let last = t.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unbekannter Fehler").trim().to_string();
                    *st.lock().unwrap() = JobState::Failed(format!("{}: {last}", s.label));
                    return;
                }
                made.push(s.output);
            }
            *st.lock().unwrap() = JobState::Done(made);
        });
        Job { state, cancel }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn state(&self) -> JobState {
        self.state.lock().unwrap().clone()
    }
}

/// Steps to convert files.
pub fn convert_steps(ffmpeg: &str, files: &[PathBuf], target: usize, height: u32, dir: Option<&Path>) -> Vec<Step> {
    let (args, ext) = target_args(target, height);
    files
        .iter()
        .map(|f| {
            let out = out_name(f, dir, "umgewandelt", ext);
            let mut a: Vec<String> = vec!["-i".into(), f.to_string_lossy().to_string()];
            a.extend(args.iter().cloned());
            let secs = duration(ffmpeg, f).unwrap_or(1.0);
            Step { label: f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), args: a, secs, output: out }
        })
        .collect()
}

/// Cut a part out of a video. `exact`: new compression (frame-exact), otherwise copied (fast, starts at a key picture).
pub fn cut_step(file: &Path, from: f64, to: f64, exact: bool) -> Step {
    let ext = file.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "mp4".into());
    let (out_ext, codec): (String, Vec<&str>) = if exact {
        ("mp4".into(), vec!["-c:v", "libx264", "-preset", "fast", "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k"])
    } else {
        (ext, vec!["-c", "copy", "-avoid_negative_ts", "make_zero"])
    };
    let out = out_name(file, None, "Ausschnitt", &out_ext);
    let len = (to - from).max(0.1);
    let mut a: Vec<String> = vec!["-ss".into(), format!("{from:.3}"), "-i".into(), file.to_string_lossy().to_string(), "-t".into(), format!("{len:.3}")];
    a.extend(codec.into_iter().map(String::from));
    Step { label: "Ausschnitt".into(), args: a, secs: len, output: out }
}

/// Join several videos one after the other (pictures brought to the first one's size, new compression).
pub fn join_step(ffmpeg: &str, files: &[PathBuf], height: u32) -> Option<Step> {
    let first = files.first()?;
    let h = if height > 0 { height } else { 1080 };
    let w = ((h as f32 * 16.0 / 9.0) / 2.0).round() as u32 * 2;
    let mut a: Vec<String> = Vec::new();
    let mut total = 0.0;
    for f in files {
        a.extend(["-i".into(), f.to_string_lossy().to_string()]);
        total += duration(ffmpeg, f).unwrap_or(1.0);
    }
    let mut graph = String::new();
    for k in 0..files.len() {
        graph.push_str(&format!(
            "[{k}:v]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=30,format=yuv420p[v{k}];[{k}:a]aresample=48000,aformat=channel_layouts=stereo[a{k}];"
        ));
    }
    for k in 0..files.len() {
        graph.push_str(&format!("[v{k}][a{k}]"));
    }
    graph.push_str(&format!("concat=n={}:v=1:a=1[v][a]", files.len()));
    a.extend(["-filter_complex".into(), graph, "-map".into(), "[v]".into(), "-map".into(), "[a]".into()]);
    a.extend(["-c:v", "libx264", "-preset", "fast", "-crf", "20", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
    Some(Step { label: "Zusammenfügen".into(), args: a, secs: total, output: out_name(first, None, "zusammengefügt", "mp4") })
}

/// The video without sound (copied, fast).
pub fn mute_step(ffmpeg: &str, file: &Path) -> Step {
    let ext = file.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "mp4".into());
    Step {
        label: "Ton entfernen".into(),
        args: vec!["-i".into(), file.to_string_lossy().to_string(), "-an".into(), "-c:v".into(), "copy".into()],
        secs: duration(ffmpeg, file).unwrap_or(1.0),
        output: out_name(file, None, "ohne Ton", &ext),
    }
}

/// One picture at a point in time as PNG.
pub fn still_step(file: &Path, at: f64) -> Step {
    Step {
        label: "Standbild".into(),
        args: vec!["-ss".into(), format!("{at:.3}"), "-i".into(), file.to_string_lossy().to_string(), "-frames:v".into(), "1".into()],
        secs: 0.04,
        output: out_name(file, None, &format!("Standbild {:.1} s", at), "png.single"),
    }
    .fix_png()
}

impl Step {
    fn fix_png(mut self) -> Step {
        // "png.single" marks a single picture (not a picture series)
        let s = self.output.to_string_lossy().replace(".png.single", ".png");
        self.output = PathBuf::from(s);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_clip(dir: &Path, name: &str, secs: u32, size: &str) -> PathBuf {
        let p = dir.join(name);
        let ok = crate::media::ffmpeg_cmd("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", &format!("testsrc2=size={size}:rate=25"), "-f", "lavfi", "-i", "sine=f=330:r=48000", "-t", &secs.to_string()])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", "-y"])
            .arg(&p)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        p
    }

    fn wait(job: &Job) -> JobState {
        let mut saw_progress = false;
        for _ in 0..1200 {
            let s = job.state();
            match s {
                JobState::Running { part, .. } if part > 0.0 => saw_progress = true,
                JobState::Running { .. } => {}
                other => {
                    let _ = saw_progress;
                    return other;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("Auftrag hängt");
    }

    /// Converting, cutting, joining, removing sound and a still picture all give working files.
    #[test]
    fn tools_make_files() {
        let dir = std::env::temp_dir().join(format!("takedeck-conv-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let a = make_clip(&dir, "a.mp4", 4, "640x360");
        let b = make_clip(&dir, "b.mov", 2, "320x240");
        for target in [0usize, 4, 5, 6] {
            let job = Job::start("ffmpeg", convert_steps("ffmpeg", &[a.clone()], target, 360, None));
            match wait(&job) {
                JobState::Done(files) => assert!(std::fs::metadata(&files[0]).unwrap().len() > 1000, "Ziel {target}"),
                other => panic!("Ziel {target}: {other:?}"),
            }
        }
        let job = Job::start("ffmpeg", vec![cut_step(&a, 1.0, 3.0, true)]);
        let JobState::Done(f) = wait(&job) else { panic!("Ausschnitt") };
        let d = duration("ffmpeg", &f[0]).unwrap();
        assert!((d - 2.0).abs() < 0.2, "Ausschnitt {d}");
        let job = Job::start("ffmpeg", vec![join_step("ffmpeg", &[a.clone(), b.clone()], 360).unwrap()]);
        let JobState::Done(f) = wait(&job) else { panic!("Zusammenfügen") };
        let d = duration("ffmpeg", &f[0]).unwrap();
        assert!((d - 6.0).abs() < 0.3, "zusammen {d}");
        let job = Job::start("ffmpeg", vec![mute_step("ffmpeg", &a), still_step(&a, 2.0)]);
        let JobState::Done(f) = wait(&job) else { panic!("ohne Ton / Standbild") };
        assert_eq!(f.len(), 2);
        assert!(f[1].extension().unwrap() == "png" && f[1].exists());
        // stopping a long job ends it and removes the half file
        let long = make_clip(&dir, "long.mp4", 60, "1280x720");
        let job = Job::start("ffmpeg", convert_steps("ffmpeg", &[long], 1, 0, None));
        std::thread::sleep(std::time::Duration::from_millis(800));
        job.cancel();
        assert_eq!(wait(&job), JobState::Cancelled);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
