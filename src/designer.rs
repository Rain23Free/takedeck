//! Own title designer: titles made of elements (text, box, circle, picture)
//! that can be placed with the mouse, saved as templates and filled with data.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use egui::{pos2, vec2, Align2, Color32, FontFamily, FontId, Painter, Rect, RichText, Sense, Stroke, StrokeKind};
use serde::{Deserialize, Serialize};

pub const KINDS: [&str; 4] = ["Text", "Fläche", "Kreis", "Bild"];
pub const ALIGN: [&str; 3] = ["links", "mittig", "rechts"];

/// One element of a designed title. Position and size are parts of the picture (0..1).
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Elem {
    pub kind: u8,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub text: String,
    /// Text height as part of the picture height.
    pub size: f32,
    pub color: [u8; 4],
    pub mono: bool,
    pub align: u8,
    pub radius: f32,
    pub outline: f32,
    pub outline_color: [u8; 4],
    pub shadow: bool,
    pub path: String,
    /// Running text: speed (0 = still).
    pub scroll: f32,
    /// Fades in and out by itself every few seconds (0 = always shown).
    pub blink: f32,
}

impl Default for Elem {
    fn default() -> Self {
        Elem {
            kind: 0,
            x: 0.1,
            y: 0.7,
            w: 0.5,
            h: 0.1,
            text: "Text".into(),
            size: 0.06,
            color: [255, 255, 255, 255],
            mono: false,
            align: 0,
            radius: 0.0,
            outline: 0.0,
            outline_color: [0, 0, 0, 255],
            shadow: false,
            path: String::new(),
            scroll: 0.0,
            blink: 0.0,
        }
    }
}

/// A ready-made start: a lower third with bar, accent and two lines.
pub fn starter() -> Vec<Elem> {
    vec![
        Elem { kind: 1, x: 0.06, y: 0.72, w: 0.52, h: 0.16, text: String::new(), color: [18, 32, 70, 235], radius: 0.01, ..Default::default() },
        Elem { kind: 1, x: 0.06, y: 0.72, w: 0.008, h: 0.16, text: String::new(), color: [250, 190, 40, 255], ..Default::default() },
        Elem { kind: 0, x: 0.085, y: 0.735, w: 0.47, h: 0.07, text: "{1}".into(), size: 0.055, ..Default::default() },
        Elem { kind: 0, x: 0.085, y: 0.805, w: 0.47, h: 0.06, text: "{2}".into(), size: 0.036, color: [210, 220, 240, 255], ..Default::default() },
    ]
}

fn c32(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

/// Replaces {1}…{9} with the lines of the data (text file / name list).
pub fn fill(text: &str, data: &[String]) -> String {
    let mut out = text.to_string();
    for (k, line) in data.iter().enumerate().take(9) {
        out = out.replace(&format!("{{{}}}", k + 1), line);
    }
    for k in data.len()..9 {
        let key = format!("{{{}}}", k + 1);
        if out.contains(&key) {
            out = out.replace(&key, if k == 0 { "Vorname Nachname" } else if k == 1 { "Funktion" } else { "" });
        }
    }
    out
}

// ------------------------------------------------------------------ pictures

enum Pic {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

fn pics() -> &'static Mutex<(HashMap<String, Pic>, Vec<(String, Option<egui::ColorImage>)>)> {
    static P: OnceLock<Mutex<(HashMap<String, Pic>, Vec<(String, Option<egui::ColorImage>)>)>> = OnceLock::new();
    P.get_or_init(|| Mutex::new((HashMap::new(), Vec::new())))
}

/// Picture of a file for the designer (loaded in the background on first use).
fn picture(ctx: &egui::Context, path: &str) -> Option<egui::TextureId> {
    let mut g = pics().lock().unwrap();
    let ready: Vec<(String, Option<egui::ColorImage>)> = g.1.drain(..).collect();
    for (p, img) in ready {
        let v = match img {
            Some(img) => Pic::Ready(ctx.load_texture(format!("design:{p}"), img, egui::TextureOptions::LINEAR)),
            None => Pic::Failed,
        };
        g.0.insert(p, v);
    }
    match g.0.get(path) {
        Some(Pic::Ready(t)) => Some(t.id()),
        Some(_) => None,
        None => {
            g.0.insert(path.to_string(), Pic::Loading);
            let p = path.to_string();
            let c = ctx.clone();
            std::thread::spawn(move || {
                let img = image::open(&p).ok().map(|i| {
                    let i = if i.width() > 1920 || i.height() > 1080 { i.resize(1920, 1080, image::imageops::FilterType::Triangle) } else { i };
                    let i = i.to_rgba8();
                    egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw())
                });
                pics().lock().unwrap().1.push((p, img));
                c.request_repaint();
            });
            None
        }
    }
}

