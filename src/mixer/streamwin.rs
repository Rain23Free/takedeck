//! Fine settings of one livestream destination and the settings shared by all destinations.

use super::*;

const SIZES: [(&str, u32, u32); 8] = [
    ("2160p (3840×2160)", 3840, 2160),
    ("1440p (2560×1440)", 2560, 1440),
    ("1080p (1920×1080)", 1920, 1080),
    ("720p (1280×720)", 1280, 720),
    ("480p (854×480)", 854, 480),
    ("Hochkant 1080×1920", 1080, 1920),
    ("Hochkant 720×1280", 720, 1280),
    ("Quadrat 1080×1080", 1080, 1080),
];
const SOUND_RATES: [u32; 8] = [64, 96, 128, 160, 192, 256, 320, 384];

impl MixerApp {
    pub(super) fn ui_stream_fine(&mut self, ctx: &egui::Context) {
        let Some((t, mut d, mut p)) = self.stream_fine.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        let outs: Vec<String> = (0..self.settings.outputs.len()).map(|k| format!("Ausgang {}", k + 1)).collect();
        let hw_text = crate::extras::hw_encoder_text();
        let live = self.stream != StreamState::Off;
        egui::Window::new(format!("Stream-Qualität · Ziel {}", t + 1))
            .id(egui::Id::new("stream_fine"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.checkbox(&mut d.use_fine, RichText::new("Eigene Feineinstellungen verwenden").strong())
                    .on_hover_text("Aus: die einfache Qualitätswahl im Livestream-Fenster gilt");
                ui.add_space(4.0);
                ui.add_enabled_ui(d.use_fine, |ui| {
                    let f = &mut d.fine;
                    Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(10)).show(ui, |ui| {
                        ui.set_width(500.0);
                        egui::Grid::new("sfine").num_columns(2).spacing(vec2(12.0, 7.0)).show(ui, |ui| {
                            ui.label("Bild-Datenrate");
                            ui.add(egui::DragValue::new(&mut f.vkbps).range(100..=200_000).speed(50).suffix(" kbit/s"));
                            ui.end_row();
                            ui.label("Bildgröße");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut f.width).range(16..=7680).speed(4));
                                ui.label("×");
                                ui.add(egui::DragValue::new(&mut f.height).range(16..=4320).speed(4));
                                ui.menu_button("Vorlagen", |ui| {
                                    for (n, w, h) in SIZES {
                                        if ui.button(n).clicked() {
                                            f.width = w;
                                            f.height = h;
                                            ui.close();
                                        }
                                    }
                                });
                            });
                            ui.end_row();
                            ui.label("Ton-Datenrate");
                            egui::ComboBox::from_id_salt("sf_ak").selected_text(format!("{} kbit/s", f.akbps)).show_ui(ui, |ui| {
                                for r in SOUND_RATES {
                                    ui.selectable_value(&mut f.akbps, r, format!("{r} kbit/s"));
                                }
                            });
                            ui.end_row();
                            ui.label("Bildquelle");
                            let cur = if f.source == 0 { "Sendung".to_string() } else { outs.get(f.source - 1).cloned().unwrap_or_default() };
                            egui::ComboBox::from_id_salt("sf_src").selected_text(cur).show_ui(ui, |ui| {
                                ui.selectable_value(&mut f.source, 0, "Sendung");
                                for (k, n) in outs.iter().enumerate() {
                                    ui.selectable_value(&mut f.source, k + 1, n.as_str());
                                }
                            })
                            .response
                            .on_hover_text("Ein Ausgang zeigt, was unter Einstellungen → Ausgänge für ihn gewählt ist (z. B. Vorschau oder eine Quelle)");
                            ui.end_row();
                            ui.label("Format");
                            combo(ui, "sf_codec", &mut f.codec, &settings::STREAM_CODECS);
                            ui.end_row();
                            ui.label("Profil");
                            if f.codec == 1 {
                                ui.label("Standard (Main) – bei H.265 fest");
                            } else {
                                combo(ui, "sf_prof", &mut f.profile, &settings::STREAM_PROFILES);
                            }
                            ui.end_row();
                            ui.label("Level");
                            combo(ui, "sf_level", &mut f.level, &settings::STREAM_LEVELS);
                            ui.end_row();
                            ui.label("Verfahren");
                            combo(ui, "sf_preset", &mut f.preset, &settings::STREAM_PRESETS);
                            ui.end_row();
                            ui.label("Seitenverhältnis");
                            combo(ui, "sf_fit", &mut f.fit, &settings::STREAM_FITS);
                            ui.end_row();
                            ui.label("Ton");
                            combo(ui, "sf_sound", &mut f.sound, &settings::STREAM_SOUND);
                            ui.end_row();
                        });
                    });
                });
                ui.add_space(4.0);
                ui.checkbox(&mut d.hw, "Grafikkarten-Encoder verwenden");
                if d.hw {
                    ui.label(RichText::new(&hw_text).small().color(Color32::from_gray(160)));
                }
                ui.add_space(8.0);
                ui.label(RichText::new(format!("Für alle Ziele des Profils „{}“", p.name)).strong());
                Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(500.0);
                    egui::Grid::new("sshared").num_columns(2).spacing(vec2(12.0, 7.0)).show(ui, |ui| {
                        ui.label("Schlüsselbild alle");
                        ui.add(egui::DragValue::new(&mut p.key_secs).range(0.5..=20.0).speed(0.1).suffix(" s").max_decimals(1))
                            .on_hover_text("Die meisten Plattformen wünschen 2 Sekunden");
                        ui.end_row();
                        ui.label("Verzögerung");
                        ui.add(egui::DragValue::new(&mut p.delay_secs).range(0.0..=600.0).speed(0.5).suffix(" s").max_decimals(1))
                            .on_hover_text("Der Stream kommt so viel später bei den Zuschauern an – Zeit, um Pannen abzufangen (0 = aus)");
                        ui.end_row();
                        ui.label("Rechenkerne");
                        ui.add(egui::DragValue::new(&mut p.threads).range(0..=64).custom_formatter(|v, _| if v < 0.5 { "automatisch".into() } else { format!("{v:.0}") }));
                        ui.end_row();
                        ui.label("Netzwerkpuffer");
                        ui.add(egui::DragValue::new(&mut p.net_buffer).range(0.0..=120.0).speed(0.5).suffix(" s").max_decimals(0))
                            .on_hover_text("Bei kurzen Netzaussetzern wird so viel zwischengespeichert und die Verbindung selbst neu aufgebaut (0 = aus)");
                        ui.end_row();
                        ui.label("Datenrate");
                        ui.vertical(|ui| {
                            ui.checkbox(&mut p.strict_cbr, "Streng gleichbleibend (für schwache Leitungen)");
                            ui.checkbox(&mut p.nal_cbr, "Gleichbleibend im Datenstrom (NAL-HRD, für Fernsehtechnik)");
                            ui.checkbox(&mut p.key_aligned, "Schlüsselbilder in allen Zielen zur selben Zeit");
                        });
                        ui.end_row();
                    });
                });
                if live {
                    ui.label(RichText::new("Änderungen gelten beim nächsten Start des Livestreams.").small().color(Color32::from_rgb(230, 190, 90)));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(pill_button("Sichern", ACCENT)).clicked() {
                        save = true;
                    }
                    if ui.add(pill_button("Abbrechen", BTN)).clicked() {
                        cancel = true;
                    }
                });
            });
        if save {
            let prof = self.settings.profile_mut();
            if let Some(dst) = prof.dests.get_mut(t) {
                *dst = d.clone();
            }
            prof.key_secs = p.key_secs;
            prof.delay_secs = p.delay_secs;
            prof.threads = p.threads;
            prof.net_buffer = p.net_buffer;
            prof.strict_cbr = p.strict_cbr;
            prof.nal_cbr = p.nal_cbr;
            prof.key_aligned = p.key_aligned;
            if self.screenshot.is_none() {
                let _ = self.settings.save();
            }
            return;
        }
        if open && !cancel {
            self.stream_fine = Some((t, d, p));
        }
    }
}

fn combo(ui: &mut egui::Ui, id: &str, v: &mut usize, names: &[&str]) {
    egui::ComboBox::from_id_salt(id).width(300.0).selected_text(names.get(*v).copied().unwrap_or("—")).show_ui(ui, |ui| {
        for (k, n) in names.iter().enumerate() {
            ui.selectable_value(v, k, *n);
        }
    });
}
