//! "Zuschauer-Kommentare": Twitch / YouTube chat and own entries, shown as a lower third.

use super::*;
use crate::social::{Comment, Feed};

#[derive(Default)]
pub(crate) struct SocialState {
    pub show: bool,
    twitch: Option<Feed>,
    youtube: Option<Feed>,
    /// All comments (newest last) and the one on air.
    list: Vec<Comment>,
    on_air: Option<usize>,
    typed_from: String,
    typed_text: String,
    filter: String,
    channel: usize,
}

impl MixerApp {
    /// Collect new comments from the running feeds.
    pub(super) fn tick_social(&mut self) {
        for f in [&self.social.twitch, &self.social.youtube].into_iter().flatten() {
            let mut new = std::mem::take(&mut *f.comments.lock().unwrap());
            self.social.list.append(&mut new);
        }
        let len = self.social.list.len();
        if len > 2000 {
            self.social.list.drain(..len - 2000);
            self.social.on_air = None;
        }
    }

    /// Sample comments for the check picture.
    pub(super) fn demo_comments(&mut self) {
        for (f, t, o) in [("anna_k", "Toller Stream, Grüße aus Köln!", "Twitch"), ("Bernd B.", "Wann kommt der zweite Teil?", "YouTube"), ("Moderation", "Frage aus dem Saal: Wie lange dauert der Umbau?", "Eingabe")] {
            self.social.list.push(Comment { from: f.into(), text: t.into(), origin: o, time: "19:30:12".into() });
        }
        self.show_comment(1);
    }

    /// The lower third used for comments (made when missing).
    fn comment_title(&mut self) -> u32 {
        if let Some(i) = self.inputs.iter().find(|i| i.name == "Kommentar" && matches!(i.kind, SourceKind::Title { .. })) {
            return i.id;
        }
        self.add(Input::new(0, "Kommentar", SourceKind::Title { text: String::new(), sub: String::new(), bg: [90, 30, 110], fg: [255, 255, 255], lower_third: true }))
    }

