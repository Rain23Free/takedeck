//! Live web pages: Edge or Chrome runs without a window; the page's pictures come over the
//! browser's own control line (DevTools protocol, only reachable on this computer).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::audio::AudioBuf;
use eframe::egui;
use serde_json::{json, Value};

type Out = Sender<(u32, Result<egui::ColorImage, String>)>;

/// Small WebSocket client (text messages only).
struct Ws {
    s: TcpStream,
    buf: Vec<u8>,
    msg: Vec<u8>,
    id: u64,
}

impl Ws {
    fn open(port: u16, path: &str) -> Result<Ws, String> {
        let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        let _ = s.set_nodelay(true);
        s.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGFrZWRlY2stYnJvd3Nlcg==\r\nSec-WebSocket-Version: 13\r\n\r\n").map_err(|e| e.to_string())?;
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") && head.len() < 8192 {
            if s.read(&mut b).map_err(|e| e.to_string())? == 0 {
                break;
            }
            head.push(b[0]);
        }
        if !head.starts_with(b"HTTP/1.1 101") {
            return Err("Browser nimmt die Verbindung nicht an".into());
        }
        s.set_read_timeout(Some(Duration::from_millis(50))).map_err(|e| e.to_string())?;
        Ok(Ws { s, buf: Vec::new(), msg: Vec::new(), id: 0 })
    }

    fn frame(&mut self, op: u8, data: &[u8]) -> Result<(), String> {
        let mut f = vec![0x80 | op];
        match data.len() {
            n if n < 126 => f.push(0x80 | n as u8),
            n if n < 65536 => {
                f.push(0x80 | 126);
                f.extend((n as u16).to_be_bytes());
            }
            n => {
                f.push(0x80 | 127);
                f.extend((n as u64).to_be_bytes());
            }
        }
        let mask = [0x37u8, 0xfa, 0x21, 0x3d];
        f.extend(mask);
        f.extend(data.iter().enumerate().map(|(i, b)| b ^ mask[i & 3]));
        self.s.write_all(&f).map_err(|e| e.to_string())
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64, String> {
        self.id += 1;
        let t = json!({ "id": self.id, "method": method, "params": params }).to_string();
        self.frame(1, t.as_bytes())?;
        Ok(self.id)
    }

    /// Next message; None = nothing within a short time.
    fn next(&mut self) -> Result<Option<Value>, String> {
        loop {
            if let Some((op, fin, start, end)) = frame_in(&self.buf)? {
                let data: Vec<u8> = self.buf[start..end].to_vec();
                self.buf.drain(..end);
                match op {
                    8 => return Err("Browser hat die Verbindung beendet".into()),
                    9 => self.frame(10, &data)?,
                    10 => {}
                    _ => {
                        self.msg.extend(data);
                        if fin {
                            let m = std::mem::take(&mut self.msg);
                            return serde_json::from_slice(&m).map(Some).map_err(|e| e.to_string());
                        }
                    }
                }
                continue;
            }
            let mut part = [0u8; 65536];
            match self.s.read(&mut part) {
                Ok(0) => return Err("Browser wurde beendet".into()),
                Ok(n) => self.buf.extend(&part[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(None),
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

/// A whole WebSocket frame at the start of `b`: kind, last part, data from/to.
fn frame_in(b: &[u8]) -> Result<Option<(u8, bool, usize, usize)>, String> {
    if b.len() < 2 {
        return Ok(None);
    }
    let (len, start) = match b[1] & 0x7f {
        126 if b.len() >= 4 => (u16::from_be_bytes([b[2], b[3]]) as u64, 4),
        127 if b.len() >= 10 => (u64::from_be_bytes(b[2..10].try_into().unwrap()), 10),
        126 | 127 => return Ok(None),
        n => (n as u64, 2),
    };
    if len > 100_000_000 {
        return Err("zu große Nachricht vom Browser".into());
    }
    let end = start + len as usize;
    Ok((b.len() >= end).then_some((b[0] & 15, b[0] & 0x80 != 0, start, end)))
}

pub fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len() / 3 * 4 + 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            s.push(if k <= c.len() { A[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

pub fn unbase64(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut n, mut k) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        n = n << 6 | v as u32;
        k += 6;
        if k >= 8 {
            k -= 8;
            out.push((n >> k) as u8);
        }
    }
    out
}

struct Browser {
    child: Child,
    dir: std::path::PathBuf,
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // the helper processes need a moment to let go of their files
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(250));
                if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                    break;
                }
            }
        });
    }
}

/// Shows the page live until `stop` is set; starts the browser again if it breaks down.
pub fn live(id: u32, url: String, zoom: f32, transparent: bool, stop: Arc<AtomicBool>, tx: Out, sound: AudioBuf) {
    std::thread::spawn(move || {
        let mut quick = 0;
        let mut mute = false;
        while !stop.load(Ordering::Relaxed) {
            let since = Instant::now();
            if let Err(e) = run(id, &url, zoom, transparent, &stop, &tx, &sound, &mut mute) {
                if tx.send((id, Err(e))).is_err() {
                    return;
                }
            }
            quick = if since.elapsed() < Duration::from_secs(20) { quick + 1 } else { 0 };
            let pause = Duration::from_secs((quick * 3).clamp(1, 30));
            let until = Instant::now() + pause;
            while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn run(id: u32, url: &str, zoom: f32, transparent: bool, stop: &AtomicBool, tx: &Out, sound: &AudioBuf, mute: &mut bool) -> Result<(), String> {
    let exe = crate::media::find_browser().ok_or("Kein Edge oder Chrome gefunden – wird für Webseiten gebraucht")?;
    static NR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join("takedeck_browser").join(format!("live_{}_{}", std::process::id(), NR.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let (w, h) = (1920, 1080);
    cmd.args(["--headless=new", "--remote-debugging-port=0", "--hide-scrollbars", "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--autoplay-policy=no-user-gesture-required"])
        .arg(format!("--window-size={w},{h}"))
        // the sound page may listen to the web page without asking
        .arg(format!("--auto-select-tab-capture-source-by-title={TITLE}"))
        .args(mute.then_some("--mute-audio"))
        .arg(format!("--user-data-dir={}", dir.display()))
        .arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut b = Browser { child: cmd.spawn().map_err(|e| format!("Browser ließ sich nicht starten: {e}"))?, dir: dir.clone() };
    crate::tie::tie(&b.child);
    // the browser writes its port number into this file
    let until = Instant::now() + Duration::from_secs(20);
    let port: u16 = loop {
        if let Some(p) = std::fs::read_to_string(dir.join("DevToolsActivePort")).ok().and_then(|t| t.lines().next().and_then(|l| l.trim().parse().ok())) {
            break p;
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if Instant::now() > until || matches!(b.child.try_wait(), Ok(Some(_))) {
            return Err("Der Browser für die Webseite startet nicht. Bitte Edge oder Chrome einmal von Hand öffnen und prüfen.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let list = http_get(port, "/json/list")?;
    let list: Value = serde_json::from_str(&list).map_err(|e| e.to_string())?;
    let page = list.as_array().and_then(|l| l.iter().find(|p| p["type"] == "page")).and_then(|p| p["webSocketDebuggerUrl"].as_str()).ok_or("Browser ohne Seite")?.to_string();
    let path = page.splitn(4, '/').nth(3).map(|p| format!("/{p}")).ok_or("Adresse der Seite fehlt")?;
    let mut ws = Ws::open(port, &path)?;
    // before the page is opened its sound is redirected to the mixer; if that does not work the
    // browser starts once more without any sound, so that nothing ever comes out of the speakers
    let lost = Arc::new(AtomicBool::new(false));
    if !*mute {
        if let Err(e) = listen(port, &mut ws, sound.clone(), lost.clone()) {
            let _ = tx.send((id, Err(format!("Diese Webseite läuft ohne Ton – der Browser gibt ihn nicht her ({e}). Edge oder Chrome aktualisieren."))));
            *mute = true;
            return Ok(());
        }
    }
    let zoom = zoom.clamp(0.25, 5.0);
    ws.send("Page.enable", json!({}))?;
    ws.send("Emulation.setDeviceMetricsOverride", json!({ "width": (w as f32 / zoom).round() as u32, "height": (h as f32 / zoom).round() as u32, "deviceScaleFactor": zoom, "mobile": false }))?;
    if transparent {
        ws.send("Emulation.setDefaultBackgroundColorOverride", json!({ "color": { "r": 0, "g": 0, "b": 0, "a": 0 } }))?;
    }
    let nav = ws.send("Page.navigate", json!({ "url": url }))?;
    let cast = if transparent { json!({ "format": "png", "maxWidth": w, "maxHeight": h }) } else { json!({ "format": "jpeg", "quality": 92, "maxWidth": w, "maxHeight": h }) };
    ws.send("Page.startScreencast", cast)?;
    while !stop.load(Ordering::Relaxed) {
        if lost.load(Ordering::Relaxed) {
            return Err("Der Ton der Webseite ist abgerissen – sie wird neu geladen.".into());
        }
        let Some(m) = ws.next()? else { continue };
        if m["id"] == nav {
            if let Some(e) = m["result"]["errorText"].as_str().filter(|e| *e != "net::ERR_ABORTED") {
                return Err(format!("Webseite nicht erreichbar ({e}). Adresse und Internetverbindung prüfen – neuer Versuch folgt von selbst."));
            }
        }
        if m["method"] == "Page.screencastFrame" {
            // confirm first, so the browser already prepares the next picture
            ws.send("Page.screencastFrameAck", json!({ "sessionId": m["params"]["sessionId"] }))?;
            let raw = unbase64(m["params"]["data"].as_str().unwrap_or(""));
            if let Ok(img) = image::load_from_memory(&raw) {
                let img = img.to_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                let c = if transparent { egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()) } else { egui::ColorImage::from_rgba_premultiplied(size, img.as_raw()) };
                if tx.send((id, Ok(c))).is_err() {
                    return Ok(());
                }
            }
        }
        if m["method"] == "Inspector.targetCrashed" {
            return Err("Die Webseite ist abgestürzt – sie wird neu geladen.".into());
        }
    }
    Ok(())
}

/// Name of the empty page while its sound is being connected.
const TITLE: &str = "takedeck-ton";

/// Runs in the sound page: takes the sound of the web page (which then stays silent on the
/// speakers) and hands it over in blocks of 10 ms.
const LISTEN: &str = r#"(async()=>{
const s=await navigator.mediaDevices.getDisplayMedia({video:{width:16,height:16,frameRate:1},audio:{suppressLocalAudioPlayback:true,echoCancellation:false,noiseSuppression:false,autoGainControl:false,channelCount:2}});
const a=s.getAudioTracks()[0];
if(!a)throw new Error('kein Ton');
if(!a.getSettings().suppressLocalAudioPlayback)throw new Error('Lautsprecher nicht abschaltbar');
const x=new AudioContext({sampleRate:48000});
const u=URL.createObjectURL(new Blob([`registerProcessor('p',class extends AudioWorkletProcessor{
constructor(){super();this.b=new Float32Array(960);this.n=0}
process(i){const l=i[0][0],r=i[0][1]||l;for(let k=0;k<128;k++){this.b[this.n++]=l?l[k]:0;this.b[this.n++]=r?r[k]:0;
if(this.n==960){this.port.postMessage(this.b);this.n=0}}return true}})`],{type:'text/javascript'}));
await x.audioWorklet.addModule(u);
const n=new AudioWorkletNode(x,'p',{outputChannelCount:[2]});
x.createMediaStreamSource(new MediaStream([a])).connect(n);
window.keep=[s,x,n];
a.onended=()=>pcm('');
n.port.onmessage=e=>{const b=new Uint8Array(e.data.buffer);pcm(btoa(String.fromCharCode.apply(null,b)))};
await x.resume();return 'ok'})()"#;

/// Waits for the answer to message `id`.
fn answer(ws: &mut Ws, id: u64) -> Result<Value, String> {
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        if let Some(m) = ws.next()? {
            if m["id"] == id {
                return match m["result"]["exceptionDetails"]["exception"]["description"].as_str() {
                    Some(e) => Err(e.lines().next().unwrap_or("Fehler").to_string()),
                    None => Ok(m["result"].clone()),
                };
            }
        }
    }
    Err("Browser antwortet nicht".into())
}

/// Connects the sound of the (still empty) page `ws` with `sound`; `lost` tells when it ends.
fn listen(port: u16, ws: &mut Ws, sound: AudioBuf, lost: Arc<AtomicBool>) -> Result<(), String> {
    let n = ws.send("Runtime.evaluate", json!({ "expression": format!("document.title='{TITLE}'") }))?;
    answer(ws, n)?;
    // pages of the browser's own control address may use sound devices
    let n = ws.send("Target.createTarget", json!({ "url": format!("http://127.0.0.1:{port}/json/version"), "background": true }))?;
    let id = answer(ws, n)?["targetId"].as_str().ok_or("keine Ton-Seite")?.to_string();
    let mut c = Ws::open(port, &format!("/devtools/page/{id}"))?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let n = c.send("Runtime.evaluate", json!({ "expression": "document.readyState=='complete'&&!!navigator.mediaDevices", "returnByValue": true }))?;
        if answer(&mut c, n)?["result"]["value"] == true {
            break;
        }
        if Instant::now() > until {
            return Err("Ton-Seite lädt nicht".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    c.send("Runtime.enable", json!({}))?;
    c.send("Runtime.addBinding", json!({ "name": "pcm" }))?;
    let n = c.send("Runtime.evaluate", json!({ "expression": LISTEN, "awaitPromise": true, "userGesture": true, "returnByValue": true }))?;
    answer(&mut c, n)?;
    std::thread::spawn(move || {
        while let Ok(m) = c.next() {
            let Some(m) = m else { continue };
            if m["method"] == "Runtime.bindingCalled" {
                let raw = unbase64(m["params"]["payload"].as_str().unwrap_or(""));
                if raw.is_empty() {
                    break;
                }
                let v: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                crate::audio::push_samples(&sound, &v, 0.5);
            }
        }
        lost.store(true, Ordering::Relaxed);
    });
    Ok(())
}

fn http_get(port: u16, path: &str) -> Result<String, String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    let mut part = [0u8; 8192];
    // the length in the head says when the answer is complete
    loop {
        match s.read(&mut part) {
            Ok(0) | Err(_) => break,
            Ok(n) => raw.extend(&part[..n]),
        }
        let t = String::from_utf8_lossy(&raw);
        if let Some((head, body)) = t.split_once("\r\n\r\n") {
            let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
            if len.is_some_and(|n| body.len() >= n) {
                break;
            }
        }
    }
    let t = String::from_utf8_lossy(&raw).to_string();
    t.split_once("\r\n\r\n").map(|x| x.1.to_string()).ok_or_else(|| "Browser antwortet nicht".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_base64() {
        assert_eq!(unbase64("SGFsbG8gV2VsdA=="), b"Hallo Welt");
        for (a, b) in [("", ""), ("a", "YQ=="), ("ab", "YWI="), ("abc", "YWJj")] {
            assert_eq!(base64(a.as_bytes()), b);
        }
        assert_eq!(frame_in(&[0x81, 2, b'a', b'b', 9]).unwrap(), Some((1, true, 2, 4)));
        assert_eq!(frame_in(&[0x81, 126, 0]).unwrap(), None);
        let mut big = vec![0x02, 126, 1, 0];
        big.extend([0u8; 256]);
        assert_eq!(frame_in(&big).unwrap(), Some((2, false, 4, 260)));
    }

    /// Real test: a page with a very quiet 440 Hz tone; its sound must arrive here and must not
    /// reach the speakers. Needs Edge or Chrome.
    #[test]
    fn sound_of_a_page() {
        if crate::media::find_browser().is_none() {
            return;
        }
        let html = "data:text/html,<title>x</title><script>const a=new AudioContext(),o=a.createOscillator(),g=a.createGain();o.frequency.value=440;g.gain.value=.002;o.connect(g).connect(a.destination);o.start()</script>";
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop, sound) = (Arc::new(AtomicBool::new(false)), crate::audio::new_buf());
        live(1, html.into(), 1.0, false, stop.clone(), tx, sound.clone());
        let until = Instant::now() + Duration::from_secs(25);
        let mut got = Vec::new();
        while got.len() < 288_000 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            let new: Vec<f32> = sound.lock().unwrap().drain(..).collect();
            let quiet = if got.is_empty() { new.iter().take_while(|v| **v == 0.0).count() & !1 } else { 0 };
            got.extend(&new[quiet..]);
        }
        stop.store(true, Ordering::Relaxed);
        assert!(rx.try_iter().any(|p| p.1.is_ok()), "kein Bild");
        assert!(got.len() >= 288_000, "nur {} Werte", got.len());
        // the browser first matches its speed to the sound clock, so the third second counts
        let left: Vec<f32> = got.iter().step_by(2).skip(96_000).take(48_000).copied().collect();
        let cross = left.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        assert!((435..=445).contains(&cross), "{cross} Schwingungen");
        let jumps = left.windows(3).filter(|w| (w[2] - 2.0 * w[1] + w[0]).abs() > 0.00004).count();
        assert_eq!(jumps, 0, "Aussetzer");
        let peak = left.iter().fold(0f32, |a, v| a.max(v.abs()));
        assert!((0.0015..0.0025).contains(&peak), "{peak}");
    }
}
