use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

use egui::{
    pos2, vec2, Align2, Color32, FontId, Frame, Key, Margin, Painter, Rect, RichText, Sense, Stroke,
    StrokeKind, UiBuilder,
};
use serde::{Deserialize, Serialize};

use crate::sources::{checker, draw_input, Input, SourceKind};

const RED: Color32 = Color32::from_rgb(214, 48, 49);
const GREEN: Color32 = Color32::from_rgb(46, 170, 86);
const ORANGE: Color32 = Color32::from_rgb(230, 140, 30);
const BG: Color32 = Color32::from_rgb(24, 24, 27);
const PANEL: Color32 = Color32::from_rgb(34, 35, 39);
const CARD: Color32 = Color32::from_rgb(44, 45, 50);

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
pub enum TransKind {
    Fade,
    Zoom,
    Wipe,
    Slide,
    Doors,
}

impl TransKind {
    const ALL: [TransKind; 5] = [
        TransKind::Fade,
        TransKind::Zoom,
        TransKind::Wipe,
        TransKind::Slide,
        TransKind::Doors,
    ];
    fn name(self) -> &'static str {
        match self {
            TransKind::Fade => "Blende",
            TransKind::Zoom => "Zoom",
            TransKind::Wipe => "Wischen",
            TransKind::Slide => "Schieben",
            TransKind::Doors => "Tür",
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Slot {
    kind: TransKind,
    ms: u32,
}

struct AutoTrans {
    kind: TransKind,
    start: f64,
    dur: f64,
    from: Option<u32>,
    to: Option<u32>,
}

#[derive(Default, Clone, Copy)]
struct Overlay {
    id: Option<u32>,
    since: f64,
    leaving: Option<(u32, f64)>,
}

#[derive(PartialEq)]
enum StreamState {
    Off,
    Connecting(f64),
    Live(f64),
}

#[derive(Serialize, Deserialize)]
struct Project {
    inputs: Vec<Input>,
    program: Option<u32>,
    preview: Option<u32>,
    slots: [Slot; 4],
    next_id: u32,
    #[serde(default)]
    master_volume: f32,
}

enum Action {
    Preview(u32),
    SendNow(u32),
    CutTo(u32),
    Close(u32),
    Edit(u32),
    Overlay(usize, u32),
    ToggleAudio(u32),
}

pub struct MixerApp {
    inputs: Vec<Input>,
    next_id: u32,
    program: Option<u32>,
    preview: Option<u32>,
    slots: [Slot; 4],
    auto: Option<AutoTrans>,
    tbar: f32,
    overlays: [Overlay; 4],
    ftb_on: bool,
    ftb: f32,
    master_volume: f32,
    master_muted: bool,
    master_level: f32,
    recording: Option<f64>,
    stream: StreamState,
    external: bool,
    show_add: bool,
    show_help: bool,
    editing: Option<u32>,
    now: f64,
    dt: f32,
    // pictures
    img_tx: Sender<(u32, Result<egui::ColorImage, String>)>,
    img_rx: Receiver<(u32, Result<egui::ColorImage, String>)>,
    // snapshot of the program picture
    snapshot_rect: Option<Rect>,
    snapshot_wait: Option<f64>,
    saving: Option<Receiver<Result<PathBuf, String>>>,
    toast: Option<(String, f64)>,
    program_rect: Rect,
    // --screenshot
    screenshot: Option<PathBuf>,
    frame: u32,
    shot_requested: bool,
}

impl MixerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        setup_style(&cc.egui_ctx);
        let (img_tx, img_rx) = channel();
        let mut app = MixerApp {
            inputs: Vec::new(),
            next_id: 1,
            program: None,
            preview: None,
            slots: [
                Slot { kind: TransKind::Fade, ms: 800 },
                Slot { kind: TransKind::Zoom, ms: 600 },
                Slot { kind: TransKind::Wipe, ms: 700 },
                Slot { kind: TransKind::Slide, ms: 600 },
            ],
            auto: None,
            tbar: 0.0,
            overlays: [Overlay::default(); 4],
            ftb_on: false,
            ftb: 0.0,
            master_volume: 0.8,
            master_muted: false,
            master_level: 0.0,
            recording: None,
            stream: StreamState::Off,
            external: false,
            show_add: false,
            show_help: false,
            editing: None,
            now: 0.0,
            dt: 1.0 / 60.0,
            img_tx,
            img_rx,
            snapshot_rect: None,
            snapshot_wait: None,
            saving: None,
            toast: None,
            program_rect: Rect::NOTHING,
            screenshot,
            frame: 0,
            shot_requested: false,
        };
        app.default_inputs();
        app
    }

    fn default_inputs(&mut self) {
        self.inputs.clear();
        self.next_id = 1;
        self.add(Input::new(0, "Kamera 1", SourceKind::Camera { hue: 0.58 }));
        self.add(Input::new(0, "Kamera 2", SourceKind::Camera { hue: 0.08 }));
        self.add(Input::new(0, "Testbild", SourceKind::Bars));
        self.add(Input::new(
            0,
            "Bauchbinde",
            SourceKind::Title {
                text: "Anna Beispiel".into(),
                sub: "Moderation".into(),
                bg: [20, 40, 80],
                fg: [255, 255, 255],
                lower_third: true,
            },
        ));
        self.add(Input::new(
            0,
            "Titel",
            SourceKind::Title {
                text: "Gleich geht's los".into(),
                sub: "Live-Übertragung".into(),
                bg: [30, 60, 120],
                fg: [255, 255, 255],
                lower_third: false,
            },
        ));
        self.add(Input::new(0, "Uhr", SourceKind::Clock { bg: [25, 25, 35] }));
        self.add(Input::new(0, "Farbe", SourceKind::Color { color: [0, 90, 160] }));
        self.program = Some(1);
        self.preview = Some(2);
        self.overlays = [Overlay::default(); 4];
        self.auto = None;
        self.tbar = 0.0;
    }

    fn add(&mut self, mut inp: Input) -> u32 {
        inp.id = self.next_id;
        self.next_id += 1;
        let id = inp.id;
        self.inputs.push(inp);
        id
    }

    fn get(&self, id: Option<u32>) -> Option<&Input> {
        id.and_then(|id| self.inputs.iter().find(|i| i.id == id))
    }

    fn name_of(&self, id: Option<u32>) -> String {
        self.get(id).map(|i| i.name.clone()).unwrap_or_else(|| "—".into())
    }

