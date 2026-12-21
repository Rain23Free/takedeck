//! Video-call guests over the browser: a guest opens a link, allows camera and
//! microphone, and TakeDeck receives the picture and sound. The guest sees the
//! broadcast and hears the sum without their own voice.
//!
//! Browsers only allow camera access on encrypted pages, so this server speaks
//! HTTPS with a certificate TakeDeck makes itself (the browser shows a warning once).

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::{self, AudioBuf};

pub const SLOTS: usize = 4;

/// Everything about one guest place (1–4).
pub struct GuestSlot {
    /// Newest camera picture (JPEG) and its number.
    pub jpeg: Mutex<Option<Arc<Vec<u8>>>>,
    pub seq: AtomicU64,
    /// Guest microphone (48 kHz stereo).
    pub audio: AudioBuf,
    pub name: Mutex<String>,
    pub last_seen: Mutex<Option<Instant>>,
    /// Sound back to the guest: mono 24 kHz, with the absolute number of the first sample.
    pub back: Mutex<(u64, VecDeque<i16>)>,
}

impl GuestSlot {
    fn new() -> GuestSlot {
        GuestSlot {
            jpeg: Mutex::new(None),
            seq: AtomicU64::new(0),
            audio: audio::new_buf(),
            name: Mutex::new(String::new()),
            last_seen: Mutex::new(None),
            back: Mutex::new((0, VecDeque::new())),
        }
    }

    pub fn connected(&self) -> bool {
        self.last_seen.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(4))
    }

    /// Adds sound for the guest (stereo 48 kHz → mono 24 kHz), keeps the last 3 seconds.
    pub fn push_back(&self, stereo: &[f32]) {
        let mut b = self.back.lock().unwrap();
        for f in stereo.chunks_exact(4) {
            let v = (f[0] + f[1] + f[2] + f[3]) * 0.25;
            b.1.push_back((v.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        while b.1.len() > 72_000 {
            b.1.pop_front();
            b.0 += 1;
        }
    }
}

pub struct GuestShared {
    pub slots: Vec<GuestSlot>,
    /// Broadcast picture for the guests (JPEG).
    pub program: Mutex<Option<Arc<Vec<u8>>>>,
    pub password: Mutex<String>,
}

impl GuestShared {
    pub fn new() -> Arc<GuestShared> {
        Arc::new(GuestShared { slots: (0..SLOTS).map(|_| GuestSlot::new()).collect(), program: Mutex::new(None), password: Mutex::new(String::new()) })
    }
    pub fn any_connected(&self) -> bool {
        self.slots.iter().any(|s| s.connected())
    }
}

pub struct GuestServer {
    pub port: u16,
    stop: Arc<AtomicBool>,
    pub error: Arc<Mutex<String>>,
}

impl GuestServer {
    pub fn start(port: u16, shared: Arc<GuestShared>) -> GuestServer {
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(String::new()));
        let (st, err) = (stop.clone(), error.clone());
        std::thread::spawn(move || {
            if let Err(e) = serve(port, shared, &st) {
                *err.lock().unwrap() = e;
            }
        });
        GuestServer { port, stop, error }
    }
}

impl Drop for GuestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // wake the waiting accept() so the thread ends
        let _ = TcpStream::connect_timeout(&format!("127.0.0.1:{}", self.port).parse().unwrap(), Duration::from_millis(200));
    }
}

#[allow(deprecated)] // the ring provider is enough for a local video call
fn tls_config() -> Result<Arc<rustls::ServerConfig>, String> {
    let ip = crate::web::local_ip();
    let names = vec!["takedeck".to_string(), "localhost".to_string(), ip];
    let ck = rcgen::generate_simple_self_signed(names).map_err(|e| format!("Zertifikat: {e}"))?;
    let cert = ck.cert.der().clone();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(ck.key_pair.serialize_der()));
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(cfg))
}

