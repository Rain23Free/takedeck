//! Replays with several cameras: everything is recorded to disk all the time, scenes are marked
//! with "in" and "out" and played again from any camera at any speed.

use super::*;

/// Length of one recorded piece in seconds.
const PIECE: f64 = 10.0;
/// Source number for "the broadcast".
pub(super) const PGM: u32 = 0;

/// One marked scene.
#[derive(Clone)]
pub(super) struct Scene {
    pub nr: u32,
    pub name: String,
    /// From … to (running time of the program).
    pub a: f64,
    pub b: f64,
    pub cam: u32,
    pub speed: f32,
    pub best: bool,
}

/// Recording of one source; stays in the list after it stopped so its scenes can still be played.
struct Tape {
    src: u32,
    key: OffKey,
    enc: Option<Encoder>,
    began: Option<f64>,
    stem: String,
    dir: PathBuf,
    fps: f64,
    ended: Option<f64>,
}

struct Run {
    input: u32,
    scene: Scene,
    /// Scenes that follow.
    next: Vec<Scene>,
    back_to: Option<u32>,
    /// Wait until the newest pictures are on the disk.
    start_at: f64,
    /// Seconds of the scene already shown before the player was restarted (speed or camera change).
    done: f64,
    playing: bool,
}

#[derive(Default)]
pub(crate) struct Replays {
    pub show: bool,
    pub scenes: Vec<Scene>,
    tapes: Vec<Tape>,
    run: Option<Run>,
    mark: Option<f64>,
    count: u32,
    tidy_at: f64,
    /// The graphics card's encoder did not work: use the processor.
    soft: bool,
    problem: String,
    export: Option<(Receiver<Result<PathBuf, String>>, f64)>,
}

impl Replays {
    pub fn running(&self) -> bool {
        self.run.is_some()
    }
    /// Output pictures the recordings need.
    pub fn keys(&self) -> impl Iterator<Item = OffKey> + '_ {
        self.tapes.iter().filter(|t| t.enc.is_some()).map(|t| t.key)
    }
    pub fn encoders(&self) -> impl Iterator<Item = &Encoder> {
        self.tapes.iter().filter_map(|t| t.enc.as_ref())
    }
    pub fn speed(&self) -> Option<f32> {
        self.run.as_ref().map(|r| r.scene.speed)
    }
}

impl MixerApp {
    fn replay_input(&self) -> Option<u32> {
        self.inputs.iter().find(|i| matches!(i.kind, SourceKind::Replay { .. })).map(|i| i.id)
    }

    fn replay_dir(&self) -> PathBuf {
        self.target_dir().join("Wiederholungen")
    }

    /// Records the chosen sources as long as a replay source exists; plays marked scenes.
    pub(super) fn sync_replay(&mut self) {
        if self.still() {
            return;
        }
        let mut wanted: Vec<u32> = Vec::new();
        if self.replay_input().is_some() {
            wanted.push(PGM);
            wanted.extend(self.replay_cams.iter().copied().filter(|id| self.get(Some(*id)).is_some()));
        }
        let now = self.now;
        let mut failed = None;
        for t in &mut self.replays.tapes {
            let Some(e) = &t.enc else { continue };
            if t.began.is_none() {
                t.began = e.began.get().map(|b| now - b.elapsed().as_secs_f64());
            }
            if e.is_done() {
                failed = Some(e.message());
                t.enc = None;
                t.ended = Some(now);
            } else if !wanted.contains(&t.src) {
                e.stop();
                self.finishing.push((String::new(), t.enc.take().unwrap()));
                t.ended = Some(now);
            }
        }
        if let Some(m) = failed {
            if self.replays.soft {
                self.replays.problem = format!("Aufzeichnung gestoppt: {m}");
            }
            self.replays.soft = true;
        }
        for src in wanted {
            if self.replays.problem.is_empty() && !self.replays.tapes.iter().any(|t| t.src == src && t.enc.is_some()) {
                if let Err(e) = self.start_tape(src) {
                    self.replays.problem = e.clone();
                    self.say(format!("Wiederholung: {e}"));
                }
            }
        }
        if now > self.replays.tidy_at {
            self.replays.tidy_at = now + 10.0;
            self.tidy_tapes();
        }
        self.step_replay();
        let done = self.replays.export.as_ref().and_then(|(rx, _)| rx.try_recv().ok());
        if let Some(r) = done {
            self.replays.export = None;
            self.say(match r {
                Ok(p) => format!("Gespeichert: {}", p.display()),
                Err(e) => format!("Speichern der Szene fehlgeschlagen: {e}"),
            });
        }
    }

