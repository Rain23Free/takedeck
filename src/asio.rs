//! ASIO sound devices (studio interfaces) through the driver their maker installed.
//!
//! The driver runs in a helper program (this same EXE with `--asio NAME`), so that a crashing or
//! hanging driver never takes the broadcast with it. The driver sets the pace: for every block the
//! helper sends all inputs and gets the block for all outputs back.
//!
//! Messages: helper → TakeDeck one line of JSON (`{"ins":[…],"outs":[…],"rate":…}` or
//! `{"error":"…"}`), then per block a u32 (frames) and the inputs as interleaved f32.
//! TakeDeck → helper: the same block for the outputs.

use crate::audio::{AudioBuf, Resampler, RATE};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Device names in the lists begin with this.
pub const MARK: &str = "ASIO: ";

/// "ASIO: Driver · 3+4" → ("Driver", 2); the number is the first of the two channels.
pub fn parse(name: &str) -> Option<(&str, usize)> {
    let (driver, pair) = name.strip_prefix(MARK)?.rsplit_once(" · ")?;
    let first: usize = pair.split('+').next()?.trim().parse().ok()?;
    Some((driver, first.checked_sub(1)?))
}

pub fn label(driver: &str, first: usize) -> String {
    format!("{MARK}{driver} · {}+{}", first + 1, first + 2)
}

type Taps = Vec<(usize, u64, AudioBuf)>;

/// One open driver, shared by every source and output that uses it.
struct Dev {
    ins: Mutex<Taps>,
    outs: Mutex<Vec<(usize, u64, Resampler)>>,
    state: Mutex<String>,
    /// How often the driver had to be started again.
    #[cfg(test)]
    starts: std::sync::atomic::AtomicU32,
    end: AtomicBool,
}

fn devs() -> &'static Mutex<HashMap<String, Arc<Dev>>> {
    static D: OnceLock<Mutex<HashMap<String, Arc<Dev>>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

fn next_id() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

/// A used pair of channels; dropping it gives the pair back (the last one closes the driver).
pub struct Tap {
    driver: String,
    id: u64,
    dev: Arc<Dev>,
}

impl Tap {
    /// "" = fine, otherwise what is wrong and what helps.
    pub fn state(&self) -> String {
        self.dev.state.lock().unwrap().clone()
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        let mut all = devs().lock().unwrap();
        self.dev.ins.lock().unwrap().retain(|t| t.1 != self.id);
        self.dev.outs.lock().unwrap().retain(|t| t.1 != self.id);
        if self.dev.ins.lock().unwrap().is_empty() && self.dev.outs.lock().unwrap().is_empty() {
            self.dev.end.store(true, Ordering::Relaxed);
            all.remove(&self.driver);
        }
    }
}