fn serve(port: u16, shared: Arc<GuestShared>, stop: &AtomicBool) -> Result<(), String> {
    let cfg = tls_config()?;
    let l = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("Anschluss {port} ist belegt oder gesperrt ({e})"))?;
    for c in l.incoming() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(tcp) = c else { continue };
        let (cfg, shared) = (cfg.clone(), shared.clone());
        std::thread::spawn(move || {
            let _ = tcp.set_read_timeout(Some(Duration::from_secs(20)));
            let _ = tcp.set_nodelay(true);
            let Ok(conn) = rustls::ServerConnection::new(cfg) else { return };
            let mut s = rustls::StreamOwned::new(conn, tcp);
            // several requests over one connection (the guest page sends many small ones)
            while let Some(req) = read_request(&mut s) {
                let (status, ctype, body) = handle(&req, &shared);
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n",
                    body.len()
                );
                if s.write_all(head.as_bytes()).is_err() || s.write_all(&body).is_err() || s.flush().is_err() {
                    break;
                }
            }
        });
    }
    Ok(())
}

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn q(&self, k: &str) -> Option<&str> {
        self.query.iter().find(|p| p.0 == k).map(|p| p.1.as_str())
    }
}

fn read_request(s: &mut impl Read) -> Option<Request> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).ok()? == 0 || head.len() > 16_000 {
            return None;
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head).to_string();
    let mut lines = text.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut len = 0usize;
    for l in lines {
        let low = l.to_ascii_lowercase();
        if let Some(v) = low.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    if len > 4_000_000 {
        return None;
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
    let query = qs
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (crate::web::url_decode(k), crate::web::url_decode(v))
        })
        .collect();
    Some(Request { method, path: path.to_string(), query, body })
}

/// Answers one request: (status, content type, body).
pub fn handle(req: &Request, sh: &GuestShared) -> (&'static str, &'static str, Vec<u8>) {
    let pw = sh.password.lock().unwrap().clone();
    if !pw.is_empty() && req.q("pw") != Some(pw.as_str()) && req.path != "/" && req.path != "/gast" {
        return ("403 Forbidden", "text/plain; charset=utf-8", "Kennwort falsch".into());
    }
    let slot = req.q("gast").and_then(|g| g.parse::<usize>().ok()).filter(|g| (1..=SLOTS).contains(g)).map(|g| &sh.slots[g - 1]);
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/gast") => ("200 OK", "text/html; charset=utf-8", GUEST_PAGE.as_bytes().to_vec()),
        ("POST", "/bild") => {
            let Some(s) = slot else { return bad() };
            if req.body.len() < 4 || req.body[0] != 0xFF || req.body[1] != 0xD8 {
                return bad();
            }
            *s.jpeg.lock().unwrap() = Some(Arc::new(req.body.clone()));
            s.seq.fetch_add(1, Ordering::Relaxed);
            *s.last_seen.lock().unwrap() = Some(Instant::now());
            if let Some(n) = req.q("name") {
                let n: String = n.chars().take(40).collect();
                *s.name.lock().unwrap() = n;
            }
            ("200 OK", "text/plain", b"ok".to_vec())
        }
        ("POST", "/ton") => {
            let Some(s) = slot else { return bad() };
            let rate: u32 = req.q("rate").and_then(|r| r.parse().ok()).unwrap_or(48000);
            let mono: Vec<f32> = req.body.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            let st = crate::netvideo::planar_to_stereo(&mono, 1, mono.len(), mono.len(), rate);
            audio::push_samples(&s.audio, &st, 0.5);
            *s.last_seen.lock().unwrap() = Some(Instant::now());
            ("200 OK", "text/plain", b"ok".to_vec())
        }
        ("GET", "/sendung.jpg") => match sh.program.lock().unwrap().clone() {
            Some(j) => ("200 OK", "image/jpeg", j.to_vec()),
            None => ("404 Not Found", "text/plain", Vec::new()),
        },
        ("GET", "/hoeren") => {
            let Some(s) = slot else { return bad() };
            let from: u64 = req.q("ab").and_then(|v| v.parse().ok()).unwrap_or(0);
            let b = s.back.lock().unwrap();
            let end = b.0 + b.1.len() as u64;
            // a new listener (or one that fell behind) starts 0.2 s before the newest sound
            let start = if from < b.0 || from > end || end - from > 24_000 { end.saturating_sub(4_800).max(b.0) } else { from };
            let mut out = Vec::with_capacity(8 + (end - start) as usize * 2);
            out.extend(end.to_le_bytes());
            for v in b.1.iter().skip((start - b.0) as usize) {
                out.extend(v.to_le_bytes());
            }
            ("200 OK", "application/octet-stream", out)
        }
        _ => ("404 Not Found", "text/plain; charset=utf-8", "nicht gefunden".into()),
    }
}

