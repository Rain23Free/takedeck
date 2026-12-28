//! Tool windows from the Extras menu: bus management, shortcut buttons, statistics,
//! diagnosis and opening the browser remote.

use super::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Counters for the statistics window.
#[derive(Default)]
pub(crate) struct InStat {
    last_seq: u64,
    pub received: u64,
    /// Pictures that came from the source but were never shown (replaced before drawing).
    pub skipped: u64,
    last_missed: u64,
    /// Times the source started again (file looped, camera reconnected).
    pub restarts: u64,
    window_start: f64,
    window_frames: u64,
    pub fps: f32,
}

#[derive(Default)]
pub(crate) struct Tools {
    pub show_buses: bool,
    pub show_shortcuts: bool,
    pub show_stats: bool,
    pub stats_tab: usize,
    pub stats_frozen: bool,
    pub inputs: HashMap<u32, InStat>,
    /// Drawing of the user interface: frames, frames that came too late.
    pub ui_frames: u64,
    pub ui_late: u64,
    pub show_diag: bool,
    pub diag: Option<Arc<Mutex<Option<String>>>>,
}

pub(crate) fn open_external(target: &str) {
    let _ = std::process::Command::new("explorer").arg(target).spawn();
}

impl MixerApp {
    /// Called every frame: counts pictures per source and late drawing.
    pub(super) fn count_stats(&mut self) {
        if self.tools.stats_frozen {
            return;
        }
        let now = self.now;
        let fps = self.fps().max(1.0);
        self.tools.ui_frames += 1;
        if self.dt > 1.5 / fps.min(60.0) && self.tools.ui_frames > 30 {
            self.tools.ui_late += 1;
        }
        for (id, f) in &self.feeds {
            let s = f.seq.load(Ordering::Relaxed);
            let st = self.tools.inputs.entry(*id).or_default();
            if s < st.last_seq {
                st.restarts += 1;
                st.last_seq = 0;
            }
            if f.missed < st.last_missed {
                st.last_missed = 0;
            }
            st.skipped += f.missed - st.last_missed;
            st.last_missed = f.missed;
            if s > st.last_seq {
                let d = s - st.last_seq;
                st.received += d;
                st.window_frames += d;
                st.last_seq = s;
            }
            if now - st.window_start >= 1.0 {
                st.fps = (st.window_frames as f64 / (now - st.window_start).max(0.001)) as f32;
                st.window_start = now;
                st.window_frames = 0;
            }
        }
        for (id, (_, r, _)) in &self.net_recvs {
            let s = r.seq.load(Ordering::Relaxed);
            let st = self.tools.inputs.entry(*id).or_default();
            if s > st.last_seq {
                st.received += s - st.last_seq;
                st.window_frames += s - st.last_seq;
                st.last_seq = s;
            }
            if now - st.window_start >= 1.0 {
                st.fps = (st.window_frames as f64 / (now - st.window_start).max(0.001)) as f32;
                st.window_start = now;
                st.window_frames = 0;
            }
        }
    }

    pub(super) fn ui_tools(&mut self, ctx: &egui::Context) {
        self.ui_bus_manager(ctx);
        self.ui_shortcut_buttons(ctx);
        self.ui_stats(ctx);
        self.ui_scopes(ctx);
        self.ui_diag(ctx);
        self.ui_service(ctx);
    }

    pub(super) fn open_web_remote(&mut self) {
        if !self.settings.web_enabled {
            self.settings.web_enabled = true;
            if self.screenshot.is_none() {
                let _ = self.settings.save();
            }
            self.say("Fernsteuerung im Browser eingeschaltet.");
        }
        let url = format!("http://127.0.0.1:{}/", self.settings.web_port);
        if self.screenshot.is_none() {
            open_external(&url);
        }
    }

