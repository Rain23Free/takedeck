//! The sound processing window of a source or an output (sum, Bus A, Bus B).

use super::*;
use egui::Align2;

impl MixerApp {
    /// Sound processing of one source or output, in six tabs, with a level meter.
    pub(super) fn ui_fx_window(&mut self, ctx: &egui::Context) {
        let Some(target) = self.fx_window else {
            return;
        };
        let (title, mut cfg, level) = match target {
            FxTarget::Out(k) => {
                let k = k.min(audio::N_BUS);
                self.audio_outs.complete();
                let lvl = if k == 0 { self.master_level } else { self.bus_levels[k - 1] };
                let name = if k == 0 { "Summe".to_string() } else { self.audio_outs.name(k - 1) };
                (name, self.audio_outs.fx[k].clone(), lvl)
            }
            FxTarget::Input(id) => match self.inputs.iter().find(|i| i.id == id) {
                Some(i) => (i.name.clone(), i.fx_cfg(), i.level),
                None => {
                    self.fx_window = None;
                    return;
                }
            },
        };
        let before = cfg.clone();
        let mut open = true;
        let mut close = false;
        let mut post = self.settings.headphones_post;
        let mut mon = self.settings.monitor_volume;
        let tab = &mut self.fx_tab;
        let bus_dev = match target {
            FxTarget::Out(k) if k >= 1 => Some(self.settings.bus_devices.get(k - 1).cloned().unwrap_or_default()),
            _ => None,
        };
        egui::Window::new(format!("Ton-Bearbeitung · {title}"))
            .id(egui::Id::new("fx_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    // level after all processing, with a dBFS scale
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Pegel").small().color(Color32::from_gray(160)));
                        let (r, _) = ui.allocate_exact_size(vec2(58.0, 270.0), Sense::hover());
                        let m = Rect::from_min_size(r.min + vec2(4.0, 6.0), vec2(14.0, r.height() - 12.0));
                        meter(ui.painter(), m, level);
                        for db in [0, -6, -12, -18, -24, -36, -48, -60] {
                            let y = m.bottom() - m.height() * db_pos(db as f32);
                            ui.painter().line_segment([pos2(m.right() + 2.0, y), pos2(m.right() + 6.0, y)], Stroke::new(1.0_f32, Color32::from_gray(120)));
                            ui.painter().text(pos2(m.right() + 9.0, y), Align2::LEFT_CENTER, format!("{db}"), FontId::proportional(10.0), Color32::from_gray(170));
                        }
                        ui.label(RichText::new("dBFS").small().color(Color32::from_gray(140)));
                    });
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.set_width(470.0);
                        ui.horizontal_wrapped(|ui| {
                            for (k, n) in ["Allgemein", "Effekte", "Klang (EQ)", "Kompressor", "Lärmunterdrückung", "Rauschsperre"].iter().enumerate() {
                                let on = match k {
                                    1 => !cfg.plugins.is_empty(),
                                    2 => cfg.eq.iter().any(|e| e.abs() > 0.05),
                                    3 => cfg.comp_on,
                                    4 => cfg.denoise,
                                    5 => cfg.gate_on,
                                    _ => false,
                                };
                                let txt = if on { format!("● {n}") } else { n.to_string() };
                                ui.selectable_value(tab, k, txt);
                            }
                        });
                        ui.separator();
                        ui.add_space(4.0);
                        match *tab {
                            0 => {
                                egui::Grid::new("fx_general").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                                    ui.label("Tonformat");
                                    ui.label(format!("{} Hz · 32-Bit-Gleitkomma · 2 Kanäle (Stereo)", audio::RATE));
                                    ui.end_row();
                                    ui.label("Verstärkung");
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Slider::new(&mut cfg.gain_db, -24.0..=24.0).suffix(" dB").max_decimals(1));
                                        if ui.button("Zurücksetzen").clicked() {
                                            cfg.gain_db = 0.0;
                                        }
                                    });
                                    ui.end_row();
                                    ui.label("Automatik");
                                    ui.checkbox(&mut cfg.agc, "Automatische Lautstärke")
                                        .on_hover_text("Hebt leise Stimmen langsam an und senkt laute ab (Ziel etwa -20 dBFS). Pausen werden nicht angehoben.");
                                    ui.end_row();
                                    if target == FxTarget::Out(0) {
                                        ui.label("Kopfhörer");
                                        ui.vertical(|ui| {
                                            ui.checkbox(&mut post, "Kopfhörer hören die Summe nach dem Summenregler");
                                            ui.label(
                                                RichText::new("Aus: Im Kopfhörer ist alles zu hören, auch wenn der Summenregler unten ist.")
                                                    .small()
                                                    .color(Color32::from_gray(150)),
                                            );
                                            ui.add(egui::Slider::new(&mut mon, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)).text("Lautstärke"));
                                        });
                                        ui.end_row();
                                    }
                                    if let Some(d) = &bus_dev {
                                        ui.label("Tonausgang");
                                        ui.label(if d.is_empty() { "keiner – wählbar unter Einstellungen → Ton".to_string() } else { d.clone() });
                                        ui.end_row();
                                    }
                                });
                            }
                            1 => {
                                ui.label(RichText::new("Eingebaute Effekte, von oben nach unten nacheinander angewendet.").small().color(Color32::from_gray(160)));
                                ui.add_space(4.0);
                                let mut remove = None;
                                let mut swap = None;
                                let len = cfg.plugins.len();
                                for (i, (kind, amount)) in cfg.plugins.iter_mut().enumerate() {
                                    Frame::new().fill(card()).corner_radius(6).inner_margin(Margin::same(6)).show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            egui::ComboBox::from_id_salt(("plug", i))
                                                .width(210.0)
                                                .selected_text(audio::PLUGINS[(*kind as usize).min(7)])
                                                .show_ui(ui, |ui| {
                                                    for (k, n) in audio::PLUGINS.iter().enumerate() {
                                                        ui.selectable_value(kind, k as u8, *n);
                                                    }
                                                });
                                            ui.add(egui::Slider::new(amount, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)));
                                            if i > 0 && ui.small_button("⬆").clicked() {
                                                swap = Some((i, i - 1));
                                            }
                                            if i + 1 < len && ui.small_button("⬇").clicked() {
                                                swap = Some((i, i + 1));
                                            }
                                            if ui.small_button("✖").on_hover_text("Effekt entfernen").clicked() {
                                                remove = Some(i);
                                            }
                                        });
                                    });
                                }
                                if let Some(i) = remove {
                                    cfg.plugins.remove(i);
                                }
                                if let Some((a, b)) = swap {
                                    cfg.plugins.swap(a, b);
                                }
                                ui.add_space(4.0);
                                ui.menu_button("+ Effekt hinzufügen", |ui| {
                                    for (k, n) in audio::PLUGINS.iter().enumerate() {
                                        if ui.button(*n).clicked() {
                                            cfg.plugins.push((k as u8, 0.5));
                                            ui.close();
                                        }
                                    }
                                });
                            }
                            2 => {
                                ui.horizontal(|ui| {
                                    for (k, n) in ["Tiefen\n100 Hz", "Mitten\n1 kHz", "Höhen\n8 kHz"].iter().enumerate() {
                                        ui.vertical_centered(|ui| {
                                            ui.set_width(90.0);
                                            ui.spacing_mut().slider_width = 170.0;
                                            ui.add(egui::Slider::new(&mut cfg.eq[k], -15.0..=15.0).vertical().suffix(" dB").max_decimals(1));
                                            ui.label(RichText::new(*n).small());
                                        });
                                    }
                                });
                                if ui.button("Alles auf 0").clicked() {
                                    cfg.eq = [0.0; 3];
                                }
                            }
                            3 => {
                                ui.checkbox(&mut cfg.comp_on, "Kompressor an");
                                ui.label(RichText::new("Bremst laute Stellen, damit der Ton gleichmäßiger wird.").small().color(Color32::from_gray(160)));
                                ui.add_enabled(cfg.comp_on, egui::Slider::new(&mut cfg.comp_db, -40.0..=0.0).suffix(" dB").text("Ab Pegel"));
                                ui.add_enabled(cfg.comp_on, egui::Slider::new(&mut cfg.comp_ratio, 1.0..=20.0).max_decimals(1).prefix("1:").text("Stärke"));
                            }
                            4 => {
                                ui.checkbox(&mut cfg.denoise, "Lärm entfernen (Lüfter, Brummen, Straßen- und Raumgeräusche)");
                                ui.label(
                                    RichText::new(
                                        "Ein lernendes Verfahren trennt Sprache von Störgeräuschen. Für Sprache gedacht, nicht für Musik. Der Ton kommt dadurch 10 ms später.",
                                    )
                                    .small()
                                    .color(Color32::from_gray(160)),
                                );
                            }
                            _ => {
                                ui.checkbox(&mut cfg.gate_on, "Rauschsperre an");
                                ui.label(RichText::new("Leiser als die Schwelle wird stumm – gegen Rauschen in Sprechpausen.").small().color(Color32::from_gray(160)));
                                ui.add_enabled(cfg.gate_on, egui::Slider::new(&mut cfg.gate_db, -70.0..=-10.0).suffix(" dB").text("Schwelle"));
                            }
                        }
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Alles zurücksetzen").on_hover_text("Alle Bearbeitungen dieses Kanals ausschalten").clicked() {
                        cfg = sources::FxCfg::default();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(pill_button("Schließen", ACCENT)).clicked() {
                            close = true;
                        }
                    });
                });
            });
        self.settings.headphones_post = post;
        self.settings.monitor_volume = mon;
        if cfg != before {
            match target {
                FxTarget::Out(k) => self.audio_outs.fx[k.min(audio::N_BUS)] = cfg,
                FxTarget::Input(id) => {
                    if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                        i.set_fx_cfg(cfg);
                    }
                }
            }
        }
        if !open || close {
            self.fx_window = None;
        }
    }
}
