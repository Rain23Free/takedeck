//! Error reports: what went wrong is kept on this computer; the user looks at it and decides
//! whether it is passed on. Nothing is sent by itself.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;

const ISSUES: &str = "https://github.com/Rain23Free/takedeck/issues/new";
static SAID: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn log_file() -> PathBuf {
    crate::settings::config_dir().join("protokoll.txt")
}
fn mark_file() -> PathBuf {
    crate::settings::config_dir().join("laeuft.txt")
}
fn clock() -> String {
    chrono::Local::now().format("%d.%m.%Y %H:%M:%S").to_string()
}

/// Remembers a message shown to the user (the last 40).
pub fn said(msg: &str) {
    let mut s = SAID.lock().unwrap_or_else(|e| e.into_inner());
    s.push_back(format!("{} {msg}", clock()));
    if s.len() > 40 {
        s.pop_front();
    }
}

/// Watches over this run. Gives what is known about the last one if it did not end properly.
pub fn begin() -> Option<String> {
    let dir = crate::settings::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        let text = i.payload().downcast_ref::<String>().cloned().or_else(|| i.payload().downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
        let at = i.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("Nebenfaden").to_string();
        let entry = format!("{} TakeDeck {} Fehler in {at} ({thread}): {text}\n{}\n", clock(), env!("CARGO_PKG_VERSION"), std::backtrace::Backtrace::force_capture());
        // never let the file grow without end
        let mut old = std::fs::read_to_string(log_file()).unwrap_or_default();
        if old.len() > 60_000 {
            old.clear();
        }
        let _ = std::fs::write(log_file(), old + &entry);
        before(i);
    }));
    let me = std::process::id().to_string();
    let last = std::fs::read_to_string(mark_file()).ok();
    let running = last.as_deref().and_then(|l| l.lines().next()?.parse::<u32>().ok()).is_some_and(alive);
    if running {
        return None; // a second window: the first one keeps the mark
    }
    let _ = std::fs::write(mark_file(), format!("{me}\n{}", clock()));
    last.map(|l| {
        let since = l.lines().nth(1).unwrap_or("?").to_string();
        let log = std::fs::read_to_string(log_file()).unwrap_or_default();
        let tail: String = log.chars().rev().take(6000).collect::<Vec<_>>().into_iter().rev().collect();
        format!("Letzter Lauf (Start {since}) wurde nicht normal beendet.\n{tail}")
    })
}

/// A proper end.
pub fn end() {
    let mine = std::fs::read_to_string(mark_file()).ok().and_then(|l| l.lines().next().map(|p| p == std::process::id().to_string())).unwrap_or(false);
    if mine {
        let _ = std::fs::remove_file(mark_file());
        let _ = std::fs::remove_file(log_file());
    }
}

/// Does a TakeDeck with this number still run?
#[cfg(windows)]
fn alive(pid: u32) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(how: u32, inherit: i32, pid: u32) -> isize;
        fn CloseHandle(h: isize) -> i32;
        fn QueryFullProcessImageNameW(h: isize, flags: u32, name: *mut u16, len: *mut u32) -> i32;
    }
    // SAFETY: the buffer has the stated length; the handle is closed again.
    unsafe {
        let h = OpenProcess(0x1000, 0, pid);
        if h == 0 {
            return false;
        }
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        ok && String::from_utf16_lossy(&b[..n as usize]).to_lowercase().contains("takedeck")
    }
}
#[cfg(not(windows))]
fn alive(_: u32) -> bool {
    false
}

/// Takes out what is nobody's business: names, folders, addresses, everything in „quotes“.
pub fn clean(text: &str) -> String {
    let who: Vec<(String, &str)> = [("USERNAME", "[Benutzer]"), ("COMPUTERNAME", "[Rechner]")].iter().filter_map(|(v, w)| std::env::var(v).ok().filter(|n| n.chars().count() > 2).map(|n| (n, *w))).collect();
    text.lines().map(|l| clean_line(l, &who)).collect::<Vec<_>>().join("\n")
}

