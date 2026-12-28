//! Loudness after ITU-R BS.1770 / EBU R 128 for 48 kHz stereo.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    pub momentary: f32,
    pub short: f32,
    pub whole: f32,
    pub peak: f32,
}

impl Default for Loudness {
    fn default() -> Self {
        Loudness { momentary: -70.0, short: -70.0, whole: -70.0, peak: -70.0 }
    }
}

#[derive(Clone, Copy, Default)]
struct Filter {
    x: [f64; 2],
    y: [f64; 2],
}

impl Filter {
    fn run(&mut self, b: [f64; 3], a: [f64; 2], v: f64) -> f64 {
        let o = b[0] * v + b[1] * self.x[0] + b[2] * self.x[1] - a[0] * self.y[0] - a[1] * self.y[1];
        self.x = [v, self.x[0]];
        self.y = [o, self.y[0]];
        o
    }
}

pub struct Meter {
    f: [[Filter; 2]; 2],
    sum: f64,
    n: usize,
    /// Mean energy of the last 30 pieces of 100 ms.
    parts: std::collections::VecDeque<f64>,
    /// 400 ms blocks sorted into steps of 0.1 LU from -70 LUFS: (count, energy).
    hist: Vec<(u32, f64)>,
    peak: f32,
}

fn lufs(e: f64) -> f32 {
    if e <= 1e-10 { -70.0 } else { (-0.691 + 10.0 * e.log10()).max(-70.0) as f32 }
}

impl Default for Meter {
    fn default() -> Self {
        Meter { f: Default::default(), sum: 0.0, n: 0, parts: Default::default(), hist: vec![(0, 0.0); 900], peak: 0.0 }
    }
}

impl Meter {
    /// Stereo samples, left/right alternating.
    pub fn feed(&mut self, s: &[f32]) {
        for f in s.chunks_exact(2) {
            for c in 0..2 {
                self.peak = self.peak.max(f[c].abs());
                let v = self.f[c][0].run([1.53512485958697, -2.69169618940638, 1.19839281085285], [-1.69065929318241, 0.73248077421585], f[c] as f64);
                let v = self.f[c][1].run([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621], v);
                self.sum += v * v;
            }
            self.n += 1;
            if self.n == 4800 {
                self.parts.push_back(self.sum / 4800.0);
                (self.sum, self.n) = (0.0, 0);
                if self.parts.len() > 30 {
                    self.parts.pop_front();
                }
                if self.parts.len() >= 4 {
                    let e = self.mean(4);
                    let l = lufs(e);
                    if l > -70.0 {
                        let h = &mut self.hist[(((l + 70.0) * 10.0) as usize).min(899)];
                        h.0 += 1;
                        h.1 += e;
                    }
                }
            }
        }
    }

    fn mean(&self, n: usize) -> f64 {
        let n = n.min(self.parts.len());
        if n == 0 { 0.0 } else { self.parts.iter().rev().take(n).sum::<f64>() / n as f64 }
    }

    pub fn read(&self) -> Loudness {
        let avg = |from: usize| {
            let (c, e) = self.hist[from.min(900)..].iter().fold((0u64, 0.0), |a, h| (a.0 + h.0 as u64, a.1 + h.1));
            if c == 0 { 0.0 } else { e / c as f64 }
        };
        // blocks more than 10 LU below the first average do not count
        let gate = lufs(avg(0)) - 10.0;
        let whole = lufs(avg((((gate + 70.0) * 10.0).max(0.0)) as usize));
        Loudness { momentary: lufs(self.mean(4)), short: lufs(self.mean(30)), whole, peak: if self.peak <= 0.0003 { -70.0 } else { 20.0 * self.peak.log10() } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_tone() {
        // 997 Hz at -23 dBFS on both channels reads -23 LUFS
        let a = 10f32.powf(-23.0 / 20.0);
        let tone = |a: f32, secs: usize| -> Vec<f32> {
            (0..48000 * secs)
                .flat_map(|i| {
                    let v = (i as f64 * 997.0 / 48000.0 * std::f64::consts::TAU).sin() as f32 * a;
                    [v, v]
                })
                .collect()
        };
        let mut m = Meter::default();
        m.feed(&tone(a, 5));
        let l = m.read();
        assert!((l.momentary + 23.0).abs() < 0.1 && (l.short + 23.0).abs() < 0.1 && (l.whole + 23.0).abs() < 0.1, "{l:?}");
        assert!((l.peak + 23.0).abs() < 0.1);
        // very quiet passages do not pull the whole value down
        m.feed(&tone(a * 0.01, 10));
        let l = m.read();
        assert!((l.whole + 23.0).abs() < 0.3 && l.momentary < -60.0, "{l:?}");
    }
}
