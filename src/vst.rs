//! VST3 sound effects of other makers.
//!
//! Every effect runs in a helper program of its own (this same EXE with `--vst FILE CLASS`). If an
//! effect crashes or hangs, the sound goes on without it and the effect is started again.
//!
//! Messages in both directions: kind (one byte), length (u32), content.
//! To the helper: `A` number + stereo samples, `W` show window (title), `P` parameter (u32 + f64).
//! Back: `J` description or `E` problem (first message), `A` number + processed samples,
//! `S` settings of the effect, `L` list of parameters.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Longest block an effect gets at once.
const MAX_BLOCK: usize = 1024;

/// One effect in a sound channel, as it is saved.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct VstCfg {
    /// Finds the running effect; unique in the whole program.
    pub uid: u64,
    pub file: String,
    pub class: String,
    pub name: String,
    pub on: bool,
    /// The effect's own settings (Base64).
    pub state: Arc<str>,
}

impl Default for VstCfg {
    fn default() -> Self {
        VstCfg { uid: 0, file: String::new(), class: String::new(), name: String::new(), on: true, state: "".into() }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Param {
    pub id: u32,
    pub name: String,
    pub value: f64,
    pub text: String,
}

#[derive(Clone, Default)]
pub struct Info {
    pub ready: bool,
    /// What is wrong ("" = nothing).
    pub error: String,
    /// Has a window of its own.
    pub view: bool,
    /// The sound comes this much later (samples).
    pub latency: u32,
    pub params: Vec<Param>,
}

/// A running effect.
pub struct Host {
    info: Mutex<Info>,
    state: Mutex<(u32, Arc<str>)>,
    /// How many saved settings were already handed to the mixer.
    seen: AtomicU32,
    to: Mutex<Option<Sender<Vec<u8>>>>,
    back: Mutex<Option<Receiver<Vec<u8>>>>,
    pid: AtomicU32,
    line: Mutex<Line>,
    kill: AtomicBool,
    end: AtomicBool,
}

/// State of the exchange with the helper, only used by the mixing thread.
#[derive(Default)]
struct Line {
    sent: u32,
    got: u32,
    late: Option<Instant>,
}

fn pack(kind: u8, content: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(content.len() + 5);
    m.push(kind);
    m.extend((content.len() as u32).to_le_bytes());
    m.extend(content);
    m
}

fn unpack(r: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut h = [0u8; 5];
    r.read_exact(&mut h).ok()?;
    let n = u32::from_le_bytes([h[1], h[2], h[3], h[4]]) as usize;
    if n > 256 << 20 {
        return None;
    }
    let mut b = vec![0u8; n];
    r.read_exact(&mut b).ok()?;
    Some((h[0], b))
}

fn floats(b: &[u8]) -> impl Iterator<Item = f32> + '_ {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
}

impl Host {
    pub fn info(&self) -> Info {
        self.info.lock().unwrap().clone()
    }

    fn send(&self, m: Vec<u8>) -> bool {
        self.to.lock().unwrap().as_ref().is_some_and(|t| t.send(m).is_ok())
    }

    /// Opens the effect's own window.
    pub fn show(&self, title: &str) -> bool {
        #[cfg(windows)]
        {
            #[link(name = "user32")]
            extern "system" {
                fn AllowSetForegroundWindow(pid: u32) -> i32;
            }
            // SAFETY: plain call; lets the new window come to the front.
            unsafe { AllowSetForegroundWindow(self.pid.load(Ordering::Relaxed)) };
        }
        self.send(pack(b'W', title.as_bytes()))
    }

    pub fn set_param(&self, id: u32, value: f64) {
        let mut b = id.to_le_bytes().to_vec();
        b.extend(value.to_le_bytes());
        self.send(pack(b'P', &b));
        if let Some(p) = self.info.lock().unwrap().params.iter_mut().find(|p| p.id == id) {
            p.value = value;
        }
    }

    /// Lets the effect work on stereo samples. If it does not answer in time the sound stays as it is.
    pub fn run(&self, b: &mut [f32]) {
        let back = self.back.lock().unwrap();
        let Some(back) = back.as_ref() else { return };
        let mut l = self.line.lock().unwrap();
        if let Some(since) = l.late {
            // it missed its time: no more waiting until it has caught up
            while back.try_recv().is_ok() {
                l.got += 1;
            }
            if l.got < l.sent {
                if since.elapsed() > Duration::from_secs(4) {
                    self.kill.store(true, Ordering::Relaxed);
                }
                return;
            }
            l.late = None;
        }
        for part in b.chunks_mut(MAX_BLOCK * 2) {
            let mut m = Vec::with_capacity(part.len() * 4 + 4);
            m.extend(l.sent.to_le_bytes());
            m.extend(part.iter().flat_map(|v| v.to_le_bytes()));
            if !self.send(pack(b'A', &m)) {
                return;
            }
            l.sent += 1;
            match back.recv_timeout(Duration::from_millis(30)) {
                Ok(r) => {
                    l.got += 1;
                    if r.len() == part.len() * 4 + 4 {
                        for (v, n) in part.iter_mut().zip(floats(&r[4..])) {
                            *v = if n.is_finite() { n.clamp(-8.0, 8.0) } else { 0.0 };
                        }
                    }
                }
                Err(_) => {
                    l.late = Some(Instant::now());
                    return;
                }
            }
        }
    }
}

fn start(cfg: &VstCfg) -> Arc<Host> {
    let h = Arc::new(Host {
        info: Default::default(),
        state: Mutex::new((0, cfg.state.clone())),
        seen: AtomicU32::new(0),
        to: Default::default(),
        back: Default::default(),
        pid: Default::default(),
        line: Default::default(),
        kill: Default::default(),
        end: Default::default(),
    });
    let (me, file, class) = (Arc::downgrade(&h), cfg.file.clone(), cfg.class.clone());
    std::thread::spawn(move || {
        let mut quick = 0;
        loop {
            let t = Instant::now();
            let Some(h) = me.upgrade() else { return };
            let e = serve(&h, &file, &class);
            *h.to.lock().unwrap() = None;
            *h.back.lock().unwrap() = None;
            if h.end.load(Ordering::Relaxed) {
                return;
            }
            quick = if t.elapsed() < Duration::from_secs(20) { quick + 1 } else { 1 };
            let mut i = h.info.lock().unwrap();
            i.ready = false;
            match e {
                // it said itself why it cannot work: trying again would not help
                Err((e, true)) => {
                    i.error = e;
                    return;
                }
                Err((e, false)) if quick >= 3 => {
                    i.error = format!("{e} Mehrfach hintereinander – der Effekt bleibt aus. Entfernen und neu hinzufügen startet ihn wieder.");
                    return;
                }
                Err((e, false)) => i.error = format!("{e} Er wird neu gestartet, der Ton läuft solange ohne ihn weiter."),
                Ok(()) => {}
            }
            drop(i);
            drop(h);
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    h
}

/// Runs the helper until it ends. The error says why, and whether it is final.
fn serve(h: &Arc<Host>, file: &str, class: &str) -> Result<(), (String, bool)> {
    use std::process::Stdio;
    let gone = || ("Der Effekt ist abgestürzt.".to_string(), false);
    let mut child = crate::tie::own_exe(&["--vst", file, class])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| (format!("Der Hilfsprozess für Effekte startet nicht: {e}"), true))?;
    crate::tie::tie(&child);
    h.pid.store(child.id(), Ordering::Relaxed);
    h.kill.store(false, Ordering::Relaxed);
    let (Some(mut inp), Some(mut out)) = (child.stdin.take(), child.stdout.take()) else { return Err(gone()) };
    // ends the helper when it is no longer needed or hangs
    let over = Arc::new(AtomicBool::new(false));
    let hung = Arc::new(AtomicBool::new(false));
    let watch = {
        let (h, over, hung) = (h.clone(), over.clone(), hung.clone());
        std::thread::spawn(move || {
            while !over.load(Ordering::Relaxed) && !h.end.load(Ordering::Relaxed) {
                if h.kill.load(Ordering::Relaxed) {
                    hung.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        })
    };
    let (tx, rx) = channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Ok(m) = rx.recv() {
            if inp.write_all(&m).and_then(|_| inp.flush()).is_err() {
                break;
            }
        }
    });
    let mut talk = || -> Result<(), (String, bool)> {
        let state = h.state.lock().unwrap().1.clone();
        let _ = tx.send(pack(b'S', &crate::browser::unbase64(&state)));
        // drivers and licence checks may write something of their own first
        let (kind, first) = skip_to_start(&mut out).ok_or_else(gone)?;
        if kind == b'E' {
            return Err((String::from_utf8_lossy(&first).into(), true));
        }
        let v: serde_json::Value = serde_json::from_slice(&first).map_err(|_| gone())?;
        let (atx, arx) = channel();
        *h.line.lock().unwrap() = Line::default();
        *h.back.lock().unwrap() = Some(arx);
        *h.to.lock().unwrap() = Some(tx.clone());
        *h.info.lock().unwrap() = Info {
            ready: true,
            error: String::new(),
            view: v["view"] == true,
            latency: v["latency"].as_u64().unwrap_or(0) as u32,
            params: serde_json::from_value(v["params"].clone()).unwrap_or_default(),
        };
        while let Some((kind, b)) = unpack(&mut out) {
            match kind {
                b'A' => {
                    if atx.send(b).is_err() {
                        break;
                    }
                }
                b'S' => {
                    let mut s = h.state.lock().unwrap();
                    let new: Arc<str> = crate::browser::base64(&b).into();
                    if s.1 != new {
                        *s = (s.0 + 1, new);
                    }
                }
                b'L' => {
                    if let Ok(p) = serde_json::from_slice(&b) {
                        h.info.lock().unwrap().params = p;
                    }
                }
                _ => {}
            }
        }
        Err(gone())
    };
    let r = talk();
    over.store(true, Ordering::Relaxed);
    let _ = watch.join();
    if hung.load(Ordering::Relaxed) {
        return Err(("Der Effekt hat nicht mehr geantwortet.".into(), false));
    }
    r
}

/// The helper marks its first message, whatever the effect printed before.
const START: &[u8] = b"\x01TakeDeck-VST\x02";

fn skip_to_start(r: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut last = Vec::new();
    let mut b = [0u8];
    while !last.ends_with(START) {
        r.read_exact(&mut b).ok()?;
        last.push(b[0]);
        if last.len() > 4096 {
            last.drain(..4000);
        }
    }
    unpack(r)
}

fn hosts() -> &'static Mutex<HashMap<u64, Arc<Host>>> {
    static H: OnceLock<Mutex<HashMap<u64, Arc<Host>>>> = OnceLock::new();
    H.get_or_init(Default::default)
}

pub fn get(uid: u64) -> Option<Arc<Host>> {
    hosts().lock().unwrap().get(&uid).cloned()
}

pub fn new_uid() -> u64 {
    static N: AtomicU32 = AtomicU32::new(1);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
    (t << 10 | (N.fetch_add(1, Ordering::Relaxed) as u64 & 1023)) & ((1 << 53) - 1)
}

/// Starts and ends effects so that exactly those in `cfgs` run, and takes over their settings.
pub fn sync<'a>(cfgs: impl Iterator<Item = &'a mut VstCfg>) {
    let mut all = hosts().lock().unwrap();
    let mut used = Vec::new();
    for c in cfgs {
        if c.uid == 0 || used.contains(&c.uid) {
            c.uid = new_uid(); // copied source: gets an effect of its own
        }
        used.push(c.uid);
        let mut h = all.entry(c.uid).or_insert_with(|| start(c)).clone();
        let other = {
            let s = h.state.lock().unwrap();
            h.seen.load(Ordering::Relaxed) == s.0 && c.state != s.1
        };
        if other {
            // another project was opened: same effect, other settings
            h.end.store(true, Ordering::Relaxed);
            h = start(c);
            all.insert(c.uid, h.clone());
        }
        let s = h.state.lock().unwrap();
        if h.seen.swap(s.0, Ordering::Relaxed) != s.0 {
            c.state = s.1.clone();
        }
    }
    all.retain(|uid, h| {
        let keep = used.contains(uid);
        if !keep {
            h.end.store(true, Ordering::Relaxed);
        }
        keep
    });
}

/// Where Windows programs put their VST3 effects.
pub fn folders() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for (var, sub) in [("CommonProgramFiles", "VST3"), ("LOCALAPPDATA", "Programs\\Common\\VST3")] {
        if let Some(p) = std::env::var_os(var) {
            v.push(PathBuf::from(p).join(sub));
        }
    }
    v
}