    fn show_comment(&mut self, k: usize) {
        let Some(c) = self.social.list.get(k).cloned() else { return };
        let id = self.comment_title();
        if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
            if let SourceKind::Title { text, sub, .. } = &mut i.kind {
                *text = c.from.clone();
                *sub = c.text.clone();
            }
        }
        let ch = self.social.channel.min(7);
        if self.overlays[ch].id != Some(id) {
            self.set_overlay(ch, Some(id));
        }
        self.social.on_air = Some(k);
    }

    pub(super) fn ui_social(&mut self, ctx: &egui::Context) {
        if !self.social.show {
            return;
        }
        let mut open = true;
        let mut show: Option<usize> = None;
        let mut hide = false;
        let mut connect_tw = false;
        let mut connect_yt = false;
        egui::Window::new("Zuschauer-Kommentare").open(&mut open).collapsible(false).resizable(true).default_width(640.0).show(ctx, |ui| {
            ui.set_min_width(640.0);
            Frame::new().fill(card()).corner_radius(8).inner_margin(Margin::same(8)).show(ui, |ui| {
                egui::Grid::new("soc").num_columns(3).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                    ui.label("Twitch-Kanal");
                    ui.add_sized([220.0, 20.0], egui::TextEdit::singleline(&mut self.settings.social_twitch).hint_text("kanalname"));
                    ui.horizontal(|ui| {
                        let on = self.social.twitch.is_some();
                        if ui.button(if on { "Trennen" } else { "Verbinden" }).clicked() {
                            connect_tw = true;
                        }
                        if let Some(f) = &self.social.twitch {
                            ui.label(RichText::new(f.state.lock().unwrap().clone()).small());
                        } else {
                            ui.label(RichText::new("ohne Konto, nur lesen").small().color(Color32::from_gray(150)));
                        }
                    });
                    ui.end_row();
                    ui.label("YouTube-Live");
                    ui.add_sized([220.0, 20.0], egui::TextEdit::singleline(&mut self.settings.social_yt_video).hint_text("Link oder Video-ID der Sendung"));
                    ui.horizontal(|ui| {
                        let on = self.social.youtube.is_some();
                        if ui.button(if on { "Trennen" } else { "Verbinden" }).clicked() {
                            connect_yt = true;
                        }
                        if let Some(f) = &self.social.youtube {
                            ui.label(RichText::new(f.state.lock().unwrap().clone()).small());
                        }
                    });
                    ui.end_row();
                    ui.label("YouTube-Schlüssel");
                    ui.add_sized([220.0, 20.0], egui::TextEdit::singleline(&mut self.settings.social_yt_key).password(true).hint_text("API-Schlüssel (Google Cloud)"));
                    ui.label(RichText::new("kostenlos in der Google-Cloud-Konsole: „YouTube Data API v3“").small().color(Color32::from_gray(150)));
                    ui.end_row();
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Eigener Eintrag");
                ui.add(egui::TextEdit::singleline(&mut self.social.typed_from).desired_width(110.0).hint_text("Name"));
                ui.add(egui::TextEdit::singleline(&mut self.social.typed_text).desired_width(280.0).hint_text("Frage oder Kommentar"));
                if ui.button("Hinzufügen").clicked() && !self.social.typed_text.trim().is_empty() {
                    let from = if self.social.typed_from.trim().is_empty() { "Zuschauer".to_string() } else { self.social.typed_from.trim().to_string() };
                    self.social.list.push(Comment { from, text: self.social.typed_text.trim().to_string(), origin: "Eingabe", time: chrono::Local::now().format("%H:%M:%S").to_string() });
                    self.social.typed_text.clear();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Suchen");
                ui.add(egui::TextEdit::singleline(&mut self.social.filter).desired_width(160.0));
                ui.label("Einblenden auf");
                egui::ComboBox::from_id_salt("soc_ch").selected_text(format!("Einblendung {}", self.social.channel + 1)).show_ui(ui, |ui| {
                    for k in 0..8 {
                        ui.selectable_value(&mut self.social.channel, k, format!("Einblendung {}", k + 1));
                    }
                });
                if self.social.on_air.is_some() && ui.add(pill_button("Ausblenden", RED)).clicked() {
                    hide = true;
                }
            });
            ui.add_space(4.0);
            let filter = self.social.filter.to_lowercase();
            egui::ScrollArea::vertical().max_height(320.0).stick_to_bottom(true).show(ui, |ui| {
                if self.social.list.is_empty() {
                    ui.label(RichText::new("Noch keine Kommentare.").color(Color32::from_gray(150)));
                }
                for (k, c) in self.social.list.iter().enumerate() {
                    if !filter.is_empty() && !c.text.to_lowercase().contains(&filter) && !c.from.to_lowercase().contains(&filter) {
                        continue;
                    }
                    let air = self.social.on_air == Some(k);
                    Frame::new().fill(if air { Color32::from_rgb(70, 30, 80) } else { Color32::from_gray(34) }).corner_radius(6).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&c.time).small().color(Color32::from_gray(140)));
                            ui.label(RichText::new(c.origin).small().color(match c.origin {
                                "Twitch" => Color32::from_rgb(170, 130, 255),
                                "YouTube" => Color32::from_rgb(255, 110, 110),
                                _ => Color32::from_gray(170),
                            }));
                            ui.label(RichText::new(&c.from).strong());
                            ui.label(&c.text);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button(if air { "auf Sendung" } else { "Einblenden" }).clicked() {
                                    show = Some(k);
                                }
                            });
                        });
                    });
                }
            });
        });
        if connect_tw {
            self.social.twitch = if self.social.twitch.is_some() || self.settings.social_twitch.trim().is_empty() { None } else { Some(Feed::twitch(&self.settings.social_twitch)) };
        }
        if connect_yt {
            self.social.youtube = if self.social.youtube.is_some() {
                None
            } else if self.settings.social_yt_key.trim().is_empty() || self.settings.social_yt_video.trim().is_empty() {
                self.say("Für YouTube bitte Link der Sendung und API-Schlüssel eintragen.");
                None
            } else {
                Some(Feed::youtube(&self.settings.social_yt_key, &self.settings.social_yt_video))
            };
        }
        if let Some(k) = show {
            self.show_comment(k);
        }
        if hide {
            let ch = self.social.channel.min(7);
            self.set_overlay(ch, None);
            self.social.on_air = None;
        }
        if !open {
            self.social.show = false;
            if self.screenshot.is_none() {
                let _ = self.settings.save();
            }
        }
    }
}
