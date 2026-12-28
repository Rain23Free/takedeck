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

/// One way out of the graphics card: a texture of the wanted form and a ring of buffers.
struct Gl {
    w: u32,
    h: u32,
    fbo: glow::Framebuffer,
    tex: glow::Texture,
    pbo: [glow::Buffer; RING],
    fence: [Option<glow::Fence>; RING],
    /// Where the buffers are permanently visible in memory (null: must be mapped each time).
    ptr: [*mut u8; RING],
    /// Somebody is still copying from the buffer.
    busy: [Arc<AtomicBool>; RING],
    next: usize,
}

/// Turns the picture into video form (NV12, BT.709, limited range) on the graphics card:
/// less than half the data to fetch, and nothing left to convert for the encoders.
struct Pack {
    program: glow::Program,
    vao: glow::VertexArray,
    height: Option<glow::UniformLocation>,
    back: glow::Program,
    back_size: Option<glow::UniformLocation>,
    back_at: Option<glow::UniformLocation>,
    fbo: glow::Framebuffer,
    /// Textures that hold incoming video pictures for a moment, by size.
    inlet: Mutex<HashMap<[usize; 2], glow::Texture>>,
}

static PACK: Mutex<Option<Pack>> = Mutex::new(None);
static PACK_OK: AtomicBool = AtomicBool::new(false);

const PACK_VERT: &str = "#version 330
void main() { gl_Position = vec4(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0, 0.0, 1.0); }";

const PACK_FRAG: &str = "#version 330
uniform sampler2D u_pic;
uniform int u_h;
out vec4 o;
vec3 at(int x, int y) { return texelFetch(u_pic, ivec2(x, u_h - 1 - y), 0).rgb; }
float luma(vec3 c) { return (16.0 + 219.0 * dot(c, vec3(0.2126, 0.7152, 0.0722))) / 255.0; }
vec2 chroma(int x, int y) {
    vec3 c = (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) * 0.25;
    float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
    return (128.0 + 224.0 * vec2((c.b - l) / 1.8556, (c.r - l) / 1.5748)) / 255.0;
}
void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
    int x = p.x * 4;
    if (p.y < u_h) o = vec4(luma(at(x, p.y)), luma(at(x + 1, p.y)), luma(at(x + 2, p.y)), luma(at(x + 3, p.y)));
    else { int y = (p.y - u_h) * 2; o = vec4(chroma(x, y), chroma(x + 2, y)); }
}";

/// The way back: video form (NV12, BT.709, limited range) to ordinary pixels; bars stay see-through.
const BACK_FRAG: &str = "#version 330
uniform sampler2D u_pic;
uniform ivec2 u_size;
uniform ivec2 u_at;
out vec4 o;
float part(vec4 v, int k) { return k == 0 ? v.r : k == 1 ? v.g : k == 2 ? v.b : v.a; }
vec2 uv(int x, int y) {
    x = clamp(x, 0, u_size.x / 2 - 1);
    y = clamp(y, 0, u_size.y / 2 - 1);
    vec4 v = texelFetch(u_pic, ivec2(x / 2, u_size.y + y), 0);
    return (x & 1) == 0 ? v.rg : v.ba;
}
void main() {
    ivec2 p = ivec2(gl_FragCoord.xy) - u_at;
    if (p.x < 0 || p.y < 0 || p.x >= u_size.x || p.y >= u_size.y) { o = vec4(0.0); return; }
    float l = (part(texelFetch(u_pic, ivec2(p.x / 4, p.y), 0), p.x & 3) * 255.0 - 16.0) / 219.0;
    int cx = p.x >> 1;
    float fx = float(p.x & 1) * 0.5;
    int cy = (p.y & 1) == 1 ? p.y >> 1 : (p.y >> 1) - 1;
    float fy = (p.y & 1) == 1 ? 0.25 : 0.75;
    vec2 c = mix(mix(uv(cx, cy), uv(cx + 1, cy), fx), mix(uv(cx, cy + 1), uv(cx + 1, cy + 1), fx), fy);
    c = (c * 255.0 - 128.0) / 224.0;
    float r = l + 1.5748 * c.y;
    float b = l + 1.8556 * c.x;
    o = vec4(clamp(vec3(r, (l - 0.2126 * r - 0.0722 * b) / 0.7152, b), 0.0, 1.0), 1.0);
}";

