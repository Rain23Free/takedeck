//! Video over the local network with NDI and OMT (Open Media Transport).
//!
//! Both are loaded while the program runs:
//! - OMT comes with TakeDeck (libomt.dll + libvmx.dll, MIT licence).
//! - NDI uses the free NDI runtime, if it is installed on this computer
//!   (it may not be passed on with TakeDeck, so it is never bundled).
//!
//! The function and struct layouts below follow the public C headers of both systems.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use libloading::Library;

use crate::audio::{self, AudioBuf};
use crate::media::{feed_h, feed_w, FrameSlot, PicSlot};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Proto {
    Ndi,
    Omt,
}

impl Proto {
    pub fn name(self) -> &'static str {
        match self {
            Proto::Ndi => "NDI",
            Proto::Omt => "OMT",
        }
    }
    pub fn from_u8(v: u8) -> Proto {
        if v == 1 {
            Proto::Omt
        } else {
            Proto::Ndi
        }
    }
}

// ------------------------------------------------------------------ NDI (C layout)

#[repr(C)]
#[derive(Clone, Copy)]
struct NdiSource {
    name: *const c_char,
    url: *const c_char,
}

#[repr(C)]
struct NdiFindCreate {
    show_local_sources: bool,
    groups: *const c_char,
    extra_ips: *const c_char,
}

#[repr(C)]
struct NdiRecvCreate {
    source: NdiSource,
    color_format: i32,
    bandwidth: i32,
    allow_video_fields: bool,
    recv_name: *const c_char,
}

#[repr(C)]
struct NdiVideoFrame {
    xres: i32,
    yres: i32,
    fourcc: u32,
    frame_rate_n: i32,
    frame_rate_d: i32,
    aspect: f32,
    frame_format: i32,
    timecode: i64,
    data: *mut u8,
    line_stride: i32,
    metadata: *const c_char,
    timestamp: i64,
}

#[repr(C)]
struct NdiAudioFrame {
    sample_rate: i32,
    channels: i32,
    samples: i32,
    timecode: i64,
    data: *mut f32,
    channel_stride: i32,
    metadata: *const c_char,
    timestamp: i64,
}

#[repr(C)]
struct NdiMetaFrame {
    length: i32,
    timecode: i64,
    data: *mut c_char,
}

#[repr(C)]
struct NdiSendCreate {
    name: *const c_char,
    groups: *const c_char,
    clock_video: bool,
    clock_audio: bool,
}

const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    a as u32 | (b as u32) << 8 | (c as u32) << 16 | (d as u32) << 24
}
const NDI_RGBA: u32 = fourcc(b'R', b'G', b'B', b'A');
const NDI_RGBX: u32 = fourcc(b'R', b'G', b'B', b'X');
const NDI_BGRA: u32 = fourcc(b'B', b'G', b'R', b'A');
const NDI_BGRX: u32 = fourcc(b'B', b'G', b'R', b'X');
const NDI_SYNTH: i64 = i64::MAX;

struct NdiLib {
    _lib: Library,
    find_create: unsafe extern "C" fn(*const NdiFindCreate) -> *mut c_void,
    find_destroy: unsafe extern "C" fn(*mut c_void),
    find_sources: unsafe extern "C" fn(*mut c_void, *mut u32) -> *const NdiSource,
    find_wait: unsafe extern "C" fn(*mut c_void, u32) -> bool,
    recv_create: unsafe extern "C" fn(*const NdiRecvCreate) -> *mut c_void,
    recv_destroy: unsafe extern "C" fn(*mut c_void),
    recv_capture: unsafe extern "C" fn(*mut c_void, *mut NdiVideoFrame, *mut NdiAudioFrame, *mut NdiMetaFrame, u32) -> i32,
    free_video: unsafe extern "C" fn(*mut c_void, *const NdiVideoFrame),
    free_audio: unsafe extern "C" fn(*mut c_void, *const NdiAudioFrame),
    free_meta: unsafe extern "C" fn(*mut c_void, *const NdiMetaFrame),
    send_create: unsafe extern "C" fn(*const NdiSendCreate) -> *mut c_void,
    send_destroy: unsafe extern "C" fn(*mut c_void),
    send_video: unsafe extern "C" fn(*mut c_void, *const NdiVideoFrame),
    send_audio: unsafe extern "C" fn(*mut c_void, *const NdiAudioFrame),
    send_connections: unsafe extern "C" fn(*mut c_void, u32) -> i32,
}

// SAFETY: the NDI library is thread safe for these calls (one instance per thread).
unsafe impl Send for NdiLib {}
unsafe impl Sync for NdiLib {}

fn exe_dir() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// Message while the free NDI runtime is missing.
pub const NDI_MISSING: &str = "NDI-Laufzeit fehlt – TakeDeck installiert sie automatisch (kostenlos, von ndi.video).";

/// Where the NDI runtime DLL may be: environment, next to TakeDeck, the usual install folders.
fn ndi_candidates() -> Vec<std::path::PathBuf> {
    let file = "Processing.NDI.Lib.x64.dll";
    let mut tries: Vec<std::path::PathBuf> = Vec::new();
    for var in ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5", "NDI_RUNTIME_DIR_V4"] {
        if let Ok(d) = std::env::var(var) {
            tries.push(std::path::Path::new(&d).join(file));
        }
    }
    if let Some(d) = exe_dir() {
        tries.push(d.join(file));
    }
    // a runtime installed while TakeDeck runs is not in our environment yet: look in its folder
    for base in [std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into())] {
        let root = std::path::Path::new(&base).join("NDI");
        let mut stack = vec![(root, 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() && depth < 3 {
                    stack.push((p, depth + 1));
                } else if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(file)) {
                    tries.push(p);
                }
            }
        }
    }
    tries.push(file.into());
    tries
}

