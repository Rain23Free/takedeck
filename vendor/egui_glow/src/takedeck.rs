//! TakeDeck additions: colour looks per texture (drawn by the graphics card) and
//! output pictures that are rendered away from the screen and read back without waiting.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use glow::HasContext as _;

/// Colour correction, key and LUT of one texture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    /// Degrees.
    pub hue: f32,
    pub sharpen: f32,
    /// Shadows, mid tones, highlights: red-green-blue shift (-1..1).
    pub balance: [[f32; 3]; 3],
    /// Colour that becomes see-through.
    pub key: Option<[f32; 3]>,
    pub key_amount: f32,
    pub key_soft: f32,
    pub key_spill: f32,
    /// Dark parts become see-through (0 = off).
    pub luma: f32,
    /// Number of a LUT given to `set_lut` (0 = none) and how strong it is (0..1).
    pub lut: u64,
    pub lut_amount: f32,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            hue: 0.0,
            sharpen: 0.0,
            balance: [[0.0; 3]; 3],
            key: None,
            key_amount: 0.3,
            key_soft: 0.08,
            key_spill: 0.5,
            luma: 0.0,
            lut: 0,
            lut_amount: 1.0,
        }
    }
}

/// A colour table: `size`³ RGB values (red changes fastest), 0..1.
pub struct Lut {
    pub size: u32,
    pub data: Vec<f32>,
}

fn looks() -> &'static Mutex<HashMap<egui::TextureId, Look>> {
    static L: OnceLock<Mutex<HashMap<egui::TextureId, Look>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

fn luts() -> &'static Mutex<HashMap<u64, Arc<Lut>>> {
    static L: OnceLock<Mutex<HashMap<u64, Arc<Lut>>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// Replaces all looks (textures not named are drawn unchanged).
pub fn set_looks(all: HashMap<egui::TextureId, Look>) {
    *looks().lock().unwrap() = all;
}

pub(crate) fn look_of(id: egui::TextureId) -> Option<Look> {
    looks().lock().unwrap().get(&id).copied()
}

pub fn set_lut(id: u64, lut: Lut) {
    luts().lock().unwrap().insert(id, Arc::new(lut));
}

pub(crate) struct LookUniforms {
    on: Option<glow::UniformLocation>,
    bcsg: Option<glow::UniformLocation>,
    misc: Option<glow::UniformLocation>,
    bal: [Option<glow::UniformLocation>; 3],
    key: Option<glow::UniformLocation>,
    key2: Option<glow::UniformLocation>,
    lut: Option<glow::UniformLocation>,
    lut_tex: Mutex<HashMap<u64, (glow::Texture, u32)>>,
}

impl LookUniforms {
    pub unsafe fn new(gl: &glow::Context, program: glow::Program) -> Self {
        let u = |n: &str| unsafe { gl.get_uniform_location(program, n) };
        LookUniforms {
            on: u("u_look"),
            bcsg: u("u_bcsg"),
            misc: u("u_misc"),
            bal: [u("u_shadow"), u("u_mid"), u("u_high")],
            key: u("u_key"),
            key2: u("u_key2"),
            lut: u("u_lut"),
            lut_tex: Default::default(),
        }
    }

    /// After `use_program`: no look, colour table on its own texture unit.
    pub unsafe fn reset(&self, gl: &glow::Context) {
        unsafe {
            gl.uniform_1_i32(self.on.as_ref(), 0);
            gl.uniform_1_i32(self.lut.as_ref(), 1);
        }
    }