// ------------------------------------------------------------------ drawing

fn elem_rect(r: Rect, e: &Elem) -> Rect {
    Rect::from_min_size(pos2(r.left() + r.width() * e.x, r.top() + r.height() * e.y), vec2(r.width() * e.w, r.height() * e.h))
}

/// Draws all elements into the picture rectangle `r`.
pub fn draw(p: &Painter, r: Rect, elems: &[Elem], data: &[String], alpha: f32, t: f64) {
    for e in elems {
        let mut a = alpha;
        if e.blink > 0.0 {
            // soft on/off cycle
            let ph = ((t / e.blink.max(0.5) as f64) * std::f64::consts::TAU).sin() as f32;
            a *= (ph * 2.0 + 0.5).clamp(0.0, 1.0);
        }
        if a <= 0.0 {
            continue;
        }
        let er = elem_rect(r, e);
        let col = c32(e.color).gamma_multiply(a);
        let rad = e.radius * r.height();
        match e.kind {
            1 => {
                p.rect_filled(er, rad, col);
                if e.outline > 0.0 {
                    p.rect_stroke(er, rad, Stroke::new(e.outline * r.height() / 100.0, c32(e.outline_color).gamma_multiply(a)), StrokeKind::Inside);
                }
            }
            2 => {
                let c = er.center();
                let rr = er.width().min(er.height()) / 2.0;
                p.circle_filled(c, rr, col);
                if e.outline > 0.0 {
                    p.circle_stroke(c, rr, Stroke::new(e.outline * r.height() / 100.0, c32(e.outline_color).gamma_multiply(a)));
                }
            }
            3 => {
                if e.path.is_empty() {
                    p.rect_stroke(er, 0.0, Stroke::new(1.0_f32, Color32::from_gray(150).gamma_multiply(a)), StrokeKind::Inside);
                    p.text(er.center(), Align2::CENTER_CENTER, "Bild wählen", FontId::proportional((r.height() * 0.03).max(6.0)), Color32::from_gray(180).gamma_multiply(a));
                } else if let Some(tex) = picture(p.ctx(), &e.path) {
                    p.image(tex, er, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(a * e.color[3] as f32 / 255.0));
                }
            }
            _ => {
                let text = fill(&e.text, data);
                let fam = if e.mono { FontFamily::Monospace } else { FontFamily::Proportional };
                let font = FontId::new((e.size * r.height()).max(3.0), fam);
                let pc = p.with_clip_rect(er.expand(r.height() * 0.02).intersect(p.clip_rect()));
                let g = pc.layout_no_wrap(text.clone(), font.clone(), col);
                let tw = g.size().x;
                let draw_at = |pos: egui::Pos2| {
                    if e.shadow {
                        let off = vec2(1.0, 1.0) * (r.height() * 0.004).max(1.0);
                        pc.galley(pos + off, pc.layout_no_wrap(text.clone(), font.clone(), Color32::from_black_alpha((160.0 * a) as u8)), Color32::BLACK);
                    }
                    if e.outline > 0.0 {
                        let o = e.outline * r.height() / 400.0;
                        let og = pc.layout_no_wrap(text.clone(), font.clone(), c32(e.outline_color).gamma_multiply(a));
                        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-0.7, -0.7), (0.7, 0.7), (-0.7, 0.7), (0.7, -0.7)] {
                            pc.galley(pos + vec2(dx * o, dy * o), og.clone(), Color32::BLACK);
                        }
                    }
                    pc.galley(pos, g.clone(), col);
                };
                let y = er.center().y - g.size().y / 2.0;
                if e.scroll > 0.0 {
                    let gap = r.width() * 0.08;
                    let span = (tw + gap).max(1.0);
                    let off = ((t * e.scroll as f64 * r.width() as f64 * 0.08) % span as f64) as f32;
                    let mut x = er.left() - off;
                    while x < er.right() {
                        draw_at(pos2(x, y));
                        x += span;
                    }
                } else {
                    let x = match e.align {
                        1 => er.center().x - tw / 2.0,
                        2 => er.right() - tw,
                        _ => er.left(),
                    };
                    draw_at(pos2(x, y));
                }
            }
        }
    }
}