fn clean_line(line: &str, who: &[(String, &str)]) -> String {
    let c: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let at = |i: usize| c.get(i).copied().unwrap_or(' ');
    while i < c.len() {
        let fresh = i == 0 || !c[i - 1].is_alphanumeric();
        // a folder: up to the end of the line, only the kind of file stays
        if (fresh && c[i].is_ascii_alphabetic() && at(i + 1) == ':' && matches!(at(i + 2), '\\' | '/')) || (c[i] == '\\' && at(i + 1) == '\\') {
            let rest: String = c[i..].iter().collect();
            let kind = rest.rsplit(['\\', '/']).next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.chars().take_while(|c| c.is_alphanumeric()).take(8).collect::<String>()).unwrap_or_default();
            out.push_str("[Pfad]");
            if !kind.is_empty() {
                out.push('.');
                out.push_str(&kind);
            }
            break;
        }
        if c[i] == '„' {
            if let Some(e) = c[i..].iter().position(|x| matches!(x, '“' | '”' | '"')) {
                out.push_str("„…“");
                i += e + 1;
                continue;
            }
        }
        if fresh && c[i].is_alphanumeric() {
            let word: String = c[i..].iter().take_while(|x| !x.is_whitespace() && !matches!(x, '"' | '“' | ',' | ';' | ')' | '(')).collect();
            if let Some(k) = word.find("://") {
                out.push_str(&word[..k]);
                out.push_str("://[Adresse]");
                i += word.chars().count();
                continue;
            }
            if word.contains('@') {
                out.push_str("[Adresse]");
                i += word.chars().count();
                continue;
            }
            // number of a computer in the network (not this computer itself)
            let ip: String = word.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            let ip = ip.trim_end_matches('.');
            let quads: Vec<&str> = ip.split('.').collect();
            if quads.len() == 4 && quads.iter().all(|q| q.parse::<u8>().is_ok()) && !ip.starts_with("127.") && quads.iter().any(|q| q.len() > 1) {
                out.push_str("[Adresse]");
                i += ip.len();
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    for (name, word) in who {
        // regardless of capital letters
        let (low, n) = (out.to_lowercase(), name.to_lowercase());
        if low.len() == out.len() {
            let mut from = 0;
            let mut s = String::new();
            while let Some(k) = low[from..].find(&n) {
                s.push_str(&out[from..from + k]);
                s.push_str(word);
                from += k + n.len();
            }
            s.push_str(&out[from..]);
            out = s;
        } else {
            out = out.replace(name.as_str(), word);
        }
    }
    out
}

/// The whole report as the user sees it and as it is passed on.
pub fn text(story: &str, system: Option<&str>, crash: Option<&str>) -> String {
    let mut t = format!("TakeDeck {} · {} · {}\n", env!("CARGO_PKG_VERSION"), if crate::setup::is_installed_copy() { "installiert" } else { "ohne Installation" }, clock());
    if !story.trim().is_empty() {
        t += &format!("\nWas ist passiert?\n{}\n", story.trim());
    }
    let mut own = String::new();
    if let Some(c) = crash {
        own += &format!("\nAbsturz\n{c}\n");
    } else if let Ok(l) = std::fs::read_to_string(log_file()) {
        own += &format!("\nFehlerprotokoll\n{}\n", l.chars().take(6000).collect::<String>());
    }
    own += &format!("\nRechner\n{}\n", system.unwrap_or("(wird noch untersucht …)"));
    let s = SAID.lock().unwrap_or_else(|e| e.into_inner());
    own += &format!("\nLetzte Meldungen\n{}\n", if s.is_empty() { "keine".to_string() } else { s.iter().cloned().collect::<Vec<_>>().join("\n") });
    // the user's own words stay as they are
    t + &clean(&own)
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The page for a new report. The report itself waits in the clipboard: addresses must stay short.
pub fn issue_url(story: &str) -> String {
    let short: String = story.trim().lines().next().unwrap_or("").chars().take(60).collect();
    let title = if short.is_empty() { format!("Fehlerbericht zu TakeDeck {}", env!("CARGO_PKG_VERSION")) } else { short };
    let body = "Der Fehlerbericht liegt in der Zwischenablage: hier klicken, Strg+V drücken, durchsehen, absenden.\n\n";
    format!("{ISSUES}?title={}&body={}", encode(&title), encode(body))
}

/// Opens a page in the user's browser. While trying things out (own settings folder) it is only noted.
pub fn open_page(url: &str) {
    if std::env::var("TAKEDECK_CONFIG_DIR").is_ok_and(|d| !d.trim().is_empty()) {
        let _ = std::fs::write(crate::settings::config_dir().join("_seite.txt"), url);
        return;
    }
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(w: isize, verb: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32) -> isize;
        }
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // SAFETY: texts end in 0 and live through the call.
        let r = unsafe { ShellExecuteW(0, w("open").as_ptr(), w(url).as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
        if r <= 32 {
            crate::tell_plain(&format!("Der Browser ließ sich nicht öffnen. Die Adresse lautet:\n\n{}", url.split('?').next().unwrap_or(url)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_things_are_taken_out() {
        let who = vec![("Erika".to_string(), "[Benutzer]"), ("STUDIO-7".to_string(), "[Rechner]")];
        let c = |s: &str| clean_line(s, &who);
        assert_eq!(c("Gespeichert: C:\\Users\\Erika\\Kunde Maier\\Film 1.mp4"), "Gespeichert: [Pfad].mp4");
        assert_eq!(c("\\\\server\\freigabe\\x"), "[Pfad]");
        assert_eq!(c("„Interview Maier“ entfernt"), "„…“ entfernt");
        assert_eq!(c("Livestream rtmp://live.example.org/app/geheim-123 weg"), "Livestream rtmp://[Adresse] weg");
        assert_eq!(c("Mail an erika@example.org."), "Mail an [Adresse]");
        assert_eq!(c("Pult 192.168.0.12:80 / 127.0.0.1 antwortet"), "Pult [Adresse]:80 / 127.0.0.1 antwortet");
        assert_eq!(c("Gruß von ERIKA an studio-7"), "Gruß von [Benutzer] an [Rechner]");
        // what helps stays
        for s in ["src\\mixer.rs:120 index out of bounds", "Windows 11 10.0.26100", "Grafik: Karte (Treiber 32.0.15.7688)", "12:30:05 Aufnahme läuft", "ffmpeg version 9.0.1"] {
            assert_eq!(c(s), s);
        }
    }

    #[test]
    fn page_address_is_short_and_complete() {
        let u = issue_url(&"Ä & # ? = lang ".repeat(200));
        assert!(u.len() < 1500 && u.starts_with(ISSUES) && u.matches('&').count() == 1 && !u.contains(' ') && !u.contains('#'), "{u}");
    }
}