/// A picture in video form, wrapped so that it can travel like any other; to be put on a texture of `whole`.
pub fn wrap_video(bytes: Vec<egui::Color32>, w: usize, h: usize, whole: [usize; 2]) -> egui::ColorImage {
    egui::ColorImage::new([w / 4, h * 3 / 2], bytes).with_source_size(egui::vec2(-(whole[0] as f32), -(whole[1] as f32)))
}

/// Size of the texture a wrapped video picture belongs on.
pub fn wrapped(img: &egui::ColorImage) -> Option<[usize; 2]> {
    (img.source_size.x < 0.0).then(|| [-img.source_size.x as usize, -img.source_size.y as usize])
}

impl crate::Painter {
    /// Puts a wrapped video picture on its texture; the graphics card converts it.
    pub(crate) unsafe fn unwrap_video(&self, target: glow::Texture, img: &Arc<egui::ColorImage>, whole: [usize; 2]) {
        let gl = self.gl();
        let lock = PACK.lock().unwrap();
        let Some(p) = lock.as_ref() else { return };
        let [tw, th] = img.size;
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            let mut inlet = p.inlet.lock().unwrap();
            if inlet.len() > 12 {
                for (_, t) in inlet.drain() {
                    gl.delete_texture(t);
                }
            }
            let tex = match inlet.get(&img.size) {
                Some(t) => *t,
                None => {
                    let Ok(t) = gl.create_texture() else { return };
                    gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as _, tw as _, th as _, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                    inlet.insert(img.size, t);
                    t
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            let way = staged(img);
            if way.is_some() {
                gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, way);
            }
            let from = match way {
                Some(_) => glow::PixelUnpackData::BufferOffset(0),
                None => glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(img.pixels.as_ref()))),
            };
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, tw as _, th as _, glow::RGBA, glow::UNSIGNED_BYTE, from);
            if let Some(b) = way {
                gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
                leaving(gl, b);
            }
            let (w, h) = (tw * 4, th * 2 / 3);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(p.fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(target), 0);
            gl.viewport(0, 0, whole[0] as i32, whole[1] as i32);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::FRAMEBUFFER_SRGB);
            gl.use_program(Some(p.back));
            gl.uniform_2_i32(p.back_size.as_ref(), w as i32, h as i32);
            gl.uniform_2_i32(p.back_at.as_ref(), (whole[0] as i32 - w as i32) / 2, (whole[1] as i32 - h as i32) / 2);
            gl.bind_vertex_array(Some(p.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.intermediate_fbo());
            gl.bind_texture(glow::TEXTURE_2D, Some(target));
        }
    }
}

/// Prepares the conversion once at the start; without it everything runs as before.
pub fn init(gl: &glow::Context) {
    // SAFETY: called on the thread that owns the GL context
    unsafe {
        let build = |frag: &str| -> Result<glow::Program, String> {
            let program = gl.create_program()?;
            let mut parts = Vec::new();
            for (kind, src) in [(glow::VERTEX_SHADER, PACK_VERT), (glow::FRAGMENT_SHADER, frag)] {
                let sh = gl.create_shader(kind)?;
                gl.shader_source(sh, src);
                gl.compile_shader(sh);
                if !gl.get_shader_compile_status(sh) {
                    return Err(gl.get_shader_info_log(sh));
                }
                gl.attach_shader(program, sh);
                parts.push(sh);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(gl.get_program_info_log(program));
            }
            for sh in parts {
                gl.detach_shader(program, sh);
                gl.delete_shader(sh);
            }
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_pic").as_ref(), 0);
            gl.use_program(None);
            Ok(program)
        };
        let made = (|| -> Result<Pack, String> {
            let program = build(PACK_FRAG)?;
            let back = build(BACK_FRAG)?;
            Ok(Pack {
                program,
                vao: gl.create_vertex_array()?,
                height: gl.get_uniform_location(program, "u_h"),
                back,
                back_size: gl.get_uniform_location(back, "u_size"),
                back_at: gl.get_uniform_location(back, "u_at"),
                fbo: gl.create_framebuffer()?,
                inlet: Default::default(),
            })
        })();
        match made {
            Ok(p) => {
                *PACK.lock().unwrap() = Some(p);
                PACK_OK.store(true, Ordering::Release);
            }
            Err(e) => log::warn!("video form on the graphics card: {e}"),
        }
    }
}