/// All effect files in the usual folders: (name, path).
pub fn find() -> Vec<(String, String)> {
    fn walk(d: &Path, depth: usize, out: &mut Vec<(String, String)>) {
        let Ok(l) = std::fs::read_dir(d) else { return };
        for e in l.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vst3")) {
                out.push((p.file_stem().unwrap_or_default().to_string_lossy().into(), p.to_string_lossy().into()));
            } else if depth > 0 && p.is_dir() {
                walk(&p, depth - 1, out);
            }
        }
    }
    let mut out = Vec::new();
    for f in folders() {
        walk(&f, 3, &mut out);
    }
    out.sort_by_key(|e| e.0.to_lowercase());
    out
}

/// The effects inside a file: (class, name). Takes a moment, so call it in the background.
pub fn classes(file: &str) -> Result<Vec<(String, String)>, String> {
    use std::process::Stdio;
    let mut c = crate::tie::own_exe(&["--vst-list", file]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    crate::tie::tie(&c);
    let mut out = c.stdout.take().ok_or("keine Verbindung")?;
    let (tx, rx) = channel();
    std::thread::spawn(move || tx.send(skip_to_start(&mut out)));
    let r = rx.recv_timeout(Duration::from_secs(60));
    let _ = c.kill();
    let _ = c.wait();
    match r {
        Ok(Some((b'E', e))) => Err(String::from_utf8_lossy(&e).into()),
        Ok(Some((_, l))) => serde_json::from_slice::<Vec<(String, String)>>(&l).map_err(|e| e.to_string()).and_then(|l| if l.is_empty() { Err("In dieser Datei steckt kein Toneffekt (vielleicht ein Instrument).".into()) } else { Ok(l) }),
        Ok(None) => Err("Der Effekt ist beim Öffnen abgestürzt.".into()),
        Err(_) => Err("Der Effekt antwortet nicht.".into()),
    }
}

/// The helper program.
#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn host(_: &str, _: Option<&str>) {
    let mut o = std::io::stdout();
    let _ = o.write_all(START).and_then(|_| o.write_all(&pack(b'E', "VST3-Effekte gibt es bisher nur unter Windows.".as_bytes()))).and_then(|_| o.flush());
}
#[cfg(all(windows, target_arch = "x86_64"))]
pub use win::host;

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::ffi::{c_char, c_void, CStr};
    use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface, Steinberg::Vst::*, Steinberg::*};

    type P = *mut c_void;

    fn text(b: &[c_char]) -> String {
        let v: Vec<u8> = b.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
        String::from_utf8_lossy(&v).trim().to_string()
    }
    fn text16(b: &[TChar]) -> String {
        let v: Vec<u16> = b.iter().take_while(|c| **c != 0).map(|c| *c as u16).collect();
        String::from_utf16_lossy(&v).trim().to_string()
    }
    fn hex(id: &TUID) -> String {
        id.iter().map(|b| format!("{:02X}", *b as u8)).collect()
    }

    // ------------------------------------------------------------ what a host offers to effects

    enum Val {
        Int(i64),
        Float(f64),
        Text(Vec<TChar>),
        Bin(Vec<u8>),
    }
    #[derive(Default)]
    struct Attrs(RefCell<HashMap<Vec<u8>, Val>>);
    impl Class for Attrs {
        type Interfaces = (IAttributeList,);
    }
    unsafe fn key(id: *const c_char) -> Vec<u8> {
        if id.is_null() { vec![] } else { CStr::from_ptr(id).to_bytes().to_vec() }
    }
    impl IAttributeListTrait for Attrs {
        unsafe fn setInt(&self, id: *const c_char, v: i64) -> tresult {
            self.0.borrow_mut().insert(key(id), Val::Int(v));
            kResultOk
        }
        unsafe fn getInt(&self, id: *const c_char, v: *mut i64) -> tresult {
            if let Some(Val::Int(x)) = self.0.borrow().get(&key(id)) {
                *v = *x;
                return kResultOk;
            }
            kResultFalse
        }
        unsafe fn setFloat(&self, id: *const c_char, v: f64) -> tresult {
            self.0.borrow_mut().insert(key(id), Val::Float(v));
            kResultOk
        }
        unsafe fn getFloat(&self, id: *const c_char, v: *mut f64) -> tresult {
            if let Some(Val::Float(x)) = self.0.borrow().get(&key(id)) {
                *v = *x;
                return kResultOk;
            }
            kResultFalse
        }
        unsafe fn setString(&self, id: *const c_char, s: *const TChar) -> tresult {
            let mut n = 0;
            while !s.is_null() && *s.add(n) != 0 {
                n += 1;
            }
            let mut t = if n > 0 { std::slice::from_raw_parts(s, n).to_vec() } else { vec![] };
            t.push(0);
            self.0.borrow_mut().insert(key(id), Val::Text(t));
            kResultOk
        }
        unsafe fn getString(&self, id: *const c_char, s: *mut TChar, bytes: u32) -> tresult {
            if let Some(Val::Text(t)) = self.0.borrow().get(&key(id)) {
                let n = t.len().min(bytes as usize / 2);
                if n > 0 {
                    std::ptr::copy_nonoverlapping(t.as_ptr(), s, n);
                    *s.add(n - 1) = 0;
                }
                return kResultOk;
            }
            kResultFalse
        }
        unsafe fn setBinary(&self, id: *const c_char, d: *const c_void, n: u32) -> tresult {
            let b = if d.is_null() || n == 0 { vec![] } else { std::slice::from_raw_parts(d as *const u8, n as usize).to_vec() };
            self.0.borrow_mut().insert(key(id), Val::Bin(b));
            kResultOk
        }
        unsafe fn getBinary(&self, id: *const c_char, d: *mut *const c_void, n: *mut u32) -> tresult {
            if let Some(Val::Bin(b)) = self.0.borrow().get(&key(id)) {
                *d = b.as_ptr() as *const c_void;
                *n = b.len() as u32;
                return kResultOk;
            }
            kResultFalse
        }
    }

    struct Msg {
        id: RefCell<std::ffi::CString>,
        attrs: ComPtr<IAttributeList>,
    }
    impl Class for Msg {
        type Interfaces = (IMessage,);
    }
    impl IMessageTrait for Msg {
        unsafe fn getMessageID(&self) -> FIDString {
            self.id.borrow().as_ptr()
        }
        unsafe fn setMessageID(&self, id: FIDString) {
            *self.id.borrow_mut() = std::ffi::CString::new(key(id)).unwrap_or_default();
        }
        unsafe fn getAttributes(&self) -> *mut IAttributeList {
            self.attrs.as_ptr()
        }
    }

    struct App;
    impl Class for App {
        type Interfaces = (IHostApplication,);
    }
    impl IHostApplicationTrait for App {
        unsafe fn getName(&self, name: *mut String128) -> tresult {
            for (d, s) in (*name).iter_mut().zip("TakeDeck\0".encode_utf16()) {
                *d = s as TChar;
            }
            kResultOk
        }
        unsafe fn createInstance(&self, cid: *mut TUID, iid: *mut TUID, obj: *mut P) -> tresult {
            let id = if cid.is_null() { *iid } else { *cid };
            *obj = std::ptr::null_mut();
            let list = ComWrapper::new(Attrs::default()).to_com_ptr::<IAttributeList>();
            let Some(attrs) = list else { return kResultFalse };
            if id == IMessage_iid {
                if let Some(m) = ComWrapper::new(Msg { id: Default::default(), attrs }).to_com_ptr::<IMessage>() {
                    *obj = m.into_raw() as P;
                    return kResultOk;
                }
            } else if id == IAttributeList_iid {
                *obj = attrs.into_raw() as P;
                return kResultOk;
            }
            kNoInterface
        }
    }

    /// Memory the effect writes its settings to and reads them from.
    #[derive(Default)]
    struct Mem {
        data: RefCell<Vec<u8>>,
        pos: Cell<usize>,
    }
    impl Class for Mem {
        type Interfaces = (IBStream,);
    }
    impl IBStreamTrait for Mem {
        unsafe fn read(&self, to: P, n: i32, got: *mut i32) -> tresult {
            let d = self.data.borrow();
            let k = (n.max(0) as usize).min(d.len().saturating_sub(self.pos.get()));
            if k > 0 {
                std::ptr::copy_nonoverlapping(d.as_ptr().add(self.pos.get()), to as *mut u8, k);
            }
            self.pos.set(self.pos.get() + k);
            if !got.is_null() {
                *got = k as i32;
            }
            kResultOk
        }
        unsafe fn write(&self, from: P, n: i32, done: *mut i32) -> tresult {
            let n = n.max(0) as usize;
            let mut d = self.data.borrow_mut();
            let end = self.pos.get() + n;
            if d.len() < end {
                d.resize(end, 0);
            }
            if n > 0 {
                std::ptr::copy_nonoverlapping(from as *const u8, d.as_mut_ptr().add(self.pos.get()), n);
            }
            self.pos.set(end);
            if !done.is_null() {
                *done = n as i32;
            }
            kResultOk
        }
        unsafe fn seek(&self, pos: i64, mode: i32, at: *mut i64) -> tresult {
            let base = match mode {
                1 => self.pos.get() as i64,
                2 => self.data.borrow().len() as i64,
                _ => 0,
            };
            self.pos.set((base + pos).clamp(0, 1 << 28) as usize);
            if !at.is_null() {
                *at = self.pos.get() as i64;
            }
            kResultOk
        }
        unsafe fn tell(&self, at: *mut i64) -> tresult {
            *at = self.pos.get() as i64;
            kResultOk
        }
    }

    struct Queue {
        id: u32,
        points: RefCell<Vec<(i32, f64)>>,
    }
    impl Class for Queue {
        type Interfaces = (IParamValueQueue,);
    }
    impl IParamValueQueueTrait for Queue {
        unsafe fn getParameterId(&self) -> ParamID {
            self.id
        }
        unsafe fn getPointCount(&self) -> i32 {
            self.points.borrow().len() as i32
        }
        unsafe fn getPoint(&self, i: i32, at: *mut i32, v: *mut ParamValue) -> tresult {
            match self.points.borrow().get(i as usize) {
                Some(p) => {
                    (*at, *v) = *p;
                    kResultOk
                }
                None => kInvalidArgument,
            }
        }
        unsafe fn addPoint(&self, at: i32, v: ParamValue, i: *mut i32) -> tresult {
            let mut p = self.points.borrow_mut();
            p.push((at, v));
            if !i.is_null() {
                *i = p.len() as i32 - 1;
            }
            kResultOk
        }
    }
    #[derive(Default)]
    struct Changes(RefCell<Vec<ComPtr<IParamValueQueue>>>);
    impl Class for Changes {
        type Interfaces = (IParameterChanges,);
    }
    impl IParameterChangesTrait for Changes {
        unsafe fn getParameterCount(&self) -> i32 {
            self.0.borrow().len() as i32
        }
        unsafe fn getParameterData(&self, i: i32) -> *mut IParamValueQueue {
            self.0.borrow().get(i as usize).map_or(std::ptr::null_mut(), |q| q.as_ptr())
        }
        unsafe fn addParameterData(&self, id: *const ParamID, i: *mut i32) -> *mut IParamValueQueue {
            let mut l = self.0.borrow_mut();
            let k = match l.iter().position(|q| q.getParameterId() == *id) {
                Some(k) => k,
                None => {
                    let Some(q) = ComWrapper::new(Queue { id: *id, points: Default::default() }).to_com_ptr() else { return std::ptr::null_mut() };
                    l.push(q);
                    l.len() - 1
                }
            };
            if !i.is_null() {
                *i = k as i32;
            }
            l[k].as_ptr()
        }
    }

    /// Changes on their way from the window to the sound and back.
    #[derive(Default)]
    struct Shared {
        to_sound: Mutex<Vec<(u32, f64)>>,
        to_window: Mutex<Vec<(u32, f64)>>,
        changed: AtomicBool,
        relist: AtomicBool,
    }
    struct Handler(Arc<Shared>);
    impl Class for Handler {
        type Interfaces = (IComponentHandler,);
    }
    impl IComponentHandlerTrait for Handler {
        unsafe fn beginEdit(&self, _: ParamID) -> tresult {
            kResultOk
        }
        unsafe fn performEdit(&self, id: ParamID, v: ParamValue) -> tresult {
            self.0.to_sound.lock().unwrap().push((id, v));
            self.0.changed.store(true, Ordering::Relaxed);
            kResultOk
        }
        unsafe fn endEdit(&self, _: ParamID) -> tresult {
            self.0.changed.store(true, Ordering::Relaxed);
            kResultOk
        }
        unsafe fn restartComponent(&self, _: i32) -> tresult {
            self.0.changed.store(true, Ordering::Relaxed);
            self.0.relist.store(true, Ordering::Relaxed);
            kResultOk
        }
    }

    // ------------------------------------------------------------ loading

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: P, flags: u32) -> P;
        fn GetProcAddress(m: P, name: *const c_char) -> P;
        fn GetLastError() -> u32;
        fn GetModuleHandleW(name: *const u16) -> P;
        fn SetErrorMode(m: u32) -> u32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn OleInitialize(r: P) -> i32;
    }

    unsafe fn factory(file: &str) -> Result<ComPtr<IPluginFactory>, String> {
        #[cfg(test)]
        if file.starts_with("Testeffekt") {
            return Ok(super::tests::factory(file));
        }
        let mut p = PathBuf::from(file);
        if p.is_dir() {
            // an effect as a folder: the program for this computer lies inside
            let d = p.join("Contents\\x86_64-win");
            let inner = std::fs::read_dir(&d).ok().and_then(|l| l.flatten().map(|e| e.path()).find(|e| e.extension().is_some_and(|x| x.eq_ignore_ascii_case("vst3"))));
            p = inner.ok_or("Dieser Effekt enthält keine Fassung für 64-Bit-Windows.")?;
        }
        if !p.exists() {
            return Err(format!("Die Effekt-Datei fehlt: {file}. Den Effekt neu installieren oder entfernen."));
        }
        // only a full path is looked up in one place
        p = std::path::absolute(&p).unwrap_or(p);
        let m = LoadLibraryExW(crate::asio::win::wide(&p.to_string_lossy()).as_ptr(), std::ptr::null_mut(), 8);
        if m.is_null() {
            return Err(match GetLastError() {
                193 => "Der Effekt ist nicht für 64-Bit-Windows gebaut.".to_string(),
                126 => "Dem Effekt fehlt ein Zusatzpaket. Neu installieren hilft meist.".to_string(),
                e => format!("Der Effekt lässt sich nicht laden (Windows-Fehler {e})."),
            });
        }
        let init = GetProcAddress(m, c"InitDll".as_ptr());
        if !init.is_null() {
            let init: unsafe extern "system" fn() -> bool = std::mem::transmute(init);
            if !init() {
                return Err("Der Effekt verweigert den Start.".into());
            }
        }
        let get = GetProcAddress(m, c"GetPluginFactory".as_ptr());
        if get.is_null() {
            return Err("Das ist kein VST3-Effekt.".into());
        }
        let get: unsafe extern "system" fn() -> *mut IPluginFactory = std::mem::transmute(get);
        ComPtr::from_raw(get()).ok_or_else(|| "Der Effekt ist leer.".into())
    }

    unsafe fn list(f: &ComPtr<IPluginFactory>) -> Vec<(TUID, String)> {
        let f2 = f.cast::<IPluginFactory2>();
        let mut out = Vec::new();
        for i in 0..f.countClasses() {
            let mut c: PClassInfo = std::mem::zeroed();
            if f.getClassInfo(i, &mut c) != kResultOk || text(&c.category) != "Audio Module Class" {
                continue;
            }
            if let Some(f2) = &f2 {
                let mut c2: PClassInfo2 = std::mem::zeroed();
                if f2.getClassInfo2(i, &mut c2) == kResultOk {
                    let s = text(&c2.subCategories);
                    if s.contains("Instrument") && !s.contains("Fx") {
                        continue;
                    }
                }
            }
            out.push((c.cid, text(&c.name)));
        }
        out
    }

    unsafe fn create<I: Interface>(f: &ComPtr<IPluginFactory>, id: &TUID) -> Option<ComPtr<I>> {
        let mut o: P = std::ptr::null_mut();
        f.createInstance(id.as_ptr(), I::IID.as_ptr() as FIDString, &mut o);
        ComPtr::from_raw(o as *mut I)
    }

    type Out = Arc<Mutex<std::fs::File>>;

    fn say(o: &Out, kind: u8, b: &[u8]) -> bool {
        let mut o = o.lock().unwrap();
        o.write_all(&pack(kind, b)).and_then(|_| o.flush()).is_ok()
    }

    /// The channel to TakeDeck; whatever the effect prints from now on goes nowhere.
    fn own_channel() -> Out {
        use std::os::windows::io::{AsHandle, FromRawHandle, IntoRawHandle};
        #[link(name = "kernel32")]
        extern "system" {
            fn SetStdHandle(which: u32, h: P) -> i32;
        }
        let h = std::io::stdout().as_handle().try_clone_to_owned().map(|h| h.into_raw_handle()).unwrap_or(std::ptr::null_mut());
        // SAFETY: the copied handle belongs to the new file alone.
        unsafe {
            SetStdHandle(0xFFFF_FFF5, std::ptr::null_mut());
            Arc::new(Mutex::new(std::fs::File::from_raw_handle(h)))
        }
    }

    pub fn host(file: &str, class: Option<&str>) {
        let out = own_channel();
        let _ = out.lock().unwrap().write_all(START);
        // SAFETY: the effect is foreign code; whatever it does stays in this helper program.
        let r = unsafe {
            SetErrorMode(0x8003); // no Windows boxes about crashes
            OleInitialize(std::ptr::null_mut());
            match class {
                None => factory(file).map(|f| {
                    let l: Vec<(String, String)> = list(&f).iter().map(|(id, n)| (hex(id), n.clone())).collect();
                    say(&out, b'J', serde_json::to_string(&l).unwrap_or_default().as_bytes());
                }),
                Some(c) => run(file, c, &out),
            }
        };
        if let Err(e) = r {
            say(&out, b'E', e.as_bytes());
        }
        // effects are not unloaded one by one: Windows clears up, and nothing can hang here
        std::process::exit(0);
    }

    /// Pointer that may go to the sound thread (VST3 allows processing there).
    struct Sendable<T>(T);
    // SAFETY: the processor is used by the sound thread alone after the start.
    unsafe impl<T> Send for Sendable<T> {}

    struct Effect {
        comp: ComPtr<IComponent>,
        ctrl: Option<ComPtr<IEditController>>,
        out: Out,
        last: Vec<u8>,
    }

    impl Effect {
        unsafe fn state(&self) -> Vec<u8> {
            let read = |f: &dyn Fn(*mut IBStream) -> tresult| {
                let m = ComWrapper::new(Mem::default());
                match m.to_com_ptr::<IBStream>() {
                    Some(p) if f(p.as_ptr()) == kResultOk => m.data.borrow().clone(),
                    _ => vec![],
                }
            };
            let a = read(&|s| self.comp.getState(s));
            let b = self.ctrl.as_ref().map_or(vec![], |c| read(&|s| c.getState(s)));
            let mut v = (a.len() as u32).to_le_bytes().to_vec();
            v.extend(a);
            v.extend(b);
            v
        }
        unsafe fn restore(&self, v: &[u8]) {
            if v.len() < 4 {
                return;
            }
            let n = (u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize).min(v.len() - 4);
            let give = |b: &[u8], f: &dyn Fn(*mut IBStream)| {
                let m = ComWrapper::new(Mem { data: RefCell::new(b.to_vec()), pos: Cell::new(0) });
                if let (Some(p), false) = (m.to_com_ptr::<IBStream>(), b.is_empty()) {
                    f(p.as_ptr());
                }
            };
            let (a, b) = v[4..].split_at(n);
            give(a, &|s| {
                self.comp.setState(s);
            });
            if let Some(c) = &self.ctrl {
                give(a, &|s| {
                    c.setComponentState(s);
                });
                give(b, &|s| {
                    c.setState(s);
                });
            }
        }
        unsafe fn params(&self) -> Vec<Param> {
            let mut out = Vec::new();
            let Some(c) = &self.ctrl else { return out };
            for i in 0..c.getParameterCount() {
                let mut p: ParameterInfo = std::mem::zeroed();
                // read-only (2) and hidden (16) ones are nothing to turn; bypass (65536) is our switch
                if c.getParameterInfo(i, &mut p) != kResultOk || p.flags & (2 | 16 | 65_536) != 0 {
                    continue;
                }
                let value = c.getParamNormalized(p.id);
                let mut s: String128 = std::mem::zeroed();
                c.getParamStringByValue(p.id, value, &mut s);
                out.push(Param { id: p.id, name: text16(&p.title), value, text: format!("{} {}", text16(&s), text16(&p.units)).trim().to_string() });
                if out.len() >= 60 {
                    break;
                }
            }
            out
        }
        /// Tells TakeDeck about changed settings.
        unsafe fn report(&mut self) {
            let s = self.state();
            if s != self.last {
                say(&self.out, b'S', &s);
                self.last = s;
            }
        }
    }

    unsafe fn run(file: &str, class: &str, out: &Out) -> Result<(), String> {
        let f = factory(file)?;
        let all = list(&f);
        let (id, name) = all.iter().find(|c| hex(&c.0) == class).or(all.first()).ok_or("In dieser Datei steckt kein Toneffekt.")?.clone();
        let app = ComWrapper::new(App).to_com_ptr::<IHostApplication>().ok_or("intern")?;
        let ctx = app.as_ptr() as *mut FUnknown;
        let comp: ComPtr<IComponent> = create(&f, &id).ok_or("Der Effekt lässt sich nicht starten (fehlt eine Lizenz?).")?;
        if comp.initialize(ctx) != kResultOk {
            return Err("Der Effekt verweigert den Start (fehlt eine Lizenz?).".into());
        }
        let ctrl = comp.cast::<IEditController>().or_else(|| {
            let mut cid: TUID = std::mem::zeroed();
            if comp.getControllerClassId(&mut cid) != kResultOk {
                return None;
            }
            let c: ComPtr<IEditController> = create(&f, &cid)?;
            c.initialize(ctx);
            if let (Some(a), Some(b)) = (comp.cast::<IConnectionPoint>(), c.cast::<IConnectionPoint>()) {
                a.connect(b.as_ptr());
                b.connect(a.as_ptr());
            }
            Some(c)
        });
        let shared = Arc::new(Shared::default());
        let handler = ComWrapper::new(Handler(shared.clone())).to_com_ptr::<IComponentHandler>().ok_or("intern")?;
        if let Some(c) = &ctrl {
            c.setComponentHandler(handler.as_ptr());
        }
        let mut fx = Effect { comp, ctrl, out: out.clone(), last: vec![] };
        let mut input = std::io::stdin();
        if let Some((b'S', s)) = unpack(&mut input) {
            fx.restore(&s);
        }
        let sound = Sound::new(&fx.comp, shared.clone())?;
        let latency = sound.0.proc.getLatencySamples();
        // the window can be made and thrown away again to see whether there is one
        let view = fx.ctrl.as_ref().and_then(|c| ComPtr::from_raw(c.createView(ViewType::kEditor))).is_some_and(|v| v.isPlatformTypeSupported(kPlatformTypeHWND) == kResultTrue);
        fx.last = fx.state();
        let j = serde_json::json!({ "name": name, "view": view, "latency": latency, "params": fx.params() });
        say(out, b'J', j.to_string().as_bytes());

        let (tx, rx) = channel::<(u8, Vec<u8>)>();
        let o = out.clone();
        std::thread::spawn(move || {
            let sound = sound;
            let Sendable(mut sound) = sound;
            crate::tie::urgent();
            while let Some((kind, b)) = unpack(&mut input) {
                if kind == b'A' && b.len() >= 4 {
                    let mut v: Vec<f32> = floats(&b[4..]).collect();
                    sound.work(&mut v);
                    let mut r = b[..4].to_vec();
                    r.extend(v.iter().flat_map(|v| v.to_le_bytes()));
                    if !say(&o, b'A', &r) {
                        break;
                    }
                } else if tx.send((kind, b)).is_err() {
                    break;
                }
            }
            std::process::exit(0); // TakeDeck is gone or no longer needs the effect
        });

        let (mut quiet, mut looked) = (Instant::now(), Instant::now());
        let (mut pending, mut open) = (false, false);
        loop {
            window::pump(12);
            for (kind, b) in rx.try_iter() {
                match kind {
                    b'W' => {
                        if let Some(c) = &fx.ctrl {
                            window::show(c, &String::from_utf8_lossy(&b));
                        }
                    }
                    b'P' if b.len() == 12 => {
                        let id = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                        let v = f64::from_le_bytes([b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11]]);
                        if let Some(c) = &fx.ctrl {
                            c.setParamNormalized(id, v);
                        }
                        shared.to_sound.lock().unwrap().push((id, v));
                        shared.changed.store(true, Ordering::Relaxed);
                        shared.relist.store(true, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
            let news = std::mem::take(&mut *shared.to_window.lock().unwrap());
            if let Some(c) = &fx.ctrl {
                for (id, v) in news {
                    c.setParamNormalized(id, v);
                }
            }
            if shared.relist.swap(false, Ordering::Relaxed) {
                say(out, b'L', serde_json::to_string(&fx.params()).unwrap_or_default().as_bytes());
            }
            // settings are handed over once nobody has turned anything for a moment, now and then
            // while the window is open, and when it closes
            if shared.changed.swap(false, Ordering::Relaxed) {
                pending = true;
                quiet = Instant::now();
            }
            let was = open;
            open = window::is_open();
            if pending && quiet.elapsed() > Duration::from_millis(400) || was && !open || open && looked.elapsed() > Duration::from_secs(3) {
                pending = false;
                looked = Instant::now();
                fx.report();
            }
        }
    }

    // ------------------------------------------------------------ sound

    struct Sound {
        proc: ComPtr<IAudioProcessor>,
        /// Channels per bus, inputs and outputs.
        ins: Vec<usize>,
        outs: Vec<usize>,
        shared: Arc<Shared>,
        bufs: [Vec<Vec<f32>>; 2],
        ctx: ProcessContext,
    }

    impl Sound {
        unsafe fn new(comp: &ComPtr<IComponent>, shared: Arc<Shared>) -> Result<Sendable<Sound>, String> {
            let proc = comp.cast::<IAudioProcessor>().ok_or("Der Effekt verarbeitet keinen Ton.")?;
            let (audio, inp, outp) = (MediaTypes_::kAudio as MediaType, BusDirections_::kInput as BusDirection, BusDirections_::kOutput as BusDirection);
            let (ni, no) = (comp.getBusCount(audio, inp), comp.getBusCount(audio, outp));
            if ni < 1 || no < 1 {
                return Err("Der Effekt hat keinen Tonein- oder -ausgang.".into());
            }
            // stereo in and out if it can; side inputs stay as they are
            let arr = |dir: BusDirection, n: i32| -> Vec<SpeakerArrangement> {
                (0..n)
                    .map(|i| {
                        let mut a: SpeakerArrangement = SpeakerArr::kStereo;
                        if i > 0 {
                            proc.getBusArrangement(dir, i, &mut a);
                        }
                        a
                    })
                    .collect()
            };
            let (mut a, mut b) = (arr(inp, ni), arr(outp, no));
            if proc.setBusArrangements(a.as_mut_ptr(), ni, b.as_mut_ptr(), no) != kResultTrue {
                (a[0], b[0]) = (SpeakerArr::kMono, SpeakerArr::kMono);
                proc.setBusArrangements(a.as_mut_ptr(), ni, b.as_mut_ptr(), no);
            }
            let count = |dir: BusDirection, n: i32| -> Vec<usize> {
                (0..n)
                    .map(|i| {
                        let mut x: BusInfo = std::mem::zeroed();
                        comp.getBusInfo(audio, dir, i, &mut x);
                        x.channelCount.clamp(0, 64) as usize
                    })
                    .collect()
            };
            let (ins, outs) = (count(inp, ni), count(outp, no));
            if ins[0] == 0 || outs[0] == 0 {
                return Err("Der Effekt hat keinen Tonein- oder -ausgang.".into());
            }
            let mut s = ProcessSetup {
                processMode: ProcessModes_::kRealtime as i32,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
                maxSamplesPerBlock: MAX_BLOCK as i32,
                sampleRate: crate::audio::RATE as f64,
            };
            if proc.setupProcessing(&mut s) != kResultOk {
                return Err("Der Effekt kann nicht mit 48 kHz arbeiten.".into());
            }
            comp.activateBus(audio, inp, 0, 1);
            comp.activateBus(audio, outp, 0, 1);
            if comp.setActive(1) != kResultOk {
                return Err("Der Effekt lässt sich nicht einschalten.".into());
            }
            proc.setProcessing(1);
            let make = |c: &[usize]| vec![vec![0f32; MAX_BLOCK]; c.iter().sum()];
            let mut ctx: ProcessContext = std::mem::zeroed();
            ctx.sampleRate = crate::audio::RATE as f64;
            ctx.tempo = 120.0;
            (ctx.timeSigNumerator, ctx.timeSigDenominator) = (4, 4);
            ctx.state = 2 | 1 << 10 | 1 << 13 | 1 << 17; // playing; tempo, measure and running time are valid
            Ok(Sendable(Sound { bufs: [make(&ins), make(&outs)], proc, ins, outs, shared, ctx }))
        }

        /// Works on one block of stereo samples.
        unsafe fn work(&mut self, v: &mut [f32]) {
            let n = (v.len() / 2).min(MAX_BLOCK);
            let mono = self.ins[0] == 1;
            for (i, f) in v.chunks_exact(2).take(n).enumerate() {
                if mono {
                    self.bufs[0][0][i] = (f[0] + f[1]) * 0.5;
                } else {
                    self.bufs[0][0][i] = f[0];
                    self.bufs[0][1][i] = f[1];
                }
            }
            for (k, b) in self.bufs[0].iter_mut().enumerate() {
                if k >= self.ins[0].min(2) {
                    b[..n].fill(0.0);
                }
            }
            let mut ptrs: Vec<Vec<*mut f32>> = self.bufs.iter_mut().map(|b| b.iter_mut().map(|c| c.as_mut_ptr()).collect()).collect();
            let buses = |ptrs: &mut Vec<*mut f32>, counts: &[usize]| -> Vec<AudioBusBuffers> {
                let mut at = 0;
                counts
                    .iter()
                    .map(|c| {
                        let mut b: AudioBusBuffers = std::mem::zeroed();
                        b.numChannels = *c as i32;
                        b.__field0.channelBuffers32 = ptrs.as_mut_ptr().add(at);
                        at += c;
                        b
                    })
                    .collect()
            };
            let mut ins = buses(&mut ptrs[0], &self.ins);
            let mut outs = buses(&mut ptrs[1], &self.outs);
            let inc = ComWrapper::new(Changes::default());
            let outc = ComWrapper::new(Changes::default());
            for (id, val) in std::mem::take(&mut *self.shared.to_sound.lock().unwrap()) {
                if let Some(q) = ComRef::from_raw(inc.addParameterData(&id, std::ptr::null_mut())) {
                    // only the newest value of a block counts
                    let k = q.getPointCount().min(n as i32 - 1).max(0);
                    q.addPoint(k, val, std::ptr::null_mut());
                }
            }
            let (Some(ip), Some(op)) = (inc.to_com_ptr::<IParameterChanges>(), outc.to_com_ptr::<IParameterChanges>()) else { return };
            let mut d = ProcessData {
                processMode: ProcessModes_::kRealtime as i32,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
                numSamples: n as i32,
                numInputs: ins.len() as i32,
                numOutputs: outs.len() as i32,
                inputs: ins.as_mut_ptr(),
                outputs: outs.as_mut_ptr(),
                inputParameterChanges: ip.as_ptr(),
                outputParameterChanges: op.as_ptr(),
                inputEvents: std::ptr::null_mut(),
                outputEvents: std::ptr::null_mut(),
                processContext: &mut self.ctx,
            };
            let ok = self.proc.process(&mut d) == kResultOk;
            self.ctx.projectTimeSamples += n as i64;
            self.ctx.continousTimeSamples += n as i64;
            let mut to = self.shared.to_window.lock().unwrap();
            for q in outc.0.borrow().iter() {
                let (mut at, mut val) = (0, 0.0);
                if q.getPoint(q.getPointCount() - 1, &mut at, &mut val) == kResultOk {
                    to.push((q.getParameterId(), val));
                }
            }
            drop(to);
            if ok {
                let right = (self.outs[0] > 1) as usize;
                for (i, f) in v.chunks_exact_mut(2).take(n).enumerate() {
                    f[0] = self.bufs[1][0][i];
                    f[1] = self.bufs[1][right][i];
                }
            }
        }
    }

    // ------------------------------------------------------------ the effect's window

    mod window {
        use super::*;

        #[repr(C)]
        #[derive(Default, Clone, Copy)]
        struct R {
            l: i32,
            t: i32,
            r: i32,
            b: i32,
        }
        #[repr(C)]
        struct WndClass {
            style: u32,
            proc: unsafe extern "system" fn(P, u32, usize, isize) -> isize,
            extra: [i32; 2],
            inst: P,
            icon: P,
            cursor: P,
            back: P,
            menu: *const u16,
            name: *const u16,
        }
        #[link(name = "user32")]
        extern "system" {
            fn RegisterClassW(c: *const WndClass) -> u16;
            #[allow(clippy::too_many_arguments)]
            fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: P, menu: P, inst: P, param: P) -> P;
            fn DefWindowProcW(w: P, m: u32, a: usize, b: isize) -> isize;
            fn DestroyWindow(w: P) -> i32;
            fn ShowWindow(w: P, how: i32) -> i32;
            fn SetForegroundWindow(w: P) -> i32;
            fn SetWindowPos(w: P, after: P, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
            fn AdjustWindowRectEx(r: *mut R, style: u32, menu: i32, ex: u32) -> i32;
            fn GetClientRect(w: P, r: *mut R) -> i32;
            fn LoadCursorW(inst: P, name: *const u16) -> P;
            fn LoadIconW(inst: P, name: *const u16) -> P;
            fn PeekMessageW(m: *mut [u64; 6], w: P, a: u32, b: u32, remove: u32) -> i32;
            fn TranslateMessage(m: *const [u64; 6]) -> i32;
            fn DispatchMessageW(m: *const [u64; 6]) -> isize;
            fn MsgWaitForMultipleObjectsEx(n: u32, h: *const P, ms: u32, mask: u32, flags: u32) -> u32;
        }

        struct Open {
            hwnd: P,
            view: ComPtr<IPlugView>,
            style: u32,
            _frame: ComPtr<IPlugFrame>,
        }
        thread_local! {
            static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
        }

        pub fn is_open() -> bool {
            OPEN.with(|o| o.borrow().is_some())
        }

        struct Frame;
        impl Class for Frame {
            type Interfaces = (IPlugFrame,);
        }
        impl IPlugFrameTrait for Frame {
            unsafe fn resizeView(&self, view: *mut IPlugView, r: *mut ViewRect) -> tresult {
                let Some((w, style)) = OPEN.with(|o| o.borrow().as_ref().map(|o| (o.hwnd, o.style))) else { return kResultFalse };
                let (cx, cy) = ((*r).right - (*r).left, (*r).bottom - (*r).top);
                fit(w, style, cx, cy);
                if let Some(v) = ComRef::from_raw(view) {
                    v.onSize(r);
                }
                kResultOk
            }
        }

        unsafe fn fit(w: P, style: u32, cx: i32, cy: i32) {
            let mut r = R { l: 0, t: 0, r: cx, b: cy };
            AdjustWindowRectEx(&mut r, style, 0, 0);
            SetWindowPos(w, std::ptr::null_mut(), 0, 0, r.r - r.l, r.b - r.t, 0x16);
        }

        unsafe extern "system" fn proc(w: P, m: u32, a: usize, b: isize) -> isize {
            match m {
                5 => {
                    // new size: the view may ask back while it adapts, so nothing stays borrowed
                    let v = OPEN.with(|o| o.try_borrow().ok().and_then(|o| o.as_ref().map(|o| o.view.clone())));
                    if let Some(v) = v {
                        let mut r = R::default();
                        GetClientRect(w, &mut r);
                        if r.r > 0 && v.canResize() == kResultTrue {
                            v.onSize(&mut ViewRect { left: 0, top: 0, right: r.r, bottom: r.b });
                        }
                    }
                    0
                }
                0x10 => {
                    close();
                    0
                }
                _ => DefWindowProcW(w, m, a, b),
            }
        }

        unsafe fn close() {
            if let Some(o) = OPEN.with(|o| o.borrow_mut().take()) {
                o.view.setFrame(std::ptr::null_mut());
                o.view.removed();
                DestroyWindow(o.hwnd);
            }
        }

        pub unsafe fn show(c: &ComPtr<IEditController>, title: &str) {
            let have = OPEN.with(|o| o.borrow().as_ref().map(|o| o.hwnd));
            if let Some(w) = have {
                ShowWindow(w, 9);
                SetForegroundWindow(w);
                return;
            }
            let Some(view) = ComPtr::from_raw(c.createView(ViewType::kEditor)) else { return };
            let wide = crate::asio::win::wide;
            let (class, inst) = (wide("TakeDeckEffekt"), GetModuleHandleW(std::ptr::null()));
            let wc = WndClass {
                style: 0,
                proc,
                extra: [0; 2],
                inst,
                icon: LoadIconW(inst, 1 as *const u16),
                cursor: LoadCursorW(std::ptr::null_mut(), 32_512 as *const u16),
                back: 16 as P,
                menu: std::ptr::null(),
                name: class.as_ptr(),
            };
            RegisterClassW(&wc);
            let grow = view.canResize() == kResultTrue;
            let style = 0x00CA_0000 | if grow { 0x0005_0000 } else { 0 } | 0x0200_0000;
            let mut r = ViewRect { left: 0, top: 0, right: 0, bottom: 0 };
            view.getSize(&mut r);
            let (cx, cy) = ((r.right - r.left).max(120), (r.bottom - r.top).max(60));
            let hwnd = CreateWindowExW(0, class.as_ptr(), wide(title).as_ptr(), style, i32::MIN, 0, cx, cy, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null_mut());
            if hwnd.is_null() {
                return;
            }
            fit(hwnd, style, cx, cy);
            let Some(frame) = ComWrapper::new(Frame).to_com_ptr::<IPlugFrame>() else { return };
            view.setFrame(frame.as_ptr());
            OPEN.with(|o| *o.borrow_mut() = Some(Open { hwnd, view: view.clone(), style, _frame: frame }));
            if view.attached(hwnd, kPlatformTypeHWND) != kResultOk {
                close();
                return;
            }
            // some effects know their size only now
            if view.getSize(&mut r) == kResultOk && r.right > r.left && r.bottom > r.top {
                fit(hwnd, style, r.right - r.left, r.bottom - r.top);
            }
            ShowWindow(hwnd, 5);
            SetForegroundWindow(hwnd);
        }

        /// Handles what Windows has to say; waits up to `ms` for it.
        pub unsafe fn pump(ms: u32) {
            MsgWaitForMultipleObjectsEx(0, std::ptr::null(), ms, 0x4FF, 4);
            let mut m = [0u64; 6];
            while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, 1) != 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::ffi::{c_char, c_void};
    use vst3::{uid, Class, ComPtr, ComRef, ComWrapper, Steinberg::Vst::*, Steinberg::*};

    /// A small effect: sound times "Stärke" (one parameter, 0..1). Component and controller in one.
    struct Gain {
        name: String,
        gain: Mutex<f64>,
        blocks: AtomicU32,
        channels: AtomicU32,
        handler: Mutex<usize>,
    }
    const CID: TUID = uid(1, 2, 3, 4);
    impl Class for Gain {
        type Interfaces = (IComponent, IAudioProcessor, IEditController);
    }
    impl IPluginBaseTrait for Gain {
        unsafe fn initialize(&self, c: *mut FUnknown) -> tresult {
            // the host must be able to make messages (many effects need them to start)
            let app = ComRef::from_raw(c).unwrap().cast::<IHostApplication>().unwrap();
            let (mut a, mut b, mut o) = (IMessage_iid, IMessage_iid, std::ptr::null_mut());
            assert_eq!(app.createInstance(&mut a, &mut b, &mut o), kResultOk);
            let m = ComPtr::from_raw(o as *mut IMessage).unwrap();
            let l = ComRef::from_raw(m.getAttributes()).unwrap();
            l.setInt(c"x".as_ptr(), 7);
            let mut v = 0i64;
            assert_eq!((l.getInt(c"x".as_ptr(), &mut v), v), (kResultOk, 7));
            if self.name.contains("Lizenz") { kResultFalse } else { kResultOk }
        }
        unsafe fn terminate(&self) -> tresult {
            kResultOk
        }
    }
    impl IComponentTrait for Gain {
        unsafe fn getControllerClassId(&self, _: *mut TUID) -> tresult {
            kResultFalse
        }
        unsafe fn setIoMode(&self, _: IoMode) -> tresult {
            kResultOk
        }
        unsafe fn getBusCount(&self, m: MediaType, _: BusDirection) -> i32 {
            (m == 0) as i32
        }
        unsafe fn getBusInfo(&self, _: MediaType, _: BusDirection, _: i32, b: *mut BusInfo) -> tresult {
            (*b).channelCount = self.channels.load(Ordering::Relaxed) as i32;
            kResultOk
        }
        unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
            kNotImplemented
        }
        unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: i32, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setActive(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setState(&self, s: *mut IBStream) -> tresult {
            let mut b = [0u8; 8];
            let mut n = 0;
            ComRef::from_raw(s).unwrap().read(b.as_mut_ptr() as *mut c_void, 8, &mut n);
            if n == 8 {
                *self.gain.lock().unwrap() = f64::from_le_bytes(b);
            }
            kResultOk
        }
        unsafe fn getState(&self, s: *mut IBStream) -> tresult {
            let mut b = self.gain.lock().unwrap().to_le_bytes();
            ComRef::from_raw(s).unwrap().write(b.as_mut_ptr() as *mut c_void, 8, std::ptr::null_mut());
            kResultOk
        }
    }
    impl IAudioProcessorTrait for Gain {
        unsafe fn setBusArrangements(&self, i: *mut SpeakerArrangement, _: i32, _: *mut SpeakerArrangement, _: i32) -> tresult {
            if self.name.contains("mono") && *i != SpeakerArr::kMono {
                return kResultFalse;
            }
            self.channels.store(if *i == SpeakerArr::kMono { 1 } else { 2 }, Ordering::Relaxed);
            kResultTrue
        }
        unsafe fn getBusArrangement(&self, _: BusDirection, _: i32, _: *mut SpeakerArrangement) -> tresult {
            kResultFalse
        }
        unsafe fn canProcessSampleSize(&self, _: i32) -> tresult {
            kResultOk
        }
        unsafe fn getLatencySamples(&self) -> u32 {
            64
        }
        unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
            kResultOk
        }
        unsafe fn setProcessing(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn process(&self, d: *mut ProcessData) -> tresult {
            let d = &*d;
            if let Some(c) = ComRef::from_raw(d.inputParameterChanges) {
                for i in 0..c.getParameterCount() {
                    let q = ComRef::from_raw(c.getParameterData(i)).unwrap();
                    let (mut at, mut v) = (0, 0.0);
                    q.getPoint(q.getPointCount() - 1, &mut at, &mut v);
                    *self.gain.lock().unwrap() = v;
                }
            }
            let n = self.blocks.fetch_add(1, Ordering::Relaxed);
            if self.name.contains("stirbt") && n == 50 {
                std::process::exit(5);
            }
            if self.name.contains("hängt") && n == 50 {
                std::thread::sleep(Duration::from_secs(60));
            }
            if self.name.contains("stockt") && n == 50 {
                std::thread::sleep(Duration::from_millis(300));
            }
            let g = *self.gain.lock().unwrap() as f32;
            let (i, o) = (&*d.inputs, &*d.outputs);
            for c in 0..i.numChannels as usize {
                let a = std::slice::from_raw_parts(*i.__field0.channelBuffers32.add(c), d.numSamples as usize);
                let b = std::slice::from_raw_parts_mut(*o.__field0.channelBuffers32.add(c), d.numSamples as usize);
                for (a, b) in a.iter().zip(b) {
                    *b = a * g;
                }
            }
            kResultOk
        }
        unsafe fn getTailSamples(&self) -> u32 {
            0
        }
    }
    impl IEditControllerTrait for Gain {
        unsafe fn setComponentState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn setState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn getState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn getParameterCount(&self) -> i32 {
            1
        }
        unsafe fn getParameterInfo(&self, _: i32, p: *mut ParameterInfo) -> tresult {
            (*p).id = 9;
            for (d, s) in (*p).title.iter_mut().zip("Stärke".encode_utf16()) {
                *d = s;
            }
            kResultOk
        }
        unsafe fn getParamStringByValue(&self, _: u32, v: f64, s: *mut String128) -> tresult {
            for (d, s) in (*s).iter_mut().zip(format!("{:.0} %", v * 100.0).encode_utf16()) {
                *d = s;
            }
            kResultOk
        }
        unsafe fn getParamValueByString(&self, _: u32, _: *mut TChar, _: *mut f64) -> tresult {
            kNotImplemented
        }
        unsafe fn normalizedParamToPlain(&self, _: u32, v: f64) -> f64 {
            v
        }
        unsafe fn plainParamToNormalized(&self, _: u32, v: f64) -> f64 {
            v
        }
        unsafe fn getParamNormalized(&self, _: u32) -> f64 {
            *self.gain.lock().unwrap()
        }
        unsafe fn setParamNormalized(&self, _: u32, v: f64) -> tresult {
            *self.gain.lock().unwrap() = v;
            kResultOk
        }
        unsafe fn setComponentHandler(&self, h: *mut IComponentHandler) -> tresult {
            *self.handler.lock().unwrap() = h as usize;
            kResultOk
        }
        unsafe fn createView(&self, _: *const c_char) -> *mut IPlugView {
            std::ptr::null_mut()
        }
    }
    struct Factory(String);
    impl Class for Factory {
        type Interfaces = (IPluginFactory,);
    }
    impl IPluginFactoryTrait for Factory {
        unsafe fn getFactoryInfo(&self, _: *mut PFactoryInfo) -> tresult {
            kResultOk
        }
        unsafe fn countClasses(&self) -> i32 {
            1
        }
        unsafe fn getClassInfo(&self, _: i32, c: *mut PClassInfo) -> tresult {
            (*c).cid = CID;
            for (d, s) in (*c).category.iter_mut().zip(b"Audio Module Class") {
                *d = *s as c_char;
            }
            for (d, s) in (*c).name.iter_mut().zip(self.0.as_bytes()) {
                *d = *s as c_char;
            }
            kResultOk
        }
        unsafe fn createInstance(&self, _: FIDString, iid: FIDString, o: *mut *mut c_void) -> tresult {
            let g = ComWrapper::new(Gain { name: self.0.clone(), gain: Mutex::new(0.5), blocks: Default::default(), channels: AtomicU32::new(2), handler: Default::default() });
            let p = g.to_com_ptr::<FUnknown>().unwrap();
            ((*(*p.as_ptr()).vtbl).queryInterface)(p.as_ptr(), iid as *const TUID, o)
        }
    }
    pub fn factory(name: &str) -> ComPtr<IPluginFactory> {
        ComWrapper::new(Factory(name.into())).to_com_ptr().unwrap()
    }

    fn cfg(name: &str) -> VstCfg {
        VstCfg { uid: new_uid(), file: name.into(), ..Default::default() }
    }
    fn ready(h: &Host) {
        let until = Instant::now() + Duration::from_secs(10);
        while !h.info().ready {
            assert!(Instant::now() < until && !h.info().error.contains("Lizenz"), "{}", h.info().error);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn end(h: &Host) {
        h.end.store(true, Ordering::Relaxed);
    }

    #[test]
    fn effect_changes_sound_and_keeps_settings() {
        for name in ["Testeffekt", "Testeffekt mono"] {
            let c = cfg(name);
            let h = start(&c);
            // still loading: the sound stays as it is
            let mut b = [0.8f32; 480];
            h.run(&mut b);
            assert_eq!(b, [0.8f32; 480]);
            ready(&h);
            assert_eq!((h.info().latency, h.info().view, h.info().params[0].text.as_str(), h.info().params[0].name.as_str()), (64, false, "50 %", "Stärke"));
            // longer than one block of the effect
            let mut b = vec![0.8f32; 5000];
            h.run(&mut b);
            assert!(b.iter().all(|v| (v - 0.4).abs() < 1e-6), "{name} {:?}", &b[..4]);
            // turned: sound, display and saved settings follow
            h.set_param(9, 0.25);
            let until = Instant::now() + Duration::from_secs(5);
            while h.state.lock().unwrap().0 == 0 {
                h.run(&mut [0.0; 480]);
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut b = vec![0.8f32; 480];
            h.run(&mut b);
            assert!((b[7] - 0.2).abs() < 1e-6);
            assert_eq!(h.info().params[0].text, "25 %");
            let saved = VstCfg { state: h.state.lock().unwrap().1.clone(), ..cfg(name) };
            end(&h);
            // a new start with the saved settings sounds the same
            let h = start(&saved);
            ready(&h);
            let mut b = vec![0.8f32; 480];
            h.run(&mut b);
            assert!((b[9] - 0.2).abs() < 1e-6);
            // how long the detour takes
            let t = Instant::now();
            for _ in 0..500 {
                h.run(&mut b[..480]);
            }
            let ms = t.elapsed().as_secs_f64() * 2.0;
            println!("{name}: {ms:.3} ms je Block");
            assert!(ms < 2.0, "{ms} ms je Block");
            end(&h);
        }
    }

    #[test]
    fn crash_hang_and_hiccup_never_stop_the_sound() {
        let run = |name: &str, done: &dyn Fn(&Host) -> bool| -> (Arc<Host>, Duration, String) {
            let h = start(&cfg(name));
            ready(&h);
            let mut worst = Duration::ZERO;
            let mut said = String::new();
            let until = Instant::now() + Duration::from_secs(15);
            loop {
                let t = Instant::now();
                h.run(&mut [0.1; 480]);
                worst = worst.max(t.elapsed());
                let i = h.info();
                if !i.error.is_empty() {
                    said = i.error;
                }
                if (h.line.lock().unwrap().sent > 60 || !said.is_empty()) && done(&h) {
                    return (h, worst, said);
                }
                assert!(Instant::now() < until, "{name} {said}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let again = |h: &Host| h.info().ready && h.info().error.is_empty() && h.line.lock().unwrap().sent < 40;
        let (h, worst, said) = run("Testeffekt stirbt", &again);
        assert!(said.contains("abgestürzt") && worst < Duration::from_millis(120), "{worst:?} {said}");
        end(&h);
        let (h, worst, said) = run("Testeffekt hängt", &again);
        assert!(said.contains("nicht mehr geantwortet") && worst < Duration::from_millis(120), "{worst:?} {said}");
        end(&h);
        // 0.3 s late: goes on by itself without a restart
        let (h, worst, said) = run("Testeffekt stockt", &|h| h.line.lock().unwrap().sent > 80);
        assert!(said.is_empty() && worst < Duration::from_millis(120), "{worst:?} {said}");
        let mut b = [0.8f32; 480];
        h.run(&mut b);
        assert!((b[0] - 0.4).abs() < 1e-6);
        end(&h);
    }

    #[test]
    fn what_cannot_be_loaded_is_explained() {
        assert_eq!(classes("Testeffekt").unwrap()[0].1, "Testeffekt");
        let e = |f: &str| classes(f).unwrap_err();
        assert!(e("C:\\gibt\\es\\nicht.vst3").contains("fehlt"));
        assert!(e("Cargo.toml").contains("64-Bit"), "{}", e("Cargo.toml"));
        let h = start(&cfg("Testeffekt Lizenz"));
        let until = Instant::now() + Duration::from_secs(10);
        while h.info().error.is_empty() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(h.info().error.contains("Lizenz"));
        // copies get effects of their own, unused ones end
        let c = cfg("Testeffekt");
        let mut l = [c.clone(), c];
        sync(l.iter_mut());
        assert_ne!(l[0].uid, l[1].uid);
        assert!(get(l[1].uid).is_some());
        // other settings from outside (a project was opened): the effect takes them over
        let mut v = vec![8u8, 0, 0, 0];
        v.extend(0.125f64.to_le_bytes());
        l[1].state = crate::browser::base64(&v).into();
        sync(l.iter_mut());
        let h = get(l[1].uid).unwrap();
        ready(&h);
        let mut b = [0.8f32; 480];
        h.run(&mut b);
        assert!((b[3] - 0.1).abs() < 1e-6);
        sync(l.iter_mut());
        assert!(Arc::ptr_eq(&h, &get(l[1].uid).unwrap()));
        sync([].into_iter());
        assert!(get(l[1].uid).is_none());
    }
}
