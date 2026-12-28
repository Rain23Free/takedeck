//! Extra windows: add/edit source, key overview, Livestream targets,
//! Mehrfach-Aufnahme, Ablaufliste, confirmations, the settings window and the
//! separate output windows.

use super::*;
use crate::settings::{PageInfo, PageRequests};
use egui::Align2;

impl MixerApp {
    pub(super) fn ui_add_window(&mut self, ctx: &egui::Context) {
        if !self.show_add {
            return;
        }
        let mut open = true;
        let mut choice = None;
        egui::Window::new("Quelle hinzufügen")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("Welche Art von Quelle?");
                ui.add_space(6.0);
                choice = source_menu(ui);
            });
        if let Some(c) = choice {
            self.make_choice(c);
            open = false;
        }
        self.show_add = open;
    }

    /// Presentations being converted: moving sign, pictures done so far, cancel.
    pub(super) fn ui_slide_jobs(&mut self, ctx: &egui::Context) {
        if self.slide_jobs.is_empty() {
            return;
        }
        let mut cancel = None;
        let rows: Vec<(String, usize)> = self
            .slide_jobs
            .iter()
            .map(|j| (self.get(Some(j.id)).map_or("Präsentation".to_string(), |i| i.name.clone()), j.done_count()))
            .collect();
        egui::Window::new("Präsentation wird umgewandelt")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -70.0))
            .show(ctx, |ui| {
                for (k, (name, n)) in rows.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label(format!("„{name}“: PowerPoint speichert die Folien als Bilder – {n} fertig"));
                        if ui.button("Abbrechen").clicked() {
                            cancel = Some(k);
                        }
                    });
                }
            });
        if let Some(k) = cancel {
            self.cancel_slide_job(k);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// The own title designer for one "Eigener Titel" source.
    /// What an output window shows (`source` as on the page "Ausgabe-Fenster"); `area` = whole window, `r` = picture.
    pub(super) fn draw_output_view(&self, p: &Painter, area: Rect, r: Rect, source: usize, input: u32, overlays: u16) {
        match source {
            3 => self.draw_multiview_n(p, area, 0),
            4 => self.draw_multiview_n(p, area, 1),
            1 => self.draw_preview_pic(p, r),
            2 => self.draw_program(p, r, 0),
            5 => {
                p.rect_filled(r, 0.0, Color32::BLACK);
                if let Some(i) = self.get(Some(input)) {
                    sources::draw_input(p, r, i, 1.0, self.now, &self.inputs);
                }
            }
            _ => self.draw_program(p, r, overlays),
        }
    }

    pub(super) fn ui_designer(&mut self, ctx: &egui::Context) {
        let Some(id) = self.designing else { return };
        let aspect = self.settings.aspect();
        let now = self.now;
        let mut open = true;
        let st = &mut self.designer_state;
        let Some(inp) = self.inputs.iter_mut().find(|i| i.id == id) else {
            self.designing = None;
            return;
        };
        let title = format!("Titel-Designer – {}", inp.name);
        let SourceKind::Design { elems, data } = &mut inp.kind else {
            self.designing = None;
            return;
        };
        egui::Window::new(title)
            .id(egui::Id::new("designer"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(pos2(120.0, 80.0))
            .show(ctx, |ui| {
                crate::designer::designer_ui(ui, elems, st, data, aspect, now);
            });
        if !open {
            self.designing = None;
        }
    }

    /// Extra picture mixes: each with preview, broadcast, source buttons, cut and fade.
    pub(super) fn ui_mixes(&mut self, ctx: &egui::Context) {
        if !self.show_mixes {
            return;
        }
        let mixes: Vec<u32> = self.inputs.iter().filter(|i| matches!(i.kind, SourceKind::Mix { .. })).map(|i| i.id).collect();
        let mut open = true;
        let mut set_pv: Option<(u32, u32)> = None;
        let mut take: Option<(u32, f32)> = None;
        let mut add = false;
        let fade_id = egui::Id::new("mixfade");
        let mut fade_ms: u32 = ctx.data(|d| d.get_temp(fade_id)).unwrap_or(800);
        egui::Window::new("Zusätzliche Bildmischungen")
            .open(&mut open)
            .default_width(560.0)
            .default_pos(pos2(300.0, 120.0))
            .show(ctx, |ui| {
                ui.label(RichText::new("Jede Bildmischung ist eine eigene kleine Regie – z. B. für einen Saal-Bildschirm, eine Aufzeichnung oder einen zweiten Stream. Sie erscheint als Quelle und lässt sich auf Ausgabe-Fenster, Ausgänge, Multiansicht oder in die Hauptsendung legen.").small().weak());
                ui.horizontal(|ui| {
                    ui.label("Blende:");
                    ui.add(egui::DragValue::new(&mut fade_ms).range(50..=5000).suffix(" ms"));
                    if ui.button("+ Neue Bildmischung").clicked() {
                        add = true;
                    }
                });
                ui.separator();
                if mixes.is_empty() {
                    ui.label("Noch keine – oben „+ Neue Bildmischung“.");
                }
                egui::ScrollArea::vertical().max_height(620.0).show(ui, |ui| {
                    for mid in &mixes {
                        let Some(m) = self.get(Some(*mid)) else { continue };
                        let SourceKind::Mix { preview, program, .. } = m.kind else { continue };
                        ui.label(RichText::new(&m.name).strong().size(15.0));
                        ui.horizontal(|ui| {
                            for (title, col, what) in [("Vorschau", self.settings.preview_col(), 0), ("Sendung", self.settings.output_col(), 1)] {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(title).small().color(col));
                                    let (resp, p) = ui.allocate_painter(vec2(256.0, 144.0), Sense::hover());
                                    let r = resp.rect;
                                    p.rect_filled(r, 0.0, Color32::BLACK);
                                    if what == 0 {
                                        if let Some(src) = self.get(Some(preview)) {
                                            sources::draw_input(&p, r, src, 1.0, self.now, &self.inputs);
                                        }
                                    } else {
                                        sources::draw_input(&p, r, m, 1.0, self.now, &self.inputs);
                                    }
                                    p.rect_stroke(r, 0.0, Stroke::new(2.0_f32, col), egui::StrokeKind::Inside);
                                });
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (k, i) in self.inputs.iter().enumerate() {
                                if i.id == *mid || matches!(i.kind, SourceKind::Mix { .. }) {
                                    continue;
                                }
                                let col = if i.id == program {
                                    self.settings.output_col()
                                } else if i.id == preview {
                                    self.settings.preview_col()
                                } else {
                                    Color32::from_gray(60)
                                };
                                if ui.add(egui::Button::new(format!("{} {}", k + 1, i.name)).fill(col.gamma_multiply(0.6))).clicked() {
                                    set_pv = Some((*mid, i.id));
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new("Schnitt").strong()).clicked() {
                                take = Some((*mid, 0.0));
                            }
                            if ui.button(RichText::new("Blende").strong()).clicked() {
                                take = Some((*mid, fade_ms as f32 / 1000.0));
                            }
                        });
                        ui.separator();
                    }
                });
            });
        ctx.data_mut(|d| d.insert_temp(fade_id, fade_ms));
        if let Some((m, src)) = set_pv {
            self.mix_set(m, Some(src), None);
        }
        if let Some((m, secs)) = take {
            self.mix_take(m, secs);
        }
        if add {
            self.make_choice(super::Choice::Mix);
        }
        self.show_mixes = open;
    }

    /// NDI/OMT sender list: search runs in the background, then pick one.
    /// Progress of setting up the free NDI runtime.
    pub(super) fn ui_ndi_install(&mut self, ctx: &egui::Context) {
        let Some(inst) = &self.ndi_install else { return };
        let step = inst.step.lock().unwrap().clone();
        let mut close = false;
        let mut cancel = false;
        let mut again = false;
        egui::Window::new("NDI wird eingerichtet").collapsible(false).resizable(false).default_pos(pos2(520.0, 220.0)).show(ctx, |ui| {
            ui.set_width(430.0);
            use crate::extras::NdiStep;
            match &step {
                NdiStep::Download { got, total } => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label("Kostenlose NDI-Laufzeit wird vom Hersteller geladen …");
                    });
                    let frac = if *total > 0 { *got as f32 / *total as f32 } else { 0.0 };
                    ui.add(egui::ProgressBar::new(frac).animate(true).text(format!("{:.1} von {:.1} MB", *got as f64 / 1e6, (*total).max(*got) as f64 / 1e6)));
                    if ui.button("Abbrechen").clicked() {
                        cancel = true;
                    }
                }
                NdiStep::Install => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label(RichText::new("NDI wird installiert …").strong());
                    });
                    ui.add(egui::ProgressBar::new(1.0).animate(true));
                    ui.label("Windows fragt jetzt, ob das Programm „NDI Runtime“ Änderungen vornehmen darf – bitte mit „Ja“ bestätigen.");
                }
                NdiStep::Done => {
                    ui.label(RichText::new("✔ NDI ist eingerichtet und bereit.").strong().color(Color32::from_rgb(110, 210, 140)));
                    if ui.button("Schließen").clicked() {
                        close = true;
                    }
                }
                NdiStep::Failed(e) => {
                    ui.colored_label(Color32::from_rgb(240, 140, 120), e);
                    ui.horizontal(|ui| {
                        if ui.button("Nochmal versuchen").clicked() {
                            again = true;
                        }
                        if ui.button("Schließen").clicked() {
                            close = true;
                        }
                    });
                }
                NdiStep::Cancelled => close = true,
            }
        });
        if cancel {
            inst.cancel();
        }
        if close {
            self.ndi_install = None;
        }
        if again {
            self.ndi_install = None;
            self.start_ndi_install();
        }
    }

    pub(super) fn ui_net_pick(&mut self, ctx: &egui::Context) {
        let Some(pick) = &mut self.net_pick else { return };
        if let Some(rx) = &pick.rx {
            if let Ok(res) = rx.try_recv() {
                pick.list = Some(res);
                pick.rx = None;
            }
        }
        let proto = pick.proto;
        let mut open = true;
        let mut chosen: Option<String> = None;
        let mut again = false;
        egui::Window::new(format!("{}-Quelle wählen", proto.name()))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                match &pick.list {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label(format!("Suche {}-Sender im Netzwerk … (dauert ein paar Sekunden)", proto.name()));
                        });
                        ctx.request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    Some(Err(e)) => {
                        ui.colored_label(Color32::from_rgb(240, 160, 90), e);
                    }
                    Some(Ok(list)) => {
                        if list.is_empty() {
                            ui.label(RichText::new("Keine Sender gefunden. Sender einschalten und „Neu suchen“ drücken.").weak());
                        }
                        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                            for n in list {
                                if ui.add(egui::Button::new(n).min_size(vec2(360.0, 26.0))).clicked() {
                                    chosen = Some(n.clone());
                                }
                            }
                        });
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Von Hand:");
                    let hint = if proto == crate::netvideo::Proto::Omt { "omt://rechner:6400" } else { "RECHNER (Quellname)" };
                    ui.add(egui::TextEdit::singleline(&mut pick.manual).desired_width(220.0).hint_text(hint));
                    if ui.add_enabled(!pick.manual.trim().is_empty(), egui::Button::new("Hinzufügen")).clicked() {
                        chosen = Some(pick.manual.trim().to_string());
                    }
                });
                if ui.add_enabled(pick.rx.is_none(), egui::Button::new("Neu suchen")).clicked() {
                    again = true;
                }
            });
        if let Some(n) = chosen {
            self.net_pick = None;
            self.add_net_source(proto, &n);
            return;
        }
        if again {
            self.search_net(proto);
        }
        if !open {
            self.net_pick = None;
        }
    }

    /// Camera picker: list comes from Windows in the background.
    pub(super) fn ui_devices_window(&mut self, ctx: &egui::Context) {
        if !self.show_devices {
            return;
        }
        let mut open = true;
        let mut pick: Option<(String, bool)> = None;
        let mut again = false;
        egui::Window::new("Kamera / Mikrofon")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                match &self.cam_list {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label("Suche angeschlossene Kameras und Mikrofone …");
                        });
                    }
                    Some(Err(e)) => {
                        ui.colored_label(Color32::from_rgb(240, 130, 130), e);
                    }
                    Some(Ok((cams, mics))) => {
                        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                            for (title, list, sound) in [("Kameras / Bildquellen", cams, false), ("Mikrofone / Tonquellen", mics, true)] {
                                ui.label(RichText::new(title).strong());
                                ui.add_space(2.0);
                                if list.is_empty() {
                                    ui.label(RichText::new("Nichts gefunden – bitte anschließen und „Neu suchen“ klicken.").weak());
                                }
                                for name in list {
                                    if ui.add(egui::Button::new(name).min_size(vec2(340.0, 26.0))).clicked() {
                                        pick = Some((name.clone(), sound));
                                    }
                                }
                                if sound {
                                    for name in crate::asio::names(true) {
                                        if ui.add(egui::Button::new(&name).min_size(vec2(340.0, 26.0))).clicked() {
                                            pick = Some((name, true));
                                        }
                                    }
                                    ui.add_space(4.0);
                                    crate::asio::ui(ui);
                                }
                                ui.add_space(8.0);
                            }
                        });
                    }
                }
                ui.add_space(6.0);
                if self.cam_list.is_some() && ui.button("Neu suchen").clicked() {
                    again = true;
                }
            });
        if again {
            self.find_cameras();
        }
        if let Some((n, sound)) = pick {
            if sound {
                self.add_microphone(&n);
            } else {
                self.add_device(&n);
            }
            open = false;
        }
        self.show_devices = open;
    }

    pub(super) fn ui_edit_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.editing else { return };
        let mut open = true;
        let mut reload: Option<String> = None;
        let mut restart = false;
        let mut seek: Option<f64> = None;
        let mut toggle_play = false;
        let mut timer: Option<u8> = None;
        let mut replay = false;
        let ffmpeg = self.ffmpeg();
        let mut ptz_msg: Option<String> = None;
        let mut list_step: Option<i64> = None;
        let mut open_designer = false;
        let mut open_fx = false;
        let mut virtual_copy = false;
        let mut copy_from: Option<u32> = None;
        let mut open_rules = false;
        let mut enable_web = false;
        let guest_link = self.guest_link(0);
        let guest_on = self.settings.guest_enabled;
        let mut guest_enable = false;
        let now = self.now;
        let others: Vec<(u32, String)> = self.inputs.iter().filter(|i| i.id != id).map(|i| (i.id, i.name.clone())).collect();
        let everyone: Vec<(u32, String)> = self.inputs.iter().map(|i| (i.id, i.name.clone())).collect();
        let count = self.inputs.len();
        let place = self.inputs.iter().position(|i| i.id == id).unwrap_or(0);
        let mut move_to: Option<usize> = None;
        const TABS: [&str; 11] = ["Allgemein", "Ton", "Lage & Drehen", "Farbe anpassen", "Farbkorrektur", "Ausstanzen", "Ebenen", "Auslöser", "Signallicht", "Schwenkkamera", "Erweitert"];
        let mut tab = self.edit_tab.min(TABS.len() - 1);
        let mut pv = if self.edit_pv < 160.0 { 300.0 } else { self.edit_pv.min(520.0) };
        // file facts (size, frame rate, scan) are read in the background
        if self.edit_info.as_ref().map(|e| e.0) != Some(id) {
            let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
            if let Some(SourceKind::Video { path, .. }) = self.get(Some(id)).map(|i| &i.kind) {
                let (path, s2, ff) = (path.clone(), slot.clone(), self.ffmpeg());
                std::thread::spawn(move || {
                    let r = crate::convert::video_info(&ff, std::path::Path::new(&path));
                    *s2.lock().unwrap() = Some(r.unwrap_or_else(|| "nicht lesbar".into()));
                });
            }
            self.edit_info = Some((id, slot));
        }
        let probe: Option<String> = self.edit_info.as_ref().and_then(|e| e.1.lock().unwrap().clone());
        let fps = self.fps();
        let aspect = self.settings.aspect();
        let tally_url = format!("http://{}:{}/tally?n={}", web::local_ip(), self.settings.web_port, place + 1);
        let web_on = self.settings.web_enabled;
        let on_prog = self.program == Some(id);
        let on_prev = self.preview == Some(id);
        let on_ov: Vec<usize> = (0..8).filter(|k| self.overlays[*k].id == Some(id)).collect();
        let slot_names: Vec<String> = std::iter::once("wie eingestellt".to_string()).chain((0..4).map(|k| format!("Übergang {} · {}", k + 1, self.slots[k].kind.name()))).collect();
        let scripts: Vec<String> = self.settings.scripts.iter().map(|s| s.name.clone()).collect();
        let snapshot: Vec<Input> = self.inputs.clone();
        let acts = &mut self.settings.activators;
        let Some(inp) = self.inputs.iter_mut().find(|i| i.id == id) else {
            self.editing = None;
            return;
        };
        let feed = inp.kind.is_feed();
        let mut pick_lut = false;
        let pick = |ui: &mut egui::Ui, salt: (&str, usize), v: &mut u32, list: &[(u32, String)], none: &str| {
            let shown = list.iter().find(|o| o.0 == *v).map_or(none.to_string(), |o| o.1.clone());
            egui::ComboBox::from_id_salt(salt).selected_text(shown).width(130.0).show_ui(ui, |ui| {
                for (oid, oname) in list {
                    ui.selectable_value(v, *oid, oname);
                }
            });
        };
        let small_combo = |ui: &mut egui::Ui, salt: (&str, usize), v: &mut usize, items: &[&str], w: f32| {
            egui::ComboBox::from_id_salt(salt).selected_text(items.get(*v).copied().unwrap_or("?")).width(w).show_ui(ui, |ui| {
                for (k, t) in items.iter().enumerate() {
                    ui.selectable_value(v, k, *t);
                }
            });
        };
        egui::Window::new("Quelle bearbeiten")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(pos2(380.0, 100.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}  ·  {}", inp.name, inp.kind.type_name())).strong());
                });
                ui.horizontal_wrapped(|ui| {
                    ui.set_max_width(470.0 + pv);
                    for (k, t) in TABS.iter().enumerate() {
                        ui.selectable_value(&mut tab, k, *t);
                    }
                });
                ui.separator();
                ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                ui.set_width(480.0);
                egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                match tab {
                0 => {
                egui::Grid::new("edit").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut inp.name);
                    ui.end_row();
                    ui.label("Nummer");
                    ui.horizontal(|ui| {
                        let mut n = place + 1;
                        if ui.add(egui::DragValue::new(&mut n).range(1..=count)).on_hover_text("Platz in der Quellen-Leiste (auch für Tasten 1–9 und Abläufe)").changed() {
                            move_to = Some(n - 1);
                        }
                        ui.label(RichText::new(format!("von {count}")).small());
                    });
                    ui.end_row();
                    ui.label("Farbe in der Leiste");
                    let cat = (inp.category as usize).min(sources::CATEGORY_COLOURS.len() - 1);
                    egui::ComboBox::from_id_salt("cat").selected_text(sources::CATEGORY_COLOURS[cat].0).width(140.0).show_ui(ui, |ui| {
                        for (k, (n, c)) in sources::CATEGORY_COLOURS.iter().enumerate() {
                            let col = if k == 0 { Color32::from_gray(150) } else { sources::rgb(*c) };
                            ui.selectable_value(&mut inp.category, k as u8, RichText::new(format!("■  {n}")).color(col));
                        }
                    });
                    ui.end_row();
                    if !matches!(inp.kind, SourceKind::AudioIn { .. }) {
                        ui.label("Bildform");
                        let mut a = inp.aspect as usize;
                        small_combo(ui, ("asp", 0), &mut a, &sources::ASPECT_MODES, 240.0);
                        if a != inp.aspect as usize {
                            inp.aspect = a as u8;
                        }
                        ui.end_row();
                    }
                    ui.label("Klick auf die Quelle");
                    let mut c = inp.click_action as usize;
                    small_combo(ui, ("clk", 0), &mut c, &sources::CLICK_ACTIONS, 240.0);
                    inp.click_action = c as u8;
                    ui.end_row();
                    ui.label("„Senden“ nutzt");
                    let mut g = inp.go_slot as usize;
                    let names: Vec<&str> = slot_names.iter().map(|s| s.as_str()).collect();
                    small_combo(ui, ("go", 0), &mut g, &names, 240.0);
                    inp.go_slot = g as u8;
                    ui.end_row();
                    if inp.kind.has_audio() {
                        ui.label("Ton");
                        ui.checkbox(&mut inp.audio_auto, "Ton automatisch mit dem Bild ein- und ausschalten");
                        ui.end_row();
                    }
                    let pos = inp.position(now);
                    let list_pos = inp.slide;
                    let style = &mut inp.title_style;
                    let (paused, duration) = (inp.paused, inp.duration);
                    match &mut inp.kind {
                        SourceKind::Camera { hue } => {
                            ui.label("Farbton");
                            ui.add(egui::Slider::new(hue, 0.0..=1.0).show_value(false));
                            ui.end_row();
                        }
                        SourceKind::Bars => {}
                        SourceKind::Color { color } => {
                            ui.label("Farbe");
                            ui.color_edit_button_srgb(color);
                            ui.end_row();
                        }
                        SourceKind::Title { text, sub, bg, fg, lower_third } => {
                            ui.label("Zeile 1");
                            ui.text_edit_singleline(text);
                            ui.end_row();
                            ui.label("Zeile 2");
                            ui.text_edit_singleline(sub);
                            ui.end_row();
                            ui.label("Hintergrund");
                            ui.color_edit_button_srgb(bg);
                            ui.end_row();
                            ui.label("Schrift");
                            ui.color_edit_button_srgb(fg);
                            ui.end_row();
                            ui.label("Form");
                            ui.horizontal(|ui| {
                                ui.radio_value(lower_third, true, "Bauchbinde");
                                ui.radio_value(lower_third, false, "Vollbild");
                            });
                            ui.end_row();
                            if *lower_third {
                                ui.label("Stil");
                                egui::ComboBox::from_id_salt("tstyle").selected_text(sources::TITLE_STYLES[(*style).min(3)]).show_ui(ui, |ui| {
                                    for (k, n) in sources::TITLE_STYLES.iter().enumerate() {
                                        ui.selectable_value(style, k, *n);
                                    }
                                });
                                ui.end_row();
                            }
                        }
                        SourceKind::Clock { bg } => {
                            ui.label("Hintergrund");
                            ui.color_edit_button_srgb(bg);
                            ui.end_row();
                        }
                        SourceKind::Video { path, looping } => {
                            ui.label("Datei");
                            ui.vertical(|ui| {
                                ui.label(RichText::new(path.as_str()).small());
                                {
                                    let hit = ui.button("Andere Datei …").clicked();
                                    if let Some(p) = crate::files::file(&format!("video{id}"), hit, "", ("Videos und Musik", &["mp4", "mov", "mxf", "avi", "mkv", "webm", "m4v", "mts", "m2ts", "mpg", "wmv", "gif", "mp3", "wav", "aac", "m4a", "flac", "ogg", "opus", "wma"]))
                                    {
                                        *path = p.to_string_lossy().to_string();
                                        restart = true;
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Wiedergabe");
                            ui.horizontal(|ui| {
                                let lbl = if paused { "▶ Abspielen" } else { "⏸ Anhalten" };
                                if ui.button(lbl).clicked() {
                                    toggle_play = true;
                                }
                                if ui.button("⏮ Von vorn").clicked() {
                                    seek = Some(0.0);
                                }
                                if ui.button("−10 s").clicked() {
                                    seek = Some((pos - 10.0).max(0.0));
                                }
                                if ui.button("+10 s").clicked() {
                                    seek = Some(pos + 10.0);
                                }
                            });
                            ui.end_row();
                            ui.label("Position");
                            ui.horizontal(|ui| {
                                let total = duration.unwrap_or(0.0);
                                if total > 0.0 {
                                    let mut p = pos as f32;
                                    let r = ui.add(egui::Slider::new(&mut p, 0.0..=total as f32).show_value(false));
                                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                                        seek = Some(p as f64);
                                    }
                                    ui.label(RichText::new(format!("{} / {}", mmss(pos), mmss(total))).monospace());
                                } else {
                                    ui.label(RichText::new(mmss(pos)).monospace());
                                }
                            });
                            ui.end_row();
                            ui.label("");
                            if ui.checkbox(looping, "Endlos wiederholen").changed() {
                                restart = true;
                            }
                            ui.end_row();
                        }
                        SourceKind::Design { elems, .. } => {
                            ui.label("Gestaltung");
                            ui.horizontal(|ui| {
                                if ui.button("✎ Titel-Designer öffnen").clicked() {
                                    open_designer = true;
                                }
                                ui.label(RichText::new(format!("{} Elemente", elems.len())).small());
                            });
                            ui.end_row();
                        }
                        SourceKind::Mix { .. } => {
                            ui.label("Bedienung");
                            ui.label(RichText::new("Im Fenster „Zusätzliche Bildmischungen“ (Menü Ansicht) – oder per Ablauf: „Mischung N blende“.").small());
                            ui.end_row();
                        }
                        SourceKind::Guest { slot } => {
                            ui.label("Gast-Platz");
                            ui.horizontal(|ui| {
                                for k in 1..=4u8 {
                                    ui.selectable_value(slot, k, k.to_string());
                                }
                            });
                            ui.end_row();
                            ui.label("Link für den Gast");
                            ui.vertical(|ui| {
                                let url = guest_link.replace("gast=0", &format!("gast={slot}"));
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&url).monospace());
                                    if ui.small_button("Kopieren").clicked() {
                                        ui.ctx().copy_text(url.clone());
                                    }
                                });
                                if !guest_on {
                                    ui.colored_label(Color32::from_rgb(240, 180, 90), "Videoanruf ist ausgeschaltet.");
                                    if ui.button("Videoanruf einschalten").clicked() {
                                        guest_enable = true;
                                    }
                                }
                                ui.label(RichText::new("Den Link per Mail oder Chat schicken. Der Gast öffnet ihn im Browser, bestätigt die Zertifikat-Warnung und drückt „Teilnehmen“.").small());
                            });
                            ui.end_row();
                        }
                        SourceKind::Net { proto, name } => {
                            ui.label(if *proto == 1 { "OMT-Sender" } else { "NDI-Sender" });
                            ui.vertical(|ui| {
                                if ui.add(egui::TextEdit::singleline(name).desired_width(300.0)).lost_focus() {
                                    restart = true;
                                }
                                if ui.button("Neu verbinden").clicked() {
                                    restart = true;
                                }
                            });
                            ui.end_row();
                        }
                        SourceKind::Device { name, mode, audio } => {
                            ui.label("Gerät");
                            ui.horizontal(|ui| {
                                ui.label(name.as_str());
                                if ui.button("Neu verbinden").clicked() {
                                    restart = true;
                                }
                            });
                            ui.end_row();
                            ui.label("Bildgröße");
                            ui.horizontal(|ui| {
                                let list = crate::media::modes_of(&ffmpeg, name);
                                let shown = match &list {
                                    Some(l) => l.iter().find(|m| m.0 == *mode).map_or("Automatisch".to_string(), |m| m.1.clone()),
                                    None => "wird gelesen …".into(),
                                };
                                egui::ComboBox::from_id_salt("devmode").width(260.0).selected_text(shown).show_ui(ui, |ui| {
                                    if ui.selectable_label(mode.is_empty(), "Automatisch").clicked() {
                                        mode.clear();
                                        restart = true;
                                    }
                                    for (id, label) in list.iter().flatten() {
                                        if ui.selectable_label(mode == id, label).clicked() {
                                            *mode = id.clone();
                                            restart = true;
                                        }
                                    }
                                });
                                if list.is_none() {
                                    ui.add(egui::Spinner::new());
                                }
                            });
                            ui.end_row();
                            ui.label("Ton dazu");
                            let mics = crate::media::sound_inputs(&ffmpeg);
                            egui::ComboBox::from_id_salt("devsnd").width(260.0).selected_text(if audio.is_empty() { "Kein Ton" } else { audio.as_str() }).show_ui(ui, |ui| {
                                if ui.selectable_label(audio.is_empty(), "Kein Ton").clicked() {
                                    audio.clear();
                                    restart = true;
                                }
                                match &mics {
                                    None => {
                                        ui.add(egui::Spinner::new());
                                    }
                                    Some(l) => {
                                        for m in l {
                                            if ui.selectable_label(audio == m, m).clicked() {
                                                *audio = m.clone();
                                                restart = true;
                                            }
                                        }
                                    }
                                }
                            });
                            ui.end_row();
                        }
                        SourceKind::AudioIn { name } => {
                            ui.label("Gerät");
                            ui.vertical(|ui| {
                                ui.label(name.as_str());
                                if ui.button("Neu verbinden").clicked() {
                                    restart = true;
                                }
                            });
                            ui.end_row();
                        }
                        SourceKind::Screen { fps, window } => {
                            ui.label("Was");
                            ui.horizontal(|ui| {
                                let shown = if window.is_empty() { "Ganzer Bildschirm".to_string() } else { window.clone() };
                                let r = egui::ComboBox::from_id_salt("scrwin").selected_text(shown).width(300.0).show_ui(ui, |ui| {
                                    if ui.selectable_label(window.is_empty(), "Ganzer Bildschirm").clicked() {
                                        window.clear();
                                        restart = true;
                                    }
                                    for t in crate::extras::window_titles() {
                                        if ui.selectable_label(*window == t, &t).clicked() {
                                            *window = t;
                                            restart = true;
                                        }
                                    }
                                });
                                r.response.on_hover_text("Nur ein einzelnes Programmfenster aufnehmen");
                            });
                            ui.end_row();
                            ui.label("Bilder pro Sekunde");
                            if ui.add(egui::DragValue::new(fps).range(5..=60)).changed() {
                                restart = true;
                            }
                            ui.end_row();
                        }
                        SourceKind::Sequence { folder, fps, looping } => {
                            ui.label("Ordner");
                            ui.vertical(|ui| {
                                ui.label(RichText::new(if folder.is_empty() { "(keiner)" } else { folder.as_str() }).small());
                                {
                                    let hit = ui.button("Ordner wählen …").clicked();
                                    if let Some(p) = crate::files::folder(&format!("folge{id}"), hit, "Ordner mit nummerierten Bildern") {
                                        *folder = p.to_string_lossy().to_string();
                                        restart = true;
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Bilder pro Sekunde");
                            if ui.add(egui::DragValue::new(fps).range(1.0..=120.0).speed(0.2)).changed() {
                                restart = true;
                            }
                            ui.end_row();
                            ui.label("");
                            ui.horizontal(|ui| {
                                if ui.checkbox(looping, "Endlos wiederholen").changed() {
                                    restart = true;
                                }
                                if ui.button("⏮ Neu starten").clicked() {
                                    restart = true;
                                }
                            });
                            ui.end_row();
                        }
                        SourceKind::Delay { input, secs } => {
                            ui.label("Quelle");
                            let shown = others.iter().find(|o| o.0 == *input).map_or("(wählen)".to_string(), |o| o.1.clone());
                            egui::ComboBox::from_id_salt("delsrc").selected_text(shown).width(220.0).show_ui(ui, |ui| {
                                for (oid, oname) in &others {
                                    ui.selectable_value(input, *oid, oname);
                                }
                            });
                            ui.end_row();
                            ui.label("Verzögerung");
                            ui.add(egui::Slider::new(secs, 0.1..=30.0).suffix(" s").logarithmic(true));
                            ui.end_row();
                        }
                        SourceKind::Studio { style: st, person, screen } => {
                            ui.label("Studio");
                            egui::ComboBox::from_id_salt("studio").selected_text(sources::STUDIO_STYLES[(*st).min(2)]).show_ui(ui, |ui| {
                                for (k, n) in sources::STUDIO_STYLES.iter().enumerate() {
                                    ui.selectable_value(st, k, *n);
                                }
                            });
                            ui.end_row();
                            for (lbl, v, salt) in [("Sprecher (freigestellt)", person, "stp"), ("Bildschirm an der Wand", screen, "sts")] {
                                ui.label(lbl);
                                let shown = others.iter().find(|o| o.0 == *v).map_or("(keine)".to_string(), |o| o.1.clone());
                                egui::ComboBox::from_id_salt(salt).selected_text(shown).width(220.0).show_ui(ui, |ui| {
                                    ui.selectable_value(v, 0, "(keine)");
                                    for (oid, oname) in &others {
                                        ui.selectable_value(v, *oid, oname);
                                    }
                                });
                                ui.end_row();
                            }
                            ui.label("");
                            ui.label(RichText::new("Tipp: beim Sprecher unter „Bildlage, Farbe & Green Screen“ die Hintergrundfarbe ausstanzen.").small().weak());
                            ui.end_row();
                        }
                        SourceKind::Drawing { lines } => {
                            ui.label("Zeichnen");
                            ui.vertical(|ui| {
                                let pid = ui.id().with("pen");
                                let (mut col, mut width): ([u8; 3], f32) = ui.data(|d| d.get_temp(pid)).unwrap_or(([255, 210, 40], 6.0));
                                ui.horizontal(|ui| {
                                    ui.label("Stift");
                                    ui.color_edit_button_srgb(&mut col);
                                    ui.add(egui::Slider::new(&mut width, 1.0..=30.0).show_value(false));
                                    if ui.button("↶ Zurück").clicked() {
                                        lines.pop();
                                    }
                                    if ui.button("Alles löschen").clicked() {
                                        lines.clear();
                                    }
                                });
                                ui.data_mut(|d| d.insert_temp(pid, (col, width)));
                                let (resp, painter) = ui.allocate_painter(vec2(448.0, 252.0), Sense::drag());
                                let r = resp.rect;
                                sources::checker(&painter, r);
                                let tmp = sources::Input::new(0, "", SourceKind::Drawing { lines: lines.clone() });
                                sources::draw_input(&painter, r, &tmp, 1.0, now, &[]);
                                if let Some(pos) = resp.interact_pointer_pos() {
                                    let q = [((pos.x - r.left()) / r.width()).clamp(0.0, 1.0), ((pos.y - r.top()) / r.height()).clamp(0.0, 1.0)];
                                    if resp.drag_started() || lines.is_empty() && resp.dragged() {
                                        lines.push(sources::Line { pts: vec![q], color: col, width });
                                    } else if resp.dragged() {
                                        if let Some(l) = lines.last_mut() {
                                            l.pts.push(q);
                                        }
                                    }
                                }
                                ui.label(RichText::new("Mit gedrückter Maustaste hineinzeichnen – erscheint sofort im Bild (als Einblendung über die Sendung legen).").small().weak());
                            });
                            ui.end_row();
                        }
                        SourceKind::Stream { url } => {
                            ui.label("Adresse");
                            ui.vertical(|ui| {
                                ui.add(egui::TextEdit::singleline(url).desired_width(320.0).hint_text("rtmp://…  srt://…  https://…/index.m3u8  rtsp://…"));
                                if ui.button("Verbinden").clicked() {
                                    restart = true;
                                }
                            });
                            ui.end_row();
                        }
                        SourceKind::Countdown { secs, text, bg, fg } => {
                            ui.label("Text");
                            ui.text_edit_singleline(text);
                            ui.end_row();
                            ui.label("Dauer");
                            ui.horizontal(|ui| {
                                let mut m = *secs / 60;
                                let mut s = *secs % 60;
                                let a = ui.add(egui::DragValue::new(&mut m).range(0..=599).suffix(" min")).changed();
                                let b = ui.add(egui::DragValue::new(&mut s).range(0..=59).suffix(" s")).changed();
                                if a || b {
                                    *secs = m * 60 + s;
                                }
                            });
                            ui.end_row();
                            ui.label("Steuerung");
                            ui.horizontal(|ui| {
                                if ui.button("▶ Start").clicked() {
                                    timer = Some(0);
                                }
                                if ui.button("⏸ Stopp").clicked() {
                                    timer = Some(1);
                                }
                                if ui.button("⏮ Zurück").clicked() {
                                    timer = Some(2);
                                }
                            });
                            ui.end_row();
                            ui.label("Hintergrund");
                            ui.color_edit_button_srgb(bg);
                            ui.end_row();
                            ui.label("Schrift");
                            ui.color_edit_button_srgb(fg);
                            ui.end_row();
                        }
                        SourceKind::Ticker { text, speed, bg, fg } => {
                            ui.label("Text");
                            ui.add(egui::TextEdit::multiline(text).desired_rows(2).desired_width(320.0));
                            ui.end_row();
                            ui.label("Tempo");
                            ui.add(egui::Slider::new(speed, 0.2..=4.0).show_value(false));
                            ui.end_row();
                            ui.label("Band");
                            ui.color_edit_button_srgb(bg);
                            ui.end_row();
                            ui.label("Schrift");
                            ui.color_edit_button_srgb(fg);
                            ui.end_row();
                        }
                        SourceKind::Combo { layers } => {
                            ui.label("Anordnung");
                            ui.horizontal_wrapped(|ui| {
                                for (name, boxes) in sources::COMBO_PRESETS.iter() {
                                    if ui.small_button(*name).clicked() {
                                        for (k, b) in boxes.iter().enumerate() {
                                            let fallback = others.get(k).map_or(0, |o| o.0);
                                            if k >= layers.len() {
                                                layers.push(sources::Layer { input: fallback, x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
                                            }
                                            let l = &mut layers[k];
                                            (l.x, l.y, l.w, l.h) = (b[0], b[1], b[2], b[3]);
                                        }
                                        layers.truncate(boxes.len());
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Ebenen");
                            ui.vertical(|ui| {
                                let mut remove = None;
                                for (k, l) in layers.iter_mut().enumerate() {
                                    ui.horizontal(|ui| {
                                        let shown = others.iter().find(|o| o.0 == l.input).map_or("(wählen)".to_string(), |o| o.1.clone());
                                        egui::ComboBox::from_id_salt(("layer", k)).selected_text(shown).width(130.0).show_ui(ui, |ui| {
                                            for (oid, oname) in &others {
                                                ui.selectable_value(&mut l.input, *oid, oname);
                                            }
                                        });
                                        for (lbl, v) in [("x", &mut l.x), ("y", &mut l.y), ("B", &mut l.w), ("H", &mut l.h)] {
                                            let mut pc = *v * 100.0;
                                            if ui.add(egui::DragValue::new(&mut pc).range(-100.0..=200.0).speed(0.5).prefix(format!("{lbl} ")).suffix("%")).changed() {
                                                *v = pc / 100.0;
                                            }
                                        }
                                        if ui.small_button("✖").clicked() {
                                            remove = Some(k);
                                        }
                                    });
                                }
                                if let Some(k) = remove {
                                    layers.remove(k);
                                }
                                if layers.len() < 8 && ui.button("+ Ebene").clicked() {
                                    let fallback = others.first().map_or(0, |o| o.0);
                                    layers.push(sources::Layer { input: fallback, x: 0.6, y: 0.6, w: 0.35, h: 0.35 });
                                }
                            });
                            ui.end_row();
                        }
                        SourceKind::Replay { speed, secs } => {
                            ui.label("Tempo");
                            ui.add(egui::Slider::new(speed, 0.1..=1.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)));
                            ui.end_row();
                            ui.label("Länge");
                            ui.add(egui::Slider::new(secs, 2.0..=20.0).suffix(" s"));
                            ui.end_row();
                            ui.label("");
                            if ui.button("⟲ Wiederholung jetzt zeigen").clicked() {
                                replay = true;
                            }
                            ui.end_row();
                        }
                        SourceKind::Web { url, secs, transparent, live, zoom } => {
                            ui.label("Adresse");
                            ui.vertical(|ui| {
                                ui.add(egui::TextEdit::singleline(url).desired_width(320.0).hint_text("https://…  oder Datei: file:///C:/…/grafik.html"));
                                if ui.button("Jetzt laden").clicked() {
                                    restart = true;
                                }
                            });
                            ui.end_row();
                            ui.label("Bild");
                            ui.horizontal(|ui| {
                                ui.checkbox(live, "live (bewegt)").on_hover_text("Die Seite läuft ständig mit und bringt auch ihren Ton mit. Ausgeschaltet wird nur alle paar Sekunden ein Foto gemacht – das spart Rechenzeit.");
                                if !*live {
                                    ui.add(egui::Slider::new(secs, 2.0..=300.0).logarithmic(true).prefix("alle ").suffix(" s"));
                                }
                            });
                            ui.end_row();
                            ui.label("Größe des Inhalts");
                            let mut pc = *zoom * 100.0;
                            if ui.add(egui::Slider::new(&mut pc, 25.0..=400.0).suffix(" %").max_decimals(0)).on_hover_text("Größer = Schrift und Elemente der Seite werden größer").drag_stopped() || (*zoom * 100.0 - pc).abs() > 0.5 && !ui.input(|i| i.pointer.any_down()) {
                                *zoom = pc / 100.0;
                            }
                            ui.end_row();
                            ui.label("Hintergrund");
                            ui.checkbox(transparent, "durchsichtig (für Einblendungen)");
                            ui.end_row();
                        }
                        SourceKind::List { files, looping } => {
                            ui.label("Dateien");
                            ui.vertical(|ui| {
                                let mut remove = None;
                                let mut up = None;
                                for (k, f) in files.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        let name = std::path::Path::new(f).file_name().map_or(f.clone(), |n| n.to_string_lossy().to_string());
                                        let cur = k == list_pos;
                                        ui.label(RichText::new(format!("{}{}. {name}", if cur { "▶ " } else { "" }, k + 1)).strong().color(if cur { Color32::WHITE } else { Color32::from_gray(180) }));
                                        if k > 0 && ui.small_button("↑").clicked() {
                                            up = Some(k);
                                        }
                                        if ui.small_button("✖").clicked() {
                                            remove = Some(k);
                                        }
                                    });
                                }
                                if let Some(k) = up {
                                    files.swap(k, k - 1);
                                }
                                if let Some(k) = remove {
                                    files.remove(k);
                                    restart = true;
                                }
                                {
                                    let hit = ui.button("+ Dateien hinzufügen …").clicked();
                                    if let Some(ps) = crate::files::files(&format!("liste{id}"), hit, "", Some(("Videos und Musik", &["mp4", "mov", "mxf", "avi", "mkv", "webm", "m4v", "mts", "mpg", "wmv", "mp3", "wav", "aac", "m4a", "flac", "ogg"])))
                                    {
                                        let was_empty = files.is_empty();
                                        files.extend(ps.into_iter().map(|p| p.to_string_lossy().to_string()));
                                        if was_empty {
                                            restart = true;
                                        }
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Wiedergabe");
                            ui.horizontal(|ui| {
                                if ui.button("⏮ Voriges").clicked() {
                                    list_step = Some(-1);
                                }
                                if ui.button("Nächstes ⏭").clicked() {
                                    list_step = Some(1);
                                }
                                ui.checkbox(looping, "am Ende von vorn");
                            });
                            ui.end_row();
                        }
                        SourceKind::Slides { folder, secs } => {
                            ui.label("Folien");
                            ui.horizontal(|ui| {
                                if ui.button("⏮ Vorige").clicked() {
                                    list_step = Some(-1);
                                }
                                if ui.button("Nächste ⏭").clicked() {
                                    list_step = Some(1);
                                }
                                ui.label(RichText::new(format!("Bild {}", list_pos + 1)).small());
                            });
                            ui.end_row();
                            ui.label("Ordner");
                            ui.vertical(|ui| {
                                ui.label(RichText::new(if folder.is_empty() { "(keiner)" } else { folder.as_str() }).small());
                                {
                                    let hit = ui.button("Ordner wählen …").clicked();
                                    if let Some(p) = crate::files::folder(&format!("dia{id}"), hit, "Ordner mit Bildern") {
                                        *folder = p.to_string_lossy().to_string();
                                        restart = true;
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Bild wechselt");
                            ui.horizontal(|ui| {
                                let mut auto = *secs > 0.0;
                                if ui.checkbox(&mut auto, "von selbst alle").changed() {
                                    *secs = if auto { 5.0 } else { 0.0 };
                                }
                                if auto {
                                    ui.add(egui::Slider::new(secs, 1.0..=60.0).suffix(" s"));
                                } else {
                                    ui.label(RichText::new("nur per Hand (Nächste / Vorige)").small());
                                }
                            });
                            ui.end_row();
                        }
                        SourceKind::Image { path } => {
                            ui.label("Datei");
                            ui.vertical(|ui| {
                                ui.label(RichText::new(path.as_str()).small());
                                {
                                    let hit = ui.button("Andere Datei …").clicked();
                                    if let Some(p) = MixerApp::pick_image_file(&format!("bild{id}"), hit) {
                                        *path = p.to_string_lossy().to_string();
                                        reload = Some(path.clone());
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    }
                    if matches!(inp.kind, SourceKind::Title { .. } | SourceKind::Ticker { .. } | SourceKind::Countdown { .. } | SourceKind::Design { .. }) {
                        if !inp.text_file.is_empty() && matches!(inp.kind, SourceKind::Title { .. } | SourceKind::Design { .. }) {
                            ui.label("Namensliste");
                            ui.horizontal(|ui| {
                                if ui.button("⏮ Voriger").clicked() {
                                    list_step = Some(-1);
                                }
                                if ui.button("Nächster ⏭").clicked() {
                                    list_step = Some(1);
                                }
                                ui.label(RichText::new(format!("Eintrag {}", inp.slide + 1)).small());
                            });
                            ui.end_row();
                        }
                        ui.label("Text aus Datei");
                        ui.horizontal(|ui| {
                            if inp.text_file.is_empty() {
                                {
                                    let hit = ui.button("Textdatei wählen …").on_hover_text("Zeile 1 und 2 der Datei werden angezeigt und bei jeder Änderung sofort erneuert – z. B. für Spielstände. Namensliste: je Zeile „Name;Funktion“, dann mit „Nächster“ weiterschalten.").clicked();
                                    if let Some(p) = crate::files::file(&format!("text{id}"), hit, "", ("Text", &["txt", "csv"])) {
                                        inp.text_file = p.to_string_lossy().to_string();
                                    }
                                }
                            } else {
                                ui.label(RichText::new(inp.text_file.as_str()).small());
                                if ui.small_button("✖").on_hover_text("Verbindung zur Datei lösen").clicked() {
                                    inp.text_file.clear();
                                }
                            }
                        });
                        ui.end_row();
                    }
                    if matches!(inp.kind, SourceKind::Video { .. } | SourceKind::List { .. }) {
                        ui.label("Beim Senden");
                        ui.vertical(|ui| {
                            ui.checkbox(&mut inp.auto_play, "mit dem Übergang abspielen");
                            ui.checkbox(&mut inp.auto_pause, "nach dem Verlassen der Sendung anhalten");
                            ui.checkbox(&mut inp.auto_restart, "nach dem Verlassen auf den Anfang setzen");
                        });
                        ui.end_row();
                    }
                    ui.label("Info");
                    ui.vertical(|ui| {
                        match (&inp.kind, &probe) {
                            (SourceKind::Video { .. }, Some(p)) => {
                                ui.label(RichText::new(format!("Datei: {p}")).small());
                            }
                            (SourceKind::Video { .. }, None) => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(12.0));
                                    ui.label(RichText::new("Datei wird gelesen …").small());
                                });
                            }
                            _ => {}
                        }
                        if let Some(t) = &inp.texture {
                            let [w, h] = t.size();
                            ui.label(RichText::new(format!("Bild im Mischer: {w} × {h}")).small());
                        }
                        if feed {
                            ui.label(RichText::new(format!("Bilder pro Sekunde: {fps:.0} · {}", if inp.interlaced { "Halbbilder werden entfernt" } else { "Vollbilder" })).small());
                        }
                        if let Some(d) = inp.duration {
                            ui.label(RichText::new(format!("Länge: {}", mmss(d))).small());
                        }
                        if !feed && inp.texture.is_none() {
                            ui.label(RichText::new("vom Mischer gezeichnet – scharf in jeder Ausgabegröße").small());
                        }
                    });
                    ui.end_row();
                });
                }
                1 => {
                    if inp.kind.has_audio() {
                        egui::Grid::new("edit_a").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                    if inp.kind.has_audio() {
                        ui.label("Lautstärke");
                        ui.add(egui::Slider::new(&mut inp.volume, 0.0..=1.0).show_value(false));
                        ui.end_row();
                        ui.label("Verstärkung");
                        ui.add(egui::Slider::new(&mut inp.gain_db, 0.0..=24.0).suffix(" dB")).on_hover_text("Für leise Mikrofone");
                        ui.end_row();
                        ui.label("Balance");
                        ui.horizontal(|ui| {
                            ui.add(egui::Slider::new(&mut inp.pan, -1.0..=1.0).show_value(false)).on_hover_text("Links ↔ Rechts");
                            if ui.small_button("Mitte").clicked() {
                                inp.pan = 0.0;
                            }
                        });
                        ui.end_row();
                        ui.label("Kanäle");
                        let mut c = inp.channels as usize;
                        small_combo(ui, ("chan", 0), &mut c, &sources::CHANNEL_MODES, 220.0);
                        inp.channels = c as u8;
                        ui.end_row();
                        ui.label("Ton verzögern");
                        ui.add(egui::Slider::new(&mut inp.delay_ms, 0..=1000).suffix(" ms")).on_hover_text("Wenn der Ton vor dem Bild kommt (lippensynchron)");
                        ui.end_row();
                        ui.label("Klang (EQ)");
                        ui.horizontal(|ui| {
                            for (k, n) in ["Tiefen", "Mitten", "Höhen"].iter().enumerate() {
                                ui.add(egui::DragValue::new(&mut inp.eq[k]).range(-12.0..=12.0).speed(0.2).prefix(format!("{n} ")).suffix(" dB").max_decimals(1));
                            }
                        });
                        ui.end_row();
                        ui.label("Rauschsperre");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut inp.gate_on, "an");
                            ui.add_enabled(inp.gate_on, egui::Slider::new(&mut inp.gate_db, -70.0..=-10.0).suffix(" dB")).on_hover_text("Leiser als dieser Wert wird stumm – gegen Rauschen und Raumgeräusche");
                        });
                        ui.end_row();
                        ui.label("Kompressor");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut inp.comp_on, "an");
                            ui.add_enabled(inp.comp_on, egui::Slider::new(&mut inp.comp_db, -40.0..=0.0).suffix(" dB")).on_hover_text("Ab diesem Pegel wird lauter Ton gebremst");
                            ui.add_enabled(inp.comp_on, egui::DragValue::new(&mut inp.comp_ratio).range(1.0..=20.0).speed(0.1).prefix("1:").max_decimals(1));
                        });
                        ui.end_row();
                        ui.label("Ton-Wege");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut inp.audio_on, "Summe");
                            for k in 0..audio::N_BUS {
                                let mut on = inp.bus_bits() & (1 << k) != 0;
                                if ui.checkbox(&mut on, ["A", "B", "C", "D", "E", "F", "G"][k]).on_hover_text(audio::BUS_NAMES[k]).changed() {
                                    inp.set_bus(k, on);
                                }
                            }
                        });
                        ui.end_row();
                    }
                        });
                        ui.add_space(6.0);
                        if ui.button("Mehr: Rauschfilter, Lautheit, Effekte …").clicked() {
                            open_fx = true;
                        }
                    } else {
                        ui.label(RichText::new("Diese Quelle hat keinen Ton.").color(Color32::from_gray(160)));
                    }
                }
                2 => {
                    let lk = &mut inp.look;
                    egui::Grid::new("look_pos").num_columns(2).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
                        ui.label("Größe");
                        ui.add(egui::Slider::new(&mut lk.zoom, 0.1..=4.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)));
                        ui.end_row();
                        ui.label("Links/Rechts");
                        ui.add(egui::Slider::new(&mut lk.x, -1.0..=1.0).show_value(false));
                        ui.end_row();
                        ui.label("Oben/Unten");
                        ui.add(egui::Slider::new(&mut lk.y, -1.0..=1.0).show_value(false));
                        ui.end_row();
                        for (k, t) in ["Zuschnitt links", "Zuschnitt oben", "Zuschnitt rechts", "Zuschnitt unten"].iter().enumerate() {
                            ui.label(*t);
                            let mut pc = lk.crop[k] * 100.0;
                            if ui.add(egui::Slider::new(&mut pc, 0.0..=45.0).suffix(" %").max_decimals(1)).changed() {
                                lk.crop[k] = pc / 100.0;
                            }
                            ui.end_row();
                        }
                        ui.label("Drehen");
                        ui.horizontal(|ui| {
                            ui.add(egui::Slider::new(&mut lk.rotate, -180.0..=180.0).suffix("°").max_decimals(0));
                            if ui.small_button("⟲ 90°").clicked() {
                                lk.rotate = (lk.rotate - 90.0 + 540.0).rem_euclid(360.0) - 180.0;
                            }
                            if ui.small_button("⟳ 90°").clicked() {
                                lk.rotate = (lk.rotate + 90.0 + 540.0).rem_euclid(360.0) - 180.0;
                            }
                        });
                        ui.end_row();
                        ui.label("Spiegeln");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut lk.flip_h, "links ↔ rechts");
                            ui.checkbox(&mut lk.flip_v, "oben ↕ unten");
                        });
                        ui.end_row();
                    });
                    if ui.button("Lage zurücksetzen").clicked() {
                        let d = sources::Look::default();
                        (lk.zoom, lk.x, lk.y, lk.crop, lk.rotate, lk.flip_h, lk.flip_v) = (d.zoom, d.x, d.y, d.crop, d.rotate, d.flip_h, d.flip_v);
                    }
                }
                3 => {
                    if inp.kind.has_picture() {
                        let lk = &mut inp.look;
                        egui::Grid::new("look_col").num_columns(2).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
                            ui.label("Helligkeit");
                            ui.add(egui::Slider::new(&mut lk.brightness, -0.5..=0.5).max_decimals(2));
                            ui.end_row();
                            ui.label("Kontrast");
                            ui.add(egui::Slider::new(&mut lk.contrast, 0.3..=2.0).max_decimals(2));
                            ui.end_row();
                            ui.label("Sättigung");
                            ui.add(egui::Slider::new(&mut lk.saturation, 0.0..=2.5).max_decimals(2));
                            ui.end_row();
                            ui.label("Gamma (Mitten)");
                            ui.add(egui::Slider::new(&mut lk.gamma, 0.3..=3.0).max_decimals(2));
                            ui.end_row();
                            ui.label("Farbton drehen");
                            ui.add(egui::Slider::new(&mut lk.hue, -180.0..=180.0).suffix("°").max_decimals(0));
                            ui.end_row();
                            ui.label("Nachschärfen");
                            ui.add(egui::Slider::new(&mut lk.sharpen, 0.0..=2.0).max_decimals(2));
                            ui.end_row();
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new("Farbtabelle (LUT, .cube)").strong());
                        ui.horizontal(|ui| {
                            let name = std::path::Path::new(&lk.lut).file_name().map_or("keine".to_string(), |n| n.to_string_lossy().to_string());
                            if ui.button("Datei wählen …").on_hover_text("z. B. eine Tabelle, die Log-Aufnahmen der Kamera in normale Farben umrechnet").clicked() {
                                pick_lut = true;
                            }
                            ui.add(egui::Label::new(name).truncate()).on_hover_text(&lk.lut);
                            if !lk.lut.is_empty() && ui.small_button("✖").on_hover_text("Keine Farbtabelle").clicked() {
                                lk.lut.clear();
                            }
                        });
                        if !lk.lut.is_empty() {
                            ui.horizontal(|ui| {
                                ui.label("Stärke");
                                ui.add(egui::Slider::new(&mut lk.lut_amount, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)));
                            });
                            if let Some(e) = crate::lut::problem(&lk.lut) {
                                ui.horizontal(|ui| {
                                    ui.colored_label(Color32::from_rgb(240, 130, 130), format!("⚠ {e}"));
                                    if ui.small_button("Noch einmal lesen").clicked() {
                                        crate::lut::forget(&lk.lut);
                                    }
                                });
                            }
                        }
                        ui.add_space(4.0);
                        if ui.button("Farbe zurücksetzen").clicked() {
                            (lk.brightness, lk.contrast, lk.saturation, lk.gamma, lk.hue, lk.sharpen) = (0.0, 1.0, 1.0, 1.0, 0.0, 0.0);
                        }
                    } else {
                        ui.label(RichText::new("Farbregler wirken auf alle Quellen mit einem Bild (nicht auf gezeichnete wie Titel, Farbe oder Uhr).").color(Color32::from_gray(160)));
                    }
                }
                4 => {
                    if inp.kind.has_picture() {
                        let lk = &mut inp.look;
                        ui.label(RichText::new("Verschiebt die Farben in dunklen, mittleren und hellen Bildteilen getrennt.").small().color(Color32::from_gray(170)));
                        egui::Grid::new("look_bal").num_columns(4).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
                            ui.label("");
                            for (t, c) in [("Rot", Color32::from_rgb(230, 90, 90)), ("Grün", Color32::from_rgb(90, 200, 110)), ("Blau", Color32::from_rgb(100, 150, 240))] {
                                ui.label(RichText::new(t).color(c));
                            }
                            ui.end_row();
                            for (row, t) in ["Tiefen", "Mitten", "Lichter"].iter().enumerate() {
                                ui.label(*t);
                                for ch in 0..3 {
                                    ui.add(egui::DragValue::new(&mut lk.balance[row][ch]).range(-1.0..=1.0).speed(0.005).max_decimals(2));
                                }
                                ui.end_row();
                            }
                        });
                        if ui.button("Farbkorrektur zurücksetzen").clicked() {
                            lk.balance = [[0.0; 3]; 3];
                        }
                    } else {
                        ui.label(RichText::new("Die Farbkorrektur wirkt auf alle Quellen mit einem Bild (nicht auf gezeichnete wie Titel, Farbe oder Uhr).").color(Color32::from_gray(160)));
                    }
                }
                5 => {
                    if inp.kind.has_picture() {
                        let lk = &mut inp.look;
                        egui::Grid::new("look_key").num_columns(2).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
                            ui.label("Farbe ausstanzen");
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut lk.key, "an");
                                ui.color_edit_button_srgb(&mut lk.key_color);
                                if ui.small_button("Grün").clicked() {
                                    lk.key_color = [0, 177, 64];
                                }
                                if ui.small_button("Blau").clicked() {
                                    lk.key_color = [0, 71, 187];
                                }
                            });
                            ui.end_row();
                            ui.label("Toleranz");
                            ui.add(egui::Slider::new(&mut lk.key_amount, 0.05..=0.6).max_decimals(2)).on_hover_text("Wie ähnlich eine Farbe sein muss, um durchsichtig zu werden");
                            ui.end_row();
                            ui.label("Weicher Rand");
                            ui.add(egui::Slider::new(&mut lk.key_soft, 0.0..=0.5).max_decimals(2)).on_hover_text("Übergang zwischen durchsichtig und sichtbar, z. B. für Haare");
                            ui.end_row();
                            ui.label("Farbsaum entfernen");
                            ui.add(egui::Slider::new(&mut lk.key_spill, 0.0..=1.0).max_decimals(2)).on_hover_text("Nimmt den grünen oder blauen Schimmer von Haut und Haaren");
                            ui.end_row();
                            ui.label("Schwarz ausstanzen");
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut lk.luma, "dunkle Teile durchsichtig");
                                ui.add(egui::Slider::new(&mut lk.luma_amount, 0.02..=0.5).show_value(false)).on_hover_text("Bis zu welcher Helligkeit durchsichtig wird – für Grafiken auf schwarzem Grund");
                            });
                            ui.end_row();
                        });
                    } else {
                        ui.label(RichText::new("Ausstanzen wirkt auf alle Quellen mit einem Bild (nicht auf gezeichnete wie Titel, Farbe oder Uhr).").color(Color32::from_gray(160)));
                    }
                }
                6 => {
                    ui.label(RichText::new("Weitere Quellen, die über dieser Quelle liegen (z. B. Logo, Bild im Bild). Position und Größe in % des Bildes.").small().color(Color32::from_gray(170)));
                    ui.add_space(4.0);
                    let mut remove = None;
                    let mut up = None;
                    for (k, l) in inp.layers.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}.", k + 1)).strong());
                            pick(ui, ("ilayer", k), &mut l.input, &others, "(wählen)");
                            for (lbl, v) in [("x", &mut l.x), ("y", &mut l.y), ("B", &mut l.w), ("H", &mut l.h)] {
                                let mut pc = *v * 100.0;
                                if ui.add(egui::DragValue::new(&mut pc).range(-100.0..=200.0).speed(0.5).prefix(format!("{lbl} ")).suffix("%").max_decimals(0)).changed() {
                                    *v = pc / 100.0;
                                }
                            }
                            if k > 0 && ui.small_button("↑").clicked() {
                                up = Some(k);
                            }
                            if ui.small_button("✖").clicked() {
                                remove = Some(k);
                            }
                        });
                    }
                    if let Some(k) = up {
                        inp.layers.swap(k, k - 1);
                    }
                    if let Some(k) = remove {
                        inp.layers.remove(k);
                    }
                    ui.horizontal(|ui| {
                        if inp.layers.len() < 10 && ui.button("+ Ebene").clicked() {
                            let first = others.first().map_or(0, |o| o.0);
                            inp.layers.push(sources::Layer { input: first, x: 0.62, y: 0.06, w: 0.33, h: 0.33 });
                        }
                        if !inp.layers.is_empty() && ui.button("Alle entfernen").clicked() {
                            inp.layers.clear();
                        }
                    });
                }
                7 => {
                    ui.label(RichText::new("Was automatisch passieren soll, wenn mit dieser Quelle etwas geschieht.").small().color(Color32::from_gray(170)));
                    ui.add_space(4.0);
                    let events: [usize; 4] = [0, 1, 2, 5];
                    let ev_names: Vec<&str> = events.iter().map(|e| settings::ACT_EVENTS[*e]).collect();
                    let script_names: Vec<&str> = scripts.iter().map(|s| s.as_str()).collect();
                    let mut remove = None;
                    for (k, a) in acts.iter_mut().enumerate() {
                        if a.input != id || !settings::event_has_input(a.event) {
                            continue;
                        }
                        Frame::new().fill(Color32::from_gray(38)).corner_radius(6).inner_margin(Margin::same(6)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Wenn");
                                let mut e = events.iter().position(|x| *x == a.event).unwrap_or(0);
                                small_combo(ui, ("tev", k), &mut e, &ev_names, 190.0);
                                a.event = events[e];
                                if ui.small_button("✖").on_hover_text("Löschen").clicked() {
                                    remove = Some(k);
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("dann");
                                small_combo(ui, ("tact", k), &mut a.action, &settings::ACT_ACTIONS, 190.0);
                                match a.action {
                                    0 => {
                                        small_combo(ui, ("tn", k), &mut a.n, &settings::OVERLAY_NAMES, 110.0);
                                        pick(ui, ("ttg", k), &mut a.target, &everyone, "(wählen)");
                                    }
                                    1 => small_combo(ui, ("tn", k), &mut a.n, &settings::OVERLAY_NAMES, 110.0),
                                    4 => small_combo(ui, ("tn", k), &mut a.n, &script_names, 150.0),
                                    5..=9 => pick(ui, ("ttg", k), &mut a.target, &everyone, "(wählen)"),
                                    _ => {}
                                }
                            });
                        });
                    }
                    if let Some(k) = remove {
                        acts.remove(k);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("+ Neuer Auslöser").clicked() {
                            acts.push(settings::Activator { event: 0, input: id, action: 0, n: 0, target: id, cmd: String::new() });
                        }
                        if ui.button("Alle Automatik-Regeln …").clicked() {
                            open_rules = true;
                        }
                    });
                }
                8 => {
                    let (t, c) = if on_prog {
                        ("auf Sendung", Color32::from_rgb(220, 60, 50))
                    } else if on_prev {
                        ("in der Vorschau", Color32::from_rgb(60, 180, 90))
                    } else if !on_ov.is_empty() {
                        ("eingeblendet", Color32::from_rgb(220, 140, 40))
                    } else {
                        ("frei", Color32::from_gray(120))
                    };
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 8.0, c);
                        ui.label(RichText::new(format!("Signallicht jetzt: {t}")).strong());
                    });
                    ui.add_space(6.0);
                    ui.label("Signallicht für diese Quelle auf einem Handy oder Tablet im selben Netz:");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&tally_url).monospace());
                        if ui.small_button("Kopieren").clicked() {
                            ui.ctx().copy_text(tally_url.clone());
                        }
                        if ui.small_button("Öffnen").clicked() {
                            crate::mixer::tools::open_external(&tally_url);
                        }
                    });
                    if !web_on {
                        ui.colored_label(Color32::from_rgb(240, 180, 90), "Die Fernsteuerung ist aus – das Signallicht braucht sie.");
                        if ui.button("Fernsteuerung einschalten").clicked() {
                            enable_web = true;
                        }
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("Rot = auf Sendung, Grün = Vorschau. Lichter am Rechner (USB/Netz) stellst du unter Einstellungen → Signallichter ein.").small().color(Color32::from_gray(160)));
                }
                9 => {
                    if matches!(inp.kind, SourceKind::Device { .. } | SourceKind::Stream { .. }) {
                        egui::Grid::new("edit_ptz").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                            ui.label("Schwenkkamera");
                            ui.vertical(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut inp.ptz).desired_width(200.0).hint_text("IP-Adresse (VISCA über IP)"));
                                if !inp.ptz.trim().is_empty() {
                                    ptz_ui(ui, &inp.ptz, &mut ptz_msg);
                                }
                            });
                            ui.end_row();
                        });
                    } else {
                        ui.label(RichText::new("Schwenkkameras gibt es bei Kameras und Netzwerk-Streams.").color(Color32::from_gray(160)));
                    }
                }
                _ => {
                    egui::Grid::new("edit_adv").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                        if feed {
                            ui.label("Bild");
                            ui.checkbox(&mut inp.frozen, "Einfrieren (aktuelles Bild stehen lassen)");
                            ui.end_row();
                        }
                        if matches!(inp.kind, SourceKind::Video { .. } | SourceKind::List { .. } | SourceKind::Device { .. } | SourceKind::Stream { .. }) {
                            ui.label("Video-Art");
                            ui.vertical(|ui| {
                                ui.checkbox(&mut inp.has_alpha, "enthält Durchsichtigkeit").on_hover_text("Für Videos mit Transparenz (z. B. WebM/MOV mit Alpha) – dahinter bleibt das Bild sichtbar");
                                if ui.checkbox(&mut inp.interlaced, "Halbbilder (Zeilensprung) entfernen").on_hover_text("Kammartige Streifen bei Bewegung entfernen").changed() {
                                    restart = true;
                                }
                            });
                            ui.end_row();
                        }
                        ui.label("Kennung");
                        ui.label(RichText::new(format!("Nr. {} · intern {}", place + 1, inp.id)).small().monospace());
                        ui.end_row();
                    });
                    if ui.button("Alle Bild-Einstellungen zurücksetzen").clicked() {
                        inp.look = sources::Look::default();
                        inp.aspect = 0;
                        inp.layers.clear();
                    }
                }
                }
                });
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(pv);
                    let (resp, painter) = ui.allocate_painter(vec2(pv, pv / aspect), Sense::hover());
                    let r = resp.rect;
                    sources::checker(&painter, r);
                    if let Some(me) = snapshot.iter().find(|i| i.id == id) {
                        sources::draw_input(&painter.with_clip_rect(r), r, me, 1.0, now, &snapshot);
                    }
                    painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::from_gray(80)), egui::StrokeKind::Outside);
                    ui.add(egui::Slider::new(&mut pv, 160.0..=520.0).show_value(false).text("Größe"));
                    ui.add_space(8.0);
                    ui.add_enabled_ui(inp.kind.has_audio(), |ui| {
                        if ui.button("🔊 Ton-Einstellungen …").clicked() {
                            open_fx = true;
                        }
                    });
                    if ui.button("Virtuelle Kopie erzeugen").on_hover_text("Neue Quelle, die dasselbe Bild zeigt – mit eigener Lage, eigenen Ebenen und eigenen Einblendungen").clicked() {
                        virtual_copy = true;
                    }
                    ui.menu_button("Einstellungen übernehmen von …", |ui| {
                        ui.label(RichText::new("Bild, Ton und Verhalten übernehmen:").small());
                        for (oid, oname) in &others {
                            if ui.button(oname).clicked() {
                                copy_from = Some(*oid);
                                ui.close();
                            }
                        }
                    });
                });
                });
            });
        self.edit_tab = tab;
        self.edit_pv = pv;
        if let Some(p) = reload {
            self.load_image(id, p);
        }
        if restart {
            self.restart_feed(id);
        }
        if toggle_play {
            self.video_toggle(id);
        }
        if let Some(s) = seek {
            self.video_seek(id, s);
        }
        if let Some(t) = timer {
            self.timer(id, t);
        }
        if replay {
            self.start_replay(Some(id));
        }
        if let Some(m) = ptz_msg {
            self.say(m);
        }
        if let Some(d) = list_step {
            self.step_list(id, d);
        }
        if guest_enable {
            self.settings.guest_enabled = true;
            let _ = self.settings.save();
        }
        if open_designer {
            self.designing = Some(id);
            self.designer_state = Default::default();
        }
        if let Some(to) = move_to {
            if let Some(from) = self.inputs.iter().position(|i| i.id == id) {
                let it = self.inputs.remove(from);
                self.inputs.insert(to.min(self.inputs.len()), it);
            }
        }
        if open_fx {
            self.fx_window = Some(FxTarget::Input(id));
        }
        if virtual_copy {
            let name = self.name_of(Some(id));
            let n = Input::new(0, &format!("{name} (virtuell)"), SourceKind::Combo { layers: vec![sources::Layer { input: id, x: 0.0, y: 0.0, w: 1.0, h: 1.0 }] });
            self.add(n);
            self.say(format!("Virtuelle Kopie von „{name}“ angelegt."));
        }
        if let Some(src) = copy_from {
            if let Some(o) = self.get(Some(src)).cloned() {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.look = o.look.clone();
                    i.aspect = o.aspect;
                    i.category = o.category;
                    i.click_action = o.click_action;
                    i.go_slot = o.go_slot;
                    (i.auto_play, i.auto_pause, i.auto_restart) = (o.auto_play, o.auto_pause, o.auto_restart);
                    i.layers = o.layers.iter().filter(|l| l.input != id).cloned().collect();
                    i.volume = o.volume;
                    i.audio_auto = o.audio_auto;
                    i.set_fx_cfg(o.fx_cfg());
                }
                self.say(format!("Einstellungen von „{}“ übernommen.", o.name));
            }
        }
        if open_rules {
            self.open_settings(Page::Activators);
        }
        if let Some(p) = crate::files::file(&format!("lut{id}"), pick_lut, "Farbtabelle wählen", ("Farbtabellen", &["cube"])) {
            if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                i.look.lut = p.to_string_lossy().to_string();
            }
        }
        if enable_web {
            self.settings.web_enabled = true;
            let _ = self.settings.save();
        }
        if !open {
            self.editing = None;
        }
    }

    pub(super) fn ui_help(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        let mut edit = false;
        egui::Window::new("Tastenübersicht").open(&mut open).collapsible(false).show(ctx, |ui| {
            egui::Grid::new("keys").num_columns(2).spacing(vec2(16.0, 5.0)).striped(true).show(ui, |ui| {
                for sc in &self.settings.shortcuts {
                    ui.label(RichText::new(settings::key_label(&sc.key)).monospace().strong());
                    ui.label(sc.what());
                    ui.end_row();
                }
                ui.label(RichText::new("Strg + ,").monospace().strong());
                ui.label("Einstellungen öffnen");
                ui.end_row();
                ui.label(RichText::new("Klick").strong());
                ui.label("Quelle in die Vorschau");
                ui.end_row();
                ui.label(RichText::new("Doppelklick").strong());
                ui.label("Quelle senden");
                ui.end_row();
            });
            ui.add_space(6.0);
            if ui.button("Tasten ändern …").clicked() {
                edit = true;
            }
        });
        self.show_help = open;
        if edit {
            self.show_help = false;
            self.open_settings(Page::Tastenkuerzel);
        }
    }

    pub(super) fn ui_stream_window(&mut self, ctx: &egui::Context) {
        if !self.show_stream {
            return;
        }
        let mut open = true;
        let mut close = false;
        let mut start_all = false;
        let live = self.stream != StreamState::Off;
        let states = self.stream_states();
        let hw_text = crate::extras::hw_encoder_text();
        let advanced = self.settings.show_advanced;
        let mut open_fine = false;
        egui::Window::new("Livestream").open(&mut open).collapsible(false).resizable(false).default_width(560.0).show(ctx, |ui| {
            ui.set_width(560.0);
            // profiles
            ui.horizontal(|ui| {
                ui.label(RichText::new("Profil").strong());
                let names: Vec<String> = self.settings.stream_profiles.iter().map(|p| p.name.clone()).collect();
                let mut k = self.settings.stream_profile.min(names.len().saturating_sub(1));
                egui::ComboBox::from_id_salt("sprof").selected_text(names.get(k).cloned().unwrap_or_default()).width(200.0).show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut k, i, n);
                    }
                });
                if !live {
                    self.settings.stream_profile = k;
                }
                if ui.button("Neu").on_hover_text("Neues Profil als Kopie des jetzigen anlegen").clicked() {
                    let mut p = self.settings.profile();
                    p.name = format!("Profil {}", self.settings.stream_profiles.len() + 1);
                    self.settings.stream_profiles.push(p);
                    self.settings.stream_profile = self.settings.stream_profiles.len() - 1;
                }
                let can_delete = self.settings.stream_profiles.len() > 1 && !live;
                if ui.add_enabled(can_delete, egui::Button::new("Löschen")).on_hover_text("Dieses Profil entfernen").clicked() {
                    let k = self.settings.stream_profile;
                    self.settings.stream_profiles.remove(k);
                    self.settings.stream_profile = k.saturating_sub(1);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut self.settings.profile_mut().name).desired_width(200.0));
            });
            ui.add_space(6.0);
            // destination tabs 1-5
            ui.horizontal(|ui| {
                let prof = self.settings.profile();
                for t in 0..5 {
                    let d = &prof.dests[t];
                    let sel = self.stream_tab == t;
                    let dot = if d.enabled && !d.target().is_empty() { " ●" } else { "" };
                    let b = egui::Button::new(RichText::new(format!("{}{dot}", t + 1)).strong())
                        .min_size(vec2(52.0, 30.0))
                        .corner_radius(10)
                        .fill(if sel { ACCENT } else { Color32::from_gray(50) });
                    if ui.add(b).clicked() {
                        self.stream_tab = t;
                    }
                }
            });
            ui.add_space(4.0);
            let t = self.stream_tab.min(4);
            Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(540.0);
                let d = &mut self.settings.profile_mut().dests[t];
                ui.checkbox(&mut d.enabled, RichText::new(format!("Ziel {} senden", t + 1)).strong());
                egui::Grid::new(("sd", t)).num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                    ui.label("Ziel");
                    let sel = settings::STREAM_SERVICES.get(d.service).copied().unwrap_or("—");
                    egui::ComboBox::from_id_salt(("svc", t)).selected_text(sel).width(300.0).show_ui(ui, |ui| {
                        for (k, n) in settings::STREAM_SERVICES.iter().enumerate() {
                            ui.selectable_value(&mut d.service, k, *n);
                        }
                    });
                    ui.end_row();
                    ui.label("Server");
                    let hint = settings::STREAM_SERVERS.get(d.service).copied().filter(|h| !h.is_empty()).unwrap_or("rtmp://… oder srt://…");
                    ui.add(egui::TextEdit::singleline(&mut d.url).desired_width(360.0).hint_text(hint));
                    ui.end_row();
                    ui.label("Stream-Schlüssel");
                    ui.add(egui::TextEdit::singleline(&mut d.key).password(true).desired_width(360.0));
                    ui.end_row();
                    ui.label("Qualität");
                    ui.horizontal(|ui| {
                        if d.use_fine {
                            let f = &d.fine;
                            ui.label(format!(
                                "Eigene: {}×{} · {} kbit/s · {} · Ton {} kbit/s",
                                f.width,
                                f.height,
                                f.vkbps,
                                if f.codec == 1 { "H.265" } else { "H.264" },
                                f.akbps
                            ));
                        } else {
                            egui::ComboBox::from_id_salt(("sq", t)).selected_text(settings::STREAM_QUALITY.get(d.quality).copied().unwrap_or("—")).width(300.0).show_ui(ui, |ui| {
                                for (k, n) in settings::STREAM_QUALITY.iter().enumerate() {
                                    ui.selectable_value(&mut d.quality, k, *n);
                                }
                            });
                        }
                        if ui.button("⚙").on_hover_text("Feineinstellungen: Datenrate, Größe, Bildquelle, Format, Profil, Verzögerung …").clicked() {
                            open_fine = true;
                        }
                    });
                    ui.end_row();
                    ui.label("Grafikkarte");
                    ui.vertical(|ui| {
                        ui.checkbox(&mut d.hw, "Grafikkarten-Encoder verwenden");
                        if d.hw {
                            ui.label(RichText::new(&hw_text).small().color(Color32::from_gray(160)));
                        }
                    });
                    ui.end_row();
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Umsetzung").strong());
                let p = self.settings.profile_mut();
                egui::ComboBox::from_id_salt("sapp").selected_text(settings::STREAM_APPS[p.app.min(1)]).width(260.0).show_ui(ui, |ui| {
                    for (k, n) in settings::STREAM_APPS.iter().enumerate() {
                        ui.selectable_value(&mut p.app, k, *n);
                    }
                });
            });
            if self.settings.profile().app == 1 || advanced {
                let p = self.settings.profile_mut();
                ui.add_enabled(p.app == 1, egui::TextEdit::multiline(&mut p.custom).desired_rows(2).desired_width(540.0).font(egui::TextStyle::Monospace));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (txt, col) = if live { ("Alle stoppen", RED) } else { ("Alle starten", ACCENT) };
                if ui.add(pill_button(txt, col)).clicked() {
                    start_all = true;
                }
                if ui.add(pill_button(if self.stream_status { "Zustand ausblenden" } else { "Zustand zeigen" }, BTN)).clicked() {
                    self.stream_status = !self.stream_status;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(pill_button("Sichern und schließen", BTN)).clicked() {
                        close = true;
                    }
                });
            });
            if self.stream_status {
                ui.add_space(6.0);
                Frame::new().fill(Color32::from_rgb(24, 25, 30)).corner_radius(8).inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.set_width(540.0);
                    egui::Grid::new("sstat").num_columns(2).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                        for (name, st, ok) in &states {
                            ui.label(name);
                            let col = if *ok {
                                Color32::from_rgb(110, 210, 140)
                            } else if st.starts_with("Fehler") {
                                Color32::from_rgb(240, 140, 120)
                            } else {
                                Color32::from_gray(170)
                            };
                            ui.colored_label(col, st);
                            ui.end_row();
                        }
                    });
                });
            }
        });
        if start_all {
            self.toggle_stream();
            self.stream_status = true;
        }
        if open_fine {
            let t = self.stream_tab.min(4);
            let p = self.settings.profile();
            let mut d = p.dests[t].clone();
            if !d.use_fine {
                // start from the quality chosen so far
                let pl = crate::streamcfg::plan(&d, &p, self.fps(), self.settings.aspect(), None);
                d.fine.width = pl.width;
                d.fine.height = pl.height;
                d.fine.vkbps = pl.vkbps;
                d.fine.akbps = pl.akbps;
            }
            self.stream_fine = Some((t, d, p));
        }
        if !open || close {
            self.show_stream = false;
            if self.screenshot.is_none() {
                let _ = self.settings.save();
            }
        }
    }

    pub(super) fn ui_confirm(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let text = c.text.clone();
        let mut answer = None;
        egui::Modal::new(egui::Id::new("rueckfrage")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new("Bitte bestätigen").strong().size(16.0));
            ui.add_space(6.0);
            ui.label(text);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(pill_button("Ja", RED)).clicked() {
                    answer = Some(true);
                }
                if ui.add(pill_button("Nein", BTN)).clicked() {
                    answer = Some(false);
                }
            });
        });
        if let Some(yes) = answer {
            if let Some(c) = self.confirm.take() {
                if yes {
                    match c.act {
                        ConfirmAct::Quit => {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        ConfirmAct::Remove(id) => self.remove_input(id),
                    }
                }
            }
        }
    }

    /// The settings window: group tabs on top, pages below, own footer.
    pub(super) fn ui_settings(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.draft.take() else { return };
        if let Some(i) = self.capture_key {
            let key = ctx.input(|inp| {
                inp.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => Some(flow::key_name(*key, *physical_key, *modifiers)),
                    _ => None,
                })
            });
            if let Some(k) = key {
                if let Some(sc) = draft.shortcuts.get_mut(i) {
                    sc.key = k;
                }
                self.capture_key = None;
            }
        }
        let inputs: Vec<(u32, String)> = self.inputs.iter().map(|i| (i.id, i.name.clone())).collect();
        let script_running = (!self.scripts_running.is_empty()).then(|| self.scripts_running.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", "));
        let mut audio_outs: Vec<String> = self.audio.outputs.lock().unwrap().clone();
        audio_outs.extend(crate::asio::names(false));
        let monitor_status: String = self.audio.monitor_status.lock().unwrap().clone();
        let ip = web::local_ip();
        let out_states = self.out_states();
        let net_extra = self.net_extra_states();
        let web_error = self.web.as_ref().map(|w| w.error.lock().unwrap().clone()).unwrap_or_default();
        let mut req = PageRequests::default();
        let mut result: Option<bool> = None;
        let (mut import, mut export, mut reset) = (false, false, false);
        let mut page = self.page;
        let capturing = self.capture_key;
        let midi_ports = self.midi_ports.clone();
        let midi_status = self.midi_status.clone();
        let midi_learning = self.midi_learn;
        let fs_tab = &mut self.fs_tab;
        let script_sel = &mut self.script_sel;
        let rec_tab = &mut self.rec_tab;
        let out_tab = &mut self.out_tab;
        let ndi_avail = crate::netvideo::available(crate::netvideo::Proto::Ndi).err().unwrap_or_default();
        let omt_avail = crate::netvideo::available(crate::netvideo::Proto::Omt).err().unwrap_or_default();
        let guest_error = self.guest_server.as_ref().map(|g| g.error.lock().unwrap().clone()).unwrap_or_default();
        let guests_live: [bool; 4] = std::array::from_fn(|k| self.guest_shared.slots[k].connected());
        let mv_tab = &mut self.mv_tab;
        let hw_text = crate::extras::hw_encoder_text();
        egui::Modal::new(egui::Id::new("einstellungen"))
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(30, 31, 36))
                    .corner_radius(14)
                    .inner_margin(Margin::same(18))
                    .stroke(Stroke::new(1.0_f32, Color32::from_gray(70))),
            )
            .show(ctx, |ui| {
                ui.set_width(840.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Einstellungen").size(22.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(pill_button("✖", BTN)).on_hover_text("Schließen ohne zu übernehmen").clicked() {
                            result = Some(false);
                        }
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    for (g, name) in settings::GROUPS.iter().enumerate() {
                        let on = page.group() == g;
                        let b = egui::Button::new(
                            RichText::new(*name).size(15.0).strong().color(if on { Color32::WHITE } else { Color32::from_gray(170) }),
                        )
                        .fill(if on { ACCENT } else { Color32::from_gray(45) })
                        .corner_radius(16)
                        .min_size(vec2(120.0, 32.0));
                        if ui.add(b).clicked() && !on {
                            page = Page::ALL.iter().copied().find(|p| p.group() == g).unwrap_or(page);
                        }
                    }
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let group = page.group();
                    for p in Page::ALL.iter().copied().filter(|p| p.group() == group) {
                        if ui.selectable_label(page == p, RichText::new(p.label()).size(14.0)).clicked() {
                            page = p;
                        }
                    }
                });
                ui.separator();
                let advanced_now = draft.show_advanced;
                egui::ScrollArea::vertical()
                    .id_salt("set_scroll")
                    .max_height(410.0)
                    .min_scrolled_height(410.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_height(410.0);
                        ui.add_space(4.0);
                        settings::page_ui(
                            ui,
                            page,
                            &mut draft,
                            advanced_now,
                            PageInfo {
                                inputs: &inputs,
                                capturing,
                                script_running: script_running.clone(),
                                fs_tab: &mut *fs_tab,
                                script_sel: &mut *script_sel,
                                audio_outs: &audio_outs,
                                monitor_status: &monitor_status,
                                ip: &ip,
                                web_error: &web_error,
                                out_states: &out_states,
                                net_extra: &net_extra,
                                midi_ports: &midi_ports,
                                midi_status: &midi_status,
                                midi_learning,
                                rec_tab: &mut *rec_tab,
                                out_tab: &mut *out_tab,
                                net_avail: [&ndi_avail, &omt_avail],
                                guest_error: &guest_error,
                                guests_live,
                                mv_tab: &mut *mv_tab,
                                hw_encoder: &hw_text,
                            },
                            &mut req,
                        );
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .button("Standardwerte")
                        .on_hover_text("Alle Einstellungen zurücksetzen (erst mit „Übernehmen“ gültig)")
                        .clicked()
                    {
                        reset = true;
                    }
                    if ui.button("Aus Datei laden …").clicked() {
                        import = true;
                    }
                    if ui.button("In Datei sichern …").clicked() {
                        export = true;
                    }
                    ui.add_space(8.0);
                    ui.checkbox(&mut draft.show_advanced, "Mehr Optionen (für Fachleute)")
                        .on_hover_text("Zeigt zusätzliche Feineinstellungen, z. B. Encoder-Tempo, Schlüsselbild-Abstand, Netzwerk-Namen, Videowerkzeug");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(pill_button("Übernehmen", ACCENT)).clicked() {
                            result = Some(true);
                        }
                        if ui.add(pill_button("Verwerfen", BTN)).clicked() {
                            result = Some(false);
                        }
                    });
                });
            });
        self.page = page;
        if let Some(i) = req.capture_key {
            self.capture_key = Some(i);
        }
        if let Some(i) = req.midi_learn {
            self.midi_learn = Some(i);
            if self.midi.is_none() {
                self.say(if draft.midi_device.is_empty() { "Erst oben ein MIDI-Gerät wählen".to_string() } else { "MIDI-Gerät wird verbunden … dann die Taste drücken".to_string() });
            }
        }
        if let Some(i) = req.run_script {
            if let Some(sc) = draft.scripts.get(i).cloned() {
                self.start_script(&sc.name, &sc.text);
            }
        }
        if req.stop_script {
            self.scripts_running.clear();
        }
        if req.install_ndi {
            self.start_ndi_install();
        }
        {
            let hit = req.pick_rec_folder;
            if let Some(dir) = crate::files::folder("rec_folder", hit, "Speicherort wählen") {
                draft.rec_folder = dir.to_string_lossy().to_string();
            }
        }
        if reset {
            draft = Settings::default();
        }
        {
            let hit = import;
            if let Some(p) = crate::files::file("set_import", hit, "", ("Einstellungen", &["json"])) {
                match std::fs::read_to_string(&p)
                    .map_err(|e| e.to_string())
                    .and_then(|s| serde_json::from_str::<Settings>(&s).map_err(|e| e.to_string()))
                {
                    Ok(s) => draft = s,
                    Err(e) => self.say(format!("Laden fehlgeschlagen: {e}")),
                }
            }
        }
        {
            let hit = export;
            if let Some(p) = crate::files::save("set_export", hit, "", ("Einstellungen", &["json"]), "TakeDeck-Einstellungen.json")
            {
                let r = serde_json::to_string_pretty(&draft)
                    .map_err(|e| e.to_string())
                    .and_then(|s| std::fs::write(&p, s).map_err(|e| e.to_string()));
                self.say(match r {
                    Ok(_) => format!("Einstellungen gesichert: {}", p.display()),
                    Err(e) => format!("Sichern fehlgeschlagen: {e}"),
                });
            }
        }
        match result {
            Some(true) => {
                self.settings = draft;
                setup_style(ctx, self.settings.style);
                let msg = if self.screenshot.is_some() {
                    "Einstellungen übernommen".to_string()
                } else {
                    match self.settings.save() {
                        Ok(_) => "Einstellungen übernommen".to_string(),
                        Err(e) => format!("Einstellungen übernommen, aber nicht gespeichert: {e}"),
                    }
                };
                self.say(msg);
                self.capture_key = None;
                self.midi_learn = None;
            }
            Some(false) => {
                self.capture_key = None;
                self.midi_learn = None;
            }
            None => self.draft = Some(draft),
        }
    }

    pub(super) fn ui_fullscreen_outputs(&mut self, ctx: &egui::Context) {
        let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1920.0, 1080.0));
        for t in 0..2 {
            if !self.fullscreen_on[t] {
                continue;
            }
            let cfg = self.settings.fullscreen[t].clone();
            let mut b = egui::ViewportBuilder::default().with_title(format!("TakeDeck – Ausgabe-Fenster {}", ["A", "B"][t]));
            if cfg.custom_pos {
                b = b
                    .with_position([cfg.pos[0] as f32, cfg.pos[1] as f32])
                    .with_inner_size([cfg.pos[2] as f32, cfg.pos[3] as f32])
                    .with_decorations(false);
            } else if cfg.display == 0 {
                b = b.with_inner_size([960.0, 540.0]);
            } else {
                b = b
                    .with_position([monitor.x * (cfg.display - 1) as f32 + 40.0, 40.0])
                    .with_inner_size([960.0, 540.0])
                    .with_fullscreen(true);
            }
            if cfg.on_top {
                b = b.with_window_level(egui::WindowLevel::AlwaysOnTop);
            }
            let mut close = false;
            let this = &*self;
            ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(("ausgabe", t)), b, |ctx, _class| {
                egui::CentralPanel::default().frame(Frame::new().fill(Color32::BLACK)).show(ctx, |ui| {
                    let r = fit(ui.max_rect(), this.settings.aspect());
                    this.draw_output_view(ui.painter(), ui.max_rect(), r, cfg.source, cfg.input, cfg.overlays);
                    if cfg.hide_mouse && ui.rect_contains_pointer(ui.max_rect()) {
                        ctx.set_cursor_icon(egui::CursorIcon::None);
                    }
                });
                if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
                    close = true;
                }
            });
            if close {
                self.fullscreen_on[t] = false;
            }
        }
    }
}

