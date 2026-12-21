//! ffmpeg options for one livestream destination, from its quality choice or fine settings
//! and the settings shared by all destinations.

use crate::settings::{StreamDest, StreamFine, StreamProfile, STREAM_LEVELS, STREAM_PROFILE_NAMES, STREAM_QUALITY_VALUES};

/// What a destination sends: picture size, bit rates, codec and options.
pub struct StreamPlan {
    pub width: u32,
    pub height: u32,
    pub vkbps: u32,
    pub akbps: u32,
    /// 0 = program, 1..=8 = output k.
    pub source: usize,
    /// 0 = sum, 1 = Bus A … 7 = Bus G.
    pub sound: usize,
    /// Encoder options (without the container format).
    pub args: Vec<String>,
}

fn even(v: u32) -> u32 {
    (v.max(16) / 2) * 2
}

/// `hw`: the graphics-card encoders found (H.264, H.265) – used when the destination asks for it.
pub fn plan(d: &StreamDest, p: &StreamProfile, fps: f32, aspect: f32, hw: Option<(&str, &str)>) -> StreamPlan {
    let f = if d.use_fine {
        d.fine.clone()
    } else {
        let (w, vk, ak) = STREAM_QUALITY_VALUES[d.quality.min(STREAM_QUALITY_VALUES.len() - 1)];
        let h = ((w as f32 / aspect.max(0.1)) / 2.0).round() as u32 * 2;
        StreamFine { vkbps: vk, akbps: ak, width: w, height: h, ..StreamFine::default() }
    };
    let (w, h) = (even(f.width.clamp(16, 7680)), even(f.height.clamp(16, 4320)));
    let hevc = f.codec == 1;
    let hw = if d.hw { hw } else { None };
    let codec = match (hw, hevc) {
        (Some(h), false) => h.0.to_string(),
        (Some(h), true) => h.1.to_string(),
        (None, false) => "libx264".to_string(),
        (None, true) => "libx265".to_string(),
    };
    let soft = codec.starts_with("lib");
    let nvenc = codec.contains("nvenc");
    let qsv = codec.contains("qsv");
    let vk = f.vkbps.clamp(100, 200_000);
    let vb = format!("{vk}k");
    let fit = match f.fit {
        1 => format!("scale={w}:{h}:flags=bicubic,setsar=1"),
        2 => format!("scale={w}:{h}:force_original_aspect_ratio=increase:flags=bicubic,crop={w}:{h},setsar=1"),
        _ => format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1"),
    };
    let mut a: Vec<String> = vec!["-vf".into(), fit, "-c:v".into(), codec.clone(), "-pix_fmt".into(), "yuv420p".into()];
    let buf = if p.strict_cbr { vk } else { vk * 2 };
    a.extend(["-b:v".into(), vb.clone(), "-maxrate".into(), vb.clone(), "-bufsize".into(), format!("{buf}k")]);
    if p.strict_cbr {
        a.extend(["-minrate".into(), vb.clone()]);
    }
    let gop = ((fps * p.key_secs.clamp(0.5, 20.0)).round() as u32).max(1);
    a.extend(["-g".into(), gop.to_string()]);
    if p.key_aligned {
        // key pictures at exactly the same moments in every destination
        a.extend(["-force_key_frames".into(), format!("expr:gte(t,n_forced*{})", p.key_secs.clamp(0.5, 20.0))]);
        if soft {
            a.extend(["-keyint_min".into(), gop.to_string(), "-sc_threshold".into(), "0".into()]);
        }
        if nvenc {
            a.extend(["-forced-idr".into(), "1".into()]);
        }
    }
    if p.threads > 0 {
        a.extend(["-threads".into(), p.threads.to_string()]);
    }
    // profile and level
    if hevc {
        a.extend(["-profile:v".into(), "main".into()]);
    } else {
        a.extend(["-profile:v".into(), STREAM_PROFILE_NAMES[f.profile.min(2)].into()]);
    }
    let level = STREAM_LEVELS.get(f.level).copied().filter(|_| f.level > 0);
    let mut x26x: Vec<String> = Vec::new();
    if let Some(l) = level {
        if qsv {
            let n: f32 = l.parse().unwrap_or(4.1);
            a.extend(["-level".into(), ((n * 10.0).round() as u32).to_string()]);
        } else if codec == "libx265" {
            x26x.push(format!("level-idc={l}"));
        } else {
            a.extend(["-level:v".into(), l.into()]);
        }
    }
    // speed / quality
    let preset = f.preset.min(3);
    if soft {
        let (pr, tune) = [("veryfast", true), ("ultrafast", true), ("fast", false), ("medium", false)][preset];
        a.extend(["-preset".into(), pr.into()]);
        if tune {
            a.extend(["-tune".into(), "zerolatency".into()]);
        }
    } else if nvenc {
        let (pr, tune) = [("p4", Some("ll")), ("p1", Some("ull")), ("p5", None), ("p7", Some("hq"))][preset];
        a.extend(["-preset".into(), pr.into()]);
        if let Some(t) = tune {
            a.extend(["-tune".into(), t.into()]);
        }
        if p.strict_cbr || p.nal_cbr {
            a.extend(["-rc".into(), "cbr".into()]);
        }
        if p.nal_cbr {
            a.extend(["-cbr_padding".into(), "1".into()]);
        }
    } else if qsv {
        let pr = ["veryfast", "veryfast", "medium", "veryslow"][preset];
        a.extend(["-preset".into(), pr.into()]);
    }
    if p.nal_cbr {
        if codec == "libx264" {
            a.extend(["-x264-params".into(), "nal-hrd=cbr:force-cfr=1".into()]);
        } else if codec == "libx265" {
            x26x.push("hrd=1".into());
            x26x.push("strict-cbr=1".into());
        }
    }
    if codec == "libx265" && !x26x.is_empty() {
        a.extend(["-x265-params".into(), x26x.join(":")]);
    }
    if hevc {
        // so players recognise H.265 in all containers
        a.extend(["-tag:v".into(), "hvc1".into()]);
    }
    let ak = f.akbps.clamp(32, 512);
    a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{ak}k"), "-ar".into(), "48000".into(), "-ac".into(), "2".into()]);
    StreamPlan { width: w, height: h, vkbps: vk, akbps: ak, source: f.source.min(8), sound: f.sound.min(crate::audio::N_BUS), args: a }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[String], secs: &str, out: &str) -> std::process::Output {
        crate::media::ffmpeg_cmd("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30", "-f", "lavfi", "-i", "sine=f=440:r=48000"])
            .args(["-t", secs])
            .args(args)
            .args(["-f", "mpegts", "-y", out])
            .output()
            .unwrap()
    }

    /// Every combination the window offers gives working ffmpeg options (software encoders).
    #[test]
    fn fine_settings_encode() {
        let dir = std::env::temp_dir().join(format!("takedeck-sq-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("t.ts").to_string_lossy().to_string();
        let mut p = StreamProfile::default();
        p.strict_cbr = true;
        p.nal_cbr = true;
        p.threads = 2;
        p.key_secs = 1.0;
        let cases = [
            StreamFine { codec: 0, profile: 0, level: 3, preset: 1, fit: 0, width: 854, height: 480, vkbps: 1200, ..StreamFine::default() },
            StreamFine { codec: 0, profile: 2, level: 5, preset: 3, fit: 2, width: 720, height: 720, vkbps: 2500, ..StreamFine::default() },
            StreamFine { codec: 1, profile: 1, level: 3, preset: 0, fit: 1, width: 1280, height: 720, vkbps: 2000, ..StreamFine::default() },
        ];
        for (i, f) in cases.iter().enumerate() {
            let d = StreamDest { use_fine: true, fine: f.clone(), ..StreamDest::default() };
            let pl = plan(&d, &p, 30.0, 16.0 / 9.0, None);
            let o = run(&pl.args, "2", &out);
            assert!(o.status.success(), "Fall {i}: {}", String::from_utf8_lossy(&o.stderr));
            let probe = std::process::Command::new("ffprobe")
                .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=codec_name,width,height", "-of", "csv=p=0"])
                .arg(&out)
                .output()
                .unwrap();
            let txt = String::from_utf8_lossy(&probe.stdout).lines().next().unwrap_or("").trim().to_string();
            let want = format!("{},{},{}", if f.codec == 1 { "hevc" } else { "h264" }, f.width, f.height);
            assert_eq!(txt, want, "Fall {i}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Key pictures come every second when asked for.
    #[test]
    fn key_pictures_on_time() {
        let dir = std::env::temp_dir().join(format!("takedeck-key-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("k.ts").to_string_lossy().to_string();
        let mut p = StreamProfile::default();
        p.key_secs = 1.0;
        let d = StreamDest { quality: 4, ..StreamDest::default() };
        let pl = plan(&d, &p, 30.0, 16.0 / 9.0, None);
        assert!(run(&pl.args, "4", &out).status.success());
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-skip_frame", "nokey", "-show_entries", "frame=pts_time", "-of", "csv=p=0"])
            .arg(&out)
            .output()
            .unwrap();
        let keys = String::from_utf8_lossy(&probe.stdout).lines().filter(|l| !l.trim().is_empty()).count();
        let _ = std::fs::remove_dir_all(&dir);
        assert!((4..=5).contains(&keys), "{keys} Schlüsselbilder");
    }

    /// Graphics-card encoders with all options – only where the card is there.
    #[test]
    fn fine_settings_graphics_card() {
        let dir = std::env::temp_dir().join(format!("takedeck-sqhw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("t.ts").to_string_lossy().to_string();
        let mut p = StreamProfile::default();
        p.strict_cbr = true;
        p.nal_cbr = true;
        for hw in [("h264_nvenc", "hevc_nvenc"), ("h264_qsv", "hevc_qsv")] {
            // is the card there at all?
            let plain = run(&["-c:v".into(), hw.0.into()], "1", &out);
            if !plain.status.success() {
                eprintln!("{} nicht vorhanden", hw.0);
                continue;
            }
            for codec in 0..2 {
                for preset in 0..4 {
                    let f = StreamFine { codec, preset, level: 3, profile: 2, width: 1280, height: 720, vkbps: 3000, ..StreamFine::default() };
                    let d = StreamDest { use_fine: true, hw: true, fine: f, ..StreamDest::default() };
                    let pl = plan(&d, &p, 30.0, 16.0 / 9.0, Some(hw));
                    let o = run(&pl.args, "1", &out);
                    let name = if codec == 1 { hw.1 } else { hw.0 };
                    let plain = run(&["-c:v".into(), name.into()], "1", &out);
                    if !plain.status.success() {
                        eprintln!("{name} nicht vorhanden");
                        continue;
                    }
                    assert!(o.status.success(), "{name} Stufe {preset}: {}", String::from_utf8_lossy(&o.stderr));
                    eprintln!("{name} Stufe {preset} ok");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every file type of the multi recording works, including splitting into several files.
    #[test]
    fn multi_recording_formats() {
        use crate::settings::McCfg;
        let dir = std::env::temp_dir().join(format!("takedeck-mc-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cases = [
            McCfg { format: 0, safe: 0, ..McCfg::default() },
            McCfg { format: 0, safe: 1, ..McCfg::default() },
            McCfg { format: 0, safe: 2, codec: 1, ..McCfg::default() },
            McCfg { format: 1, profile: 0, ..McCfg::default() },
            McCfg { format: 2, ..McCfg::default() },
            McCfg { format: 3, ..McCfg::default() },
            McCfg { format: 4, ..McCfg::default() },
        ];
        for (i, c) in cases.iter().enumerate() {
            let (a, ext, remux) = c.args(30.0, None, true);
            assert_eq!(remux, i == 1);
            let out = dir.join(format!("f{i}.{ext}")).to_string_lossy().to_string();
            let o = crate::media::ffmpeg_cmd("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30", "-f", "lavfi", "-i", "sine=f=440:r=48000", "-t", "2"])
                .args(&a)
                .args(["-y", &out])
                .output()
                .unwrap();
            assert!(o.status.success(), "Fall {i}: {}", String::from_utf8_lossy(&o.stderr));
            assert!(std::fs::metadata(&out).unwrap().len() > 1000, "Fall {i}");
        }
        // a new file every minute: 2.5 minutes of picture give 3 files (fast, small picture)
        let c = McCfg { format: 1, split_min: 1, mbps: 1, ..McCfg::default() };
        let (a, ext, _) = c.args(10.0, None, false);
        let out = dir.join(format!("teil_%03d.{ext}")).to_string_lossy().to_string();
        let o = crate::media::ffmpeg_cmd("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10", "-t", "150"])
            .args(&a)
            .args(["-y", &out])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let parts = std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("teil_")).count();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(parts, 3);
    }
}
