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

/// An open MIDI input; dropping it closes the connection.
pub struct Desk {
    pub name: String,
    _conn: midir::MidiInputConnection<()>,
    pub rx: Receiver<Msg>,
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
        Ok(Desk { name: name.to_string(), _conn: conn, rx })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