/// Ask again for the NDI runtime right away (after installing it).
pub fn ndi_retry_now() {
    *ndi_state().lock().unwrap() = None;
}

fn ndi_state() -> &'static Mutex<Option<(Instant, Result<&'static NdiLib, String>)>> {
    static STATE: OnceLock<Mutex<Option<(Instant, Result<&'static NdiLib, String>)>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

/// The NDI runtime; a missing runtime is looked for again every few seconds.
fn ndi_lib() -> Result<&'static NdiLib, String> {
    let mut st = ndi_state().lock().unwrap();
    if let Some((at, r)) = st.as_ref() {
        if r.is_ok() || at.elapsed() < Duration::from_secs(4) {
            return r.clone();
        }
    }
    let r = load_ndi().map(|l| &*Box::leak(Box::new(l)));
    *st = Some((Instant::now(), r.clone()));
    r
}

fn load_ndi() -> Result<NdiLib, String> {
    {
        let tries = ndi_candidates();
        let lib = tries
            .iter()
            // SAFETY: loading the NDI runtime only runs its own start-up code.
            .find_map(|p| unsafe { Library::new(p) }.ok())
            .ok_or_else(|| NDI_MISSING.to_string())?;
        // SAFETY: the symbol types follow the public NDI headers.
        unsafe {
            macro_rules! sym {
                ($n:literal) => {
                    *lib.get($n).map_err(|_| format!("NDI-Laufzeit zu alt ({} fehlt)", String::from_utf8_lossy(&$n[..$n.len() - 1])))?
                };
            }
            let init: unsafe extern "C" fn() -> bool = sym!(b"NDIlib_initialize\0");
            if !init() {
                return Err("NDI lässt sich auf diesem Prozessor nicht starten".into());
            }
            Ok(NdiLib {
                find_create: sym!(b"NDIlib_find_create_v2\0"),
                find_destroy: sym!(b"NDIlib_find_destroy\0"),
                find_sources: sym!(b"NDIlib_find_get_current_sources\0"),
                find_wait: sym!(b"NDIlib_find_wait_for_sources\0"),
                recv_create: sym!(b"NDIlib_recv_create_v3\0"),
                recv_destroy: sym!(b"NDIlib_recv_destroy\0"),
                recv_capture: sym!(b"NDIlib_recv_capture_v2\0"),
                free_video: sym!(b"NDIlib_recv_free_video_v2\0"),
                free_audio: sym!(b"NDIlib_recv_free_audio_v2\0"),
                free_meta: sym!(b"NDIlib_recv_free_metadata\0"),
                send_create: sym!(b"NDIlib_send_create\0"),
                send_destroy: sym!(b"NDIlib_send_destroy\0"),
                send_video: sym!(b"NDIlib_send_send_video_v2\0"),
                send_audio: sym!(b"NDIlib_send_send_audio_v2\0"),
                send_connections: sym!(b"NDIlib_send_get_no_connections\0"),
                _lib: lib,
            })
        }
    }
}

// ------------------------------------------------------------------ OMT (C layout)

#[repr(C)]
struct OmtFrame {
    kind: i32,
    timestamp: i64,
    codec: u32,
    width: i32,
    height: i32,
    stride: i32,
    flags: i32,
    rate_n: i32,
    rate_d: i32,
    aspect: f32,
    color_space: i32,
    sample_rate: i32,
    channels: i32,
    samples: i32,
    data: *mut c_void,
    data_len: i32,
    compressed: *mut c_void,
    compressed_len: i32,
    meta: *mut c_void,
    meta_len: i32,
}

impl OmtFrame {
    fn zeroed() -> OmtFrame {
        // SAFETY: all fields are plain numbers or pointers; zero is valid ("Zero this struct before use").
        unsafe { std::mem::zeroed() }
    }
}

const OMT_VIDEO: i32 = 2;
const OMT_AUDIO: i32 = 4;
const OMT_BGRA: u32 = 0x4152_4742;
const OMT_BGRX: u32 = fourcc(b'B', b'G', b'R', b'X');
const OMT_FPA1: u32 = 0x3141_5046;

struct OmtLib {
    _lib: Library,
    discover: unsafe extern "C" fn(*mut i32) -> *mut *mut c_char,
    recv_create: unsafe extern "C" fn(*const c_char, i32, i32, i32) -> *mut c_void,
    recv_destroy: unsafe extern "C" fn(*mut c_void),
    receive: unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut OmtFrame,
    send_create: unsafe extern "C" fn(*const c_char, i32) -> *mut c_void,
    send_destroy: unsafe extern "C" fn(*mut c_void),
    send: unsafe extern "C" fn(*mut c_void, *mut OmtFrame) -> i32,
    send_connections: unsafe extern "C" fn(*mut c_void) -> i32,
    send_address: unsafe extern "C" fn(*mut c_void, *mut c_char, i32) -> i32,
}

// SAFETY: libomt allows its instances to be used from other threads.
unsafe impl Send for OmtLib {}
unsafe impl Sync for OmtLib {}

fn omt_lib() -> Result<&'static OmtLib, String> {
    static LIB: OnceLock<Result<OmtLib, String>> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut tries: Vec<std::path::PathBuf> = Vec::new();
        if let Some(d) = exe_dir() {
            tries.push(d.join("libomt.dll"));
            // during tests the program sits one folder deeper
            if let Some(up) = d.parent() {
                tries.push(up.join("libomt.dll"));
            }
        }
        #[cfg(any(test, debug_assertions))]
        tries.push(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor").join("omt").join("libomt.dll"));
        let lib = tries
            .iter()
            .filter(|p| p.exists())
            // SAFETY: loading libomt only runs its own start-up code.
            .find_map(|p| {
                // the video codec (libvmx.dll) lies next to libomt.dll
                #[cfg(windows)]
                if let Some(dir) = p.parent() {
                    set_dll_dir(dir);
                }
                unsafe { Library::new(p) }.ok()
            })
            .ok_or_else(|| "OMT-Bibliothek (libomt.dll) fehlt neben takedeck.exe".to_string())?;
        // SAFETY: the symbol types follow the public libomt.h.
        unsafe {
            macro_rules! sym {
                ($n:literal) => {
                    *lib.get($n).map_err(|_| format!("OMT-Bibliothek unvollständig ({})", String::from_utf8_lossy(&$n[..$n.len() - 1])))?
                };
            }
            Ok(OmtLib {
                discover: sym!(b"omt_discovery_getaddresses\0"),
                recv_create: sym!(b"omt_receive_create\0"),
                recv_destroy: sym!(b"omt_receive_destroy\0"),
                receive: sym!(b"omt_receive\0"),
                send_create: sym!(b"omt_send_create\0"),
                send_destroy: sym!(b"omt_send_destroy\0"),
                send: sym!(b"omt_send\0"),
                send_connections: sym!(b"omt_send_connections\0"),
                send_address: sym!(b"omt_send_getaddress\0"),
                _lib: lib,
            })
        }
    })
    .as_ref()
    .map_err(|e| e.clone())
}