    fn load_image(&mut self, id: u32, path: String) {
        if let Some(inp) = self.inputs.iter_mut().find(|i| i.id == id) {
            inp.loading = true;
            inp.load_error = None;
            inp.texture = None;
        }
        let tx = self.img_tx.clone();
        std::thread::spawn(move || {
            let res = image::open(&path)
                .map(|img| {
                    let img = img.to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw())
                })
                .map_err(|e| format!("Bild nicht lesbar: {e}"));
            let _ = tx.send((id, res));
        });
    }

    fn pick_image_file() -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Bild auswählen")
            .add_filter("Bilder", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
            .pick_file()
    }

    // ---------------------------------------------------------------- switching

    fn start_transition(&mut self, slot: usize) {
        if self.auto.is_some() {
            return;
        }
        let s = self.slots[slot];
        self.auto = Some(AutoTrans {
            kind: s.kind,
            start: self.now,
            dur: (s.ms as f64 / 1000.0).max(0.05),
            from: self.program,
            to: self.preview,
        });
        self.tbar = 0.0;
    }

    fn cut(&mut self) {
        if self.auto.is_some() {
            return;
        }
        std::mem::swap(&mut self.program, &mut self.preview);
        self.tbar = 0.0;
    }

    fn finish_auto(&mut self) {
        if let Some(a) = &self.auto {
            if self.now - a.start >= a.dur {
                self.program = a.to;
                if a.from.is_some() {
                    self.preview = a.from;
                }
                self.auto = None;
            }
        }
    }

    fn toggle_overlay(&mut self, n: usize, id: u32) {
        let now = self.now;
        let o = &mut self.overlays[n];
        if o.id == Some(id) {
            o.leaving = Some((id, now));
            o.id = None;
        } else {
            if let Some(old) = o.id {
                o.leaving = Some((old, now));
            }
            o.id = Some(id);
            o.since = now;
        }
    }

    fn apply(&mut self, a: Action) {
        match a {
            Action::Preview(id) => self.preview = Some(id),
            Action::SendNow(id) => {
                if self.auto.is_none() {
                    self.preview = Some(id);
                    self.start_transition(0);
                }
            }
            Action::CutTo(id) => {
                if self.auto.is_none() {
                    let old = self.program;
                    self.program = Some(id);
                    if self.preview == Some(id) {
                        self.preview = old;
                    }
                }
            }
            Action::Close(id) => {
                self.inputs.retain(|i| i.id != id);
                if self.program == Some(id) {
                    self.program = None;
                }
                if self.preview == Some(id) {
                    self.preview = None;
                }
                for o in &mut self.overlays {
                    if o.id == Some(id) {
                        o.id = None;
                    }
                    if matches!(o.leaving, Some((l, _)) if l == id) {
                        o.leaving = None;
                    }
                }
                if self.auto.as_ref().map_or(false, |t| t.from == Some(id) || t.to == Some(id)) {
                    self.auto = None;
                }
                if self.editing == Some(id) {
                    self.editing = None;
                }
            }
            Action::Edit(id) => self.editing = Some(id),
            Action::Overlay(n, id) => self.toggle_overlay(n, id),
            Action::ToggleAudio(id) => {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    if i.audio_auto {
                        i.audio_auto = false;
                        i.audio_on = false;
                    } else {
                        i.audio_on = !i.audio_on;
                    }
                }
            }
        }
    }

    fn overlay_alpha(&self, o: &Overlay) -> f32 {
        (((self.now - o.since) / 0.3) as f32).clamp(0.0, 1.0)
    }

    fn on_air(&self) -> Vec<u32> {
        let mut v = Vec::new();
        if let Some(a) = &self.auto {
            v.extend(a.from);
            v.extend(a.to);
        } else {
            v.extend(self.program);
            if self.tbar > 0.0 {
                v.extend(self.preview);
            }
        }
        for o in &self.overlays {
            v.extend(o.id);
        }
        v
    }

    // ---------------------------------------------------------------- drawing

    fn draw_mix(&self, p: &Painter, rect: Rect, a: Option<u32>, b: Option<u32>, kind: TransKind, x: f32) {
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        let t = self.now;
        let ia = self.get(a);
        let ib = self.get(b);
        let draw = |p: &Painter, r: Rect, i: Option<&Input>, al: f32| {
            if let Some(i) = i {
                draw_input(p, r, i, al, t);
            }
        };
        let x = x.clamp(0.0, 1.0);
        let (w, h) = (rect.width(), rect.height());
        match kind {
            TransKind::Fade => {
                draw(&p, rect, ia, 1.0);
                draw(&p, rect, ib, x);
            }
            TransKind::Wipe => {
                draw(&p, rect, ia, 1.0);
                let r = Rect::from_min_max(rect.min, pos2(rect.left() + w * x, rect.bottom()));
                let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                pb.rect_filled(r, 0.0, Color32::BLACK);
                draw(&pb, rect, ib, 1.0);
                p.line_segment(
                    [pos2(r.right(), r.top()), pos2(r.right(), r.bottom())],
                    Stroke::new(2.0_f32,Color32::from_white_alpha(140)),
                );
            }
            TransKind::Slide => {
                let ra = rect.translate(vec2(-w * x, 0.0));
                let rb = rect.translate(vec2(w * (1.0 - x), 0.0));
                p.rect_filled(rb, 0.0, Color32::BLACK);
                draw(&p, ra, ia, 1.0);
                draw(&p, rb, ib, 1.0);
            }
            TransKind::Zoom => {
                draw(&p, rect, ia, 1.0 - x * 0.3);
                let r = Rect::from_center_size(rect.center(), vec2(w, h) * x.max(0.001));
                draw(&p, r, ib, x.sqrt());
            }
            TransKind::Doors => {
                draw(&p, rect, ia, 1.0);
                let r = Rect::from_center_size(rect.center(), vec2(w * x, h));
                let pb = p.with_clip_rect(r.intersect(p.clip_rect()));
                pb.rect_filled(r, 0.0, Color32::BLACK);
                draw(&pb, rect, ib, 1.0);
            }
        }
    }

    /// The finished program picture: main source / transition, overlays, fade to black.
    fn draw_program(&self, p: &Painter, rect: Rect) {
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        p.rect_filled(rect, 0.0, Color32::BLACK);
        if let Some(a) = &self.auto {
            let x = ((self.now - a.start) / a.dur) as f32;
            self.draw_mix(&p, rect, a.from, a.to, a.kind, ease(x));
        } else if self.tbar > 0.0 {
            self.draw_mix(&p, rect, self.program, self.preview, self.slots[0].kind, self.tbar);
        } else if let Some(i) = self.get(self.program) {
            draw_input(&p, rect, i, 1.0, self.now);
        }
        for o in &self.overlays {
            if let Some((id, since)) = o.leaving {
                let al = 1.0 - ((self.now - since) / 0.3) as f32;
                if let Some(i) = self.get(Some(id)) {
                    draw_input(&p, rect, i, al.clamp(0.0, 1.0), self.now);
                }
            }
            if let Some(i) = self.get(o.id) {
                draw_input(&p, rect, i, self.overlay_alpha(o), self.now);
            }
        }
        if self.ftb > 0.0 {
            p.rect_filled(rect, 0.0, Color32::BLACK.gamma_multiply(self.ftb));
        }
    }

    fn fit_169(area: Rect) -> Rect {
        let (w, h) = (area.width(), area.height());
        let size = if w / h > 16.0 / 9.0 { vec2(h * 16.0 / 9.0, h) } else { vec2(w, w * 9.0 / 16.0) };
        Rect::from_center_size(area.center(), size)
    }

    // ---------------------------------------------------------------- panels

    fn ui_menu(&mut self, ui: &mut egui::Ui) {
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
                    self.open_project();
                }
                if ui.button("Projekt speichern …").clicked() {
                    ui.close();
                    self.save_project();
                }
                ui.separator();
                if ui.button("Beenden").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Quellen", |ui| {
                if ui.button("Quelle hinzufügen …").clicked() {
                    self.show_add = true;
                    ui.close();
                }
            });
            ui.menu_button("Ansicht", |ui| {
                if ui.checkbox(&mut self.external, "Externe Ausgabe (zweites Fenster)").clicked() {
                    ui.close();
                }
            });
            ui.menu_button("Hilfe", |ui| {
                if ui.button("Tastenkürzel").clicked() {
                    self.show_help = true;
                    ui.close();
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(chrono::Local::now().format("%H:%M:%S").to_string())
                        .monospace()
                        .color(Color32::from_gray(190)),
                );
            });
        });
    }

    fn header(ui: &mut egui::Ui, r: Rect, title: &str, sub: &str, col: Color32) {
        let p = ui.painter();
        p.rect_filled(r, 3.0, PANEL);
        p.rect_filled(Rect::from_min_size(r.min, vec2(4.0, r.height())), 0.0, col);
        p.text(
            pos2(r.left() + 12.0, r.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(14.0),
            Color32::WHITE,
        );
        p.text(
            pos2(r.right() - 8.0, r.center().y),
            Align2::RIGHT_CENTER,
            sub,
            FontId::proportional(13.0),
            Color32::from_gray(180),
        );
    }

    fn ui_preview(&mut self, ui: &mut egui::Ui, view: Rect) {
        let full = ui.max_rect();
        let hr = Rect::from_min_size(full.min, vec2(full.width(), 24.0));
        Self::header(ui, hr, "VORSCHAU", &self.name_of(self.preview), GREEN);
        let p = ui.painter().with_clip_rect(view);
        p.rect_filled(view, 0.0, Color32::BLACK);
        if let Some(i) = self.get(self.preview) {
            if i.kind.is_transparent() {
                checker(&p, view);
            }
            draw_input(&p, view, i, 1.0, self.now);
        } else {
            p.text(view.center(), Align2::CENTER_CENTER, "Keine Quelle in der Vorschau", FontId::proportional(16.0), Color32::GRAY);
        }
        ui.painter().rect_stroke(view, 0.0, Stroke::new(2.0_f32,GREEN), StrokeKind::Outside);

        let fr = Rect::from_min_max(pos2(full.left(), view.bottom() + 8.0), pos2(full.right(), full.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(fr), |ui| {
            ui.horizontal(|ui| {
                if ui.add(big_button("Direkt senden", GREEN)).on_hover_text("Vorschau mit Übergang 1 auf Sendung bringen (Leertaste)").clicked() {
                    self.start_transition(0);
                }
                if ui.add(big_button("Schnitt", Color32::from_gray(70))).on_hover_text("Harter Schnitt (Enter)").clicked() {
                    self.cut();
                }
                if let Some(id) = self.preview {
                    if ui.add(big_button("Bearbeiten", Color32::from_gray(70))).clicked() {
                        self.editing = Some(id);
                    }
                }
            });
        });
    }

    fn ui_program(&mut self, ui: &mut egui::Ui, view: Rect) {
        let full = ui.max_rect();
        let hr = Rect::from_min_size(full.min, vec2(full.width(), 24.0));
        let mut sub = self.name_of(self.program);
        if self.recording.is_some() || matches!(self.stream, StreamState::Live(_)) {
            sub = format!("LIVE  •  {sub}");
        }
        Self::header(ui, hr, "AUSGABE", &sub, RED);
        self.draw_program(ui.painter(), view);
        ui.painter().rect_stroke(view, 0.0, Stroke::new(2.0_f32,RED), StrokeKind::Outside);
        self.program_rect = view;

        let fr = Rect::from_min_max(pos2(full.left(), view.bottom() + 8.0), pos2(full.right(), full.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(fr), |ui| {
            ui.horizontal(|ui| {
                let busy = self.saving.is_some() || self.snapshot_wait.is_some();
                let snap = ui.add_enabled(!busy, big_button("Momentaufnahme", Color32::from_gray(70)));
                if snap.on_hover_text("Speichert das Sendebild als PNG im Ordner Bilder\\TakeDeck").clicked() {
                    self.snapshot_rect = Some(view);
                    self.snapshot_wait = Some(self.now);
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                }
                if busy {
                    ui.add(egui::Spinner::new());
                    ui.label("Speichere Bild …");
                } else if let Some((msg, at)) = &self.toast {
                    if self.now - at < 5.0 {
                        ui.label(RichText::new(msg).color(Color32::from_gray(200)).small());
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ext = ui.add(big_button(
                        "Externe Ausgabe",
                        if self.external { ORANGE } else { Color32::from_gray(70) },
                    ));
                    if ext.on_hover_text("Sendebild in einem zweiten Fenster (z. B. für Beamer)").clicked() {
                        self.external = !self.external;
                    }
                });
            });
        });
    }

    fn ui_transitions(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let busy = self.auto.is_some();
        ui.spacing_mut().item_spacing = vec2(4.0, 5.0);
        let w = full.width();
        let hr = Rect::from_min_size(full.min, vec2(w, 24.0));
        Self::header(ui, hr, "ÜBERGANG", "", ORANGE);
        ui.add_space(28.0);
        if ui
            .add_enabled(!busy, egui::Button::new(RichText::new("Schnitt").strong()).min_size(vec2(w, 30.0)))
            .clicked()
        {
            self.cut();
        }
        for i in 0..4 {
            let s = self.slots[i];
            let active = self.auto.as_ref().map_or(false, |a| a.kind == s.kind);
            let label = format!("{}   {}", i + 1, s.kind.name());
            let btn = egui::Button::new(RichText::new(label).strong())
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
                ui.add(
                    egui::DragValue::new(&mut self.slots[i].ms)
                        .range(50..=5000)
                        .speed(10)
                        .suffix(" ms"),
                );
            });
        }
        ui.add_space(4.0);

        // T-bar
        let rest = ui.available_height() - 40.0;
        let th = rest.clamp(60.0, 180.0);
        let (tr, resp) = ui.allocate_exact_size(vec2(w, th), Sense::click_and_drag());
        let p = ui.painter();
        p.rect_filled(tr, 3.0, Color32::from_gray(30));
        let track = Rect::from_center_size(tr.center(), vec2(10.0, tr.height() - 20.0));
        p.rect_filled(track, 4.0, Color32::from_gray(15));
        let shown = if let Some(a) = &self.auto {
            ease(((self.now - a.start) / a.dur) as f32)
        } else {
            self.tbar
        };
        let fill = Rect::from_min_max(pos2(track.left(), track.bottom() - track.height() * shown), track.max);
        p.rect_filled(fill, 4.0, ORANGE.gamma_multiply(0.7));
        let hy = track.bottom() - track.height() * shown;
        let handle = Rect::from_center_size(pos2(track.center().x, hy), vec2(w * 0.7, 14.0));
        p.rect_filled(handle, 3.0, Color32::from_gray(if resp.dragged() { 230 } else { 190 }));
        p.text(
            pos2(tr.left() + 6.0, tr.top() + 4.0),
            Align2::LEFT_TOP,
            "T-Bar",
            FontId::proportional(11.0),
            Color32::from_gray(150),
        );
        if !busy && (resp.dragged() || resp.clicked()) {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.tbar = ((track.bottom() - pos.y) / track.height()).clamp(0.0, 1.0);
            }
        }
        if !busy && (resp.drag_stopped() || resp.clicked()) && self.tbar >= 0.97 {
            std::mem::swap(&mut self.program, &mut self.preview);
            self.tbar = 0.0;
        }
        let resp = resp.on_hover_text("Nach oben ziehen: Überblendung von Ausgabe zu Vorschau von Hand");
        let _ = resp;

        let ftb = egui::Button::new(RichText::new("FTB  Schwarzblende").strong())
            .min_size(vec2(w, 30.0))
            .fill(if self.ftb_on { RED } else { Color32::from_gray(62) });
        if ui.add(ftb).on_hover_text("Sendebild nach Schwarz ausblenden / wieder einblenden").clicked() {
            self.ftb_on = !self.ftb_on;
        }
    }

    fn input_card(&self, ui: &mut egui::Ui, idx: usize, inp: &Input, actions: &mut Vec<Action>) {
        let w = 178.0;
        let id = inp.id;
        let is_prog = self.program == Some(id);
        let is_prev = self.preview == Some(id);
        let border = if is_prog {
            RED
        } else if is_prev {
            GREEN
        } else {
            Color32::from_gray(60)
        };
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(2.0_f32,border))
            .corner_radius(4)
            .inner_margin(Margin::same(4))
            .show(ui, |ui| ui.vertical(|ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                let (hr, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
                let hb = if is_prog {
                    RED
                } else if is_prev {
                    GREEN
                } else {
                    Color32::from_gray(58)
                };
                let p = ui.painter().with_clip_rect(hr);
                p.rect_filled(hr, 2.0, hb);
                p.text(
                    pos2(hr.left() + 5.0, hr.center().y),
                    Align2::LEFT_CENTER,
                    format!("{}  {}", idx + 1, inp.name),
                    FontId::proportional(13.0),
                    Color32::WHITE,
                );
                p.text(
                    pos2(hr.right() - 4.0, hr.center().y),
                    Align2::RIGHT_CENTER,
                    inp.kind.type_name(),
                    FontId::proportional(10.0),
                    Color32::from_white_alpha(170),
                );

                let (tr, resp) = ui.allocate_exact_size(vec2(w, w * 9.0 / 16.0), Sense::click());
                let p = ui.painter().with_clip_rect(tr);
                p.rect_filled(tr, 0.0, Color32::BLACK);
                if inp.kind.is_transparent() {
                    checker(&p, tr);
                }
                draw_input(&p, tr, inp, 1.0, self.now);
                if resp.hovered() {
                    p.rect_stroke(tr, 0.0, Stroke::new(1.0_f32,Color32::from_white_alpha(120)), StrokeKind::Inside);
                }
                if resp.double_clicked() {
                    actions.push(Action::SendNow(id));
                } else if resp.clicked() {
                    actions.push(Action::Preview(id));
                }
                resp.context_menu(|ui| {
                    if ui.button("In Vorschau").clicked() {
                        actions.push(Action::Preview(id));
                        ui.close();
                    }
                    if ui.button("Direkt senden (auf Sendung)").clicked() {
                        actions.push(Action::SendNow(id));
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
                })
                .map(|_| ());
                resp.on_hover_text("Klick: in die Vorschau · Doppelklick: Direkt senden · Rechtsklick: Menü");

                ui.horizontal(|ui| {
                    if ui.add(small_button("✖", Color32::from_gray(66), 22.0)).on_hover_text("Quelle entfernen").clicked() {
                        actions.push(Action::Close(id));
                    }
                    if ui.add(small_button("⚙", Color32::from_gray(66), 22.0)).on_hover_text("Bearbeiten").clicked() {
                        actions.push(Action::Edit(id));
                    }
                    if ui.add(small_button("Direkt senden", Color32::from_gray(66), 70.0)).clicked() {
                        actions.push(Action::SendNow(id));
                    }
                    if ui.add(small_button("Schnitt", Color32::from_gray(66), 52.0)).on_hover_text("Direkt auf Sendung schneiden").clicked() {
                        actions.push(Action::CutTo(id));
                    }
                });
                ui.horizontal(|ui| {
                    for n in 0..4 {
                        let on = self.overlays[n].id == Some(id);
                        let b = small_button(&format!("{}", n + 1), if on { ORANGE } else { Color32::from_gray(66) }, 24.0);
                        if ui.add(b).on_hover_text(format!("Als Einblendung {} über die Sendung legen", n + 1)).clicked() {
                            actions.push(Action::Overlay(n, id));
                        }
                    }
                    if inp.kind.has_audio() {
                        let (txt, col) = if inp.audio_auto {
                            ("🔊 Auto", Color32::from_rgb(40, 110, 160))
                        } else if inp.audio_on {
                            ("🔊 An", Color32::from_rgb(40, 140, 80))
                        } else {
                            ("🔇 Aus", Color32::from_gray(66))
                        };
                        if ui.add(small_button(txt, col, 64.0)).on_hover_text("Ton: Auto (folgt der Sendung) → Aus → An").clicked() {
                            actions.push(Action::ToggleAudio(id));
                        }
                    }
                });
            }));
    }

    fn ui_inputs(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            // card = 178 content + 2×4 margin + 2×2 border
            let card = 190.0 + 8.0;
            let cols = (((ui.available_width() + 8.0) / card).floor() as usize).max(1);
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

    fn ui_mixer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("TONMISCHER").strong().color(Color32::from_gray(210)));
        });
        ui.separator();
        egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                let lvl = if self.master_muted { 0.0 } else { self.master_level };
                strip(ui, "Summe", lvl, &mut self.master_volume, &mut self.master_muted, None, true);
                ui.separator();
                for inp in self.inputs.iter_mut().filter(|i| i.kind.has_audio()) {
                    let mut muted = !(inp.audio_on || inp.audio_auto);
                    let was = muted;
                    let mut auto = inp.audio_auto;
                    let name = inp.name.clone();
                    strip(ui, &name, inp.level, &mut inp.volume, &mut muted, Some(&mut auto), false);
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
            });
        });
    }

    fn ui_status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            if ui.add(big_button("+  Quelle hinzufügen", Color32::from_rgb(45, 95, 160))).clicked() {
                self.show_add = true;
            }
            ui.separator();
            // record
            let rec_txt = match self.recording {
                Some(s) => format!("Aufnahme läuft  {}", hms(self.now - s)),
                None => "Aufnahme".into(),
            };
            let rec = ui.add(big_button(&rec_txt, if self.recording.is_some() { RED } else { Color32::from_gray(66) }));
            if rec
                .on_hover_text("Aufnahme-Zeitzähler (Simulation: es wird noch keine Videodatei geschrieben)")
                .clicked()
            {
                self.recording = match self.recording {
                    Some(_) => None,
                    None => Some(self.now),
                };
            }
            // stream
            let (st_txt, st_col) = match self.stream {
                StreamState::Off => ("Stream".to_string(), Color32::from_gray(66)),
                StreamState::Connecting(_) => ("Abbrechen".to_string(), ORANGE),
                StreamState::Live(s) => (format!("Stream läuft  {}", hms(self.now - s)), RED),
            };
            let st = ui.add(big_button(&st_txt, st_col));
            if st
                .on_hover_text("Stream-Simulation: verbindet und zeigt die Sendezeit (es wird noch nichts gesendet)")
                .clicked()
            {
                self.stream = match self.stream {
                    StreamState::Off => StreamState::Connecting(self.now),
                    _ => StreamState::Off,
                };
            }
            if let StreamState::Connecting(s) = self.stream {
                ui.add(egui::Spinner::new());
                let pct = (((self.now - s) / 1.5) * 100.0).min(100.0) as u32;
                ui.label(format!("Verbinde mit Server … {pct} %"));
            }
            ui.separator();
            if ui.add(big_button("Externe Ausgabe", if self.external { ORANGE } else { Color32::from_gray(66) })).clicked() {
                self.external = !self.external;
            }
            if ui.add(big_button("Projekt speichern", Color32::from_gray(66))).clicked() {
                self.save_project();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let fps = 1.0 / self.dt.max(0.001);
                ui.label(
                    RichText::new(format!("FPS {:>3.0}   Bildzeit {:.1} ms   1920×1080  25p", fps, self.dt * 1000.0))
                        .monospace()
                        .color(Color32::from_gray(170)),
                );
            });
        });
    }

    // ---------------------------------------------------------------- windows

    fn ui_add_window(&mut self, ctx: &egui::Context) {
        if !self.show_add {
            return;
        }
        let mut open = true;
        let mut new: Option<Input> = None;
        let mut pick_image = false;
        egui::Window::new("Quelle hinzufügen")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("Welche Art von Quelle?");
                ui.add_space(6.0);
                let bw = vec2(260.0, 30.0);
                let n = self.inputs.len() + 1;
                if ui.add(egui::Button::new("Kamera (Simulation)").min_size(bw)).clicked() {
                    let hue = (n as f32 * 0.17).fract();
                    new = Some(Input::new(0, &format!("Kamera {n}"), SourceKind::Camera { hue }));
                }
                if ui.add(egui::Button::new("Bild-Datei …").min_size(bw)).clicked() {
                    pick_image = true;
                }
                if ui.add(egui::Button::new("Bauchbinde (Name + Funktion)").min_size(bw)).clicked() {
                    new = Some(Input::new(
                        0,
                        "Bauchbinde",
                        SourceKind::Title {
                            text: "Vorname Nachname".into(),
                            sub: "Funktion".into(),
                            bg: [20, 40, 80],
                            fg: [255, 255, 255],
                            lower_third: true,
                        },
                    ));
                }
                if ui.add(egui::Button::new("Vollbild-Titel").min_size(bw)).clicked() {
                    new = Some(Input::new(
                        0,
                        "Titel",
                        SourceKind::Title {
                            text: "Überschrift".into(),
                            sub: "Untertitel".into(),
                            bg: [40, 40, 60],
                            fg: [255, 255, 255],
                            lower_third: false,
                        },
                    ));
                }
                if ui.add(egui::Button::new("Farbfläche").min_size(bw)).clicked() {
                    new = Some(Input::new(0, "Farbe", SourceKind::Color { color: [0, 0, 0] }));
                }
                if ui.add(egui::Button::new("Testbild mit Testton").min_size(bw)).clicked() {
                    new = Some(Input::new(0, "Testbild", SourceKind::Bars));
                }
                if ui.add(egui::Button::new("Uhr").min_size(bw)).clicked() {
                    new = Some(Input::new(0, "Uhr", SourceKind::Clock { bg: [25, 25, 35] }));
                }
            });
        if pick_image {
            if let Some(path) = Self::pick_image_file() {
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Bild".into());
                let ps = path.to_string_lossy().to_string();
                let id = self.add(Input::new(0, &name, SourceKind::Image { path: ps.clone() }));
                self.load_image(id, ps);
                self.preview = Some(id);
                open = false;
            }
        }
        if let Some(inp) = new {
            let id = self.add(inp);
            self.preview = Some(id);
            open = false;
        }
        self.show_add = open;
    }

    fn ui_edit_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.editing else { return };
        let mut open = true;
        let mut reload: Option<String> = None;
        let Some(inp) = self.inputs.iter_mut().find(|i| i.id == id) else {
            self.editing = None;
            return;
        };
        egui::Window::new("Quelle bearbeiten")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(pos2(600.0, 200.0))
            .show(ctx, |ui| {
                egui::Grid::new("edit").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut inp.name);
                    ui.end_row();
                    ui.label("Art");
                    ui.label(inp.kind.type_name());
                    ui.end_row();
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
                        }
                        SourceKind::Clock { bg } => {
                            ui.label("Hintergrund");
                            ui.color_edit_button_srgb(bg);
                            ui.end_row();
                        }
                        SourceKind::Image { path } => {
                            ui.label("Datei");
                            ui.vertical(|ui| {
                                ui.label(RichText::new(path.as_str()).small());
                                if ui.button("Andere Datei …").clicked() {
                                    if let Some(p) = MixerApp::pick_image_file() {
                                        *path = p.to_string_lossy().to_string();
                                        reload = Some(path.clone());
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    }
                    if inp.kind.has_audio() {
                        ui.label("Lautstärke");
                        ui.add(egui::Slider::new(&mut inp.volume, 0.0..=1.0).show_value(false));
                        ui.end_row();
                    }
                });
            });
        if let Some(p) = reload {
            self.load_image(id, p);
        }
        if !open {
            self.editing = None;
        }
    }

    fn ui_help(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        egui::Window::new("Tastenkürzel").open(&mut open).collapsible(false).show(ctx, |ui| {
            egui::Grid::new("keys").num_columns(2).spacing(vec2(16.0, 6.0)).show(ui, |ui| {
                for (k, d) in [
                    ("Leertaste", "Übergang 1 (Direkt senden)"),
                    ("Enter", "Harter Schnitt"),
                    ("1 – 9", "Quelle in die Vorschau"),
                    ("B", "Schwarzblende an/aus"),
                    ("Klick auf Quelle", "In die Vorschau"),
                    ("Doppelklick auf Quelle", "Direkt auf Sendung (mit Übergang)"),
                    ("Rechtsklick auf Quelle", "Menü"),
                ] {
                    ui.label(RichText::new(k).strong());
                    ui.label(d);
                    ui.end_row();
                }
            });
        });
        self.show_help = open;
    }

    // ---------------------------------------------------------------- files

    fn save_project(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Projekt speichern")
            .add_filter("TakeDeck-Projekt", &["takedeck"])
            .set_file_name("Projekt.takedeck")
            .save_file()
        else {
            return;
        };
        let proj = Project {
            inputs: self.inputs.clone(),
            program: self.program,
            preview: self.preview,
            slots: self.slots,
            next_id: self.next_id,
            master_volume: self.master_volume,
        };
        let res = serde_json::to_string_pretty(&proj)
            .map_err(|e| e.to_string())
            .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()));
        self.toast = Some((
            match res {
                Ok(_) => format!("Projekt gespeichert: {}", path.display()),
                Err(e) => format!("Speichern fehlgeschlagen: {e}"),
            },
            self.now,
        ));
    }

    fn open_project(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Projekt öffnen")
            .add_filter("TakeDeck-Projekt", &["takedeck"])
            .pick_file()
        else {
            return;
        };
        let res: Result<Project, String> = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()));
        match res {
            Ok(p) => {
                self.inputs = p.inputs;
                self.program = p.program;
                self.preview = p.preview;
                self.slots = p.slots;
                self.next_id = p.next_id.max(self.inputs.iter().map(|i| i.id + 1).max().unwrap_or(1));
                self.master_volume = if p.master_volume > 0.0 { p.master_volume } else { 0.8 };
                self.overlays = [Overlay::default(); 4];
                self.auto = None;
                self.tbar = 0.0;
                let imgs: Vec<(u32, String)> = self
                    .inputs
                    .iter()
                    .filter_map(|i| match &i.kind {
                        SourceKind::Image { path } => Some((i.id, path.clone())),
                        _ => None,
                    })
                    .collect();
                for (id, p) in imgs {
                    self.load_image(id, p);
                }
                self.toast = Some(("Projekt geöffnet".into(), self.now));
            }
            Err(e) => self.toast = Some((format!("Öffnen fehlgeschlagen: {e}"), self.now)),
        }
    }

    // ---------------------------------------------------------------- per-frame

    fn tick(&mut self, ctx: &egui::Context) {
        self.now = ctx.input(|i| i.time);
        let dt = ctx.input(|i| i.unstable_dt).clamp(0.0005, 0.25);
        self.dt = self.dt * 0.95 + dt * 0.05;

        self.finish_auto();
        for o in &mut self.overlays {
            if let Some((_, since)) = o.leaving {
                if self.now - since > 0.3 {
                    o.leaving = None;
                }
            }
        }
        let target = if self.ftb_on { 1.0 } else { 0.0 };
        let step = dt / 0.6;
        self.ftb = if self.ftb < target { (self.ftb + step).min(target) } else { (self.ftb - step).max(target) };

        if let StreamState::Connecting(s) = self.stream {
            if self.now - s > 1.5 {
                self.stream = StreamState::Live(self.now);
            }
        }

        // pictures that finished loading
        while let Ok((id, res)) = self.img_rx.try_recv() {
            if let Some(inp) = self.inputs.iter_mut().find(|i| i.id == id) {
                inp.loading = false;
                match res {
                    Ok(img) => {
                        inp.texture = Some(ctx.load_texture(format!("img{id}"), img, egui::TextureOptions::LINEAR));
                    }
                    Err(e) => inp.load_error = Some(e),
                }
            }
        }

        // simulated audio levels
        let on_air = self.on_air();
        let now = self.now;
        let mut master: f32 = 0.0;
        for inp in &mut self.inputs {
            let audible = inp.kind.has_audio()
                && if inp.audio_auto { on_air.contains(&inp.id) } else { inp.audio_on };
            let raw = if audible {
                match inp.kind {
                    SourceKind::Bars => 0.72,
                    SourceKind::Camera { .. } => speech(now, inp.id),
                    _ => 0.0,
                }
            } else {
                0.0
            } * inp.volume;
            inp.level = if raw > inp.level { raw } else { (inp.level - dt * 1.2).max(raw) };
            if audible {
                master = master.max(inp.level);
            }
        }
        master *= self.master_volume * (1.0 - self.ftb);
        self.master_level = if master > self.master_level { master } else { (self.master_level - dt * 1.2).max(master) };

        // finished saving a snapshot
        if let Some(rx) = &self.saving {
            if let Ok(res) = rx.try_recv() {
                self.toast = Some((
                    match res {
                        Ok(p) => format!("Gespeichert: {}", p.display()),
                        Err(e) => format!("Fehler: {e}"),
                    },
                    self.now,
                ));
                self.saving = None;
            }
        }
        if let Some(at) = self.snapshot_wait {
            if self.now - at > 3.0 {
                self.snapshot_wait = None;
                self.toast = Some(("Momentaufnahme fehlgeschlagen".into(), self.now));
            }
        }

        // keyboard
        if !ctx.wants_keyboard_input() {
            let keys = [
                Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9,
            ];
            let (space, enter, b, num) = ctx.input(|i| {
                (
                    i.key_pressed(Key::Space),
                    i.key_pressed(Key::Enter),
                    i.key_pressed(Key::B),
                    keys.iter().position(|k| i.key_pressed(*k)),
                )
            });
            if space {
                self.start_transition(0);
            }
            if enter {
                self.cut();
            }
            if b {
                self.ftb_on = !self.ftb_on;
            }
            if let Some(n) = num {
                if let Some(inp) = self.inputs.get(n) {
                    self.preview = Some(inp.id);
                }
            }
        }
    }

    fn handle_screenshots(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.raw.events.clone());
        for ev in events {
            if let egui::Event::Screenshot { image, .. } = ev {
                if let Some(path) = self.screenshot.clone().filter(|_| self.shot_requested) {
                    let _ = save_color_image(&image, None, &path);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else if let Some(r) = self.snapshot_rect.take() {
                    self.snapshot_wait = None;
                    let ppp = ctx.pixels_per_point();
                    let (tx, rx) = channel();
                    self.saving = Some(rx);
                    std::thread::spawn(move || {
                        let dir = pictures_dir().join("TakeDeck");
                        let res = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| {
                            let file = dir.join(format!(
                                "Momentaufnahme_{}.png",
                                chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
                            ));
                            save_color_image(&image, Some((r, ppp)), &file).map(|_| file)
                        });
                        let _ = tx.send(res);
                    });
                }
            }
        }
    }
}