    fn ui_bus_manager(&mut self, ctx: &egui::Context) {
        if !self.tools.show_buses {
            return;
        }
        self.audio_outs.complete();
        self.settings.bus_devices.resize(audio::N_BUS, String::new());
        let mut devices = self.audio.outputs.lock().unwrap().clone();
        devices.extend(crate::asio::names(false));
        let mut open = true;
        let mut fx: Option<usize> = None;
        let mut save = false;
        egui::Window::new("Ton-Busse").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label(
                RichText::new("Busse sind eigene Tonmischungen neben der Summe – z. B. Rückkanal, Saal, Übersetzung oder Aufnahme ohne Musik.")
                    .small()
                    .color(Color32::from_gray(160)),
            );
            ui.add_space(6.0);
            egui::Grid::new("busman").num_columns(7).striped(true).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                for h in ["Bus", "Name", "Im Mischer", "Tonausgang", "Lautstärke", "Stumm", ""] {
                    ui.label(RichText::new(h).small().strong().color(Color32::from_gray(170)));
                }
                ui.end_row();
                for k in 0..audio::N_BUS {
                    ui.label(RichText::new(["A", "B", "C", "D", "E", "F", "G"][k]).strong());
                    ui.add(egui::TextEdit::singleline(&mut self.audio_outs.bus_names[k]).hint_text(audio::BUS_NAMES[k]).desired_width(120.0).min_size(vec2(110.0, 0.0)));
                    ui.checkbox(&mut self.audio_outs.bus_shown[k], "");
                    let dev = &mut self.settings.bus_devices[k];
                    let shown = if dev.is_empty() { "aus".to_string() } else { dev.clone() };
                    egui::ComboBox::from_id_salt(("bm_dev", k)).width(200.0).selected_text(shown).show_ui(ui, |ui| {
                        if ui.selectable_value(dev, String::new(), "aus").changed() {
                            save = true;
                        }
                        for d in &devices {
                            if ui.selectable_value(dev, d.clone(), d.as_str()).changed() {
                                save = true;
                            }
                        }
                    });
                    ui.add(egui::Slider::new(&mut self.audio_outs.bus_volume[k], 0.0..=1.0).show_value(false));
                    ui.checkbox(&mut self.audio_outs.bus_muted[k], "");
                    if ui.button("⚙").on_hover_text("Ton-Bearbeitung des Busses").clicked() {
                        fx = Some(k + 1);
                    }
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            ui.label(RichText::new("Welche Quelle geht auf welchen Bus").strong());
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                egui::Grid::new("busmatrix").num_columns(audio::N_BUS + 2).striped(true).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                    ui.label("");
                    ui.label(RichText::new("Summe").small());
                    for k in 0..audio::N_BUS {
                        ui.label(RichText::new(self.audio_outs.name(k)).small());
                    }
                    ui.end_row();
                    for inp in self.inputs.iter_mut().filter(|i| i.kind.has_audio()) {
                        ui.label(inp.name.as_str());
                        ui.checkbox(&mut inp.audio_on, "");
                        for k in 0..audio::N_BUS {
                            let mut on = inp.bus_bits() & (1 << k) != 0;
                            if ui.checkbox(&mut on, "").changed() {
                                inp.set_bus(k, on);
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(k) = fx {
            self.fx_tab = 0;
            self.fx_window = Some(FxTarget::Out(k));
        }
        if save && self.screenshot.is_none() {
            let _ = self.settings.save();
        }
        if !open {
            self.tools.show_buses = false;
        }
    }

    fn ui_shortcut_buttons(&mut self, ctx: &egui::Context) {
        if !self.tools.show_shortcuts {
            return;
        }
        let mut open = true;
        let mut run = None;
        let mut edit = false;
        let mut web = false;
        let list = self.settings.shortcuts.clone();
        let scripts: Vec<String> = self.settings.scripts.iter().map(|s| s.name.clone()).collect();
        let mut run_script = None;
        egui::Window::new("Kurzbefehle").open(&mut open).collapsible(false).resizable(true).default_width(640.0).show(ctx, |ui| {
            ui.label(RichText::new("Ein Klick führt den Befehl aus – wie die Taste dazu.").small().color(Color32::from_gray(160)));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (k, sc) in list.iter().enumerate() {
                        let b = egui::Button::new(RichText::new(format!("{}\n{}", sc.what(), settings::key_label(&sc.key))).size(12.0))
                            .min_size(vec2(150.0, 46.0))
                            .corner_radius(8)
                            .fill(Color32::from_rgb(44, 52, 66));
                        if ui.add(b).clicked() {
                            run = Some(k);
                        }
                    }
                    for (k, n) in scripts.iter().enumerate() {
                        let b = egui::Button::new(RichText::new(format!("Ablauf\n{n}")).size(12.0))
                            .min_size(vec2(150.0, 46.0))
                            .corner_radius(8)
                            .fill(Color32::from_rgb(52, 60, 44));
                        if ui.add(b).clicked() {
                            run_script = Some(k);
                        }
                    }
                });
                if list.is_empty() && scripts.is_empty() {
                    ui.label(RichText::new("Noch keine Tastenkürzel oder Abläufe – „Bearbeiten“ legt welche an.").color(Color32::from_gray(150)));
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(pill_button("Fernsteuerung im Browser", BTN)).clicked() {
                    web = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(pill_button("Bearbeiten", ACCENT)).clicked() {
                        edit = true;
                    }
                });
            });
        });
        if let Some(k) = run {
            if let Some(sc) = list.get(k) {
                self.run_action(sc.action, &sc.cmd);
            }
        }
        if let Some(k) = run_script {
            if let Some(sc) = self.settings.scripts.get(k).cloned() {
                self.start_script(&sc.name, &sc.text);
            }
        }
        if web {
            self.open_web_remote();
        }
        if edit {
            self.open_settings(Page::Tastenkuerzel);
        }
        if !open {
            self.tools.show_shortcuts = false;
        }
    }