// ------------------------------------------------------------------ editor

/// Selection and mouse state of the designer window.
#[derive(Default)]
pub struct DesignerState {
    pub sel: Option<usize>,
    drag: Option<(bool, egui::Pos2, [f32; 4])>,
    pub message: Option<String>,
}

/// The designer: canvas on the left, element list and settings on the right.
pub fn designer_ui(ui: &mut egui::Ui, elems: &mut Vec<Elem>, st: &mut DesignerState, data: &[String], aspect: f32, t: f64) {
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            let w = 640.0;
            let (resp, p) = ui.allocate_painter(vec2(w, w / aspect), Sense::click_and_drag());
            let r = resp.rect;
            crate::sources::checker(&p, r);
            draw(&p, r, elems, data, 1.0, t);
            // safe area for TV screens
            p.rect_stroke(r.shrink2(vec2(r.width() * 0.05, r.height() * 0.05)), 0.0, Stroke::new(1.0_f32, Color32::from_white_alpha(40)), StrokeKind::Inside);
            if let Some(k) = st.sel.filter(|k| *k < elems.len()) {
                let er = elem_rect(r, &elems[k]);
                p.rect_stroke(er, 0.0, Stroke::new(1.5_f32, Color32::from_rgb(80, 170, 255)), StrokeKind::Outside);
                p.rect_filled(Rect::from_center_size(er.right_bottom(), vec2(10.0, 10.0)), 2.0, Color32::from_rgb(80, 170, 255));
            }
            let to_unit = |q: egui::Pos2| pos2((q.x - r.left()) / r.width(), (q.y - r.top()) / r.height());
            if resp.drag_started() || resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    // handle of the chosen element first, then the topmost element under the pointer
                    let on_handle = st.sel.filter(|k| *k < elems.len()).filter(|k| Rect::from_center_size(elem_rect(r, &elems[*k]).right_bottom(), vec2(14.0, 14.0)).contains(pos));
                    if let Some(k) = on_handle {
                        let e = &elems[k];
                        st.drag = Some((true, to_unit(pos), [e.x, e.y, e.w, e.h]));
                    } else {
                        st.sel = elems.iter().rposition(|e| elem_rect(r, e).contains(pos));
                        if let Some(k) = st.sel {
                            let e = &elems[k];
                            st.drag = Some((false, to_unit(pos), [e.x, e.y, e.w, e.h]));
                        }
                    }
                }
            }
            if resp.dragged() {
                if let (Some((resize, start, o)), Some(k), Some(pos)) = (st.drag, st.sel, resp.interact_pointer_pos()) {
                    if let Some(e) = elems.get_mut(k) {
                        let q = to_unit(pos);
                        let (dx, dy) = (q.x - start.x, q.y - start.y);
                        // snap to a 1 % grid
                        let snap = |v: f32| (v * 100.0).round() / 100.0;
                        if resize {
                            e.w = snap((o[2] + dx).max(0.01));
                            e.h = snap((o[3] + dy).max(0.01));
                        } else {
                            e.x = snap(o[0] + dx);
                            e.y = snap(o[1] + dy);
                        }
                    }
                }
            }
            if resp.drag_stopped() {
                st.drag = None;
            }
            ui.label(RichText::new("Klicken = wählen · ziehen = verschieben · blaues Eck = Größe · {1} {2} … = Zeilen aus Textdatei/Namensliste").small().weak());
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.set_width(300.0);
            ui.horizontal_wrapped(|ui| {
                for (k, name) in KINDS.iter().enumerate() {
                    if ui.button(format!("+ {name}")).clicked() {
                        let mut e = Elem { kind: k as u8, ..Default::default() };
                        match k {
                            1 => {
                                e.color = [30, 60, 120, 230];
                                e.text.clear();
                            }
                            2 => {
                                e.color = [230, 60, 60, 255];
                                e.w = 0.08;
                                e.h = 0.14;
                                e.text.clear();
                            }
                            3 => {
                                e.w = 0.2;
                                e.h = 0.2;
                                e.text.clear();
                                let _ = crate::files::file(&format!("titelbild{}", elems.len()), true, "Bild wählen", ("Bilder", &crate::sources::PICTURE_EXT));
                            }
                            _ => {}
                        }
                        elems.push(e);
                        st.sel = Some(elems.len() - 1);
                    }
                }
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("dlist").max_height(130.0).show(ui, |ui| {
                let mut action: Option<(usize, i8)> = None;
                for (k, e) in elems.iter().enumerate().rev() {
                    ui.horizontal(|ui| {
                        let label = match e.kind {
                            0 => format!("T  {}", e.text.chars().take(22).collect::<String>()),
                            3 => format!("▣  {}", std::path::Path::new(&e.path).file_name().map_or("Bild".into(), |n| n.to_string_lossy().to_string())),
                            k => format!("■  {}", KINDS[k as usize]),
                        };
                        if ui.selectable_label(st.sel == Some(k), label).clicked() {
                            st.sel = Some(k);
                        }
                        if ui.small_button("↑").on_hover_text("nach vorn").clicked() {
                            action = Some((k, 1));
                        }
                        if ui.small_button("↓").on_hover_text("nach hinten").clicked() {
                            action = Some((k, -1));
                        }
                        if ui.small_button("⧉").on_hover_text("verdoppeln").clicked() {
                            action = Some((k, 2));
                        }
                        if ui.small_button("✖").clicked() {
                            action = Some((k, 0));
                        }
                    });
                }
                if let Some((k, a)) = action {
                    match a {
                        0 => {
                            elems.remove(k);
                            st.sel = None;
                        }
                        1 if k + 1 < elems.len() => {
                            elems.swap(k, k + 1);
                            st.sel = Some(k + 1);
                        }
                        -1 if k > 0 => {
                            elems.swap(k, k - 1);
                            st.sel = Some(k - 1);
                        }
                        2 => {
                            let mut c = elems[k].clone();
                            c.x += 0.02;
                            c.y += 0.02;
                            elems.push(c);
                            st.sel = Some(elems.len() - 1);
                        }
                        _ => {}
                    }
                }
            });
            ui.separator();
            let nr = st.sel.unwrap_or(0);
            if let Some(e) = st.sel.and_then(|k| elems.get_mut(k)) {
                egui::Grid::new("dprops").num_columns(2).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                    if e.kind == 0 {
                        ui.label("Text");
                        ui.add(egui::TextEdit::singleline(&mut e.text).desired_width(200.0));
                        ui.end_row();
                        ui.label("Größe");
                        ui.add(egui::Slider::new(&mut e.size, 0.01..=0.3).show_value(false));
                        ui.end_row();
                        ui.label("Ausrichtung");
                        ui.horizontal(|ui| {
                            for (k, n) in ALIGN.iter().enumerate() {
                                ui.radio_value(&mut e.align, k as u8, *n);
                            }
                        });
                        ui.end_row();
                        ui.label("Schrift");
                        ui.checkbox(&mut e.mono, "gleich breite Zeichen");
                        ui.end_row();
                        ui.label("Schatten");
                        ui.checkbox(&mut e.shadow, "");
                        ui.end_row();
                        ui.label("Lauftext");
                        ui.add(egui::Slider::new(&mut e.scroll, 0.0..=4.0).show_value(false)).on_hover_text("0 = steht still");
                        ui.end_row();
                    }
                    if e.kind == 3 {
                        ui.label("Datei");
                        {
                            let hit = ui.button("Bild wählen …").clicked();
                            if let Some(p) = crate::files::file(&format!("titelbild{}", nr), hit, "", ("Bilder", &crate::sources::PICTURE_EXT)) {
                                e.path = p.to_string_lossy().to_string();
                            }
                        }
                        ui.end_row();
                    }
                    ui.label(if e.kind == 3 { "Deckkraft" } else { "Farbe" });
                    if e.kind == 3 {
                        ui.add(egui::Slider::new(&mut e.color[3], 0..=255).show_value(false));
                    } else {
                        let mut c = c32(e.color);
                        if ui.color_edit_button_srgba(&mut c).changed() {
                            e.color = c.to_srgba_unmultiplied();
                        }
                    }
                    ui.end_row();
                    if e.kind != 3 {
                        ui.label("Rand");
                        ui.horizontal(|ui| {
                            ui.add(egui::Slider::new(&mut e.outline, 0.0..=4.0).show_value(false));
                            let mut c = c32(e.outline_color);
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                e.outline_color = c.to_srgba_unmultiplied();
                            }
                        });
                        ui.end_row();
                    }
                    if e.kind == 1 {
                        ui.label("Ecken rund");
                        ui.add(egui::Slider::new(&mut e.radius, 0.0..=0.1).show_value(false));
                        ui.end_row();
                    }
                    ui.label("Lage (%)");
                    ui.horizontal(|ui| {
                        for (n, v) in [("x", &mut e.x), ("y", &mut e.y), ("B", &mut e.w), ("H", &mut e.h)] {
                            let mut pc = *v * 100.0;
                            if ui.add(egui::DragValue::new(&mut pc).speed(0.3).prefix(format!("{n} ")).max_decimals(1)).changed() {
                                *v = pc / 100.0;
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Pulsieren");
                    ui.add(egui::Slider::new(&mut e.blink, 0.0..=10.0).suffix(" s")).on_hover_text("0 = immer sichtbar");
                    ui.end_row();
                });
            } else {
                ui.label(RichText::new("Element anklicken oder oben hinzufügen.").weak());
            }
            ui.separator();
            ui.horizontal(|ui| {
                {
                    let hit = ui.button("Als Vorlage sichern …").clicked();
                    if let Some(p) = crate::files::save("titel_sichern", hit, "", ("TakeDeck-Titel", &["tdtitel"]), "Titel.tdtitel") {
                        st.message = Some(match serde_json::to_string_pretty(elems).map_err(|e| e.to_string()).and_then(|s| std::fs::write(&p, s).map_err(|e| e.to_string())) {
                            Ok(_) => "Vorlage gesichert".into(),
                            Err(e) => format!("Sichern fehlgeschlagen: {e}"),
                        });
                    }
                }
                {
                    let hit = ui.button("Vorlage laden …").clicked();
                    if let Some(p) = crate::files::file("titel_laden", hit, "", ("TakeDeck-Titel", &["tdtitel"])) {
                        match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str::<Vec<Elem>>(&s).map_err(|e| e.to_string())) {
                            Ok(v) => {
                                *elems = v;
                                st.sel = None;
                                st.message = Some("Vorlage geladen".into());
                            }
                            Err(e) => st.message = Some(format!("Laden fehlgeschlagen: {e}")),
                        }
                    }
                }
            });
            if let Some(m) = &st.message {
                ui.label(RichText::new(m).small());
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_and_templates() {
        let data = vec!["Anna Beispiel".to_string(), "Moderation".to_string()];
        assert_eq!(fill("{1} – {2}", &data), "Anna Beispiel – Moderation");
        assert_eq!(fill("{1}", &[]), "Vorname Nachname");
        let s = serde_json::to_string(&starter()).unwrap();
        let back: Vec<Elem> = serde_json::from_str(&s).unwrap();
        assert!(back == starter());
        // older/partial templates still load
        let partial: Vec<Elem> = serde_json::from_str(r#"[{"kind":0,"text":"Hallo"}]"#).unwrap();
        assert_eq!(partial[0].text, "Hallo");
        assert!(partial[0].size > 0.0);
    }
}