    /// Sets the look for the next draw; returns whether it must be switched off afterwards.
    pub unsafe fn apply(&self, gl: &glow::Context, id: egui::TextureId) -> bool {
        let Some(l) = look_of(id) else { return false };
        if self.on.is_none() {
            return false;
        }
        unsafe {
            let mut size = 0u32;
            if l.lut != 0 {
                let mut cache = self.lut_tex.lock().unwrap();
                let entry = cache.get(&l.lut).copied().or_else(|| {
                    let lut = luts().lock().unwrap().get(&l.lut).cloned()?;
                    let tex = gl.create_texture().ok()?;
                    gl.active_texture(glow::TEXTURE1);
                    gl.bind_texture(glow::TEXTURE_3D, Some(tex));
                    for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                        gl.tex_parameter_i32(glow::TEXTURE_3D, p, glow::LINEAR as i32);
                    }
                    for p in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T, glow::TEXTURE_WRAP_R] {
                        gl.tex_parameter_i32(glow::TEXTURE_3D, p, glow::CLAMP_TO_EDGE as i32);
                    }
                    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                    let n = lut.size as i32;
                    gl.tex_image_3d(
                        glow::TEXTURE_3D,
                        0,
                        glow::RGB16F as i32,
                        n,
                        n,
                        n,
                        0,
                        glow::RGB,
                        glow::FLOAT,
                        glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&lut.data))),
                    );
                    gl.active_texture(glow::TEXTURE0);
                    cache.insert(l.lut, (tex, lut.size));
                    Some((tex, lut.size))
                });
                if let Some((tex, n)) = entry {
                    size = n;
                    gl.active_texture(glow::TEXTURE1);
                    gl.bind_texture(glow::TEXTURE_3D, Some(tex));
                    gl.active_texture(glow::TEXTURE0);
                }
            }
            gl.uniform_1_i32(self.on.as_ref(), 1);
            gl.uniform_4_f32(self.bcsg.as_ref(), l.brightness, l.contrast, l.saturation, 1.0 / l.gamma.clamp(0.05, 20.0));
            gl.uniform_4_f32(self.misc.as_ref(), l.hue.to_radians(), l.sharpen, size as f32, l.lut_amount);
            for k in 0..3 {
                gl.uniform_3_f32(self.bal[k].as_ref(), l.balance[k][0], l.balance[k][1], l.balance[k][2]);
            }
            let kc = l.key.unwrap_or([0.0; 3]);
            gl.uniform_4_f32(self.key.as_ref(), kc[0], kc[1], kc[2], l.key_amount);
            gl.uniform_4_f32(self.key2.as_ref(), l.key_soft.max(0.002), l.key_spill, if l.key.is_some() { 1.0 } else { 0.0 }, l.luma);
        }
        true
    }

    pub unsafe fn off(&self, gl: &glow::Context) {
        unsafe { gl.uniform_1_i32(self.on.as_ref(), 0) };
    }
}

// ------------------------------------------------------------------ output pictures

const RING: usize = 5;

struct Gl {
    fbo: [glow::Framebuffer; 2],
    tex: [glow::Texture; 2],
    pbo: [glow::Buffer; RING],
    fence: [Option<glow::Fence>; RING],
    /// Where the buffers are permanently visible in memory (null: must be mapped each time).
    ptr: [*mut u8; RING],
    /// Somebody is still copying from the buffer.
    busy: [Arc<AtomicBool>; RING],
    next: usize,
}

/// A finished picture (top row first, premultiplied). `into_vec` may be called on another thread.
pub struct Shot {
    data: Result<Vec<u8>, (*const u8, usize)>,
    busy: Option<Arc<AtomicBool>>,
}

// SAFETY: the buffer stays mapped as long as `busy` is set.
unsafe impl Send for Shot {}

impl Shot {
    pub fn into_vec(mut self) -> Vec<u8> {
        match std::mem::replace(&mut self.data, Ok(Vec::new())) {
            Ok(v) => v,
            // SAFETY: see above
            Err((p, n)) => unsafe { std::slice::from_raw_parts(p, n) }.to_vec(),
        }
    }
}

impl Drop for Shot {
    fn drop(&mut self) {
        if let Some(b) = &self.busy {
            b.store(false, Ordering::Release);
        }
    }
}

// SAFETY: the handles are only ever used on the thread that owns the GL context.
unsafe impl Send for Gl {}

/// GL objects of dropped targets; deleted the next time a picture is rendered.
fn trash() -> &'static Mutex<Vec<Gl>> {
    static T: OnceLock<Mutex<Vec<Gl>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// A picture of fixed size rendered again and again, read back a little later without stalling.
pub struct OffTarget {
    pub w: u32,
    pub h: u32,
    gl: Option<Gl>,
}

impl Drop for OffTarget {
    fn drop(&mut self) {
        if let Some(g) = self.gl.take() {
            trash().lock().unwrap().push(g);
        }
    }
}

impl OffTarget {
    pub fn new(w: u32, h: u32) -> Self {
        OffTarget { w, h, gl: None }
    }