#[cfg(windows)]
fn set_dll_dir(dir: &std::path::Path) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetDllDirectoryW(path: *const u16) -> i32;
    }
    let w: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `w` is a valid, zero-terminated wide string.
    unsafe {
        SetDllDirectoryW(w.as_ptr());
    }
}

/// Is the system usable here? Ok = yes, Err = why not.
pub fn available(p: Proto) -> Result<(), String> {
    match p {
        Proto::Ndi => ndi_lib().map(|_| ()),
        Proto::Omt => omt_lib().map(|_| ()),
    }
}

/// Senders currently visible in the network (takes 1–3 seconds).
pub fn find_sources(p: Proto) -> Result<Vec<String>, String> {
    match p {
        Proto::Ndi => {
            let l = ndi_lib()?;
            // SAFETY: calls follow the NDI find API; the list is copied before the finder is destroyed.
            unsafe {
                let cfg = NdiFindCreate { show_local_sources: true, groups: std::ptr::null(), extra_ips: std::ptr::null() };
                let f = (l.find_create)(&cfg);
                if f.is_null() {
                    return Err("NDI-Suche ließ sich nicht starten".into());
                }
                let until = Instant::now() + Duration::from_millis(2500);
                while Instant::now() < until {
                    (l.find_wait)(f, 500);
                }
                let mut n = 0u32;
                let list = (l.find_sources)(f, &mut n);
                let mut out = Vec::new();
                for k in 0..n as usize {
                    let s = *list.add(k);
                    if !s.name.is_null() {
                        out.push(CStr::from_ptr(s.name).to_string_lossy().to_string());
                    }
                }
                (l.find_destroy)(f);
                Ok(out)
            }
        }
        Proto::Omt => {
            static ONE: Mutex<()> = Mutex::new(());
            let l = omt_lib()?;
            let mut out = Vec::new();
            // discovery starts with the first call and needs a moment
            for _ in 0..6 {
                out.clear();
                // SAFETY: libomt returns an array of `count` C strings, valid until the next call –
                // so two searches must never overlap.
                let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
                unsafe {
                    let mut n = 0i32;
                    let list = (l.discover)(&mut n);
                    for k in 0..n.max(0) as usize {
                        let s = *list.add(k);
                        if !s.is_null() {
                            out.push(CStr::from_ptr(s).to_string_lossy().to_string());
                        }
                    }
                }
                if !out.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(400));
            }
            Ok(out)
        }
    }
}

// ------------------------------------------------------------------ pictures and sound

