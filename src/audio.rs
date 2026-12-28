//! Sound: a mixing thread combines all sound sources in real time (48 kHz stereo),
//! measures their levels, plays the sum on the speakers/headphones (monitoring)
//! and hands the sound to recordings, livestreams and single tracks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub const RATE: u32 = 48000;

/// Number of extra sound buses (A–G) next to the sum.
pub const N_BUS: usize = 7;
pub const BUS_NAMES: [&str; N_BUS] = ["Bus A", "Bus B", "Bus C", "Bus D", "Bus E", "Bus F", "Bus G"];

/// Interleaved stereo samples (left, right, left, right …).
pub type AudioBuf = Arc<Mutex<VecDeque<f32>>>;

pub fn new_buf() -> AudioBuf {
    Arc::new(Mutex::new(VecDeque::new()))
}

/// Append samples, keeping at most `max_secs` of sound (older sound is dropped).
pub fn push_samples(buf: &AudioBuf, s: &[f32], max_secs: f32) {
    let mut q = buf.lock().unwrap();
    q.extend(s.iter().copied());
    let max = (RATE as f32 * 2.0 * max_secs) as usize;
    if q.len() > max {
        let extra = q.len() - max;
        q.drain(..extra);
    }
}

#[derive(Clone)]
pub enum StripSrc {
    /// Samples delivered by a player or device.
    Buf(AudioBuf),
    /// Sound of a file: waits complete and is taken exactly in step with the pictures.
    File(AudioBuf),
    /// 1 kHz test tone at -20 dBFS.
    Tone,
}

#[derive(Clone)]
pub struct Strip {
    pub id: u32,
    pub src: StripSrc,
    /// Fader × extra gain.
    pub volume: f32,
    pub on_master: bool,
    /// Bit 0 = Bus A, bit 1 = Bus B.
    pub buses: u8,
    /// Pre-listen on the headphones (only soloed sources are heard there).
    pub solo: bool,
    /// Sound later by this many milliseconds (lip sync).
    pub delay_ms: u32,
    /// Balance -1 (left) .. 1 (right).
    pub pan: f32,
    /// Channels: 0 as they are, 1 only left, 2 only right, 3 swapped, 4 both together.
    pub channels: u8,
    /// Sound processing (equalizer, gate, compressor, noise removal …).
    pub fx: Fx,
}

/// Names of the built-in effects ("plugins"); the index is stored.
pub const PLUGINS: [&str; 8] = [
    "Raumklang (Hall)",
    "Echo",
    "Brummen/Trittschall weg (Hochpass)",
    "Höhen abschneiden (Tiefpass)",
    "Zischlaute dämpfen",
    "Mehr Bass",
    "Sprache klarer",
    "Stereo breiter/schmaler",
];

/// Sound processing of a source or an output. Order: gain → noise removal → gate →
/// equalizer → effects → VST3 effects → automatic level → compressor.
#[derive(Clone, Default)]
pub struct Fx {
    /// Extra gain in dB.
    pub gain_db: f32,
    /// Noise removal (learned model, removes fans, hum, traffic …).
    pub denoise: bool,
    /// Automatic level: slowly brings quiet and loud speakers to the same loudness.
    pub agc: bool,
    /// Equalizer in dB: low (100 Hz), middle (1 kHz), high (8 kHz).
    pub eq: [f32; 3],
    /// Noise gate: quieter than this (dB) is muted; None = off.
    pub gate_db: Option<f32>,
    /// Compressor: above `threshold` dB the level is reduced by `ratio`; None = off.
    pub comp: Option<(f32, f32)>,
    /// Built-in effects: (index into PLUGINS, amount 0..1).
    pub plugins: Vec<(u8, f32)>,
    /// VST3 effects of other makers.
    pub vst: Vec<Arc<crate::vst::Host>>,
}

/// One filter stage (biquad) with its memory for both channels.
#[derive(Clone, Copy, Default)]
struct Biquad {
    c: [f32; 5],
    z: [[f32; 2]; 2],
    db: f32,
    f: f32,
    k: u8,
}

impl Biquad {
    /// kind 0 = low shelf, 1 = peak, 2 = high shelf, 3 = high pass, 4 = low pass
    /// (formulas from the common audio EQ cookbook).
    fn set(&mut self, kind: u8, freq: f32, db: f32) {
        if (self.db - db).abs() < 1e-4 && (self.f - freq).abs() < 1e-3 && self.k == kind && self.c != [0.0; 5] {
            return;
        }
        self.db = db;
        self.f = freq;
        self.k = kind;
        let a = 10f32.powf(db / 40.0);
        let w = std::f32::consts::TAU * freq.clamp(10.0, RATE as f32 * 0.45) / RATE as f32;
        let (sn, cs) = (w.sin(), w.cos());
        let q = 0.707f32;
        let alpha = sn / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            1 => (1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a),
            3 => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            4 => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            _ => {
                let sq = 2.0 * a.sqrt() * alpha;
                if kind == 0 {
                    (
                        a * ((a + 1.0) - (a - 1.0) * cs + sq),
                        2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                        a * ((a + 1.0) - (a - 1.0) * cs - sq),
                        (a + 1.0) + (a - 1.0) * cs + sq,
                        -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                        (a + 1.0) + (a - 1.0) * cs - sq,
                    )
                } else {
                    (
                        a * ((a + 1.0) + (a - 1.0) * cs + sq),
                        -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                        a * ((a + 1.0) + (a - 1.0) * cs - sq),
                        (a + 1.0) - (a - 1.0) * cs + sq,
                        2.0 * ((a - 1.0) - (a + 1.0) * cs),
                        (a + 1.0) - (a - 1.0) * cs - sq,
                    )
                }
            }
        };
        self.c = [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0];
    }

    fn run(&mut self, b: &mut [f32]) {
        let [b0, b1, b2, a1, a2] = self.c;
        for (i, v) in b.iter_mut().enumerate() {
            let z = &mut self.z[i & 1];
            let x = *v;
            let y = b0 * x + z[0];
            z[0] = b1 * x - a1 * y + z[1];
            z[1] = b2 * x - a2 * y;
            *v = y;
        }
    }
}