fn open(driver: &str, add: impl FnOnce(&Dev, u64)) -> Tap {
    let mut all = devs().lock().unwrap();
    let id = next_id();
    if let Some(d) = all.get(driver) {
        add(d, id);
        return Tap { driver: driver.into(), id, dev: d.clone() };
    }
    let dev = Arc::new(Dev {
        ins: Default::default(),
        outs: Default::default(),
        state: Mutex::new("ASIO-Treiber startet …".into()),
        #[cfg(test)]
        starts: Default::default(),
        end: AtomicBool::new(false),
    });
    add(&dev, id);
    all.insert(driver.into(), dev.clone());
    let (d, name) = (dev.clone(), driver.to_string());
    std::thread::spawn(move || {
        crate::tie::urgent();
        while !d.end.load(Ordering::Relaxed) {
            #[cfg(test)]
            d.starts.fetch_add(1, Ordering::Relaxed);
            let e = serve(&name, &d);
            *d.state.lock().unwrap() = format!("{e} – neuer Versuch läuft.");
            for _ in 0..20 {
                if d.end.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    Tap { driver: driver.into(), id, dev }
}

/// The sound of two input channels goes into `buf`.
pub fn input(driver: &str, first: usize, buf: AudioBuf) -> Tap {
    open(driver, |d, id| d.ins.lock().unwrap().push((first, id, buf)))
}

/// The sound in `buf` comes out of two output channels.
pub fn output(driver: &str, first: usize, buf: AudioBuf) -> Tap {
    open(driver, |d, id| d.outs.lock().unwrap().push((first, id, Resampler::new(buf, RATE as f64))))
}

fn helper(args: &[&str]) -> Result<std::process::Child, String> {
    use std::process::Stdio;
    let mut c = crate::tie::own_exe(args);
    let child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("ASIO-Hilfsprozess startet nicht: {e}"))?;
    crate::tie::tie(&child);
    Ok(child)
}

fn head(r: &mut impl Read) -> Result<serde_json::Value, String> {
    let mut line = Vec::new();
    let mut b = [0u8];
    while r.read_exact(&mut b).is_ok() && line.len() < 100_000 {
        if b[0] == b'\n' {
            if line.first() == Some(&b'{') {
                break;
            }
            line.clear(); // chatter of the driver
        } else {
            line.push(b[0]);
        }
    }
    let v: serde_json::Value = serde_json::from_slice(&line).map_err(|_| "Der ASIO-Treiber hat sich beendet".to_string())?;
    match v["error"].as_str() {
        Some(e) => Err(e.into()),
        None => Ok(v),
    }
}

/// Runs the driver until it ends; the answer says why it ended.
fn serve(driver: &str, d: &Dev) -> String {
    let mut child = match helper(&["--asio", driver]) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let (Some(mut inp), Some(mut out)) = (child.stdin.take(), child.stdout.take()) else { return "ASIO: keine Verbindung".into() };
    // a driver that says nothing for 15 s (start) or 3 s (running) hangs and is ended
    let alive = Arc::new(Mutex::new(Instant::now() + Duration::from_secs(12)));
    let over = Arc::new(AtomicBool::new(false));
    let hung = Arc::new(AtomicBool::new(false));
    let watch = {
        let (alive, over, hung) = (alive.clone(), over.clone(), hung.clone());
        std::thread::spawn(move || {
            while !over.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                let seen = *alive.lock().unwrap();
                if seen.elapsed() > Duration::from_secs(3) {
                    hung.store(true, Ordering::Relaxed);
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        })
    };
    let mut talk = || -> Result<(), String> {
        let h = head(&mut out)?;
        let n = |k: &str| h[k].as_array().map_or(0, |a| a.len());
        let (ins, outs) = (n("ins"), n("outs"));
        let rate = h["rate"].as_f64().filter(|r| *r > 1000.0).unwrap_or(RATE as f64);
        let mut conv: HashMap<u64, crate::audio::RateIn> = HashMap::new();
        for o in d.outs.lock().unwrap().iter_mut() {
            o.2.set_rate(rate);
        }
        let mut raw = Vec::new();
        let mut back = Vec::new();
        let mut pair = Vec::new();
        while !d.end.load(Ordering::Relaxed) {
            let mut len = [0u8; 4];
            out.read_exact(&mut len).map_err(|_| "Der ASIO-Treiber hat sich beendet")?;
            let frames = u32::from_le_bytes(len) as usize;
            if frames == 0 || frames > 65_536 {
                return Err("Der ASIO-Treiber sendet Unsinn".into());
            }
            raw.resize(frames * ins * 4, 0);
            out.read_exact(&mut raw).map_err(|_| "Der ASIO-Treiber hat sich beendet")?;
            *alive.lock().unwrap() = Instant::now();
            let at = |f: usize, c: usize| {
                let o = (f * ins + c) * 4;
                f32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]])
            };
            let mut state = String::new();
            for (first, id, buf) in d.ins.lock().unwrap().iter() {
                if *first >= ins {
                    state = format!("Dieses ASIO-Gerät hat nur {ins} Eingänge – bitte einen anderen Kanal wählen.");
                    continue;
                }
                let right = if first + 1 < ins { first + 1 } else { *first };
                pair.clear();
                pair.extend((0..frames).flat_map(|f| [at(f, *first), at(f, right)]));
                conv.entry(*id).or_insert_with(|| crate::audio::RateIn::new(rate)).push(&pair, buf);
            }
            back.clear();
            back.resize(frames * outs, 0f32);
            for (first, _, rs) in d.outs.lock().unwrap().iter_mut() {
                if *first >= outs {
                    state = format!("Dieses ASIO-Gerät hat nur {outs} Ausgänge – bitte einen anderen Kanal wählen.");
                    continue;
                }
                rs.set_rate(rate);
                for f in 0..frames {
                    let [l, r] = rs.next();
                    back[f * outs + *first] += l;
                    if *first + 1 < outs {
                        back[f * outs + *first + 1] += r;
                    }
                }
            }
            let bytes: Vec<u8> = back.iter().flat_map(|v| v.to_le_bytes()).collect();
            inp.write_all(&bytes).map_err(|_| "Der ASIO-Treiber hat sich beendet")?;
            let mut s = d.state.lock().unwrap();
            if *s != state {
                *s = state;
            }
        }
        Ok(())
    };
    let r = talk();
    over.store(true, Ordering::Relaxed);
    let _ = watch.join();
    match r {
        _ if hung.load(Ordering::Relaxed) => "Der ASIO-Treiber antwortet nicht mehr. Ist das Gerät eingesteckt und eingeschaltet?".into(),
        Err(e) => e,
        Ok(()) => String::new(),
    }
}

/// What is known about a driver: names of its inputs and outputs, or why it cannot be used.
type Info = Result<(Vec<String>, Vec<String>), String>;

#[derive(Default)]
struct Search {
    found: Vec<(String, Info)>,
    /// Drivers still to be asked; None = not searched yet.
    left: Option<Vec<String>>,
}
static SEARCH: Mutex<Search> = Mutex::new(Search { found: Vec::new(), left: None });

fn ask(name: &str) -> Info {
    let mut c = helper(&["--asio-info", name])?;
    let mut out = c.stdout.take().ok_or("keine Verbindung")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(head(&mut out)));
    let r = rx.recv_timeout(Duration::from_secs(12)).unwrap_or_else(|_| Err("Der Treiber antwortet nicht".into()));
    let _ = c.kill();
    let _ = c.wait();
    let h = r?;
    let list = |k: &str| h[k].as_array().map_or(vec![], |a| a.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect());
    Ok((list("ins"), list("outs")))
}

