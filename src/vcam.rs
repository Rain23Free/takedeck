//! Virtual camera: passes the picture to the free camera driver that OBS Studio installs, so
//! video-call programs can choose it as a camera. Only the documented shared memory of the
//! driver is used; nothing of the other program is included here.

use crate::media::{FrameSlot, InOrder};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct VCam {
    stop: Arc<AtomicBool>,
    pub state: Arc<Mutex<Result<String, String>>>,
}

impl VCam {
    pub fn start(w: u32, h: u32, fps: f32, slot: FrameSlot) -> VCam {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(Ok("startet …".to_string())));
        let (st, s2) = (stop.clone(), state.clone());
        std::thread::spawn(move || {
            if let Err(e) = run(w, h, fps, slot, &st, &s2) {
                *s2.lock().unwrap() = Err(e);
            }
        });
        VCam { stop, state }
    }
}

impl Drop for VCam {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// RGBA → NV12 (HD colours, video range).
fn to_nv12(px: &[u8], w: usize, h: usize, out: &mut [u8]) {
    let (luma, chroma) = out.split_at_mut(w * h);
    for (y, row) in luma.chunks_exact_mut(w).enumerate() {
        let src = &px[y * w * 4..(y + 1) * w * 4];
        for (d, p) in row.iter_mut().zip(src.chunks_exact(4)) {
            *d = (16 + ((47 * p[0] as i32 + 157 * p[1] as i32 + 16 * p[2] as i32 + 128) >> 8)) as u8;
        }
    }
    for (y, row) in chroma.chunks_exact_mut(w).enumerate().take(h / 2) {
        let (a, b) = (&px[y * 2 * w * 4..], &px[(y * 2 + 1) * w * 4..]);
        for (x, d) in row.chunks_exact_mut(2).enumerate() {
            let k = x * 8;
            let sum = |c: usize| a[k + c] as i32 + a[k + 4 + c] as i32 + b[k + c] as i32 + b[k + 4 + c] as i32;
            let (r, g, bl) = (sum(0), sum(1), sum(2));
            d[0] = (128 + ((-26 * r - 86 * g + 112 * bl + 512) >> 10)).clamp(0, 255) as u8;
            d[1] = (128 + ((112 * r - 102 * g - 10 * bl + 512) >> 10)).clamp(0, 255) as u8;
        }
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateFileMappingW(f: *mut c_void, sec: *mut c_void, prot: u32, hi: u32, lo: u32, name: *const u16) -> *mut c_void;
        pub fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
        pub fn MapViewOfFile(h: *mut c_void, access: u32, hi: u32, lo: u32, n: usize) -> *mut c_void;
        pub fn UnmapViewOfFile(p: *const c_void) -> i32;
        #[allow(clashing_extern_declarations)]
        pub fn CloseHandle(h: *mut c_void) -> i32;
    }
    #[link(name = "advapi32")]
    extern "system" {
        pub fn RegOpenKeyExW(k: *mut c_void, sub: *const u16, opt: u32, sam: u32, out: *mut *mut c_void) -> i32;
        pub fn RegCloseKey(k: *mut c_void) -> i32;
    }
    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
}

/// Is the camera driver there?
#[cfg(windows)]
pub fn installed() -> bool {
    let sub = win::wide("CLSID\\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}\\InprocServer32");
    let mut k = std::ptr::null_mut();
    // SAFETY: plain registry query; the key is closed again.
    unsafe {
        let root = 0x8000_0000u32 as i32 as isize as *mut std::ffi::c_void; // HKEY_CLASSES_ROOT
        let ok = win::RegOpenKeyExW(root, sub.as_ptr(), 0, 0x20019, &mut k) == 0;
        if ok {
            win::RegCloseKey(k);
        }
        ok
    }
}

#[cfg(not(windows))]
pub fn installed() -> bool {
    false
}

#[cfg(not(windows))]
fn run(_w: u32, _h: u32, _fps: f32, _slot: FrameSlot, _stop: &AtomicBool, _state: &Mutex<Result<String, String>>) -> Result<(), String> {
    Err("Die virtuelle Kamera gibt es bisher nur unter Windows.".into())
}

#[cfg(windows)]
fn run(w: u32, h: u32, fps: f32, slot: FrameSlot, stop: &AtomicBool, state: &Mutex<Result<String, String>>) -> Result<(), String> {
    use win::*;
    if !installed() {
        return Err("Es fehlt der Kamera-Treiber. Er kommt kostenlos mit OBS Studio (obsproject.com): einmal installieren, dann hier wieder einschalten.".into());
    }
    let name = wide("OBSVirtualCamVideo");
    const HEAD: usize = 80;
    let align = |n: usize| n.div_ceil(32) * 32;
    let (wu, hu) = (w as usize, h as usize);
    let frame = wu * hu * 3 / 2;
    let mut off = [0usize; 3];
    let mut size = align(HEAD);
    for o in &mut off {
        *o = size;
        size = align(size + frame + 32);
    }
    // SAFETY: the memory is created with `size` bytes and only written inside; it stays mapped until the end.
    unsafe {
        let used = OpenFileMappingW(4, 0, name.as_ptr());
        if !used.is_null() {
            CloseHandle(used);
            return Err("Die virtuelle Kamera wird gerade von einem anderen Programm benutzt. Dort ausschalten, dann hier wieder einschalten.".into());
        }
        let map = CreateFileMappingW(-1isize as *mut _, std::ptr::null_mut(), 4, 0, size as u32, name.as_ptr());
        if map.is_null() {
            return Err("Speicher für die virtuelle Kamera nicht verfügbar".into());
        }
        let p = MapViewOfFile(map, 0xF001F, 0, 0, size) as *mut u8;
        if p.is_null() {
            CloseHandle(map);
            return Err("Speicher für die virtuelle Kamera nicht verfügbar".into());
        }
        let put = |at: usize, v: u32| std::ptr::write_volatile(p.add(at) as *mut u32, v);
        // write index, read index, state (1 = starting), offsets, type, width, height, interval
        put(8, 1);
        for (k, o) in off.iter().enumerate() {
            put(12 + k * 4, *o as u32);
        }
        put(24, 0);
        put(28, w);
        put(32, h);
        std::ptr::write_volatile(p.add(40) as *mut u64, (10_000_000.0 / fps as f64) as u64);
        // ready converted from the graphics card where possible
        let twin = crate::media::video_twin(&slot, w, h);
        let ready = twin.is_some();
        let queue = InOrder::new(twin.unwrap_or(slot), if ready { frame } else { wu * hu * 4 });
        let start = Instant::now();
        let step = Duration::from_secs_f32(1.0 / fps.clamp(1.0, 120.0));
        let mut n = 0u32;
        *state.lock().unwrap() = Ok(format!("sendet {w}×{h} als „OBS Virtual Camera“"));
        let mut black = vec![0u8; frame];
        to_nv12(&[0u8, 0, 0, 255].repeat(wu * hu), wu, hu, &mut black);
        let mut last = std::sync::Arc::new(black);
        while !stop.load(Ordering::Relaxed) {
            if let Some(f) = queue.next(Instant::now() + step * 3) {
                last = f;
            }
            n = n.wrapping_add(1);
            put(0, n);
            let o = off[(n % 3) as usize];
            std::ptr::write_volatile(p.add(o) as *mut u64, start.elapsed().as_nanos() as u64);
            let to = std::slice::from_raw_parts_mut(p.add(o + 32), frame);
            if last.len() == frame {
                to.copy_from_slice(&last);
            } else {
                to_nv12(&last, wu, hu, to);
            }
            std::sync::atomic::fence(Ordering::SeqCst);
            put(4, n);
            put(8, 2);
        }
        put(8, 3); // stopping: programs show their own "no picture"
        std::thread::sleep(Duration::from_millis(100));
        UnmapViewOfFile(p as *const _);
        CloseHandle(map);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_for_the_camera() {
        let one = |c: [u8; 4]| {
            let px = c.repeat(4);
            let mut o = vec![0u8; 6];
            to_nv12(&px, 2, 2, &mut o);
            [o[0], o[4], o[5]]
        };
        assert_eq!(one([255, 255, 255, 255]), [235, 128, 128]);
        assert_eq!(one([0, 0, 0, 255]), [16, 128, 128]);
        let r = one([255, 0, 0, 255]);
        assert!((r[0] as i32 - 63).abs() <= 1 && (r[1] as i32 - 102).abs() <= 1 && (r[2] as i32 - 240).abs() <= 1, "{r:?}");
    }
}