/// Arrows (hold to move), zoom, home and stored positions of a PTZ camera.
fn ptz_ui(ui: &mut egui::Ui, addr: &str, msg: &mut Option<String>) {
    let mut res: Vec<Result<(), String>> = Vec::new();
    let id = ui.id().with(("ptz", addr));
    let moving: Option<(i8, i8, i8)> = ui.ctx().data(|d| d.get_temp(id));
    let mut now_moving: Option<(i8, i8, i8)> = None;
    let mut hold = |ui: &mut egui::Ui, label: &str, m: (i8, i8, i8)| {
        let r = ui.add(egui::Button::new(label).min_size(vec2(34.0, 26.0)).sense(Sense::click_and_drag()));
        if r.is_pointer_button_down_on() {
            now_moving = Some(m);
        }
    };
    egui::Grid::new(("ptzgrid", addr)).spacing(vec2(3.0, 3.0)).show(ui, |ui| {
        ui.label("");
        hold(ui, "▲", (0, 1, 0));
        ui.label("");
        ui.label("");
        hold(ui, "Zoom +", (0, 0, 1));
        ui.end_row();
        hold(ui, "◀", (-1, 0, 0));
        if ui.add(egui::Button::new("⌂").min_size(vec2(34.0, 26.0))).on_hover_text("Grundstellung").clicked() {
            res.push(crate::ptz::home(addr));
        }
        hold(ui, "▶", (1, 0, 0));
        ui.label("");
        hold(ui, "Zoom −", (0, 0, -1));
        ui.end_row();
        ui.label("");
        hold(ui, "▼", (0, -1, 0));
        ui.end_row();
    });
    if now_moving != moving {
        // start the new move or stop the old one
        if let Some((p, t, z)) = now_moving {
            if z != 0 {
                res.push(crate::ptz::zoom(addr, z));
            } else {
                res.push(crate::ptz::drive(addr, p, t, 8));
            }
        } else if let Some((_, _, z)) = moving {
            if z != 0 {
                res.push(crate::ptz::zoom(addr, 0));
            } else {
                res.push(crate::ptz::drive(addr, 0, 0, 8));
            }
        }
        ui.ctx().data_mut(|d| d.insert_temp(id, now_moving));
    }
    ui.horizontal(|ui| {
        ui.label("Positionen:");
        for n in 0..6u8 {
            let r = ui.small_button(format!("{}", n + 1)).on_hover_text("Klick: anfahren · Umschalt+Klick: aktuelle Lage speichern");
            if r.clicked() {
                if ui.input(|i| i.modifiers.shift) {
                    res.push(crate::ptz::store(addr, n));
                    *msg = Some(format!("Kamera-Position {} gespeichert", n + 1));
                } else {
                    res.push(crate::ptz::recall(addr, n));
                }
            }
        }
    });
    if let Some(Err(e)) = res.into_iter().find(|r| r.is_err()) {
        *msg = Some(e);
    }
}