    fn ui_stats(&mut self, ctx: &egui::Context) {
        if !self.tools.show_stats {
            return;
        }
        let mut open = true;
        let mut reset = false;
        let fps = self.fps();
        // rows of each tab
        let overview: Vec<[String; 6]> = {
            let mut v = Vec::new();
            let late = self.tools.ui_late;
            v.push([
                "Sendung (Zeichnen)".into(),
                "—".into(),
                format!("{late}"),
                "—".into(),
                format!("{}×{} · {:.0} B/s Ziel", self.out_size().0, self.out_size().1, fps),
                format!("Summe {}", if self.master_muted { "stumm" } else { "an" }),
            ]);
            for inp in &self.inputs {
                let st = self.tools.inputs.get(&inp.id);
                let video = if self.feeds.contains_key(&inp.id) || self.net_recvs.contains_key(&inp.id) {
                    format!("{}×{} · {:.1} B/s", media::feed_w(), media::feed_h(), st.map_or(0.0, |s| s.fps))
                } else {
                    "gezeichnet".into()
                };
                let audio_buf = self
                    .feeds
                    .get(&inp.id)
                    .and_then(|f| f.sound())
                    .and_then(|a| if let audio::StripSrc::Buf(b) | audio::StripSrc::File(b) = a { Some(b.lock().unwrap().len()) } else { None })
                    .or_else(|| self.afeeds.get(&inp.id).map(|a| a.buf.lock().unwrap().len()));
                let audio = match audio_buf {
                    Some(n) => format!("Puffer {} ms", n * 1000 / (audio::RATE as usize * 2)),
                    None if inp.kind.has_audio() => "—".into(),
                    None => "kein Ton".into(),
                };
                v.push([
                    inp.name.clone(),
                    st.map_or("—".into(), |s| format!("{} von {}", s.skipped, s.received)),
                    "—".into(),
                    st.map_or("—".into(), |s| s.restarts.to_string()),
                    video,
                    audio,
                ]);
            }
            v
        };
        let encoders: Vec<[String; 4]> = {
            let mut v: Vec<[String; 4]> = Vec::new();
            let mut add = |what: String, e: &Encoder| {
                let f = e.frames.load(Ordering::Relaxed);
                let r = e.repeats.load(Ordering::Relaxed);
                let state = if e.is_done() {
                    "beendet".to_string()
                } else if e.progress.load(Ordering::Relaxed) {
                    "läuft".into()
                } else {
                    "startet …".into()
                };
                v.push([what, format!("{f}"), format!("{r} ({:.1} %)", r as f64 * 100.0 / f.max(1) as f64), format!("{state} · {}", e.target)]);
            };
            if let Some(e) = &self.rec_enc {
                add("Aufnahme".into(), e);
            }
            if let Some(e) = &self.rec_enc2 {
                add("Aufnahme 2".into(), e);
            }
            for e in &self.stream_encs {
                add("Livestream".into(), e);
            }
            for t in &self.mc_tracks {
                if let Some(e) = &t.enc {
                    add(format!("Mehrfach · {}", t.label), e);
                }
            }
            let n = self.settings.outputs.len().max(1);
            for (k, o) in self.net_outs.iter().enumerate() {
                if let Some(e) = o.as_ref().and_then(|o| o.enc.as_ref()) {
                    add(format!("{} Ausgang {}", if k < n { "SRT" } else { "SDI" }, k % n + 1), e);
                }
            }
            v
        };
        let srt: Vec<[String; 2]> = {
            let mut v = Vec::new();
            for (k, o) in self.net_outs.iter().enumerate() {
                if let Some(o) = o {
                    let n = self.settings.outputs.len().max(1);
                    v.push([format!("Ausgang {} · {}", k % n + 1, if k < n { "SRT" } else { "SDI" }), o.state.clone()]);
                }
            }
            for (name, st, _) in self.stream_states() {
                v.push([name, st]);
            }
            v
        };
        let net: Vec<[String; 2]> = {
            let mut v = Vec::new();
            for ((k, p), (name, s)) in &self.net_sends {
                v.push([format!("Ausgang {} · {} „{name}“", k + 1, if *p == 0 { "NDI" } else { "OMT" }), s.state.lock().unwrap().clone()]);
            }
            for (name, s) in self.net_extra.values() {
                v.push([format!("„{name}“"), s.state.lock().unwrap().clone()]);
            }
            for (id, (name, r, _)) in &self.net_recvs {
                let err = r.error.lock().unwrap().clone();
                let n = self.get(Some(*id)).map_or(String::new(), |i| i.name.clone());
                v.push([format!("Empfang {n} ← „{name}“"), err.unwrap_or_else(|| format!("{} Bilder", r.seq.load(Ordering::Relaxed)))]);
            }
            v
        };
        let tab = &mut self.tools.stats_tab;
        let frozen = &mut self.tools.stats_frozen;
        egui::Window::new("Statistik").open(&mut open).collapsible(false).resizable(true).default_width(860.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (k, n) in ["Übersicht", "SRT", "Encoder", "NDI / OMT"].iter().enumerate() {
                    let b = egui::Button::new(RichText::new(*n).strong()).min_size(vec2(110.0, 28.0)).corner_radius(8).fill(if *tab == k { ACCENT } else { Color32::from_gray(50) });
                    if ui.add(b).clicked() {
                        *tab = k;
                    }
                }
            });
            ui.add_space(6.0);
            egui::ScrollArea::both().max_height(360.0).show(ui, |ui| {
                let head = |ui: &mut egui::Ui, h: &[&str]| {
                    for t in h {
                        ui.label(RichText::new(*t).small().strong().color(Color32::from_gray(170)));
                    }
                    ui.end_row();
                };
                match *tab {
                    0 => {
                        egui::Grid::new("st0").num_columns(6).striped(true).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
                            head(ui, &["Quelle", "Nicht gezeigte Bilder", "Zu spät gezeichnet", "Neustarts", "Bild", "Ton"]);
                            for r in &overview {
                                for c in r {
                                    ui.label(c);
                                }
                                ui.end_row();
                            }
                        });
                    }
                    1 => {
                        egui::Grid::new("st1").num_columns(2).striped(true).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
                            head(ui, &["Verbindung", "Zustand"]);
                            for r in &srt {
                                ui.label(&r[0]);
                                ui.label(&r[1]);
                                ui.end_row();
                            }
                        });
                        if srt.is_empty() {
                            ui.label(RichText::new("Keine SRT-Verbindung und kein Stream-Ziel eingerichtet.").color(Color32::from_gray(150)));
                        }
                    }
                    2 => {
                        egui::Grid::new("st2").num_columns(4).striped(true).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
                            head(ui, &["Encoder", "Bilder", "Wiederholt", "Zustand · Ziel"]);
                            for r in &encoders {
                                for c in r {
                                    ui.label(c);
                                }
                                ui.end_row();
                            }
                        });
                        if encoders.is_empty() {
                            ui.label(RichText::new("Gerade läuft keine Aufnahme, kein Stream und kein SRT-Ausgang.").color(Color32::from_gray(150)));
                        }
                    }
                    _ => {
                        egui::Grid::new("st3").num_columns(2).striped(true).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
                            head(ui, &["Sender / Empfänger", "Zustand"]);
                            for r in &net {
                                ui.label(&r[0]);
                                ui.label(&r[1]);
                                ui.end_row();
                            }
                        });
                        if net.is_empty() {
                            ui.label(RichText::new("Kein NDI- oder OMT-Sender und -Empfänger aktiv.").color(Color32::from_gray(150)));
                        }
                    }
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let t = if *frozen { "Weiterzählen" } else { "Anhalten" };
                if ui.add(pill_button(t, BTN)).on_hover_text("Zahlen einfrieren, um sie in Ruhe abzulesen").clicked() {
                    *frozen = !*frozen;
                }
                if ui.add(pill_button("Zurücksetzen", BTN)).on_hover_text("Alle Zähler auf 0").clicked() {
                    reset = true;
                }
            });
        });
        if reset {
            self.tools.inputs.clear();
            self.tools.ui_frames = 0;
            self.tools.ui_late = 0;
        }
        if !open {
            self.tools.show_stats = false;
        }
    }

    /// Looks at the computer in the background (once).
    pub(super) fn start_diag(&mut self) {
        if self.tools.diag.is_none() {
            let slot = Arc::new(Mutex::new(None));
            self.tools.diag = Some(slot.clone());
            let ffmpeg = self.ffmpeg();
            let mut known = vec![
                format!("TakeDeck {}", env!("CARGO_PKG_VERSION")),
                format!("Grafikkarten-Encoder: {}", crate::extras::hw_encoder_text()),
                format!("NDI: {}", match crate::netvideo::available(crate::netvideo::Proto::Ndi) { Ok(()) => "bereit".to_string(), Err(e) => e }),
                format!("Aufnahme-Ordner: {}", self.target_dir().display()),
                format!("Freier Platz dort: {}", media::free_bytes(&self.target_dir()).map_or("unbekannt".into(), |b| format!("{:.1} GB", b as f64 / 1e9))),
                format!("Ausgabe: {}×{} · {:.2} B/s", self.out_size().0, self.out_size().1, self.fps()),
                format!("Quellen: {} · Ton-Busse: {}", self.inputs.len(), audio::N_BUS),
            ];
            std::thread::spawn(move || {
                let ps = "$c=Get-CimInstance Win32_Processor | Select-Object -First 1; $o=Get-CimInstance Win32_OperatingSystem; $m=Get-CimInstance Win32_ComputerSystem; \
                          'Windows: '+$o.Caption+' '+$o.Version; 'Prozessor: '+$c.Name+' ('+$c.NumberOfLogicalProcessors+' Kerne)'; \
                          'Arbeitsspeicher: '+[math]::Round($m.TotalPhysicalMemory/1GB,1)+' GB'; \
                          Get-CimInstance Win32_VideoController | ForEach-Object { 'Grafik: '+$_.Name+' (Treiber '+$_.DriverVersion+')' }";
                let mut cmd = std::process::Command::new("powershell");
                cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps]);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                let sys = cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
                let ff = media::ffmpeg_cmd(&ffmpeg).arg("-version").output().map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string()).unwrap_or_else(|_| "ffmpeg nicht gefunden".into());
                let mut lines: Vec<String> = sys.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                lines.push(ff);
                lines.append(&mut known);
                *slot.lock().unwrap() = Some(lines.join("\n"));
            });
        }
    }

    fn ui_diag(&mut self, ctx: &egui::Context) {
        if !self.tools.show_diag {
            return;
        }
        self.start_diag();
        let text = self.tools.diag.as_ref().and_then(|d| d.lock().unwrap().clone());
        let mut open = true;
        let mut again = false;
        egui::Window::new("Diagnose").open(&mut open).collapsible(false).resizable(false).default_width(560.0).show(ctx, |ui| {
            match &text {
                None => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(18.0));
                        ui.label("Rechner wird untersucht (Windows, Prozessor, Grafik, ffmpeg) …");
                    });
                    ctx.request_repaint();
                }
                Some(t) => {
                    egui::Grid::new("diag").num_columns(2).striped(true).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                        for l in t.lines() {
                            let (a, b) = l.split_once(": ").unwrap_or((l, ""));
                            ui.label(RichText::new(a).strong());
                            ui.label(b);
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add(pill_button("In die Zwischenablage", ACCENT)).clicked() {
                            ctx.copy_text(t.clone());
                        }
                        if ui.add(pill_button("Neu prüfen", BTN)).clicked() {
                            again = true;
                        }
                    });
                }
            }
        });
        if again {
            self.tools.diag = None;
        }
        if !open {
            self.tools.show_diag = false;
            self.tools.diag = None;
        }
    }
}