    unsafe fn create(&self, gl: &glow::Context) -> Result<Gl, String> {
        unsafe {
            let mut fbo = Vec::new();
            let mut tex = Vec::new();
            for _ in 0..2 {
                let t = gl.create_texture()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as _, self.w as _, self.h as _, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                let f = gl.create_framebuffer()?;
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t), 0);
                fbo.push(f);
                tex.push(t);
            }
            let v = gl.version();
            let steady = !v.is_embedded && (v.major, v.minor) >= (4, 4);
            let size = (self.w * self.h * 4) as i32;
            let mut pbo = Vec::new();
            let mut ptr = [std::ptr::null_mut(); RING];
            for p in &mut ptr {
                let b = gl.create_buffer()?;
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(b));
                if steady {
                    let f = glow::MAP_READ_BIT | glow::MAP_PERSISTENT_BIT | glow::MAP_COHERENT_BIT;
                    gl.buffer_storage(glow::PIXEL_PACK_BUFFER, size, None, f | glow::CLIENT_STORAGE_BIT);
                    *p = gl.map_buffer_range(glow::PIXEL_PACK_BUFFER, 0, size, f);
                } else {
                    gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, size, glow::STREAM_READ);
                }
                pbo.push(b);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            Ok(Gl { fbo: [fbo[0], fbo[1]], tex: [tex[0], tex[1]], pbo: std::array::from_fn(|k| pbo[k]), fence: [None; RING], ptr, busy: Default::default(), next: 0 })
        }
    }

    /// Pictures the graphics card has finished (oldest first). `wait`: also fetch slot `next`, waiting for it.
    unsafe fn collect(&mut self, gl: &glow::Context, wait: bool, out: &mut dyn FnMut(Shot)) {
        let size = (self.w * self.h * 4) as usize;
        let Some(g) = &mut self.gl else { return };
        for k in 0..RING {
            let i = (g.next + k) % RING;
            let Some(f) = g.fence[i] else { continue };
            unsafe {
                let timeout = if wait && k == 0 { 50_000_000 } else { 0 };
                let st = gl.client_wait_sync(f, glow::SYNC_FLUSH_COMMANDS_BIT, timeout);
                if st != glow::ALREADY_SIGNALED && st != glow::CONDITION_SATISFIED {
                    if !(wait && k == 0) {
                        break; // later ones are not ready either
                    }
                    // the slot is needed: give this picture up
                    gl.delete_sync(f);
                    g.fence[i] = None;
                    continue;
                }
                gl.delete_sync(f);
                g.fence[i] = None;
                if !g.ptr[i].is_null() {
                    g.busy[i].store(true, Ordering::Release);
                    out(Shot { data: Err((g.ptr[i], size)), busy: Some(g.busy[i].clone()) });
                    continue;
                }
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(g.pbo[i]));
                let p = gl.map_buffer_range(glow::PIXEL_PACK_BUFFER, 0, size as i32, glow::MAP_READ_BIT);
                if !p.is_null() {
                    let v = std::slice::from_raw_parts(p, size).to_vec();
                    gl.unmap_buffer(glow::PIXEL_PACK_BUFFER);
                    out(Shot { data: Ok(v), busy: None });
                }
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            }
        }
    }
}

impl crate::Painter {
    /// Hands over finished pictures of `t` (top row first, premultiplied) and, with `prims`, starts the next one.
    /// Call from inside a paint callback; the screen is bound again afterwards.
    pub fn render_target(&self, t: &mut OffTarget, pixels_per_point: f32, prims: Option<&[egui::ClippedPrimitive]>, clear_color: [f32; 4], out: &mut dyn FnMut(Shot)) {
        let gl = self.gl().clone();
        let (w, h) = (t.w, t.h);
        if w == 0 || h == 0 {
            return;
        }
        unsafe {
            let mut old = trash().lock().unwrap();
            let (wait, free): (Vec<Gl>, Vec<Gl>) = old.drain(..).partition(|g| g.busy.iter().any(|b| b.load(Ordering::Acquire)));
            *old = wait;
            drop(old);
            for g in free {
                for f in g.fence.into_iter().flatten() {
                    gl.delete_sync(f);
                }
                for k in 0..2 {
                    gl.delete_framebuffer(g.fbo[k]);
                    gl.delete_texture(g.tex[k]);
                }
                for b in g.pbo {
                    gl.delete_buffer(b);
                }
            }
            t.collect(&gl, false, out);
            let Some(prims) = prims else { return };
            if t.gl.is_none() {
                match t.create(&gl) {
                    Ok(g) => t.gl = Some(g),
                    Err(e) => {
                        log::error!("output picture: {e}");
                        gl.bind_framebuffer(glow::FRAMEBUFFER, self.intermediate_fbo());
                        return;
                    }
                }
            }
            // the ring is full (graphics card far behind): wait for the oldest one
            if t.gl.as_ref().is_some_and(|g| g.fence[g.next].is_some()) {
                t.collect(&gl, true, out);
            }
            let Some(g) = &mut t.gl else { return };
            // still being copied (very rare): wait a moment, otherwise leave this picture out
            let until = std::time::Instant::now() + std::time::Duration::from_millis(10);
            while g.busy[g.next].load(Ordering::Acquire) {
                if std::time::Instant::now() > until {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, self.intermediate_fbo());
                    return;
                }
                std::thread::yield_now();
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(g.fbo[0]));
            self.paint_into([w, h], pixels_per_point, prims, clear_color);
            // copy upside down (OpenGL counts rows from the bottom)
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(g.fbo[0]));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(g.fbo[1]));
            gl.blit_framebuffer(0, 0, w as i32, h as i32, 0, h as i32, w as i32, 0, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(g.fbo[1]));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(g.pbo[g.next]));
            gl.read_pixels(0, 0, w as _, h as _, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::BufferOffset(0));
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            g.fence[g.next] = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok();
            gl.flush();
            g.next = (g.next + 1) % RING;
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.intermediate_fbo());
        }
    }
}