impl eframe::App for MixerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(ctx);
        self.handle_screenshots(ctx);

        egui::TopBottomPanel::top("menu")
            .frame(Frame::new().fill(PANEL).inner_margin(Margin::symmetric(8, 4)))
            .show(ctx, |ui| self.ui_menu(ui));

        egui::TopBottomPanel::bottom("status")
            .exact_height(44.0)
            .frame(Frame::new().fill(PANEL).inner_margin(Margin::symmetric(8, 6)))
            .show(ctx, |ui| self.ui_status(ui));

        let mut actions = Vec::new();
        egui::TopBottomPanel::bottom("bottom")
            .resizable(true)
            .default_height(340.0)
            .height_range(200.0..=600.0)
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(8)))
            .show(ctx, |ui| {
                egui::SidePanel::right("mixer")
                    .resizable(true)
                    .default_width(330.0)
                    .width_range(200.0..=700.0)
                    .frame(Frame::new().fill(PANEL).corner_radius(4).inner_margin(Margin::same(8)))
                    .show_inside(ui, |ui| self.ui_mixer(ui));
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(BG).inner_margin(Margin { right: 8, ..Default::default() }))
                    .show_inside(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("QUELLEN").strong().color(Color32::from_gray(210)));
                            ui.label(
                                RichText::new("Klick = Vorschau · Doppelklick = auf Sendung · 1–4 = Einblendung")
                                    .small()
                                    .color(Color32::from_gray(140)),
                            );
                        });
                        ui.add_space(2.0);
                        self.ui_inputs(ui, &mut actions);
                    });
            });

        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ctx, |ui| {
                let avail = ui.available_rect_before_wrap();
                let col_w = 190.0;
                let gap = 12.0;
                let head = 30.0;
                let foot = 44.0;
                let side_w = ((avail.width() - col_w - 2.0 * gap) / 2.0).max(120.0);
                let area_h = (avail.height() - head - foot).max(60.0);
                let left = Rect::from_min_size(avail.min, vec2(side_w, avail.height()));
                let mid = Rect::from_min_size(pos2(left.right() + gap, avail.top()), vec2(col_w, avail.height()));
                let right = Rect::from_min_size(pos2(mid.right() + gap, avail.top()), vec2(side_w, avail.height()));
                let view_of = |col: Rect| {
                    let area = Rect::from_min_size(pos2(col.left(), col.top() + head), vec2(col.width(), area_h));
                    let v = Self::fit_169(area);
                    Rect::from_min_size(pos2(v.left(), area.top()), v.size())
                };
                let lv = view_of(left);
                let rv = view_of(right);
                ui.scope_builder(UiBuilder::new().max_rect(left), |ui| self.ui_preview(ui, lv));
                ui.scope_builder(UiBuilder::new().max_rect(mid), |ui| self.ui_transitions(ui));
                ui.scope_builder(UiBuilder::new().max_rect(right), |ui| self.ui_program(ui, rv));
            });

        for a in actions {
            self.apply(a);
        }

        self.ui_add_window(ctx);
        self.ui_edit_window(ctx);
        self.ui_help(ctx);

        // second window with the program picture
        if self.external {
            let mut close = false;
            let this = &*self;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("external_output"),
                egui::ViewportBuilder::default()
                    .with_title("TakeDeck – Ausgabe")
                    .with_inner_size([960.0, 540.0]),
                |ctx, _class| {
                    egui::CentralPanel::default().frame(Frame::new().fill(Color32::BLACK)).show(ctx, |ui| {
                        let r = MixerApp::fit_169(ui.max_rect());
                        this.draw_program(ui.painter(), r);
                    });
                    if ctx.input(|i| i.viewport().close_requested()) {
                        close = true;
                    }
                    ctx.request_repaint();
                },
            );
            if close {
                self.external = false;
            }
        }

        // --screenshot: draw ~120 frames, then grab the window and quit
        if self.screenshot.is_some() {
            self.frame += 1;
            if self.frame >= 120 && !self.shot_requested {
                self.shot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
        }
        ctx.request_repaint();
    }
}

