//! Stream delay and network buffer: the finished stream (MPEG-TS) comes in over a local
//! connection, waits the set time and is then passed on unchanged by a second ffmpeg.
//! When the destination drops, the second ffmpeg starts again by itself; meanwhile
//! up to "network buffer" seconds are kept.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Queue {
    chunks: VecDeque<(Instant, Vec<u8>)>,
    bytes: usize,
    closed: bool,
}

pub struct DelayRelay {
    /// Where the encoder sends its stream (this computer only).
    pub local: String,
    /// The real destination.
    pub target: String,
    /// Last problem ("" = fine).
    pub error: Arc<Mutex<String>>,
    /// Bytes handed to the destination / thrown away because the buffer was full.
    pub sent: Arc<AtomicU64>,
    pub dropped: Arc<AtomicU64>,
    /// Seconds of stream waiting right now.
    pub waiting: Arc<Mutex<f32>>,
    pub delay: f32,
    stop: Arc<AtomicBool>,
}

impl DelayRelay {
    /// `out` = ffmpeg output options for the destination (e.g. `-f flv`), the stream is copied unchanged.
    pub fn start(ffmpeg: &str, delay: f32, buffer: f32, kbps: u32, out: Vec<String>, target: String) -> Result<DelayRelay, String> {
        let l = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Stream-Verzögerung: {e}"))?;
        let port = l.local_addr().map_err(|e| e.to_string())?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let q = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let error = Arc::new(Mutex::new(String::new()));
        let sent = Arc::new(AtomicU64::new(0));
        let dropped = Arc::new(AtomicU64::new(0));
        let waiting = Arc::new(Mutex::new(0f32));
        let delay = delay.clamp(0.0, 600.0);
        // most bytes kept: the delay itself plus the network buffer, at the stream's bit rate (+50 %)
        let max_bytes = (((delay + buffer.max(1.0)) * kbps.max(500) as f32 * 1000.0 / 8.0) * 1.5) as usize;
        {
            let (stop, q, dropped) = (stop.clone(), q.clone(), dropped.clone());
            std::thread::spawn(move || {
                let _ = l.set_nonblocking(true);
                while !stop.load(Ordering::Relaxed) {
                    let Ok((mut s, _)) = l.accept() else {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    };
                    let _ = s.set_nonblocking(false);
                    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = vec![0u8; 64 * 1024];
                    while !stop.load(Ordering::Relaxed) {
                        let n = match s.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => n,
                            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
                            Err(_) => break,
                        };
                        let (m, cv) = &*q;
                        let mut g = m.lock().unwrap();
                        g.chunks.push_back((Instant::now(), buf[..n].to_vec()));
                        g.bytes += n;
                        // buffer full (destination too slow or gone): drop the oldest part
                        while g.bytes > max_bytes {
                            match g.chunks.pop_front() {
                                Some((_, c)) => {
                                    g.bytes -= c.len();
                                    dropped.fetch_add(c.len() as u64, Ordering::Relaxed);
                                }
                                None => break,
                            }
                        }
                        cv.notify_all();
                    }
                }
                let (m, cv) = &*q;
                m.lock().unwrap().closed = true;
                cv.notify_all();
            });
        }
        {
            let (stop, q, error, sent, waiting) = (stop.clone(), q.clone(), error.clone(), sent.clone(), waiting.clone());
            let (ffmpeg, target) = (ffmpeg.to_string(), target.clone());
            std::thread::spawn(move || {
                let hold = Duration::from_secs_f32(delay);
                while !stop.load(Ordering::Relaxed) {
                    let mut cmd = crate::media::ffmpeg_cmd(&ffmpeg);
                    // short look at the start: the stream's kind is known from its first packets
                    cmd.args(["-hide_banner", "-loglevel", "error", "-fflags", "+genpts", "-probesize", "200000", "-analyzeduration", "1500000"])
                        .args(["-f", "mpegts", "-i", "pipe:0", "-c", "copy"])
                        .args(&out)
                        .arg("-y")
                        .arg(&target)
                        .stdin(Stdio::piped())
                        .stdout(Stdio::null())
                        .stderr(Stdio::piped());
                    let mut child = match cmd.spawn() {
                        Ok(c) => c,
                        Err(e) => {
                            *error.lock().unwrap() = format!("ffmpeg startet nicht: {e}");
                            std::thread::sleep(Duration::from_secs(2));
                            continue;
                        }
                    };
                    let errlog = Arc::new(Mutex::new(String::new()));
                    if let Some(mut se) = child.stderr.take() {
                        let errlog = errlog.clone();
                        std::thread::spawn(move || {
                            let mut s = String::new();
                            let _ = se.read_to_string(&mut s);
                            if let Some(l) = s.lines().rev().find(|l| !l.trim().is_empty()) {
                                *errlog.lock().unwrap() = l.trim().to_string();
                            }
                        });
                    }
                    let mut stdin = child.stdin.take().unwrap();
                    let mut ok = true;
                    let mut first = true;
                    while ok && !stop.load(Ordering::Relaxed) {
                        let chunk = {
                            let (m, cv) = &*q;
                            let mut g = m.lock().unwrap();
                            loop {
                                if stop.load(Ordering::Relaxed) || (g.closed && g.chunks.is_empty()) {
                                    break None;
                                }
                                *waiting.lock().unwrap() = g.chunks.front().map_or(0.0, |c| c.0.elapsed().as_secs_f32());
                                match g.chunks.front() {
                                    Some((t, _)) if t.elapsed() >= hold => {
                                        let (_, c) = g.chunks.pop_front().unwrap();
                                        g.bytes -= c.len();
                                        break Some(c);
                                    }
                                    Some((t, _)) => {
                                        let left = hold.saturating_sub(t.elapsed()).min(Duration::from_millis(100));
                                        g = cv.wait_timeout(g, left).unwrap().0;
                                    }
                                    None => g = cv.wait_timeout(g, Duration::from_millis(100)).unwrap().0,
                                }
                            }
                        };
                        let Some(c) = chunk else {
                            break;
                        };
                        if stdin.write_all(&c).is_err() {
                            ok = false;
                        } else {
                            sent.fetch_add(c.len() as u64, Ordering::Relaxed);
                            if first {
                                first = false;
                                error.lock().unwrap().clear();
                            }
                        }
                    }
                    drop(stdin);
                    let until = Instant::now() + Duration::from_secs(3);
                    while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    if stop.load(Ordering::Relaxed) || q.0.lock().unwrap().closed {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                    let msg = errlog.lock().unwrap().clone();
                    *error.lock().unwrap() = if msg.is_empty() { "Verbindung unterbrochen – neuer Versuch …".to_string() } else { format!("{msg} – neuer Versuch …") };
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
        }
        Ok(DelayRelay { local: format!("tcp://127.0.0.1:{port}"), target, error, sent, dropped, waiting, delay, stop })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for DelayRelay {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test stream goes through a 3-second delay into a file: nothing arrives before, then everything.
    #[test]
    fn stream_arrives_later() {
        let dir = std::env::temp_dir().join(format!("takedeck-delay-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("out.ts");
        let _ = std::fs::remove_file(&file);
        let r = DelayRelay::start("ffmpeg", 3.0, 5.0, 20000, vec!["-f".into(), "mpegts".into()], file.to_string_lossy().to_string()).unwrap();
        let started = Instant::now();
        let enc = crate::media::ffmpeg_cmd("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=640x480:rate=25", "-t", "6"])
            // plenty of data, so the file fills beyond the write buffer of ffmpeg (256 KB) while running
            .args(["-c:v", "mpeg2video", "-q:v", "2", "-g", "25", "-f", "mpegts"])
            .arg(&r.local)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut enc = enc.unwrap();
        let mut first = None;
        let mut grows_at = None;
        while started.elapsed() < Duration::from_secs(15) {
            if first.is_none() && r.sent.load(Ordering::Relaxed) > 0 {
                first = Some(started.elapsed().as_secs_f32());
            }
            if grows_at.is_none() && std::fs::metadata(&file).is_ok_and(|m| m.len() > 0) {
                grows_at = Some(started.elapsed().as_secs_f32());
            }
            if matches!(enc.try_wait(), Ok(Some(_))) && started.elapsed() > Duration::from_secs(11) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = enc.wait();
        // stopping ends the second ffmpeg properly, the file is then complete
        r.stop();
        std::thread::sleep(Duration::from_millis(2500));
        let first = first.expect("nichts angekommen");
        assert!(first >= 2.9, "zu früh: {first}");
        assert!(first < 5.0, "zu spät: {first}");
        // the file must fill while the stream is running, not only at the end
        let g = grows_at.expect("Datei blieb leer");
        assert!(g < 7.0, "Datei wächst erst nach {g} s");
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
            .arg(&file)
            .output()
            .unwrap();
        let frames: u32 = String::from_utf8_lossy(&probe.stdout).chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
        eprintln!("Fehler: {} gesendet {}", r.error.lock().unwrap(), r.sent.load(Ordering::Relaxed));
        eprintln!("Datei {:?} Bytes, ffprobe: {} {}", std::fs::metadata(&file).map(|m| m.len()), String::from_utf8_lossy(&probe.stdout), String::from_utf8_lossy(&probe.stderr));
        r.stop();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(frames >= 140, "nur {frames} Bilder angekommen");
    }
}
