//! Windows "Medien umwandeln" and "Video-Werkzeuge".

use super::*;
use crate::convert::{self, Job, JobState};

#[derive(Default)]
pub(crate) struct ConvState {
    pub show_convert: bool,
    pub show_tools: bool,
    files: Vec<PathBuf>,
    target: usize,
    size: usize,
    folder: Option<PathBuf>,
    /// Video tools: chosen file, its length, from/to, exact cut, files to join.
    video: Option<PathBuf>,
    video_len: Option<f64>,
    from: f64,
    to: f64,
    exact: bool,
    join: Vec<PathBuf>,
    job: Option<(String, Job)>,
    result: Option<(bool, String, Vec<PathBuf>)>,
}

const VIDEO_EXT: [&str; 14] = ["mp4", "mov", "mxf", "avi", "mkv", "webm", "m4v", "mts", "m2ts", "mpg", "wmv", "gif", "ts", "flv"];

fn secs_text(v: f64) -> String {
    let t = v.max(0.0);
    format!("{:02}:{:02}:{:04.1}", (t / 3600.0) as u32, ((t / 60.0) as u32) % 60, t % 60.0)
}

impl MixerApp {
    /// Progress of the running job (shown in both windows); true while something runs.
    fn conv_progress(&mut self, ui: &mut egui::Ui) -> bool {
        let mut cancel = false;
        let mut running = false;
        if let Some((what, job)) = &self.conv.job {
            match job.state() {
                JobState::Running { step, of, part, label } => {
                    running = true;
                    Frame::new().fill(Color32::from_rgb(30, 36, 46)).corner_radius(8).inner_margin(Margin::same(8)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(16.0));
                            ui.label(format!("{what}: {label} ({} von {of})", step + 1));
                        });
                        let total = (step as f32 + part) / of.max(1) as f32;
                        ui.add(egui::ProgressBar::new(total).show_percentage().animate(true));
                        if ui.add(pill_button("Abbrechen", RED)).clicked() {
                            cancel = true;
                        }
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                JobState::Done(files) => {
                    let n = files.len();
                    self.conv.result = Some((true, format!("{what} fertig: {n} Datei(en)"), files));
                    self.conv.job = None;
                }
                JobState::Failed(e) => {
                    self.conv.result = Some((false, format!("{what} fehlgeschlagen: {e}"), Vec::new()));
                    self.conv.job = None;
                }
                JobState::Cancelled => {
                    self.conv.result = Some((false, format!("{what} abgebrochen"), Vec::new()));
                    self.conv.job = None;
                }
            }
        }
        if cancel {
            if let Some((_, j)) = &self.conv.job {
                j.cancel();
            }
        }
        let mut add: Option<PathBuf> = None;
        if !running {
            if let Some((ok, msg, files)) = &self.conv.result {
                ui.colored_label(if *ok { Color32::from_rgb(120, 210, 140) } else { Color32::from_rgb(240, 150, 120) }, msg);
                for f in files {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(f.display().to_string()).small());
                        let shows = f.extension().is_some_and(|e| e != "png") || f.exists();
                        if shows && ui.small_button("Als Quelle").on_hover_text("Diese Datei als neue Quelle hinzufügen").clicked() {
                            add = Some(f.clone());
                        }
                        if ui.small_button("Ordner").clicked() {
                            if let Some(d) = f.parent() {
                                tools::open_external(&d.to_string_lossy());
                            }
                        }
                    });
                }
            }
        }
        if let Some(f) = add {
            self.add_file_source(&f);
        }
        running
    }

    fn add_file_source(&mut self, f: &std::path::Path) {
        let path = f.to_string_lossy().to_string();
        let name = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let kind = if sources::PICTURE_EXT.contains(&ext.as_str()) {
            SourceKind::Image { path }
        } else {
            SourceKind::Video { path, looping: false }
        };
        let is_pic = matches!(kind, SourceKind::Image { .. });
        let id = self.add(Input::new(0, &name, kind));
        if is_pic {
            self.load_image(id, f.to_string_lossy().to_string());
        }
        self.say(format!("Quelle „{name}“ hinzugefügt"));
    }

    pub(super) fn ui_convert(&mut self, ctx: &egui::Context) {
        if self.conv.show_convert {
            let mut open = true;
            let mut start = false;
            egui::Window::new("Medien umwandeln").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.set_width(560.0);
                ui.label(RichText::new("Wandelt Video-, Ton- und Bilddateien in ein anderes Format um – z. B. damit sie in TakeDeck flüssig laufen.").small().color(Color32::from_gray(160)));
                ui.add_space(6.0);
                let running = self.conv.job.is_some();
                ui.add_enabled_ui(!running, |ui| {
                    ui.horizontal(|ui| {
                        {
                            let hit = ui.button("Dateien hinzufügen …").clicked();
                            if let Some(v) = crate::files::files("conv_files", hit, "Dateien zum Umwandeln", None) {
                                self.conv.files.extend(v);
                            }
                        }
                        if !self.conv.files.is_empty() && ui.button("Liste leeren").clicked() {
                            self.conv.files.clear();
                        }
                    });
                    let mut remove = None;
                    egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                        for (k, f) in self.conv.files.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if ui.small_button("✖").clicked() {
                                    remove = Some(k);
                                }
                                ui.label(f.display().to_string());
                            });
                        }
                        if self.conv.files.is_empty() {
                            ui.label(RichText::new("Noch keine Dateien gewählt.").color(Color32::from_gray(150)));
                        }
                    });
                    if let Some(k) = remove {
                        self.conv.files.remove(k);
                    }
                    ui.add_space(6.0);
                    egui::Grid::new("conv").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                        ui.label("Ziel-Format");
                        egui::ComboBox::from_id_salt("conv_t").width(380.0).selected_text(convert::TARGETS[self.conv.target]).show_ui(ui, |ui| {
                            for (k, n) in convert::TARGETS.iter().enumerate() {
                                ui.selectable_value(&mut self.conv.target, k, *n);
                            }
                        });
                        ui.end_row();
                        ui.label("Bildhöhe");
                        egui::ComboBox::from_id_salt("conv_s").selected_text(convert::SIZES[self.conv.size].0).show_ui(ui, |ui| {
                            for (k, (n, _)) in convert::SIZES.iter().enumerate() {
                                ui.selectable_value(&mut self.conv.size, k, *n);
                            }
                        });
                        ui.end_row();
                        ui.label("Speichern in");
                        ui.horizontal(|ui| {
                            let t = self.conv.folder.as_ref().map_or("neben der Originaldatei".to_string(), |d| d.display().to_string());
                            ui.label(RichText::new(t).small());
                            {
                                let hit = ui.button("Ordner …").clicked();
                                if let Some(p) = crate::files::folder("conv_folder", hit, "") {
                                    self.conv.folder = Some(p);
                                }
                            }
                            if self.conv.folder.is_some() && ui.small_button("✖").clicked() {
                                self.conv.folder = None;
                            }
                        });
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    if ui.add_enabled(!self.conv.files.is_empty(), pill_button("Umwandeln", ACCENT)).clicked() {
                        start = true;
                    }
                });
                ui.add_space(6.0);
                self.conv_progress(ui);
            });
            if start {
                let ffmpeg = self.ffmpeg();
                let steps = convert::convert_steps(&ffmpeg, &self.conv.files, self.conv.target, convert::SIZES[self.conv.size].1, self.conv.folder.as_deref());
                self.conv.result = None;
                self.conv.job = Some(("Umwandeln".into(), Job::start(&ffmpeg, steps)));
            }
            if !open {
                self.conv.show_convert = false;
            }
        }
        if self.conv.show_tools {
            self.ui_video_tools(ctx);
        }
    }

    fn ui_video_tools(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut run: Option<(String, Vec<convert::Step>)> = None;
        let ffmpeg = self.ffmpeg();
        egui::Window::new("Video-Werkzeuge").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.set_width(560.0);
            let running = self.conv.job.is_some();
            ui.add_enabled_ui(!running, |ui| {
                Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.set_width(540.0);
                    ui.label(RichText::new("Ein Video bearbeiten").strong());
                    ui.horizontal(|ui| {
                        {
                            let hit = ui.button("Video wählen …").clicked();
                            if let Some(f) = crate::files::file("conv_video", hit, "", ("Videos", &VIDEO_EXT)) {
                                let (ff, f2) = (ffmpeg.clone(), f.clone());
                                crate::files::work("conv_len", true, move || convert::duration(&ff, &f2));
                                self.conv.video_len = None;
                                self.conv.from = 0.0;
                                self.conv.to = 10.0;
                                self.conv.video = Some(f);
                            }
                        }
                        if let Some(d) = crate::files::work("conv_len", false, || None::<f64>) {
                            self.conv.video_len = d;
                            self.conv.to = d.unwrap_or(10.0);
                        }
                        if let Some(v) = &self.conv.video {
                            ui.label(RichText::new(v.display().to_string()).small());
                        }
                    });
                    if let Some(v) = self.conv.video.clone() {
                        let len = self.conv.video_len.unwrap_or(0.0);
                        ui.label(RichText::new(format!("Länge {}", secs_text(len))).small().color(Color32::from_gray(160)));
                        ui.horizontal(|ui| {
                            ui.label("Von");
                            ui.add(egui::DragValue::new(&mut self.conv.from).range(0.0..=len.max(0.1)).speed(0.1).custom_formatter(|x, _| secs_text(x)));
                            ui.label("bis");
                            ui.add(egui::DragValue::new(&mut self.conv.to).range(0.0..=len.max(0.1)).speed(0.1).custom_formatter(|x, _| secs_text(x)));
                            ui.checkbox(&mut self.conv.exact, "bildgenau (dauert länger)");
                        });
                        ui.horizontal(|ui| {
                            if ui.add_enabled(self.conv.to > self.conv.from, egui::Button::new("Ausschneiden")).clicked() {
                                run = Some(("Ausschneiden".into(), vec![convert::cut_step(&v, self.conv.from, self.conv.to, self.conv.exact)]));
                            }
                            if ui.button("Ton entfernen").clicked() {
                                run = Some(("Ton entfernen".into(), vec![convert::mute_step(&ffmpeg, &v)]));
                            }
                            if ui.button("Standbild bei „Von“").clicked() {
                                run = Some(("Standbild".into(), vec![convert::still_step(&v, self.conv.from)]));
                            }
                        });
                    }
                });
                ui.add_space(6.0);
                Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.set_width(540.0);
                    ui.label(RichText::new("Videos zusammenfügen").strong());
                    let mut remove = None;
                    let mut up = None;
                    for (k, f) in self.conv.join.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{}.", k + 1));
                            if k > 0 && ui.small_button("⏶").clicked() {
                                up = Some(k);
                            }
                            if ui.small_button("✖").clicked() {
                                remove = Some(k);
                            }
                            ui.label(RichText::new(f.display().to_string()).small());
                        });
                    }
                    if let Some(k) = remove {
                        self.conv.join.remove(k);
                    }
                    if let Some(k) = up {
                        self.conv.join.swap(k, k - 1);
                    }
                    ui.horizontal(|ui| {
                        {
                            let hit = ui.button("Videos hinzufügen …").clicked();
                            if let Some(v) = crate::files::files("conv_join", hit, "", Some(("Videos", &VIDEO_EXT))) {
                                self.conv.join.extend(v);
                            }
                        }
                        let wait = crate::files::busy("conv_join_len");
                        let hit = ui.add_enabled(self.conv.join.len() >= 2 && !wait, egui::Button::new("Zusammenfügen (1080p)")).clicked();
                        if wait {
                            ui.add(egui::Spinner::new());
                            ui.label("Videos werden gelesen …");
                        }
                        let (ff, list) = (ffmpeg.clone(), if hit { self.conv.join.clone() } else { Vec::new() });
                        if let Some(Some(s)) = crate::files::work("conv_join_len", hit, move || convert::join_step(&ff, &list, 1080)) {
                            run = Some(("Zusammenfügen".into(), vec![s]));
                        }
                    });
                });
            });
            ui.add_space(6.0);
            self.conv_progress(ui);
        });
        if let Some((what, steps)) = run {
            self.conv.result = None;
            self.conv.job = Some((what, Job::start(&ffmpeg, steps)));
        }
        if !open {
            self.conv.show_tools = false;
        }
    }
}
