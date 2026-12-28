//! Colour tables (.cube files) for sources: read once, then used by the graphics card.

use eframe::egui_glow::takedeck::{set_lut, Lut};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// path → (number for the graphics card, problem). Number 0 = not usable (yet).
fn known() -> &'static Mutex<HashMap<String, (u64, Option<String>)>> {
    static K: OnceLock<Mutex<HashMap<String, (u64, Option<String>)>>> = OnceLock::new();
    K.get_or_init(Default::default)
}

/// Number of the table for the graphics card; the first call reads the file in the background.
pub fn id_of(path: &str) -> u64 {
    let mut k = known().lock().unwrap();
    if let Some(e) = k.get(path) {
        return e.0;
    }
    k.insert(path.to_string(), (0, None));
    let next = k.len() as u64;
    let path = path.to_string();
    std::thread::spawn(move || {
        let res = std::fs::read_to_string(&path).map_err(|e| format!("LUT nicht lesbar: {e}")).and_then(|t| parse(&t));
        let entry = match res {
            Ok(l) => {
                set_lut(next, l);
                (next, None)
            }
            Err(e) => (0, Some(e)),
        };
        known().lock().unwrap().insert(path, entry);
    });
    0
}

pub fn problem(path: &str) -> Option<String> {
    known().lock().unwrap().get(path).and_then(|e| e.1.clone())
}

/// Forget a file so it is read again (changed or repaired file).
pub fn forget(path: &str) {
    let mut k = known().lock().unwrap();
    if k.get(path).is_some_and(|e| e.0 == 0) {
        k.remove(path);
    }
}

fn parse(text: &str) -> Result<Lut, String> {
    let (mut size, mut one_d) = (0usize, 0usize);
    let (mut lo, mut hi) = ([0.0f32; 3], [1.0f32; 3]);
    let mut v: Vec<f32> = Vec::new();
    let nums = |s: &str| -> Vec<f32> { s.split_whitespace().filter_map(|x| x.parse().ok()).collect() };
    for line in text.lines() {
        let l = line.trim();
        if let Some(r) = l.strip_prefix("LUT_3D_SIZE") {
            size = r.trim().parse().unwrap_or(0);
        } else if let Some(r) = l.strip_prefix("LUT_1D_SIZE") {
            one_d = r.trim().parse().unwrap_or(0);
        } else if let Some(r) = l.strip_prefix("DOMAIN_MIN") {
            lo = nums(r).try_into().unwrap_or(lo);
        } else if let Some(r) = l.strip_prefix("DOMAIN_MAX") {
            hi = nums(r).try_into().unwrap_or(hi);
        } else if l.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') {
            let n = nums(l);
            if n.len() == 3 {
                v.extend(n);
            }
        }
    }
    if size == 0 && one_d >= 2 && v.len() == one_d * 3 {
        // curves only: turn them into a cube
        let n = 33usize;
        let at = |c: usize, x: f32| {
            let p = x * (one_d - 1) as f32;
            let i = (p as usize).min(one_d - 2);
            v[i * 3 + c] + (v[(i + 1) * 3 + c] - v[i * 3 + c]) * (p - i as f32)
        };
        let f = |i: usize| i as f32 / (n - 1) as f32;
        let mut d = Vec::with_capacity(n * n * n * 3);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    d.extend([at(0, f(r)), at(1, f(g)), at(2, f(b))]);
                }
            }
        }
        return Ok(Lut { size: n as u32, data: d });
    }
    if !(2..=129).contains(&size) || v.len() != size * size * size * 3 {
        return Err("Das ist keine vollständige .cube-Datei. Bitte eine andere LUT wählen.".into());
    }
    if lo != [0.0; 3] || hi != [1.0; 3] {
        return Err("Diese LUT hat einen besonderen Wertebereich (DOMAIN) und passt nicht. Bitte eine LUT für 0 bis 1 wählen.".into());
    }
    Ok(Lut { size: size as u32, data: v })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_files() {
        let mut t = String::from("TITLE \"x\"\nLUT_3D_SIZE 2\n");
        for k in 0..8 {
            t.push_str(&format!("{} {} {}\n", k & 1, (k >> 1) & 1, (k >> 2) & 1));
        }
        let l = parse(&t).unwrap();
        assert_eq!((l.size, l.data.len()), (2, 24));
        assert_eq!(&l.data[3..6], &[1.0, 0.0, 0.0]);
        let c = parse("LUT_1D_SIZE 2\n0 0 0\n1 0.5 1\n").unwrap();
        assert_eq!(c.size, 33);
        assert!((c.data[(33 * 33 * 33 - 1) * 3 + 1] - 0.5).abs() < 1e-5);
        assert!(parse("LUT_3D_SIZE 3\n0 0 0\n").is_err());
        assert!(parse("hallo").is_err());
    }
}
