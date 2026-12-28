//! Windows for updates and error reports.

use super::*;
use crate::update::{State, Updater};

#[derive(Default)]
pub(crate) struct Service {
    pub show_update: bool,
    pub show_report: bool,
    pub updater: Updater,
    pub asked_at_start: bool,
    /// What is known about the last run if it ended badly.
    pub crash: Option<String>,
    /// The hint about it at the start is still open.
    pub crash_hint: bool,
    pub story: String,
    /// What the last click in the report window did.
    pub done: String,
}

impl MixerApp {
    fn is_live(&self) -> bool {
        self.recording.is_some() || self.stream != StreamState::Off || self.single_rec.is_some()
    }

    /// Asks once after the start, if the user wants that.
    pub(super) fn sync_service(&mut self) {
        let trying = std::env::var("TAKEDECK_CONFIG_DIR").is_ok() && std::env::var("TAKEDECK_UPDATE_URL").is_err();
        if !self.service.asked_at_start && self.now > 8.0 {
            self.service.asked_at_start = true;
            if self.settings.update_check && !self.still() && !trying {
                self.service.updater.ask(true);
            }
        }
    }

    pub(super) fn open_update(&mut self) {
        self.service.show_update = true;
        if !matches!(self.service.updater.get(), State::Found(_) | State::Ready(..)) {
            self.service.updater.ask(false);
        }
    }

    pub(super) fn open_report(&mut self) {
        self.service.show_report = true;
        self.service.crash_hint = false;
        self.service.done.clear();
        self.start_diag();
    }

    /// Small button in the menu bar when there is something new.
    pub(super) fn ui_update_button(&mut self, ui: &mut egui::Ui) {
        let text = match self.service.updater.get() {
            State::Found(r) => format!("Neu: Version {}", r.version),
            State::Loading(r, n, _) => format!("Update lädt {:.0} %", n as f32 / r.size.max(1) as f32 * 100.0),
            State::Ready(..) => "Update bereit".to_string(),
            _ => return,
        };
        if ui.add(small_button(&text, ACCENT, 90.0)).on_hover_text("Zeigt, was neu ist. Installiert wird erst nach Deinem Klick.").clicked() {
            self.service.show_update = true;
        }
    }

