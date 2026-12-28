//! The main panels: menu bar, preview, transitions, broadcast, source tiles,
//! sound mixer and the bottom bar.

use super::*;
use egui::{Align2, StrokeKind};

impl MixerApp {
    pub(super) fn ui_menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new("TakeDeck").strong().color(Color32::from_rgb(120, 180, 255)));
            ui.separator();
            ui.menu_button("Datei", |ui| {
                if ui.button("Neues Projekt").clicked() {
                    self.default_inputs();
                    ui.close();
                }
                if ui.button("Projekt öffnen …").clicked() {
                    ui.close();
                    self.open_project(true);
                }
                if ui.button("Projekt speichern …").clicked() {
                    ui.close();
                    self.save_project(true);
                }
                ui.separator();
                if ui.button("Beenden").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Quellen", |ui| {
                if let Some(c) = source_menu(ui) {
                    self.make_choice(c);
                    ui.close();
                }
            });
            ui.menu_button("Sendung", |ui| {
                if ui.button("Senden (Übergang)").clicked() {
                    self.start_transition(self.settings.sendnow_slot);
                    ui.close();
                }
                if ui.button("Schnitt").clicked() {
                    self.cut();
                    ui.close();
                }
                if ui.button("Schwarzblende an/aus").clicked() {
                    self.ftb_on = !self.ftb_on;
                    ui.close();
                }
                if ui.button("Alle Einblendungen aus").clicked() {
                    self.run_short(ShortAction::OverlaysOff);
                    ui.close();
                }
                ui.separator();
                if ui.button("Aufnahme an/aus").clicked() {
                    self.toggle_record();
                    ui.close();
                }
                let wav = if self.wav_rec.is_some() { "Tonaufnahme (WAV) beenden" } else { "Nur Ton aufnehmen (WAV)" };
                if ui.button(wav).clicked() {
                    self.toggle_wav();
                    ui.close();
                }
                if ui.button("Livestream an/aus").clicked() {
                    self.toggle_stream();
                    ui.close();
                }
                if ui.button("Mehrfach-Aufnahme an/aus").clicked() {
                    self.toggle_single();
                    ui.close();
                }
                if ui.button("Ablaufliste an/aus").clicked() {
                    self.toggle_playlist();
                    ui.close();
                }
                if ui.button("Momentaufnahme").clicked() {
                    self.want_snapshot = true;
                    ui.close();
                }
                ui.separator();
                let mut on = self.settings.vcam_on;
                let state = self.vcam.as_ref().map(|v| v.1.state.lock().unwrap().clone());
                let r = ui.checkbox(&mut on, "Virtuelle Kamera").on_hover_text(match &state {
                    Some(Ok(t)) => format!("Virtuelle Kamera {t}"),
                    Some(Err(e)) => e.clone(),
                    None => "Die Sendung als Kamera in Zoom, Teams und anderen Programmen".into(),
                });
                if r.clicked() {
                    self.toggle_vcam();
                    ui.close();
                }
                if let Some(Err(e)) = &state {
                    ui.colored_label(Color32::from_rgb(240, 130, 130), e);
                }
                if on {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("vcamsrc").selected_text(["Sendung", "Vorschau", "Multiansicht 1", "Multiansicht 2"][self.settings.vcam_source.min(3)]).show_ui(ui, |ui| {
                            for (k, n) in ["Sendung", "Vorschau", "Multiansicht 1", "Multiansicht 2"].iter().enumerate() {
                                ui.selectable_value(&mut self.settings.vcam_source, k, *n);
                            }
                        });
                        ui.checkbox(&mut self.settings.vcam_hd, "Full HD");
                    });
                }
            });
            ui.menu_button("Ansicht", |ui| {
                if ui.checkbox(&mut self.show_mixes, "Zusätzliche Bildmischungen").clicked() {
                    ui.close();
                }
                for t in 0..2 {
                    let mut on = self.fullscreen_on[t];
                    if ui.checkbox(&mut on, format!("Ausgabe-Fenster {}", ["A", "B"][t])).clicked() {
                        self.toggle_fullscreen(t);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Extras", |ui| {
                if ui.button("Einstellungen …").clicked() {
                    self.open_settings(self.page);
                    ui.close();
                }
                ui.separator();
                for p in [Page::Tastenkuerzel, Page::Skripte, Page::Activators, Page::Recorder] {
                    if ui.button(format!("{} …", p.label())).clicked() {
                        self.open_settings(p);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Livestream-Ziele …").clicked() {
                    self.show_stream = true;
                    ui.close();
                }
                if ui.button("Mehrfach-Aufnahme …").clicked() {
                    self.show_single = true;
                    ui.close();
                }
                if ui.button("Ablaufliste …").clicked() {
                    self.show_playlist = true;
                    ui.close();
                }
                ui.separator();
                if ui.button("Ton-Busse …").clicked() {
                    self.tools.show_buses = true;
                    ui.close();
                }
                if ui.button("Kurzbefehle …").clicked() {
                    self.tools.show_shortcuts = true;
                    ui.close();
                }
                if ui.button("Messgeräte …").on_hover_text("Helligkeit, Farben und Lautheit der Sendung messen").clicked() {
                    self.scopes.show = true;
                    ui.close();
                }
                if ui.button("Wiederholungen …").on_hover_text("Szenen der laufenden Sendung merken, aus mehreren Kameras zeigen und speichern").clicked() {
                    self.replays.show = true;
                    ui.close();
                }
                if ui.button("Statistik …").clicked() {
                    self.tools.show_stats = true;
                    ui.close();
                }
                if ui.button("Datenquellen …").clicked() {
                    self.data.show = true;
                    ui.close();
                }
                if ui.button("Titel-Designer …").on_hover_text("Bearbeitet den eigenen Titel in der Vorschau – sonst wird ein neuer angelegt").clicked() {
                    let own = self.preview.filter(|id| self.inputs.iter().any(|i| i.id == *id && matches!(i.kind, SourceKind::Design { .. })));
                    match own.or_else(|| self.inputs.iter().find(|i| matches!(i.kind, SourceKind::Design { .. })).map(|i| i.id)) {
                        Some(id) => {
                            self.designing = Some(id);
                            self.designer_state = Default::default();
                        }
                        None => self.make_choice(Choice::Design),
                    }
                    ui.close();
                }
                if ui.button("Einblendungs-Kanäle …").clicked() {
                    self.open_overlay_cfg(0);
                    ui.close();
                }
                if ui.button("Zuschauer-Kommentare …").clicked() {
                    self.social.show = true;
                    ui.close();
                }
                if ui.button("Medien umwandeln …").clicked() {
                    self.conv.show_convert = true;
                    ui.close();
                }
                if ui.button("Video-Werkzeuge …").clicked() {
                    self.conv.show_tools = true;
                    ui.close();
                }
                if ui.button("Diagnose …").clicked() {
                    self.tools.show_diag = true;
                    ui.close();
                }
                if ui.button("Fernsteuerung im Browser öffnen").clicked() {
                    self.open_web_remote();
                    ui.close();
                }
            });
            ui.menu_button("Hilfe", |ui| {
                if ui.button("Tastenübersicht").clicked() {
                    self.show_help = true;
                    ui.close();
                }
                if ui.button("Nach Updates suchen …").clicked() {
                    self.open_update();
                    ui.close();
                }
                if ui.button("Fehler melden …").clicked() {
                    self.open_report();
                    ui.close();
                }
                if ui.button("Info").clicked() {
                    self.open_settings(Page::Ueber);
                    ui.close();
                }
            });
            if let Some(r) = self.scripts_running.first() {
                ui.separator();
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new(if self.scripts_running.len() == 1 { format!("Ablauf „{}“ läuft", r.name) } else { format!("{} Abläufe laufen", self.scripts_running.len()) }).color(ORANGE));
                if ui.small_button("Stopp").clicked() {
                    self.scripts_running.clear();
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(chrono::Local::now().format("%H:%M:%S").to_string())
                        .monospace()
                        .color(Color32::from_gray(190)),
                );
                self.ui_update_button(ui);
            });
        });
    }

    /// Small controls for the source under a monitor (video, countdown, replay).
    /// Returns true if something was shown.
    fn source_controls(&mut self, ui: &mut egui::Ui, id: u32) -> bool {
        let Some(inp) = self.get(Some(id)) else { return false };
        match &inp.kind {
            SourceKind::Video { .. } => {
                let (paused, pos, dur) = (inp.paused, inp.position(self.now), inp.duration.unwrap_or(0.0));
                let b = if paused { "▶" } else { "⏸" };
                if ui.add(pill_button(b, BTN)).on_hover_text(if paused { "Abspielen" } else { "Anhalten" }).clicked() {
                    self.video_toggle(id);
                }
                if ui.add(pill_button("⏮", BTN)).on_hover_text("Von vorn").clicked() {
                    self.video_seek(id, 0.0);
                }
                if dur > 0.0 {
                    let mut p = pos as f32;
                    ui.spacing_mut().slider_width = 110.0;
                    let r = ui.add(egui::Slider::new(&mut p, 0.0..=dur as f32).show_value(false)).on_hover_text("Ziehen zum Spulen");
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        self.video_seek(id, p as f64);
                    }
                    ui.label(RichText::new(format!("{} / {}", mmss(pos), mmss(dur))).monospace().small());
                } else {
                    ui.label(RichText::new(mmss(pos)).monospace().small());
                }
                true
            }
            SourceKind::Countdown { .. } => {
                let running = inp.timer_since.is_some();
                if ui.add(pill_button(if running { "⏸ Stopp" } else { "▶ Start" }, BTN)).clicked() {
                    self.timer(id, if running { 1 } else { 0 });
                }
                if ui.add(pill_button("⏮", BTN)).on_hover_text("Zurück auf Anfang").clicked() {
                    self.timer(id, 2);
                }
                true
            }
            SourceKind::Replay { .. } => {
                let busy = self.replays.running();
                if ui.add_enabled(!busy, pill_button("⟲ Wiederholung zeigen", RED)).clicked() {
                    self.start_replay(Some(id));
                }
                if busy {
                    ui.add(egui::Spinner::new());
                }
                if ui.add(pill_button("Szenen …", BTN)).on_hover_text("Szenen markieren, Blickwinkel und Tempo wählen").clicked() {
                    self.replays.show = true;
                }
                true
            }
            _ => false,
        }
    }

    fn header(ui: &mut egui::Ui, r: Rect, title: &str, sub: &str, col: Color32) {
        let p = ui.painter();
        p.rect_filled(r, 12.0, panel());
        p.circle_filled(pos2(r.left() + 14.0, r.center().y), 5.0, col);
        p.text(pos2(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, title, FontId::proportional(14.0), Color32::WHITE);
        p.text(pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, sub, FontId::proportional(13.0), Color32::from_gray(180));
    }

    pub(super) fn ui_preview(&mut self, ui: &mut egui::Ui, view: Rect) {
        let col = self.settings.preview_col();
        let full = ui.max_rect();
        let hr = Rect::from_min_size(full.min, vec2(full.width(), 24.0));
        Self::header(ui, hr, "Vorschau", &self.name_of(self.preview), col);
        let p = ui.painter().with_clip_rect(view);
        self.draw_preview_pic(&p, view);
        self.preview_rect = view;
        if self.preview.is_none() {
            p.text(view.center(), Align2::CENTER_CENTER, "Keine Quelle in der Vorschau", FontId::proportional(16.0), Color32::GRAY);
        }
        ui.painter().rect_stroke(view, 6.0, Stroke::new(3.0_f32, col), StrokeKind::Outside);

        let fr = Rect::from_min_max(pos2(full.left(), view.bottom() + 10.0), pos2(full.right(), full.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(fr), |ui| {
            ui.horizontal(|ui| {
                let slot = self.settings.sendnow_slot;
                if ui
                    .add(big_button("Senden ▶", col))
                    .on_hover_text(format!("Vorschau mit Übergang {} auf Sendung bringen", slot + 1))
                    .clicked()
                {
                    self.start_transition(slot);
                }
                if ui.add(big_button("Schnitt", BTN)).on_hover_text("Harter Schnitt").clicked() {
                    self.cut();
                }
                if let Some(id) = self.preview {
                    if ui.add(big_button("Bearbeiten", BTN)).clicked() {
                        self.editing = Some(id);
                    }
                    self.source_controls(ui, id);
                }
            });
        });
    }

    pub(super) fn ui_program(&mut self, ui: &mut egui::Ui, view: Rect) {
        let col = self.settings.output_col();
        let full = ui.max_rect();
        let hr = Rect::from_min_size(full.min, vec2(full.width(), 24.0));
        let mut sub = self.name_of(self.program);
        if self.recording.is_some() || matches!(self.stream, StreamState::Live(_)) {
            sub = format!("LIVE  •  {sub}");
        }
        const VIEWS: [&str; 5] = ["Sendung", "wie Ausgabe-Fenster A", "wie Ausgabe-Fenster B", "Multiansicht 1", "Multiansicht 2"];
        if self.program_view > 0 {
            sub = format!("zeigt: {}  •  {sub}", VIEWS[self.program_view.min(4)]);
        }
        Self::header(ui, hr, "Sendung", &sub, col);
        match self.program_view {
            0 => self.draw_program(ui.painter(), view, 0xFFFF),
            v @ (1 | 2) => {
                let c = self.settings.fullscreen[v - 1].clone();
                ui.painter().rect_filled(view, 0.0, Color32::BLACK);
                self.draw_output_view(&ui.painter().with_clip_rect(view), view, view, c.source, c.input, c.overlays);
            }
            v => self.draw_multiview_n(&ui.painter().with_clip_rect(view), view, v - 3),
        }
        let gear = Rect::from_min_size(pos2(hr.left() + 92.0, hr.top() + 1.0), vec2(30.0, 22.0));
        ui.scope_builder(UiBuilder::new().max_rect(gear), |ui| {
            ui.menu_button(RichText::new("⚙").size(15.0), |ui| {
                if ui.add_enabled(self.program.is_some(), egui::Button::new("Quellen-Einstellungen …")).on_hover_text("Einstellungen der Quelle, die gerade gesendet wird").clicked() {
                    self.editing = self.program;
                    ui.close();
                }
                if ui.add_enabled(self.program.is_some(), egui::Button::new("Ton dieser Quelle …")).clicked() {
                    if let Some(id) = self.program {
                        self.fx_window = Some(FxTarget::Input(id));
                    }
                    ui.close();
                }
                ui.separator();
                ui.label(RichText::new("Dieses Bild zeigt:").small().color(Color32::from_gray(160)));
                for (k, t) in VIEWS.iter().enumerate() {
                    if ui.radio_value(&mut self.program_view, k, *t).clicked() {
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Einstellungen zum Sendebild");
        });
        ui.painter().rect_stroke(view, 6.0, Stroke::new(3.0_f32, col), StrokeKind::Outside);
        self.program_rect = view;

        let fr = Rect::from_min_max(pos2(full.left(), view.bottom() + 10.0), pos2(full.right(), full.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(fr), |ui| {
            ui.horizontal(|ui| {
                let busy = self.saving.is_some() || self.snapshot_wait.is_some();
                let snap = ui.add_enabled(!busy, big_button("Momentaufnahme", BTN));
                if snap.on_hover_text("Speichert das Sendebild als PNG (Ort: Einstellungen → Aufnahme)").clicked() {
                    self.want_snapshot = true;
                }
                if let Some(id) = self.program {
                    self.source_controls(ui, id);
                }
                if busy {
                    ui.add(egui::Spinner::new());
                    ui.label("Speichere Bild …");
                } else if let Some((msg, at)) = &self.toast {
                    if self.now - at < 6.0 {
                        ui.add(egui::Label::new(RichText::new(msg).color(Color32::from_gray(210)).small()).truncate());
                    }
                }
            });
        });
    }

    pub(super) fn ui_transitions(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let busy = self.auto.is_some();
        ui.spacing_mut().item_spacing = vec2(4.0, 5.0);
        let w = full.width();
        let hr = Rect::from_min_size(full.min, vec2(w, 24.0));
        Self::header(ui, hr, "Übergang", "", ORANGE);
        ui.add_space(28.0);
        if ui
            .add_enabled(!busy, egui::Button::new(RichText::new("Schnitt").strong()).corner_radius(14).min_size(vec2(w, 30.0)))
            .clicked()
        {
            self.cut();
        }
        for i in 0..4 {
            let s = self.slots[i];
            let active = self.auto.as_ref().map_or(false, |a| a.kind == s.kind);
            let label = format!("{}  ·  {}", i + 1, s.kind.name());
            let btn = egui::Button::new(RichText::new(label).strong())
                .corner_radius(14)
                .min_size(vec2(w, 28.0))
                .fill(if active { ORANGE } else { Color32::from_gray(62) });
            if ui.add_enabled(!busy, btn).clicked() {
                self.start_transition(i);
            }
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt(("slot", i))
                    .selected_text(self.slots[i].kind.name())
                    .width(w - 74.0)
                    .show_ui(ui, |ui| {
                        for k in TransKind::ALL {
                            ui.selectable_value(&mut self.slots[i].kind, k, k.name());
                        }
                    });
                if self.slots[i].kind == TransKind::Stinger {
                    let mut k = self.slots[i].stinger.min(7) as usize;
                    egui::ComboBox::from_id_salt(("stg", i)).selected_text(format!("Nr. {}", k + 1)).width(62.0).show_ui(ui, |ui| {
                        for n in 0..8 {
                            ui.selectable_value(&mut k, n, format!("Stinger {}", n + 1));
                        }
                    });
                    self.slots[i].stinger = k as u8;
                } else {
                    ui.add(egui::DragValue::new(&mut self.slots[i].ms).range(50..=5000).speed(10).suffix(" ms"));
                }
            });
        }
        ui.add_space(4.0);

        // hand lever
        let rest = ui.available_height() - 40.0;
        let th = rest.clamp(60.0, 180.0);
        let lw = (w * 0.42).max(56.0);
        let (row, _) = ui.allocate_exact_size(vec2(w, th), Sense::hover());
        let tr = Rect::from_min_size(row.min, vec2(lw, th));
        let resp = ui.interact(tr, ui.id().with("lever"), Sense::click_and_drag());
        // overlay keys 1-8 beside the lever: preview source on / channel off; right click = settings
        let gx = tr.right() + 6.0;
        let bw = ((row.right() - gx - 4.0) / 2.0).max(20.0);
        let bh = ((th - 3.0 * 4.0) / 4.0).clamp(16.0, 34.0);
        for n in 0..8 {
            let r = Rect::from_min_size(pos2(gx + (n % 2) as f32 * (bw + 4.0), row.top() + (n / 2) as f32 * (bh + 4.0)), vec2(bw, bh));
            let on = self.overlays[n].id.is_some();
            let leaving = self.overlays[n].leaving.is_some();
            let tip = match self.overlays[n].id {
                Some(id) => format!("Einblendung {}: „{}“ – Klick nimmt sie heraus.\nRechtsklick: Einstellungen dieses Kanals", n + 1, self.name_of(Some(id))),
                None => format!("Einblendung {}: Vorschau-Quelle „{}“ einblenden.\nRechtsklick: Einstellungen dieses Kanals", n + 1, self.name_of(self.preview)),
            };
            let fill = if on { Color32::from_rgb(196, 70, 40) } else if leaving { Color32::from_rgb(110, 60, 45) } else { Color32::from_gray(55) };
            let b = egui::Button::new(RichText::new(format!("E{}", n + 1)).strong().color(Color32::WHITE)).fill(fill).corner_radius(8);
            let rb = ui.put(r, b).on_hover_text(tip);
            if rb.clicked() {
                if on {
                    self.set_overlay(n, None);
                } else if let Some(id) = self.preview {
                    self.set_overlay(n, Some(id));
                } else {
                    self.say("Erst eine Quelle in die Vorschau holen.");
                }
            }
            if rb.secondary_clicked() {
                self.open_overlay_cfg(n);
            }
        }
        let p = ui.painter();
        p.rect_filled(tr, 10.0, Color32::from_gray(30));
        let track = Rect::from_center_size(tr.center() + vec2(0.0, 6.0), vec2(10.0, tr.height() - 32.0));
        p.rect_filled(track, 4.0, Color32::from_gray(15));
        let shown = if let Some(a) = &self.auto { ease(((self.now - a.start) / a.dur) as f32) } else { self.tbar };
        let fill = Rect::from_min_max(pos2(track.left(), track.bottom() - track.height() * shown), track.max);
        p.rect_filled(fill, 4.0, ORANGE.gamma_multiply(0.7));
        let hy = track.bottom() - track.height() * shown;
        p.circle_filled(pos2(track.center().x, hy), 11.0, Color32::from_gray(if resp.dragged() { 235 } else { 195 }));
        p.text(pos2(tr.left() + 8.0, tr.top() + 6.0), Align2::LEFT_TOP, "Hebel", FontId::proportional(11.0), Color32::from_gray(150));
        if !busy && (resp.dragged() || resp.clicked()) {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.tbar = ((track.bottom() - pos.y) / track.height()).clamp(0.0, 1.0);
            }
        }
        if !busy && (resp.drag_stopped() || resp.clicked()) && self.tbar >= 0.97 {
            let (from, to) = (self.program, self.preview);
            self.complete_switch(from, to);
            self.tbar = 0.0;
        }
        resp.on_hover_text("Nach oben ziehen: von Hand von der Sendung zur Vorschau überblenden");

        let ftb = egui::Button::new(RichText::new("Schwarzblende").strong())
            .corner_radius(14)
            .min_size(vec2(w, 30.0))
            .fill(if self.ftb_on { RED } else { Color32::from_gray(62) });
        if ui.add(ftb).on_hover_text("Sendebild nach Schwarz ausblenden / wieder einblenden").clicked() {
            self.ftb_on = !self.ftb_on;
        }
    }

    fn card_width(&self) -> f32 {
        settings::INPUT_SIZES.get(self.settings.input_size).map_or(178.0, |s| s.1)
    }

    fn input_card(&self, ui: &mut egui::Ui, idx: usize, inp: &Input, actions: &mut Vec<Action>) {
        let w = self.card_width();
        let id = inp.id;
        let s = &self.settings;
        let is_prog = s.tally_borders && self.program == Some(id);
        let is_prev = s.tally_borders && s.tally_preview && self.preview == Some(id);
        let state = if is_prog { Some(s.output_col()) } else if is_prev { Some(s.preview_col()) } else { None };
        let cat = sources::CATEGORY_COLOURS.get(inp.category as usize).filter(|_| inp.category > 0).map(|c| sources::rgb(c.1));
        Frame::new()
            .fill(cat.map_or(card(), |c| card().lerp_to_gamma(c, 0.18)))
            .stroke(Stroke::new(2.0_f32, state.or(cat).unwrap_or(Color32::from_gray(60))))
            .corner_radius(10)
            .inner_margin(Margin::same(5))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing = vec2(3.0, 4.0);
                    // picture first, name below
                    let th = (w / s.aspect()).min(w * 0.75);
                    let (tr, resp) = ui.allocate_exact_size(vec2(w, th), Sense::click());
                    let p = ui.painter().with_clip_rect(tr);
                    p.rect_filled(tr, 6.0, Color32::BLACK);
                    let pic = fit(tr, s.aspect());
                    if inp.see_through() {
                        checker(&p, pic);
                    }
                    let t = if s.live_thumbnails { self.now } else { 0.0 };
                    draw_input(&p.with_clip_rect(pic), pic, inp, 1.0, t, &self.inputs);
                    let badge = Rect::from_min_size(tr.min + vec2(5.0, 5.0), vec2(22.0, 18.0));
                    p.rect_filled(badge, 9.0, state.unwrap_or(Color32::from_black_alpha(170)));
                    p.text(badge.center(), Align2::CENTER_CENTER, format!("{}", idx + 1), FontId::proportional(12.0), Color32::WHITE);
                    if resp.hovered() {
                        p.rect_stroke(tr, 6.0, Stroke::new(1.0_f32, Color32::from_white_alpha(120)), StrokeKind::Inside);
                    }
                    if resp.double_clicked() && s.doubleclick_sendnow {
                        actions.push(Action::Send(id));
                    } else if resp.clicked() {
                        actions.push(Action::Click(id));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("In die Vorschau").clicked() {
                            actions.push(Action::Preview(id));
                            ui.close();
                        }
                        if ui.button("Senden (mit Übergang)").clicked() {
                            actions.push(Action::Send(id));
                            ui.close();
                        }
                        if ui.button("Bearbeiten …").clicked() {
                            actions.push(Action::Edit(id));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Entfernen").clicked() {
                            actions.push(Action::Close(id));
                            ui.close();
                        }
                    });
                    resp.on_hover_text("Klick: in die Vorschau · Doppelklick: senden · Rechtsklick: Menü");

                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(&inp.name).strong()).truncate());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(inp.kind.type_name()).small().color(Color32::from_gray(150)));
                        });
                    });
                    ui.spacing_mut().button_padding = vec2(2.0, 2.0);
                    let icon_w = 24.0;
                    let bw = ((w - 2.0 * icon_w - 3.0 * 3.0) / 2.0).floor();
                    ui.horizontal(|ui| {
                        if ui.add(small_button("Senden", ACCENT, bw)).clicked() {
                            actions.push(Action::Send(id));
                        }
                        if ui.add(small_button("Schnitt", BTN, bw)).on_hover_text("Direkt auf Sendung schneiden").clicked() {
                            actions.push(Action::CutTo(id));
                        }
                        if ui.add(small_button("⚙", BTN, icon_w)).on_hover_text("Bearbeiten").clicked() {
                            actions.push(Action::Edit(id));
                        }
                        if ui.add(small_button("✖", BTN, icon_w)).on_hover_text("Quelle entfernen").clicked() {
                            actions.push(Action::Close(id));
                        }
                    });
                    ui.horizontal(|ui| {
                        let ow = if inp.kind.has_audio() { ((w - 5.0 * 3.0 - 60.0 - 22.0) / 4.0).floor() } else { ((w - 4.0 * 3.0 - 22.0) / 4.0).floor() };
                        for n in 0..4 {
                            let on = self.overlays[n].id == Some(id);
                            let b = small_button(&format!("E{}", n + 1), if on { ORANGE } else { BTN }, ow);
                            if ui.add(b).on_hover_text(format!("Als Einblendung {} über die Sendung legen", n + 1)).clicked() {
                                actions.push(Action::Overlay(n, id));
                            }
                        }
                        // overlay channels 5-8 in a small menu
                        let more_on = (4..8).any(|n| self.overlays[n].id == Some(id));
                        let r = ui.add(small_button("+", if more_on { ORANGE } else { BTN }, 22.0)).on_hover_text("Einblendung 5–8");
                        egui::Popup::menu(&r).show(|ui| {
                            ui.set_min_width(140.0);
                            for n in 4..8 {
                                let on = self.overlays[n].id == Some(id);
                                if ui.selectable_label(on, format!("Einblendung {}", n + 1)).clicked() {
                                    actions.push(Action::Overlay(n, id));
                                }
                            }
                        });
                        if inp.kind.has_audio() {
                            let (txt, col) = if inp.audio_auto {
                                ("🔊 Auto", Color32::from_rgb(40, 110, 160))
                            } else if inp.audio_on {
                                ("🔊 An", Color32::from_rgb(40, 140, 80))
                            } else {
                                ("🔇 Aus", BTN)
                            };
                            if ui.add(small_button(txt, col, 60.0)).on_hover_text("Ton: Auto (folgt der Sendung) → Aus → An").clicked() {
                                actions.push(Action::ToggleAudio(id));
                            }
                        }
                    });
                });
            });
    }

    pub(super) fn ui_inputs(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let card_w = self.card_width() + 14.0 + 8.0;
            let cols = (((ui.available_width() + 8.0) / card_w).floor() as usize).max(1);
            let list: Vec<(usize, &Input)> = self.inputs.iter().enumerate().collect();
            for row in list.chunks(cols) {
                ui.horizontal_top(|ui| {
                    for (idx, inp) in row {
                        self.input_card(ui, *idx, inp, actions);
                    }
                });
            }
        });
    }

    pub(super) fn ui_mixer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Ton").strong().size(15.0).color(Color32::from_gray(220)));
            ui.add_space(6.0);
            for (k, name) in ["Ausgänge", "Quellen"].iter().enumerate() {
                let arrow = if self.mixer_open[k] { "⏷" } else { "⏵" };
                if ui
                    .selectable_label(self.mixer_open[k], RichText::new(format!("{arrow} {name}")).small())
                    .on_hover_text("Bereich ein- oder ausklappen")
                    .clicked()
                {
                    self.mixer_open[k] = !self.mixer_open[k];
                }
            }
        });
        ui.add_space(2.0);
        let mut open_fx: Option<FxTarget> = None;
        egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                if self.mixer_open[0] {
                    let lvl = if self.master_muted { 0.0 } else { self.master_level };
                    let info = format!("Summe – geht in Sendung, Aufnahme und Stream.\n{}", self.audio_outs.fx[0].summary());
                    let mon = &mut self.settings.monitor_volume;
                    let mon_on = self.settings.monitor_on;
                    strip(ui, "Summe", lvl, &mut self.master_volume, &mut self.master_muted, None, None, true, &mut |ui| {
                        out_tools(ui, FxTarget::Out(0), &info, &mut open_fx);
                        let mut pc = (*mon * 100.0).round();
                        let r = ui
                            .add_enabled(mon_on, egui::DragValue::new(&mut pc).range(0.0..=100.0).speed(0.5).prefix("🎧 ").suffix("%"))
                            .on_hover_text("Lautstärke im Kopfhörer / Lautsprecher (ändert die Sendung nicht)");
                        if r.changed() {
                            *mon = pc / 100.0;
                        }
                    });
                    self.audio_outs.complete();
                    for k in 0..audio::N_BUS {
                        if !self.audio_outs.bus_shown[k] {
                            continue;
                        }
                        let name = self.audio_outs.name(k);
                        let name = name.as_str();
                        let dev = self.settings.bus_devices.get(k).map(|s| s.as_str()).unwrap_or("");
                        let info = format!(
                            "{name} – eigene Tonmischung für Aufnahme, Stream oder Ausgang.\nTonausgang: {}\n{}",
                            if dev.is_empty() { "keiner (Einstellungen → Ton)" } else { dev },
                            self.audio_outs.fx[k + 1].summary()
                        );
                        let lvl = if self.audio_outs.bus_muted[k] { 0.0 } else { self.bus_levels[k] };
                        let ao = &mut self.audio_outs;
                        strip(ui, name, lvl, &mut ao.bus_volume[k], &mut ao.bus_muted[k], None, None, true, &mut |ui| {
                            out_tools(ui, FxTarget::Out(k + 1), &info, &mut open_fx);
                        });
                    }
                    ui.separator();
                }
                if self.mixer_open[1] {
                    for inp in self.inputs.iter_mut().filter(|i| i.kind.has_audio()) {
                        let mut muted = !(inp.audio_on || inp.audio_auto);
                        let was = muted;
                        let mut auto = inp.audio_auto;
                        let name = inp.name.clone();
                        let id = inp.id;
                        let info = format!("{name}\n{}", inp.fx_cfg().summary());
                        strip(ui, &name, inp.level, &mut inp.volume, &mut muted, Some(&mut auto), Some(&mut inp.solo), false, &mut |ui| {
                            out_tools(ui, FxTarget::Input(id), &info, &mut open_fx);
                        });
                        if auto != inp.audio_auto {
                            inp.audio_auto = auto;
                            if !auto {
                                inp.audio_on = true;
                            }
                        } else if muted != was {
                            inp.audio_auto = false;
                            inp.audio_on = !muted;
                        }
                    }
                }
            });
        });
        if let Some(t) = open_fx {
            if self.fx_window != Some(t) {
                self.fx_tab = 0;
            }
            self.fx_window = Some(t);
        }
    }

    /// Bottom bar: rounded groups, each with a "…" menu for its options.
    pub(super) fn ui_status(&mut self, ui: &mut egui::Ui) {
        let row = ui.available_rect_before_wrap();
        ui.scope_builder(UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            pill(ui, |ui| {
                if ui.add(pill_button("+  Quelle", ACCENT)).clicked() {
                    self.show_add = true;
                }
                ui.menu_button("…", |ui| {
                    if let Some(c) = source_menu(ui) {
                        self.make_choice(c);
                        ui.close();
                    }
                });
            });
            ui.add_space(6.0);

            pill(ui, |ui| {
                let (txt, col) = match self.recording {
                    Some(s) => {
                        let watching: usize = self.rec_relays.iter().flatten().map(|r| r.viewers.load(std::sync::atomic::Ordering::Relaxed)).sum();
                        let live = if self.rec_relays.iter().any(|r| r.is_some()) { format!("  · {watching} 👁") } else { String::new() };
                        (format!("Aufnahme  {}{live}", hms(self.now - s)), RED)
                    }
                    None => ("Aufnahme".to_string(), BTN),
                };
                if ui
                    .add(pill_button(&txt, col))
                    .on_hover_text("Sendebild mit Ton als Videodatei aufnehmen (Format und Ort: Einstellungen → System → Aufnahme). Bei „WMV + live“ zeigt das Auge, wie viele im Netzwerk zuschauen.")
                    .clicked()
                {
                    self.toggle_record();
                }
                ui.menu_button("…", |ui| {
                    if ui.button("Aufnahme-Optionen …").clicked() {
                        self.open_settings(Page::Recorder);
                        ui.close();
                    }
                    if ui.button("Momentaufnahme jetzt").clicked() {
                        self.want_snapshot = true;
                        ui.close();
                    }
                });
            });

            pill(ui, |ui| {
                let on = self.fullscreen_on[0] || self.fullscreen_on[1];
                if ui
                    .add(pill_button("Zweitausgabe", if on { ORANGE } else { BTN }))
                    .on_hover_text("Sendebild in einem eigenen Fenster (z. B. für Beamer oder zweiten Bildschirm)")
                    .clicked()
                {
                    self.toggle_fullscreen(0);
                }
                ui.menu_button("…", |ui| {
                    for t in 0..2 {
                        let mut v = self.fullscreen_on[t];
                        if ui.checkbox(&mut v, format!("Ausgabe-Fenster {}", ["A", "B"][t])).clicked() {
                            self.toggle_fullscreen(t);
                        }
                    }
                    ui.separator();
                    if ui.button("Fenster-Optionen …").clicked() {
                        self.open_settings(Page::Darstellung);
                        ui.close();
                    }
                    if ui.button("Gerät/Karte …").clicked() {
                        self.open_settings(Page::ExternerOutput);
                        ui.close();
                    }
                });
            });

            pill(ui, |ui| {
                let (txt, col) = match self.stream {
                    StreamState::Off => ("Livestream".to_string(), BTN),
                    StreamState::Connecting(_) => ("Abbrechen".to_string(), ORANGE),
                    StreamState::Live(s) => (format!("Livestream  {}", hms(self.now - s)), RED),
                };
                if ui
                    .add(pill_button(&txt, col))
                    .on_hover_text("Sendebild mit Ton live an die eingetragenen Ziele senden (RTMP oder SRT).")
                    .clicked()
                {
                    self.toggle_stream();
                }
                ui.menu_button("…", |ui| {
                    ui.label(RichText::new(format!("Profil: {}", self.settings.profile().name)).small());
                    for (i, d) in self.settings.profile_mut().dests.iter_mut().enumerate() {
                        let svc = settings::STREAM_SERVICES.get(d.service).copied().unwrap_or("—");
                        let label = if d.target().is_empty() { format!("Ziel {} (leer)", i + 1) } else { format!("Ziel {}: {svc}", i + 1) };
                        ui.checkbox(&mut d.enabled, label);
                    }
                    ui.separator();
                    if ui.button("Livestream-Optionen …").clicked() {
                        self.show_stream = true;
                        ui.close();
                    }
                });
            });
            if let StreamState::Connecting(s) = self.stream {
                ui.add(egui::Spinner::new());
                let pct = (((self.now - s) / 1.5) * 100.0).min(100.0) as u32;
                ui.label(format!("Verbinde … {pct} %"));
            }

            pill(ui, |ui| {
                let (txt, col) = match self.single_rec {
                    Some(s) => (format!("Mehrfach  {}", hms(self.now - s)), RED),
                    None => ("Mehrfach".to_string(), BTN),
                };
                if ui.add(pill_button(&txt, col)).on_hover_text("Mehrfach-Aufnahme: jeden gewählten Ausgang und jede gewählte Quelle gleichzeitig als eigene Datei aufnehmen").clicked() {
                    self.toggle_single();
                }
                ui.menu_button("…", |ui| {
                    if ui.button("Mehrfach-Aufnahme einrichten …").clicked() {
                        self.show_single = true;
                        ui.close();
                    }
                });
            });

            pill(ui, |ui| {
                let (txt, col) = match &self.play {
                    Some(r) => (format!("Ablaufliste  {}/{}", r.idx + 1, self.playlist.len()), Color32::from_rgb(40, 140, 80)),
                    None => ("Ablaufliste".to_string(), BTN),
                };
                if ui.add(pill_button(&txt, col)).on_hover_text("Quellen nacheinander automatisch senden").clicked() {
                    self.toggle_playlist();
                }
                ui.menu_button("…", |ui| {
                    if ui.button("Ablaufliste bearbeiten …").clicked() {
                        self.show_playlist = true;
                        ui.close();
                    }
                    ui.checkbox(&mut self.playlist_loop, "Endlos wiederholen");
                });
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(pill_button("⚙", BTN)).on_hover_text("Einstellungen (Strg + ,)").clicked() {
                    self.open_settings(self.page);
                }
                let fps = 1.0 / self.dt.max(0.001);
                let (size, rate) = (
                    settings::OUTPUT_SIZES.get(self.settings.output_size).map_or("—", |s| s.0),
                    settings::FRAME_RATES.get(self.settings.frame_rate).map_or("—", |s| s.0),
                );
                ui.label(RichText::new(format!("{size} · {rate}   Oberfläche {fps:.0} B/s")).monospace().color(Color32::from_gray(170)));
            });
        });
    }
}

/// ⚙ (sound settings) and i (what is switched on) under a mixer strip.
fn out_tools(ui: &mut egui::Ui, target: FxTarget, info: &str, open: &mut Option<FxTarget>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
        if ui.add(small_button("⚙", BTN, 28.0)).on_hover_text("Ton-Bearbeitung: Verstärkung, Effekte, Klang, Kompressor, Lärmunterdrückung, Rauschsperre").clicked() {
            *open = Some(target);
        }
        let r = ui.add(small_button("i", Color32::from_rgb(52, 62, 80), 28.0)).on_hover_text(info);
        if r.clicked() {
            *open = Some(target);
        }
    });
}
