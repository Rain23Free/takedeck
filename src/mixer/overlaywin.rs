//! Overlay channels 1-8: own effect, time, auto-off, place, crop, turn/mirror, frame —
//! drawing on the broadcast and the settings window.

use super::*;
use crate::settings::{OverlayCfg, OV_EFFECTS};
use crate::sources::{shapes_mark, turn_shapes};

#[derive(Default)]
pub(crate) struct OvWin {
    pub show: bool,
    pub ch: usize,
    tab: usize,
    /// Settings before the window opened (for "Abbrechen") and the copy buffer.
    before: Option<Vec<OverlayCfg>>,
    clip: Option<OverlayCfg>,
}

fn checker(p: &Painter, r: Rect) {
    p.rect_filled(r, 0.0, Color32::from_gray(70));
    let s = (r.height() / 12.0).max(6.0);
    let pc = p.with_clip_rect(r.intersect(p.clip_rect()));
    let (nx, ny) = ((r.width() / s).ceil() as i32, (r.height() / s).ceil() as i32);
    for y in 0..ny {
        for x in 0..nx {
            if (x + y) % 2 == 0 {
                pc.rect_filled(Rect::from_min_size(r.min + vec2(x as f32 * s, y as f32 * s), vec2(s, s)), 0.0, Color32::from_gray(105));
            }
        }
    }
}

impl MixerApp {
    pub(super) fn ov_cfg(&self, k: usize) -> OverlayCfg {
        self.settings.overlay_cfg.get(k).cloned().unwrap_or_default()
    }

    /// The effect a channel really uses (1..=6 of OV_EFFECTS).
    pub(super) fn ov_effect(&self, k: usize) -> usize {
        match self.ov_cfg(k).effect {
            0 => [1, 3, 4, 5].get(self.settings.overlay_anim).copied().unwrap_or(1),
            e => e.min(6),
        }
    }

    /// Seconds the in/out effect of a channel takes (0 = cut).
    pub(super) fn ov_dur(&self, k: usize) -> f64 {
        let c = self.ov_cfg(k);
        match self.ov_effect(k) {
            2 => 0.0,
            6 => self.stingers.get(c.stinger.min(7)).and_then(|s| s.as_ref()).map_or(0.0, |s| s.dur),
            _ => {
                let ms = if c.effect_ms > 0 { c.effect_ms } else { self.settings.overlay_ms };
                ms.max(50) as f64 / 1000.0
            }
        }
    }

    /// Stinger effect: seconds after the start when the overlay switches.
    fn ov_cut(&self, k: usize) -> f64 {
        let c = self.ov_cfg(k);
        let ms = if c.stinger_cut_ms > 0 { c.stinger_cut_ms } else { self.settings.stingers.get(c.stinger.min(7)).map_or(500, |s| s.cut_ms) };
        (ms as f64 / 1000.0).min(self.ov_dur(k))
    }

    /// How far a channel's source is in (0..1) - `since` is when it was switched on or off.
    fn ov_amount(&self, k: usize, since: f64, coming: bool) -> f32 {
        let el = self.now - since;
        let x = if self.ov_effect(k) == 6 {
            if el >= self.ov_cut(k) { 1.0 } else { 0.0 }
        } else {
            let d = self.ov_dur(k);
            if d <= 0.0 { 1.0 } else { (el / d).clamp(0.0, 1.0) as f32 }
        };
        if coming { x } else { 1.0 - x }
    }

