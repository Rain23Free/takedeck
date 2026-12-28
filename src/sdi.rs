//! Picture and sound out of an SDI or HDMI card of the DeckLink family.
//!
//! The card is driven by its maker's driver ("Desktop Video"), which TakeDeck does not bring along.
//! As with the other drivers the work is done by a helper program (`--sdi …`): it gets raw pictures
//! and sound exactly like the video tool does (see `media::Encoder`), and the card sets the pace.

use std::sync::Mutex;
use std::time::Duration;

/// A picture form the card can send.
pub struct Mode {
    pub name: &'static str,
    pub code: u32,
    pub w: usize,
    pub h: usize,
    /// One frame lasts dur/scale seconds.
    pub dur: i64,
    pub scale: i64,
    pub fields: bool,
}

const fn m(name: &'static str, code: &[u8; 4], w: usize, h: usize, dur: i64, scale: i64, fields: bool) -> Mode {
    Mode { name, code: u32::from_be_bytes(*code), w, h, dur, scale, fields }
}

pub const MODES: [Mode; 21] = [
    m("1080i50", b"Hi50", 1920, 1080, 1000, 25_000, true),
    m("1080p25", b"Hp25", 1920, 1080, 1000, 25_000, false),
    m("1080p50", b"Hp50", 1920, 1080, 1000, 50_000, false),
    m("1080p30", b"Hp30", 1920, 1080, 1000, 30_000, false),
    m("1080p60", b"Hp60", 1920, 1080, 1000, 60_000, false),
    m("1080p24", b"24ps", 1920, 1080, 1000, 24_000, false),
    m("1080p23,98", b"23ps", 1920, 1080, 1001, 24_000, false),
    m("1080p29,97", b"Hp29", 1920, 1080, 1001, 30_000, false),
    m("1080p59,94", b"Hp59", 1920, 1080, 1001, 60_000, false),
    m("1080i59,94", b"Hi59", 1920, 1080, 1001, 30_000, true),
    m("1080i60", b"Hi60", 1920, 1080, 1000, 30_000, true),
    m("720p50", b"hp50", 1280, 720, 1000, 50_000, false),
    m("720p59,94", b"hp59", 1280, 720, 1001, 60_000, false),
    m("720p60", b"hp60", 1280, 720, 1000, 60_000, false),
    m("2160p25", b"4k25", 3840, 2160, 1000, 25_000, false),
    m("2160p50", b"4k50", 3840, 2160, 1000, 50_000, false),
    m("2160p24", b"4k24", 3840, 2160, 1000, 24_000, false),
    m("2160p30", b"4k30", 3840, 2160, 1000, 30_000, false),
    m("2160p60", b"4k60", 3840, 2160, 1000, 60_000, false),
    m("2160p29,97", b"4k29", 3840, 2160, 1001, 30_000, false),
    m("2160p59,94", b"4k59", 3840, 2160, 1001, 60_000, false),
];

/// Address of a card for `media::Encoder`.
pub fn target(device: &str, mode: usize) -> String {
    format!("sdi:{}|{device}", mode.min(MODES.len() - 1))
}

/// The helper's command line for an address made by `target`.
pub fn command(target: &str, w: u32, h: u32, fps: f32, nv12: bool, sound_port: u16) -> Option<std::process::Command> {
    let (mode, device) = target.strip_prefix("sdi:")?.split_once('|')?;
    let form = if nv12 { "nv12" } else { "rgba" };
    Some(crate::tie::own_exe(&["--sdi", device, mode, &w.to_string(), &h.to_string(), &format!("{fps:.4}"), form, &sound_port.to_string()]))
}

#[derive(Default)]
struct Search {
    busy: bool,
    /// Cards found: (name, usable modes).
    found: Option<Result<Vec<(String, Vec<usize>)>, String>>,
}
static SEARCH: Mutex<Search> = Mutex::new(Search { busy: false, found: None });

/// Looks for cards in the background.
pub fn look() {
    {
        let mut s = SEARCH.lock().unwrap();
        if s.busy {
            return;
        }
        s.busy = true;
    }
    std::thread::spawn(|| {
        let r = ask();
        *SEARCH.lock().unwrap() = Search { busy: false, found: Some(r) };
    });
}

fn ask() -> Result<Vec<(String, Vec<usize>)>, String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut c = crate::tie::own_exe(&["--sdi-list"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    crate::tie::tie(&c);
    let mut out = c.stdout.take().ok_or("keine Verbindung")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut t = Vec::new();
        let _ = out.read_to_end(&mut t);
        tx.send(String::from_utf8_lossy(&t).to_string())
    });
    let t = rx.recv_timeout(Duration::from_secs(15)).unwrap_or_default();
    let _ = c.kill();
    let _ = c.wait();
    let line = t.lines().find(|l| l.starts_with('{')).ok_or("Der Treiber der SDI-Karte antwortet nicht.")?;
    let v: serde_json::Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    match v["error"].as_str() {
        Some(e) => Err(e.into()),
        None => serde_json::from_value(v["cards"].clone()).map_err(|e| e.to_string()),
    }
}

