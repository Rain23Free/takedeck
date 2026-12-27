//! Data sources window and the work behind it: loading, stepping through rows,
//! filling titles with the chosen row.

use super::*;
use crate::datasrc::{self, DataSource, Table};

#[derive(Default)]
pub(crate) struct DataState {
    pub show: bool,
    pub sel: usize,
    tables: Vec<Option<Table>>,
    errors: Vec<String>,
    rx: Vec<Option<Receiver<Result<Table, String>>>>,
    last_step: Vec<f64>,
    last_load: Vec<f64>,
}

impl MixerApp {
    fn data_fit(&mut self) {
        let n = self.data_sources.len();
        let d = &mut self.data;
        d.tables.resize(n, None);
        d.errors.resize(n, String::new());
        d.rx.resize_with(n, || None);
        d.last_step.resize(n, 0.0);
        d.last_load.resize(n, f64::MIN);
    }

    pub(super) fn data_reload(&mut self, k: usize) {
        self.data_fit();
        if k >= self.data_sources.len() || self.data.rx[k].is_some() {
            return;
        }
        let src = self.data_sources[k].clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(datasrc::load(&src));
        });
        self.data.rx[k] = Some(rx);
        self.data.last_load[k] = self.now;
    }

    /// Step source `k` by `d` rows (or to row `to`).
    pub(super) fn data_step(&mut self, k: usize, d: i64, to: Option<usize>) {
        self.data_fit();
        let Some(src) = self.data_sources.get_mut(k) else { return };
        let len = self.data.tables[k].as_ref().map_or(0, |t| t.rows.len());
        if len == 0 {
            return;
        }
        let next = match to {
            Some(r) => r.min(len - 1) as i64,
            None => src.row as i64 + d,
        };
        src.row = if next < 0 {
            if src.looping { len - 1 } else { 0 }
        } else if next as usize >= len {
            if src.looping { 0 } else { len - 1 }
        } else {
            next as usize
        };
        self.data.last_step[k] = self.now;
    }

    /// Every frame: load, step on, fill the linked sources.
    pub(super) fn tick_data(&mut self) {
        if self.data_sources.is_empty() {
            return;
        }
        self.data_fit();
        for k in 0..self.data_sources.len() {
            if let Some(rx) = &self.data.rx[k] {
                if let Ok(res) = rx.try_recv() {
                    self.data.rx[k] = None;
                    match res {
                        Ok(t) => {
                            self.data.errors[k].clear();
                            self.data.tables[k] = Some(t);
                        }
                        Err(e) => self.data.errors[k] = e,
                    }
                }
            }
            let s = &self.data_sources[k];
            let never = self.data.tables[k].is_none() && self.data.errors[k].is_empty();
            let due = s.reload_secs > 0.0 && self.now - self.data.last_load[k] >= s.reload_secs.max(1.0) as f64;
            if (never || due) && self.data.rx[k].is_none() && !s.path.trim().is_empty() {
                self.data_reload(k);
            }
            let s = &self.data_sources[k];
            if s.auto_secs > 0.0 && self.now - self.data.last_step[k] >= s.auto_secs.max(0.5) as f64 {
                self.data_step(k, 1, None);
            }
        }
        // fill linked titles
        let values: Vec<Option<Vec<String>>> = self
            .data_sources
            .iter()
            .enumerate()
            .map(|(k, s)| self.data.tables[k].as_ref().and_then(|t| t.rows.get(s.row.min(t.rows.len().saturating_sub(1))).cloned()))
            .collect();
        for inp in &mut self.inputs {
            let l = &inp.data;
            if l.source == 0 {
                continue;
            }
            let Some(Some(row)) = values.get(l.source - 1) else { continue };
            let pick = |c: usize| if c == 0 { None } else { Some(row.get(c - 1).cloned().unwrap_or_default()) };
            let (a, b) = (pick(l.col1), pick(l.col2));
            match &mut inp.kind {
                SourceKind::Title { text, sub, .. } => {
                    if let Some(a) = a {
                        if *text != a {
                            *text = a;
                        }
                    }
                    if let Some(b) = b {
                        if *sub != b {
                            *sub = b;
                        }
                    }
                }
                SourceKind::Ticker { text, .. } => {
                    if let Some(a) = a {
                        if *text != a {
                            *text = a;
                        }
                    }
                }
                SourceKind::Design { data, .. } => {
                    // all columns of the row become the placeholders {1}, {2} …
                    if *data != *row {
                        *data = row.clone();
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn ui_data_window(&mut self, ctx: &egui::Context) {
        if !self.data.show {
            return;
        }
        self.data_fit();
        let mut open = true;
        let mut reload = None;
        let mut step: Option<(usize, i64, Option<usize>)> = None;
        let mut remove = None;
        egui::Window::new("Datenquellen").open(&mut open).collapsible(false).resizable(true).default_width(760.0).show(ctx, |ui| {
            ui.label(
                RichText::new("Tabellen aus Excel, CSV, Text, JSON oder RSS/XML – auch als Internet-Adresse (z. B. Google-Tabelle als CSV). Titel zeigen die gewählte Zeile.")
                    .small()
                    .color(Color32::from_gray(160)),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let names: Vec<String> = self.data_sources.iter().map(|d| d.name.clone()).collect();
                for (k, n) in names.iter().enumerate() {
                    let busy = self.data.rx[k].is_some();
                    let txt = if busy { format!("{n} …") } else { n.clone() };
                    if ui.selectable_label(self.data.sel == k, txt).clicked() {
                        self.data.sel = k;
                    }
                }
                ui.menu_button("+ Neue Datenquelle", |ui| {
                    if ui.button("Datei …").clicked() {
                        if let Some(f) = rfd::FileDialog::new()
                            .add_filter("Tabellen und Listen", &["xlsx", "xlsm", "xls", "ods", "csv", "tsv", "txt", "json", "xml", "rss"])
                            .pick_file()
                        {
                            let name = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                            self.data_sources.push(DataSource { name, path: f.to_string_lossy().to_string(), ..Default::default() });
                            self.data.sel = self.data_sources.len() - 1;
                        }
                        ui.close();
                    }
                    if ui.button("Internet-Adresse").clicked() {
                        self.data_sources.push(DataSource { name: format!("Datenquelle {}", self.data_sources.len() + 1), ..Default::default() });
                        self.data.sel = self.data_sources.len() - 1;
                        ui.close();
                    }
                });
            });
            self.data_fit();
            ui.separator();
            let k = self.data.sel;
            if k >= self.data_sources.len() {
                ui.label(RichText::new("Noch keine Datenquelle – oben eine hinzufügen.").color(Color32::from_gray(150)));
                return;
            }
            let busy = self.data.rx[k].is_some();
            let err = self.data.errors[k].clone();
            {
                let s = &mut self.data_sources[k];
                egui::Grid::new("dsrc").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(240.0));
                    ui.end_row();
                    ui.label("Datei / Adresse");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut s.path).desired_width(420.0).hint_text("C:\\…\\liste.xlsx  oder  https://…"));
                        if ui.button("Neu laden").clicked() {
                            reload = Some(k);
                        }
                    });
                    ui.end_row();
                    if s.path.to_lowercase().contains(".xls") || s.path.to_lowercase().ends_with(".ods") {
                        ui.label("Tabellenblatt");
                        ui.add(egui::DragValue::new(&mut s.sheet).range(0..=50).custom_formatter(|v, _| format!("{}", v as usize + 1)));
                        ui.end_row();
                    }
                    ui.label("Weiterschalten");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.auto_secs).range(0.0..=3600.0).speed(0.5).custom_formatter(|v, _| if v < 0.05 { "von Hand".into() } else { format!("alle {v:.0} s") }));
                        ui.checkbox(&mut s.looping, "nach der letzten Zeile von vorn");
                    });
                    ui.end_row();
                    ui.label("Neu einlesen");
                    ui.add(egui::DragValue::new(&mut s.reload_secs).range(0.0..=3600.0).speed(0.5).custom_formatter(|v, _| if v < 0.05 { "nur von Hand".into() } else { format!("alle {v:.0} s") }))
                        .on_hover_text("Für Daten, die sich während der Sendung ändern (Spielstand, Nachrichten)");
                    ui.end_row();
                });
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label("wird geladen …");
                });
            }
            if !err.is_empty() {
                ui.colored_label(Color32::from_rgb(240, 140, 120), err);
            }
            ui.horizontal(|ui| {
                let row = self.data_sources[k].row;
                let len = self.data.tables[k].as_ref().map_or(0, |t| t.rows.len());
                if ui.add(pill_button("◀ Zeile", BTN)).clicked() {
                    step = Some((k, -1, None));
                }
                ui.label(format!("{} von {len}", if len == 0 { 0 } else { row + 1 }));
                if ui.add(pill_button("Zeile ▶", BTN)).clicked() {
                    step = Some((k, 1, None));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Datenquelle entfernen").clicked() {
                        remove = Some(k);
                    }
                });
            });
            // the table: click a row to show it
            if let Some(t) = &self.data.tables[k] {
                let row = self.data_sources[k].row;
                egui::ScrollArea::both().id_salt("dtab").max_height(220.0).show(ui, |ui| {
                    egui::Grid::new("dtable").striped(true).spacing(vec2(14.0, 3.0)).show(ui, |ui| {
                        ui.label("");
                        for c in &t.columns {
                            ui.label(RichText::new(c).small().strong().color(Color32::from_gray(170)));
                        }
                        ui.end_row();
                        for (r, cells) in t.rows.iter().enumerate().take(500) {
                            let mark = if r == row { "▶" } else { "" };
                            if ui.selectable_label(r == row, format!("{mark}{}", r + 1)).clicked() {
                                step = Some((k, 0, Some(r)));
                            }
                            for c in cells {
                                let short: String = c.chars().take(60).collect();
                                ui.label(short);
                            }
                            ui.end_row();
                        }
                    });
                });
            }
            ui.separator();
            ui.label(RichText::new("Verknüpfte Titel").strong());
            let cols: Vec<String> = self.data.tables[k].as_ref().map(|t| t.columns.clone()).unwrap_or_default();
            egui::Grid::new("dlinks").num_columns(4).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
                for inp in self.inputs.iter_mut() {
                    let (l1, l2) = match inp.kind {
                        SourceKind::Title { .. } => ("Zeile 1", Some("Zeile 2")),
                        SourceKind::Ticker { .. } => ("Text", None),
                        SourceKind::Design { .. } => ("alle Spalten als {1} {2} …", None),
                        _ => continue,
                    };
                    let linked = inp.data.source == k + 1;
                    let mut on = linked;
                    ui.checkbox(&mut on, inp.name.as_str());
                    if on != linked {
                        inp.data = if on { datasrc::DataLink { source: k + 1, col1: 1, col2: if l2.is_some() { 2 } else { 0 } } } else { datasrc::DataLink::default() };
                    }
                    if !on || matches!(inp.kind, SourceKind::Design { .. }) {
                        ui.label(if on { l1 } else { "" });
                        ui.label("");
                        ui.label("");
                        ui.end_row();
                        continue;
                    }
                    let col_combo = |ui: &mut egui::Ui, id: (u32, u8), v: &mut usize| {
                        let txt = if *v == 0 { "– bleibt –".to_string() } else { cols.get(*v - 1).cloned().unwrap_or_else(|| format!("Spalte {v}")) };
                        egui::ComboBox::from_id_salt(id).width(150.0).selected_text(txt).show_ui(ui, |ui| {
                            ui.selectable_value(v, 0, "– bleibt –");
                            for (c, n) in cols.iter().enumerate() {
                                ui.selectable_value(v, c + 1, n.as_str());
                            }
                        });
                    };
                    ui.horizontal(|ui| {
                        ui.label(l1);
                        col_combo(ui, (inp.id, 1), &mut inp.data.col1);
                    });
                    if let Some(l2) = l2 {
                        ui.horizontal(|ui| {
                            ui.label(l2);
                            col_combo(ui, (inp.id, 2), &mut inp.data.col2);
                        });
                    } else {
                        ui.label("");
                    }
                    ui.label("");
                    ui.end_row();
                }
            });
        });
        if let Some(k) = reload {
            self.data.errors[k].clear();
            self.data_reload(k);
        }
        if let Some((k, d, to)) = step {
            self.data_step(k, d, to);
        }
        if let Some(k) = remove {
            self.data_sources.remove(k);
            self.data.tables.remove(k);
            self.data.errors.remove(k);
            self.data.rx.remove(k);
            self.data.last_step.remove(k);
            self.data.last_load.remove(k);
            for inp in self.inputs.iter_mut() {
                if inp.data.source == k + 1 {
                    inp.data = datasrc::DataLink::default();
                } else if inp.data.source > k + 1 {
                    inp.data.source -= 1;
                }
            }
            self.data.sel = self.data.sel.saturating_sub(1);
        }
        if !open {
            self.data.show = false;
        }
    }
}