    fn start_tape(&mut self, src: u32) -> Result<(), String> {
        let dir = self.replay_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("Ordner nicht anlegbar: {e}"))?;
        if media::free_bytes(&dir).is_some_and(|b| b < 3_000_000_000) {
            return Err("Auf dem Laufwerk sind weniger als 3 GB frei. Bitte Platz schaffen oder einen anderen Aufnahme-Ordner wählen.".into());
        }
        let (w, h) = self.out_size();
        let key = if src == PGM { self.pgm_key() } else { (OffWhat::Input(src), w, h, false) };
        let slot = self.off_slot(key);
        let stem = format!("w{}_{src}", chrono::Local::now().format("%Y%m%d_%H%M%S%3f"));
        let hw = if self.replays.soft { None } else { crate::extras::hw_encoders().flatten() }.map(|h| h.0);
        // every picture complete in itself: any point can be reached at once
        let codec: Vec<&str> = match hw {
            Some(c) if c.contains("nvenc") => vec!["-c:v", c, "-preset", "p2", "-rc", "constqp", "-qp", "22", "-g", "1", "-bf", "0"],
            Some(c) if c.contains("qsv") => vec!["-c:v", c, "-global_quality", "22", "-g", "1", "-bf", "0"],
            Some(c) => vec!["-c:v", c, "-rc", "cqp", "-qp_i", "22", "-g", "1", "-bf", "0"],
            None => vec!["-c:v", "libx264", "-preset", "ultrafast", "-crf", "21", "-g", "1"],
        };
        let mut a: Vec<String> = codec.into_iter().map(String::from).collect();
        a.extend(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-f", "segment", "-segment_time", "10", "-segment_format", "mpegts", "-segment_format_options", "flush_packets=1", "-segment_list_size", "0"].map(String::from));
        let sound = self.audio.add_sink(None);
        let target = dir.join(format!("{stem}_%06d.ts")).to_string_lossy().to_string();
        let fps = self.fps();
        let enc = Encoder::start(&self.ffmpeg(), w, h, fps, slot, Some(sound), a, target)?;
        self.replays.tapes.push(Tape { src, key, enc: Some(enc), began: None, stem, dir, fps: fps as f64, ended: None });
        Ok(())
    }

    /// Deletes recorded pieces that are older than wanted and belong to no marked scene.
    fn tidy_tapes(&mut self) {
        let keep = self.settings.replay_minutes.clamp(1, 240) as f64 * 60.0;
        let (now, scenes) = (self.now, self.replays.scenes.clone());
        self.replays.tapes.retain(|t| {
            let Some(began) = t.began else { return t.enc.is_some() };
            let last = ((t.ended.unwrap_or(now) - began) / PIECE) as i64;
            let mut any = t.enc.is_some();
            for k in 0..=last {
                let (a, b) = (began + k as f64 * PIECE, began + (k + 1) as f64 * PIECE);
                let used = b > now - keep || scenes.iter().any(|s| s.a < b && s.b > a);
                let f = t.dir.join(format!("{}_{k:06}.ts", t.stem));
                if used {
                    any = true;
                } else if f.exists() {
                    let _ = std::fs::remove_file(f);
                }
            }
            any
        });
    }

