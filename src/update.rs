//! Looks for a newer version on GitHub, downloads its setup program and checks it.
//! Nothing is ever installed without a click.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PAGE: &str = "https://github.com/Rain23Free/takedeck/releases/latest";
const FILES_AT: &str = "https://github.com/Rain23Free/takedeck/releases/download/";
const ASK: &str = "https://api.github.com/repos/Rain23Free/takedeck/releases/latest";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    /// The setup program; empty = this version only comes as an archive.
    pub url: String,
    pub size: u64,
    pub sha: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum State {
    #[default]
    Idle,
    Asking,
    Newest,
    Found(Release),
    /// Bytes loaded so far.
    Loading(Release, u64, Instant),
    Ready(Release, PathBuf),
    Failed(String),
}

#[derive(Default, Clone)]
pub struct Updater {
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

/// A stand-in for GitHub on this computer (tests only).
fn test_server() -> Option<String> {
    std::env::var("TAKEDECK_UPDATE_URL").ok().filter(|u| u.starts_with("http://127.0.0.1:"))
}

pub fn folder() -> PathBuf {
    crate::settings::config_dir().join("update")
}

/// Windows' own curl: checks certificates with the system's list, goes through proxies.
fn curl(url: &str) -> std::process::Command {
    let dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let mut c = std::process::Command::new(PathBuf::from(dir).join("System32").join("curl.exe"));
    let proto = if test_server().is_some() { "=http" } else { "=https" };
    c.args(["-sSL", "--fail", "--connect-timeout", "10", "--proto", proto, "--proto-redir", proto, "-A", "TakeDeck"]).arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.stdin(std::process::Stdio::null());
    c
}

fn why(code: Option<i32>) -> String {
    match code {
        Some(6 | 7) => "Keine Verbindung zum Internet.",
        Some(22) => "GitHub antwortet gerade nicht wie erwartet. Bitte später noch einmal versuchen.",
        Some(28) => "Die Verbindung ist zu langsam oder abgebrochen.",
        Some(35 | 51 | 60) => "Die sichere Verbindung zu GitHub kam nicht zustande. Stimmen Datum und Uhrzeit des Rechners?",
        Some(23) => "Die Datei ließ sich nicht speichern. Ist noch Platz auf dem Laufwerk?",
        _ => "Der Abruf ist fehlgeschlagen.",
    }
    .into()
}

/// 0.10.0 is newer than 0.9.3.
pub fn newer(a: &str, b: &str) -> bool {
    let n = |v: &str| -> Vec<u32> { v.trim_start_matches('v').split(['.', '-']).map_while(|p| p.parse().ok()).collect() };
    n(a) > n(b)
}

fn read(json: &[u8], files_at: &str) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|_| "Die Antwort von GitHub ist nicht lesbar.")?;
    let version = v["tag_name"].as_str().ok_or("Auf GitHub ist noch keine Fassung veröffentlicht.")?.trim_start_matches('v').to_string();
    let mut r = Release { version, notes: v["body"].as_str().unwrap_or("").replace('\r', ""), url: String::new(), size: 0, sha: String::new() };
    for a in v["assets"].as_array().into_iter().flatten() {
        let (name, url, sha) = (a["name"].as_str().unwrap_or(""), a["browser_download_url"].as_str().unwrap_or(""), a["digest"].as_str().unwrap_or(""));
        // only from our own page, only with a checksum
        if name.to_lowercase().ends_with("setup.exe") && url.starts_with(files_at) {
            if let Some(s) = sha.strip_prefix("sha256:") {
                (r.url, r.size, r.sha) = (url.into(), a["size"].as_u64().unwrap_or(0), s.to_lowercase());
            }
        }
    }
    Ok(r)
}

/// One line of the news, without the signs of the web page's markup.
#[derive(Debug, PartialEq)]
pub enum Line {
    Head(String),
    Point(String),
    Text(String),
}

/// `[words](address)` becomes `words`; stars and back-ticks go.
fn plain(t: &str) -> String {
    let (mut out, mut rest) = (String::new(), t);
    while let Some(a) = rest.find('[') {
        let link = rest[a..].find("](").and_then(|m| rest[a + m..].find(')').map(|z| (a + m, a + m + z)));
        let Some((m, z)) = link else { break };
        out.push_str(&rest[..a]);
        out.push_str(&rest[a + 1..m]);
        rest = &rest[z + 1..];
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "").trim().to_string()
}

/// The news for the window: from the heading "Neu" on (before it stands how to install), without checksums.
pub fn news(notes: &str) -> Vec<Line> {
    let mut all = Vec::new();
    for l in notes.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("SHA-256")) {
        let text = plain(l.trim_start_matches('#'));
        if text.is_empty() {
            continue;
        }
        let bold = l.len() > 4 && l.starts_with("**") && l.ends_with("**") && l.matches("**").count() == 2;
        all.push(if l.starts_with('#') || bold {
            Line::Head(text)
        } else if let Some(p) = l.strip_prefix("- ").or(l.strip_prefix("* ")) {
            Line::Point(plain(p))
        } else {
            Line::Text(text)
        });
    }
    if let Some(k) = all.iter().position(|l| matches!(l, Line::Head(h) if h.starts_with("Neu"))) {
        all.drain(..k);
    }
    all
}

fn sha256(file: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(file)?;
    let mut c = ring::digest::Context::new(&ring::digest::SHA256);
    let mut b = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            return Ok(c.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect());
        }
        c.update(&b[..n]);
    }
}