/// Equalizer of one source: three stages, only those that are not at 0 dB do work.
fn equalize(b: &mut [f32], st: &mut [Biquad; 3], eq: [f32; 3]) {
    const FREQ: [f32; 3] = [100.0, 1000.0, 8000.0];
    for k in 0..3 {
        if eq[k].abs() < 0.05 {
            st[k] = Biquad::default();
            continue;
        }
        st[k].set(k as u8, FREQ[k], eq[k].clamp(-15.0, 15.0));
        st[k].run(b);
    }
}

/// Protects the sum from distortion: quickly turns down above -1 dBFS, slowly back up.
fn limit(b: &mut [f32], gain: &mut f32) {
    const CEIL: f32 = 0.891; // -1 dBFS
    for f in b.chunks_mut(2) {
        let peak = f.iter().fold(0f32, |m, v| m.max(v.abs()));
        let need = if peak * *gain > CEIL { CEIL / peak } else { 1.0 };
        if need < *gain {
            *gain = need;
        } else {
            *gain = (*gain + (1.0 - *gain) * 0.0002).min(1.0);
        }
        for v in f.iter_mut() {
            *v = (*v * *gain).clamp(-CEIL, CEIL);
        }
    }
}

/// Running state of gate and compressor of one source.
#[derive(Default, Clone, Copy)]
struct Dyn {
    env: f32,
    gate: f32,
    comp: f32,
}

fn db(v: f32) -> f32 {
    20.0 * v.max(1e-6).log10()
}

/// Noise gate and compressor on interleaved stereo.
fn dynamics(b: &mut [f32], st: &mut Dyn, gate_db: Option<f32>, comp: Option<(f32, f32)>) {
    if gate_db.is_none() && comp.is_none() {
        return;
    }
    let r = RATE as f32;
    let att = (-1.0 / (0.005 * r)).exp();
    let rel = (-1.0 / (0.15 * r)).exp();
    let g_open = (-1.0 / (0.01 * r)).exp();
    let g_close = (-1.0 / (0.12 * r)).exp();
    for f in b.chunks_exact_mut(2) {
        let x = f[0].abs().max(f[1].abs());
        let k = if x > st.env { att } else { rel };
        st.env = k * st.env + (1.0 - k) * x;
        let e = db(st.env);
        let mut gain = 1.0;
        if let Some(t) = gate_db {
            let target = if e >= t { 1.0 } else { 0.0 };
            let k = if target > st.gate { g_open } else { g_close };
            st.gate = k * st.gate + (1.0 - k) * target;
            gain *= st.gate;
        }
        if let Some((thr, ratio)) = comp {
            let target = if e > thr { 10f32.powf((thr - e) * (1.0 - 1.0 / ratio.max(1.0)) / 20.0) } else { 1.0 };
            if st.comp == 0.0 {
                st.comp = 1.0;
            }
            let k = if target < st.comp { att } else { rel };
            st.comp = k * st.comp + (1.0 - k) * target;
            gain *= st.comp;
        }
        f[0] *= gain;
        f[1] *= gain;
    }
}

/// Noise removal for both channels: works in blocks of 10 ms, so the sound comes 10 ms later.
struct Denoiser {
    st: [Box<nnnoiseless::DenoiseState<'static>>; 2],
    inq: [VecDeque<f32>; 2],
    outq: [VecDeque<f32>; 2],
    /// Extra damping in pauses (when the model hears no voice), per channel.
    pause_gain: [f32; 2],
}

impl Denoiser {
    fn new() -> Denoiser {
        let n = nnnoiseless::DenoiseState::FRAME_SIZE;
        Denoiser {
            st: [nnnoiseless::DenoiseState::new(), nnnoiseless::DenoiseState::new()],
            inq: [VecDeque::new(), VecDeque::new()],
            outq: [VecDeque::from(vec![0f32; n]), VecDeque::from(vec![0f32; n])],
            pause_gain: [1.0; 2],
        }
    }

    fn run(&mut self, b: &mut [f32]) {
        let n = nnnoiseless::DenoiseState::FRAME_SIZE;
        let mut inp = vec![0f32; n];
        let mut out = vec![0f32; n];
        for ch in 0..2 {
            self.inq[ch].extend(b.iter().skip(ch).step_by(2).map(|v| v * 32767.0));
            while self.inq[ch].len() >= n {
                for v in inp.iter_mut() {
                    *v = self.inq[ch].pop_front().unwrap_or(0.0);
                }
                let voice = self.st[ch].process_frame(&mut out, &inp);
                // no voice: turn the rest down a further 15 dB; voice: open at once
                let target = if voice > 0.4 { 1.0 } else { 0.18 };
                let from = self.pause_gain[ch];
                let to = if target > from { target } else { from + (target - from) * 0.15 };
                self.pause_gain[ch] = to;
                let len = n as f32;
                self.outq[ch].extend(out.iter().enumerate().map(|(i, v)| v / 32767.0 * (from + (to - from) * i as f32 / len)));
            }
            for v in b.iter_mut().skip(ch).step_by(2) {
                *v = self.outq[ch].pop_front().unwrap_or(0.0);
            }
        }
    }
}

/// Small room reverb (4 comb filters and 2 all-pass filters per channel).
struct Reverb {
    combs: Vec<(Vec<f32>, usize, f32)>,
    aps: Vec<(Vec<f32>, usize)>,
}

impl Reverb {
    fn new() -> Reverb {
        let mut combs = Vec::new();
        let mut aps = Vec::new();
        for ch in 0..2 {
            for l in [1215, 1293, 1390, 1476] {
                combs.push((vec![0f32; l + ch * 25], 0, 0f32));
            }
            for l in [605, 480] {
                aps.push((vec![0f32; l + ch * 25], 0));
            }
        }
        Reverb { combs, aps }
    }

