//! Remote control in the browser (phone, tablet, second computer):
//! - `/`            control page (preview, send, cut, transitions, overlays, recording …)
//! - `/tally?n=3`   full-screen signal light for source 3 (red = on air, green = preview)
//! - `/api/state`   current state as JSON
//! - `/api/cmd?c=…` runs one Ablauf command (e.g. `Sendung 2`, `Übergang 1`, `Aufnahme`)
//! A password (if set) is asked by the browser (HTTP Basic).

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

#[derive(Serialize, Clone, Default)]
pub struct WebInput {
    pub n: usize,
    pub name: String,
    pub kind: String,
    pub program: bool,
    pub preview: bool,
    pub sound: bool,
}

#[derive(Serialize, Clone, Default)]
pub struct WebState {
    pub inputs: Vec<WebInput>,
    pub recording: bool,
    pub streaming: bool,
    pub black: bool,
    pub overlays: [usize; 8],
    pub transitions: Vec<String>,
}

pub struct WebServer {
    stop: Arc<AtomicBool>,
    pub port: u16,
    pub password: String,
    pub error: Arc<Mutex<String>>,
}

impl WebServer {
    pub fn start(port: u16, password: String, state: Arc<Mutex<WebState>>, cmds: Sender<String>) -> WebServer {
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(String::new()));
        {
            let (stop, error, pw) = (stop.clone(), error.clone(), password.clone());
            std::thread::spawn(move || {
                let l = match TcpListener::bind(("0.0.0.0", port)) {
                    Ok(l) => l,
                    Err(e) => {
                        *error.lock().unwrap() = format!("Port {port} ist belegt oder gesperrt: {e}");
                        return;
                    }
                };
                let _ = l.set_nonblocking(true);
                while !stop.load(Ordering::Relaxed) {
                    match l.accept() {
                        Ok((s, _)) => {
                            let (state, cmds, pw) = (state.clone(), cmds.clone(), pw.clone());
                            std::thread::spawn(move || {
                                let _ = s.set_nonblocking(false);
                                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                                handle(s, &state, &cmds, &pw);
                            });
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(40)),
                    }
                }
            });
        }
        WebServer { stop, port, password, error }
    }
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Address of this computer in the local network (no data is sent).
pub fn local_ip() -> String {
    static IP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IP.get_or_init(find_ip).clone()
}

fn find_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("10.255.255.255:9")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

fn handle(mut s: TcpStream, state: &Arc<Mutex<WebState>>, cmds: &Sender<String>, pw: &str) {
    let mut r = BufReader::new(match s.try_clone() {
        Ok(c) => c,
        Err(_) => return,
    });
    let mut first = String::new();
    if r.read_line(&mut first).is_err() {
        return;
    }
    let mut auth_ok = pw.is_empty();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        let low = h.to_ascii_lowercase();
        if low.starts_with("authorization:") {
            let v = h[14..].trim();
            if let Some(b) = v.strip_prefix("Basic ").or_else(|| v.strip_prefix("basic ")) {
                if let Some(dec) = b64_decode(b.trim()) {
                    let text = String::from_utf8_lossy(&dec).to_string();
                    let given = text.split_once(':').map_or(text.as_str(), |x| x.1);
                    auth_ok = given == pw;
                }
            }
        }
    }
    let target = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    if !auth_ok {
        let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"TakeDeck\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let param = |k: &str| -> Option<String> {
        query.split('&').find_map(|kv| {
            let (a, b) = kv.split_once('=').unwrap_or((kv, ""));
            (a == k).then(|| url_decode(b))
        })
    };
    let (ctype, body): (&str, Vec<u8>) = match path {
        "/" | "/index.html" => ("text/html; charset=utf-8", CONTROL_PAGE.as_bytes().to_vec()),
        "/tally" => ("text/html; charset=utf-8", TALLY_PAGE.as_bytes().to_vec()),
        "/api/state" => {
            let st = state.lock().unwrap().clone();
            ("application/json", serde_json::to_vec(&st).unwrap_or_default())
        }
        "/api/cmd" => match param("c") {
            Some(c) if !c.trim().is_empty() => {
                let _ = cmds.send(c);
                ("text/plain; charset=utf-8", b"OK".to_vec())
            }
            _ => ("text/plain; charset=utf-8", b"Befehl fehlt (?c=...)".to_vec()),
        },
        _ => {
            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot found");
            return;
        }
    };
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(&body);
}