/// Fits any picture (RGBA or BGRA, any size and stride) into the RGBA frame of the working size (black bars).
pub fn fit_frame(src: &[u8], w: usize, h: usize, stride: usize, bgra: bool, keep_alpha: bool) -> Vec<u8> {
    let (fw, fh) = (feed_w() as usize, feed_h() as usize);
    let mut out = vec![0u8; fw * fh * 4];
    if w == 0 || h == 0 || src.len() < stride * (h - 1) + w * 4 {
        return out;
    }
    let scale = (fw as f32 / w as f32).min(fh as f32 / h as f32);
    let (dw, dh) = (((w as f32 * scale) as usize).max(1), ((h as f32 * scale) as usize).max(1));
    let (ox, oy) = ((fw - dw.min(fw)) / 2, (fh - dh.min(fh)) / 2);
    let (dw, dh) = (dw.min(fw), dh.min(fh));
    let (r, b) = if bgra { (2, 0) } else { (0, 2) };
    if dw == w && dh == h {
        // same size: only sort the colours
        for y in 0..h {
            let row = &src[y * stride..y * stride + w * 4];
            let o = ((oy + y) * fw + ox) * 4;
            for (d, px) in out[o..o + w * 4].chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                d.copy_from_slice(&[px[r], px[1], px[b], if keep_alpha { px[3] } else { 255 }]);
            }
        }
        return out;
    }
    // other size: mix the four neighbours (positions in 1/256 pixels)
    let xs: Vec<(usize, usize, u32)> = (0..dw)
        .map(|x| {
            let p = (((x as f32 + 0.5) * w as f32 / dw as f32 - 0.5).max(0.0) * 256.0) as usize;
            let x0 = (p >> 8).min(w - 1);
            (x0 * 4, (x0 + 1).min(w - 1) * 4, (p & 255) as u32)
        })
        .collect();
    for y in 0..dh {
        let p = (((y as f32 + 0.5) * h as f32 / dh as f32 - 0.5).max(0.0) * 256.0) as usize;
        let y0 = (p >> 8).min(h - 1);
        let y1 = (y0 + 1).min(h - 1);
        let fy = (p & 255) as u32;
        let (ra, rb) = (&src[y0 * stride..y0 * stride + w * 4], &src[y1 * stride..y1 * stride + w * 4]);
        let o = ((oy + y) * fw + ox) * 4;
        for (d, &(a, c, fx)) in out[o..o + dw * 4].chunks_exact_mut(4).zip(&xs) {
            let mix = |k: usize| -> u8 {
                let t = ra[a + k] as u32 * (256 - fx) + ra[c + k] as u32 * fx;
                let u = rb[a + k] as u32 * (256 - fx) + rb[c + k] as u32 * fx;
                ((t * (256 - fy) + u * fy) >> 16) as u8
            };
            d.copy_from_slice(&[mix(r), mix(1), mix(b), if keep_alpha { mix(3) } else { 255 }]);
        }
    }
    out
}

/// Planar float sound (any rate, any channels) → interleaved stereo 48 kHz.
pub fn planar_to_stereo(data: &[f32], channels: usize, samples: usize, stride_floats: usize, rate: u32) -> Vec<f32> {
    if channels == 0 || samples == 0 || data.len() < stride_floats * (channels - 1) + samples {
        return Vec::new();
    }
    let left = &data[..samples];
    let right = if channels > 1 { &data[stride_floats..stride_floats + samples] } else { left };
    let ratio = rate.max(1) as f64 / 48000.0;
    let n = ((samples as f64) / ratio).round() as usize;
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let p = (i as f64 * ratio) as usize;
        let p = p.min(samples - 1);
        out.push(left[p]);
        out.push(right[p]);
    }
    out
}

/// A network source being received: newest picture, picture counter, sound, state.
pub struct NetRecv {
    pub slot: FrameSlot,
    pub pic: PicSlot,
    pub seq: Arc<AtomicU64>,
    pub audio: AudioBuf,
    pub error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
}