    fn run(&mut self, b: &mut [f32], amount: f32) {
        let amount = amount.clamp(0.0, 1.0);
        for f in b.chunks_exact_mut(2) {
            let x = (f[0] + f[1]) * 0.5 * 0.25;
            for ch in 0..2 {
                let mut out = 0f32;
                for (buf, pos, low) in &mut self.combs[ch * 4..ch * 4 + 4] {
                    let y = buf[*pos];
                    *low = y * 0.8 + *low * 0.2;
                    buf[*pos] = x + *low * 0.82;
                    *pos = (*pos + 1) % buf.len();
                    out += y;
                }
                for (buf, pos) in &mut self.aps[ch * 2..ch * 2 + 2] {
                    let d = buf[*pos];
                    buf[*pos] = out + d * 0.5;
                    *pos = (*pos + 1) % buf.len();
                    out = d - out;
                }
                f[ch] = f[ch] * (1.0 - amount * 0.4) + out * amount;
            }
        }
    }
}

/// Running state of one built-in effect.
struct PlugState {
    kind: u8,
    bq: Biquad,
    ring: Vec<f32>,
    pos: usize,
    env: f32,
    reverb: Option<Box<Reverb>>,
}

impl PlugState {
    fn new(kind: u8) -> PlugState {
        PlugState { kind, bq: Biquad::default(), ring: Vec::new(), pos: 0, env: 0.0, reverb: None }
    }

    fn run(&mut self, b: &mut [f32], amount: f32) {
        let a = amount.clamp(0.0, 1.0);
        match self.kind {
            0 => self.reverb.get_or_insert_with(|| Box::new(Reverb::new())).run(b, a),
            1 => {
                // echo 350 ms, repeats get quieter
                if self.ring.is_empty() {
                    self.ring = vec![0f32; (RATE as usize * 2) * 35 / 100];
                }
                for v in b.iter_mut() {
                    let d = self.ring[self.pos];
                    self.ring[self.pos] = *v + d * 0.4;
                    self.pos = (self.pos + 1) % self.ring.len();
                    *v += d * a;
                }
            }
            2 => {
                self.bq.set(3, 30.0 + a * 270.0, 0.0);
                self.bq.run(b);
            }
            3 => {
                self.bq.set(4, 20000.0 - a * 17000.0, 0.0);
                self.bq.run(b);
            }
            4 => {
                // de-esser: the part above 5 kHz is turned down when it gets loud
                let mut hi = b.to_vec();
                self.bq.set(3, 5000.0, 0.0);
                self.bq.run(&mut hi);
                let thr = 10f32.powf((-12.0 - a * 26.0) / 20.0);
                let (att, rel) = ((-1.0 / (0.002 * RATE as f32)).exp(), (-1.0 / (0.08 * RATE as f32)).exp());
                for (f, h) in b.chunks_exact_mut(2).zip(hi.chunks_exact(2)) {
                    let x = h[0].abs().max(h[1].abs());
                    let k = if x > self.env { att } else { rel };
                    self.env = k * self.env + (1.0 - k) * x;
                    let g = if self.env > thr { thr / self.env } else { 1.0 };
                    f[0] -= h[0] * (1.0 - g);
                    f[1] -= h[1] * (1.0 - g);
                }
            }
            5 => {
                self.bq.set(0, 120.0, a * 12.0);
                self.bq.run(b);
            }
            6 => {
                self.bq.set(1, 3000.0, a * 8.0);
                self.bq.run(b);
            }
            _ => {
                // 0 = mono, 0.5 = unchanged, 1 = twice as wide
                let w = a * 2.0;
                for f in b.chunks_exact_mut(2) {
                    let m = (f[0] + f[1]) * 0.5;
                    let s = (f[0] - f[1]) * 0.5 * w;
                    f[0] = m + s;
                    f[1] = m - s;
                }
            }
        }
    }
}

/// Everything one sound chain remembers between blocks.
#[derive(Default)]
struct FxState {
    eq: [Biquad; 3],
    gate: Dyn,
    comp: Dyn,
    agc_env: f32,
    agc_gain: f32,
    denoise: Option<Box<Denoiser>>,
    plugins: Vec<PlugState>,
}

/// Automatic level: aims for about -20 dBFS average, changes slowly (several seconds),
/// lifts at most +18 dB and never lifts pauses (quieter than -50 dBFS).
fn auto_level(b: &mut [f32], st: &mut FxState) {
    if st.agc_gain == 0.0 {
        st.agc_gain = 1.0;
    }
    let r = RATE as f32;
    let k_env = (-1.0 / (0.4 * r)).exp();
    let k_gain = (-1.0 / (3.0 * r)).exp();
    let target = 0.1f32; // -20 dBFS
    for f in b.chunks_exact_mut(2) {
        let x2 = (f[0] * f[0] + f[1] * f[1]) * 0.5;
        st.agc_env = k_env * st.agc_env + (1.0 - k_env) * x2;
        let rms = st.agc_env.sqrt();
        if rms > 0.003 {
            let want = (target / rms).clamp(0.25, 8.0);
            st.agc_gain = k_gain * st.agc_gain + (1.0 - k_gain) * want;
        }
        f[0] *= st.agc_gain;
        f[1] *= st.agc_gain;
    }
}

/// Runs the whole sound chain of one source or output.
fn process(b: &mut [f32], st: &mut FxState, fx: &Fx) {
    if fx.gain_db.abs() > 0.01 {
        let g = 10f32.powf(fx.gain_db.clamp(-60.0, 30.0) / 20.0);
        for v in b.iter_mut() {
            *v *= g;
        }
    }
    if fx.denoise {
        st.denoise.get_or_insert_with(|| Box::new(Denoiser::new())).run(b);
    } else {
        st.denoise = None;
    }
    dynamics(b, &mut st.gate, fx.gate_db, None);
    equalize(b, &mut st.eq, fx.eq);
    // effects keep their memory as long as the same kind sits at the same place
    st.plugins.truncate(fx.plugins.len());
    for (i, (kind, amount)) in fx.plugins.iter().enumerate() {
        if st.plugins.get(i).map(|p| p.kind) != Some(*kind) {
            if i < st.plugins.len() {
                st.plugins[i] = PlugState::new(*kind);
            } else {
                st.plugins.push(PlugState::new(*kind));
            }
        }
        st.plugins[i].run(b, *amount);
    }
    for v in &fx.vst {
        v.run(b);
    }
    if fx.agc {
        auto_level(b, st);
    } else {
        st.agc_gain = 1.0;
    }
    dynamics(b, &mut st.comp, None, fx.comp);
}

#[derive(Clone, Default)]
pub struct Params {
    pub strips: Vec<Strip>,
    /// Gain of the sum (0 = silent).
    pub master: f32,
    /// Gain for listening on the speakers (0 = off).
    pub monitor: f32,
    /// Bus A/B go to their own sound output.
    pub bus_out: [bool; N_BUS],
    /// Sound processing of the outputs: sum, Bus A, Bus B.
    pub out_fx: [Fx; N_BUS + 1],
    /// Faders of Bus A and Bus B (0 = silent).
    pub bus_gain: [f32; N_BUS],
    /// Headphones hear the sum after its fader (true) or before it (false).
    pub monitor_post: bool,
}

impl Params {
    /// Simple settings: every bus at full level, headphones after the fader.
    #[cfg(test)]
    pub fn simple(strips: Vec<Strip>, master: f32) -> Params {
        Params { strips, master, bus_gain: [1.0; N_BUS], monitor_post: true, ..Default::default() }
    }
}

/// Highest sample value (0..1) per source and of the sum since the last look.
#[derive(Default, Clone)]
pub struct Levels {
    pub inputs: HashMap<u32, f32>,
    pub master: f32,
    /// Bus A and Bus B after their faders.
    pub buses: [f32; N_BUS],
}

/// Sink ids from here up mean "a bus" instead of a single source.
const BUS_SINK: u32 = u32::MAX;

struct Sink {
    only: Option<u32>,
    /// The sum without this one source (what a video-call guest hears back).
    except: Option<u32>,
    tx: SyncSender<Vec<f32>>,
}

/// One sound output device (0 = listening/sum, 1 = Bus A, 2 = Bus B).
struct OutDev {
    buf: AudioBuf,
    stop: Arc<AtomicBool>,
    device: String,
    running: bool,
}

pub struct Engine {
    params: Arc<Mutex<Params>>,
    levels: Arc<Mutex<Levels>>,
    sinks: Arc<Mutex<Vec<Sink>>>,
    stop: Arc<AtomicBool>,
    outs: Vec<OutDev>,
    loud: Arc<Mutex<crate::loudness::Meter>>,
    /// Status of the sound outputs ("" = fine).
    pub monitor_status: Arc<Mutex<String>>,
    /// Names of the sound outputs Windows offers.
    pub outputs: Arc<Mutex<Vec<String>>>,
}

impl Engine {
    pub fn new(monitor: bool, device: &str) -> Engine {
        let params = Arc::new(Mutex::new(Params::default()));
        let levels = Arc::new(Mutex::new(Levels::default()));
        let sinks: Arc<Mutex<Vec<Sink>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let loud: Arc<Mutex<crate::loudness::Meter>> = Default::default();
        let outs: Vec<OutDev> = (0..=N_BUS).map(|_| OutDev { buf: new_buf(), stop: Arc::new(AtomicBool::new(true)), device: String::new(), running: false }).collect();
        {
            let (params, levels, sinks, stop) = (params.clone(), levels.clone(), sinks.clone(), stop.clone());
            let bufs: Vec<AudioBuf> = outs.iter().map(|o| o.buf.clone()).collect();
            let loud = loud.clone();
            std::thread::spawn(move || mix_loop(params, levels, sinks, stop, bufs, loud));
        }
        let mut e = Engine {
            loud,
            params,
            levels,
            sinks,
            stop,
            outs,
            monitor_status: Arc::new(Mutex::new(String::new())),
            outputs: Arc::new(Mutex::new(Vec::new())),
        };
        if monitor {
            e.outs[0].device = device.to_string();
            e.start_out(0);
            let outs = e.outputs.clone();
            std::thread::spawn(move || {
                let host = cpal::default_host();
                if let Ok(devs) = host.output_devices() {
                    let names: Vec<String> = devs.filter_map(|d| d.name().ok()).collect();
                    *outs.lock().unwrap() = names;
                }
            });
        }
        e
    }