    /// Draws one source the way channel settings `c` say, `x` = 0..1 how far in.
    pub(super) fn draw_ov_source(&self, p: &Painter, rect: Rect, c: &OverlayCfg, eff: usize, inp: &Input, x: f32) {
        if x <= 0.0 {
            return;
        }
        let base = if c.fullscreen {
            rect
        } else {
            Rect::from_min_size(rect.min + vec2(c.x * rect.width(), c.y * rect.height()), vec2(c.w.max(0.01) * rect.width(), c.h.max(0.01) * rect.height()))
        };
        let e = 1.0 - ease(x);
        let r = match eff {
            3 => base.translate(vec2(-(base.right() - rect.left()) * e, 0.0)),
            4 => base.translate(vec2(0.0, (rect.bottom() - base.top()) * e)),
            5 => Rect::from_center_size(base.center(), base.size() * (0.6 + 0.4 * ease(x))),
            _ => base,
        };
        let mut al = match eff {
            1 | 5 => x,
            _ => 1.0,
        };
        al *= c.alpha as f32 / 255.0;
        let cr = c.crop.map(|v| v.clamp(0.0, 0.45));
        let kept = Rect::from_min_max(pos2(r.left() + r.width() * cr[0], r.top() + r.height() * cr[1]), pos2(r.right() - r.width() * cr[2], r.bottom() - r.height() * cr[3]));
        let start = shapes_mark(p);
        if c.shadow {
            let s = egui::epaint::Shadow { offset: [6, 8], blur: 22, spread: 0, color: Color32::from_black_alpha((150.0 * al) as u8) };
            p.add(s.as_shape(kept, 0.0));
        }
        let pk = p.with_clip_rect(kept.intersect(p.clip_rect()));
        draw_input(&pk, r, inp, al, self.now, &self.inputs);
        if c.border > 0.0 {
            let [cr, cg, cb] = c.border_rgb;
            let w = c.border * rect.height() / 1080.0;
            p.rect_stroke(kept, 0.0, Stroke::new(w.max(0.5), Color32::from_rgb(cr, cg, cb).gamma_multiply(al)), egui::StrokeKind::Outside);
        }
        turn_shapes(p, start, kept.center(), (c.turn % 4) as f32 * 90.0, c.flip_h, c.flip_v, p.clip_rect());
    }