    /// Files with the scene as seen by camera `cam`: (files, start in seconds, length, frame rate).
    fn on_tape(&self, cam: u32, a: f64, b: f64) -> Option<(Vec<String>, f64, f64, f64)> {
        let t = self.replays.tapes.iter().rev().find(|t| t.src == cam && t.began.is_some_and(|s| s < b - 0.2) && t.ended.is_none_or(|e| e > a + 0.2))?;
        let began = t.began?;
        let (a, b) = ((a - began).max(0.0), b.min(t.ended.unwrap_or(f64::MAX)) - began);
        let first = (a / PIECE) as i64;
        let files: Vec<(i64, String)> = (first..=(b / PIECE) as i64)
            .map(|k| (k, t.dir.join(format!("{}_{k:06}.ts", t.stem))))
            .filter(|(_, p)| p.exists())
            .map(|(k, p)| (k, p.to_string_lossy().to_string()))
            .collect();
        let k0 = files.first()?.0;
        let from = (a - k0 as f64 * PIECE).max(0.0);
        Some((files.into_iter().map(|f| f.1).collect(), from, b - k0 as f64 * PIECE - from, t.fps))
    }

    fn play_scenes(&mut self, mut list: Vec<Scene>) {
        if list.is_empty() {
            self.say("Noch keine Szene markiert. Erst „Anfang“ und „Ende“ setzen oder „Letzte 5 s“ drücken.");
            return;
        }
        let Some(input) = self.replay_input() else {
            self.say("Keine Wiederholungs-Quelle vorhanden (+ Quelle → Wiederholung).");
            return;
        };
        let scene = list.remove(0);
        let back_to = match &self.replays.run {
            Some(r) => r.back_to,
            None => self.program.filter(|p| *p != input),
        };
        let start_at = if self.now - scene.b < 1.0 { self.now + 0.6 } else { self.now };
        self.feeds.remove(&input);
        self.replays.run = Some(Run { input, scene, next: list, back_to, start_at, done: 0.0, playing: false });
    }

    fn step_replay(&mut self) {
        let Some(run) = &self.replays.run else { return };
        let input = run.input;
        if self.get(Some(input)).is_none() {
            self.replays.run = None;
            self.feeds.remove(&input);
            return;
        }
        if !run.playing {
            if self.now < run.start_at {
                return;
            }
            let s = run.scene.clone();
            let a = s.a + run.done;
            let Some((files, from, secs, fps)) = self.on_tape(s.cam, a, s.b) else {
                self.replays.run = None;
                self.say("Wiederholung: Von dieser Kamera gibt es für diese Zeit noch keine Aufzeichnung. Bitte ein paar Sekunden warten oder eine andere Kamera wählen.");
                return;
            };
            let f = Feed::replay(&self.ffmpeg(), &files, from, secs, s.speed as f64, fps);
            self.feeds.insert(input, f);
            if let Some(r) = &mut self.replays.run {
                r.playing = true;
            }
            return;
        }
        let Some(f) = self.feeds.get(&input) else { return };
        // on air only when the first picture is there
        if f.running() && self.program != Some(input) && self.auto.is_none() && self.settings.replay_auto && self.replays.run.as_ref().is_some_and(|r| r.done == 0.0) && f.played() < 0.3 {
            self.preview = Some(input);
            self.start_transition(0);
        }
        let Some(f) = self.feeds.get(&input) else { return };
        if f.ended() {
            let err = f.error();
            let Some(mut run) = self.replays.run.take() else { return };
            if let Some(e) = err.filter(|_| !f.running()) {
                self.say(format!("Wiederholung ließ sich nicht abspielen: {e}"));
            }
            if !run.next.is_empty() {
                run.scene = run.next.remove(0);
                run.done = 0.0;
                run.playing = false;
                run.start_at = self.now;
                self.replays.run = Some(run);
            } else if let Some(b) = run.back_to.filter(|b| self.settings.replay_auto && self.get(Some(*b)).is_some()) {
                // finished: back to the source that was on air before
                if self.program == Some(input) || self.auto.is_some() {
                    self.finish_auto(true);
                    self.preview = Some(b);
                    self.start_transition(0);
                }
            }
        }
    }

    /// Changes speed or camera of the running replay without starting over.
    fn change_replay(&mut self, f: impl FnOnce(&mut Scene)) {
        let now = self.now;
        let Some(run) = &mut self.replays.run else { return };
        let old = run.scene.speed as f64;
        f(&mut run.scene);
        if let Some(p) = self.feeds.get(&run.input) {
            run.done += p.played() * old;
        }
        run.playing = false;
        run.start_at = now;
    }