    pub fn set(&self, p: Params) {
        *self.params.lock().unwrap() = p;
    }

    pub fn loudness(&self) -> crate::loudness::Loudness {
        self.loud.lock().unwrap().read()
    }
    pub fn reset_loudness(&self) {
        *self.loud.lock().unwrap() = Default::default();
    }
    pub fn take_levels(&self) -> Levels {
        std::mem::take(&mut *self.levels.lock().unwrap())
    }

    /// Sound for an encoder: the sum (`None`) or one source.
    pub fn add_sink(&self, only: Option<u32>) -> Receiver<Vec<f32>> {
        let (tx, rx) = sync_channel(3000);
        self.sinks.lock().unwrap().push(Sink { only, except: None, tx });
        rx
    }

    /// The sum without source `id` (so a guest does not hear an echo of themselves).
    pub fn add_sink_except(&self, id: u32) -> Receiver<Vec<f32>> {
        let (tx, rx) = sync_channel(3000);
        self.sinks.lock().unwrap().push(Sink { only: None, except: Some(id), tx });
        rx
    }

    /// Sound of Bus A (0) or Bus B (1) for an encoder.
    pub fn add_bus_sink(&self, k: usize) -> Receiver<Vec<f32>> {
        self.add_sink(Some(BUS_SINK - k.min(N_BUS - 1) as u32))
    }

    /// Switch the speaker output to another device ("" = Windows standard).
    pub fn set_monitor_device(&mut self, name: &str) {
        if name != self.outs[0].device {
            self.outs[0].device = name.to_string();
            if self.outs[0].running {
                self.start_out(0);
            }
        }
    }