// -------------------------------------------------------------------- helpers

fn setup_style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    v.widgets.inactive.fg_stroke.color = Color32::from_gray(225);
    v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(210);
    v.panel_fill = BG;
    v.window_fill = Color32::from_rgb(38, 39, 44);
    v.extreme_bg_color = Color32::from_rgb(18, 18, 20);
    v.widgets.inactive.weak_bg_fill = Color32::from_gray(62);
    v.widgets.inactive.bg_fill = Color32::from_gray(62);
    v.widgets.hovered.weak_bg_fill = Color32::from_gray(82);
    v.selection.bg_fill = Color32::from_rgb(45, 95, 160);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.button_padding = vec2(8.0, 4.0);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
    });
}

fn big_button(text: &str, fill: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::WHITE))
        .fill(fill)
        .min_size(vec2(0.0, 30.0))
}

fn small_button(text: &str, fill: Color32, w: f32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(11.5).color(Color32::WHITE))
        .fill(fill)
        .min_size(vec2(w, 22.0))
}

/// One channel strip in the audio mixer.
fn strip(
    ui: &mut egui::Ui,
    name: &str,
    level: f32,
    volume: &mut f32,
    muted: &mut bool,
    auto: Option<&mut bool>,
    master: bool,
) {
    Frame::new()
        .fill(if master { Color32::from_rgb(40, 44, 54) } else { CARD })
        .corner_radius(3)
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            ui.set_width(62.0);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 3.0);
                let mut n = name.to_string();
                if n.chars().count() > 9 {
                    n = n.chars().take(8).collect::<String>() + "…";
                }
                ui.label(RichText::new(n).small().strong());
                let h = (ui.available_height() - 64.0).clamp(60.0, 300.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
                    let (mr, _) = ui.allocate_exact_size(vec2(16.0, h), Sense::hover());
                    meter(ui.painter(), Rect::from_min_size(mr.min, vec2(7.0, h)), level);
                    meter(ui.painter(), Rect::from_min_size(pos2(mr.left() + 9.0, mr.top()), vec2(7.0, h)), level * 0.94);
                    ui.spacing_mut().slider_width = h;
                    ui.add(egui::Slider::new(volume, 0.0..=1.0).vertical().show_value(false));
                });
                let db = if *volume <= 0.001 { "-∞".to_string() } else { format!("{:.0} dB", 20.0 * volume.log10()) };
                ui.label(RichText::new(db).small().color(Color32::from_gray(170)));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                    let m = small_button("M", if *muted { RED } else { Color32::from_gray(66) }, 28.0);
                    if ui.add(m).on_hover_text("Stumm").clicked() {
                        *muted = !*muted;
                    }
                    if let Some(a) = auto {
                        let b = small_button("A", if *a { Color32::from_rgb(40, 110, 160) } else { Color32::from_gray(66) }, 28.0);
                        if ui.add(b).on_hover_text("Auto: Ton nur, wenn die Quelle auf Sendung ist").clicked() {
                            *a = !*a;
                        }
                    }
                });
            });
        });
}