    fn stop_replay(&mut self) {
        if let Some(r) = &mut self.replays.run {
            let input = r.input;
            let back = r.back_to;
            self.replays.run = None;
            self.feeds.remove(&input);
            if let Some(b) = back.filter(|_| self.program == Some(input)) {
                self.finish_auto(true);
                self.preview = Some(b);
                self.start_transition(0);
            }
        } else {
            self.say("Es läuft gerade keine Wiederholung.");
        }
    }

    fn new_scene(&mut self, a: f64, b: f64) -> Scene {
        self.replays.count += 1;
        let speed = self.replay_input().and_then(|id| self.get(Some(id))).map_or(0.5, |i| if let SourceKind::Replay { speed, .. } = i.kind { speed } else { 0.5 });
        let nr = self.replays.count;
        let s = Scene { nr, name: String::new(), a, b, cam: self.replay_cam, speed: speed.clamp(0.05, 2.0), best: false };
        self.replays.scenes.push(s.clone());
        s
    }

    /// Plays the last seconds (length set in the replay source).
    pub(super) fn start_replay(&mut self, id: Option<u32>) {
        let id = id.or_else(|| self.replay_input());
        let Some(SourceKind::Replay { secs, .. }) = id.and_then(|id| self.get(Some(id))).map(|i| &i.kind) else {
            self.say("Keine Wiederholungs-Quelle vorhanden (+ Quelle → Wiederholung).");
            return;
        };
        let secs = *secs as f64;
        self.replay_last(secs, true);
    }

    fn replay_last(&mut self, secs: f64, play: bool) {
        let now = self.now;
        let began = self.replays.tapes.iter().find(|t| t.src == PGM && t.enc.is_some()).and_then(|t| t.began);
        let Some(began) = began.filter(|b| now - b > 1.0) else {
            self.say(if self.replay_input().is_none() {
                "Keine Wiederholungs-Quelle vorhanden (+ Quelle → Wiederholung)."
            } else if !self.replays.problem.is_empty() {
                "Die Aufzeichnung für Wiederholungen läuft nicht – Grund steht im Fenster „Wiederholungen“."
            } else {
                "Wiederholung: Die Aufzeichnung läuft gerade erst an – bitte ein paar Sekunden warten."
            });
            return;
        };
        let s = self.new_scene((now - secs).max(began), now);
        if play {
            self.play_scenes(vec![s]);
        } else {
            self.say(format!("Szene {} gemerkt: die letzten {secs:.0} s", s.nr));
        }
    }

    fn replay_mark(&mut self, start: bool) {
        if self.replays.tapes.iter().all(|t| t.began.is_none()) {
            self.say("Es wird noch nichts aufgezeichnet. Zuerst + Quelle → Wiederholung hinzufügen.");
        } else if start {
            self.replays.mark = Some(self.now);
            self.say("Anfang der Szene gesetzt.");
        } else if let Some(a) = self.replays.mark.take().filter(|a| self.now - a > 0.2) {
            let s = self.new_scene(a, self.now);
            self.say(format!("Szene {} gemerkt ({:.1} s)", s.nr, s.b - s.a));
        } else {
            self.say("Bitte zuerst den Anfang der Szene setzen.");
        }
    }

