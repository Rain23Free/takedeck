//! Multi recording: every chosen output and source at the same time, each as its own file.

use super::*;
use crate::extras::WavRecorder;
use std::time::{Duration, Instant};

/// One running track of the multi recording.
pub(crate) struct McTrack {
    pub label: String,
    /// Output number (0-7) or source id.
    pub what: McWhat,
    pub enc: Option<Encoder>,
    pub wav: Option<WavRecorder>,
    /// Folder, file name without ending, ending (for turning MKV into MP4 afterwards).
    pub dir: PathBuf,
    pub stem: String,
    pub remux: bool,
    pub error: String,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum McWhat {
    Output(usize),
    Input(u32),
}

impl MixerApp {
    pub(super) fn mc_dir(&self) -> PathBuf {
        if self.settings.mc.folder.trim().is_empty() {
            self.target_dir()
        } else {
            PathBuf::from(self.settings.mc.folder.trim())
        }
    }

    /// What an output shows, in words.
    pub(super) fn output_label(&self, k: usize) -> String {
        let Some(o) = self.settings.outputs.get(k) else {
            return String::new();
        };
        match o.source {
            1 => "Vorschau".into(),
            2 => self.get(Some(o.input)).map_or("(Quelle fehlt)".into(), |i| i.name.clone()),
            _ => "Sendung".into(),
        }
    }

