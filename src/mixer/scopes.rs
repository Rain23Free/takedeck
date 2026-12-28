//! Measuring instruments for the broadcast picture (waveform, colour parade, vector scope,
//! histogram) and the loudness of the sum.

use super::*;

const W: usize = 480;
const H: usize = 270;
/// Size of the drawn instruments.
const SW: usize = 480;
const SH: usize = 256;

pub(super) struct Scopes {
    pub(super) show: bool,
    /// 0 waveform, 1 parade, 2 vector scope, 3 histogram.
    kind: usize,
    /// 0 broadcast, 1 preview.
    what: usize,
    tex: Option<egui::TextureHandle>,
    last: Option<std::sync::Arc<Vec<u8>>>,
}

impl Default for Scopes {
    fn default() -> Self {
        Scopes { show: false, kind: 0, what: 0, tex: None, last: None }
    }
}

const KINDS: [&str; 4] = ["Helligkeit", "Rot · Grün · Blau", "Farbkreis", "Verteilung"];

fn luma(p: &[u8]) -> f32 {
    p[0] as f32 * 0.2126 + p[1] as f32 * 0.7152 + p[2] as f32 * 0.0722
}

/// Draws an instrument from a W×H RGBA picture.
fn draw(px: &[u8], kind: usize) -> egui::ColorImage {
    let mut n = vec![[0u32; 3]; SW * SH];
    let mut add = |x: usize, v: f32, c: [u32; 3]| {
        let y = SH - 1 - (v.clamp(0.0, 255.0) as usize).min(SH - 1);
        let e = &mut n[y * SW + x.min(SW - 1)];
        for k in 0..3 {
            e[k] += c[k];
        }
    };
    let mut hist = [[0u32; 256]; 4];
    for (i, p) in px.chunks_exact(4).enumerate() {
        let x = i % W;
        match kind {
            0 => add(x * SW / W, luma(p), [14, 34, 16]),
            1 => {
                for c in 0..3 {
                    let mut col = [6, 6, 6];
                    col[c] = 40;
                    add(c * SW / 3 + x * (SW / 3 - 6) / W + 3, p[c] as f32, col);
                }
            }
            2 => {
                let y = luma(p);
                let (cb, cr) = ((p[2] as f32 - y) / 1.8556, (p[0] as f32 - y) / 1.5748);
                add((SW as f32 / 2.0 + cb) as usize, 128.0 + cr, [p[0] as u32 / 6 + 8, p[1] as u32 / 6 + 8, p[2] as u32 / 6 + 8]);
            }
            _ => {
                for c in 0..3 {
                    hist[c][p[c] as usize] += 1;
                }
                hist[3][luma(p) as usize & 255] += 1;
            }
        }
    }
    if kind == 3 {
        // ignore the largest peaks (pure black / white areas) for the scale
        let mut all: Vec<u32> = hist.iter().flatten().copied().collect();
        all.sort_unstable();
        let top = all[all.len() - 12].max(1) as f32;
        for x in 0..SW {
            let v = x * 256 / SW;
            for (c, h) in hist.iter().enumerate() {
                let height = ((h[v] as f32 / top).min(1.0) * (SH - 1) as f32) as usize;
                for y in 0..height {
                    let e = &mut n[(SH - 1 - y) * SW + x];
                    match c {
                        3 => e.iter_mut().for_each(|v| *v += 45),
                        c => e[c] += 110,
                    }
                }
            }
        }
    }
    let raw: Vec<u8> = n.iter().flat_map(|c| [c[0].min(255) as u8, c[1].min(255) as u8, c[2].min(255) as u8, 255]).collect();
    egui::ColorImage::from_rgba_unmultiplied([SW, SH], &raw)
}

impl MixerApp {
    pub(super) fn scope_key(&self) -> Option<OffKey> {
        self.scopes.show.then_some((if self.scopes.what == 1 { OffWhat::Preview } else { OffWhat::Program(0xFFFF) }, W as u32, H as u32, false))
    }