pub(crate) fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

pub(crate) fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 2;
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let clean: Vec<u8> = s.bytes().filter(|c| *c != b'=').collect();
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (k, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * k);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

const CONTROL_PAGE: &str = r#"<!doctype html><html lang="de"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>TakeDeck Fernsteuerung</title>
<style>
body{margin:0;font-family:system-ui,sans-serif;background:#18181b;color:#eee}
header{display:flex;align-items:center;gap:10px;padding:10px 14px;background:#222327;position:sticky;top:0}
header b{color:#7aa7e6;font-size:18px} #st{margin-left:auto;font-size:13px;color:#aaa}
h2{font-size:14px;color:#aaa;margin:14px 14px 6px;font-weight:600}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:8px;padding:0 14px}
.card{background:#2c2d32;border-radius:12px;padding:8px;border:2px solid #3a3a40}
.card.pgm{border-color:#d63031}.card.pvw{border-color:#2eaa56}
.card .n{font-size:12px;color:#999}.card .t{font-weight:600;margin:2px 0 6px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}
button{border:0;border-radius:18px;padding:9px 12px;margin:2px;background:#42424a;color:#fff;font-size:14px;cursor:pointer}
button:active{filter:brightness(1.4)} .row{padding:0 14px;display:flex;flex-wrap:wrap;gap:4px}
.red{background:#b3282b}.green{background:#23864a}.blue{background:#2d5fa0}.on{outline:2px solid #fff}
#msg{position:fixed;bottom:10px;left:50%;transform:translateX(-50%);background:#000c;padding:8px 14px;border-radius:16px;display:none}
</style></head><body>
<header><b>TakeDeck</b><span>Fernsteuerung</span><span id="st">verbinde …</span></header>
<h2>Mischen</h2>
<div class="row" id="trans"></div>
<div class="row"><button onclick="cmd('Schnitt')">Schnitt</button><button id="ftb" onclick="cmd('Schwarzblende')">Schwarzblende</button>
<button id="rec" onclick="cmd('Aufnahme')">Aufnahme</button><button id="live" onclick="cmd('Stream')">Livestream</button>
<button onclick="cmd('Wiederholung')">Wiederholung</button><button onclick="cmd('Momentaufnahme')">Momentaufnahme</button></div>
<h2>Quellen</h2><div class="grid" id="inputs"></div>
<div id="msg"></div>
<script>
let st=null;
function cmd(c){fetch('/api/cmd?c='+encodeURIComponent(c)).then(()=>{flash(c);setTimeout(load,150)})}
function flash(t){const m=document.getElementById('msg');m.textContent='✓ '+t;m.style.display='block';clearTimeout(m._t);m._t=setTimeout(()=>m.style.display='none',900)}
function load(){fetch('/api/state').then(r=>r.json()).then(s=>{st=s;draw();document.getElementById('st').textContent='verbunden'}).catch(()=>document.getElementById('st').textContent='keine Verbindung')}
function draw(){
 const tr=document.getElementById('trans');tr.innerHTML='';
 st.transitions.forEach((t,i)=>{const b=document.createElement('button');b.className='blue';b.textContent=(i+1)+' · '+t;b.onclick=()=>cmd('Übergang '+(i+1));tr.appendChild(b)});
 document.getElementById('ftb').className=st.black?'red':'';
 document.getElementById('rec').className=st.recording?'red':'';
 document.getElementById('live').className=st.streaming?'red':'';
 const g=document.getElementById('inputs');g.innerHTML='';
 st.inputs.forEach(i=>{const d=document.createElement('div');d.className='card'+(i.program?' pgm':i.preview?' pvw':'');
  let ov='';for(let k=1;k<=8;k++){ov+=`<button class="${st.overlays[k-1]==i.n?'on':''}" onclick="cmd('Einblendung ${k} '+(st.overlays[${k-1}]==${i.n}?'aus':'${i.n}'))">E${k}</button>`}
  d.innerHTML=`<div class="n">${i.n} · ${i.kind}</div><div class="t"></div>
  <button class="green" onclick="cmd('Vorschau ${i.n}')">Vorschau</button><button class="red" onclick="cmd('Sendung ${i.n}')">Senden</button><br>${ov}`;
  d.querySelector('.t').textContent=i.name;g.appendChild(d)});
}
load();setInterval(load,700);
</script></body></html>"#;

const TALLY_PAGE: &str = r#"<!doctype html><html lang="de"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>TakeDeck Signallicht</title>
<style>html,body{margin:0;height:100%;font-family:system-ui,sans-serif;color:#fff;background:#111}
#box{height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;transition:background .15s}
#name{font-size:9vw;font-weight:700;text-align:center}#state{font-size:5vw;opacity:.85}
#pick{padding:20px}a{display:block;color:#fff;background:#333;margin:8px 0;padding:16px;border-radius:12px;text-decoration:none;font-size:20px}</style></head>
<body><div id="pick"></div><div id="box" style="display:none"><div id="name"></div><div id="state"></div></div>
<script>
const n=parseInt(new URLSearchParams(location.search).get('n')||'0');
function load(){fetch('/api/state').then(r=>r.json()).then(s=>{
 if(!n){const p=document.getElementById('pick');p.innerHTML='<h2>Signallicht für welche Quelle?</h2>';
  s.inputs.forEach(i=>{const a=document.createElement('a');a.href='/tally?n='+i.n;a.textContent=i.n+' · '+i.name;p.appendChild(a)});return}
 const i=s.inputs.find(x=>x.n==n);const b=document.getElementById('box');b.style.display='flex';
 document.getElementById('name').textContent=i?i.name:('Quelle '+n);
 const on=i&&i.program,pv=i&&i.preview;
 b.style.background=on?'#c4161c':pv?'#178a3c':'#111';
 document.getElementById('state').textContent=on?'AUF SENDUNG':pv?'Vorschau':'frei';
}).catch(()=>{document.getElementById('state').textContent='keine Verbindung'})}
load();setInterval(load,300);
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn get(port: u16, path: &str, auth: Option<&str>) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let a = auth.map(|a| format!("Authorization: Basic {a}\r\n")).unwrap_or_default();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n{a}\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn remote_control_works() {
        let state = Arc::new(Mutex::new(WebState {
            inputs: vec![WebInput { n: 1, name: "Kamera 1".into(), kind: "Kamera live".into(), program: true, preview: false, sound: true }],
            transitions: vec!["Blende".into()],
            ..Default::default()
        }));
        let (tx, rx) = std::sync::mpsc::channel();
        let _srv = WebServer::start(18931, String::new(), state, tx);
        std::thread::sleep(Duration::from_millis(300));
        let page = get(18931, "/", None);
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("TakeDeck Fernsteuerung"));
        let st = get(18931, "/api/state", None);
        assert!(st.contains("\"name\":\"Kamera 1\"") && st.contains("\"program\":true"));
        let ok = get(18931, "/api/cmd?c=Sendung%202", None);
        assert!(ok.ends_with("OK"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "Sendung 2");
        assert!(get(18931, "/tally?n=1", None).contains("Signallicht"));
        assert!(get(18931, "/nix", None).starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn password_is_checked() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let _srv = WebServer::start(18932, "geheim".into(), Arc::new(Mutex::new(WebState::default())), tx);
        std::thread::sleep(Duration::from_millis(300));
        assert!(get(18932, "/api/state", None).starts_with("HTTP/1.1 401"));
        // "x:geheim" in Base64
        assert!(get(18932, "/api/state", Some("eDpnZWhlaW0=")).starts_with("HTTP/1.1 200"));
        assert!(get(18932, "/api/state", Some("eDpmYWxzY2g=")).starts_with("HTTP/1.1 401"));
    }

    #[test]
    fn decoding() {
        assert_eq!(url_decode("%C3%9Cbergang+1"), "Übergang 1");
        assert_eq!(b64_decode("eDpnZWhlaW0=").unwrap(), b"x:geheim");
    }
}
