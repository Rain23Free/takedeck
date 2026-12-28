//! Installing, updating and removing TakeDeck.
//!
//! The setup program is TakeDeck itself with its other files hung on at the end (`make`). Started
//! that way it installs instead of mixing – for the present user only, so without administrator rights.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const EXE: &str = "takedeck.exe";
const MAGIC: &[u8; 8] = b"TDSETUP1";
/// Everything that may ever lie in the program folder; only this is removed.
const FILES: [&str; 5] = [EXE, "libomt.dll", "libvmx.dll", "Lizenzen.txt", "THIRD-PARTY.md"];
/// What TakeDeck itself puts into its settings folder.
const SETTINGS: [&str; 5] = ["einstellungen.json", "autosave.takedeck", "protokoll.txt", "laeuft.txt", "_foto.png"];
#[cfg(windows)]
const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\TakeDeck";

/// One file inside the setup program.
#[derive(Clone)]
struct Part {
    name: String,
    at: u64,
    len: u64,
}

/// Builds the setup program `to` from this program and the libraries next to it.
pub fn make(to: &str) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = me.parent().ok_or("kein Ordner")?;
    let mut out = std::fs::read(&me).map_err(|e| e.to_string())?;
    let mut list = vec![(EXE.to_string(), 0u64, out.len() as u64)];
    let notes = format!("{}\n\n---- Open Media Transport ----\n\n{}", include_str!("../THIRD-PARTY.md"), include_str!("../vendor/omt/LICENSE.txt"));
    for (name, data) in [
        ("libomt.dll", std::fs::read(dir.join("libomt.dll")).map_err(|e| format!("libomt.dll: {e}"))?),
        ("libvmx.dll", std::fs::read(dir.join("libvmx.dll")).map_err(|e| format!("libvmx.dll: {e}"))?),
        ("Lizenzen.txt", notes.into_bytes()),
    ] {
        list.push((name.into(), out.len() as u64, data.len() as u64));
        out.extend(data);
    }
    let table = serde_json::to_vec(&list).map_err(|e| e.to_string())?;
    let len = table.len() as u64;
    out.extend(table);
    out.extend(len.to_le_bytes());
    out.extend(MAGIC);
    std::fs::write(to, out).map_err(|e| e.to_string())
}

/// The files hung on to a program; None = an ordinary TakeDeck.
fn parts(file: &Path) -> Option<Vec<Part>> {
    let mut f = File::open(file).ok()?;
    let size = f.metadata().ok()?.len();
    let mut end = [0u8; 16];
    f.seek(SeekFrom::Start(size.checked_sub(16)?)).ok()?;
    f.read_exact(&mut end).ok()?;
    if &end[8..] != MAGIC {
        return None;
    }
    let len = u64::from_le_bytes(end[..8].try_into().ok()?);
    if len > 100_000 {
        return None;
    }
    f.seek(SeekFrom::Start(size.checked_sub(16 + len)?)).ok()?;
    let mut t = vec![0u8; len as usize];
    f.read_exact(&mut t).ok()?;
    let l: Vec<(String, u64, u64)> = serde_json::from_slice(&t).ok()?;
    l.into_iter().map(|(name, at, len)| (FILES.contains(&name.as_str()) && at.checked_add(len)? <= size).then_some(Part { name, at, len })).collect()
}

/// Where TakeDeck is (or would be) installed.
fn folder() -> PathBuf {
    #[cfg(windows)]
    if let Some(d) = win::read(UNINSTALL, "InstallLocation").filter(|d| !d.is_empty()) {
        return d.into();
    }
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into())).join("Programs").join("TakeDeck")
}

fn installed() -> Option<String> {
    #[cfg(windows)]
    return win::read(UNINSTALL, "DisplayVersion").filter(|_| folder().join(EXE).exists());
    #[cfg(not(windows))]
    None
}

/// Does this program run from the installed folder?
pub fn is_installed_copy() -> bool {
    installed().is_some() && std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d == folder())).unwrap_or(false)
}

#[derive(Clone, PartialEq, Default)]
enum Step {
    #[default]
    Ask,
    /// What happens and how far it is (None = unknown).
    Work(String, Option<f32>),
    Done,
    Failed(String),
}