    pub(super) fn ui_scopes(&mut self, ctx: &egui::Context) {
        if !self.scopes.show {
            return;
        }
        let pic = self.scope_key().and_then(|k| self.off_jobs.get(&k)).and_then(|s| s.lock().unwrap().clone());
        let mut again = false;
        let mut open = true;
        let mut reset = false;
        let loud = self.audio.loudness();
        egui::Window::new("Messgeräte").open(&mut open).collapsible(false).resizable(false).default_width(500.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (k, n) in KINDS.iter().enumerate() {
                    again |= ui.selectable_value(&mut self.scopes.kind, k, *n).clicked();
                }
                ui.separator();
                for (k, n) in ["Sendung", "Vorschau"].iter().enumerate() {
                    again |= ui.selectable_value(&mut self.scopes.what, k, *n).clicked();
                }
            });
            if let Some(p) = pic.filter(|p| p.len() == W * H * 4) {
                if again || !self.scopes.last.as_ref().is_some_and(|l| std::sync::Arc::ptr_eq(l, &p)) {
                    let img = draw(&p, self.scopes.kind);
                    match &mut self.scopes.tex {
                        Some(t) => media::show_on(t, img),
                        None => self.scopes.tex = Some(ctx.load_texture("messgeraet", img, media::TEX)),
                    }
                    self.scopes.last = Some(p);
                }
            }
            let (r, _) = ui.allocate_exact_size(vec2(SW as f32, SH as f32), Sense::hover());
            let p = ui.painter_at(r);
            p.rect_filled(r, 4.0, Color32::BLACK);
            match &self.scopes.tex {
                Some(t) => {
                    p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    p.text(r.center(), egui::Align2::CENTER_CENTER, "Bild wird geholt …", FontId::proportional(14.0), Color32::GRAY);
                }
            }
            let thin = Stroke::new(1.0_f32, Color32::from_white_alpha(38));
            let small = FontId::proportional(10.0);
            match self.scopes.kind {
                0 | 1 => {
                    for v in [0, 25, 50, 75, 100] {
                        let y = r.bottom() - r.height() * v as f32 / 100.0;
                        p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], thin);
                        p.text(pos2(r.left() + 2.0, y.clamp(r.top() + 11.0, r.bottom()) - 1.0), egui::Align2::LEFT_BOTTOM, format!("{v} %"), small.clone(), Color32::GRAY);
                    }
                }
                2 => {
                    p.circle_stroke(r.center(), 112.0, thin);
                    p.circle_stroke(r.center(), 56.0, thin);
                    p.line_segment([r.center_top(), r.center_bottom()], thin);
                    p.line_segment([r.center() - vec2(128.0, 0.0), r.center() + vec2(128.0, 0.0)], thin);
                    // where 75 % colour bars must lie, and the direction of skin
                    for (n, c) in [("R", [191.0f32, 0.0, 0.0]), ("G", [0.0, 191.0, 0.0]), ("B", [0.0, 0.0, 191.0]), ("Ge", [191.0, 191.0, 0.0]), ("Cy", [0.0, 191.0, 191.0]), ("Mg", [191.0, 0.0, 191.0])] {
                        let y = c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722;
                        let q = r.center() + vec2((c[2] - y) / 1.8556, -(c[0] - y) / 1.5748);
                        p.rect_stroke(Rect::from_center_size(q, vec2(12.0, 12.0)), 0.0, thin, egui::StrokeKind::Middle);
                        p.text(q + vec2(9.0, 0.0), egui::Align2::LEFT_CENTER, n, small.clone(), Color32::GRAY);
                    }
                    let a = 123f32.to_radians();
                    p.line_segment([r.center(), r.center() + vec2(a.cos(), -a.sin()) * 112.0], Stroke::new(1.0_f32, Color32::from_rgb(200, 150, 110)));
                }
                _ => {}
            }
            ui.add_space(8.0);
            ui.separator();
            ui.label(RichText::new("Lautheit der Summe (EBU R 128)").strong());
            let show = |v: f32| if v <= -69.0 { "–".to_string() } else { format!("{v:.1}") };
            ui.horizontal(|ui| {
                for (t, v, tip) in [
                    ("Jetzt", loud.momentary, "Mittel der letzten 0,4 Sekunden"),
                    ("Kurz", loud.short, "Mittel der letzten 3 Sekunden"),
                    ("Gesamt", loud.whole, "Mittel seit dem Zurücksetzen, leise Stellen zählen nicht mit"),
                ] {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(t).small().color(Color32::GRAY));
                        let c = if t == "Gesamt" && v > -69.0 && (v + self.loud_target()).abs() <= 1.0 { Color32::from_rgb(110, 210, 140) } else { Color32::WHITE };
                        ui.label(RichText::new(format!("{} LUFS", show(v))).size(18.0).strong().color(c)).on_hover_text(tip);
                    });
                    ui.add_space(14.0);
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new("Spitze").small().color(Color32::GRAY));
                    let c = if loud.peak > -1.0 { Color32::from_rgb(240, 110, 100) } else { Color32::WHITE };
                    ui.label(RichText::new(format!("{} dB", show(loud.peak))).size(18.0).strong().color(c)).on_hover_text("Lautester Punkt seit dem Zurücksetzen; über −1 dB kann es verzerren");
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(pill_button("Zurücksetzen", BTN)).clicked() {
                        reset = true;
                    }
                });
            });
            ui.label(RichText::new("Ziele: Fernsehen −23 LUFS · YouTube und Livestream etwa −14 LUFS").small().color(Color32::GRAY));
        });
        if reset {
            self.audio.reset_loudness();
        }
        self.scopes.show = open;
        if !open {
            self.scopes.last = None;
            self.scopes.tex = None;
        }
    }

    fn loud_target(&self) -> f32 {
        // livestream: −14, otherwise the broadcast value
        if self.stream != StreamState::Off { 14.0 } else { 23.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instruments_show_the_right_place() {
        let grey = [128u8, 128, 128, 255].repeat(W * H);
        let img = draw(&grey, 0);
        let row = |y: usize| img.pixels[y * SW + 100];
        assert!(row(SH - 1 - 128).g() > 200 && row(20) == Color32::BLACK);
        // grey lies in the middle of the colour circle, red to the upper left
        let img = draw(&grey, 2);
        assert!(img.pixels[(SH - 1 - 128) * SW + SW / 2].r() > 200);
        let img = draw(&[255u8, 0, 0, 255].repeat(W * H), 2);
        let at = img.pixels.iter().position(|p| p.r() > 200).unwrap();
        assert!(at / SW < 30 && at % SW < SW / 2);
    }
}