/// Asks every installed driver for its channels, in the background and one after the other.
pub fn look() {
    let mut s = SEARCH.lock().unwrap();
    if s.left.as_ref().is_some_and(|l| !l.is_empty()) {
        return;
    }
    let names: Vec<String> = drivers().into_iter().map(|d| d.0).collect();
    *s = Search { found: vec![], left: Some(names.clone()) };
    std::thread::spawn(move || {
        for name in names {
            let r = ask(&name);
            let mut s = SEARCH.lock().unwrap();
            s.found.push((name, r));
            if let Some(l) = &mut s.left {
                l.remove(0);
            }
        }
    });
}

/// Pairs of channels that can be chosen (after a search).
pub fn names(inputs: bool) -> Vec<String> {
    let s = SEARCH.lock().unwrap();
    let mut out = Vec::new();
    for (driver, info) in &s.found {
        if let Ok((i, o)) = info {
            let n = if inputs { i.len() } else { o.len() };
            out.extend((0..n).step_by(2).map(|k| label(driver, k)));
        }
    }
    out
}

/// The button "search ASIO devices" with everything there is to say about it.
pub fn ui(ui: &mut egui::Ui) {
    let (left, bad, good) = {
        let s = SEARCH.lock().unwrap();
        let bad: Vec<String> = s.found.iter().filter_map(|(n, r)| r.as_ref().err().map(|e| format!("{n}: {e}"))).collect();
        (s.left.clone(), bad, s.found.iter().filter(|f| f.1.is_ok()).count())
    };
    let busy = left.as_ref().and_then(|l| l.first().cloned());
    ui.horizontal(|ui| {
        let tip = "Studio-Tongeräte über den Treiber des Herstellers – mit allen Kanälen und kurzer Verzögerung. Beim Suchen wird jeder ASIO-Treiber kurz geöffnet.";
        if ui.add_enabled(busy.is_none(), egui::Button::new("ASIO-Geräte suchen")).on_hover_text(tip).on_disabled_hover_text("Die Suche läuft").clicked() {
            look();
        }
        if let Some(n) = &busy {
            ui.add(egui::Spinner::new());
            ui.label(format!("„{n}“ wird gefragt …"));
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else if left.is_some() {
            ui.label(match (good, bad.len()) {
                (0, 0) => "Auf diesem Rechner ist kein ASIO-Treiber installiert.".to_string(),
                (0, _) => "Kein ASIO-Gerät bereit.".to_string(),
                (n, _) => format!("{n} gefunden – jetzt oben in der Liste wählbar."),
            });
        }
    });
    if busy.is_none() {
        for b in bad {
            ui.label(egui::RichText::new(b).small().color(egui::Color32::from_rgb(230, 180, 110)));
        }
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn drivers() -> Vec<(String, String)> {
    vec![]
}
#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn host(_: &str, _: bool) {}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use win::{drivers, host};

#[cfg(all(windows, target_arch = "x86_64"))]
pub mod win {
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{sync_channel, SyncSender};
    use std::sync::Mutex;

    type P = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct ChannelInfo {
        pub channel: i32,
        pub is_input: i32,
        pub is_active: i32,
        pub group: i32,
        pub kind: i32,
        pub name: [u8; 32],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct BufferInfo {
        pub is_input: i32,
        pub channel: i32,
        pub buffers: [P; 2],
    }
    #[repr(C)]
    pub struct Callbacks {
        pub switch: unsafe extern "C" fn(i32, i32),
        pub rate_changed: unsafe extern "C" fn(f64),
        pub message: unsafe extern "C" fn(i32, i32, P, *mut f64) -> i32,
        pub switch_time: unsafe extern "C" fn(P, i32, i32) -> P,
    }
    /// The functions of a driver object in the order every ASIO driver has them.
    #[repr(C)]
    pub struct Vtbl {
        pub query: unsafe extern "system" fn(P, P, *mut P) -> i32,
        pub add_ref: unsafe extern "system" fn(P) -> u32,
        pub release: unsafe extern "system" fn(P) -> u32,
        pub init: unsafe extern "system" fn(P, P) -> i32,
        pub driver_name: unsafe extern "system" fn(P, *mut u8),
        pub driver_version: unsafe extern "system" fn(P) -> i32,
        pub error_message: unsafe extern "system" fn(P, *mut u8),
        pub start: unsafe extern "system" fn(P) -> i32,
        pub stop: unsafe extern "system" fn(P) -> i32,
        pub channels: unsafe extern "system" fn(P, *mut i32, *mut i32) -> i32,
        pub latencies: unsafe extern "system" fn(P, *mut i32, *mut i32) -> i32,
        pub buffer_size: unsafe extern "system" fn(P, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
        pub can_rate: unsafe extern "system" fn(P, f64) -> i32,
        pub get_rate: unsafe extern "system" fn(P, *mut f64) -> i32,
        pub set_rate: unsafe extern "system" fn(P, f64) -> i32,
        pub clocks: unsafe extern "system" fn(P, P, *mut i32) -> i32,
        pub set_clock: unsafe extern "system" fn(P, i32) -> i32,
        pub position: unsafe extern "system" fn(P, P, P) -> i32,
        pub channel_info: unsafe extern "system" fn(P, *mut ChannelInfo) -> i32,
        pub create_buffers: unsafe extern "system" fn(P, *mut BufferInfo, i32, i32, *const Callbacks) -> i32,
        pub dispose_buffers: unsafe extern "system" fn(P) -> i32,
        pub panel: unsafe extern "system" fn(P) -> i32,
        pub future: unsafe extern "system" fn(P, i32, P) -> i32,
        pub output_ready: unsafe extern "system" fn(P) -> i32,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(key: P, sub: *const u16, opt: u32, sam: u32, out: *mut P) -> i32;
        fn RegEnumKeyW(key: P, i: u32, name: *mut u16, len: u32) -> i32;
        fn RegGetValueW(key: P, sub: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut u16, len: *mut u32) -> i32;
        fn RegCloseKey(key: P) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(r: P, how: u32) -> i32;
        fn CLSIDFromString(s: *const u16, id: *mut [u8; 16]) -> i32;
        fn CoCreateInstance(cls: *const [u8; 16], outer: P, ctx: u32, iid: *const [u8; 16], out: *mut P) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn PeekMessageW(m: *mut [u64; 6], w: P, a: u32, b: u32, remove: u32) -> i32;
        fn TranslateMessage(m: *const [u64; 6]) -> i32;
        fn DispatchMessageW(m: *const [u64; 6]) -> isize;
        fn GetDesktopWindow() -> P;
    }

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    const HKLM: isize = 0x8000_0002u32 as i32 as isize; // a fixed handle

    /// Installed drivers: (name, class number).
    pub fn drivers() -> Vec<(String, String)> {
        let mut out = Vec::new();
        // SAFETY: the buffers are as long as stated.
        unsafe {
            let mut key: P = std::ptr::null_mut();
            if RegOpenKeyExW(HKLM as P, wide("SOFTWARE\\ASIO").as_ptr(), 0, 0x20019, &mut key) != 0 {
                return out;
            }
            for i in 0..100 {
                let mut name = [0u16; 256];
                if RegEnumKeyW(key, i, name.as_mut_ptr(), 256) != 0 {
                    break;
                }
                let mut id = [0u16; 64];
                let mut len = 128u32;
                if RegGetValueW(key, name.as_ptr(), wide("CLSID").as_ptr(), 2, std::ptr::null_mut(), id.as_mut_ptr(), &mut len) == 0 {
                    let t = |v: &[u16]| String::from_utf16_lossy(&v[..v.iter().position(|c| *c == 0).unwrap_or(v.len())]);
                    out.push((t(&name), t(&id)));
                }
            }
            RegCloseKey(key);
        }
        out
    }

    /// Bytes per sample of a sample type; None = not supported.
    fn width(kind: i32) -> Option<usize> {
        Some(match kind {
            0 | 16 => 2,
            1 | 17 => 3,
            2 | 3 | 18 | 19 | 24..=27 | 8..=11 => 4,
            4 | 20 => 8,
            _ => return None,
        })
    }

    /// One sample → -1..1. Types below 16 have the high byte first.
    pub fn get(kind: i32, b: &[u8]) -> f32 {
        let mut a = [0u8; 8];
        let n = b.len().min(8);
        a[..n].copy_from_slice(&b[..n]);
        if kind < 16 {
            a[..n].reverse();
        }
        let i = i32::from_le_bytes([a[0], a[1], a[2], a[3]]);
        match kind % 16 {
            0 => i16::from_le_bytes([a[0], a[1]]) as f32 / 32_768.0,
            1 => (i32::from_le_bytes([0, a[0], a[1], a[2]]) >> 8) as f32 / 8_388_608.0,
            2 => i as f32 / 2_147_483_648.0,
            3 => f32::from_le_bytes([a[0], a[1], a[2], a[3]]),
            4 => f64::from_le_bytes(a) as f32,
            8 => i as f32 / 32_768.0,
            9 => i as f32 / 131_072.0,
            10 => i as f32 / 524_288.0,
            _ => i as f32 / 8_388_608.0,
        }
    }

    pub fn put(kind: i32, v: f32, b: &mut [u8]) {
        let v = if v.is_finite() { v.clamp(-1.0, 1.0) as f64 } else { 0.0 };
        let int = |top: f64| ((v * top).round() as i64).clamp(-(top as i64), top as i64 - 1) as i32;
        let n = b.len();
        match kind % 16 {
            0 => b.copy_from_slice(&(int(32_768.0) as i16).to_le_bytes()),
            1 => b.copy_from_slice(&int(8_388_608.0).to_le_bytes()[..3]),
            2 => b.copy_from_slice(&int(2_147_483_648.0).to_le_bytes()),
            3 => b.copy_from_slice(&(v as f32).to_le_bytes()),
            4 => b.copy_from_slice(&v.to_le_bytes()),
            8 => b.copy_from_slice(&int(32_768.0).to_le_bytes()),
            9 => b.copy_from_slice(&int(131_072.0).to_le_bytes()),
            10 => b.copy_from_slice(&int(524_288.0).to_le_bytes()),
            _ => b.copy_from_slice(&int(8_388_608.0).to_le_bytes()),
        }
        if kind < 16 {
            b[..n].reverse();
        }
    }

    /// What the driver's callback works with (a driver knows no "own data" parameter).
    struct Run {
        block: usize,
        ins: Vec<(i32, [usize; 2])>,
        outs: Vec<(i32, [usize; 2])>,
        tx: SyncSender<Vec<u8>>,
        ready: usize,
        drv: usize,
    }
    static RUN: Mutex<Option<Run>> = Mutex::new(None);
    static PLAY: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());
    static RESET: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn switch(half: i32, _direct: i32) {
        let Ok(run) = RUN.lock() else { return };
        let Some(r) = run.as_ref() else { return };
        let h = (half & 1) as usize;
        let mut msg = Vec::with_capacity(4 + r.block * r.ins.len() * 4);
        msg.extend((r.block as u32).to_le_bytes());
        for f in 0..r.block {
            for (kind, b) in &r.ins {
                let w = width(*kind).unwrap_or(4);
                // SAFETY: the driver gave buffers of `block` samples of this type.
                let s = std::slice::from_raw_parts((b[h] + f * w) as *const u8, w);
                msg.extend(get(*kind, s).to_le_bytes());
            }
        }
        let _ = r.tx.try_send(msg);
        let mut q = PLAY.lock().unwrap_or_else(|e| e.into_inner());
        let full = q.len() >= r.block * r.outs.len();
        for f in 0..r.block {
            for (kind, b) in &r.outs {
                let w = width(*kind).unwrap_or(4);
                let v = if full { q.pop_front().unwrap_or(0.0) } else { 0.0 };
                put(*kind, v, std::slice::from_raw_parts_mut((b[h] + f * w) as *mut u8, w));
            }
        }
        if r.ready != 0 {
            let vt = &**(r.drv as *const *const Vtbl);
            (vt.output_ready)(r.drv as P);
        }
    }
    unsafe extern "C" fn rate_changed(_: f64) {
        RESET.store(true, Ordering::Relaxed);
    }
    unsafe extern "C" fn message(sel: i32, val: i32, _: P, _: *mut f64) -> i32 {
        match sel {
            1 => matches!(val, 1..=6) as i32,
            2 => 2,
            // new buffer size, "please start again", lost sync: the helper ends, TakeDeck starts it anew
            3 | 4 => {
                RESET.store(true, Ordering::Relaxed);
                1
            }
            5 | 6 => 1,
            _ => 0,
        }
    }
    unsafe extern "C" fn switch_time(t: P, half: i32, direct: i32) -> P {
        switch(half, direct);
        t
    }
    static CALLBACKS: Callbacks = Callbacks { switch, rate_changed, message, switch_time };

    fn text(b: &[u8]) -> String {
        let b = &b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())];
        b.iter().map(|c| *c as char).collect::<String>().trim().to_string()
    }

    /// The helper program: opens the driver called `name`.
    pub fn host(name: &str, only_info: bool) {
        #[cfg(test)]
        if name.starts_with("Testgerät") {
            // SAFETY: the stand-in below is a complete driver object.
            if let Err(e) = unsafe { run(super::tests::fake(name), only_info, &mut std::io::stdout(), std::io::stdin()) } {
                println!("{}", serde_json::json!({ "error": e }));
            }
            std::process::exit(0);
        }
        let r = (|| {
            let id = drivers().into_iter().find(|d| d.0 == name).ok_or(format!("Der ASIO-Treiber „{name}“ ist nicht installiert."))?.1;
            // SAFETY: plain COM start of the driver the maker registered.
            unsafe {
                CoInitializeEx(std::ptr::null_mut(), 2);
                let mut cls = [0u8; 16];
                CLSIDFromString(wide(&id).as_ptr(), &mut cls);
                let mut drv: P = std::ptr::null_mut();
                // ASIO drivers use their class number as interface number
                let e = CoCreateInstance(&cls, std::ptr::null_mut(), 1, &cls, &mut drv);
                if e < 0 || drv.is_null() {
                    return Err(format!("Der ASIO-Treiber „{name}“ lässt sich nicht laden (0x{e:08X}). Neu installieren hilft meist."));
                }
                run(drv, only_info, &mut std::io::stdout(), std::io::stdin())
            }
        })();
        if let Err(e) = r {
            println!("{}", serde_json::json!({ "error": e }));
        }
        // no tidy unloading: some drivers hang there, and Windows clears up anyway
        std::process::exit(0);
    }

    /// Opens the driver object and lets it run until it asks for a restart or TakeDeck is gone.
    ///
    /// # Safety
    /// `drv` must be a living driver object with the functions of `Vtbl`.
    pub unsafe fn run(drv: P, only_info: bool, out: &mut (impl Write + ?Sized), input: impl Read + Send + 'static) -> Result<(), String> {
        let vt = &**(drv as *const *const Vtbl);
        let why = |what: &str| {
            let mut m = [0u8; 256];
            (vt.error_message)(drv, m.as_mut_ptr());
            let m = text(&m);
            if m.is_empty() { what.to_string() } else { format!("{what} ({m})") }
        };
        if (vt.init)(drv, GetDesktopWindow()) == 0 {
            return Err(why("Der ASIO-Treiber findet sein Gerät nicht. Ist es eingesteckt und eingeschaltet?"));
        }
        let (mut ni, mut no) = (0, 0);
        if (vt.channels)(drv, &mut ni, &mut no) != 0 {
            return Err(why("Der ASIO-Treiber nennt keine Kanäle"));
        }
        let (ni, no) = (ni.clamp(0, 64), no.clamp(0, 64));
        let info = |c: i32, i: i32| {
            let mut x = ChannelInfo { channel: c, is_input: i, is_active: 0, group: 0, kind: -1, name: [0; 32] };
            (vt.channel_info)(drv, &mut x);
            x
        };
        let ins: Vec<ChannelInfo> = (0..ni).map(|c| info(c, 1)).collect();
        let outs: Vec<ChannelInfo> = (0..no).map(|c| info(c, 0)).collect();
        let names = |v: &[ChannelInfo]| v.iter().map(|c| text(&c.name)).collect::<Vec<_>>();
        let mut rate = 0f64;
        (vt.get_rate)(drv, &mut rate);
        if only_info {
            let _ = writeln!(out, "{}", serde_json::json!({ "ins": names(&ins), "outs": names(&outs), "rate": rate }));
            let _ = out.flush();
            return Ok(());
        }
        if let Some(c) = ins.iter().chain(&outs).find(|c| width(c.kind).is_none()) {
            return Err(format!("Das Tonformat {} dieses ASIO-Treibers wird nicht unterstützt (DSD ausschalten).", c.kind));
        }
        let want = crate::audio::RATE as f64;
        if (rate - want).abs() > 1.0 && (vt.can_rate)(drv, want) == 0 && (vt.set_rate)(drv, want) == 0 {
            rate = want;
        }
        let (mut min, mut max, mut best, mut step) = (0, 0, 0, 0);
        if (vt.buffer_size)(drv, &mut min, &mut max, &mut best, &mut step) != 0 || best <= 0 {
            return Err(why("Der ASIO-Treiber nennt keine Puffergröße"));
        }
        let mut bufs: Vec<BufferInfo> = ins.iter().chain(&outs).map(|c| BufferInfo { is_input: c.is_input, channel: c.channel, buffers: [std::ptr::null_mut(); 2] }).collect();
        if (vt.create_buffers)(drv, bufs.as_mut_ptr(), bufs.len() as i32, best, &CALLBACKS) != 0 {
            return Err(why("Das ASIO-Gerät ist belegt. Andere Tonprogramme schließen"));
        }
        // the device may play before the first block arrives
        for (b, c) in bufs.iter().zip(ins.iter().chain(&outs)).filter(|b| b.0.is_input == 0) {
            for p in b.buffers {
                if !p.is_null() {
                    std::ptr::write_bytes(p as *mut u8, 0, best as usize * width(c.kind).unwrap_or(4));
                }
            }
        }
        let _ = writeln!(out, "{}", serde_json::json!({ "ins": names(&ins), "outs": names(&outs), "rate": rate, "block": best }));
        let _ = out.flush();
        let (tx, rx) = sync_channel::<Vec<u8>>(64);
        let place = |b: &BufferInfo, c: &ChannelInfo| (c.kind, [b.buffers[0] as usize, b.buffers[1] as usize]);
        let all: Vec<_> = bufs.iter().zip(ins.iter().chain(&outs)).map(|(b, c)| place(b, c)).collect();
        let ready = ((vt.output_ready)(drv) == 0) as usize;
        let block = best as usize;
        *RUN.lock().unwrap() = Some(Run { block, ins: all[..ins.len()].to_vec(), outs: all[ins.len()..].to_vec(), tx, ready, drv: drv as usize });
        RESET.store(false, Ordering::Relaxed);
        PLAY.lock().unwrap().clear();
        let chunk = block * outs.len();
        crate::tie::urgent();
        std::thread::spawn(move || {
            crate::tie::urgent();
            let mut input = input;
            let mut b = vec![0u8; chunk.max(1) * 4];
            while chunk > 0 && input.read_exact(&mut b).is_ok() {
                let mut q = PLAY.lock().unwrap_or_else(|e| e.into_inner());
                q.extend(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
                // never let the delay grow: at most four blocks wait
                while q.len() > chunk * 4 {
                    q.drain(..chunk);
                }
            }
        });
        let stop = |r: Result<(), String>| {
            (vt.stop)(drv);
            *RUN.lock().unwrap() = None;
            (vt.dispose_buffers)(drv);
            r
        };
        if (vt.start)(drv) != 0 {
            return stop(Err(why("Das ASIO-Gerät startet nicht")));
        }
        while !RESET.load(Ordering::Relaxed) {
            // drivers may use windows messages for their own purposes
            let mut m = [0u64; 6];
            while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, 1) != 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            while let Ok(b) = rx.recv_timeout(std::time::Duration::from_millis(5)) {
                if out.write_all(&b).and_then(|_| out.flush()).is_err() {
                    return stop(Ok(()));
                }
            }
        }
        stop(Ok(()))
    }
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod tests {
    use super::win::*;
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicUsize;

    type P = *mut c_void;

    // A stand-in for a sound device with a driver: 4 inputs (440 Hz on the first two, the others
    // hear outputs 1+2), 4 outputs, 256 samples per block, mixed sample types.
    #[repr(C)]
    struct Fake {
        vt: *const Vtbl,
        name: String,
        rate: Mutex<f64>,
        run: Arc<AtomicBool>,
        bufs: Mutex<Vec<[usize; 2]>>,
        cb: AtomicUsize,
    }
    const N: usize = 256;
    const KINDS: [i32; 8] = [18, 17, 19, 16, 18, 17, 19, 2];

    unsafe fn me<'a>(p: P) -> &'a Fake {
        &*(p as *const Fake)
    }
    unsafe extern "system" fn query(_: P, _: P, _: *mut P) -> i32 {
        -1
    }
    unsafe extern "system" fn count(_: P) -> u32 {
        1
    }
    unsafe extern "system" fn init(p: P, _: P) -> i32 {
        !me(p).name.contains("fehlt") as i32
    }
    unsafe extern "system" fn put_text(_: P, t: *mut u8) {
        std::ptr::copy_nonoverlapping(b"kein Strom\0".as_ptr(), t, 11);
    }
    unsafe extern "system" fn version(_: P) -> i32 {
        1
    }
    unsafe extern "system" fn start(p: P) -> i32 {
        let f = me(p);
        f.run.store(true, Ordering::SeqCst);
        let (run, bufs, name, rate) = (f.run.clone(), f.bufs.lock().unwrap().clone(), f.name.clone(), *f.rate.lock().unwrap());
        let cb = &*(f.cb.load(Ordering::SeqCst) as *const Callbacks);
        std::thread::spawn(move || {
            crate::tie::urgent();
            let t = Instant::now();
            let mut n = 0u64;
            let mut loops = [[0f32; 2]; N];
            while run.load(Ordering::SeqCst) {
                let at = |c: usize, h: usize, i: usize| {
                    let w = [2, 3, 4, 4][[16, 17, 18, 19].iter().position(|k| *k == KINDS[c]).unwrap_or(3)];
                    std::slice::from_raw_parts_mut((bufs[c][h] + i * w) as *mut u8, w)
                };
                let h = (n % 2) as usize;
                for i in 0..N {
                    let v = ((n as f64 * N as f64 + i as f64) / rate * 440.0 * std::f64::consts::TAU).sin() as f32 * 0.5;
                    put(KINDS[0], v, at(0, h, i));
                    put(KINDS[1], v, at(1, h, i));
                    put(KINDS[2], loops[i][0], at(2, h, i));
                    put(KINDS[3], loops[i][1], at(3, h, i));
                }
                (cb.switch)(h as i32, 1);
                for (i, l) in loops.iter_mut().enumerate() {
                    *l = [get(KINDS[4], at(4, h, i)), get(KINDS[5], at(5, h, i))];
                }
                n += 1;
                if name.contains("stirbt") && n == 100 {
                    std::process::exit(9);
                }
                if name.contains("hängt") && n == 100 {
                    std::thread::sleep(Duration::from_secs(60));
                }
                let next = Duration::from_secs_f64(n as f64 * N as f64 / rate);
                std::thread::sleep(next.saturating_sub(t.elapsed()));
            }
        });
        0
    }
    unsafe extern "system" fn stop(p: P) -> i32 {
        me(p).run.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        0
    }
    unsafe extern "system" fn channels(_: P, i: *mut i32, o: *mut i32) -> i32 {
        (*i, *o) = (4, 4);
        0
    }
    unsafe extern "system" fn latencies(_: P, _: *mut i32, _: *mut i32) -> i32 {
        0
    }
    unsafe extern "system" fn sizes(_: P, a: *mut i32, b: *mut i32, c: *mut i32, d: *mut i32) -> i32 {
        (*a, *b, *c, *d) = (64, 1024, N as i32, -1);
        0
    }
    unsafe extern "system" fn can_rate(p: P, r: f64) -> i32 {
        if me(p).name.contains("44100") && r != 44_100.0 { -995 } else { 0 }
    }
    unsafe extern "system" fn get_rate(p: P, r: *mut f64) -> i32 {
        *r = *me(p).rate.lock().unwrap();
        0
    }
    unsafe extern "system" fn set_rate(p: P, r: f64) -> i32 {
        *me(p).rate.lock().unwrap() = r;
        0
    }
    unsafe extern "system" fn clocks(_: P, _: P, _: *mut i32) -> i32 {
        -1
    }
    unsafe extern "system" fn num(_: P, _: i32) -> i32 {
        0
    }
    unsafe extern "system" fn position(_: P, _: P, _: P) -> i32 {
        -1
    }
    unsafe extern "system" fn chan(_: P, c: *mut ChannelInfo) -> i32 {
        let c = &mut *c;
        c.kind = KINDS[(c.channel + if c.is_input != 0 { 0 } else { 4 }) as usize];
        c.name[..2].copy_from_slice(&[b'K', b'1' + c.channel as u8]);
        0
    }
    unsafe extern "system" fn create(p: P, b: *mut BufferInfo, n: i32, size: i32, cb: *const Callbacks) -> i32 {
        assert_eq!((n, size), (8, N as i32));
        let mut all = me(p).bufs.lock().unwrap();
        for b in std::slice::from_raw_parts_mut(b, 8) {
            for k in 0..2 {
                b.buffers[k] = Box::leak(vec![0u64; N].into_boxed_slice()).as_mut_ptr() as P;
            }
            all.push([b.buffers[0] as usize, b.buffers[1] as usize]);
        }
        me(p).cb.store(cb as usize, Ordering::SeqCst);
        0
    }
    unsafe extern "system" fn nothing(_: P) -> i32 {
        0
    }
    unsafe extern "system" fn future(_: P, _: i32, _: P) -> i32 {
        -1
    }
    static VT: Vtbl = Vtbl {
        query,
        add_ref: count,
        release: count,
        init,
        driver_name: put_text,
        driver_version: version,
        error_message: put_text,
        start,
        stop,
        channels,
        latencies,
        buffer_size: sizes,
        can_rate,
        get_rate,
        set_rate,
        clocks,
        set_clock: num,
        position,
        channel_info: chan,
        create_buffers: create,
        dispose_buffers: nothing,
        panel: nothing,
        future,
        output_ready: nothing,
    };
    pub fn fake(name: &str) -> P {
        Box::into_raw(Box::new(Fake { vt: &VT, name: name.into(), rate: Mutex::new(44_100.0), run: Default::default(), bufs: Default::default(), cb: Default::default() })) as P
    }

    /// Listens for `secs` and gives (peak, oscillations per second, jumps in the wave).
    fn hear(b: &AudioBuf, ch: usize, secs: f32) -> (f32, f32, usize) {
        b.lock().unwrap().clear();
        let mut v = Vec::new();
        while v.len() < (secs * 48_000.0) as usize {
            std::thread::sleep(Duration::from_millis(20));
            v.extend(b.lock().unwrap().drain(..).skip(ch).step_by(2));
            if v.is_empty() && b.lock().unwrap().is_empty() && Arc::strong_count(b) == 1 {
                break;
            }
        }
        let peak = v.iter().fold(0f32, |a, x| a.max(x.abs()));
        let cross = v.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32;
        (peak, cross / (v.len() as f32 / 48_000.0), v.windows(2).filter(|w| (w[1] - w[0]).abs() > 0.06).count())
    }

    #[test]
    fn sample_types() {
        for k in [0, 1, 2, 3, 4, 8, 9, 10, 11, 16, 17, 18, 19, 20, 24, 25, 26, 27] {
            for v in [0.0f32, 0.5, -0.25, 1.0, -1.0] {
                let mut b = vec![0u8; match k % 16 { 0 => 2, 1 => 3, 4 => 8, _ => 4 }];
                put(k, v, &mut b);
                assert!((get(k, &b) - v).abs() < 0.0001, "Art {k}: {v} → {}", get(k, &b));
            }
        }
        assert_eq!(parse("ASIO: Studio · 2 · 3+4"), Some(("Studio · 2", 2)));
        assert_eq!(parse(&label("X", 6)), Some(("X", 6)));
        assert_eq!(parse("Lautsprecher"), None);
    }

    #[test]
    fn device_plays_and_records() {
        for name in ["Testgerät", "Testgerät 44100"] {
            let (tone, back, play) = (crate::audio::new_buf(), crate::audio::new_buf(), crate::audio::new_buf());
            let a = input(name, 0, tone.clone());
            let _b = input(name, 2, back.clone());
            let _c = output(name, 0, play.clone());
            let stop = Arc::new(AtomicBool::new(false));
            let feeder = {
                let (stop, play) = (stop.clone(), play.clone());
                std::thread::spawn(move || {
                    crate::tie::urgent();
                    let (t, mut n) = (Instant::now(), 0u64);
                    while !stop.load(Ordering::Relaxed) {
                        while (n as f64) < t.elapsed().as_secs_f64() * 48_000.0 {
                            let v = (n as f32 / 48_000.0 * 1000.0 * std::f32::consts::TAU).sin() * 0.25;
                            crate::audio::push_samples(&play, &[v, -v], 0.25);
                            n += 1;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                })
            };
            let until = Instant::now() + Duration::from_secs(10);
            while !a.state().is_empty() {
                assert!(Instant::now() < until, "{}", a.state());
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(400));
            let (p, f, j) = hear(&tone, 1, 1.0);
            assert!((p - 0.5).abs() < 0.01 && (f - 440.0).abs() < 5.0 && j <= 1, "{name} Eingang: Spitze {p}, {f} Hz, {j} Sprünge");
            let (p, f, j) = hear(&back, 0, 1.0);
            assert!((p - 0.25).abs() < 0.01 && (f - 1000.0).abs() < 10.0 && j <= 2, "{name} Ausgang: Spitze {p}, {f} Hz, {j} Sprünge");
            stop.store(true, Ordering::Relaxed);
            feeder.join().unwrap();
            // a channel the device does not have is explained
            let d = input(name, 8, crate::audio::new_buf());
            std::thread::sleep(Duration::from_millis(200));
            assert!(d.state().contains("nur 4 Eingänge"), "{}", d.state());
        }
    }

    #[test]
    fn driver_crash_and_hang() {
        let e = ask("Testgerät fehlt").unwrap_err();
        assert!(e.contains("eingesteckt") && e.contains("kein Strom"), "{e}");
        assert_eq!(ask("Testgerät").unwrap(), (["K1", "K2", "K3", "K4"].map(String::from).to_vec(), ["K1", "K2", "K3", "K4"].map(String::from).to_vec()));
        assert!(ask("gibt es nicht").unwrap_err().contains("nicht installiert"));
        for (name, text) in [("Testgerät stirbt", "beendet"), ("Testgerät hängt", "antwortet nicht")] {
            let b = crate::audio::new_buf();
            let t = input(name, 0, b);
            let until = Instant::now() + Duration::from_secs(20);
            let mut said = false;
            while t.dev.starts.load(Ordering::Relaxed) < 2 {
                said |= t.state().contains(text);
                assert!(Instant::now() < until, "{name}: {}", t.state());
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(said, "{name}");
        }
    }

    /// Asks the real drivers of this computer (opens them shortly, plays nothing).
    #[test]
    #[ignore]
    fn real_drivers() {
        for (n, id) in drivers() {
            println!("{n} {id}: {:?}", ask(&n));
        }
    }
}
