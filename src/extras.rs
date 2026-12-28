//! Helpers for special sources and sound-only recording:
//! picture series, DVD folders, single windows, presentations, WAV files.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const SEQ_EXT: [&str; 8] = ["png", "jpg", "jpeg", "bmp", "tga", "tif", "tiff", "webp"];

/// ffmpeg file pattern and first number of a numbered picture series in `folder`.
pub fn sequence_pattern(folder: &str) -> Result<(String, u64), String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .map_err(|_| "Ordner nicht lesbar".to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| SEQ_EXT.contains(&e.to_string_lossy().to_lowercase().as_str())))
        .collect();
    files.sort();
    let first = files.first().ok_or("Keine Bilder im Ordner")?;
    let stem = first.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = first.extension().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let digits: String = {
        let mut d: Vec<char> = stem.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
        d.reverse();
        d.into_iter().collect()
    };
    if digits.is_empty() {
        return Err("Bildnamen brauchen eine fortlaufende Nummer am Ende (z. B. bild_0001.png)".into());
    }
    let prefix = &stem[..stem.len() - digits.len()];
    let start: u64 = digits.parse().unwrap_or(0);
    let pattern = Path::new(folder).join(format!("{prefix}%0{}d.{ext}", digits.len()));
    Ok((pattern.to_string_lossy().replace('\\', "/"), start))
}

/// The main film of a DVD folder (VIDEO_TS): its parts joined for ffmpeg ("concat:a|b|c").
pub fn dvd_path(folder: &Path) -> Result<String, String> {
    let dir = if folder.join("VIDEO_TS").is_dir() { folder.join("VIDEO_TS") } else { folder.to_path_buf() };
    let mut sets: std::collections::BTreeMap<String, Vec<(u32, PathBuf, u64)>> = Default::default();
    for e in std::fs::read_dir(&dir).map_err(|_| "Ordner nicht lesbar".to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().to_uppercase();
        // VTS_01_1.VOB … ; part 0 is the menu
        if let Some(rest) = name.strip_prefix("VTS_").and_then(|r| r.strip_suffix(".VOB")) {
            let mut it = rest.split('_');
            if let (Some(set), Some(part)) = (it.next(), it.next().and_then(|p| p.parse::<u32>().ok())) {
                if part > 0 {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    sets.entry(set.to_string()).or_default().push((part, e.path(), size));
                }
            }
        }
    }
    let mut best = sets
        .into_values()
        .max_by_key(|v| v.iter().map(|f| f.2).sum::<u64>())
        .ok_or("Keine DVD-Filmdateien (VTS_…VOB) gefunden – bitte den Ordner VIDEO_TS oder das DVD-Laufwerk wählen")?;
    best.sort_by_key(|f| f.0);
    Ok(format!("concat:{}", best.iter().map(|f| f.1.to_string_lossy().to_string()).collect::<Vec<_>>().join("|")))
}

/// Titles of the visible windows (for capturing a single window).
#[cfg(windows)]
pub fn window_titles() -> Vec<String> {
    type Hwnd = isize;
    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(Hwnd, isize) -> i32, data: isize) -> i32;
        fn GetWindowTextW(h: Hwnd, buf: *mut u16, max: i32) -> i32;
        fn IsWindowVisible(h: Hwnd) -> i32;
    }
    extern "system" fn each(h: Hwnd, data: isize) -> i32 {
        // SAFETY: `data` is the address of the Vec below, alive during EnumWindows.
        unsafe {
            if IsWindowVisible(h) == 0 {
                return 1;
            }
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(h, buf.as_mut_ptr(), 256);
            if n > 0 {
                let list = &mut *(data as *mut Vec<String>);
                list.push(String::from_utf16_lossy(&buf[..n as usize]));
            }
        }
        1
    }
    let mut list: Vec<String> = Vec::new();
    // SAFETY: the callback only writes into `list`, which outlives the call.
    unsafe {
        EnumWindows(each, &mut list as *mut Vec<String> as isize);
    }
    list.retain(|t| !t.trim().is_empty() && t != "Program Manager");
    list.sort();
    list.dedup();
    list
}

#[cfg(not(windows))]
pub fn window_titles() -> Vec<String> {
    Vec::new()
}

/// A running conversion of a presentation into pictures (done by PowerPoint).
pub struct SlideExport {
    child: Child,
    pub folder: PathBuf,
    pub id: u32,
}