fn meter(p: &Painter, r: Rect, level: f32) {
    p.rect_filled(r, 1.0, Color32::from_gray(14));
    let l = level.clamp(0.0, 1.0);
    let seg = |from: f32, to: f32, c: Color32| {
        if l > from {
            let top = l.min(to);
            let rr = Rect::from_min_max(
                pos2(r.left(), r.bottom() - r.height() * top),
                pos2(r.right(), r.bottom() - r.height() * from),
            );
            p.rect_filled(rr, 0.0, c);
        }
    };
    seg(0.0, 0.7, Color32::from_rgb(60, 200, 90));
    seg(0.7, 0.88, Color32::from_rgb(230, 200, 40));
    seg(0.88, 1.0, Color32::from_rgb(230, 60, 50));
}

fn speech(t: f64, id: u32) -> f32 {
    let k = (t * 11.0) as u64 ^ (id as u64).wrapping_mul(0x9E37_79B9);
    let mut x = k.wrapping_mul(0x2545_F491_4F6C_DD1D);
    x ^= x >> 29;
    let h = (x % 1000) as f32 / 1000.0;
    let env = 0.5 + 0.5 * ((t * 0.9 + id as f64 * 1.7).sin() as f32);
    0.18 + 0.6 * h * (0.35 + 0.65 * env)
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn hms(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn pictures_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Pictures")
}

fn save_color_image(img: &egui::ColorImage, crop: Option<(Rect, f32)>, path: &std::path::Path) -> Result<(), String> {
    let [w, h] = img.size;
    let (x0, y0, x1, y1) = match crop {
        Some((r, ppp)) => (
            ((r.left() * ppp).round().max(0.0) as usize).min(w),
            ((r.top() * ppp).round().max(0.0) as usize).min(h),
            ((r.right() * ppp).round().max(0.0) as usize).min(w),
            ((r.bottom() * ppp).round().max(0.0) as usize).min(h),
        ),
        None => (0, 0, w, h),
    };
    let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    if cw == 0 || ch == 0 {
        return Err("leeres Bild".into());
    }
    let mut buf = Vec::with_capacity(cw * ch * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            let c = img.pixels[y * w + x];
            buf.extend_from_slice(&[c.r(), c.g(), c.b(), 255]);
        }
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    image::save_buffer(path, &buf, cw as u32, ch as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
}