/// Can pictures of this size be had in video form?
pub fn video_form(w: u32, h: u32) -> bool {
    PACK_OK.load(Ordering::Acquire) && w % 4 == 0 && h % 2 == 0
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
    /// Drawn into this one …
    pic: Option<(glow::Framebuffer, glow::Texture)>,
    /// … and fetched from these: ordinary (RGBA) and in video form (NV12).
    outs: [Option<Gl>; 2],
}

/// Which forms are wanted / which form a picture has.
pub const RGBA: usize = 0;
pub const NV12: usize = 1;

impl Drop for OffTarget {
    fn drop(&mut self) {
        let mut t = trash().lock().unwrap();
        t.extend(self.outs.iter_mut().filter_map(Option::take));
        if let Some(p) = self.pic.take() {
            old_pics().lock().unwrap().push(p);
        }
    }
}

fn old_pics() -> &'static Mutex<Vec<(glow::Framebuffer, glow::Texture)>> {
    static T: OnceLock<Mutex<Vec<(glow::Framebuffer, glow::Texture)>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

unsafe fn canvas(gl: &glow::Context, w: u32, h: u32) -> Result<(glow::Framebuffer, glow::Texture), String> {
    unsafe {
        let t = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as _, w as _, h as _, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        let f = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t), 0);
        Ok((f, t))
    }
}

impl Gl {
    unsafe fn new(gl: &glow::Context, w: u32, h: u32) -> Result<Gl, String> {
        unsafe {
            let (fbo, tex) = canvas(gl, w, h)?;
            let v = gl.version();
            // eframe asks for 3.3; the drivers offer this as an extension all the same
            let steady = !v.is_embedded && ((v.major, v.minor) >= (4, 4) || gl.supported_extensions().contains("GL_ARB_buffer_storage"));
            let size = (w * h * 4) as i32;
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
            Ok(Gl { w, h, fbo, tex, pbo: std::array::from_fn(|k| pbo[k]), fence: [None; RING], ptr, busy: Default::default(), next: 0 })
        }
    }

    /// Pictures the graphics card has finished (oldest first). `wait`: also fetch slot `next`, waiting for it.
    unsafe fn collect(&mut self, gl: &glow::Context, wait: bool, out: &mut dyn FnMut(Shot)) {
        let size = (self.w * self.h * 4) as usize;
        let g = self;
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

    /// Starts fetching what is in the texture.
    unsafe fn read(&mut self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.fbo));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.pbo[self.next]));
            gl.read_pixels(0, 0, self.w as _, self.h as _, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::BufferOffset(0));
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            self.fence[self.next] = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok();
        }
        self.next = (self.next + 1) % RING;
    }
}

impl OffTarget {
    pub fn new(w: u32, h: u32) -> Self {
        OffTarget { w, h, pic: None, outs: [None, None] }
    }
}

