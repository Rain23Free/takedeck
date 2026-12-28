//! MIDI control desks: listens to one MIDI input and hands its messages to the mixer.

use std::sync::mpsc::{channel, Receiver};

/// One message from the desk, reduced to what we need.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Msg {
    /// Identifies the knob/key: kind (note or controller), channel and number.
    pub key: u32,
    /// 0..=127 (note velocity or controller position).
    pub value: u8,
}

/// Turns raw MIDI bytes into a message (note on/off and controllers only).
pub fn parse(b: &[u8]) -> Option<Msg> {
    if b.len() < 3 {
        return None;
    }
    let kind = b[0] & 0xF0;
    let ch = (b[0] & 0x0F) as u32;
    match kind {
        // note off is reported as note on with value 0
        0x80 => Some(Msg { key: (0x90 << 8 | ch << 7 | b[1] as u32), value: 0 }),
        0x90 | 0xB0 => Some(Msg { key: ((kind as u32) << 8 | ch << 7 | b[1] as u32), value: b[2] }),
        _ => None,
    }
}

/// Readable name of a key, e.g. "Taste 36 · Kanal 1".
pub fn key_label(key: u32) -> String {
    if key == 0 {
        return "—".into();
    }
    let kind = if key >> 8 & 0xF0 == 0xB0 { "Regler" } else { "Taste" };
    format!("{kind} {} · Kanal {}", key & 0x7F, (key >> 7 & 0x0F) + 1)
}

/// Whether the key is a controller (fader/knob) rather than a key.
pub fn is_controller(key: u32) -> bool {
    key >> 8 & 0xF0 == 0xB0
}

/// MIDI inputs Windows offers.
pub fn ports() -> Vec<String> {
    let Ok(m) = midir::MidiInput::new("TakeDeck") else { return vec![] };
    m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()
}

/// Name of the output that belongs to an input (Windows numbers further ports MIDIIN2/MIDIOUT2).
fn out_name(input: &str) -> String {
    input.replace("MIDIIN", "MIDIOUT")
}

/// The bytes that switch the lamp of a key.
pub fn lamp(key: u32, value: u8) -> [u8; 3] {
    [(key >> 8 & 0xF0) as u8 | (key >> 7 & 0x0F) as u8, (key & 0x7F) as u8, value & 0x7F]
}

/// Remembers what every lamp shows, so that only changes are sent.
#[derive(Default)]
pub struct Lamps {
    shown: std::collections::HashMap<u32, u8>,
}

impl Lamps {
    /// Messages needed so that exactly the lamps in `want` show their value.
    pub fn update(&mut self, want: &[(u32, u8)]) -> Vec<[u8; 3]> {
        let mut out = Vec::new();
        let gone: Vec<u32> = self.shown.iter().filter(|(k, v)| **v > 0 && !want.iter().any(|w| w.0 == **k)).map(|(k, _)| *k).collect();
        for (k, v) in want.iter().copied().chain(gone.into_iter().map(|k| (k, 0))) {
            if self.shown.insert(k, v) != Some(v) {
                out.push(lamp(k, v));
            }
        }
        out
    }
    /// The desk itself changed this lamp (many desks do on release): send it again.
    pub fn touched(&mut self, key: u32) {
        self.shown.remove(&key);
    }
}

/// An open MIDI input; dropping it closes the connection.
pub struct Desk {
    pub name: String,
    _conn: midir::MidiInputConnection<()>,
    pub rx: Receiver<Msg>,
    /// The way back to the desk; None = the desk has none (then it has no lamps to switch).
    out: Option<midir::MidiOutputConnection>,
    lamps: Lamps,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.lights(&[]);
    }
}

impl Desk {
    pub fn open(name: &str) -> Result<Desk, String> {
        let m = midir::MidiInput::new("TakeDeck").map_err(|e| e.to_string())?;
        let port = m
            .ports()
            .into_iter()
            .find(|p| m.port_name(p).ok().as_deref() == Some(name))
            .ok_or_else(|| format!("MIDI-Gerät „{name}“ ist nicht angeschlossen"))?;
        let (tx, rx) = channel();
        let conn = m
            .connect(
                &port,
                "takedeck-in",
                move |_, bytes, _| {
                    if let Some(msg) = parse(bytes) {
                        let _ = tx.send(msg);
                    }
                },
                (),
            )
            .map_err(|e| format!("MIDI-Gerät ließ sich nicht öffnen: {e}"))?;
        let out = midir::MidiOutput::new("TakeDeck").ok().and_then(|m| {
            let want = out_name(name);
            let port = m.ports().into_iter().find(|p| m.port_name(p).ok().is_some_and(|n| n == want))?;
            m.connect(&port, "takedeck-out").ok()
        });
        Ok(Desk { name: name.to_string(), _conn: conn, rx, out, lamps: Lamps::default() })
    }

    pub fn has_lamps(&self) -> bool {
        self.out.is_some()
    }

    /// Switches the lamps of the keys: (key, value), 0 = off.
    pub fn lights(&mut self, want: &[(u32, u8)]) {
        if let Some(o) = &mut self.out {
            for m in self.lamps.update(want) {
                let _ = o.send(&m);
            }
        }
    }

    pub fn touched(&mut self, key: u32) {
        self.lamps.touched(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lamps_follow() {
        let mut l = Lamps::default();
        let key = parse(&[0x91, 36, 100]).unwrap().key;
        let cc = parse(&[0xB3, 7, 64]).unwrap().key;
        assert_eq!(l.update(&[(key, 127), (cc, 0)]), [[0x91, 36, 127], [0xB3, 7, 0]]);
        assert!(l.update(&[(key, 127), (cc, 0)]).is_empty());
        l.touched(key);
        assert_eq!(l.update(&[(key, 127), (cc, 0)]), [[0x91, 36, 127]]);
        assert_eq!(l.update(&[]), [[0x91, 36, 0]]);
        assert_eq!(out_name("MIDIIN2 (Pult)"), "MIDIOUT2 (Pult)");
    }

    /// Lists the ports of this computer: run with --ignored --nocapture.
    #[test]
    #[ignore]
    fn show_ports() {
        let m = midir::MidiOutput::new("TakeDeck").unwrap();
        println!("Eingänge {:?}\nAusgänge {:?}", ports(), m.ports().iter().map(|p| m.port_name(p)).collect::<Vec<_>>());
    }

    #[test]
    fn parsing() {
        let on = parse(&[0x91, 36, 100]).unwrap();
        let off = parse(&[0x81, 36, 0]).unwrap();
        assert_eq!(on.key, off.key);
        assert_eq!(on.value, 100);
        assert_eq!(off.value, 0);
        let cc = parse(&[0xB0, 7, 64]).unwrap();
        assert!(is_controller(cc.key));
        assert!(!is_controller(on.key));
        assert_eq!(key_label(on.key), "Taste 36 · Kanal 2");
        assert_eq!(key_label(cc.key), "Regler 7 · Kanal 1");
        assert!(parse(&[0xF8]).is_none());
    }
}