    pub(super) fn start_single(&mut self) {
        let dir = self.mc_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.say(format!("Ordner nicht anlegbar: {e}"));
            return;
        }
        let fps = self.fps();
        let cfg = self.settings.mc.clone();
        let hw = crate::extras::hw_encoders().flatten();
        let mut problems = Vec::new();
        self.mc_off.clear();
        let mut wanted: Vec<McWhat> = cfg.outputs.iter().enumerate().filter(|(_, on)| **on).map(|(k, _)| McWhat::Output(k)).collect();
        wanted.extend(self.single_inputs.iter().map(|id| McWhat::Input(*id)));
        for what in wanted {
            // picture source, size, sound of the track and its name
            let (label, pic, own_sound): (String, Option<(u32, u32, media::FrameSlot)>, Option<Receiver<Vec<f32>>>) = match what {
                McWhat::Output(k) => {
                    let Some(o) = self.settings.outputs.get(k).cloned() else { continue };
                    let key = self.out_key(&o);
                    self.mc_off.push(key);
                    let slot = self.off_jobs.entry(key).or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(None))).clone();
                    let snd = (cfg.sound == 0).then(|| self.out_sound(&o));
                    (format!("Ausgang {}", k + 1), Some((key.1, key.2, slot)), snd)
                }
                McWhat::Input(id) => {
                    let Some(inp) = self.get(Some(id)) else { continue };
                    let name = inp.name.clone();
                    let has_sound = inp.kind.has_audio();
                    let sound_only = matches!(inp.kind, SourceKind::AudioIn { .. });
                    let snd = (cfg.sound == 0 && has_sound).then(|| self.audio.add_sink(Some(id)));
                    if sound_only {
                        (name, None, snd)
                    } else if let Some(feed) = self.feeds.get(&id) {
                        // cameras and videos: their own full pictures
                        (name, Some((media::FEED_W, media::FEED_H, feed.slot.clone())), snd)
                    } else {
                        // titles, pictures, colours …: drawn for the recording
                        let (w, h) = self.out_size();
                        let key = (OffWhat::Input(id), w, h, false);
                        self.mc_off.push(key);
                        let slot = self.off_jobs.entry(key).or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(None))).clone();
                        (name, Some((w, h, slot)), snd)
                    }
                }
            };
            let sound = match cfg.sound {
                0 => own_sound,
                1 => Some(self.audio.add_sink(None)),
                c => settings::bus_of_choice(c).map(|b| self.audio.add_bus_sink(b)),
            };
            let stem = self.file_name(&label);
            let mut track = McTrack { label: label.clone(), what, enc: None, wav: None, dir: dir.clone(), stem: stem.clone(), remux: false, error: String::new() };
            match pic {
                None => {
                    // sound-only source: a WAV file
                    match sound {
                        Some(rx) => match WavRecorder::start(dir.join(format!("{stem}.wav")).to_string_lossy().to_string(), rx) {
                            Ok(w) => track.wav = Some(w),
                            Err(e) => problems.push(format!("{label}: {e}")),
                        },
                        None => problems.push(format!("{label}: ohne Ton nichts aufzunehmen")),
                    }
                }
                Some((w, h, slot)) => {
                    let with_sound = sound.is_some();
                    let (args, ext, remux) = cfg.args(fps, hw, with_sound);
                    let name = if cfg.split_min > 0 && cfg.format != 4 { format!("{stem}_%03d.{ext}") } else { format!("{stem}.{ext}") };
                    let target = dir.join(name).to_string_lossy().to_string();
                    // the same sound once more as WAV
                    let (sound, wav_rx) = if cfg.wav && with_sound {
                        let extra = match (cfg.sound, what) {
                            (0, McWhat::Input(id)) => Some(self.audio.add_sink(Some(id))),
                            (0, McWhat::Output(k)) => self.settings.outputs.get(k).cloned().map(|o| self.out_sound(&o)),
                            (1, _) => Some(self.audio.add_sink(None)),
                            (c, _) => settings::bus_of_choice(c).map(|b| self.audio.add_bus_sink(b)),
                        };
                        (sound, extra)
                    } else {
                        (sound, None)
                    };
                    match Encoder::start(&self.ffmpeg(), w, h, fps, slot, sound, args, target) {
                        Ok(e) => {
                            track.enc = Some(e);
                            track.remux = remux;
                        }
                        Err(e) => problems.push(format!("{label}: {e}")),
                    }
                    if let Some(rx) = wav_rx {
                        if let Ok(w) = WavRecorder::start(dir.join(format!("{stem}.wav")).to_string_lossy().to_string(), rx) {
                            track.wav = Some(w);
                        }
                    }
                }
            }
            if track.enc.is_some() || track.wav.is_some() {
                self.mc_tracks.push(track);
            }
        }
        if self.mc_tracks.is_empty() {
            self.mc_off.clear();
            self.say(format!("Mehrfach-Aufnahme nicht gestartet: {}", if problems.is_empty() { "nichts gewählt".to_string() } else { problems.join(" · ") }));
            self.show_single = true;
            return;
        }
        self.single_rec = Some(self.now);
        if problems.is_empty() {
            self.say(format!("Mehrfach-Aufnahme: {} Spuren laufen → {}", self.mc_tracks.len(), dir.display()));
        } else {
            self.say(format!("Mehrfach-Aufnahme: {} Spuren laufen. Nicht möglich: {}", self.mc_tracks.len(), problems.join(" · ")));
        }
    }

    pub(super) fn stop_single(&mut self) {
        let n = self.mc_tracks.len();
        let ffmpeg = self.ffmpeg();
        let tracks: Vec<McTrack> = self.mc_tracks.drain(..).collect();
        for t in tracks {
            if let Some(w) = &t.wav {
                w.stop();
            }
            let Some(e) = t.enc else { continue };
            e.stop();
            if t.remux {
                // after the end: MKV → MP4 without new compression, the MKV goes when that worked
                let tx = self.mc_msgs.0.clone();
                let ffmpeg = ffmpeg.clone();
                let (dir, stem, label) = (t.dir.clone(), t.stem.clone(), t.label.clone());
                std::thread::spawn(move || {
                    let until = Instant::now() + Duration::from_secs(120);
                    while !e.is_done() && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    let files: Vec<PathBuf> = std::fs::read_dir(&dir)
                        .map(|r| {
                            r.flatten()
                                .map(|f| f.path())
                                .filter(|p| {
                                    let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                    n.starts_with(&stem) && n.ends_with(".mkv")
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut ok = 0;
                    for f in &files {
                        let mp4 = f.with_extension("mp4");
                        let st = crate::media::ffmpeg_cmd(&ffmpeg)
                            .args(["-hide_banner", "-loglevel", "error", "-i"])
                            .arg(f)
                            .args(["-c", "copy", "-movflags", "+faststart", "-y"])
                            .arg(&mp4)
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status();
                        if st.is_ok_and(|s| s.success()) && std::fs::metadata(&mp4).is_ok_and(|m| m.len() > 0) {
                            let _ = std::fs::remove_file(f);
                            ok += 1;
                        }
                    }
                    let _ = tx.send(if ok == files.len() {
                        format!("Mehrfach-Aufnahme {label}: als MP4 gespeichert")
                    } else {
                        format!("Mehrfach-Aufnahme {label}: {} von {} Dateien umgewandelt – die MKV-Dateien bleiben erhalten", ok, files.len())
                    });
                });
            } else {
                self.finishing.push((format!("Mehrfach-Aufnahme ({n})"), e));
            }
        }
        self.mc_off.clear();
        self.single_rec = None;
    }

    /// Watch the tracks while recording, collect messages of finished conversions.
    pub(super) fn poll_multi(&mut self, msgs: &mut Vec<String>) {
        while let Ok(m) = self.mc_msgs.1.try_recv() {
            msgs.push(m);
        }
        if self.single_rec.is_none() {
            return;
        }
        let mut failed = Vec::new();
        for t in &mut self.mc_tracks {
            if t.enc.as_ref().is_some_and(|e| e.is_done()) {
                let e = t.enc.take().unwrap();
                t.error = e.message();
                failed.push(format!("{}: {}", t.label, t.error));
            }
        }
        if !failed.is_empty() {
            msgs.push(format!("Mehrfach-Aufnahme abgebrochen: {}", failed.join(" · ")));
        }
        if self.mc_tracks.iter().all(|t| t.enc.is_none() && t.wav.is_none()) {
            self.mc_tracks.clear();
            self.mc_off.clear();
            self.single_rec = None;
        }
    }

    pub(super) fn ui_single_window(&mut self, ctx: &egui::Context) {
        if !self.show_single {
            return;
        }
        let mut open = true;
        let mut toggle = false;
        let running = self.single_rec;
        let hw_text = crate::extras::hw_encoder_text();
        let dir = self.mc_dir();
        let out_labels: Vec<String> = (0..self.settings.outputs.len()).map(|k| self.output_label(k)).collect();
        egui::Window::new("Mehrfach-Aufnahme").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.label(
                RichText::new("Jeder angehakte Ausgang und jede angehakte Quelle wird gleichzeitig als eigene Datei aufgenommen.")
                    .small()
                    .color(Color32::from_gray(160)),
            );
            ui.add_space(6.0);
            let busy = running.is_some();
            ui.add_enabled_ui(!busy, |ui| {
                let c = &mut self.settings.mc;
                // format tabs
                ui.horizontal(|ui| {
                    for (k, n) in settings::MC_FORMATS.iter().enumerate() {
                        let b = egui::Button::new(RichText::new(*n).strong())
                            .corner_radius(10)
                            .fill(if c.format == k { ACCENT } else { Color32::from_gray(50) });
                        if ui.add(b).clicked() {
                            c.format = k;
                        }
                    }
                });
                ui.add_space(4.0);
                Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(620.0);
                    egui::Grid::new("mccfg").num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                        if c.format == 4 {
                            ui.label("ffmpeg-Optionen");
                            ui.add(egui::TextEdit::multiline(&mut c.custom).desired_rows(2).desired_width(440.0).font(egui::TextStyle::Monospace));
                            ui.end_row();
                            ui.label("Dateiendung");
                            ui.add(egui::TextEdit::singleline(&mut c.custom_ext).desired_width(80.0));
                            ui.end_row();
                        } else {
                            if matches!(c.format, 0 | 1) {
                                ui.label("Bild");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("mc_codec").selected_text(settings::MC_CODECS[c.codec.min(1)]).show_ui(ui, |ui| {
                                        for (k, n) in settings::MC_CODECS.iter().enumerate() {
                                            ui.selectable_value(&mut c.codec, k, *n);
                                        }
                                    });
                                    ui.add(egui::DragValue::new(&mut c.mbps).range(1..=400).suffix(" Mbit/s"));
                                    if c.codec == 0 {
                                        egui::ComboBox::from_id_salt("mc_prof").selected_text(settings::STREAM_PROFILES[c.profile.min(2)]).show_ui(ui, |ui| {
                                            for (k, n) in settings::STREAM_PROFILES.iter().enumerate() {
                                                ui.selectable_value(&mut c.profile, k, *n);
                                            }
                                        });
                                    }
                                });
                                ui.end_row();
                                ui.label("Grafikkarte");
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut c.hw, "Grafikkarten-Encoder verwenden");
                                    if c.hw {
                                        ui.label(RichText::new(&hw_text).small().color(Color32::from_gray(160)));
                                    }
                                });
                                ui.end_row();
                                ui.label("Ton-Datenrate");
                                egui::ComboBox::from_id_salt("mc_ak").selected_text(format!("{} kbit/s", c.akbps)).show_ui(ui, |ui| {
                                    for r in [96, 128, 160, 192, 256, 320] {
                                        ui.selectable_value(&mut c.akbps, r, format!("{r} kbit/s"));
                                    }
                                });
                                ui.end_row();
                            }
                            if c.format == 0 {
                                ui.label("Absturzschutz");
                                egui::ComboBox::from_id_salt("mc_safe").width(380.0).selected_text(settings::MC_SAFE[c.safe.min(2)]).show_ui(ui, |ui| {
                                    for (k, n) in settings::MC_SAFE.iter().enumerate() {
                                        ui.selectable_value(&mut c.safe, k, *n);
                                    }
                                });
                                ui.end_row();
                            }
                        }
                        ui.label("Ton");
                        egui::ComboBox::from_id_salt("mc_snd").selected_text(settings::MC_SOUND[c.sound.min(9)]).show_ui(ui, |ui| {
                            for (k, n) in settings::MC_SOUND.iter().enumerate() {
                                ui.selectable_value(&mut c.sound, k, *n);
                            }
                        });
                        ui.end_row();
                        ui.label("Neue Datei alle");
                        ui.add_enabled(
                            c.format != 4,
                            egui::DragValue::new(&mut c.split_min).range(0..=600).custom_formatter(|v, _| if v < 0.5 { "nie".into() } else { format!("{v:.0} min") }),
                        );
                        ui.end_row();
                    });
                });
            });
            ui.add_space(6.0);
            // list of tracks
            let now = self.now;
            let rows_out: Vec<(usize, String)> = out_labels.iter().cloned().enumerate().collect();
            let show_audio = self.settings.mc.show_audio_only;
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                egui::Grid::new("mclist").num_columns(5).striped(true).spacing(vec2(14.0, 5.0)).show(ui, |ui| {
                    for h in ["Spur", "Zeigt", "Dauer", "Wiederholte Bilder", "Ordner"] {
                        ui.label(RichText::new(h).small().strong().color(Color32::from_gray(170)));
                    }
                    ui.end_row();
                    let track_info = |what: McWhat| -> (String, String) {
                        match self.mc_tracks.iter().find(|t| t.what == what) {
                            Some(t) => {
                                let d = running.map_or(String::new(), |s| hms(now - s));
                                let rep = t.enc.as_ref().map_or(if t.wav.is_some() { "nur Ton".to_string() } else { t.error.clone() }, |e| {
                                    let f = e.frames.load(Ordering::Relaxed).max(1);
                                    let r = e.repeats.load(Ordering::Relaxed);
                                    format!("{r} ({:.1} %)", r as f64 * 100.0 / f as f64)
                                });
                                (d, rep)
                            }
                            None => ("—".into(), "—".into()),
                        }
                    };
                    for (k, label) in &rows_out {
                        let mut on = self.settings.mc.outputs.get(*k).copied().unwrap_or(false);
                        if ui.add_enabled(!busy, egui::Checkbox::new(&mut on, format!("Ausgang {}", k + 1))).changed() {
                            if self.settings.mc.outputs.len() < 8 {
                                self.settings.mc.outputs.resize(8, false);
                            }
                            self.settings.mc.outputs[*k] = on;
                        }
                        ui.label(label);
                        let (d, rep) = track_info(McWhat::Output(*k));
                        ui.label(d);
                        ui.label(rep);
                        ui.label(RichText::new(dir.display().to_string()).small());
                        ui.end_row();
                    }
                    for inp in self.inputs.iter() {
                        let sound_only = matches!(inp.kind, SourceKind::AudioIn { .. });
                        if sound_only && !show_audio {
                            continue;
                        }
                        let mut on = self.single_inputs.contains(&inp.id);
                        if ui.add_enabled(!busy, egui::Checkbox::new(&mut on, inp.name.as_str())).changed() {
                            if on {
                                self.single_inputs.push(inp.id);
                            } else {
                                self.single_inputs.retain(|i| *i != inp.id);
                            }
                        }
                        ui.label(if sound_only { "nur Ton (WAV)" } else if self.feeds.contains_key(&inp.id) { "eigenes Bild" } else { "gezeichnetes Bild" });
                        let (d, rep) = track_info(McWhat::Input(inp.id));
                        ui.label(d);
                        ui.label(rep);
                        ui.label(RichText::new(dir.display().to_string()).small());
                        ui.end_row();
                    }
                });
            });
            ui.add_space(6.0);
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.settings.mc.show_audio_only, "Auch reine Tonquellen zeigen");
                    ui.checkbox(&mut self.settings.mc.wav, "Ton jeder Spur zusätzlich als WAV");
                });
                ui.horizontal(|ui| {
                    if ui.button("Speicherort ändern …").clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_title("Ordner für die Mehrfach-Aufnahme").pick_folder() {
                            self.settings.mc.folder = p.to_string_lossy().to_string();
                        }
                    }
                    if !self.settings.mc.folder.is_empty() && ui.button("Normaler Aufnahme-Ordner").clicked() {
                        self.settings.mc.folder.clear();
                    }
                    ui.label(RichText::new(dir.display().to_string()).small().color(Color32::from_gray(160)));
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let txt = if busy { "Stoppen" } else { "Start" };
                if ui.add(pill_button(txt, if busy { RED } else { ACCENT })).clicked() {
                    toggle = true;
                }
                if let Some(s) = running {
                    ui.label(RichText::new(format!("läuft {} · {} Spuren", hms(now - s), self.mc_tracks.len())).color(Color32::from_rgb(240, 120, 110)));
                }
            });
        });
        if toggle {
            self.toggle_single();
        }
        if !open {
            self.show_single = false;
            if self.screenshot.is_none() {
                let _ = self.settings.save();
            }
        }
    }
}