impl SlideExport {
    pub fn start(file: &Path, id: u32) -> Result<SlideExport, String> {
        let folder = std::env::temp_dir().join("takedeck_folien").join(format!("{}_{}", id, chrono::Local::now().format("%H%M%S")));
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let q = |p: &Path| p.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$ErrorActionPreference='Stop'; try {{ $pp = New-Object -ComObject PowerPoint.Application }} catch {{ Write-Output 'KEIN_POWERPOINT'; exit 3 }}; \
             $pr = $pp.Presentations.Open('{}', $true, $false, $false); \
             foreach ($s in $pr.Slides) {{ $s.Export(('{}\\Folie_{{0:D3}}.png' -f $s.SlideIndex), 'PNG', 1920, 1080) }}; \
             $pr.Close(); if ($pp.Presentations.Count -eq 0) {{ $pp.Quit() }}",
            q(file),
            q(&folder)
        );
        let mut cmd = Command::new("powershell");
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let child = cmd.spawn().map_err(|e| format!("PowerShell ließ sich nicht starten: {e}"))?;
        Ok(SlideExport { child, folder, id })
    }

    /// Pictures already written.
    pub fn done_count(&self) -> usize {
        std::fs::read_dir(&self.folder).map(|d| d.count()).unwrap_or(0)
    }

    /// None while running; Ok(folder) or Err(message) at the end.
    pub fn poll(&mut self) -> Option<Result<PathBuf, String>> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(st)) => {
                let mut out = String::new();
                if let Some(mut o) = self.child.stdout.take() {
                    let _ = o.read_to_string(&mut out);
                }
                if out.contains("KEIN_POWERPOINT") {
                    Some(Err("PowerPoint ist auf diesem Rechner nicht installiert. Tipp: Folien als Bilder speichern und als Diashow hinzufügen.".into()))
                } else if self.done_count() == 0 {
                    Some(Err(format!("Präsentation ließ sich nicht umwandeln (Code {})", st.code().unwrap_or(-1))))
                } else {
                    Some(Ok(self.folder.clone()))
                }
            }
            Err(e) => Some(Err(e.to_string())),
        }
    }

    pub fn cancel(&mut self) {
        let _ = self.child.kill();
    }
}

