//! Run-down lists: several named lists, sources on the left, the list on the right.

use super::*;

impl MixerApp {
    pub(super) fn ui_playlist_window(&mut self, ctx: &egui::Context) {
        if !self.show_playlist {
            return;
        }
        let mut open = true;
        let mut close = false;
        let mut toggle = false;
        let mut step: Option<bool> = None;
        let mut jump = None;
        let mut switch_to = None;
        let mut new_list = false;
        let mut delete_list = false;
        let now = self.now;
        let inputs: Vec<(u32, String)> = self.inputs.iter().map(|i| (i.id, i.name.clone())).collect();
        let names: Vec<String> = self.all_playlists().iter().map(|l| l.name.clone()).collect();
        let playing = self.play.as_ref().map(|p| (p.idx, p.start));
        egui::Window::new("Ablaufliste").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.set_width(640.0);
            // lists
            ui.horizontal(|ui| {
                ui.label(RichText::new("Liste").strong());
                egui::ComboBox::from_id_salt("pl_sel").width(200.0).selected_text(self.playlist_name.clone()).show_ui(ui, |ui| {
                    for (k, n) in names.iter().enumerate() {
                        if ui.selectable_label(k == self.playlist_sel, n).clicked() {
                            switch_to = Some(k);
                        }
                    }
                });
                if ui.button("Neue Liste").clicked() {
                    new_list = true;
                }
                if ui.add_enabled(names.len() > 1, egui::Button::new("Liste löschen")).clicked() {
                    delete_list = true;
                }
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut self.playlist_name).desired_width(140.0));
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                // available sources
                Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(6)).show(ui, |ui| {
                    ui.set_width(220.0);
                    ui.vertical(|ui| {
                    ui.label(RichText::new("Quellen").small().strong().color(Color32::from_gray(170)));
                    egui::ScrollArea::vertical().id_salt("pl_avail").max_height(280.0).min_scrolled_height(280.0).show(ui, |ui| {
                        ui.set_width(210.0);
                        for (n, (id, name)) in inputs.iter().enumerate() {
                            let sel = self.pl_avail == Some(*id);
                            let r = ui.selectable_label(sel, format!("{}  {name}", n + 1));
                            if r.clicked() {
                                self.pl_avail = Some(*id);
                            }
                            if r.double_clicked() {
                                self.playlist.push(PlayItem { input: *id, secs: 5.0 });
                            }
                        }
                    });
                    });
                });
                // move buttons
                ui.vertical(|ui| {
                    ui.add_space(90.0);
                    if ui.add_enabled(self.pl_avail.is_some(), egui::Button::new(" ▶ ").min_size(vec2(36.0, 28.0))).on_hover_text("Gewählte Quelle in die Liste").clicked() {
                        if let Some(id) = self.pl_avail {
                            let at = self.pl_pick.map_or(self.playlist.len(), |p| (p + 1).min(self.playlist.len()));
                            self.playlist.insert(at, PlayItem { input: id, secs: 5.0 });
                            self.pl_pick = Some(at);
                        }
                    }
                    if ui.add_enabled(self.pl_pick.is_some(), egui::Button::new(" ◀ ").min_size(vec2(36.0, 28.0))).on_hover_text("Gewählten Eintrag aus der Liste nehmen").clicked() {
                        if let Some(k) = self.pl_pick.filter(|k| *k < self.playlist.len()) {
                            self.playlist.remove(k);
                            self.pl_pick = if self.playlist.is_empty() { None } else { Some(k.min(self.playlist.len() - 1)) };
                        }
                    }
                    ui.add_space(12.0);
                    let pick = self.pl_pick.filter(|k| *k < self.playlist.len());
                    if ui.add_enabled(pick.is_some_and(|k| k > 0), egui::Button::new(" ⏶ ").min_size(vec2(36.0, 28.0))).on_hover_text("Nach oben").clicked() {
                        let k = pick.unwrap();
                        self.playlist.swap(k, k - 1);
                        self.pl_pick = Some(k - 1);
                    }
                    if ui.add_enabled(pick.is_some_and(|k| k + 1 < self.playlist.len()), egui::Button::new(" ⏷ ").min_size(vec2(36.0, 28.0))).on_hover_text("Nach unten").clicked() {
                        let k = pick.unwrap();
                        self.playlist.swap(k, k + 1);
                        self.pl_pick = Some(k + 1);
                    }
                });
                // the list
                Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(6)).show(ui, |ui| {
                    ui.set_width(330.0);
                    ui.vertical(|ui| {
                    ui.label(RichText::new("Ablauf").small().strong().color(Color32::from_gray(170)));
                    egui::ScrollArea::vertical().id_salt("pl_list").max_height(280.0).min_scrolled_height(280.0).show(ui, |ui| {
                        ui.set_width(320.0);
                        if self.playlist.is_empty() {
                            ui.label(RichText::new("Links eine Quelle wählen und ▶ drücken (oder doppelklicken).").small().color(Color32::from_gray(150)));
                        }
                        for (k, item) in self.playlist.iter_mut().enumerate() {
                            let current = playing.is_some_and(|(i, _)| i == k);
                            let name = inputs.iter().find(|(id, _)| *id == item.input).map_or("(fehlt)".to_string(), |i| i.1.clone());
                            let fill = if current {
                                Color32::from_rgb(30, 80, 50)
                            } else if self.pl_pick == Some(k) {
                                Color32::from_rgb(40, 60, 90)
                            } else {
                                Color32::from_gray(36)
                            };
                            Frame::new().fill(fill).corner_radius(6).inner_margin(Margin::symmetric(6, 3)).show(ui, |ui| {
                                ui.set_width(310.0);
                                ui.horizontal(|ui| {
                                    let r = ui.add(egui::Label::new(RichText::new(format!("{}. {name}", k + 1)).strong()).sense(Sense::click()));
                                    if r.clicked() {
                                        self.pl_pick = Some(k);
                                    }
                                    if r.double_clicked() {
                                        jump = Some(k);
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("▶").on_hover_text("Jetzt senden").clicked() {
                                            jump = Some(k);
                                        }
                                        ui.add(egui::DragValue::new(&mut item.secs).range(0.5..=3600.0).speed(0.2).suffix(" s"));
                                    });
                                });
                                if let Some((_, start)) = playing.filter(|_| current) {
                                    let f = ((now - start) as f32 / item.secs.max(0.5)).clamp(0.0, 1.0);
                                    ui.add(egui::ProgressBar::new(f).desired_height(5.0));
                                }
                            });
                        }
                    });
                    });
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.playlist_loop, "Endlos");
                ui.checkbox(&mut self.pl_from_sel, "Mit gewähltem Eintrag beginnen");
                ui.checkbox(&mut self.pl_clear, "Einblendungen beim Start aus");
                ui.checkbox(&mut self.pl_manual, "Von Hand weiterschalten").on_hover_text("Die Zeiten zählen nicht – weiter nur mit „Nächster“");
            });
            ui.horizontal(|ui| {
                ui.label("Übergang");
                let slots = self.slots;
                egui::ComboBox::from_id_salt("plslot").selected_text(format!("{} · {}", self.playlist_slot + 1, slots[self.playlist_slot.min(3)].kind.name())).show_ui(ui, |ui| {
                    for (i, s) in slots.iter().enumerate() {
                        ui.selectable_value(&mut self.playlist_slot, i, format!("{} · {}", i + 1, s.kind.name()));
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let running = playing.is_some();
                if ui.add(pill_button(if running { "Stopp" } else { "Start" }, if running { RED } else { Color32::from_rgb(40, 140, 80) })).clicked() {
                    toggle = true;
                }
                if ui.add(pill_button("◀ Voriger", BTN)).clicked() {
                    step = Some(true);
                }
                if ui.add(pill_button("Nächster ▶", BTN)).clicked() {
                    step = Some(false);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(pill_button("Schließen", BTN)).clicked() {
                        close = true;
                    }
                });
            });
        });
        if let Some(k) = switch_to {
            self.load_playlist(k);
        }
        if new_list {
            let n = self.all_playlists().len() + 1;
            self.playlists = self.all_playlists();
            self.playlists.push(NamedList { name: format!("Ablaufliste {n}"), ..NamedList::default() });
            let k = self.playlists.len() - 1;
            self.load_playlist(k);
        }
        if delete_list {
            let mut all = self.all_playlists();
            if all.len() > 1 {
                all.remove(self.playlist_sel.min(all.len() - 1));
                self.playlists = all;
                self.playlist_sel = usize::MAX;
                self.load_playlist(0);
            }
        }
        if toggle {
            self.toggle_playlist();
        }
        if let Some(back) = step {
            self.playlist_step(back);
        }
        if let Some(k) = jump {
            self.play_item(k);
        }
        if !open || close {
            self.show_playlist = false;
        }
    }
}