#[derive(Clone, PartialEq)]
enum Job {
    Install { update: bool },
    /// Asks and hands over to a copy outside the program folder.
    Uninstall,
    /// That copy: removes the folder.
    Remove { dir: PathBuf, settings: bool },
}

#[derive(Default)]
struct Shared {
    step: Mutex<Step>,
    stop: AtomicBool,
}
impl Shared {
    fn say(&self, t: &str, share: Option<f32>) {
        *self.step.lock().unwrap() = Step::Work(t.into(), share);
    }
}

/// Waits until no TakeDeck runs from `exe` any more. The user ends it – nothing is ever cut off.
fn wait_free(exe: &Path, s: &Shared) -> Result<(), String> {
    let begin = Instant::now();
    while exe.exists() {
        match std::fs::OpenOptions::new().write(true).open(exe) {
            Ok(_) => return Ok(()),
            // 32: in use, 5: a running program
            Err(e) if matches!(e.raw_os_error(), Some(32 | 5)) => {}
            Err(e) => return Err(format!("Auf {} kann nicht geschrieben werden: {e}", exe.display())),
        }
        if s.stop.load(Ordering::Relaxed) {
            return Err("Abgebrochen. Es wurde nichts verändert.".into());
        }
        if begin.elapsed() > Duration::from_millis(1500) {
            s.say("TakeDeck läuft noch. Bitte beende es – danach geht es hier von selbst weiter.", None);
        } else {
            s.say("Wartet, bis TakeDeck beendet ist …", None);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// Puts the files from `from` into `dir`: first all beside the old ones, then swapped in one go.
fn put(from: &Path, list: &[Part], dir: &Path, s: &Shared) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Der Ordner {} lässt sich nicht anlegen: {e}", dir.display()))?;
    wait_free(&dir.join(EXE), s)?;
    let new = |n: &str| dir.join(format!("{n}.neu"));
    let old = |n: &str| dir.join(format!("{n}.alt"));
    let clean = || list.iter().for_each(|p| drop(std::fs::remove_file(new(&p.name))));
    let total: u64 = list.iter().map(|p| p.len).sum::<u64>().max(1);
    let mut done = 0u64;
    let copy = |p: &Part, done: &mut u64| -> std::io::Result<()> {
        let mut f = File::open(from)?;
        f.seek(SeekFrom::Start(p.at))?;
        let mut o = File::create(new(&p.name))?;
        let mut left = p.len;
        let mut b = vec![0u8; 1 << 20];
        while left > 0 {
            if s.stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::other("abgebrochen"));
            }
            let n = left.min(b.len() as u64) as usize;
            f.read_exact(&mut b[..n])?;
            o.write_all(&b[..n])?;
            left -= n as u64;
            *done += n as u64;
            s.say(&format!("Dateien werden kopiert: {}", p.name), Some(*done as f32 / total as f32));
        }
        o.sync_all()
    };
    for p in list {
        if let Err(e) = copy(p, &mut done) {
            clean();
            return Err(match e.raw_os_error() {
                Some(112) => "Auf dem Laufwerk ist nicht genug Platz (etwa 30 MB nötig).".into(),
                _ if s.stop.load(Ordering::Relaxed) => "Abgebrochen. Es wurde nichts verändert.".into(),
                _ => format!("{} ließ sich nicht schreiben: {e}", p.name),
            });
        }
    }
    s.say("Neue Fassung wird eingesetzt …", Some(1.0));
    let mut swapped = Vec::new();
    for p in list {
        let to = dir.join(&p.name);
        let _ = std::fs::remove_file(old(&p.name));
        let had = to.exists();
        // a virus scanner may look into the fresh file for a moment
        let mut r = Ok(());
        for _ in 0..25 {
            r = (if to.exists() { std::fs::rename(&to, old(&p.name)) } else { Ok(()) }).and_then(|_| std::fs::rename(new(&p.name), &to));
            if r.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if let Err(e) = r {
            // everything back to how it was
            if had && !to.exists() {
                let _ = std::fs::rename(old(&p.name), &to);
            }
            for (n, had) in swapped {
                let n: &String = n;
                let _ = std::fs::remove_file(dir.join(n));
                if had {
                    let _ = std::fs::rename(old(n), dir.join(n));
                }
            }
            clean();
            return Err(format!("{} ließ sich nicht einsetzen: {e}. Die bisherige Fassung ist unverändert.", p.name));
        }
        swapped.push((&p.name, had));
    }
    for p in list {
        let _ = std::fs::remove_file(old(&p.name));
    }
    Ok(())
}

fn start_menu() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Microsoft\\Windows\\Start Menu\\Programs\\TakeDeck.lnk")
}