/// WAV header for 48 kHz stereo 32-bit float with `n` bytes of sound.
pub fn wav_header(n: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(44);
    h.extend(b"RIFF");
    h.extend((36 + n).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend(3u16.to_le_bytes());
    h.extend(2u16.to_le_bytes());
    h.extend(48000u32.to_le_bytes());
    h.extend((48000u32 * 8).to_le_bytes());
    h.extend(8u16.to_le_bytes());
    h.extend(32u16.to_le_bytes());
    h.extend(b"data");
    h.extend(n.to_le_bytes());
    h
}

/// Records only the sound into a WAV file; sound blocks come from the mixer.
pub struct WavRecorder {
    stop: Arc<AtomicBool>,
    pub path: String,
}

impl WavRecorder {
    pub fn start(path: String, rx: Receiver<Vec<f32>>) -> Result<WavRecorder, String> {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| format!("Datei nicht anlegbar: {e}"))?);
        f.write_all(&wav_header(0)).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        std::thread::spawn(move || {
            let mut bytes: u64 = 0;
            while !st.load(Ordering::Relaxed) {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(block) => {
                        for v in &block {
                            let _ = f.write_all(&v.to_le_bytes());
                        }
                        bytes += block.len() as u64 * 4;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
            }
            let _ = f.flush();
            let _ = f.seek(SeekFrom::Start(0));
            let _ = f.write_all(&wav_header(bytes.min(u32::MAX as u64 - 64) as u32));
            let _ = f.flush();
        });
        Ok(WavRecorder { stop, path })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for WavRecorder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Official download of the free NDI runtime (the makers' own link for programs that use NDI).
pub const NDI_RUNTIME_URL: &str = "https://ndi.link/NDIRedistV6";

#[derive(Clone, PartialEq, Debug)]
pub enum NdiStep {
    Download { got: u64, total: u64 },
    /// Waiting for Windows' permission and the installer.
    Install,
    Done,
    Failed(String),
    Cancelled,
}

/// Fetches and installs the free NDI runtime in the background.
pub struct NdiInstall {
    pub step: Arc<std::sync::Mutex<NdiStep>>,
    cancel: Arc<AtomicBool>,
}

impl NdiInstall {
    pub fn start() -> NdiInstall {
        let step = Arc::new(std::sync::Mutex::new(NdiStep::Download { got: 0, total: 0 }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (st, c) = (step.clone(), cancel.clone());
        std::thread::spawn(move || {
            let res = ndi_download(&st, &c).and_then(|file| {
                if c.load(Ordering::Relaxed) {
                    return Err(String::new());
                }
                *st.lock().unwrap() = NdiStep::Install;
                run_elevated_and_wait(&file, "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-")
            });
            let end = match res {
                _ if c.load(Ordering::Relaxed) => NdiStep::Cancelled,
                Ok(0) => {
                    crate::netvideo::ndi_retry_now();
                    match crate::netvideo::available(crate::netvideo::Proto::Ndi) {
                        Ok(()) => NdiStep::Done,
                        Err(e) => NdiStep::Failed(format!("Installiert, aber noch nicht nutzbar: {e}")),
                    }
                }
                Ok(code) => NdiStep::Failed(format!("Das NDI-Installationsprogramm meldet Fehler {code}.")),
                Err(e) => NdiStep::Failed(e),
            };
            *st.lock().unwrap() = end;
        });
        NdiInstall { step, cancel }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Downloads the runtime installer with Windows' own curl; shows how far it is.
fn ndi_download(step: &std::sync::Mutex<NdiStep>, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("TakeDeck-NDI");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Ordner für den Download: {e}"))?;
    let file = dir.join("NDI-Runtime-Setup.exe");
    let _ = std::fs::remove_file(&file);
    let mut head = Command::new("curl.exe");
    head.args(["-sIL", "--max-time", "20", NDI_RUNTIME_URL]);
    #[cfg(windows)]
    head.creation_flags(0x0800_0000);
    let total = head
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .and_then(|t| t.lines().filter_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<u64>().ok())).last())
        .unwrap_or(0);
    let mut cmd = Command::new("curl.exe");
    cmd.args(["-L", "--fail", "-s", "--retry", "2", "--max-time", "600", "-o"]).arg(&file).arg(NDI_RUNTIME_URL).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().map_err(|e| format!("Download ließ sich nicht starten (curl fehlt?): {e}"))?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(String::new());
        }
        let got = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        *step.lock().unwrap() = NdiStep::Download { got, total };
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(Some(_)) => return Err("Download der NDI-Laufzeit fehlgeschlagen – Internetverbindung prüfen.".into()),
            Ok(None) => std::thread::sleep(Duration::from_millis(150)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let mut start = [0u8; 2];
    let ok = std::fs::File::open(&file).and_then(|mut f| f.read_exact(&mut start)).is_ok() && &start == b"MZ";
    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    if !ok || size < 1_000_000 {
        return Err("Die heruntergeladene Datei ist kein Installationsprogramm.".into());
    }
    Ok(file)
}

/// Starts a program with administrator rights (Windows asks once) and waits for its exit code.
#[cfg(windows)]
fn run_elevated_and_wait(file: &Path, params: &str) -> Result<u32, String> {
    use std::os::windows::ffi::OsStrExt;
    #[repr(C)]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: isize,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
        inst_app: isize,
        id_list: *mut std::ffi::c_void,
        class: *const u16,
        hkey_class: isize,
        hot_key: u32,
        icon_or_monitor: isize,
        process: isize,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(info: *mut ShellExecuteInfoW) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn WaitForSingleObject(h: isize, ms: u32) -> u32;
        fn GetExitCodeProcess(h: isize, code: *mut u32) -> i32;
        #[allow(clashing_extern_declarations)]
        fn CloseHandle(h: isize) -> i32;
        fn GetLastError() -> u32;
    }
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() };
    let verb = wide("runas".as_ref());
    let f = wide(file.as_os_str());
    let p = wide(params.as_ref());
    let mut info = ShellExecuteInfoW {
        cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        f_mask: 0x40 | 0x100, // keep the process handle, run synchronously
        hwnd: 0,
        verb: verb.as_ptr(),
        file: f.as_ptr(),
        parameters: p.as_ptr(),
        directory: std::ptr::null(),
        show: 0,
        inst_app: 0,
        id_list: std::ptr::null_mut(),
        class: std::ptr::null(),
        hkey_class: 0,
        hot_key: 0,
        icon_or_monitor: 0,
        process: 0,
    };
    // SAFETY: `info` is fully set up and its strings live until the call returns.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            let e = GetLastError();
            return Err(if e == 1223 {
                "Die Windows-Abfrage wurde abgelehnt – NDI wurde nicht installiert.".into()
            } else {
                format!("Installation ließ sich nicht starten (Fehler {e}).")
            });
        }
        if info.process == 0 {
            return Ok(0);
        }
        while WaitForSingleObject(info.process, 500) == 0x102 {}
        let mut code = 0u32;
        GetExitCodeProcess(info.process, &mut code);
        CloseHandle(info.process);
        Ok(code)
    }
}

#[cfg(not(windows))]
fn run_elevated_and_wait(_file: &Path, _params: &str) -> Result<u32, String> {
    Err("Nur unter Windows".into())
}

/// Packet size of the Windows-Media stream (fixed, so late viewers can join at a packet border).
pub const ASF_PACKET: usize = 3200;

struct RelayClient {
    tx: std::sync::mpsc::SyncSender<Arc<Vec<u8>>>,
    aligned: bool,
}

#[derive(Default)]
struct RelayState {
    /// Header + start of the data part: every viewer gets this first.
    prefix: Option<Arc<Vec<u8>>>,
    clients: Vec<RelayClient>,
}

/// Hands a running Windows-Media recording (WMV/ASF) to viewers in the network:
/// ffmpeg sends the stream to a local port, viewers open http://<address>:<port>/ (VLC, Windows Media Player …).
pub struct AsfRelay {
    /// Port ffmpeg sends to (only on this computer).
    pub local_port: u16,
    pub port: u16,
    pub viewers: Arc<std::sync::atomic::AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl AsfRelay {
    pub fn start(port: u16) -> Result<AsfRelay, String> {
        use std::net::TcpListener;
        let local = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Stream-Verteiler: {e}"))?;
        let local_port = local.local_addr().map_err(|e| e.to_string())?.port();
        let public = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("Anschluss {port} für den WMV-Stream ist belegt oder gesperrt ({e})"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let viewers = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let state = Arc::new(std::sync::Mutex::new(RelayState::default()));
        // the recording's stream comes in here
        {
            let (st, state) = (stop.clone(), state.clone());
            std::thread::spawn(move || {
                let _ = local.set_nonblocking(true);
                let mut src = loop {
                    if st.load(Ordering::Relaxed) {
                        return;
                    }
                    match local.accept() {
                        Ok((s, _)) => break s,
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                };
                let _ = src.set_nonblocking(false);
                let _ = src.set_read_timeout(Some(Duration::from_millis(500)));
                let mut head: Vec<u8> = Vec::new();
                let mut prefix_len: Option<usize> = None;
                let mut pos: usize = 0; // bytes of packets passed on so far
                let mut buf = vec![0u8; 64 * 1024];
                while !st.load(Ordering::Relaxed) {
                    let n = match src.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
                        Err(_) => break,
                    };
                    let chunk = &buf[..n];
                    if prefix_len.is_none() || head.len() < prefix_len.unwrap() {
                        head.extend_from_slice(chunk);
                        if prefix_len.is_none() && head.len() >= 24 {
                            // header object: 16 byte id + 8 byte size; then the data object start (50 bytes)
                            let hs = u64::from_le_bytes(head[16..24].try_into().unwrap()) as usize;
                            prefix_len = Some(hs + 50);
                        }
                        match prefix_len {
                            Some(pl) if head.len() >= pl => {
                                let rest = head.split_off(pl);
                                state.lock().unwrap().prefix = Some(Arc::new(head.clone()));
                                relay_chunk(&state, &rest, &mut pos);
                            }
                            _ => {}
                        }
                        continue;
                    }
                    relay_chunk(&state, chunk, &mut pos);
                }
                state.lock().unwrap().clients.clear();
            });
        }
        // viewers connect here
        {
            let (st, state, vw) = (stop.clone(), state.clone(), viewers.clone());
            std::thread::spawn(move || {
                let _ = public.set_nonblocking(true);
                while !st.load(Ordering::Relaxed) {
                    let Ok((mut c, _)) = public.accept() else {
                        std::thread::sleep(Duration::from_millis(30));
                        continue;
                    };
                    let (state, vw) = (state.clone(), vw.clone());
                    std::thread::spawn(move || {
                        use std::io::Write;
                        let _ = c.set_nonblocking(false);
                        let _ = c.set_read_timeout(Some(Duration::from_secs(3)));
                        let mut req = Vec::new();
                        let mut b = [0u8; 1];
                        while !req.ends_with(b"\r\n\r\n") && req.len() < 8000 {
                            match c.read(&mut b) {
                                Ok(1) => req.push(b[0]),
                                _ => return,
                            }
                        }
                        // wait (max. 10 s) until the recording has sent its header
                        let until = std::time::Instant::now() + Duration::from_secs(10);
                        let prefix = loop {
                            if let Some(p) = state.lock().unwrap().prefix.clone() {
                                break p;
                            }
                            if std::time::Instant::now() > until {
                                let _ = c.write_all(b"HTTP/1.0 503 Service Unavailable\r\nContent-Type: text/plain\r\n\r\nDie Aufnahme laeuft noch nicht.");
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        };
                        let (tx, rx) = std::sync::mpsc::sync_channel::<Arc<Vec<u8>>>(400);
                        let head = "HTTP/1.0 200 OK\r\nContent-Type: video/x-ms-asf\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
                        if c.write_all(head.as_bytes()).is_err() || c.write_all(&prefix).is_err() {
                            return;
                        }
                        state.lock().unwrap().clients.push(RelayClient { tx, aligned: false });
                        vw.fetch_add(1, Ordering::Relaxed);
                        while let Ok(data) = rx.recv() {
                            if c.write_all(&data).is_err() {
                                break;
                            }
                        }
                        vw.fetch_sub(1, Ordering::Relaxed);
                    });
                }
            });
        }
        Ok(AsfRelay { local_port, port, viewers, stop })
    }

    /// ffmpeg output options for the stream part (before the target `tcp://127.0.0.1:<local_port>`).
    pub fn ffmpeg_target(&self) -> Vec<String> {
        vec!["-f".into(), "asf".into(), "-packet_size".into(), ASF_PACKET.to_string(), format!("tcp://127.0.0.1:{}", self.local_port)]
    }
}

/// Passes stream bytes to all viewers; a new viewer starts at the next packet border.
fn relay_chunk(state: &std::sync::Mutex<RelayState>, data: &[u8], pos: &mut usize) {
    if data.is_empty() {
        return;
    }
    let p = *pos;
    *pos += data.len();
    let all = Arc::new(data.to_vec());
    let mut st = state.lock().unwrap();
    st.clients.retain_mut(|c| {
        let part = if c.aligned {
            all.clone()
        } else {
            let border = p.div_ceil(ASF_PACKET) * ASF_PACKET;
            if border >= p + data.len() {
                return true; // keep waiting for a packet border
            }
            c.aligned = true;
            Arc::new(data[border - p..].to_vec())
        };
        // a viewer that cannot keep up is let go
        c.tx.try_send(part).is_ok()
    });
}

impl Drop for AsfRelay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Name of the sound source that takes everything the computer plays (Zoom, Teams, browser …).
pub const PC_SOUND: &str = "PC-Ton (alles, was der Rechner abspielt)";

/// Records what the computer plays on its speakers (Windows "loopback").
pub struct Loopback {
    pub buf: crate::audio::AudioBuf,
    pub error: Arc<std::sync::Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
}

impl Loopback {
    /// `device` = speaker name ("" = Windows standard).
    pub fn start(device: &str) -> Loopback {
        let buf = crate::audio::new_buf();
        let error = Arc::new(std::sync::Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (b, e, s, dev) = (buf.clone(), error.clone(), stop.clone(), device.to_string());
        std::thread::spawn(move || {
            use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
            let run = || -> Result<cpal::Stream, String> {
                let host = cpal::default_host();
                let d = if dev.is_empty() {
                    None
                } else {
                    host.output_devices().ok().and_then(|mut l| l.find(|d| d.name().is_ok_and(|n| n == dev)))
                };
                let d = d.or_else(|| host.default_output_device()).ok_or("Kein Lautsprecher gefunden, dessen Ton aufgenommen werden kann")?;
                let cfg = d.default_output_config().map_err(|e| format!("PC-Ton: {e}"))?;
                let ch = cfg.channels() as usize;
                let rate = cfg.sample_rate().0;
                let fmt = cfg.sample_format();
                let scfg: cpal::StreamConfig = cfg.into();
                let b2 = b.clone();
                let push = move |frames: &[f32]| {
                    if ch == 0 {
                        return;
                    }
                    let n = frames.len() / ch;
                    // interleaved → planar left/right, then to 48 kHz stereo
                    let mut planar = vec![0f32; n * 2];
                    for i in 0..n {
                        planar[i] = frames[i * ch];
                        planar[n + i] = frames[i * ch + (ch > 1) as usize];
                    }
                    let st = crate::netvideo::planar_to_stereo(&planar, 2, n, n, rate);
                    crate::audio::push_samples(&b2, &st, 0.5);
                };
                let err_cb = |_e: cpal::StreamError| {};
                // On Windows an input stream on a speaker records what it plays.
                let stream = match fmt {
                    cpal::SampleFormat::F32 => d.build_input_stream(&scfg, move |data: &[f32], _: &cpal::InputCallbackInfo| push(data), err_cb, None),
                    cpal::SampleFormat::I16 => d.build_input_stream(
                        &scfg,
                        move |data: &[i16], _: &cpal::InputCallbackInfo| push(&data.iter().map(|v| *v as f32 / 32768.0).collect::<Vec<_>>()),
                        err_cb,
                        None,
                    ),
                    cpal::SampleFormat::I32 => d.build_input_stream(
                        &scfg,
                        move |data: &[i32], _: &cpal::InputCallbackInfo| push(&data.iter().map(|v| *v as f32 / 2147483648.0).collect::<Vec<_>>()),
                        err_cb,
                        None,
                    ),
                    other => return Err(format!("PC-Ton: Tonformat {other:?} wird nicht unterstützt")),
                }
                .map_err(|e| format!("PC-Ton kann nicht aufgenommen werden: {e}"))?;
                stream.play().map_err(|e| format!("PC-Ton: {e}"))?;
                Ok(stream)
            };
            match run() {
                Ok(stream) => {
                    while !s.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    drop(stream);
                }
                Err(msg) => *e.lock().unwrap() = Some(msg),
            }
        });
        Loopback { buf, error, stop }
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real test: ffmpeg records WMV and streams it; a viewer joins later and gets playable video.
    #[test]
    fn wmv_stream_late_viewer() {
        use std::io::Write;
        let port = 18091;
        let relay = AsfRelay::start(port).unwrap();
        let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25", "-f", "lavfi", "-i", "sine=f=440:r=48000", "-t", "8"]
            .map(String::from)
            .to_vec();
        let codec = ["-c:v", "wmv2", "-b:v", "2M", "-c:a", "wmav2", "-b:a", "128k"].map(String::from);
        args.extend(codec.clone());
        args.extend(relay.ffmpeg_target());
        // like in TakeDeck: the same recording also goes into a file
        let dir = std::env::temp_dir().join("takedeck_wmv_test");
        let _ = std::fs::create_dir_all(&dir);
        let rec_file = dir.join("aufnahme.wmv");
        args.extend(codec);
        args.extend(["-t".to_string(), "8".to_string(), "-y".to_string(), rec_file.to_string_lossy().to_string()]);
        let mut child = std::process::Command::new("ffmpeg").args(&args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("ffmpeg");
        std::thread::sleep(Duration::from_millis(2500));
        // the viewer joins in the middle of the recording
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 16384];
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < until {
            match c.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        assert_eq!(relay.viewers.load(Ordering::Relaxed), 1);
        drop(c);
        let _ = child.wait();
        let text_end = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert!(String::from_utf8_lossy(&got[..text_end]).contains("200 OK"));
        let file = dir.join("spaet.wmv");
        std::fs::write(&file, &got[text_end..]).unwrap();
        let out = std::process::Command::new("ffmpeg").args(["-hide_banner", "-i"]).arg(&file).args(["-f", "null", "-"]).output().unwrap();
        let log = String::from_utf8_lossy(&out.stderr).to_string();
        let frames = log.rsplit("frame=").next().and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        assert!(frames >= 40, "nur {frames} Bilder: {log}");
        assert!(log.contains("Audio: wmav2"), "{log}");
        // the file holds the whole 8 seconds
        let out = std::process::Command::new("ffmpeg").args(["-hide_banner", "-i"]).arg(&rec_file).args(["-f", "null", "-"]).output().unwrap();
        let log = String::from_utf8_lossy(&out.stderr).to_string();
        let frames = log.rsplit("frame=").next().and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        assert!(frames >= 190, "Datei: nur {frames} Bilder: {log}");
    }

    /// Downloads the NDI runtime installer (without installing). Needs internet: run with --ignored.
    #[test]
    #[ignore]
    fn ndi_runtime_download() {
        let step = std::sync::Mutex::new(NdiStep::Download { got: 0, total: 0 });
        let file = ndi_download(&step, &AtomicBool::new(false)).unwrap();
        let size = std::fs::metadata(&file).unwrap().len();
        assert!(size > 5_000_000, "{size}");
        let last = step.lock().unwrap().clone();
        match last {
            NdiStep::Download { got, total } => assert!(total > 0 && got == total, "{got}/{total}"),
            s => panic!("{s:?}"),
        }
    }

    #[test]
    fn pc_sound_opens() {
        // records what the speakers play; it must open without a problem
        let lb = Loopback::start("");
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(*lb.error.lock().unwrap(), None);
        drop(lb);
    }

    #[test]
    fn picture_series_pattern() {
        let dir = std::env::temp_dir().join("takedeck_test_seq");
        let _ = std::fs::create_dir_all(&dir);
        for n in 7..10 {
            std::fs::write(dir.join(format!("logo_{n:04}.png")), b"x").unwrap();
        }
        let (pat, start) = sequence_pattern(&dir.to_string_lossy()).unwrap();
        assert!(pat.ends_with("logo_%04d.png"), "{pat}");
        assert_eq!(start, 7);
    }

    #[test]
    fn dvd_main_film() {
        let dir = std::env::temp_dir().join("takedeck_test_dvd").join("VIDEO_TS");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("VTS_01_0.VOB"), vec![0u8; 10]).unwrap();
        std::fs::write(dir.join("VTS_01_1.VOB"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("VTS_02_1.VOB"), vec![0u8; 500]).unwrap();
        std::fs::write(dir.join("VTS_02_2.VOB"), vec![0u8; 500]).unwrap();
        let p = dvd_path(dir.parent().unwrap()).unwrap();
        assert!(p.starts_with("concat:"));
        assert!(p.contains("VTS_02_1.VOB|"), "{p}");
        assert!(p.ends_with("VTS_02_2.VOB"));
        assert!(!p.contains("VTS_01"));
    }

    #[test]
    fn wav_file() {
        let path = std::env::temp_dir().join("takedeck_test.wav");
        let (tx, rx) = std::sync::mpsc::channel();
        let rec = WavRecorder::start(path.to_string_lossy().to_string(), rx).unwrap();
        tx.send(vec![0.5f32; 960]).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        rec.stop();
        std::thread::sleep(Duration::from_millis(400));
        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len(), 44 + 960 * 4);
        assert_eq!(&data[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes([data[40], data[41], data[42], data[43]]), 960 * 4);
    }
}

/// Graphics-card video encoders that work on this computer: (H.264, H.265), found once in the background.
static HW_ENC: std::sync::OnceLock<Option<(&'static str, &'static str)>> = std::sync::OnceLock::new();

pub fn probe_hw_encoders(ffmpeg: String) {
    std::thread::spawn(move || {
        let found = [("h264_nvenc", "hevc_nvenc"), ("h264_qsv", "hevc_qsv"), ("h264_amf", "hevc_amf")].into_iter().find(|(h264, _)| {
            crate::media::ffmpeg_cmd(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=black:s=256x144", "-frames:v", "1", "-c:v", h264, "-f", "null", "-"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        });
        let _ = HW_ENC.set(found);
    });
}

/// None = still checking; Some(None) = none found.
pub fn hw_encoders() -> Option<Option<(&'static str, &'static str)>> {
    HW_ENC.get().copied()
}

pub fn hw_encoder_text() -> String {
    match hw_encoders() {
        None => "wird gesucht …".into(),
        Some(None) => "keiner gefunden – es wird ohne Grafikkarte aufgenommen".into(),
        Some(Some((h, _))) => {
            let who = if h.contains("nvenc") { "NVIDIA" } else if h.contains("qsv") { "Intel" } else { "AMD" };
            format!("gefunden: {who}")
        }
    }
}