impl crate::Painter {
    /// Hands over finished pictures of `t` (top row first, premultiplied) and, with `prims`, starts the next one
    /// in the forms of `want` (`RGBA`, `NV12`).
    /// Call from inside a paint callback; the screen is bound again afterwards.
    pub fn render_target(&self, t: &mut OffTarget, pixels_per_point: f32, prims: Option<&[egui::ClippedPrimitive]>, clear_color: [f32; 4], want: [bool; 2], out: &mut dyn FnMut(usize, Shot)) {
        let gl = self.gl().clone();
        let (w, h) = (t.w, t.h);
        if w == 0 || h == 0 {
            return;
        }
        // SAFETY: runs inside a paint callback, on the thread that owns the GL context
        unsafe {
            for (f, x) in old_pics().lock().unwrap().drain(..) {
                gl.delete_framebuffer(f);
                gl.delete_texture(x);
            }
            let mut old = trash().lock().unwrap();
            let (wait, free): (Vec<Gl>, Vec<Gl>) = old.drain(..).partition(|g| g.busy.iter().any(|b| b.load(Ordering::Acquire)));
            *old = wait;
            for g in free {
                for f in g.fence.into_iter().flatten() {
                    gl.delete_sync(f);
                }
                gl.delete_framebuffer(g.fbo);
                gl.delete_texture(g.tex);
                for b in g.pbo {
                    gl.delete_buffer(b);
                }
            }
            for k in [RGBA, NV12] {
                if let Some(g) = &mut t.outs[k] {
                    g.collect(&gl, false, &mut |s| out(k, s));
                    if !want[k] && g.fence.iter().all(Option::is_none) {
                        old.extend(t.outs[k].take());
                    }
                }
            }
            drop(old);
            let Some(prims) = prims else { return };
            let screen = || gl.bind_framebuffer(glow::FRAMEBUFFER, self.intermediate_fbo());
            if t.pic.is_none() {
                match canvas(&gl, w, h) {
                    Ok(p) => t.pic = Some(p),
                    Err(e) => {
                        log::error!("output picture: {e}");
                        return screen();
                    }
                }
            }
            let Some((fbo, tex)) = t.pic else { return };
            let mut drawn = false;
            for k in [RGBA, NV12] {
                if !want[k] {
                    continue;
                }
                if t.outs[k].is_none() {
                    let (rw, rh) = if k == NV12 { (w / 4, h * 3 / 2) } else { (w, h) };
                    match Gl::new(&gl, rw, rh) {
                        Ok(g) => t.outs[k] = Some(g),
                        Err(e) => log::error!("output picture: {e}"),
                    }
                }
                let Some(g) = &mut t.outs[k] else { continue };
                // the ring is full (graphics card far behind): wait for the oldest one
                if g.fence[g.next].is_some() {
                    g.collect(&gl, true, &mut |s| out(k, s));
                }
                // still being copied (very rare): wait a moment, otherwise leave this picture out
                let until = std::time::Instant::now() + std::time::Duration::from_millis(10);
                while g.busy[g.next].load(Ordering::Acquire) && std::time::Instant::now() < until {
                    std::thread::yield_now();
                }
                if g.busy[g.next].load(Ordering::Acquire) {
                    continue;
                }
                if !drawn {
                    drawn = true;
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                    self.paint_into([w, h], pixels_per_point, prims, clear_color);
                }
                gl.disable(glow::SCISSOR_TEST);
                if k == RGBA {
                    // copy upside down (OpenGL counts rows from the bottom)
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(g.fbo));
                    gl.blit_framebuffer(0, 0, w as i32, h as i32, 0, h as i32, w as i32, 0, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                } else if let Some(p) = PACK.lock().unwrap().as_ref() {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(g.fbo));
                    gl.viewport(0, 0, g.w as i32, g.h as i32);
                    gl.disable(glow::BLEND);
                    gl.disable(glow::FRAMEBUFFER_SRGB);
                    gl.use_program(Some(p.program));
                    gl.uniform_1_i32(p.height.as_ref(), h as i32);
                    gl.active_texture(glow::TEXTURE0);
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                    gl.bind_vertex_array(Some(p.vao));
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                    gl.bind_vertex_array(None);
                }
                g.read(&gl);
            }
            gl.flush();
            screen();
        }
    }
}

// ------------------------------------------------------------------ pictures on their way in

/// Memory of the graphics driver that any thread may fill; the drawing thread then only has to
/// say "take it from there" instead of copying megabytes itself.
struct Way {
    buf: glow::Buffer,
    ptr: *mut u8,
    size: usize,
    state: WayState,
    used: u64,
}

enum WayState {
    Free,
    /// Filled with this picture (somebody may be filling it right now).
    Full(std::sync::Weak<egui::ColorImage>),
    /// The graphics card is fetching it.
    Leaving(Option<glow::Fence>),
}

// SAFETY: GL handles are only used on the drawing thread; `ptr` is only written by the thread that took the entry.
unsafe impl Send for Way {}

#[derive(Default)]
struct Ways {
    list: Vec<Way>,
    /// Sizes somebody would have needed.
    wanted: Vec<usize>,
    round: u64,
}