    /// Bus k (0 = A … 6 = G) to a sound output ("" = off).
    pub fn set_bus_device(&mut self, k: usize, name: &str) {
        let o = k + 1;
        if name == self.outs[o].device && (self.outs[o].running == !name.is_empty()) {
            return;
        }
        self.outs[o].device = name.to_string();
        if name.is_empty() {
            self.outs[o].stop.store(true, Ordering::Relaxed);
            self.outs[o].running = false;
        } else {
            self.start_out(o);
        }
    }

    fn start_out(&mut self, o: usize) {
        self.outs[o].stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.outs[o].stop = stop.clone();
        self.outs[o].running = true;
        let (buf, status, dev) = (self.outs[o].buf.clone(), self.monitor_status.clone(), self.outs[o].device.clone());
        std::thread::spawn(move || {
            if let Err(e) = run_monitor(buf, stop, &dev, &status) {
                *status.lock().unwrap() = e;
            }
        });
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for o in &self.outs {
            o.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Chooses or swaps the channels of a stereo block.
fn pick_channels(b: &mut [f32], how: u8) {
    if how == 0 {
        return;
    }
    for f in b.chunks_exact_mut(2) {
        let (l, r) = (f[0], f[1]);
        (f[0], f[1]) = match how {
            1 => (l, l),
            2 => (r, r),
            3 => (r, l),
            _ => ((l + r) * 0.5, (l + r) * 0.5),
        };
    }
}

#[allow(clippy::too_many_arguments)]
fn mix_loop(params: Arc<Mutex<Params>>, levels: Arc<Mutex<Levels>>, sinks: Arc<Mutex<Vec<Sink>>>, stop: Arc<AtomicBool>, outs: Vec<AudioBuf>, loud: Arc<Mutex<crate::loudness::Meter>>) {
    let start = Instant::now();
    let mut produced: u64 = 0;
    let mut primed: HashMap<u32, bool> = HashMap::new();
    let mut phase: HashMap<u32, f64> = HashMap::new();
    // files: which buffer, delay already put in, samples that came too late and are left out again
    let mut files: HashMap<u32, (usize, usize, usize)> = HashMap::new();
    let mut fxs: HashMap<u32, FxState> = HashMap::new();
    let mut out_st: Vec<FxState> = (0..=N_BUS).map(|_| FxState::default()).collect();
    let mut lim = 1f32;
    let prime_len = (RATE as usize * 2) * 6 / 100; // 60 ms before a source starts sounding
    let max_len = (RATE as usize * 2) * 3 / 10; // never more than 300 ms behind
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(5));
        let due = (start.elapsed().as_secs_f64() * RATE as f64) as u64;
        if due.saturating_sub(produced) > RATE as u64 {
            produced = due - RATE as u64 / 100; // the computer was asleep: skip ahead
        }
        let n = due.saturating_sub(produced) as usize;
        if n == 0 {
            continue;
        }
        produced += n as u64;
        let p = params.lock().unwrap().clone();
        let wanted: HashSet<u32> = sinks.lock().unwrap().iter().filter_map(|s| s.only.or(s.except)).collect();
        let mut mix = vec![0f32; n * 2];
        let mut bus: Vec<Vec<f32>> = (0..N_BUS).map(|_| vec![0f32; n * 2]).collect();
        let mut solo = vec![0f32; n * 2];
        let any_solo = p.strips.iter().any(|s| s.solo);
        let mut lv = Levels::default();
        let mut singles: HashMap<u32, Vec<f32>> = HashMap::new();
        for s in &p.strips {
            let mut b = vec![0f32; n * 2];
            match &s.src {
                StripSrc::Tone => {
                    let ph = phase.entry(s.id).or_insert(0.0);
                    let step = std::f64::consts::TAU * 1000.0 / RATE as f64;
                    for i in 0..n {
                        let v = (ph.sin() * 0.1) as f32;
                        b[i * 2] = v;
                        b[i * 2 + 1] = v;
                        *ph = (*ph + step) % std::f64::consts::TAU;
                    }
                }
                StripSrc::File(buf) => {
                    let mut q = buf.lock().unwrap();
                    let delay = (RATE as usize * 2) * s.delay_ms.min(2000) as usize / 1000;
                    let f = files.entry(s.id).or_insert((0, 0, 0));
                    let who = Arc::as_ptr(buf) as usize;
                    if f.0 != who {
                        *f = (who, 0, 0);
                    }
                    while f.1 < delay {
                        q.push_front(0.0);
                        f.1 += 1;
                    }
                    if f.1 > delay {
                        f.2 += f.1 - delay;
                        f.1 = delay;
                    }
                    let skip = f.2.min(q.len()) & !1;
                    q.drain(..skip);
                    f.2 -= skip;
                    let have = b.len().min(q.len());
                    for (v, x) in b.iter_mut().zip(q.drain(..have)) {
                        *v = x;
                    }
                    f.2 += b.len() - have;
                }
                StripSrc::Buf(buf) => {
                    let mut q = buf.lock().unwrap();
                    // a delay keeps more sound waiting in the buffer
                    let delay = (RATE as usize * 2) * s.delay_ms.min(2000) as usize / 1000;
                    let (prime_len, max_len) = (prime_len + delay, max_len + delay);
                    if q.len() > max_len {
                        let extra = (q.len() - max_len) & !1;
                        q.drain(..extra);
                    }
                    let pr = primed.entry(s.id).or_insert(false);
                    if !*pr && q.len() >= prime_len {
                        *pr = true;
                    }
                    if *pr {
                        for v in b.iter_mut() {
                            match q.pop_front() {
                                Some(x) => *v = x,
                                None => {
                                    *pr = false;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            pick_channels(&mut b, s.channels);
            process(&mut b, fxs.entry(s.id).or_default(), &s.fx);
            let mut peak = 0f32;
            // balance: the far side gets quieter, the near side stays as it is
            let pan = s.pan.clamp(-1.0, 1.0);
            let side = [s.volume * (1.0 - pan.max(0.0)), s.volume * (1.0 + pan.min(0.0))];
            for (i, v) in b.iter_mut().enumerate() {
                *v *= side[i & 1];
                peak = peak.max(v.abs());
            }
            lv.inputs.insert(s.id, peak);
            if s.on_master {
                for (m, v) in mix.iter_mut().zip(&b) {
                    *m += *v;
                }
            }
            for (k, bv) in bus.iter_mut().enumerate() {
                if s.buses & (1 << k) != 0 {
                    for (m, v) in bv.iter_mut().zip(&b) {
                        *m += *v;
                    }
                }
            }
            if s.solo {
                for (m, v) in solo.iter_mut().zip(&b) {
                    *m += *v;
                }
            }
            if wanted.contains(&s.id) {
                singles.insert(s.id, b);
            }
        }
        fxs.retain(|id, _| p.strips.iter().any(|s| s.id == *id));
        // the sum without effects, for "everything but one source" (video-call guests)
        let raw = if wanted.len() > 0 { mix.clone() } else { Vec::new() };
        process(&mut mix, &mut out_st[0], &p.out_fx[0]);
        let pre: Vec<f32> = if p.monitor_post { Vec::new() } else { mix.clone() };
        for m in mix.iter_mut() {
            *m *= p.master;
        }
        limit(&mut mix, &mut lim);
        loud.lock().unwrap().feed(&mix);
        let peak = mix.iter().fold(0f32, |m, v| m.max(v.abs()));
        lv.master = peak;
        for k in 0..N_BUS {
            process(&mut bus[k], &mut out_st[k + 1], &p.out_fx[k + 1]);
            let g = p.bus_gain[k];
            let mut pk = 0f32;
            for v in bus[k].iter_mut() {
                *v = (*v * g).clamp(-1.0, 1.0);
                pk = pk.max(v.abs());
            }
            lv.buses[k] = pk;
        }
        {
            let mut l = levels.lock().unwrap();
            for (id, v) in lv.inputs {
                let e = l.inputs.entry(id).or_insert(0.0);
                *e = e.max(v);
            }
            l.master = l.master.max(lv.master);
            for k in 0..N_BUS {
                l.buses[k] = l.buses[k].max(lv.buses[k]);
            }
        }
        if p.monitor > 0.0 {
            // with solo the headphones only hear the soloed sources
            let src = if any_solo {
                &solo
            } else if p.monitor_post {
                &mix
            } else {
                &pre
            };
            let m: Vec<f32> = src.iter().map(|v| (v * p.monitor).clamp(-1.0, 1.0)).collect();
            push_samples(&outs[0], &m, 0.25);
        }
        for k in 0..N_BUS {
            if p.bus_out[k] {
                push_samples(&outs[k + 1], &bus[k], 0.25);
            }
        }
        sinks.lock().unwrap().retain(|s| {
            let block = match s.only {
                None if s.except.is_some() => {
                    let own = s.except.and_then(|id| singles.get(&id));
                    match own {
                        Some(o) if raw.len() == o.len() => raw.iter().zip(o).map(|(m, v)| ((m - v) * p.master).clamp(-1.0, 1.0)).collect(),
                        Some(_) => mix.clone(),
                        None => mix.clone(),
                    }
                }
                None => mix.clone(),
                Some(b) if b >= BUS_SINK - (N_BUS as u32 - 1) => bus[(BUS_SINK - b) as usize].clone(),
                Some(id) => singles.get(&id).cloned().unwrap_or_else(|| vec![0f32; n * 2]),
            };
            !matches!(s.tx.try_send(block), Err(TrySendError::Disconnected(_)))
        });
    }
}

/// Turns incoming sound of a device into 48 kHz.
pub struct RateIn {
    step: f64,
    pos: f64,
    last: [f32; 2],
    out: Vec<f32>,
}

impl RateIn {
    pub fn new(rate: f64) -> RateIn {
        RateIn { step: rate / RATE as f64, pos: 0.0, last: [0.0; 2], out: Vec::new() }
    }
    /// `b`: stereo samples in the device's rate.
    pub fn push(&mut self, b: &[f32], buf: &AudioBuf) {
        if (self.step - 1.0).abs() < 1e-6 {
            push_samples(buf, b, 0.3);
            return;
        }
        self.out.clear();
        for f in b.chunks_exact(2) {
            // `pos` = place of the next wanted value between the last sample and this one
            while self.pos < 1.0 {
                let k = self.pos as f32;
                self.out.extend([self.last[0] + (f[0] - self.last[0]) * k, self.last[1] + (f[1] - self.last[1]) * k]);
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.last = [f[0], f[1]];
        }
        push_samples(buf, &self.out, 0.3);
    }
}

/// Turns 48 kHz stereo into the speaker's rate.
pub struct Resampler {
    buf: AudioBuf,
    step: f64,
    frac: f64,
    prev: [f32; 2],
    cur: [f32; 2],
    primed: bool,
}

impl Resampler {
    pub fn new(buf: AudioBuf, rate: f64) -> Resampler {
        Resampler { buf, step: RATE as f64 / rate, frac: 0.0, prev: [0.0; 2], cur: [0.0; 2], primed: false }
    }
    pub fn set_rate(&mut self, rate: f64) {
        self.step = RATE as f64 / rate;
    }
    pub fn next(&mut self) -> [f32; 2] {
        self.frac += self.step;
        while self.frac >= 1.0 {
            self.frac -= 1.0;
            self.prev = self.cur;
            let mut q = self.buf.lock().unwrap();
            if !self.primed && q.len() >= (RATE as usize * 2) * 4 / 100 {
                self.primed = true;
            }
            self.cur = if self.primed && q.len() >= 2 {
                [q.pop_front().unwrap_or(0.0), q.pop_front().unwrap_or(0.0)]
            } else {
                self.primed = false;
                [0.0, 0.0]
            };
        }
        let f = self.frac as f32;
        [self.prev[0] + (self.cur[0] - self.prev[0]) * f, self.prev[1] + (self.cur[1] - self.prev[1]) * f]
    }
}

fn build<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, mut rs: Resampler) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let ch = cfg.channels.max(1) as usize;
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            for frame in data.chunks_mut(ch) {
                let [l, r] = rs.next();
                if ch == 1 {
                    frame[0] = T::from_sample((l + r) * 0.5);
                } else {
                    for (i, s) in frame.iter_mut().enumerate() {
                        *s = T::from_sample(match i {
                            0 => l,
                            1 => r,
                            _ => 0.0,
                        });
                    }
                }
            }
        },
        |_e| {},
        None,
    )
    .map_err(|e| format!("Tonausgabe: {e}"))
}

fn run_monitor(buf: AudioBuf, stop: Arc<AtomicBool>, device: &str, status: &Mutex<String>) -> Result<(), String> {
    if let Some((driver, first)) = crate::asio::parse(device) {
        let tap = crate::asio::output(driver, first, buf);
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
            let s = tap.state();
            if *status.lock().unwrap() != s {
                *status.lock().unwrap() = s;
            }
        }
        return Ok(());
    }
    let host = cpal::default_host();
    let dev = if device.is_empty() {
        None
    } else {
        host.output_devices().ok().and_then(|mut d| d.find(|d| d.name().ok().as_deref() == Some(device)))
    };
    let dev = dev.or_else(|| host.default_output_device()).ok_or("Kein Lautsprecher/Kopfhörer gefunden")?;
    let sup = dev.default_output_config().map_err(|e| format!("Tonausgabe: {e}"))?;
    let fmt = sup.sample_format();
    let cfg: cpal::StreamConfig = sup.into();
    let rs = Resampler::new(buf, cfg.sample_rate.0 as f64);
    let stream = match fmt {
        cpal::SampleFormat::F32 => build::<f32>(&dev, &cfg, rs)?,
        cpal::SampleFormat::I16 => build::<i16>(&dev, &cfg, rs)?,
        cpal::SampleFormat::U16 => build::<u16>(&dev, &cfg, rs)?,
        cpal::SampleFormat::I32 => build::<i32>(&dev, &cfg, rs)?,
        other => return Err(format!("Tonausgabe: Format {other} wird nicht unterstützt")),
    };
    stream.play().map_err(|e| format!("Tonausgabe: {e}"))?;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(stream);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(rx: &Receiver<Vec<f32>>, ms: u64) -> f32 {
        let until = Instant::now() + Duration::from_millis(ms);
        let mut p = 0f32;
        while Instant::now() < until {
            if let Ok(b) = rx.recv_timeout(Duration::from_millis(20)) {
                p = b.iter().fold(p, |a, v| a.max(v.abs()));
            }
        }
        p
    }

    #[test]
    fn mixing_sum_single_and_mute() {
        let e = Engine::new(false, "");
        let tone = Strip { id: 1, src: StripSrc::Tone, volume: 1.0, on_master: true, buses: 0, solo: false, delay_ms: 0, pan: 0.0, channels: 0, fx: Fx::default() };
        e.set(Params::simple(vec![tone.clone()], 1.0));
        let sum = e.add_sink(None);
        let single = e.add_sink(Some(1));
        let p = peak(&sum, 300);
        assert!((p - 0.1).abs() < 0.01, "Summe {p}");
        assert!(peak(&single, 100) > 0.09);
        // not on the sum: sum silent, own track still has sound
        e.set(Params::simple(vec![Strip { on_master: false, ..tone }], 1.0));
        std::thread::sleep(Duration::from_millis(100));
        while sum.try_recv().is_ok() {}
        while single.try_recv().is_ok() {}
        assert!(peak(&sum, 200) < 1e-6);
        assert!(peak(&single, 100) > 0.09);
        let lv = e.take_levels();
        assert!(lv.inputs.get(&1).copied().unwrap_or(0.0) > 0.09);
    }

    #[test]
    fn guest_hears_everything_but_themselves() {
        let e = Engine::new(false, "");
        let guest = new_buf();
        let tone = Strip { id: 1, src: StripSrc::Tone, volume: 1.0, on_master: true, buses: 0, solo: false, delay_ms: 0, pan: 0.0, channels: 0, fx: Fx::default() };
        let g = Strip { id: 2, src: StripSrc::Buf(guest.clone()), ..tone.clone() };
        e.set(Params::simple(vec![tone, g], 1.0));
        let without_guest = e.add_sink_except(2);
        let without_tone = e.add_sink_except(1);
        // the guest speaks loudly (0.5) the whole time
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = stop.clone();
        let feeder = std::thread::spawn(move || {
            while !st.load(std::sync::atomic::Ordering::Relaxed) {
                push_samples(&guest, &[0.5f32; 960], 0.3);
                std::thread::sleep(Duration::from_millis(9));
            }
        });
        std::thread::sleep(Duration::from_millis(200));
        while without_guest.try_recv().is_ok() {}
        while without_tone.try_recv().is_ok() {}
        let a = peak(&without_guest, 200);
        let b = peak(&without_tone, 200);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        feeder.join().unwrap();
        // the guest's own voice is missing, the tone (0.1) is there – and the other way round
        assert!((a - 0.1).abs() < 0.02, "ohne Gast {a}");
        assert!(b > 0.4, "ohne Ton {b}");
    }

    #[test]
    fn gate_and_compressor() {
        let mut st = Dyn::default();
        // quiet noise (-40 dB) is closed by a gate at -30 dB
        let mut quiet = vec![0.01f32; 48000];
        dynamics(&mut quiet, &mut st, Some(-30.0), None);
        assert!(quiet[47000].abs() < 0.001);
        // loud sound (-6 dB) is reduced by a 4:1 compressor at -20 dB: about -16.5 dB
        let mut st = Dyn::default();
        let mut loud = vec![0.5f32; 48000];
        dynamics(&mut loud, &mut st, None, Some((-20.0, 4.0)));
        let out = db(loud[47000]);
        assert!((out + 16.5).abs() < 1.0, "{out}");
    }

    #[test]
    fn delay_holds_sound_back() {
        let e = Engine::new(false, "");
        let buf = new_buf();
        e.set(Params::simple(
            vec![Strip { id: 7, src: StripSrc::Buf(buf.clone()), volume: 1.0, on_master: true, buses: 0, solo: false, delay_ms: 400, pan: 0.0, channels: 0, fx: Fx::default() }],
            1.0,
        ));
        let sum = e.add_sink(None);
        // feed sound in real time; with 400 ms delay nothing may come out in the first ~300 ms
        let feeder = std::thread::spawn(move || {
            for _ in 0..80 {
                push_samples(&buf, &vec![0.5f32; 960], 5.0);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        assert!(peak(&sum, 300) < 1e-6);
        assert!(peak(&sum, 400) > 0.4);
        feeder.join().unwrap();
    }

    #[test]
    fn equalizer_and_limiter() {
        // 100 Hz tone (corner frequency), low band +12 dB: about +6 dB louder; high band -12 dB: almost unchanged
        let tone: Vec<f32> = (0..48000).flat_map(|i| {
            let v = (std::f32::consts::TAU * 100.0 * i as f32 / RATE as f32).sin() * 0.1;
            [v, v]
        }).collect();
        let peak = |eq: [f32; 3]| {
            let mut b = tone.clone();
            let mut st = [Biquad::default(); 3];
            equalize(&mut b, &mut st, eq);
            b[48000..].iter().fold(0f32, |m, v| m.max(v.abs()))
        };
        let flat = peak([0.0; 3]);
        let low = peak([12.0, 0.0, 0.0]);
        let high = peak([0.0, 0.0, -12.0]);
        assert!(low > flat * 1.8, "low {low} flat {flat}");
        assert!((high - flat).abs() < flat * 0.1, "high {high} flat {flat}");
        // limiter: a far too loud sum stays below -1 dBFS
        let mut loud: Vec<f32> = tone.iter().map(|v| v * 30.0).collect();
        let mut g = 1.0;
        limit(&mut loud, &mut g);
        assert!(loud.iter().all(|v| v.abs() <= 0.8911));
        assert!(g < 0.5);
    }

    #[test]
    fn noise_removal_and_auto_level() {
        // white noise at -20 dBFS is made much quieter by the noise removal
        let mut seed = 12345u32;
        let mut noise: Vec<f32> = (0..RATE as usize * 2 * 8)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.03
            })
            .collect();
        let tail = RATE as usize * 2 * 4;
        let before = noise[tail..].iter().map(|v| v * v).sum::<f32>();
        let mut st = FxState::default();
        let fx = Fx { denoise: true, ..Default::default() };
        for c in noise.chunks_mut(960) {
            process(c, &mut st, &fx);
        }
        let after = noise[tail..].iter().map(|v| v * v).sum::<f32>();
        eprintln!("Rauschen vorher {before} nachher {after}");
        assert!(after < before * 0.1, "vorher {before} nachher {after}");
        // automatic level lifts a quiet tone (-40 dBFS) clearly
        let mut quiet: Vec<f32> = (0..RATE as usize * 2 * 8).map(|i| ((i / 2) as f32 * 0.05).sin() * 0.0141).collect();
        let mut st = FxState::default();
        let fx = Fx { agc: true, ..Default::default() };
        for c in quiet.chunks_mut(960) {
            process(c, &mut st, &fx);
        }
        let end = quiet[quiet.len() - 9600..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(end > 0.05, "{end}");
    }

    #[test]
    fn effects_change_the_sound() {
        let tone: Vec<f32> = (0..RATE as usize).flat_map(|i| {
            let t = std::f32::consts::TAU * i as f32 / RATE as f32;
            let v = (t * 200.0).sin() * 0.3 + (t * 7000.0).sin() * 0.3;
            [v, v * 0.5]
        }).collect();
        for k in 0..PLUGINS.len() as u8 {
            let mut b = tone.clone();
            let mut st = FxState::default();
            process(&mut b, &mut st, &Fx { plugins: vec![(k, 0.9)], ..Default::default() });
            assert!(b.iter().all(|v| v.is_finite()), "Effekt {k}");
            let diff = b.iter().zip(&tone).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(diff > 0.01, "Effekt {k} ändert nichts");
        }
    }

    #[test]
    fn bus_fader_and_headphones_before_fader() {
        let e = Engine::new(false, "");
        let tone = Strip { id: 1, src: StripSrc::Tone, volume: 1.0, on_master: true, buses: 1, solo: false, delay_ms: 0, pan: 0.0, channels: 0, fx: Fx::default() };
        let mut p = Params::simple(vec![tone], 0.5);
        p.bus_gain = [0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        p.out_fx[1].gain_db = 6.0;
        e.set(p);
        let a = e.add_bus_sink(0);
        let sum = e.add_sink(None);
        let pa = peak(&a, 300);
        let ps = peak(&sum, 100);
        // +6 dB then fader 0.5: about the tone itself (0.1)
        assert!((pa - 0.1).abs() < 0.015, "Bus A {pa}");
        assert!((ps - 0.05).abs() < 0.01, "Summe {ps}");
        let lv = e.take_levels();
        assert!(lv.buses[0] > 0.08);
    }

    /// Spoken sentence (made with the Windows speech voice) plus noise: the voice stays.
    #[test]
    fn noise_removal_keeps_the_voice() {
        let Ok(wav) = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/shots/speech.wav")) else {
            return;
        };
        let at = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let voice: Vec<f32> = wav[at..].chunks_exact(2).flat_map(|c| {
            let v = i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0;
            [v, v]
        }).collect();
        let mut seed = 99u32;
        let mut mixed: Vec<f32> = voice
            .iter()
            .map(|v| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                v + ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.03
            })
            .collect();
        let mut st = FxState::default();
        let fx = Fx { denoise: true, ..Default::default() };
        for c in mixed.chunks_mut(960) {
            process(c, &mut st, &fx);
        }
        let e_voice: f32 = voice.iter().map(|v| v * v).sum();
        let e_out: f32 = mixed.iter().map(|v| v * v).sum();
        eprintln!("Sprache {e_voice} nach Lärmunterdrückung {e_out}");
        assert!(e_out > e_voice * 0.6, "Sprache {e_voice} danach {e_out}");
    }
}