    /// All shown overlay channels of the broadcast (`mask` bits 0-7) with their stinger videos (bits 8-15).
    pub(super) fn draw_overlays(&self, p: &Painter, rect: Rect, mask: u16) {
        for (k, o) in self.overlays.iter().enumerate() {
            if mask & (1 << k) == 0 {
                continue;
            }
            let c = self.ov_cfg(k);
            let eff = self.ov_effect(k);
            if let Some((id, since)) = o.leaving {
                if let Some(i) = self.get(Some(id)) {
                    self.draw_ov_source(p, rect, &c, eff, i, self.ov_amount(k, since, false));
                }
            }
            if let Some(i) = self.get(o.id) {
                self.draw_ov_source(p, rect, &c, eff, i, self.ov_amount(k, o.since, true));
            }
            if eff == 6 && mask & (1 << (8 + c.stinger.min(7))) != 0 {
                let d = self.ov_dur(k);
                let running = [Some(o.since).filter(|_| o.id.is_some()), o.leaving.map(|l| l.1)].into_iter().flatten().any(|s| self.now - s < d);
                if running {
                    if let Some(t) = self.stingers.get(c.stinger.min(7)).and_then(|s| s.as_ref()).and_then(|s| s.tex.as_ref()) {
                        p.image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                }
            }
        }
    }

    /// Ends finished out-effects, switches channels off after their set time,
    /// and moves the stinger video of channels using it.
    /// Number of the stinger video an overlay channel is using at the moment.
    pub(super) fn overlay_stinger(&self) -> Option<usize> {
        (0..8).find_map(|k| {
            let o = self.overlays[k];
            let d = self.ov_dur(k);
            let busy = (o.id.is_some() && self.now - o.since < d) || o.leaving.is_some_and(|l| self.now - l.1 < d);
            (self.ov_effect(k) == 6 && busy).then(|| self.ov_cfg(k).stinger.min(7))
        })
    }

    pub(super) fn tick_overlays(&mut self, ctx: &egui::Context) {
        let mut off = Vec::new();
        for k in 0..8 {
            let d = self.ov_dur(k);
            let auto_off = self.ov_cfg(k).auto_off_ms;
            let o = &mut self.overlays[k];
            if let Some((_, since)) = o.leaving {
                if self.now - since > d {
                    o.leaving = None;
                }
            }
            if o.id.is_some() && auto_off > 0 && self.now - o.since >= auto_off as f64 / 1000.0 + d {
                off.push(k);
            }
        }
        for k in off {
            self.set_overlay(k, None);
        }
        if self.auto.as_ref().is_some_and(|a| a.kind == TransKind::Stinger) {
            return;
        }
        for k in 0..8 {
            if self.ov_effect(k) != 6 {
                continue;
            }
            let o = self.overlays[k];
            let d = self.ov_dur(k);
            let Some(since) = [Some(o.since).filter(|_| o.id.is_some()), o.leaving.map(|l| l.1)].into_iter().flatten().find(|s| self.now - s < d) else { continue };
            let el = self.now - since;
            let n = self.ov_cfg(k).stinger.min(7);
            if let Some(st) = self.stingers.get_mut(n).and_then(|s| s.as_mut()) {
                st.show(ctx, el);
            }
            break;
        }
    }

    pub(super) fn open_overlay_cfg(&mut self, ch: usize) {
        self.ovwin.show = true;
        self.ovwin.ch = ch.min(7);
        self.settings.overlay_cfg.resize(8, OverlayCfg::default());
        self.ovwin.before = Some(self.settings.overlay_cfg.clone());
    }

    pub(super) fn ui_overlay_cfg(&mut self, ctx: &egui::Context) {
        if !self.ovwin.show {
            return;
        }
        self.settings.overlay_cfg.resize(8, OverlayCfg::default());
        let mut open = true;
        let mut ok = false;
        let mut cancel = false;
        let ch = self.ovwin.ch.min(7);
        let src = self.overlays[ch].id.or(self.preview).or(self.program);
        egui::Window::new("Einblendungs-Kanäle").open(&mut open).collapsible(false).resizable(false).default_width(760.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for k in 0..8 {
                    let on = self.overlays[k].id.is_some();
                    let t = RichText::new(format!(" {} ", k + 1)).strong();
                    let b = egui::Button::new(if on { t.color(Color32::WHITE) } else { t }).selected(k == ch).fill(if on { Color32::from_rgb(150, 60, 40) } else if k == ch { ui.visuals().selection.bg_fill } else { Color32::from_gray(45) }).stroke(if k == ch { Stroke::new(1.5_f32, Color32::WHITE) } else { Stroke::NONE });
                    if ui.add(b).on_hover_text(if on { "zurzeit eingeblendet" } else { "frei" }).clicked() {
                        self.ovwin.ch = k;
                    }
                }
                ui.add_space(12.0);
                if ui.button("Kopieren").clicked() {
                    self.ovwin.clip = Some(self.settings.overlay_cfg[ch].clone());
                }
                if ui.add_enabled(self.ovwin.clip.is_some(), egui::Button::new("Einfügen")).clicked() {
                    if let Some(c) = self.ovwin.clip.clone() {
                        self.settings.overlay_cfg[ch] = c;
                    }
                }
                if ui.button("Zurücksetzen").clicked() {
                    self.settings.overlay_cfg[ch] = OverlayCfg::default();
                }
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(380.0);
                    ui.horizontal(|ui| {
                        for (k, t) in ["Ablauf", "Platz & Zuschnitt", "Aussehen"].iter().enumerate() {
                            ui.selectable_value(&mut self.ovwin.tab, k, *t);
                        }
                    });
                    ui.separator();
                    let stingers: Vec<String> = (0..8).map(|k| {
                        let p = self.settings.stingers.get(k).map(|s| s.path.clone()).unwrap_or_default();
                        if p.is_empty() { format!("Stinger {} (leer)", k + 1) } else { format!("Stinger {}", k + 1) }
                    }).collect();
                    let c = &mut self.settings.overlay_cfg[ch];
                    match self.ovwin.tab {
                        0 => {
                            egui::Grid::new("ovg0").num_columns(2).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
                                ui.label("Bildfläche");
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut c.fullscreen, true, "Ganzes Bild");
                                    ui.radio_value(&mut c.fullscreen, false, "Eigener Platz");
                                });
                                ui.end_row();
                                ui.label("Erscheinen");
                                egui::ComboBox::from_id_salt("ov_eff").width(220.0).selected_text(OV_EFFECTS[c.effect.min(6)]).show_ui(ui, |ui| {
                                    for (k, t) in OV_EFFECTS.iter().enumerate() {
                                        ui.selectable_value(&mut c.effect, k, *t);
                                    }
                                });
                                ui.end_row();
                                ui.label("Effektdauer");
                                ui.horizontal(|ui| {
                                    ui.add(egui::DragValue::new(&mut c.effect_ms).range(0..=5000).speed(10).suffix(" ms"));
                                    ui.label(RichText::new("0 = wie unter „Bedienung“").small().color(Color32::from_gray(150)));
                                });
                                ui.end_row();
                                ui.label("Automatisch aus nach");
                                ui.horizontal(|ui| {
                                    let mut secs = c.auto_off_ms as f32 / 1000.0;
                                    if ui.add(egui::DragValue::new(&mut secs).range(0.0..=3600.0).speed(0.1).max_decimals(1).suffix(" s")).changed() {
                                        c.auto_off_ms = (secs * 1000.0).round() as u32;
                                    }
                                    ui.label(RichText::new("0 = bleibt stehen").small().color(Color32::from_gray(150)));
                                });
                                ui.end_row();
                                ui.label("Stinger-Video");
                                ui.add_enabled_ui(c.effect == 6, |ui| {
                                    egui::ComboBox::from_id_salt("ov_st").width(160.0).selected_text(stingers[c.stinger.min(7)].clone()).show_ui(ui, |ui| {
                                        for (k, t) in stingers.iter().enumerate() {
                                            ui.selectable_value(&mut c.stinger, k, t.as_str());
                                        }
                                    });
                                });
                                ui.end_row();
                                ui.label("Wechsel unter dem Stinger");
                                ui.add_enabled_ui(c.effect == 6, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::DragValue::new(&mut c.stinger_cut_ms).range(0..=10000).speed(10).suffix(" ms"));
                                        ui.label(RichText::new("0 = wie beim Stinger").small().color(Color32::from_gray(150)));
                                    });
                                });
                                ui.end_row();
                                ui.label("Deckkraft");
                                ui.add(egui::Slider::new(&mut c.alpha, 0..=255));
                                ui.end_row();
                            });
                        }
                        1 => {
                            egui::Grid::new("ovg1").num_columns(2).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
                                if c.fullscreen {
                                    ui.label("");
                                    ui.label(RichText::new("Platz gilt bei „Eigener Platz“ (Reiter Ablauf).").small().color(Color32::from_gray(160)));
                                    ui.end_row();
                                }
                                for (t, v) in [("Links", &mut c.x), ("Oben", &mut c.y), ("Breite", &mut c.w), ("Höhe", &mut c.h)] {
                                    ui.label(t);
                                    let mut pc = *v * 100.0;
                                    if ui.add(egui::Slider::new(&mut pc, if t == "Breite" || t == "Höhe" { 1.0..=100.0 } else { -50.0..=100.0 }).suffix(" %").max_decimals(1)).changed() {
                                        *v = pc / 100.0;
                                    }
                                    ui.end_row();
                                }
                                for (k, t) in ["Zuschnitt links", "Zuschnitt oben", "Zuschnitt rechts", "Zuschnitt unten"].iter().enumerate() {
                                    ui.label(*t);
                                    let mut pc = c.crop[k] * 100.0;
                                    if ui.add(egui::Slider::new(&mut pc, 0.0..=45.0).suffix(" %").max_decimals(1)).changed() {
                                        c.crop[k] = pc / 100.0;
                                    }
                                    ui.end_row();
                                }
                                ui.label("Drehen");
                                ui.horizontal(|ui| {
                                    if ui.button("⟲ 90°").clicked() {
                                        c.turn = (c.turn + 3) % 4;
                                    }
                                    if ui.button("⟳ 90°").clicked() {
                                        c.turn = (c.turn + 1) % 4;
                                    }
                                    ui.label(format!("{}°", c.turn as u32 * 90));
                                });
                                ui.end_row();
                                ui.label("Spiegeln");
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut c.flip_h, "links ↔ rechts");
                                    ui.checkbox(&mut c.flip_v, "oben ↕ unten");
                                });
                                ui.end_row();
                                ui.label("");
                                ui.horizontal(|ui| {
                                    if ui.button("Oben rechts").clicked() {
                                        (c.x, c.y, c.w, c.h) = (0.62, 0.05, 0.33, 0.33);
                                        c.fullscreen = false;
                                    }
                                    if ui.button("Unten links").clicked() {
                                        (c.x, c.y, c.w, c.h) = (0.05, 0.62, 0.33, 0.33);
                                        c.fullscreen = false;
                                    }
                                    if ui.button("Platz zurücksetzen").clicked() {
                                        let d = OverlayCfg::default();
                                        (c.x, c.y, c.w, c.h, c.crop, c.turn, c.flip_h, c.flip_v) = (d.x, d.y, d.w, d.h, d.crop, 0, false, false);
                                    }
                                });
                                ui.end_row();
                            });
                        }
                        _ => {
                            egui::Grid::new("ovg2").num_columns(2).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
                                ui.label("Rahmen");
                                ui.add(egui::Slider::new(&mut c.border, 0.0..=40.0).suffix(" px").max_decimals(0));
                                ui.end_row();
                                ui.label("Rahmenfarbe");
                                ui.color_edit_button_srgb(&mut c.border_rgb);
                                ui.end_row();
                                ui.label("Schatten");
                                ui.checkbox(&mut c.shadow, "weicher Schatten hinter der Fläche");
                                ui.end_row();
                            });
                        }
                    }
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    let (resp, p) = ui.allocate_painter(vec2(340.0, 340.0 / self.settings.aspect()), Sense::hover());
                    let r = resp.rect;
                    checker(&p, r);
                    let c = self.ov_cfg(ch);
                    if let Some(i) = self.get(src) {
                        self.draw_ov_source(&p, r, &c, 1, i, 1.0);
                    } else {
                        p.text(r.center(), egui::Align2::CENTER_CENTER, "keine Quelle", FontId::proportional(13.0), Color32::WHITE);
                    }
                    p.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::from_gray(90)), egui::StrokeKind::Outside);
                    let name = self.get(src).map_or(String::new(), |i| i.name.clone());
                    ui.label(RichText::new(format!("Probe mit „{name}“ – Einblendung {} {}", ch + 1, if self.overlays[ch].id.is_some() { "(auf Sendung)" } else { "" })).small().color(Color32::from_gray(160)));
                });
            });
            ui.add_space(6.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Abbrechen").clicked() {
                        cancel = true;
                    }
                    if ui.add(pill_button("  OK  ", ACCENT)).clicked() {
                        ok = true;
                    }
                });
            });
        });
        if !open || cancel {
            if let Some(b) = self.ovwin.before.take() {
                self.settings.overlay_cfg = b;
            }
            self.ovwin.show = false;
        }
        if ok {
            self.ovwin.before = None;
            self.ovwin.show = false;
            if self.screenshot.is_none() {
                let _ = self.settings.save();
            }
        }
    }
}