impl NetRecv {
    pub fn start(p: Proto, name: &str) -> NetRecv {
        let r = NetRecv {
            slot: Arc::new(Mutex::new(None)),
            pic: Arc::new(Mutex::new(None)),
            seq: Arc::new(AtomicU64::new(0)),
            audio: audio::new_buf(),
            error: Arc::new(Mutex::new(Some(format!("{} wird verbunden …", p.name())))),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let (slot, pic, seq, abuf, err, stop, name) = (r.slot.clone(), r.pic.clone(), r.seq.clone(), r.audio.clone(), r.error.clone(), r.stop.clone(), name.to_string());
        std::thread::spawn(move || {
            let res = match p {
                Proto::Ndi => recv_ndi(&name, (&slot, &pic), &seq, &abuf, &err, &stop),
                Proto::Omt => recv_omt(&name, (&slot, &pic), &seq, &abuf, &err, &stop),
            };
            if let Err(e) = res {
                *err.lock().unwrap() = Some(e);
            }
        });
        r
    }
}

impl Drop for NetRecv {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn got_picture((slot, pic): (&FrameSlot, &PicSlot), seq: &AtomicU64, err: &Mutex<Option<String>>, frame: Vec<u8>) {
    let (w, h) = (feed_w(), feed_h());
    if frame.len() == (w * h * 4) as usize {
        *pic.lock().unwrap() = Some(crate::media::to_image(&frame, w, h));
    }
    *slot.lock().unwrap() = Some(Arc::new(frame));
    seq.fetch_add(1, Ordering::Relaxed);
    let mut e = err.lock().unwrap();
    if e.is_some() {
        *e = None;
    }
}

fn recv_ndi(name: &str, slot: (&FrameSlot, &PicSlot), seq: &AtomicU64, abuf: &AudioBuf, err: &Mutex<Option<String>>, stop: &AtomicBool) -> Result<(), String> {
    let l = ndi_lib()?;
    let cname = CString::new(name).map_err(|_| "ungültiger Name")?;
    let rname = CString::new("TakeDeck").unwrap();
    let cfg = NdiRecvCreate {
        source: NdiSource { name: cname.as_ptr(), url: std::ptr::null() },
        color_format: 2, // RGBX / RGBA
        bandwidth: 100,
        allow_video_fields: false,
        recv_name: rname.as_ptr(),
    };
    // SAFETY: calls follow the NDI receive API; every captured frame is freed again.
    unsafe {
        let r = (l.recv_create)(&cfg);
        if r.is_null() {
            return Err("NDI-Empfang ließ sich nicht starten".into());
        }
        let mut last_pic = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let mut v: NdiVideoFrame = std::mem::zeroed();
            let mut a: NdiAudioFrame = std::mem::zeroed();
            let mut m: NdiMetaFrame = std::mem::zeroed();
            match (l.recv_capture)(r, &mut v, &mut a, &mut m, 200) {
                1 => {
                    let stride = v.line_stride.max(v.xres * 4) as usize;
                    let (w, h) = (v.xres.max(0) as usize, v.yres.max(0) as usize);
                    if !v.data.is_null() && w > 0 && h > 0 && matches!(v.fourcc, NDI_RGBA | NDI_RGBX | NDI_BGRA | NDI_BGRX) {
                        let src = std::slice::from_raw_parts(v.data, stride * h);
                        let frame = fit_frame(src, w, h, stride, matches!(v.fourcc, NDI_BGRA | NDI_BGRX), v.fourcc == NDI_RGBA || v.fourcc == NDI_BGRA);
                        got_picture(slot, seq, err, frame);
                        last_pic = Instant::now();
                    }
                    (l.free_video)(r, &v);
                }
                2 => {
                    if !a.data.is_null() && a.samples > 0 && a.channels > 0 {
                        let stride = (a.channel_stride.max(a.samples * 4) / 4) as usize;
                        let all = std::slice::from_raw_parts(a.data, stride * (a.channels as usize - 1) + a.samples as usize);
                        let st = planar_to_stereo(all, a.channels as usize, a.samples as usize, stride, a.sample_rate as u32);
                        audio::push_samples(abuf, &st, 0.4);
                    }
                    (l.free_audio)(r, &a);
                }
                3 => (l.free_meta)(r, &m),
                4 => {
                    *err.lock().unwrap() = Some("NDI-Verbindung getrennt".into());
                }
                _ => {}
            }
            if last_pic.elapsed() > Duration::from_secs(5) {
                *err.lock().unwrap() = Some(format!("Warte auf Bild von „{name}“ …"));
                last_pic = Instant::now();
            }
        }
        (l.recv_destroy)(r);
    }
    Ok(())
}

fn recv_omt(name: &str, slot: (&FrameSlot, &PicSlot), seq: &AtomicU64, abuf: &AudioBuf, err: &Mutex<Option<String>>, stop: &AtomicBool) -> Result<(), String> {
    let l = omt_lib()?;
    let cname = CString::new(name).map_err(|_| "ungültiger Name")?;
    // SAFETY: calls follow libomt.h; frame data is copied before the next receive call.
    unsafe {
        let r = (l.recv_create)(cname.as_ptr(), OMT_VIDEO | OMT_AUDIO, 2 /* BGRA */, 0);
        if r.is_null() {
            return Err("OMT-Empfang ließ sich nicht starten".into());
        }
        let mut last_pic = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let f = (l.receive)(r, OMT_VIDEO | OMT_AUDIO, 200);
            if !f.is_null() {
                let f = &*f;
                if f.kind == OMT_VIDEO && !f.data.is_null() && matches!(f.codec, OMT_BGRA | OMT_BGRX) {
                    let (w, h) = (f.width.max(0) as usize, f.height.max(0) as usize);
                    let stride = f.stride.max(f.width * 4) as usize;
                    if w > 0 && h > 0 && f.data_len as usize >= stride * h {
                        let src = std::slice::from_raw_parts(f.data as *const u8, stride * h);
                        let frame = fit_frame(src, w, h, stride, true, f.flags & 2 != 0);
                        got_picture(slot, seq, err, frame);
                        last_pic = Instant::now();
                    }
                } else if f.kind == OMT_AUDIO && f.codec == OMT_FPA1 && !f.data.is_null() && f.samples > 0 && f.channels > 0 {
                    let n = (f.data_len / 4) as usize;
                    let all = std::slice::from_raw_parts(f.data as *const f32, n);
                    let st = planar_to_stereo(all, f.channels as usize, f.samples as usize, f.samples as usize, f.sample_rate as u32);
                    audio::push_samples(abuf, &st, 0.4);
                }
            }
            if last_pic.elapsed() > Duration::from_secs(5) {
                *err.lock().unwrap() = Some(format!("Warte auf Bild von „{name}“ …"));
                last_pic = Instant::now();
            }
        }
        (l.recv_destroy)(r);
    }
    Ok(())
}

/// Sends pictures (RGBA w×h from `slot`) and sound as an NDI or OMT source.
/// With w = 0 or h = 0 only sound is sent (for sound outputs and microphones).
pub struct NetSend {
    stop: Arc<AtomicBool>,
    pub state: Arc<Mutex<String>>,
}

/// Extra wishes for a sender.
#[derive(Clone, Copy, Default)]
pub struct SendOpts {
    /// Pictures carry transparency (straight alpha).
    pub alpha: bool,
    /// OMT: 0 = standard, 1 = low, 50 = medium, 100 = high.
    pub omt_quality: i32,
}

impl NetSend {
    pub fn start(p: Proto, name: &str, w: u32, h: u32, fps: f32, slot: FrameSlot, sound: Receiver<Vec<f32>>) -> Result<NetSend, String> {
        Self::start_with(p, name, w, h, fps, slot, sound, SendOpts::default())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_with(p: Proto, name: &str, w: u32, h: u32, fps: f32, slot: FrameSlot, sound: Receiver<Vec<f32>>, opts: SendOpts) -> Result<NetSend, String> {
        available(p)?;
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new("startet …".to_string()));
        let (st, stt, name) = (stop.clone(), state.clone(), name.to_string());
        std::thread::spawn(move || {
            let res = match p {
                Proto::Ndi => send_ndi(&name, w, h, fps, &slot, &sound, &st, &stt, opts),
                Proto::Omt => send_omt(&name, w, h, fps, &slot, &sound, &st, &stt, opts),
            };
            if let Err(e) = res {
                *stt.lock().unwrap() = e;
            }
        });
        Ok(NetSend { stop, state })
    }
}