    /// "wiederholung …" of the command language.
    pub(super) fn replay_cmd(&mut self, w: &[&str]) -> Result<(), String> {
        let num = |i: usize| w.get(i).and_then(|v| v.replace(',', ".").parse::<f64>().ok());
        match w.first().copied() {
            None => self.start_replay(None),
            Some("anfang" | "ein") => self.replay_mark(true),
            Some("ende" | "aus") => self.replay_mark(false),
            Some("letzte") => self.replay_last(num(1).ok_or("Sekunden fehlen")?.clamp(1.0, 600.0), w.get(2) != Some(&"merken")),
            Some("spiel" | "szene") => {
                let n = num(1).ok_or("Nummer der Szene fehlt")? as u32;
                let s = self.replays.scenes.iter().find(|s| s.nr == n).cloned().ok_or(format!("Szene {n} gibt es nicht"))?;
                self.play_scenes(vec![s]);
            }
            Some("alle") => self.play_scenes(self.replays.scenes.clone()),
            Some("höhepunkte" | "hoehepunkte") => self.play_scenes(self.replays.scenes.iter().filter(|s| s.best).cloned().collect()),
            Some("stopp" | "stop") => self.stop_replay(),
            Some("tempo") => {
                let v = (num(1).ok_or("Tempo in Prozent fehlt")? as f32 / 100.0).clamp(0.05, 2.0);
                if let Some(i) = self.replay_input().and_then(|id| self.inputs.iter_mut().find(|i| i.id == id)) {
                    if let SourceKind::Replay { speed, .. } = &mut i.kind {
                        *speed = v;
                    }
                }
                self.change_replay(|s| s.speed = v);
            }
            Some("kamera") => {
                let n = num(1).ok_or("Quelle fehlt (0 = Sendung)")? as usize;
                let id = if n == 0 { PGM } else { self.inputs.get(n - 1).map(|i| i.id).ok_or(format!("Quelle {n} gibt es nicht"))? };
                if id != PGM && !self.replay_cams.contains(&id) {
                    return Err(format!("Quelle {n} wird für Wiederholungen nicht aufgezeichnet"));
                }
                self.replay_cam = id;
                self.change_replay(|s| s.cam = id);
            }
            Some("leeren") => self.replays.scenes.clear(),
            Some(o) => return Err(format!("Wiederholung: unbekannt „{o}“ (anfang, ende, letzte SEK, spiel N, alle, höhepunkte, stopp, tempo PROZENT, kamera N, leeren)")),
        }
        Ok(())
    }