/// Broadcast picture (RGBA, w×h) → small JPEG (640 wide) for the guests.
pub fn program_jpeg(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(w, h, rgba.to_vec())?;
    let tw = 640u32.min(w.max(2));
    let th = ((h as f32 * tw as f32 / w.max(1) as f32).round() as u32).max(2);
    let small = image::imageops::resize(&img, tw, th, image::imageops::FilterType::Triangle);
    let rgb = image::DynamicImage::ImageRgba8(small).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70).encode_image(&rgb).ok()?;
    Some(out)
}

fn bad() -> (&'static str, &'static str, Vec<u8>) {
    ("400 Bad Request", "text/plain", b"falsche Anfrage".to_vec())
}

const GUEST_PAGE: &str = r##"<!doctype html><html lang="de"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>TakeDeck – Gast</title>
<style>
body{margin:0;background:#15161a;color:#e8e8ea;font-family:system-ui,sans-serif}
header{padding:14px 18px;background:#22242b;font-weight:600}
main{display:flex;flex-wrap:wrap;gap:16px;padding:16px}
.box{flex:1 1 420px;background:#1d1f25;border-radius:14px;padding:12px}
video,img{width:100%;aspect-ratio:16/9;background:#000;border-radius:10px;object-fit:contain}
button{font-size:16px;padding:10px 16px;border-radius:20px;border:0;margin:6px 6px 0 0;background:#3a3d47;color:#fff;cursor:pointer}
button.go{background:#2f7d4f}button.end{background:#a33}
input{font-size:16px;padding:9px;border-radius:8px;border:1px solid #444;background:#111;color:#fff;width:220px}
#st{margin-top:8px;color:#9aa}
</style></head><body>
<header>TakeDeck · Videoanruf <span id="pl"></span></header>
<main>
<div class="box"><div>Ihr Bild</div><video id="me" autoplay muted playsinline></video>
<div><input id="nm" placeholder="Ihr Name"> <button class="go" id="go">Teilnehmen</button></div>
<div><button id="mic">Mikrofon aus</button><button id="cam">Kamera aus</button><button class="end" id="end">Auflegen</button></div>
<div id="st">Noch nicht verbunden.</div></div>
<div class="box"><div>Sendung</div><img id="pgm" alt=""></div>
</main>
<script>
const q=new URLSearchParams(location.search);const gast=q.get('gast')||'1';const pw=q.get('pw')||'';
document.getElementById('pl').textContent='– Platz '+gast;
const st=t=>document.getElementById('st').textContent=t;
let stream=null,run=false,micOn=true,camOn=true,ac=null,pos=0,next=0;
const u=(p,x)=>p+'?gast='+gast+'&pw='+encodeURIComponent(pw)+(x||'');
async function go(){
 try{stream=await navigator.mediaDevices.getUserMedia({video:{width:960,height:540},audio:{echoCancellation:true,noiseSuppression:true}});}
 catch(e){st('Kamera/Mikrofon nicht erlaubt: '+e.message);return;}
 document.getElementById('me').srcObject=stream;run=true;st('Verbunden – Sie sind in der Regie zu sehen.');
 const cv=document.createElement('canvas');cv.width=640;cv.height=360;const cx=cv.getContext('2d');let busy=false;
 setInterval(()=>{if(!run||busy)return;if(camOn){cx.drawImage(document.getElementById('me'),0,0,640,360);}else{cx.fillStyle='#000';cx.fillRect(0,0,640,360);}
  busy=true;cv.toBlob(b=>{fetch(u('bild','&name='+encodeURIComponent(document.getElementById('nm').value)),{method:'POST',body:b}).catch(()=>st('Verbindung unterbrochen …')).finally(()=>busy=false);},'image/jpeg',0.72);},66);
 ac=new AudioContext();const src=ac.createMediaStreamSource(stream);const pr=ac.createScriptProcessor(2048,1,1);let acc=[];
 pr.onaudioprocess=e=>{if(!run)return;const d=e.inputBuffer.getChannelData(0);acc.push(micOn?new Float32Array(d):new Float32Array(d.length));};
 src.connect(pr);pr.connect(ac.destination);
 setInterval(()=>{if(!run||!acc.length)return;const n=acc.reduce((a,b)=>a+b.length,0);const all=new Float32Array(n);let o=0;for(const a of acc){all.set(a,o);o+=a.length;}acc=[];
  fetch(u('ton','&rate='+ac.sampleRate),{method:'POST',body:all.buffer}).catch(()=>{});},100);
 hear();pic();
}
async function hear(){while(run){try{const r=await fetch(u('hoeren','&ab='+pos));const b=await r.arrayBuffer();const dv=new DataView(b);
  pos=Number(dv.getBigUint64(0,true));const n=(b.byteLength-8)/2;if(n>0){const ab=ac.createBuffer(1,n,24000);const ch=ab.getChannelData(0);
  for(let i=0;i<n;i++)ch[i]=dv.getInt16(8+i*2,true)/32768;const s=ac.createBufferSource();s.buffer=ab;s.connect(ac.destination);
  const t=Math.max(ac.currentTime+0.12,next);s.start(t);next=t+ab.duration;}}catch(e){}await new Promise(r=>setTimeout(r,120));}}
function pic(){if(!run)return;const im=document.getElementById('pgm');const n=new Image();n.onload=()=>{im.src=n.src;setTimeout(pic,250)};n.onerror=()=>setTimeout(pic,1000);n.src=u('sendung.jpg','&t='+Date.now());}
document.getElementById('go').onclick=go;
document.getElementById('mic').onclick=e=>{micOn=!micOn;e.target.textContent=micOn?'Mikrofon aus':'Mikrofon an';};
document.getElementById('cam').onclick=e=>{camOn=!camOn;e.target.textContent=camOn?'Kamera aus':'Kamera an';};
document.getElementById('end').onclick=()=>{run=false;if(stream)stream.getTracks().forEach(t=>t.stop());st('Aufgelegt.');};
</script></body></html>"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &str, path: &str, q: &[(&str, &str)], body: Vec<u8>) -> Request {
        Request { method: method.into(), path: path.into(), query: q.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), body }
    }

    #[test]
    fn guest_picture_sound_and_return() {
        let sh = GuestShared::new();
        let (st, _, page) = handle(&req("GET", "/", &[], vec![]), &sh);
        assert!(st.starts_with("200") && String::from_utf8_lossy(&page).contains("getUserMedia"));
        // picture
        let jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
        let (st, _, _) = handle(&req("POST", "/bild", &[("gast", "2"), ("name", "Anna")], jpg.clone()), &sh);
        assert!(st.starts_with("200"));
        assert_eq!(sh.slots[1].jpeg.lock().unwrap().as_ref().unwrap().as_slice(), jpg.as_slice());
        assert_eq!(*sh.slots[1].name.lock().unwrap(), "Anna");
        assert!(sh.slots[1].connected() && !sh.slots[0].connected());
        // sound 24 kHz mono → 48 kHz stereo
        let samples: Vec<u8> = [0.5f32; 100].iter().flat_map(|v| v.to_le_bytes()).collect();
        handle(&req("POST", "/ton", &[("gast", "2"), ("rate", "24000")], samples), &sh);
        assert_eq!(sh.slots[1].audio.lock().unwrap().len(), 400);
        // sound back to the guest
        sh.slots[1].push_back(&[0.25f32; 4800]);
        let (_, _, b) = handle(&req("GET", "/hoeren", &[("gast", "2"), ("ab", "0")], vec![]), &sh);
        let end = u64::from_le_bytes(b[0..8].try_into().unwrap());
        assert_eq!(end, 1200);
        assert_eq!((b.len() - 8) / 2, 1200);
        let (_, _, b2) = handle(&req("GET", "/hoeren", &[("gast", "2"), ("ab", "1200")], vec![]), &sh);
        assert_eq!(b2.len(), 8);
        // wrong place / not a picture
        assert!(handle(&req("POST", "/bild", &[("gast", "9")], vec![0xFF, 0xD8, 0, 0]), &sh).0.starts_with("400"));
        assert!(handle(&req("POST", "/bild", &[("gast", "1")], vec![1, 2, 3, 4]), &sh).0.starts_with("400"));
    }

    #[test]
    fn broadcast_picture_for_guests() {
        let (w, h) = (1280u32, 720u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|_| [200u8, 40, 40, 255]).collect();
        let j = program_jpeg(&rgba, w, h).unwrap();
        assert_eq!(&j[..2], &[0xFF, 0xD8]);
        let back = image::load_from_memory(&j).unwrap().to_rgb8();
        assert_eq!((back.width(), back.height()), (640, 360));
        let p = back.get_pixel(320, 180);
        assert!(p[0] > 170 && p[1] < 80, "{p:?}");
        let sh = GuestShared::new();
        *sh.program.lock().unwrap() = Some(Arc::new(j));
        let (st, ct, body) = handle(&req("GET", "/sendung.jpg", &[], vec![]), &sh);
        assert!(st.starts_with("200") && ct == "image/jpeg" && body.len() > 100);
    }

    #[test]
    fn https_server_answers() {
        let sh = GuestShared::new();
        let port = 18443;
        let srv = GuestServer::start(port, sh.clone());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(*srv.error.lock().unwrap(), "");
        // a plain (unencrypted) request must not get the page: the server only speaks HTTPS
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let _ = s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n");
        let mut buf = [0u8; 64];
        let n = s.read(&mut buf).unwrap_or(0);
        assert!(!String::from_utf8_lossy(&buf[..n]).contains("200 OK"));
        // a real encrypted request gets the guest page
        let page = https_get(port, "/?gast=1");
        assert!(page.contains("200 OK") && page.contains("getUserMedia"), "{}", &page[..page.len().min(200)]);
        drop(srv);
    }

    /// Test client that accepts TakeDeck's own certificate.
    #[allow(deprecated)]
    fn https_get(port: u16, path: &str) -> String {
        #[derive(Debug)]
        struct AcceptAll(Arc<rustls::crypto::CryptoProvider>);
        impl rustls::client::danger::ServerCertVerifier for AcceptAll {
            fn verify_server_cert(
                &self,
                _: &rustls::pki_types::CertificateDer<'_>,
                _: &[rustls::pki_types::CertificateDer<'_>],
                _: &rustls::pki_types::ServerName<'_>,
                _: &[u8],
                _: rustls::pki_types::UnixTime,
            ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(
                &self,
                m: &[u8],
                c: &rustls::pki_types::CertificateDer<'_>,
                d: &rustls::DigitallySignedStruct,
            ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
                rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
            }
            fn verify_tls13_signature(
                &self,
                m: &[u8],
                c: &rustls::pki_types::CertificateDer<'_>,
                d: &rustls::DigitallySignedStruct,
            ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
                rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
            }
            fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
                self.0.signature_verification_algorithms.supported_schemes()
            }
        }
        let prov = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(prov.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAll(prov)))
            .with_no_client_auth();
        let conn = rustls::ClientConnection::new(Arc::new(cfg), "takedeck".try_into().unwrap()).unwrap();
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut s = rustls::StreamOwned::new(conn, tcp);
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: takedeck\r\n\r\n").as_bytes()).unwrap();
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = s.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            if String::from_utf8_lossy(&out).contains("</html>") {
                break;
            }
        }
        String::from_utf8_lossy(&out).to_string()
    }
}