/// Choice of card and picture form for one output.
pub fn ui(ui: &mut egui::Ui, id: usize, device: &mut String, mode: &mut usize) {
    let (busy, found) = {
        let s = SEARCH.lock().unwrap();
        (s.busy, s.found.clone())
    };
    if !busy && found.is_none() {
        look();
    }
    let cards = found.as_ref().and_then(|f| f.as_ref().ok()).cloned().unwrap_or_default();
    if device.is_empty() {
        if let Some(c) = cards.first() {
            *device = c.0.clone();
        }
    }
    ui.horizontal(|ui| {
        let shown = if device.is_empty() { "– keine Karte –" } else { device.as_str() };
        egui::ComboBox::from_id_salt(("sdidev", id)).width(200.0).selected_text(shown).show_ui(ui, |ui| {
            for (n, _) in &cards {
                ui.selectable_value(device, n.clone(), n);
            }
            if cards.is_empty() {
                ui.label("Keine Karte gefunden");
            }
        });
        let can = cards.iter().find(|c| c.0 == *device).map(|c| c.1.clone());
        egui::ComboBox::from_id_salt(("sdimode", id)).width(110.0).selected_text(MODES[(*mode).min(MODES.len() - 1)].name).show_ui(ui, |ui| {
            for (k, m) in MODES.iter().enumerate() {
                if can.as_ref().is_none_or(|c| c.contains(&k)) {
                    ui.selectable_value(mode, k, m.name);
                }
            }
        });
        if busy {
            ui.add(egui::Spinner::new());
            ui.label("Karten werden gesucht …");
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else if ui.button("Neu suchen").on_hover_text("Nach dem Einbau oder Anstecken einer Karte").clicked() {
            look();
        }
    });
    match &found {
        Some(Err(e)) if !busy => {
            ui.label(egui::RichText::new(e).small().color(egui::Color32::from_rgb(230, 180, 110)));
        }
        Some(Ok(c)) if c.is_empty() && !busy => {
            ui.label(egui::RichText::new("Der Treiber ist da, aber keine Karte mit Ausgang. Ist sie eingesteckt?").small().color(egui::Color32::from_rgb(230, 180, 110)));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- pictures

/// Picture as brightness plane and colour pairs at half resolution (NV12).
pub struct Pic {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

/// Broadcast colours (BT.709, limited range) from RGBA.
pub fn to_nv12(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 3 / 2];
    let (luma, chroma) = out.split_at_mut(w * h);
    for (y, p) in luma.iter_mut().zip(rgba.chunks_exact(4)) {
        *y = ((47 * p[0] as i32 + 157 * p[1] as i32 + 16 * p[2] as i32 + 128 + (16 << 8)) >> 8) as u8;
    }
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            let mut s = [0i32; 3];
            for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let o = ((y * 2 + dy) * w + x * 2 + dx) * 4;
                for k in 0..3 {
                    s[k] += rgba[o + k] as i32;
                }
            }
            let o = y * w + x * 2;
            chroma[o] = ((-26 * s[0] - 86 * s[1] + 112 * s[2] + 512 + (128 << 10)) >> 10).clamp(0, 255) as u8;
            chroma[o + 1] = ((112 * s[0] - 102 * s[1] - 10 * s[2] + 512 + (128 << 10)) >> 10).clamp(0, 255) as u8;
        }
    }
    out
}

/// Where a line of the target lies in the source: (first line, second line, share of the second 0..=64).
fn between(y: usize, to: usize, from: usize) -> (usize, usize, u32) {
    let p = ((y as f32 + 0.5) * from as f32 / to as f32 - 0.5).clamp(0.0, (from - 1) as f32);
    let a = p as usize;
    (a, (a + 1).min(from - 1), ((p - a as f32) * 64.0) as u32)
}

/// Writes `src` as U Y V Y into `dst` (`w` × `h`, `row` bytes per line). `field`: only lines 0,2,4…
/// or 1,3,5…
pub fn to_uyvy(src: &Pic, dst: &mut [u8], w: usize, h: usize, row: usize, field: Option<usize>) {
    let columns = |to: usize, from: usize| -> Vec<(usize, usize, u32)> { (0..to).map(|x| between(x, to, from)).collect() };
    let same = src.w == w;
    let (lx, cx) = if same { (vec![], vec![]) } else { (columns(w, src.w), columns(w / 2, src.w / 2)) };
    let mix = |a: u8, b: u8, k: u32| ((a as u32 * (64 - k) + b as u32 * k + 32) >> 6) as u8;
    let lines = h.div_ceil(4);
    std::thread::scope(|s| {
        for (part, block) in dst[..row * h].chunks_mut(row * lines).enumerate() {
            let (lx, cx) = (&lx, &cx);
            s.spawn(move || {
                let (mut l, mut c) = (vec![0u8; src.w], vec![0u8; src.w]);
                for (i, line) in block.chunks_mut(row).enumerate() {
                    let y = part * lines + i;
                    if field.is_some_and(|f| y % 2 != f) {
                        continue;
                    }
                    let luma = |y: usize| &src.data[y * src.w..][..src.w];
                    let chroma = |y: usize| &src.data[(src.h + y) * src.w..][..src.w];
                    let blend = |to: &mut [u8], a: &[u8], b: &[u8], k: u32| {
                        if k == 0 {
                            to.copy_from_slice(a);
                        } else {
                            for ((t, a), b) in to.iter_mut().zip(a).zip(b) {
                                *t = mix(*a, *b, k);
                            }
                        }
                    };
                    let (a, b, k) = if src.h == h { (y, y, 0) } else { between(y, h, src.h) };
                    blend(&mut l, luma(a), luma(b), k);
                    let (a, b, k) = between(y, h, src.h / 2);
                    blend(&mut c, chroma(a), chroma(b), k);
                    if same {
                        for ((o, l), c) in line[..w * 2].chunks_exact_mut(4).zip(l.chunks_exact(2)).zip(c.chunks_exact(2)) {
                            o.copy_from_slice(&[c[0], l[0], c[1], l[1]]);
                        }
                    } else {
                        for (x, o) in line[..w * 2].chunks_exact_mut(4).enumerate() {
                            let (a, b, k) = cx[x];
                            o[0] = mix(c[a * 2], c[b * 2], k);
                            o[2] = mix(c[a * 2 + 1], c[b * 2 + 1], k);
                            for e in 0..2 {
                                let (a, b, k) = lx[x * 2 + e];
                                o[1 + e * 2] = mix(l[a], l[b], k);
                            }
                        }
                    }
                }
            });
        }
    });
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn host(_: &[String]) {
    eprintln!("Die Ausgabe über SDI-Karten gibt es bisher nur unter Windows.");
    std::process::exit(1);
}
#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn list() {
    println!("{}", serde_json::json!({ "error": "Die Ausgabe über SDI-Karten gibt es bisher nur unter Windows." }));
}
#[cfg(all(windows, target_arch = "x86_64"))]
pub use win::{host, list};

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::*;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::Arc;

    type P = *mut c_void;

    /// A COM interface number as it lies in memory.
    pub const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
        let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
        [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
    }
    const UNKNOWN: [u8; 16] = guid(0, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
    const CLASS_ITERATOR: [u8; 16] = guid(0xBA6C6F44, 0x6DA5, 0x4DCE, [0x94, 0xAA, 0xEE, 0x2D, 0x13, 0x72, 0xA6, 0x76]);
    const ITERATOR: [u8; 16] = guid(0x50FB36CD, 0x3063, 0x4B73, [0xBD, 0xBB, 0x95, 0x80, 0x87, 0xF2, 0xD8, 0xBA]);
    /// The output of drivers since version 15 and of those before.
    pub const OUTPUT: [u8; 16] = guid(0x5F227C95, 0x39D7, 0x46C7, [0x8B, 0x7D, 0x9C, 0x81, 0x79, 0x5F, 0xBB, 0xE4]);
    pub const OUTPUT_OLD: [u8; 16] = guid(0xBE2D9020, 0x461E, 0x442F, [0x84, 0xB7, 0xE9, 0x49, 0xCB, 0x95, 0x3B, 0x9D]);
    pub const BUFFER: [u8; 16] = guid(0x81F03D70, 0xDE13, 0x4B17, [0x87, 0x3A, 0xC8, 0xAC, 0x96, 0x89, 0xC6, 0x82]);
    const DONE: [u8; 16] = guid(0x5BE6DF26, 0x02CE, 0x433E, [0x99, 0xD9, 0x9A, 0x87, 0xC3, 0xAC, 0x17, 0x1F]);
    const DONE_OLD: [u8; 16] = guid(0x20AA5225, 0x1958, 0x47CB, [0x82, 0x0B, 0x80, 0xA8, 0xD5, 0x21, 0xA6, 0xEE]);
    const YUV: u32 = u32::from_be_bytes(*b"2vuy");

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(r: P, how: u32) -> i32;
        fn CoCreateInstance(cls: *const [u8; 16], outer: P, ctx: u32, iid: *const [u8; 16], out: *mut P) -> i32;
    }
    #[link(name = "oleaut32")]
    extern "system" {
        fn SysStringLen(s: *const u16) -> u32;
        fn SysFreeString(s: *const u16);
    }

    /// Calls function number `$i` of a COM object.
    macro_rules! call {
        ($o:expr, $i:expr, ($($t:ty),*) $(-> $r:ty)?, $($a:expr),*) => {{
            let o: P = $o;
            let f: unsafe extern "system" fn(P $(, $t)*) $(-> $r)? = std::mem::transmute(*(*(o as *const *const usize)).add($i));
            f(o $(, $a)*)
        }};
    }

    /// A COM object that is given back at the end.
    pub struct Obj(pub P);
    impl Drop for Obj {
        fn drop(&mut self) {
            // SAFETY: made from a living object only.
            unsafe { call!(self.0, 2, () -> u32,) };
        }
    }
    unsafe fn query(o: P, id: &[u8; 16]) -> Option<Obj> {
        let mut p: P = std::ptr::null_mut();
        (call!(o, 0, (*const [u8; 16], *mut P) -> i32, id, &mut p) >= 0 && !p.is_null()).then_some(Obj(p))
    }

    const NO_DRIVER: &str = "Der Treiber der SDI-Karte fehlt. Bitte das kostenlose Paket „Desktop Video“ von Blackmagic Design installieren und den Rechner neu starten.";

    unsafe fn cards() -> Result<Vec<(String, Obj)>, String> {
        CoInitializeEx(std::ptr::null_mut(), 0);
        let mut it: P = std::ptr::null_mut();
        if CoCreateInstance(&CLASS_ITERATOR, std::ptr::null_mut(), 1, &ITERATOR, &mut it) < 0 || it.is_null() {
            return Err(NO_DRIVER.into());
        }
        let it = Obj(it);
        let mut out: Vec<(String, Obj)> = Vec::new();
        loop {
            let mut d: P = std::ptr::null_mut();
            if call!(it.0, 3, (*mut P) -> i32, &mut d) != 0 || d.is_null() {
                return Ok(out);
            }
            let d = Obj(d);
            let mut s: *const u16 = std::ptr::null();
            let mut name = String::new();
            if call!(d.0, 4, (*mut *const u16) -> i32, &mut s) >= 0 && !s.is_null() {
                name = String::from_utf16_lossy(std::slice::from_raw_parts(s, SysStringLen(s) as usize));
                SysFreeString(s);
            }
            // two cards of the same kind
            let twins = out.iter().filter(|c| c.0 == name || c.0.starts_with(&format!("{name} #"))).count();
            if twins > 0 {
                name = format!("{name} #{}", twins + 1);
            }
            out.push((name, d));
        }
    }

    /// The card's output, whichever driver version it comes from; true = old version.
    unsafe fn output(card: P) -> Option<(Obj, bool)> {
        query(card, &OUTPUT).map(|o| (o, false)).or_else(|| query(card, &OUTPUT_OLD).map(|o| (o, true)))
    }

    unsafe fn supports(out: P, m: &Mode) -> bool {
        let (mut real, mut ok) = (0u32, 0i32);
        let none = u32::from_be_bytes(*b"none");
        call!(out, 3, (u32, u32, u32, u32, u32, *mut u32, *mut i32) -> i32, 0, m.code, YUV, none, 0, &mut real, &mut ok) >= 0 && ok != 0
    }

    pub fn list() {
        // SAFETY: calls the installed driver in the order its interface asks for.
        let r = unsafe {
            cards().map(|l| {
                l.iter()
                    .filter_map(|(n, c)| output(c.0).map(|o| (n.clone(), (0..MODES.len()).filter(|k| supports(o.0 .0, &MODES[*k])).collect::<Vec<_>>())))
                    .collect::<Vec<_>>()
            })
        };
        println!("{}", match r {
            Ok(c) => serde_json::json!({ "cards": c }),
            Err(e) => serde_json::json!({ "error": e }),
        });
    }

    /// Our object that hears when a picture has left the card.
    #[repr(C)]
    struct Done {
        vt: *const DoneVt,
        refs: AtomicU32,
        tx: Sender<usize>,
    }
    #[repr(C)]
    struct DoneVt {
        query: unsafe extern "system" fn(P, *const [u8; 16], *mut P) -> i32,
        add: unsafe extern "system" fn(P) -> u32,
        release: unsafe extern "system" fn(P) -> u32,
        frame: unsafe extern "system" fn(P, P, u32) -> i32,
        stopped: unsafe extern "system" fn(P) -> i32,
    }
    unsafe extern "system" fn d_query(p: P, id: *const [u8; 16], out: *mut P) -> i32 {
        if [UNKNOWN, DONE, DONE_OLD].contains(&*id) {
            d_add(p);
            *out = p;
            return 0;
        }
        *out = std::ptr::null_mut();
        0x8000_4002u32 as i32
    }
    unsafe extern "system" fn d_add(p: P) -> u32 {
        (*(p as *const Done)).refs.fetch_add(1, Ordering::Relaxed) + 1
    }
    unsafe extern "system" fn d_release(p: P) -> u32 {
        // lives as long as the helper program
        (*(p as *const Done)).refs.fetch_sub(1, Ordering::Relaxed) - 1
    }
    unsafe extern "system" fn d_frame(p: P, f: P, _: u32) -> i32 {
        let _ = (*(p as *const Done)).tx.send(f as usize);
        0
    }
    unsafe extern "system" fn d_stopped(_: P) -> i32 {
        0
    }
    static DONE_VT: DoneVt = DoneVt { query: d_query, add: d_add, release: d_release, frame: d_frame, stopped: d_stopped };

    /// What arrives from TakeDeck.
    pub struct Source {
        pub w: usize,
        pub h: usize,
        pub nv12: bool,
        pub fps: f64,
    }

    #[derive(Default)]
    struct Inbox {
        pics: Mutex<VecDeque<(u64, Arc<Pic>)>>,
        /// Stereo samples that arrived; the number of the first one still here.
        sound: Mutex<(VecDeque<[f32; 2]>, i64)>,
        end: AtomicBool,
    }

    /// Pictures waiting in the card before it starts.
    const AHEAD: usize = 3;

    /// Sends pictures and sound to `out` until the pictures end.
    ///
    /// # Safety
    /// `out` must be a living output object of the stated version.
    pub unsafe fn play(out: P, old: bool, mode: &Mode, src: Source, mut pics: impl Read + Send + 'static, sound: Option<Box<dyn Read + Send>>) -> Result<(), String> {
        if !supports(out, mode) {
            return Err(format!("Diese SDI-Karte kann {} nicht ausgeben – bitte ein anderes Format wählen.", mode.name));
        }
        // function numbers: the old version has one more before the pictures and two fewer after them
        let (create, schedule, listen, audio) = if old { (10, 13, 14, 16) } else { (9, 14, 15, 17) };
        let e = call!(out, 7, (u32, u32) -> i32, mode.code, 0);
        if e < 0 {
            return Err(if e as u32 == 0x8007_0005 { "Ein anderes Programm benutzt die SDI-Karte gerade.".to_string() } else { format!("Die SDI-Karte startet nicht (0x{:08X}).", e as u32) });
        }
        if call!(out, audio, (u32, u32, u32, u32) -> i32, 48_000, 32, 2, 2) < 0 {
            return Err("Die SDI-Karte nimmt keinen Ton an.".into());
        }
        let (tx, free) = channel::<usize>();
        let done = Box::into_raw(Box::new(Done { vt: &DONE_VT, refs: AtomicU32::new(1), tx: tx.clone() }));
        call!(out, listen, (P) -> i32, done as P);
        let row = mode.w * 2;
        for _ in 0..AHEAD + 2 {
            let mut f: P = std::ptr::null_mut();
            if call!(out, create, (i32, i32, i32, u32, u32, *mut P) -> i32, mode.w as i32, mode.h as i32, row as i32, YUV, 0, &mut f) < 0 || f.is_null() {
                return Err("Die SDI-Karte hat keinen Bildspeicher frei.".into());
            }
            let _ = tx.send(f as usize);
        }

        let inbox = Arc::new(Inbox::default());
        let (i, nv12) = (inbox.clone(), src.nv12);
        let (sw, sh) = (src.w, src.h);
        std::thread::spawn(move || {
            let mut n = 0;
            loop {
                let mut data = vec![0u8; if nv12 { sw * sh * 3 / 2 } else { sw * sh * 4 }];
                if pics.read_exact(&mut data).is_err() {
                    i.end.store(true, Ordering::Relaxed);
                    break;
                }
                if !nv12 {
                    data = to_nv12(&data, sw, sh);
                }
                let mut q = i.pics.lock().unwrap();
                q.push_back((n, Arc::new(Pic { w: sw, h: sh, data })));
                if q.len() > 12 {
                    q.pop_front();
                }
                n += 1;
            }
        });
        if let Some(mut s) = sound {
            let i = inbox.clone();
            std::thread::spawn(move || {
                let mut b = [0u8; 960];
                while s.read_exact(&mut b).is_ok() {
                    let mut q = i.sound.lock().unwrap();
                    q.0.extend(b.chunks_exact(8).map(|c| [f32::from_le_bytes([c[0], c[1], c[2], c[3]]), f32::from_le_bytes([c[4], c[5], c[6], c[7]])]));
                    while q.0.len() > 96_000 {
                        q.0.pop_front();
                        q.1 += 1;
                    }
                }
            });
        }

        crate::tie::urgent();
        // two pictures in stock before it begins
        while inbox.pics.lock().unwrap().len() < 2 && !inbox.end.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
        let black = {
            let mut data = vec![16u8; sw * sh * 3 / 2];
            data[sw * sh..].fill(128);
            Arc::new(Pic { w: sw, h: sh, data })
        };
        // source pictures per output picture; place in the source (in pictures, runs evenly)
        let ratio = src.fps * mode.dur as f64 / mode.scale as f64;
        // the picture and the sound of the whole output picture must have arrived
        let behind = (ratio - 1.0).max(0.0);
        let mut place = 0.0f64;
        let mut heard = 0.0f64;
        let mut last = black.clone();
        let mut n: i64 = 0;
        let mut samples: i64 = 0;
        let mut running = false;
        let mut told = std::time::Instant::now();
        call!(out, audio + 3, () -> i32,);
        let result = loop {
            let f = match free.recv_timeout(Duration::from_secs(3)) {
                Ok(f) => f as P,
                Err(_) => break Err("Die SDI-Karte antwortet nicht mehr. Ist sie noch angeschlossen?".to_string()),
            };
            if inbox.end.load(Ordering::Relaxed) && inbox.pics.lock().unwrap().back().is_none_or(|p| p.0 as f64 <= place + behind) {
                break Ok(());
            }
            let start = n < AHEAD as i64;
            if !start {
                place += ratio;
                let newest = inbox.pics.lock().unwrap().back().map_or(0.0, |p| p.0 as f64) - behind;
                if place > newest {
                    place = newest; // nothing new: the picture stands
                } else if newest - place > 3.0 + ratio {
                    place = newest - 1.5; // fell behind (clocks differ, computer was busy)
                }
            }
            let mut pick = |at: f64| -> Arc<Pic> {
                let mut q = inbox.pics.lock().unwrap();
                while q.len() > 1 && q[1].0 as f64 <= at {
                    q.pop_front();
                }
                if let Some(p) = q.front().filter(|p| p.0 as f64 <= at) {
                    last = p.1.clone();
                }
                last.clone()
            };
            let (first, second) = if start { (black.clone(), black.clone()) } else { (pick(place), if mode.fields { pick(place + ratio / 2.0) } else { black.clone() }) };
            let put = |to: P| {
                // SAFETY: the card's frame has `row` × `h` bytes.
                let to = unsafe { std::slice::from_raw_parts_mut(to as *mut u8, row * mode.h) };
                if mode.fields {
                    to_uyvy(&first, to, mode.w, mode.h, row, Some(0));
                    to_uyvy(&second, to, mode.w, mode.h, row, Some(1));
                } else {
                    to_uyvy(&first, to, mode.w, mode.h, row, None);
                }
            };
            let mut mem: P = std::ptr::null_mut();
            if old {
                if call!(f, 8, (*mut P) -> i32, &mut mem) >= 0 && !mem.is_null() {
                    put(mem);
                }
            } else if let Some(b) = query(f, &BUFFER) {
                call!(b.0, 5, (u32) -> i32, 2);
                if call!(b.0, 3, (*mut P) -> i32, &mut mem) >= 0 && !mem.is_null() {
                    put(mem);
                }
                call!(b.0, 6, (u32) -> i32, 2);
            }
            let e = call!(out, schedule, (P, i64, i64, i64) -> i32, f, n * mode.dur, mode.dur, mode.scale);
            if e < 0 {
                break Err(format!("Die SDI-Karte nimmt kein Bild mehr an (0x{:08X}).", e as u32));
            }
            // the sound that belongs to this picture, minimally faster or slower if the clocks differ
            let until = (n + 1) * mode.dur * 48_000 / mode.scale;
            let count = (until - samples) as usize;
            let mut block = vec![0i32; count * 2];
            if !start {
                // a hundredth of a second later, so that it has surely arrived
                let should = place / src.fps * 48_000.0 - 480.0;
                if (should - heard).abs() > 1_000.0 {
                    heard = should;
                }
                let step = 1.0 + ((should - heard) / 48_000.0).clamp(-0.002, 0.002);
                let mut q = inbox.sound.lock().unwrap();
                for o in block.chunks_exact_mut(2) {
                    let at = heard.floor();
                    let i = at as i64 - q.1;
                    if i >= 0 && i as usize + 1 < q.0.len() {
                        let (a, b, k) = (q.0[i as usize], q.0[i as usize + 1], (heard - at) as f32);
                        for c in 0..2 {
                            o[c] = ((a[c] + (b[c] - a[c]) * k).clamp(-1.0, 1.0) as f64 * 2_147_483_000.0) as i32;
                        }
                    }
                    heard += step;
                }
                let gone = (heard as i64 - q.1 - 4_800).clamp(0, q.0.len() as i64);
                q.0.drain(..gone as usize);
                q.1 += gone;
            }
            let mut took = 0u32;
            call!(out, audio + 5, (*const i32, u32, i64, i64, *mut u32) -> i32, block.as_ptr(), count as u32, samples, 48_000, &mut took);
            samples = until;
            n += 1;
            if n == AHEAD as i64 {
                call!(out, audio + 4, () -> i32,);
                let e = call!(out, audio + 9, (i64, i64, f64) -> i32, 0, mode.scale, 1.0);
                if e < 0 {
                    break Err(format!("Die SDI-Ausgabe startet nicht (0x{:08X}).", e as u32));
                }
                running = true;
            }
            if running && told.elapsed() > Duration::from_millis(500) {
                told = std::time::Instant::now();
                eprintln!("frame={n}");
            }
        };
        if running {
            let mut at = 0i64;
            call!(out, audio + 10, (i64, *mut i64, i64) -> i32, 0, &mut at, mode.scale);
        }
        call!(out, audio + 1, () -> i32,);
        call!(out, 8, () -> i32,);
        result
    }

    /// The helper program: `--sdi card mode width height fps nv12|rgba port`.
    pub fn host(a: &[String]) {
        let r = (|| {
            let n = |k: usize| a.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            let (name, mode) = (a.first().ok_or("keine Karte")?, &MODES[(n(1) as usize).min(MODES.len() - 1)]);
            let src = Source { w: n(2) as usize, h: n(3) as usize, fps: n(4).max(1.0), nv12: a.get(5).is_some_and(|f| f == "nv12") };
            let sound = std::net::TcpStream::connect(("127.0.0.1", n(6) as u16)).ok().map(|s| Box::new(s) as Box<dyn Read + Send>);
            let pics = std::io::stdin();
            #[cfg(test)]
            if name.starts_with("Testkarte") {
                // SAFETY: the stand-in is a complete output object.
                return unsafe { super::tests::helper(name, mode, src, pics, sound) };
            }
            // SAFETY: calls the installed driver in the order its interface asks for.
            unsafe {
                let all = cards()?;
                let c = all.iter().find(|c| c.0 == *name).ok_or(format!("Die SDI-Karte „{name}“ ist nicht da. Ist sie angeschlossen?"))?;
                let (out, old) = output(c.1 .0).ok_or("Diese Karte hat keinen Ausgang, oder ihr Treiber ist zu alt (bitte „Desktop Video“ aktualisieren).")?;
                play(out.0, old, mode, src, pics, sound)
            }
        })();
        if let Err(e) = &r {
            eprintln!("{e}");
        }
        std::process::exit(r.is_err() as i32);
    }
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod tests {
    use super::win::*;
    use super::*;
    use std::ffi::c_void;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    type P = *mut c_void;

    /// What the stand-in card got: per picture (time, brightness of line 0 and 1, colour), and the sound.
    #[derive(Default)]
    struct Got {
        pics: Vec<(i64, u8, u8, u8)>,
        sound: Vec<i32>,
        queue: std::collections::VecDeque<(i64, usize)>,
        problems: Vec<String>,
        done: usize,
        dur: i64,
    }
    #[repr(C)]
    struct Card {
        vt: *const usize,
        got: Mutex<Got>,
        run: AtomicBool,
        name: String,
        old: bool,
        size: (usize, usize),
    }
    #[repr(C)]
    struct Frame {
        vt: *const usize,
        mem: Vec<u8>,
        open: AtomicBool,
        queued: AtomicBool,
    }
    unsafe fn me<'a>(p: P) -> &'a Card {
        &*(p as *const Card)
    }
    unsafe extern "system" fn zero(_: P) -> i32 {
        0
    }
    unsafe extern "system" fn supports(_: P, _: u32, m: u32, f: u32, _: u32, _: u32, _: *mut u32, ok: *mut i32) -> i32 {
        *ok = (f == 0x3276_7579 && m != u32::from_be_bytes(*b"4k60")) as i32;
        0
    }
    unsafe extern "system" fn enable(p: P, _: u32, _: u32) -> i32 {
        if me(p).name.contains("belegt") { 0x8007_0005u32 as i32 } else { 0 }
    }
    unsafe extern "system" fn create(p: P, w: i32, h: i32, row: i32, _: u32, _: u32, out: *mut P) -> i32 {
        assert_eq!((w as usize, h as usize, row), (me(p).size.0, me(p).size.1, w * 2));
        let vt = if me(p).old { &OLD_FRAME } else { &FRAME };
        *out = Box::into_raw(Box::new(Frame { vt: vt.0.as_ptr(), mem: vec![0; (row * h) as usize], open: AtomicBool::new(false), queued: AtomicBool::new(false) })) as P;
        0
    }
    unsafe extern "system" fn schedule(p: P, f: P, at: i64, dur: i64, scale: i64) -> i32 {
        let _ = scale;
        let fr = &*(f as *const Frame);
        let mut g = me(p).got.lock().unwrap();
        if fr.queued.swap(true, Ordering::SeqCst) {
            g.problems.push("Bild doppelt eingereiht".into());
        }
        if !me(p).old && fr.open.load(Ordering::SeqCst) {
            g.problems.push("Speicher noch offen".into());
        }
        g.dur = dur;
        let row = me(p).size.0 * 2;
        g.pics.push((at, fr.mem[1], fr.mem[row + 1], fr.mem[0]));
        g.queue.push_back((at, f as usize));
        0
    }
    unsafe extern "system" fn listen(p: P, cb: P) -> i32 {
        me(p).got.lock().unwrap().done = cb as usize;
        0
    }
    unsafe extern "system" fn audio(_: P, rate: u32, bits: u32, ch: u32, _: u32) -> i32 {
        assert_eq!((rate, bits, ch), (48_000, 32, 2));
        0
    }
    unsafe extern "system" fn samples(p: P, b: *const i32, n: u32, at: i64, scale: i64, took: *mut u32) -> i32 {
        let mut g = me(p).got.lock().unwrap();
        if at != g.sound.len() as i64 / 2 || scale != 48_000 {
            let have = g.sound.len() / 2;
            g.problems.push(format!("Ton bei {at} statt {have}"));
        }
        g.sound.extend(std::slice::from_raw_parts(b, n as usize * 2));
        *took = n;
        0
    }
    unsafe extern "system" fn start(p: P, _: i64, scale: i64, _: f64) -> i32 {
        me(p).run.store(true, Ordering::SeqCst);
        let p = p as usize;
        std::thread::spawn(move || {
            let c = me(p as P);
            let t = Instant::now();
            let mut n = 0;
            while c.run.load(Ordering::SeqCst) {
                n += 1;
                let (dur, done) = {
                    let g = c.got.lock().unwrap();
                    (g.dur, g.done)
                };
                if c.name.contains("Kabel") && n == 40 {
                    break;
                }
                std::thread::sleep(Duration::from_secs_f64((n * dur) as f64 / scale as f64).saturating_sub(t.elapsed()));
                let next = c.got.lock().unwrap().queue.pop_front();
                let Some((_, f)) = next else {
                    c.got.lock().unwrap().problems.push(format!("kein Bild da bei {n}"));
                    continue;
                };
                (*(f as *const Frame)).queued.store(false, Ordering::SeqCst);
                let call: unsafe extern "system" fn(P, P, u32) -> i32 = std::mem::transmute(*(*(done as *const *const usize)).add(3));
                call(done as P, f as P, 0);
            }
        });
        0
    }
    unsafe extern "system" fn stop(p: P, _: i64, _: *mut i64, _: i64) -> i32 {
        me(p).run.store(false, Ordering::SeqCst);
        0
    }
    // frames: the new form hands its memory out through a second interface
    unsafe extern "system" fn f_query(p: P, id: *const [u8; 16], out: *mut P) -> i32 {
        assert_eq!(*id, BUFFER);
        *out = p;
        0
    }
    unsafe extern "system" fn f_bytes(p: P, out: *mut P) -> i32 {
        let f = &mut *(p as *mut Frame);
        *out = f.mem.as_mut_ptr() as P;
        0
    }
    unsafe extern "system" fn f_open(p: P, how: u32) -> i32 {
        assert_eq!(how, 2);
        (*(p as *const Frame)).open.store(true, Ordering::SeqCst);
        0
    }
    unsafe extern "system" fn f_close(p: P, _: u32) -> i32 {
        (*(p as *const Frame)).open.store(false, Ordering::SeqCst);
        0
    }
    struct Table([usize; 30]);
    static FRAME: std::sync::LazyLock<Table> = std::sync::LazyLock::new(|| {
        let mut t = [zero as *const () as usize; 30];
        (t[0], t[3], t[5], t[6]) = (f_query as *const () as usize, f_bytes as *const () as usize, f_open as *const () as usize, f_close as *const () as usize);
        Table(t)
    });
    static OLD_FRAME: std::sync::LazyLock<Table> = std::sync::LazyLock::new(|| {
        let mut t = [zero as *const () as usize; 30];
        t[8] = f_bytes as *const () as usize;
        Table(t)
    });
    fn card(name: &str, old: bool, m: &Mode) -> &'static Card {
        let mut t = [zero as *const () as usize; 30];
        (t[3], t[7]) = (supports as *const () as usize, enable as *const () as usize);
        let (c, s, l, a) = if old { (10, 13, 14, 16) } else { (9, 14, 15, 17) };
        (t[c], t[s], t[l], t[a], t[a + 5], t[a + 9], t[a + 10]) = (create as *const () as usize, schedule as *const () as usize, listen as *const () as usize, audio as *const () as usize, samples as *const () as usize, start as *const () as usize, stop as *const () as usize);
        let vt = Box::leak(Box::new(t)).as_ptr();
        Box::leak(Box::new(Card { vt, got: Default::default(), run: Default::default(), name: name.into(), old, size: (m.w, m.h) }))
    }

    pub unsafe fn helper(name: &str, mode: &Mode, src: Source, pics: std::io::Stdin, sound: Option<Box<dyn Read + Send>>) -> Result<(), String> {
        let c = card(name, name.contains("alt"), mode);
        let r = play(c as *const Card as P, c.old, mode, src, pics, sound);
        let g = c.got.lock().unwrap();
        if r.is_ok() {
            let peak = g.sound.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
            eprintln!("Testkarte: {} Bilder, hellstes {}, Tonspitze {}, Probleme {:?}", g.pics.len(), g.pics.iter().map(|p| p.1).max().unwrap_or(0), peak >> 16, g.problems);
        }
        r
    }

    /// Sends a second and a half of pictures that count up in brightness; every 25th source picture
    /// flashes and beeps. Gives the card back.
    fn send(mode: &'static Mode, old: bool, fps: f64, w: usize, h: usize, secs: f64) -> &'static Card {
        let c = card("Testkarte", old, mode);
        let (pr, mut pw) = std::io::pipe().unwrap();
        let (sr, mut sw) = std::io::pipe().unwrap();
        let feeder = std::thread::spawn(move || {
            let t = Instant::now();
            for i in 0..(secs * fps) as usize {
                let y = if matches!(i % 25, 10 | 11) { 235 } else { 20 + (i % 150) as u8 };
                let mut p = vec![y; w * h * 3 / 2];
                p[w * h..].fill(100);
                let per = 48_000.0 / fps;
                let (a, b) = ((i as f64 * per) as usize, ((i + 1) as f64 * per) as usize);
                let s: Vec<u8> = (a..b).flat_map(|_| if matches!(i % 25, 10 | 11) { [0.5f32, 0.5] } else { [0.0, 0.0] }).flat_map(|v| v.to_le_bytes()).collect();
                let _ = sw.write_all(&s);
                if pw.write_all(&p).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs_f64((i + 1) as f64 / fps).saturating_sub(t.elapsed()));
            }
        });
        let src = Source { w, h, nv12: true, fps };
        // SAFETY: the card is complete and lives for ever.
        unsafe { play(c as *const Card as P, old, mode, src, pr, Some(Box::new(sr))) }.unwrap();
        feeder.join().unwrap();
        c
    }

    fn check(name: &str, old: bool, fps: f64, w: usize, h: usize) {
        let mode = MODES.iter().find(|m| m.name == name).unwrap();
        let c = send(mode, old, fps, w, h, 2.5);
        let g = c.got.lock().unwrap();
        let what = format!("{name} alt={old} aus {w}x{h} mit {fps}");
        assert!(g.problems.len() <= 1, "{what}: {:?}", g.problems);
        assert!(g.pics.iter().enumerate().all(|(i, p)| p.0 == i as i64 * mode.dur), "{what}: Zeiten");
        let want = 2.5 * mode.scale as f64 / mode.dur as f64;
        assert!((g.pics.len() as f64 - want).abs() < want * 0.12 + 4.0, "{what}: {} Bilder statt {want}", g.pics.len());
        assert!(g.pics[5..].iter().all(|p| (99..=101).contains(&p.3)), "{what}: Farbe");
        // every flash has its beep: at the same time (within 1.5 source pictures)
        let sec = |i: usize| (i as i64 * mode.dur) as f64 / mode.scale as f64;
        let light = |i: usize| g.pics[i].1.max(g.pics[i].2) > 200;
        let flashes: Vec<f64> = (1..g.pics.len()).filter(|i| light(*i) && !light(*i - 1)).map(sec).collect();
        let loud = |i: usize| g.sound[i * 2].unsigned_abs() > 1 << 28;
        let beeps: Vec<f64> = (1..g.sound.len() / 2).filter(|i| loud(*i) && !loud(*i - 1)).map(|i| i as f64 / 48_000.0).collect();
        assert!(!flashes.is_empty() && flashes.len().abs_diff(beeps.len()) <= 1, "{what}: {flashes:?} {beeps:?}");
        for (f, b) in flashes.iter().zip(&beeps) {
            assert!((f - b).abs() < 1.5 / fps + 0.004, "{what}: Bild {f:.3} s, Ton {b:.3} s");
        }
        if mode.fields && fps > 40.0 {
            // both halves of a frame come from successive pictures
            let two = g.pics[6..].iter().filter(|p| p.2 == p.1 + 1).count();
            assert!(two * 10 > g.pics.len() * 7, "{what}: {two} von {}", g.pics.len());
        }
    }

    #[test]
    fn card_output_1080p50() {
        check("1080p50", false, 50.0, 1920, 1080);
    }
    #[test]
    fn card_output_other_forms() {
        std::thread::scope(|s| {
            s.spawn(|| check("1080i50", false, 50.0, 1280, 720));
            s.spawn(|| check("720p59,94", true, 30.0, 640, 360));
            s.spawn(|| check("1080p25", true, 50.0, 640, 360));
        });
    }

    #[test]
    fn colours_and_sizes() {
        // 4 × 2 points: white, black, red, blue
        let rgba: Vec<u8> = [[255u8, 255, 255, 255], [255, 255, 255, 255], [255, 0, 0, 255], [255, 0, 0, 255]].concat().repeat(2);
        let n = to_nv12(&rgba, 4, 2);
        assert_eq!(&n[..2], &[235, 235]);
        assert!((61..=65).contains(&n[2]), "{n:?}");
        assert_eq!(&n[8..10], &[128, 128]);
        assert!((100..=104).contains(&n[10]) && (238..=241).contains(&n[11]), "{n:?}");
        // a ramp stays a ramp when it is enlarged, and only the asked lines are written
        let mut data: Vec<u8> = (0..16 * 8).map(|i| (i % 16 * 10) as u8).collect();
        data.extend([128u8; 64]);
        let p = Pic { w: 16, h: 8, data };
        let mut o = vec![7u8; 32 * 2 * 16];
        to_uyvy(&p, &mut o, 32, 16, 64, Some(1));
        assert!(o[..64].iter().all(|v| *v == 7));
        let line: Vec<u8> = o[64..128].iter().skip(1).step_by(2).copied().collect();
        assert!(line.windows(2).all(|w| w[0] <= w[1]) && line[31] == 150, "{line:?}");
        // speed: one full picture
        let p = Pic { w: 1920, h: 1080, data: vec![90; 1920 * 1080 * 3 / 2] };
        let mut o = vec![0u8; 3840 * 2160 * 2];
        for (w, h) in [(1920, 1080), (3840, 2160)] {
            let t = Instant::now();
            for _ in 0..10 {
                to_uyvy(&p, &mut o, w, h, w * 2, None);
            }
            println!("{w}x{h}: {:.1} ms je Bild", t.elapsed().as_secs_f64() * 100.0);
        }
    }

    /// The whole way: encoder → helper program → card.
    #[test]
    fn encoder_to_card() {
        use crate::media::{Encoder, FrameSlot};
        let run = |name: &str, secs: f32| -> (Arc<Encoder>, String) {
            let slot = FrameSlot::default();
            let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
            let e = Arc::new(Encoder::start("ffmpeg", 320, 180, 50.0, slot.clone(), Some(rx), vec!["-pix_fmt".into(), "yuv420p".into()], target(name, 2)).unwrap());
            let t = Instant::now();
            let mut n = 0;
            while t.elapsed().as_secs_f32() < secs && !e.is_done() {
                *slot.lock().unwrap() = Some(Arc::new(vec![200u8; 320 * 180 * 4]));
                if let Some(v) = crate::media::used_twin(&slot) {
                    *v.lock().unwrap() = Some(Arc::new(vec![180u8; 320 * 180 * 3 / 2]));
                }
                while (n as f32) < t.elapsed().as_secs_f32() * 200.0 {
                    let _ = tx.send(vec![0.25; 480]);
                    n += 1;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            e.stop();
            let until = Instant::now() + Duration::from_secs(5);
            while !e.is_done() {
                assert!(Instant::now() < until, "{name} endet nicht");
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(100));
            let m = e.message();
            (e, m)
        };
        let (e, m) = run("Testkarte", 2.0);
        assert!(e.succeeded() && e.progress.load(Ordering::Relaxed), "{m}");
        assert!(m.contains("Testkarte:") && m.contains("Tonspitze 8191") && (m.contains("hellstes 180") || m.contains("hellstes 188")), "{m}");
        let (e, m) = run("Testkarte belegt", 5.0);
        assert!(!e.succeeded() && m.contains("anderes Programm"), "{m}");
        let (e, m) = run("Testkarte Kabel ab", 8.0);
        assert!(!e.succeeded() && m.contains("angeschlossen"), "{m}");
        let (e, m) = run("gibt es nicht", 5.0);
        assert!(!e.succeeded() && (m.contains("Desktop Video") || m.contains("nicht da")), "{m}");
        println!("{:?}", ask());
    }
}