fn ways() -> &'static Mutex<Ways> {
    static W: OnceLock<Mutex<Ways>> = OnceLock::new();
    W.get_or_init(Default::default)
}

const WAY_MIN: usize = 500_000;
const WAY_LIMIT: usize = 700_000_000;

/// Copies a picture that will soon be shown to the graphics driver ahead of time. Call it on the thread
/// that made the picture. If there is no room it simply goes the ordinary way.
pub fn stage(img: &Arc<egui::ColorImage>) {
    let data: &[u8] = bytemuck::cast_slice(img.pixels.as_ref());
    if data.len() < WAY_MIN {
        return;
    }
    let ptr = {
        let mut w = ways().lock().unwrap();
        let round = w.round;
        match w.list.iter_mut().find(|x| x.size == data.len() && matches!(x.state, WayState::Free)) {
            Some(x) => {
                x.state = WayState::Full(Arc::downgrade(img));
                x.used = round;
                x.ptr
            }
            None => {
                if w.wanted.len() < 8 {
                    w.wanted.push(data.len());
                }
                return;
            }
        }
    };
    // SAFETY: the entry is ours as long as `img` lives, and we hold it
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
}

/// Once per drawing: buffers whose picture is through or was never shown become free, missing ones are made.
pub(crate) unsafe fn tidy_ways(gl: &glow::Context) {
    let mut w = ways().lock().unwrap();
    w.round += 1;
    let round = w.round;
    unsafe {
        for x in &mut w.list {
            match &mut x.state {
                WayState::Full(i) if i.strong_count() == 0 => x.state = WayState::Free,
                WayState::Leaving(f) => {
                    let done = f.is_none_or(|f| {
                        let s = gl.client_wait_sync(f, 0, 0);
                        s == glow::ALREADY_SIGNALED || s == glow::CONDITION_SATISFIED
                    });
                    if done {
                        if let Some(f) = f.take() {
                            gl.delete_sync(f);
                        }
                        x.state = WayState::Free;
                    }
                }
                _ => {}
            }
        }
        // not needed for a long time (about 20 seconds)
        w.list.retain(|x| {
            let old = matches!(x.state, WayState::Free) && round - x.used > 1000;
            if old {
                gl.delete_buffer(x.buf);
            }
            !old
        });
        let wanted = std::mem::take(&mut w.wanted);
        if wanted.is_empty() {
            return;
        }
        let v = gl.version();
        if v.is_embedded || !((v.major, v.minor) >= (4, 4) || gl.supported_extensions().contains("GL_ARB_buffer_storage")) {
            return;
        }
        for size in wanted.into_iter().take(2) {
            if w.list.iter().map(|x| x.size).sum::<usize>() + size > WAY_LIMIT {
                return;
            }
            let Ok(buf) = gl.create_buffer() else { return };
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(buf));
            let f = glow::MAP_WRITE_BIT | glow::MAP_PERSISTENT_BIT | glow::MAP_COHERENT_BIT;
            gl.buffer_storage(glow::PIXEL_UNPACK_BUFFER, size as i32, None, f);
            let ptr = gl.map_buffer_range(glow::PIXEL_UNPACK_BUFFER, 0, size as i32, f);
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            if ptr.is_null() {
                gl.delete_buffer(buf);
                return;
            }
            w.list.push(Way { buf, ptr, size, state: WayState::Free, used: round });
        }
    }
}

/// The buffer in which this picture already lies.
pub(crate) fn staged(img: &Arc<egui::ColorImage>) -> Option<glow::Buffer> {
    let w = ways().lock().unwrap();
    w.list.iter().find(|x| matches!(&x.state, WayState::Full(i) if std::ptr::eq(i.as_ptr(), Arc::as_ptr(img)))).map(|x| x.buf)
}

/// The graphics card was told to fetch the picture from the buffer.
pub(crate) unsafe fn leaving(gl: &glow::Context, buf: glow::Buffer) {
    let f = unsafe { gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) }.ok();
    if let Some(x) = ways().lock().unwrap().list.iter_mut().find(|x| x.buf == buf) {
        x.state = WayState::Leaving(f);
    }
}