fn install(dir: &Path, desktop: bool, s: &Shared) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let list = parts(&me).ok_or("Diese Setup-Datei ist unvollständig. Bitte noch einmal herunterladen.")?;
    put(&me, &list, dir, s)?;
    s.say("Startmenü wird eingerichtet …", Some(1.0));
    #[cfg(windows)]
    {
        let exe = dir.join(EXE);
        win::shortcut(&exe, &start_menu())?;
        if desktop {
            if let Some(d) = win::desktop() {
                win::shortcut(&exe, &d.join("TakeDeck.lnk"))?;
            }
        }
        let size = list.iter().map(|p| p.len).sum::<u64>() / 1024;
        let e = exe.display();
        for (n, v) in [
            ("DisplayName", "TakeDeck".to_string()),
            ("DisplayVersion", env!("CARGO_PKG_VERSION").into()),
            ("Publisher", "TakeDeck".into()),
            ("DisplayIcon", format!("{e}")),
            ("InstallLocation", dir.display().to_string()),
            ("UninstallString", format!("\"{e}\" --uninstall")),
            ("QuietUninstallString", format!("\"{e}\" --uninstall --silent")),
            ("URLInfoAbout", "https://github.com/Rain23Free/takedeck".into()),
        ] {
            win::write(UNINSTALL, n, &v)?;
        }
        win::write_number(UNINSTALL, "EstimatedSize", size as u32)?;
        win::write_number(UNINSTALL, "NoModify", 1)?;
        win::write_number(UNINSTALL, "NoRepair", 1)?;
    }
    #[cfg(not(windows))]
    let _ = desktop;
    Ok(())
}