    pub(super) fn ui_service(&mut self, ctx: &egui::Context) {
        self.sync_service();
        self.ui_update(ctx);
        self.ui_report(ctx);
        if self.service.crash_hint {
            let (mut look, mut away) = (false, false);
            egui::Window::new("TakeDeck wurde zuletzt nicht normal beendet").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label("War das ein Absturz, hilft ein Fehlerbericht, die Ursache zu finden. Du siehst ihn vorher ganz und entscheidest dann.");
                ui.label(RichText::new("Nach einem Stromausfall oder erzwungenem Beenden ist kein Bericht nötig.").small().color(Color32::from_gray(160)));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    look = ui.add(pill_button("Bericht ansehen …", ACCENT)).clicked();
                    away = ui.add(pill_button("Nicht nötig", BTN)).clicked();
                });
            });
            if look {
                self.open_report();
            }
            if away {
                self.service.crash_hint = false;
                self.service.crash = None;
            }
        }
    }

    fn ui_update(&mut self, ctx: &egui::Context) {
        if !self.service.show_update {
            return;
        }
        let state = self.service.updater.get();
        let live = self.is_live();
        let mut open = true;
        let (mut again, mut load, mut stop, mut go, mut page) = (false, None, false, None, false);
        let mut auto = self.settings.update_check;
        egui::Window::new("Updates").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(format!("Installiert: Version {}", env!("CARGO_PKG_VERSION")));
            ui.add_space(6.0);
            let news = |ui: &mut egui::Ui, r: &crate::update::Release| {
                ui.label(RichText::new(format!("Version {} ist da", r.version)).size(18.0).strong().color(Color32::from_rgb(120, 180, 255)));
                let lines = crate::update::news(&r.notes);
                if !lines.is_empty() {
                    egui::ScrollArea::vertical().max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                        use crate::update::Line;
                        for (i, l) in lines.iter().enumerate() {
                            match l {
                                Line::Head(t) => {
                                    if i > 0 {
                                        ui.add_space(6.0);
                                    }
                                    ui.label(RichText::new(t).strong());
                                }
                                Line::Point(t) => {
                                    ui.horizontal_top(|ui| {
                                        ui.label("•");
                                        ui.add(egui::Label::new(t).wrap());
                                    });
                                }
                                Line::Text(t) => {
                                    ui.label(t);
                                }
                            }
                        }
                    });
                }
                ui.add_space(6.0);
            };
            match &state {
                State::Idle | State::Asking => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label("Fragt bei GitHub nach der neuesten Version …");
                    });
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
                State::Newest => {
                    ui.colored_label(Color32::from_rgb(110, 210, 140), "✔ Das ist die neueste Version.");
                    again = ui.add(pill_button("Noch einmal prüfen", BTN)).clicked();
                }
                State::Found(r) => {
                    news(ui, r);
                    ui.horizontal(|ui| {
                        if r.url.is_empty() {
                            page = ui.add(pill_button("Download-Seite öffnen", ACCENT)).clicked();
                        } else if ui.add(pill_button(&format!("Herunterladen ({:.0} MB)", r.size as f64 / 1e6), ACCENT)).clicked() {
                            load = Some(r.clone());
                        }
                        if ui.add(pill_button("Später", BTN)).clicked() {
                            self.service.show_update = false;
                        }
                    });
                    if live && self.stream != StreamState::Off {
                        ui.colored_label(ORANGE, "Der Livestream läuft: Das Herunterladen braucht dieselbe Internetleitung.");
                    }
                }
                State::Loading(r, n, since) => {
                    news(ui, r);
                    let secs = since.elapsed().as_secs_f64().max(0.1);
                    let speed = *n as f64 / secs;
                    let left = if *n > 0 { format!(" · noch etwa {:.0} s", (r.size.saturating_sub(*n)) as f64 / speed) } else { String::new() };
                    ui.add(egui::ProgressBar::new(*n as f32 / r.size.max(1) as f32).show_percentage());
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label(format!("{:.1} von {:.1} MB · {:.1} MB/s{left}", *n as f64 / 1e6, r.size as f64 / 1e6, speed / 1e6));
                        stop = ui.add(small_button("Abbrechen", BTN, 80.0)).clicked();
                    });
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
                State::Ready(r, file) => {
                    news(ui, r);
                    ui.label("Geladen und geprüft. Zum Installieren wird TakeDeck beendet und danach von selbst wieder geöffnet. Das Projekt wird vorher gesichert.");
                    ui.add_space(4.0);
                    if live {
                        ui.colored_label(ORANGE, "Aufnahme oder Livestream laufen noch. Installiert wird erst, wenn sie beendet sind.");
                    }
                    ui.horizontal(|ui| {
                        if ui.add(pill_button("Jetzt installieren", if live { BTN } else { ACCENT })).clicked() {
                            go = Some(file.clone());
                        }
                        if ui.add(pill_button("Später", BTN)).clicked() {
                            self.service.show_update = false;
                        }
                    });
                }
                State::Failed(e) => {
                    ui.colored_label(Color32::from_rgb(240, 130, 130), e);
                    ui.horizontal(|ui| {
                        again = ui.add(pill_button("Noch einmal", ACCENT)).clicked();
                        page = ui.add(pill_button("Download-Seite öffnen", BTN)).clicked();
                    });
                }
            }
            ui.add_space(8.0);
            ui.separator();
            ui.checkbox(&mut auto, "Beim Start nachsehen, ob es eine neue Version gibt").on_hover_text("Fragt nur bei GitHub nach. Es werden keine Angaben über Dich oder Deine Projekte gesendet.");
        });
        if auto != self.settings.update_check {
            self.settings.update_check = auto;
            if let Err(e) = self.settings.save() {
                self.say(e);
            }
        }
        if again {
            self.service.updater.ask(false);
        }
        if let Some(r) = load {
            self.service.updater.load(r);
        }
        if stop {
            self.service.updater.cancel();
        }
        if page {
            crate::report::open_page(crate::update::PAGE);
        }
        if let Some(file) = go {
            if live {
                self.say("Erst Aufnahme und Livestream beenden, dann lässt sich das Update installieren.");
            } else {
                self.install_update(ctx, &file);
            }
        }
        if !open {
            self.service.show_update = false;
        }
    }

    fn install_update(&mut self, ctx: &egui::Context, file: &std::path::Path) {
        if let Err(e) = self.save_backup() {
            self.say(format!("Das Projekt ließ sich nicht sichern, deshalb wurde nichts installiert: {e}"));
            return;
        }
        match std::process::Command::new(file).arg("--update").spawn() {
            Ok(_) => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => self.say(format!("Das Setup ließ sich nicht starten: {e}. Es liegt hier: {}", file.display())),
        }
    }

    fn ui_report(&mut self, ctx: &egui::Context) {
        if !self.service.show_report {
            return;
        }
        let system = self.tools.diag.as_ref().and_then(|d| d.lock().unwrap().clone());
        let mut text = crate::report::text(&self.service.story, system.as_deref(), self.service.crash.as_deref());
        let mut open = true;
        let mut close = false;
        let mut save = false;
        egui::Window::new("Fehler melden").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.label("Was ist passiert? Was hast Du davor gemacht?");
            ui.add(egui::TextEdit::multiline(&mut self.service.story).desired_rows(3).desired_width(f32::INFINITY).hint_text("z. B. Beim Klick auf „Aufnahme“ blieb das Bild stehen."));
            ui.add_space(6.0);
            ui.label(RichText::new("Das steht im Bericht").strong());
            ui.label(RichText::new("Enthält: Version, Angaben zum Rechner, letzte Meldungen, Fehlerprotokoll. Enthält nicht: Namen, Ordner, Adressen, Kennwörter, Projekte, Bilder oder Ton. Entfernte Stellen sind als [Pfad], [Adresse] usw. zu sehen.").small().color(Color32::from_gray(170)));
            egui::ScrollArea::vertical().id_salt("bericht").max_height(230.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut text.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
            });
            if system.is_none() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label("Rechner wird untersucht …");
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(system.is_some(), pill_button("Bei GitHub senden …", ACCENT)).on_hover_text("Kopiert den Bericht und öffnet im Browser die Seite für Fehlerberichte. Dort einfügen und absenden.").on_disabled_hover_text("Gleich bereit – der Rechner wird noch untersucht").clicked() {
                    ctx.copy_text(std::mem::take(&mut text));
                    crate::report::open_page(&crate::report::issue_url(&self.service.story));
                    self.service.done = "Der Browser öffnet sich. Dort in das Textfeld klicken, Strg+V drücken und absenden.".into();
                }
                if ui.add(pill_button("Kopieren", BTN)).clicked() {
                    ctx.copy_text(text.clone());
                    self.service.done = "✔ Der Bericht liegt in der Zwischenablage.".into();
                }
                save = ui.add(pill_button("Als Datei speichern …", BTN)).clicked();
                close = ui.add(pill_button("Schließen", BTN)).clicked();
            });
            if self.service.done.is_empty() {
                ui.label(RichText::new("Berichte bei GitHub sind öffentlich lesbar; zum Absenden ist dort ein kostenloses Konto nötig.").small().color(Color32::from_gray(170)));
            } else {
                ui.colored_label(Color32::from_rgb(110, 210, 140), &self.service.done);
            }
        });
        if let Some(p) = crate::files::save("fehlerbericht", save, "Fehlerbericht speichern", ("Text", &["txt"]), "TakeDeck-Fehlerbericht.txt") {
            self.service.done = match std::fs::write(&p, text.replace('\n', "\r\n")) {
                Ok(()) => format!("✔ Gespeichert: {}", p.display()),
                Err(e) => format!("Speichern ging nicht: {e}. Bitte einen anderen Ordner wählen."),
            };
        }
        if !open || close {
            self.service.show_report = false;
        }
    }
}