    /// Writes scenes one after another into an MP4 file.
    fn export_scenes(&mut self, list: Vec<Scene>) {
        if self.replays.export.is_some() {
            self.say("Es wird schon eine Szene gespeichert – bitte kurz warten.");
            return;
        }
        let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-y"].map(String::from).to_vec();
        let mut graph = String::new();
        let mut n = 0;
        for s in &list {
            let Some((files, from, secs, fps)) = self.on_tape(s.cam, s.a, s.b) else { continue };
            args.extend(["-ss".into(), format!("{from:.3}"), "-t".into(), format!("{secs:.3}"), "-i".into(), format!("concat:{}", files.join("|"))]);
            let v = s.speed;
            let tempo = if v >= 0.5 { format!("atempo={v:.4}") } else { format!("atempo=0.5,atempo={:.4},volume=0", (v * 2.0).max(0.5)) };
            let len = secs / v as f64;
            graph.push_str(&format!("[{n}:v]setpts=(PTS-STARTPTS)/{v:.4},fps={fps:.3}[v{n}];[{n}:a]asetpts=PTS-STARTPTS,{tempo},apad,atrim=0:{len:.3}[a{n}];"));
            n += 1;
        }
        if n == 0 {
            self.say("Diese Szene ist nicht (mehr) aufgezeichnet.");
            return;
        }
        for k in 0..n {
            graph.push_str(&format!("[v{k}][a{k}]"));
        }
        graph.push_str(&format!("concat=n={n}:v=1:a=1[v][a]"));
        let name = if n == 1 { format!("Szene_{}", list[0].nr) } else { "Szenen".to_string() };
        let file = self.target_dir().join(format!("{name}_{}.mp4", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")));
        args.extend(["-filter_complex".into(), graph, "-map".into(), "[v]".into(), "-map".into(), "[a]".into()]);
        args.extend(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
        args.push(file.to_string_lossy().to_string());
        let (tx, rx) = channel();
        let ff = self.ffmpeg();
        std::thread::spawn(move || {
            let r = media::ffmpeg_cmd(&ff).args(&args).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string()).and_then(|o| {
                if o.status.success() {
                    Ok(file)
                } else {
                    Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("ffmpeg-Fehler").to_string())
                }
            });
            let _ = tx.send(r);
        });
        self.replays.export = Some((rx, self.now));
    }

    pub(super) fn ui_replays(&mut self, ctx: &egui::Context) {
        if !self.replays.show {
            return;
        }
        let mut open = true;
        let cams: Vec<(u32, String)> = std::iter::once((PGM, "Sendung".to_string()))
            .chain(self.inputs.iter().filter(|i| self.replay_cams.contains(&i.id)).map(|i| (i.id, i.name.clone())))
            .collect();
        let cam_name = |id: u32| cams.iter().find(|c| c.0 == id).map_or("(entfernt)".to_string(), |c| c.1.clone());
        let mut play: Option<Vec<Scene>> = None;
        let mut save: Option<Vec<Scene>> = None;
        let mut del = None;
        let mut cmd: Option<&str> = None;
        let mut last = None;
        let now = self.now;
        egui::Window::new("Wiederholungen").open(&mut open).collapsible(false).resizable(true).default_width(720.0).show(ctx, |ui| {
            ui.set_min_width(700.0);
            if self.replay_input().is_none() {
                ui.label("Für Wiederholungen braucht es eine Wiederholungs-Quelle. Sie zeichnet ab dann alles mit auf.");
                if ui.button("Wiederholungs-Quelle hinzufügen").clicked() {
                    let i = self.new_input("Wiederholung", SourceKind::Replay { speed: 0.5, secs: 8.0 });
                    self.add(i);
                }
                return;
            }
            // recording
            ui.horizontal_wrapped(|ui| {
                let rec = self.replays.encoders().count();
                let time = self.replays.tapes.iter().filter(|t| t.enc.is_some()).filter_map(|t| t.began).fold(now, f64::min);
                let col = if rec > 0 { Color32::from_rgb(220, 60, 60) } else { Color32::from_gray(150) };
                ui.label(RichText::new(format!("● zeichnet auf: {rec} Bilder gleichzeitig, seit {}", mmss(now - time))).color(col));
                ui.label("· behalten");
                ui.add(egui::DragValue::new(&mut self.settings.replay_minutes).range(1..=240).suffix(" min")).on_hover_text("Ältere Aufzeichnungen werden gelöscht. Markierte Szenen bleiben erhalten.");
                ui.checkbox(&mut self.settings.replay_auto, "automatisch senden und zurück").on_hover_text("Die Wiederholung geht von selbst auf Sendung; danach kommt das vorige Bild zurück.");
            });
            if !self.replays.problem.is_empty() {
                ui.horizontal(|ui| {
                    ui.colored_label(Color32::from_rgb(255, 120, 100), &self.replays.problem);
                    if ui.button("Neu versuchen").clicked() {
                        self.replays.problem.clear();
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Zusätzlich aufzeichnen:").on_hover_text("Jede gewählte Kamera wird einzeln aufgezeichnet und steht danach als eigener Blickwinkel bereit.");
                for i in self.inputs.iter().filter(|i| !matches!(i.kind, SourceKind::Replay { .. } | SourceKind::AudioIn { .. })) {
                    let mut on = self.replay_cams.contains(&i.id);
                    if ui.toggle_value(&mut on, &i.name).changed() {
                        if on && self.replay_cams.len() < 8 {
                            self.replay_cams.push(i.id);
                        } else {
                            self.replay_cams.retain(|x| *x != i.id);
                        }
                    }
                }
            });
            ui.separator();
            // marking
            ui.horizontal(|ui| {
                let marked = self.replays.mark;
                if ui.add(egui::Button::new(match marked { Some(a) => format!("▶ Anfang gesetzt · {:.1} s", now - a), None => "▶ Anfang setzen".into() }).selected(marked.is_some())).clicked() {
                    cmd = Some("anfang");
                }
                if ui.add_enabled(marked.is_some(), egui::Button::new("■ Ende setzen")).on_disabled_hover_text("Zuerst den Anfang setzen").clicked() {
                    cmd = Some("ende");
                }
                ui.label("oder merken:");
                for s in [5.0, 10.0, 20.0] {
                    if ui.button(format!("Letzte {s:.0} s")).clicked() {
                        last = Some(s);
                    }
                }
            });
            // playing
            ui.horizontal(|ui| {
                ui.label("Blickwinkel");
                for (id, n) in &cams {
                    if ui.selectable_label(self.replay_cam == *id, n).clicked() {
                        self.replay_cam = *id;
                        let id = *id;
                        self.change_replay(|s| s.cam = id);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Tempo");
                let cur = self.replays.speed();
                for v in [25, 33, 50, 75, 100, 200] {
                    let sel = cur.is_some_and(|c| (c * 100.0 - v as f32).abs() < 1.0);
                    if ui.selectable_label(sel, format!("{v} %")).clicked() {
                        let _ = self.replay_cmd(&["tempo", &v.to_string()]);
                    }
                }
                if self.replays.running() {
                    ui.add(egui::Spinner::new());
                    ui.label("läuft");
                    if ui.button("■ Stopp").clicked() {
                        cmd = Some("stopp");
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                if self.replays.scenes.is_empty() {
                    ui.label(RichText::new("Noch keine Szene. „Anfang setzen“ und „Ende setzen“ oder „Letzte 5 s“ drücken.").color(Color32::from_gray(160)));
                }
                egui::Grid::new("scenes").striped(true).num_columns(9).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                    for (k, s) in self.replays.scenes.iter_mut().enumerate() {
                        ui.checkbox(&mut s.best, "★").on_hover_text("Höhepunkt");
                        ui.label(format!("{}", s.nr));
                        ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(130.0).hint_text("Beschreibung"));
                        ui.label(format!("vor {}", mmss(now - s.a)));
                        ui.horizontal(|ui| {
                            let mut a = s.a - now;
                            let len = s.b - s.a;
                            if ui.small_button("◀").on_hover_text("Anfang 0,5 s früher").clicked() {
                                a -= 0.5;
                            }
                            if ui.small_button("▶").on_hover_text("Anfang 0,5 s später").clicked() && len > 0.8 {
                                a += 0.5;
                            }
                            s.a = a + now;
                            let mut l = s.b - s.a;
                            ui.add(egui::DragValue::new(&mut l).range(0.3..=600.0).speed(0.1).max_decimals(1).suffix(" s")).on_hover_text("Länge");
                            s.b = (s.a + l).min(now);
                        });
                        egui::ComboBox::from_id_salt(("sc", s.nr)).width(110.0).selected_text(cam_name(s.cam)).show_ui(ui, |ui| {
                            for (id, n) in &cams {
                                ui.selectable_value(&mut s.cam, *id, n);
                            }
                        });
                        let mut v = s.speed * 100.0;
                        ui.add(egui::DragValue::new(&mut v).range(5.0..=200.0).suffix(" %")).on_hover_text("Tempo");
                        s.speed = v / 100.0;
                        ui.horizontal(|ui| {
                            if ui.button("▶ Zeigen").clicked() {
                                play = Some(vec![s.clone()]);
                            }
                            if ui.button("💾").on_hover_text("Als MP4-Datei speichern").clicked() {
                                save = Some(vec![s.clone()]);
                            }
                            if ui.button("✖").on_hover_text("Szene löschen").clicked() {
                                del = Some(k);
                            }
                        });
                        ui.end_row();
                    }
                });
            });
            ui.separator();
            ui.horizontal(|ui| {
                let best: Vec<Scene> = self.replays.scenes.iter().filter(|s| s.best).cloned().collect();
                if ui.add_enabled(!self.replays.scenes.is_empty(), egui::Button::new("▶ Alle nacheinander")).clicked() {
                    play = Some(self.replays.scenes.clone());
                }
                if ui.add_enabled(!best.is_empty(), egui::Button::new("▶ Höhepunkte ★")).on_disabled_hover_text("Bei mindestens einer Szene ★ ankreuzen").clicked() {
                    play = Some(best.clone());
                }
                let busy = self.replays.export.as_ref().map(|e| e.1);
                if ui.add_enabled(!best.is_empty() && busy.is_none(), egui::Button::new("💾 Höhepunkte als Film")).on_disabled_hover_text("Bei mindestens einer Szene ★ ankreuzen").clicked() {
                    save = Some(best);
                }
                if let Some(t) = busy {
                    ui.add(egui::Spinner::new());
                    ui.label(format!("Film wird gespeichert … {}", mmss(now - t)));
                }
            });
        });
        self.replays.show = open;
        if let Some(c) = cmd {
            let _ = self.replay_cmd(&[c]);
        }
        if let Some(s) = last {
            self.replay_last(s, false);
        }
        if let Some(k) = del {
            self.replays.scenes.remove(k);
        }
        if let Some(l) = play {
            self.play_scenes(l);
        }
        if let Some(l) = save {
            self.export_scenes(l);
        }
    }
}