impl NetSend {
    /// A sender that could not start; only shows why.
    pub fn failed(msg: String) -> NetSend {
        NetSend { stop: Arc::new(AtomicBool::new(true)), state: Arc::new(Mutex::new(msg)) }
    }
}

impl Drop for NetSend {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Interleaved stereo → planar (left block, then right block).
fn to_planar(v: &[f32]) -> Vec<f32> {
    let n = v.len() / 2;
    let mut out = vec![0f32; n * 2];
    for i in 0..n {
        out[i] = v[i * 2];
        out[n + i] = v[i * 2 + 1];
    }
    out
}

/// The next picture in order, otherwise the last one again.
fn next_picture(q: &crate::media::InOrder, last: &mut Arc<Vec<u8>>, latest: Instant) -> Arc<Vec<u8>> {
    if let Some(f) = q.next(latest) {
        *last = f;
    }
    last.clone()
}

#[allow(clippy::too_many_arguments)]
fn send_ndi(name: &str, w: u32, h: u32, fps: f32, slot: &FrameSlot, sound: &Receiver<Vec<f32>>, stop: &AtomicBool, state: &Mutex<String>, opts: SendOpts) -> Result<(), String> {
    let l = ndi_lib()?;
    let cname = CString::new(name).map_err(|_| "ungültiger Name")?;
    let cfg = NdiSendCreate { name: cname.as_ptr(), groups: std::ptr::null(), clock_video: true, clock_audio: false };
    let mut last = Arc::new(vec![0u8; (w * h * 4) as usize]);
    let queue = crate::media::InOrder::new(slot.clone(), (w * h * 4) as usize);
    // SAFETY: calls follow the NDI send API; frame memory stays alive during each call.
    unsafe {
        let s = (l.send_create)(&cfg);
        if s.is_null() {
            return Err("NDI-Senden ließ sich nicht starten".into());
        }
        let mut checked = Instant::now() - Duration::from_secs(5);
        let video = w > 0 && h > 0;
        while !stop.load(Ordering::Relaxed) {
            if !video {
                std::thread::sleep(Duration::from_millis(20));
            }
            let pic = if !video { last.clone() } else { next_picture(&queue, &mut last, Instant::now() + Duration::from_secs_f32(0.6 / fps.clamp(1.0, 240.0))) };
            let v = NdiVideoFrame {
                xres: w as i32,
                yres: h as i32,
                fourcc: if opts.alpha { NDI_RGBA } else { NDI_RGBX },
                frame_rate_n: (fps * 1000.0).round() as i32,
                frame_rate_d: 1000,
                aspect: w as f32 / h as f32,
                frame_format: 1,
                timecode: NDI_SYNTH,
                data: pic.as_ptr() as *mut u8,
                line_stride: (w * 4) as i32,
                metadata: std::ptr::null(),
                timestamp: 0,
            };
            if video {
                (l.send_video)(s, &v); // waits for the frame time (clocked)
            }
            let mut block: Vec<f32> = Vec::new();
            while let Ok(b) = sound.try_recv() {
                block.extend(b);
            }
            if block.len() >= 2 {
                let planar = to_planar(&block);
                let n = block.len() / 2;
                let a = NdiAudioFrame {
                    sample_rate: 48000,
                    channels: 2,
                    samples: n as i32,
                    timecode: NDI_SYNTH,
                    data: planar.as_ptr() as *mut f32,
                    channel_stride: (n * 4) as i32,
                    metadata: std::ptr::null(),
                    timestamp: 0,
                };
                (l.send_audio)(s, &a);
            }
            if checked.elapsed() > Duration::from_secs(2) {
                checked = Instant::now();
                let c = (l.send_connections)(s, 0);
                *state.lock().unwrap() = format!("NDI sendet als „{name}“ · {c} Empfänger");
            }
        }
        (l.send_destroy)(s);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn send_omt(name: &str, w: u32, h: u32, fps: f32, slot: &FrameSlot, sound: &Receiver<Vec<f32>>, stop: &AtomicBool, state: &Mutex<String>, opts: SendOpts) -> Result<(), String> {
    let l = omt_lib()?;
    let cname = CString::new(name).map_err(|_| "ungültiger Name")?;
    let mut last = Arc::new(vec![0u8; (w * h * 4) as usize]);
    let queue = crate::media::InOrder::new(slot.clone(), (w * h * 4) as usize);
    // SAFETY: calls follow libomt.h; frame memory stays alive during each call.
    unsafe {
        let s = (l.send_create)(cname.as_ptr(), opts.omt_quality);
        if s.is_null() {
            return Err("OMT-Senden ließ sich nicht starten".into());
        }
        let video = w > 0 && h > 0;
        let step = if video { Duration::from_secs_f32(1.0 / fps.clamp(1.0, 120.0)) } else { Duration::from_millis(20) };
        let mut next = Instant::now();
        let mut checked = Instant::now() - Duration::from_secs(5);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
            next += step;
            if Instant::now() > next + step * 5 {
                next = Instant::now() + step; // fell behind: don't rush to catch up
            }
            let pic = if !video { last.clone() } else { next_picture(&queue, &mut last, Instant::now() + Duration::from_secs_f32(0.6 / fps.clamp(1.0, 240.0))) };
            for (d, s) in bgra.chunks_exact_mut(4).zip(pic.chunks_exact(4)).filter(|_| video) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = if opts.alpha { s[3] } else { 255 };
            }
            let mut v = OmtFrame::zeroed();
            v.kind = OMT_VIDEO;
            v.timestamp = -1;
            v.codec = OMT_BGRA;
            v.width = w as i32;
            v.height = h as i32;
            v.stride = (w * 4) as i32;
            v.rate_n = (fps * 1000.0).round() as i32;
            v.rate_d = 1000;
            v.aspect = w as f32 / h as f32;
            v.flags = if opts.alpha { 2 } else { 0 }; // 2 = with transparency
            v.data = bgra.as_mut_ptr() as *mut c_void;
            v.data_len = bgra.len() as i32;
            if video {
                (l.send)(s, &mut v);
            }
            let mut block: Vec<f32> = Vec::new();
            while let Ok(b) = sound.try_recv() {
                block.extend(b);
            }
            if block.len() >= 2 {
                let mut planar = to_planar(&block);
                let n = block.len() / 2;
                let mut a = OmtFrame::zeroed();
                a.kind = OMT_AUDIO;
                a.timestamp = -1;
                a.codec = OMT_FPA1;
                a.sample_rate = 48000;
                a.channels = 2;
                a.samples = n as i32;
                a.data = planar.as_mut_ptr() as *mut c_void;
                a.data_len = (n * 2 * 4) as i32;
                (l.send)(s, &mut a);
            }
            if checked.elapsed() > Duration::from_secs(2) {
                checked = Instant::now();
                let c = (l.send_connections)(s);
                let mut buf = [0 as c_char; 512];
                let n = (l.send_address)(s, buf.as_mut_ptr(), 512);
                let addr = if n > 0 { CStr::from_ptr(buf.as_ptr()).to_string_lossy().to_string() } else { name.to_string() };
                *state.lock().unwrap() = format!("OMT sendet als „{addr}“ · {c} Empfänger");
            }
        }
        (l.send_destroy)(s);
    }
    Ok(())
}

/// Seven-segment pattern of the digits 0-9 (bits: top, top right, bottom right, bottom, bottom left, top left, middle).
const SEGMENTS: [u8; 10] = [0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F];

pub const CLOCK_W: u32 = 960;
pub const CLOCK_H: u32 = 540;

/// A clock picture (960 x 540 RGBA): big time "HH:MM:SS" and a thin seconds bar.
pub fn clock_frame(time: &str, secs_frac: f32) -> Vec<u8> {
    let (w, h) = (CLOCK_W as usize, CLOCK_H as usize);
    let mut px = vec![0u8; w * h * 4];
    for p in px.chunks_exact_mut(4) {
        p.copy_from_slice(&[14, 16, 24, 255]);
    }
    let mut rect = |x0: usize, y0: usize, rw: usize, rh: usize, c: [u8; 4]| {
        for y in y0.min(h)..(y0 + rh).min(h) {
            for x in x0.min(w)..(x0 + rw).min(w) {
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&c);
            }
        }
    };
    let on = [255, 214, 120, 255];
    let (dw, dh, t) = (90usize, 170usize, 16usize);
    let chars: Vec<char> = time.chars().collect();
    let width: usize = chars.iter().map(|c| if *c == ':' { 40 } else { dw + 24 }).sum();
    let mut x = w.saturating_sub(width) / 2;
    let y = (h - dh) / 2 - 20;
    for c in chars {
        if c == ':' {
            rect(x + 12, y + dh / 3 - t / 2, t, t, on);
            rect(x + 12, y + dh * 2 / 3 - t / 2, t, t, on);
            x += 40;
            continue;
        }
        if let Some(d) = c.to_digit(10) {
            let m = SEGMENTS[d as usize];
            let half = dh / 2;
            let segs = [
                (x, y, dw, t),                   // top
                (x + dw - t, y, t, half),        // top right
                (x + dw - t, y + half, t, half), // bottom right
                (x, y + dh - t, dw, t),          // bottom
                (x, y + half, t, half),          // bottom left
                (x, y, t, half),                 // top left
                (x, y + half - t / 2, dw, t),    // middle
            ];
            for (k, sg) in segs.iter().enumerate() {
                if m & (1 << k) != 0 {
                    rect(sg.0, sg.1, sg.2, sg.3, on);
                }
            }
        }
        x += dw + 24;
    }
    // seconds bar
    let bw = 600usize;
    let bx = (w - bw) / 2;
    let by = y + dh + 50;
    rect(bx, by, bw, 8, [50, 54, 70, 255]);
    rect(bx, by, (bw as f32 * secs_frac.clamp(0.0, 1.0)) as usize, 8, [110, 200, 255, 255]);
    px
}

