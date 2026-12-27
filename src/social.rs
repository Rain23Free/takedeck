//! Viewer comments: Twitch chat (read without an account), YouTube live chat (with an own
//! API key) and comments typed in by hand. Comments can be shown as a lower third.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub from: String,
    pub text: String,
    /// "Twitch", "YouTube" or "Eingabe".
    pub origin: &'static str,
    pub time: String,
}

pub struct Feed {
    pub comments: Arc<Mutex<Vec<Comment>>>,
    pub state: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn now() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

/// One line of the Twitch chat → (name, text) for chat messages.
pub fn parse_twitch(line: &str) -> Option<(String, String)> {
    // optional tags first: "@display-name=Anna;… :anna!anna@anna.tmi.twitch.tv PRIVMSG #kanal :Hallo"
    let (tags, rest) = match line.strip_prefix('@') {
        Some(t) => t.split_once(' ')?,
        None => ("", line),
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix("PRIVMSG ")?;
    let (_, text) = rest.split_once(" :")?;
    let nick = prefix.split('!').next().unwrap_or(prefix).to_string();
    let display = tags.split(';').find_map(|t| t.strip_prefix("display-name=")).filter(|d| !d.is_empty()).map(String::from);
    Some((display.unwrap_or(nick), text.trim_end_matches(['\r', '\n']).to_string()))
}

impl Feed {
    /// Read a Twitch channel's chat (anonymous, nothing can be written).
    pub fn twitch(channel: &str) -> Feed {
        let comments = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::new(Mutex::new("verbindet …".to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let chan = channel.trim().trim_start_matches('#').trim_start_matches("https://www.twitch.tv/").trim_start_matches("twitch.tv/").to_lowercase();
        let (c, s, st) = (comments.clone(), state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match twitch_session(&chan, &c, &s, &st) {
                    Ok(()) => break,
                    Err(e) => {
                        *s.lock().unwrap() = format!("{e} – neuer Versuch in 5 s");
                        for _ in 0..50 {
                            if st.load(Ordering::Relaxed) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            }
        });
        Feed { comments, state, stop }
    }

    /// YouTube live chat of a running broadcast (needs an API key from the Google Cloud console).
    pub fn youtube(key: &str, video: &str) -> Feed {
        let comments = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::new(Mutex::new("verbindet …".to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let key = key.trim().to_string();
        let id = video_id(video);
        let (c, s, st) = (comments.clone(), state.clone(), stop.clone());
        std::thread::spawn(move || {
            let chat = match yt_get(&format!("https://www.googleapis.com/youtube/v3/videos?part=liveStreamingDetails&id={id}&key={key}")) {
                Ok(v) => v["items"][0]["liveStreamingDetails"]["activeLiveChatId"].as_str().map(String::from),
                Err(e) => {
                    *s.lock().unwrap() = e;
                    return;
                }
            };
            let Some(chat) = chat else {
                *s.lock().unwrap() = "Zu diesem Video läuft gerade kein Live-Chat".into();
                return;
            };
            *s.lock().unwrap() = "verbunden".into();
            let mut page = String::new();
            let mut first = true;
            while !st.load(Ordering::Relaxed) {
                let url = format!("https://www.googleapis.com/youtube/v3/liveChat/messages?liveChatId={chat}&part=snippet,authorDetails&key={key}{}", if page.is_empty() { String::new() } else { format!("&pageToken={page}") });
                let wait = match yt_get(&url) {
                    Ok(v) => {
                        page = v["nextPageToken"].as_str().unwrap_or("").to_string();
                        // old messages of the first answer are skipped
                        if !first {
                            if let Some(items) = v["items"].as_array() {
                                let mut l = c.lock().unwrap();
                                for it in items {
                                    let from = it["authorDetails"]["displayName"].as_str().unwrap_or("").to_string();
                                    let text = it["snippet"]["displayMessage"].as_str().unwrap_or("").to_string();
                                    if !text.is_empty() {
                                        l.push(Comment { from, text, origin: "YouTube", time: now() });
                                    }
                                }
                            }
                        }
                        first = false;
                        *s.lock().unwrap() = "verbunden".into();
                        v["pollingIntervalMillis"].as_u64().unwrap_or(5000).clamp(2000, 30000)
                    }
                    Err(e) => {
                        *s.lock().unwrap() = e;
                        10000
                    }
                };
                for _ in 0..wait / 100 {
                    if st.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        Feed { comments, state, stop }
    }
}

/// Video id from a YouTube link or the id itself.
pub fn video_id(v: &str) -> String {
    let v = v.trim();
    if let Some(i) = v.find("v=") {
        return v[i + 2..].split(['&', '#']).next().unwrap_or("").to_string();
    }
    for p in ["youtu.be/", "/live/", "/shorts/"] {
        if let Some(i) = v.find(p) {
            return v[i + p.len()..].split(['?', '&', '/']).next().unwrap_or("").to_string();
        }
    }
    v.to_string()
}

fn yt_get(url: &str) -> Result<serde_json::Value, String> {
    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args(["-s", "--max-time", "15"]).arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("Abruf nicht möglich: {e}"))?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|_| "YouTube antwortet nicht".to_string())?;
    if let Some(e) = v.get("error") {
        return Err(format!("YouTube: {}", e["message"].as_str().unwrap_or("Fehler")));
    }
    Ok(v)
}

fn twitch_session(chan: &str, c: &Arc<Mutex<Vec<Comment>>>, s: &Arc<Mutex<String>>, st: &Arc<AtomicBool>) -> Result<(), String> {
    let mut sock = TcpStream::connect("irc.chat.twitch.tv:6667").map_err(|e| format!("Twitch nicht erreichbar: {e}"))?;
    sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
    let nick = format!("justinfan{}", 10000 + (std::process::id() % 80000));
    write!(sock, "CAP REQ :twitch.tv/tags\r\nNICK {nick}\r\nJOIN #{chan}\r\n").map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(sock.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    while !st.load(Ordering::Relaxed) {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return Err("Verbindung zu Twitch getrennt".into()),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.to_string()),
        }
        let l = line.trim_end();
        if let Some(rest) = l.strip_prefix("PING") {
            let _ = write!(sock, "PONG{rest}\r\n");
        } else if l.contains(" 366 ") || l.contains(" ROOMSTATE ") {
            *s.lock().unwrap() = format!("verbunden mit #{chan}");
        } else if let Some((from, text)) = parse_twitch(l) {
            c.lock().unwrap().push(Comment { from, text, origin: "Twitch", time: now() });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_chat_lines_and_links() {
        let l = "@badge-info=;display-name=Anna_B;color=#FF0000 :anna_b!anna_b@anna_b.tmi.twitch.tv PRIVMSG #kanal :Hallo zusammen!";
        assert_eq!(parse_twitch(l), Some(("Anna_B".into(), "Hallo zusammen!".into())));
        assert_eq!(parse_twitch(":bernd!bernd@bernd.tmi.twitch.tv PRIVMSG #k :Test :) ok"), Some(("bernd".into(), "Test :) ok".into())));
        assert_eq!(parse_twitch(":tmi.twitch.tv 001 justinfan1 :Welcome"), None);
        assert_eq!(video_id("https://www.youtube.com/watch?v=abc123XYZ&t=4"), "abc123XYZ");
        assert_eq!(video_id("https://youtu.be/abc123XYZ?si=1"), "abc123XYZ");
        assert_eq!(video_id("https://www.youtube.com/live/abc123XYZ?feature=share"), "abc123XYZ");
    }

    /// Joins a real Twitch chat without an account (needs the internet).
    #[test]
    #[ignore]
    fn twitch_join() {
        let f = Feed::twitch("twitch");
        for _ in 0..100 {
            if f.state.lock().unwrap().starts_with("verbunden") {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("nicht verbunden: {}", f.state.lock().unwrap());
    }
}