fn remove(dir: &Path, settings: bool, s: &Shared) -> Result<(), String> {
    wait_free(&dir.join(EXE), s)?;
    s.say("Dateien werden entfernt …", None);
    let mut left = Vec::new();
    for f in FILES {
        let p = dir.join(f);
        let until = Instant::now() + Duration::from_secs(5);
        while p.exists() && std::fs::remove_file(&p).is_err() {
            if Instant::now() > until {
                left.push(f);
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let _ = std::fs::remove_dir(dir); // only when empty: files of others stay
    #[cfg(windows)]
    {
        for l in [Some(start_menu()), win::desktop().map(|d| d.join("TakeDeck.lnk"))].into_iter().flatten() {
            let _ = std::fs::remove_file(l);
        }
        win::delete(UNINSTALL);
    }
    let _ = std::fs::remove_dir_all(crate::update::folder());
    if settings {
        let d = crate::settings::config_dir();
        for f in SETTINGS {
            let _ = std::fs::remove_file(d.join(f));
        }
        let _ = std::fs::remove_dir(d);
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(format!("Diese Dateien ließen sich nicht löschen: {}. Bitte von Hand entfernen: {}", left.join(", "), dir.display()))
    }
}

/// Goes on from a copy in the temporary folder, because a running program cannot delete itself.
fn hand_over(settings: bool, silent: bool) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = me.parent().ok_or("kein Ordner")?;
    let copy = std::env::temp_dir().join(format!("TakeDeck-entfernen-{}.exe", std::process::id()));
    std::fs::copy(&me, &copy).map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(&copy);
    c.arg("--remove").arg(dir).arg(if settings { "1" } else { "0" }).current_dir(std::env::temp_dir());
    if silent {
        c.arg("--silent");
    }
    c.spawn().map(drop).map_err(|e| e.to_string())
}

/// The copy in the temporary folder disappears shortly after it has ended.
fn forget_me() {
    #[cfg(windows)]
    if let Ok(me) = std::env::current_exe() {
        use std::os::windows::process::CommandExt;
        if me.file_name().is_some_and(|n| n.to_string_lossy().starts_with("TakeDeck-entfernen-")) {
            let _ = std::process::Command::new("cmd").raw_arg(format!("/d /c ping -n 4 127.0.0.1 >nul & del /f /q \"{}\"", me.display())).creation_flags(0x0800_0000).spawn();
        }
    }
}

/// Setup, update or removal if this start is one of them.
pub fn run(args: &[String]) -> bool {
    let has = |f: &str| args.iter().any(|a| a == f);
    if let Some(k) = args.iter().position(|a| a == "--make-setup") {
        let r = args.get(k + 1).ok_or("Zieldatei fehlt".to_string()).and_then(|t| make(t));
        if let Err(e) = &r {
            eprintln!("{e}");
        }
        std::process::exit(r.is_err() as i32);
    }
    let job = if let Some(k) = args.iter().position(|a| a == "--remove") {
        let Some(dir) = args.get(k + 1) else { return true };
        Job::Remove { dir: dir.into(), settings: args.get(k + 2).is_some_and(|s| s == "1") }
    } else if has("--uninstall") {
        Job::Uninstall
    } else if std::env::current_exe().ok().and_then(|p| parts(&p)).is_some() {
        Job::Install { update: has("--update") }
    } else {
        return false;
    };
    let silent = has("--silent");
    let shared = Arc::new(Shared::default());
    if silent {
        let r = match &job {
            Job::Install { .. } => install(&folder(), false, &shared),
            Job::Uninstall => hand_over(false, true),
            Job::Remove { dir, settings } => remove(dir, *settings, &shared),
        };
        forget_me();
        std::process::exit(r.is_err() as i32);
    }
    let mut w = Window {
        ffmpeg: Default::default(),
        old: installed(),
        dir: folder(),
        desktop: true,
        start: true,
        settings: false,
        begin: Instant::now(),
        job,
        shared,
    };
    if matches!(w.job, Job::Install { .. }) {
        let f = w.ffmpeg.clone();
        std::thread::spawn(move || {
            let ok = crate::media::ffmpeg_cmd("").arg("-version").output().is_ok();
            *f.lock().unwrap() = Some(ok);
        });
    }
    if w.job != Job::Uninstall && w.job != (Job::Install { update: false }) {
        w.go();
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([560.0, 430.0]).with_resizable(false).with_maximize_button(false).with_title("TakeDeck – Einrichtung").with_icon(crate::symbol()),
        centered: true,
        ..Default::default()
    };
    // never hidden behind the program it waits for
    let mut options = options;
    if w.job != Job::Uninstall && w.job != (Job::Install { update: false }) {
        options.viewport = options.viewport.with_always_on_top();
    }
    let shared = w.shared.clone();
    let r = eframe::run_native(
        "TakeDeck-Einrichtung",
        options,
        Box::new(move |cc| {
            crate::more_signs(&cc.egui_ctx);
            // never the colours of a bright Windows: our background is dark
            cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
            cc.egui_ctx.style_mut(|s| {
                s.visuals.widgets.noninteractive.fg_stroke.color = egui::Color32::from_gray(210);
                s.visuals.widgets.inactive.fg_stroke.color = egui::Color32::from_gray(225);
            });
            Ok(Box::new(w))
        }),
    );
    if r.is_err() {
        without_window(args, &shared);
    }
    forget_me();
    true
}

/// The graphics card cannot draw our window: plain Windows questions instead.
fn without_window(args: &[String], s: &Arc<Shared>) {
    if args.iter().any(|a| a == "--uninstall") {
        if crate::ask_plain("TakeDeck entfernen? Projekte, Aufnahmen und Einstellungen bleiben erhalten.") {
            if let Err(e) = hand_over(false, false) {
                crate::tell_plain(&e);
            }
        }
    } else if args.iter().any(|a| a == "--remove") {
        // the work itself was already started
        while matches!(*s.step.lock().unwrap(), Step::Work(..)) {
            std::thread::sleep(Duration::from_millis(100));
        }
        crate::tell_plain("TakeDeck ist entfernt.");
    } else if crate::ask_plain("TakeDeck für dieses Benutzerkonto installieren?\n\nHinweis: Die Grafikkarte dieses Rechners kann das Fenster von TakeDeck vermutlich nicht zeichnen (OpenGL fehlt). Ein aktueller Grafiktreiber hilft meist.") {
        match install(&folder(), true, s) {
            Ok(()) => crate::tell_plain("TakeDeck ist installiert. Es steht im Startmenü."),
            Err(e) => crate::tell_plain(&e),
        }
    }
}

struct Window {
    job: Job,
    shared: Arc<Shared>,
    ffmpeg: Arc<Mutex<Option<bool>>>,
    old: Option<String>,
    dir: PathBuf,
    desktop: bool,
    start: bool,
    settings: bool,
    begin: Instant,
}

impl Window {
    fn go(&mut self) {
        self.begin = Instant::now();
        self.shared.stop.store(false, Ordering::Relaxed);
        self.shared.say("Es geht los …", None);
        let (s, job, dir, desktop) = (self.shared.clone(), self.job.clone(), self.dir.clone(), self.desktop);
        // an update leaves the desktop as it is
        let desktop = desktop && job == (Job::Install { update: false });
        std::thread::spawn(move || {
            let r = match &job {
                Job::Install { .. } => install(&dir, desktop, &s),
                Job::Remove { dir, settings } => remove(dir, *settings, &s),
                Job::Uninstall => Ok(()),
            };
            *s.step.lock().unwrap() = match r {
                Ok(()) => Step::Done,
                Err(e) => Step::Failed(e),
            };
        });
    }

    fn launch(&self) -> Result<(), String> {
        std::process::Command::new(self.dir.join(EXE)).current_dir(&self.dir).spawn().map(drop).map_err(|e| format!("TakeDeck ließ sich nicht starten: {e}"))
    }
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        use egui::{vec2, Color32, RichText};
        let step = self.shared.step.lock().unwrap().clone();
        let (blue, grey) = (Color32::from_rgb(45, 95, 170), Color32::from_gray(60));
        let button = |t: &str, c: Color32| egui::Button::new(RichText::new(t).size(15.0).color(Color32::WHITE)).fill(c).corner_radius(8).min_size(vec2(130.0, 34.0));
        let mut close = false;
        let version = env!("CARGO_PKG_VERSION");
        let removing = !matches!(self.job, Job::Install { .. });
        egui::TopBottomPanel::bottom("tasten").frame(egui::Frame::new().inner_margin(egui::Margin::same(16)).fill(Color32::from_rgb(28, 30, 38))).show(ctx, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &step {
                Step::Ask if removing => {
                    if ui.add(button("Entfernen", Color32::from_rgb(170, 55, 55))).clicked() {
                        match hand_over(self.settings, false) {
                            Ok(()) => close = true,
                            Err(e) => *self.shared.step.lock().unwrap() = Step::Failed(e),
                        }
                    }
                    close |= ui.add(button("Behalten", grey)).clicked();
                }
                Step::Ask => {
                    let t = match &self.old {
                        Some(v) if v == version => "Neu installieren",
                        Some(_) => "Aktualisieren",
                        None => "Installieren",
                    };
                    if ui.add(button(t, blue)).clicked() {
                        self.go();
                    }
                    close |= ui.add(button("Abbrechen", grey)).clicked();
                }
                Step::Work(..) => {
                    let asked = self.shared.stop.load(Ordering::Relaxed);
                    if ui.add_enabled(!asked, button(if asked { "Bricht ab …" } else { "Abbrechen" }, grey)).clicked() {
                        self.shared.stop.store(true, Ordering::Relaxed);
                    }
                }
                Step::Done if removing => close |= ui.add(button("Schließen", blue)).clicked(),
                Step::Done => {
                    if ui.add(button("Fertig", blue)).clicked() {
                        close = true;
                        if std::mem::take(&mut self.start) {
                            if let Err(e) = self.launch() {
                                *self.shared.step.lock().unwrap() = Step::Failed(e);
                                close = false;
                            }
                        }
                    }
                    ui.checkbox(&mut self.start, "TakeDeck jetzt starten");
                }
                Step::Failed(_) => {
                    if self.job != Job::Uninstall && ui.add(button("Noch einmal", blue)).clicked() {
                        self.go();
                    }
                    close |= ui.add(button("Schließen", grey)).clicked();
                }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::same(24)).fill(Color32::from_rgb(20, 22, 28))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), egui::Sense::hover());
                let tex: Option<egui::TextureHandle> = ctx.data(|d| d.get_temp("symbol".into()));
                let tex = tex.unwrap_or_else(|| {
                    let i = crate::symbol();
                    let t = ctx.load_texture("symbol", egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba), Default::default());
                    ctx.data_mut(|d| d.insert_temp("symbol".into(), t.clone()));
                    t
                });
                ui.painter().image(tex.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("TakeDeck").size(26.0).strong().color(Color32::from_rgb(120, 180, 255)));
                    ui.label(if removing { "Programm entfernen".to_string() } else { format!("Live-Bildmischer · Version {version}") });
                });
            });
            ui.add_space(16.0);
            match &step {
                Step::Ask if removing => {
                    ui.label(RichText::new("TakeDeck von diesem Rechner entfernen?").size(16.0));
                    ui.add_space(6.0);
                    ui.label("Deine Projekte und Aufnahmen bleiben in jedem Fall erhalten.");
                    ui.add_space(10.0);
                    ui.checkbox(&mut self.settings, "Auch die Einstellungen und die automatische Sicherung löschen");
                }
                Step::Ask => {
                    ui.label(match &self.old {
                        Some(v) if v == version => format!("Version {v} ist schon installiert. Sie kann neu installiert werden; Einstellungen bleiben erhalten."),
                        Some(v) => format!("Installiert ist Version {v}. Deine Einstellungen und Projekte bleiben erhalten."),
                        None => "Wird nur für Dein Benutzerkonto installiert. Administratorrechte sind nicht nötig.".into(),
                    });
                    ui.add_space(10.0);
                    ui.label(RichText::new("Ordner").strong());
                    ui.horizontal(|ui| {
                        ui.scope(|ui| {
                            ui.set_max_width(390.0);
                            ui.add(egui::Label::new(self.dir.display().to_string()).truncate()).on_hover_text(self.dir.display().to_string());
                        });
                        let hit = self.old.is_none() && ui.button("Ändern …").on_hover_text("Anderen Ordner wählen").clicked();
                        if let Some(d) = crate::files::folder("setup", hit, "Wohin soll TakeDeck?") {
                            self.dir = if d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("TakeDeck")) { d } else { d.join("TakeDeck") };
                        }
                    });
                    ui.add_space(6.0);
                    ui.checkbox(&mut self.desktop, "Symbol auf dem Desktop");
                    if *self.ffmpeg.lock().unwrap() == Some(false) {
                        ui.add_space(10.0);
                        ui.colored_label(Color32::from_rgb(240, 180, 90), "Für Videos, Aufnahme und Livestream fehlt noch das kostenlose Werkzeug „ffmpeg“.");
                        if ui.button("Seite mit ffmpeg öffnen").on_hover_text("https://ffmpeg.org/download.html").clicked() {
                            crate::report::open_page("https://ffmpeg.org/download.html");
                        }
                    }
                }
                Step::Work(t, share) => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(24.0));
                        ui.add(egui::Label::new(RichText::new(t).size(16.0)).wrap());
                    });
                    ui.add_space(10.0);
                    if let Some(k) = share {
                        ui.add(egui::ProgressBar::new(*k).show_percentage());
                    }
                    ui.label(RichText::new(format!("läuft seit {} s", self.begin.elapsed().as_secs())).color(Color32::from_gray(150)));
                }
                Step::Done => {
                    ui.label(RichText::new(if removing { "✔ TakeDeck ist entfernt." } else { "✔ TakeDeck ist installiert." }).size(18.0).color(Color32::from_rgb(110, 210, 140)));
                    if !removing {
                        ui.add_space(6.0);
                        ui.label("Es steht im Startmenü. Entfernen lässt es sich in den Windows-Einstellungen unter „Installierte Apps“.");
                    }
                }
                Step::Failed(e) => {
                    ui.label(RichText::new("Das hat nicht geklappt").size(18.0).color(Color32::from_rgb(240, 130, 130)));
                    ui.add_space(6.0);
                    ui.label(e);
                }
            }
        });
        // closing in the middle of the work: first stop cleanly
        if ctx.input(|i| i.viewport().close_requested()) && matches!(step, Step::Work(..)) {
            self.shared.stop.store(true, Ordering::Relaxed);
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        // an update goes straight back into the program
        if step == Step::Done && self.start && self.job == (Job::Install { update: true }) {
            // once only: a few more pictures follow until the window is gone
            self.start = false;
            match self.launch() {
                Ok(()) => close = true,
                Err(e) => *self.shared.step.lock().unwrap() = Step::Failed(e),
            }
        }
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(if matches!(step, Step::Work(..)) { 40 } else { 250 }));
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    type P = *mut c_void;
    /// HKEY_CURRENT_USER
    const USER: P = 0x8000_0001u32 as i32 as isize as P;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegSetKeyValueW(k: P, sub: *const u16, name: *const u16, kind: u32, data: *const c_void, len: u32) -> u32;
        fn RegGetValueW(k: P, sub: *const u16, name: *const u16, flags: u32, kind: *mut u32, data: *mut u16, len: *mut u32) -> i32;
        fn RegDeleteTreeW(k: P, sub: *const u16) -> u32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(r: P, how: u32) -> i32;
        fn CoCreateInstance(cls: *const [u8; 16], outer: P, ctx: u32, iid: *const [u8; 16], out: *mut P) -> i32;
        fn CoTaskMemFree(p: P);
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(id: *const [u8; 16], flags: u32, token: P, out: *mut *mut u16) -> i32;
    }

    fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain([0]).collect()
    }
    pub fn read(key: &str, name: &str) -> Option<String> {
        let mut b = vec![0u16; 2048];
        let mut len = b.len() as u32 * 2;
        // SAFETY: the buffer has the stated size; only text values are accepted (flag 2).
        let r = unsafe { RegGetValueW(USER, wide(key).as_ptr(), wide(name).as_ptr(), 2, std::ptr::null_mut(), b.as_mut_ptr(), &mut len) };
        (r == 0).then(|| String::from_utf16_lossy(&b[..(len as usize / 2).saturating_sub(1)]))
    }
    fn set(key: &str, name: &str, kind: u32, data: &[u8]) -> Result<(), String> {
        // SAFETY: pointer and length belong together.
        let r = unsafe { RegSetKeyValueW(USER, wide(key).as_ptr(), wide(name).as_ptr(), kind, data.as_ptr() as *const c_void, data.len() as u32) };
        (r == 0).then_some(()).ok_or(format!("Der Eintrag bei „Installierte Apps“ ließ sich nicht schreiben (Windows-Fehler {r})."))
    }
    pub fn write(key: &str, name: &str, v: &str) -> Result<(), String> {
        set(key, name, 1, &wide(v).iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<_>>())
    }
    pub fn write_number(key: &str, name: &str, v: u32) -> Result<(), String> {
        set(key, name, 4, &v.to_le_bytes())
    }
    pub fn delete(key: &str) {
        // SAFETY: plain call with a complete text.
        unsafe { RegDeleteTreeW(USER, wide(key).as_ptr()) };
    }

    const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
        let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
        [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
    }

    /// The user's desktop (also when it lies in a cloud folder).
    pub fn desktop() -> Option<PathBuf> {
        let id = guid(0xB4BFCC3A, 0xDB2C, 0x424C, [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41]);
        let mut p: *mut u16 = std::ptr::null_mut();
        // SAFETY: Windows gives a text ending in 0, which is freed afterwards.
        unsafe {
            let r = SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut p);
            let mut n = 0;
            while r == 0 && *p.add(n) != 0 {
                n += 1;
            }
            let s = (r == 0).then(|| PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(p, n))));
            CoTaskMemFree(p as P);
            s
        }
    }

    /// Makes the shortcut `link` to `exe`.
    pub fn shortcut(exe: &Path, link: &Path) -> Result<(), String> {
        if let Some(d) = link.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tail = [0xC0, 0, 0, 0, 0, 0, 0, 0x46];
        let (class, face, file) = (guid(0x00021401, 0, 0, tail), guid(0x000214F9, 0, 0, tail), guid(0x0000010B, 0, 0, tail));
        // SAFETY: the calls follow the published order of IShellLinkW and IPersistFile.
        let r = unsafe {
            CoInitializeEx(std::ptr::null_mut(), 0);
            let mut l: P = std::ptr::null_mut();
            let mut r = CoCreateInstance(&class, std::ptr::null_mut(), 1, &face, &mut l);
            if r >= 0 {
                let f = |k: usize| *(*(l as *const *const usize)).add(k);
                let text: unsafe extern "system" fn(P, *const u16) -> i32 = std::mem::transmute(f(20));
                r = text(l, wide(exe).as_ptr());
                let dir: unsafe extern "system" fn(P, *const u16) -> i32 = std::mem::transmute(f(9));
                dir(l, wide(exe.parent().unwrap_or(exe)).as_ptr());
                let say: unsafe extern "system" fn(P, *const u16) -> i32 = std::mem::transmute(f(7));
                say(l, wide("Live-Bildmischer").as_ptr());
                let query: unsafe extern "system" fn(P, *const [u8; 16], *mut P) -> i32 = std::mem::transmute(f(0));
                let mut p: P = std::ptr::null_mut();
                if r >= 0 {
                    r = query(l, &file, &mut p);
                }
                if r >= 0 {
                    let g = |k: usize| *(*(p as *const *const usize)).add(k);
                    let save: unsafe extern "system" fn(P, *const u16, i32) -> i32 = std::mem::transmute(g(6));
                    r = save(p, wide(link).as_ptr(), 1);
                    let free: unsafe extern "system" fn(P) -> u32 = std::mem::transmute(g(2));
                    free(p);
                }
                let free: unsafe extern "system" fn(P) -> u32 = std::mem::transmute(f(2));
                free(l);
            }
            r
        };
        (r >= 0).then_some(()).ok_or(format!("Die Verknüpfung {} ließ sich nicht anlegen (0x{:08X}).", link.display(), r as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("takedeck-setup-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    /// A small setup program with the given contents.
    fn pack(to: &Path, files: &[(&str, &[u8])]) {
        let mut out = Vec::new();
        let mut l = Vec::new();
        for (n, d) in files {
            l.push((n.to_string(), out.len() as u64, d.len() as u64));
            out.extend(*d);
        }
        let t = serde_json::to_vec(&l).unwrap();
        out.extend(&t);
        out.extend((t.len() as u64).to_le_bytes());
        out.extend(MAGIC);
        std::fs::write(to, out).unwrap();
    }

    #[test]
    fn files_are_swapped_whole_or_not_at_all() {
        let d = dir("tausch");
        let (setup, to) = (d.join("s.exe"), d.join("ziel"));
        let s = Shared::default();
        pack(&setup, &[(EXE, b"eins"), ("libomt.dll", b"dll1")]);
        put(&setup, &parts(&setup).unwrap(), &to, &s).unwrap();
        assert_eq!(std::fs::read(to.join(EXE)).unwrap(), b"eins");
        pack(&setup, &[(EXE, b"zwei!"), ("libomt.dll", b"dll2")]);
        let new = parts(&setup).unwrap();
        // the second file is held by somebody: the first one must come back
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _held = std::fs::OpenOptions::new().read(true).share_mode(1).open(to.join("libomt.dll")).unwrap();
            let e = put(&setup, &new, &to, &s).unwrap_err();
            assert!(e.contains("unverändert"), "{e}");
            assert_eq!(std::fs::read(to.join(EXE)).unwrap(), b"eins");
        }
        // TakeDeck still runs: waits, goes on by itself
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().read(true).share_mode(1).open(to.join(EXE)).unwrap()
        };
        std::thread::scope(|x| {
            let h = x.spawn(|| put(&setup, &new, &to, &s));
            std::thread::sleep(Duration::from_millis(2000));
            assert!(matches!(&*s.step.lock().unwrap(), Step::Work(t, None) if t.contains("läuft noch")));
            assert!(!h.is_finished());
            drop(held);
            h.join().unwrap().unwrap();
        });
        assert_eq!(std::fs::read(to.join(EXE)).unwrap(), b"zwei!");
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 2, "Reste");
        // stopped by the user
        s.stop.store(true, Ordering::Relaxed);
        assert!(put(&setup, &new, &to, &s).unwrap_err().contains("Abgebrochen"));
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn only_complete_setups_count() {
        let d = dir("teile");
        let f = d.join("s.exe");
        pack(&f, &[(EXE, b"abc")]);
        assert_eq!(parts(&f).unwrap()[0].len, 3);
        // cut off, foreign file name, plain program
        let b = std::fs::read(&f).unwrap();
        std::fs::write(&f, &b[..b.len() - 1]).unwrap();
        assert!(parts(&f).is_none());
        pack(&f, &[("..\\boese.exe", b"abc")]);
        assert!(parts(&f).is_none());
        assert!(parts(&std::env::current_exe().unwrap()).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