/// Keeps a clock picture in a frame slot up to date (for sending the clock on its own).
pub struct ClockFeed {
    pub slot: FrameSlot,
    stop: Arc<AtomicBool>,
}

impl ClockFeed {
    pub fn start() -> ClockFeed {
        let slot: FrameSlot = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (sl, st) = (slot.clone(), stop.clone());
        std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                let now = chrono::Local::now();
                let frac = chrono::Timelike::nanosecond(&now) as f32 / 1e9;
                *sl.lock().unwrap() = Some(Arc::new(clock_frame(&now.format("%H:%M:%S").to_string(), frac)));
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        ClockFeed { slot, stop }
    }
}

impl Drop for ClockFeed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_fit_and_colours_swap() {
        // 4×2 BGRA picture, pure blue → RGBA blue, letterboxed into the working size
        let src: Vec<u8> = [255u8, 0, 0, 255].repeat(8);
        let out = fit_frame(&src, 4, 2, 16, true, false);
        assert_eq!(out.len(), (feed_w() * feed_h() * 4) as usize);
        let mid = ((feed_h() / 2 * feed_w() + feed_w() / 2) * 4) as usize;
        assert_eq!(&out[mid..mid + 4], &[0, 0, 255, 255]);
        // 4:2 into 16:9 → bars at top and bottom
        assert_eq!(&out[0..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn clock_picture() {
        let f = clock_frame("12:34:56", 0.5);
        assert_eq!(f.len(), (CLOCK_W * CLOCK_H * 4) as usize);
        let lit = f.chunks_exact(4).filter(|p| p[0] == 255 && p[1] == 214).count();
        assert!(lit > 20_000, "{lit}");
        // "8" lights more segments than "1"
        let count = |t: &str| clock_frame(t, 0.0).chunks_exact(4).filter(|p| p[0] == 255 && p[1] == 214).count();
        assert!(count("88:88:88") > count("11:11:11"));
    }

    #[test]
    fn sound_conversion() {
        let planar = [0.1f32, 0.2, 0.3, -0.1, -0.2, -0.3];
        let st = planar_to_stereo(&planar, 2, 3, 3, 48000);
        assert_eq!(st, vec![0.1, -0.1, 0.2, -0.2, 0.3, -0.3]);
        assert_eq!(to_planar(&st), planar.to_vec());
        // 24 kHz is doubled to 48 kHz
        assert_eq!(planar_to_stereo(&planar, 2, 3, 3, 24000).len(), 12);
    }

    /// Real round trip through the bundled OMT library: send a red picture, find it, receive it.
    #[test]
    fn omt_send_and_receive() {
        if available(Proto::Omt).is_err() {
            eprintln!("OMT nicht vorhanden – Test übersprungen");
            return;
        }
        let (w, h) = (320u32, 180u32);
        let slot: FrameSlot = Arc::new(Mutex::new(Some(Arc::new([200u8, 30, 30, 255].repeat((w * h) as usize)))));
        let (_tx, rx) = std::sync::mpsc::channel();
        let sender = NetSend::start(Proto::Omt, "TakeDeckPruefung", w, h, 25.0, slot, rx).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let found = find_sources(Proto::Omt).unwrap();
        let name = found.iter().find(|n| n.contains("TakeDeckPruefung")).cloned();
        let name = name.unwrap_or_else(|| panic!("Sender nicht gefunden: {found:?} / {}", sender.state.lock().unwrap()));
        let r = NetRecv::start(Proto::Omt, &name);
        let until = Instant::now() + Duration::from_secs(10);
        while r.seq.load(Ordering::Relaxed) == 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        let frame = r.slot.lock().unwrap().clone().expect("kein Bild empfangen");
        let mid = ((feed_h() / 2 * feed_w() + feed_w() / 2) * 4) as usize;
        let px = &frame[mid..mid + 3];
        assert!(px[0] > 150 && px[1] < 80 && px[2] < 80, "Farbe {px:?}");
        drop(r);
        drop(sender);
    }

    /// Receives the outputs of a running TakeDeck started with the test settings
    /// (output "LMTEST A" = broadcast, "LMTEST B" = lower third with transparency). Run with --ignored.
    #[test]
    #[ignore]
    fn takedeck_outputs_arrive() {
        let until = Instant::now() + Duration::from_secs(20);
        let mut found = Vec::new();
        while Instant::now() < until && found.len() < 2 {
            found = find_sources(Proto::Omt).unwrap().into_iter().filter(|n| n.contains("LMTEST")).collect();
        }
        assert_eq!(found.len(), 2, "{found:?}");
        for name in found {
            let r = NetRecv::start(Proto::Omt, &name);
            let until = Instant::now() + Duration::from_secs(10);
            while r.seq.load(Ordering::Relaxed) < 5 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
            let f = r.slot.lock().unwrap().clone().expect("kein Bild");
            let px: Vec<&[u8]> = f.chunks_exact(4).collect();
            let bright = px.iter().filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 150).count();
            let clear = px.iter().filter(|p| p[3] == 0).count();
            let solid = px.iter().filter(|p| p[3] == 255).count();
            println!("{name}: hell {bright}, durchsichtig {clear}, deckend {solid}");
            if name.contains("LMTEST A") {
                assert!(bright > px.len() / 4, "Sendung zu dunkel");
                assert_eq!(clear, 0);
            } else {
                // a lower third: mostly see-through, the band itself solid
                assert!(clear > px.len() / 2, "zu wenig durchsichtig: {clear}");
                assert!(solid > 1000, "Bauchbinde fehlt: {solid}");
            }
            drop(r);
        }
    }

    /// A sound output sent on its own (no picture) arrives with its sound.
    #[test]
    fn omt_sound_only() {
        if available(Proto::Omt).is_err() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let sender = NetSend::start(Proto::Omt, "TakeDeckTonPruefung", 0, 0, 25.0, Arc::new(Mutex::new(None)), rx).unwrap();
        let feeding = std::thread::spawn(move || {
            for _ in 0..600 {
                if tx.send(vec![0.3f32; 1920]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        std::thread::sleep(Duration::from_millis(1500));
        let found = find_sources(Proto::Omt).unwrap();
        let name = found.iter().find(|n| n.contains("TakeDeckTonPruefung")).cloned().unwrap_or_else(|| panic!("nicht gefunden: {found:?}"));
        let r = NetRecv::start(Proto::Omt, &name);
        let until = Instant::now() + Duration::from_secs(10);
        let mut peak = 0f32;
        while Instant::now() < until && peak < 0.2 {
            std::thread::sleep(Duration::from_millis(100));
            peak = r.audio.lock().unwrap().iter().fold(0f32, |m, v| m.max(v.abs()));
        }
        assert!(peak > 0.2, "kein Ton angekommen ({peak}) · {}", sender.state.lock().unwrap());
        drop(r);
        drop(sender);
        drop(feeding);
    }
}