impl Updater {
    pub fn get(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub fn busy(&self) -> bool {
        matches!(*self.state.lock().unwrap(), State::Asking | State::Loading(..))
    }

    /// `quiet`: at the start of the program; trouble with the network is then no news.
    pub fn ask(&self, quiet: bool) {
        if self.busy() {
            return;
        }
        *self.state.lock().unwrap() = State::Asking;
        let state = self.state.clone();
        std::thread::spawn(move || {
            let own = test_server();
            let r = curl(own.as_deref().unwrap_or(ASK)).args(["--max-time", "20"]).output().map_err(|e| format!("Der Abruf ist nicht möglich: {e}")).and_then(|o| {
                if o.status.success() {
                    read(&o.stdout, own.as_deref().unwrap_or(FILES_AT))
                } else {
                    Err(why(o.status.code()))
                }
            });
            *state.lock().unwrap() = match r {
                Ok(r) if newer(&r.version, env!("CARGO_PKG_VERSION")) => State::Found(r),
                Ok(_) => {
                    // the setup of the last update has done its work
                    let _ = std::fs::remove_dir_all(folder());
                    State::Newest
                }
                Err(_) if quiet => State::Idle,
                Err(e) => State::Failed(e),
            };
        });
    }

    pub fn load(&self, r: Release) {
        if self.busy() {
            return;
        }
        self.stop.store(false, Ordering::Relaxed);
        *self.state.lock().unwrap() = State::Loading(r.clone(), 0, Instant::now());
        let (state, stop) = (self.state.clone(), self.stop.clone());
        std::thread::spawn(move || {
            let end = match fetch(&r, &state, &stop) {
                Ok(p) => State::Ready(r, p),
                Err(_) if stop.load(Ordering::Relaxed) => State::Found(r),
                Err(e) => State::Failed(e),
            };
            *state.lock().unwrap() = end;
        });
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn fetch(r: &Release, state: &Mutex<State>, stop: &AtomicBool) -> Result<PathBuf, String> {
    let dir = folder();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Der Ordner für das Update lässt sich nicht anlegen: {e}"))?;
    let (part, file) = (dir.join("laden.tmp"), dir.join("TakeDeck-Setup.exe"));
    let begin = Instant::now();
    // less than 1 KB/s for 30 s: given up
    let mut c = curl(&r.url).args(["--speed-limit", "1000", "--speed-time", "30", "-o"]).arg(&part).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map_err(|e| e.to_string())?;
    crate::tie::tie(&c);
    let end = loop {
        if let Some(s) = c.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        let n = std::fs::metadata(&part).map_or(0, |m| m.len());
        if stop.load(Ordering::Relaxed) || n > r.size + 1_000_000 {
            let _ = c.kill();
            let _ = c.wait();
            let _ = std::fs::remove_file(&part);
            return Err("Der Abruf wurde abgebrochen.".into());
        }
        *state.lock().unwrap() = State::Loading(r.clone(), n, begin);
        std::thread::sleep(Duration::from_millis(100));
    };
    if !end.success() {
        return Err(why(end.code()));
    }
    if sha256(&part).map_err(|e| e.to_string())? != r.sha {
        let _ = std::fs::remove_file(&part);
        return Err("Die geladene Datei ist beschädigt oder verändert (Prüfsumme falsch). Sie wurde gelöscht. Bitte noch einmal versuchen.".into());
    }
    std::fs::rename(&part, &file).map_err(|e| e.to_string())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_without_markup() {
        let t = "**Installieren:** `a.exe` starten.\n\n**Neu**\n- Setup mit [Hilfe](https://x.org/a) und `Taste`\n* zwei [offen\n\n## Behoben\n**Umstieg:** von Hand\n\nSHA-256 ZIP: ab";
        let (h, p, x) = (|s: &str| Line::Head(s.into()), |s: &str| Line::Point(s.into()), |s: &str| Line::Text(s.into()));
        assert_eq!(news(t), [h("Neu"), p("Setup mit Hilfe und Taste"), p("zwei [offen"), h("Behoben"), x("Umstieg: von Hand")]);
        assert_eq!(news("nur Text"), [x("nur Text")]);
        assert!(news("").is_empty() && news("**\n****\n#").is_empty());
    }

    #[test]
    fn versions_and_answers() {
        assert!(newer("0.10.0", "0.9.3") && newer("v1.0", "0.9.9") && !newer("0.3.0", "0.3.0") && !newer("0.2.9", "0.3.0") && !newer("unsinn", "0.1"));
        let j = |url: &str, digest: &str| format!(r#"{{"tag_name":"v9.1.0","body":"Neu\r\nmehr","assets":[{{"name":"a.zip","browser_download_url":"x"}},{{"name":"TakeDeck-9.1.0-Setup.exe","browser_download_url":"{url}","digest":"{digest}","size":5}}]}}"#);
        let good = format!("{FILES_AT}v9.1.0/TakeDeck-9.1.0-Setup.exe");
        let r = read(j(&good, "sha256:AB").as_bytes(), FILES_AT).unwrap();
        assert_eq!((r.version.as_str(), r.sha.as_str(), r.size, r.notes.as_str()), ("9.1.0", "ab", 5, "Neu\nmehr"));
        assert_eq!(r.url, good);
        // foreign address, no checksum: only the page is offered
        assert!(read(j("https://example.org/Setup.exe", "sha256:AB").as_bytes(), FILES_AT).unwrap().url.is_empty());
        assert!(read(j(&good, "").as_bytes(), FILES_AT).unwrap().url.is_empty());
        assert!(read(br#"{"message":"Not Found"}"#, FILES_AT).is_err());
        assert!(read(b"<html>", FILES_AT).is_err());
    }
}
