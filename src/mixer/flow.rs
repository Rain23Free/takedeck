//! Abläufe: small programs of commands with variables, conditions and repetitions; several may
//! run at the same time. Plus the commands that were added for buttons, MIDI and remote control.

use super::*;
use crate::sources::Look;

pub(super) struct ScriptRun {
    pub(super) name: String,
    lines: Vec<String>,
    jumps: Vec<Jump>,
    pc: usize,
    wait_until: f64,
    /// Running repetitions: line of the start, rounds left (None = without end).
    loops: Vec<(usize, Option<u32>)>,
}

/// Where a line of a block leads to.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Jump {
    /// `wenn`: line after `sonst` / the matching `ende`; loops: line after the end.
    miss: usize,
    /// `ende`: line of the loop start (usize::MAX = end of a condition).
    back: usize,
}

/// First word of a line in small letters.
fn head(l: &str) -> String {
    l.split_whitespace().next().unwrap_or("").to_lowercase()
}

/// Words of a line; "…" keeps words together. Second value: where the word ends in the line.
pub(super) fn words(line: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let (mut cur, mut quoted, mut any) = (String::new(), false, false);
    for (i, c) in line.char_indices() {
        match c {
            '"' | '„' | '“' | '”' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push((std::mem::take(&mut cur), i));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push((cur, line.len()));
    }
    out
}

/// Finds the partner lines of wenn/sonst/wiederhole/solange/ende.
fn plan(lines: &[String]) -> Result<Vec<Jump>, String> {
    let mut j = vec![Jump { miss: 0, back: usize::MAX }; lines.len()];
    let mut open: Vec<(usize, bool, Option<usize>)> = Vec::new(); // line, is loop, sonst
    for (i, l) in lines.iter().enumerate() {
        match head(l).as_str() {
            "wenn" => open.push((i, false, None)),
            "wiederhole" | "solange" => open.push((i, true, None)),
            "sonst" => match open.last_mut() {
                Some((_, false, s @ None)) => *s = Some(i),
                _ => return Err(format!("Zeile {}: „sonst“ ohne „wenn“", i + 1)),
            },
            "ende" => {
                let (from, is_loop, other) = open.pop().ok_or(format!("Zeile {}: „ende“ ohne „wenn“, „wiederhole“ oder „solange“", i + 1))?;
                j[from].miss = other.map_or(i + 1, |s| s + 1);
                if let Some(s) = other {
                    j[s].miss = i + 1;
                }
                if is_loop {
                    j[i].back = from;
                }
            }
            _ => {}
        }
    }
    match open.pop() {
        Some((l, ..)) => Err(format!("Zeile {}: zu „{}“ fehlt „ende“", l + 1, head(&lines[l]))),
        None => Ok(j),
    }
}

/// `3 < 5`, `ja = ja`, `Text enthält xt` – numbers are compared as numbers.
fn holds(cond: &str) -> Result<bool, String> {
    let low = cond.to_lowercase();
    for part in [" und ", " oder "] {
        if let Some(p) = low.find(part) {
            let (a, b) = (holds(&cond[..p])?, holds(&cond[p + part.len()..])?);
            return Ok(if part == " und " { a && b } else { a || b });
        }
    }
    if let Some(p) = low.find(" enthält ") {
        return Ok(low[..p].contains(low[p + " enthält ".len()..].trim()));
    }
    for op in ["<=", ">=", "!=", "<>", "=", "<", ">"] {
        let Some(p) = low.find(op) else { continue };
        let (a, b) = (low[..p].trim(), low[p + op.len()..].trim());
        let f = |s: &str| s.replace(',', ".").parse::<f64>().ok();
        let ord = match (f(a), f(b)) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
            _ => a.cmp(b),
        };
        return Ok(match op {
            "<=" => ord.is_le(),
            ">=" => ord.is_ge(),
            "!=" | "<>" => ord.is_ne(),
            "=" => ord.is_eq(),
            "<" => ord.is_lt(),
            _ => ord.is_gt(),
        });
    }
    match low.trim() {
        "ja" | "an" | "wahr" => Ok(true),
        "nein" | "aus" | "falsch" | "" | "0" => Ok(false),
        t if t.parse::<f64>().is_ok() => Ok(true),
        _ => Err(format!("Bedingung nicht verstanden: „{cond}“ (z. B. {{punkte}} >= 10)")),
    }
}

/// Name of a pressed key including Strg/Umschalt/Alt.
pub(super) fn key_name(key: Key, physical: Option<Key>, m: egui::Modifiers) -> String {
    let digit = |k: Key| k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_digit();
    // Umschalt+1 arrives as "!" on most keyboards: count it as the number key
    let key = match physical {
        Some(p) if (m.shift || m.alt) && digit(p) => p,
        _ => key,
    };
    let mut s = String::new();
    if m.command || m.ctrl {
        s.push_str("Strg+");
    }
    if m.shift {
        s.push_str("Umschalt+");
    }
    if m.alt {
        s.push_str("Alt+");
    }
    s + key.name()
}

impl MixerApp {
    /// Starts an Ablauf (one that already runs under this name starts anew).
    pub(super) fn start_script(&mut self, name: &str, text: &str) {
        let name = if name.is_empty() { "Ablauf".to_string() } else { name.to_string() };
        let lines: Vec<String> = text.lines().map(|l| l.trim().to_string()).collect();
        match plan(&lines) {
            Ok(jumps) => {
                self.scripts_running.retain(|r| r.name != name);
                self.scripts_running.push(ScriptRun { name, lines, jumps, pc: 0, wait_until: 0.0, loops: Vec::new() });
            }
            Err(e) => self.say(format!("Ablauf „{name}“ kann nicht starten. {e}")),
        }
    }

    /// Commands of a key, button or rule; several are separated by „;“.
    pub(super) fn run_commands(&mut self, text: &str) {
        let list: Vec<&str> = text.split([';', '\n']).map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        match list.as_slice() {
            [] => self.say("Dieser Taste ist noch kein Befehl zugeordnet (Einstellungen → Tastenkürzel)."),
            [one] => {
                let one = self.fill_in(one);
                if let Err(e) = self.exec_line(&one) {
                    self.say(format!("Befehl „{one}“: {e}"));
                }
            }
            many => {
                let t = many.join("\n");
                self.start_script(many[0], &t);
            }
        }
    }

    pub(super) fn step_script(&mut self) {
        let mut runs = std::mem::take(&mut self.scripts_running);
        self.script_stop = None;
        let mut kept = Vec::new();
        for mut r in runs.drain(..) {
            match self.step_one(&mut r) {
                Ok(true) => kept.push(r),
                Ok(false) => {
                    if r.lines.len() > 1 {
                        self.say(format!("Ablauf „{}“ fertig", r.name));
                    }
                }
                Err(e) => self.say(format!("Ablauf „{}“ gestoppt, Zeile {}: {e}", r.name, r.pc)),
            }
        }
        // „ablauf stopp“ inside one of them also ends the others
        if let Some(which) = self.script_stop.take() {
            kept.retain(|r| !which.is_empty() && !r.name.eq_ignore_ascii_case(&which));
        }
        // Abläufe started by an Ablauf
        kept.retain(|r| !self.scripts_running.iter().any(|n| n.name == r.name));
        kept.append(&mut self.scripts_running);
        self.scripts_running = kept;
    }

    /// Runs until the next pause; false = finished.
    fn step_one(&mut self, r: &mut ScriptRun) -> Result<bool, String> {
        for _ in 0..500 {
            if self.now < r.wait_until {
                return Ok(true);
            }
            let Some(raw) = r.lines.get(r.pc).cloned() else { return Ok(false) };
            let at = r.pc;
            r.pc += 1;
            let rest = |l: &str| l.split_once(char::is_whitespace).map_or("", |x| x.1).trim().to_string();
            match head(&raw).as_str() {
                "wenn" => {
                    if !holds(&self.fill_in(&rest(&raw)))? {
                        r.pc = r.jumps[at].miss;
                    }
                }
                "sonst" => r.pc = r.jumps[at].miss,
                "wiederhole" => {
                    let n = self.fill_in(&rest(&raw));
                    let n = n.to_lowercase().replace("mal", "");
                    let left = match n.trim() {
                        "" | "immer" => None,
                        n => Some(n.trim().parse::<u32>().map_err(|_| "Zahl fehlt (wiederhole 5 oder wiederhole immer)".to_string())?),
                    };
                    if left == Some(0) {
                        r.pc = r.jumps[at].miss;
                    } else {
                        r.loops.push((at, left));
                    }
                }
                "solange" => {
                    if holds(&self.fill_in(&rest(&raw)))? {
                        if r.loops.last().is_none_or(|l| l.0 != at) {
                            r.loops.push((at, None));
                        }
                    } else {
                        r.loops.retain(|l| l.0 != at);
                        r.pc = r.jumps[at].miss;
                    }
                }
                "ende" => {
                    let from = r.jumps[at].back;
                    if from != usize::MAX {
                        if head(&r.lines[from]) == "solange" {
                            r.pc = from;
                        } else if let Some(l) = r.loops.last_mut() {
                            match &mut l.1 {
                                Some(1) => {
                                    r.loops.pop();
                                }
                                Some(n) => {
                                    *n -= 1;
                                    r.pc = from + 1;
                                }
                                None => r.pc = from + 1,
                            }
                        }
                        // a repetition without a pause must not stop the picture
                        if r.pc <= at {
                            r.wait_until = r.wait_until.max(self.now + 0.001);
                        }
                    }
                }
                "abbruch" => {
                    let (from, _) = r.loops.pop().ok_or("„abbruch“ steht in keiner Wiederholung")?;
                    r.pc = r.jumps[from].miss;
                }
                "schluss" => return Ok(false),
                _ => {
                    let line = self.fill_in(&raw);
                    if let Some(wait) = self.exec_line(&line)? {
                        r.wait_until = self.now + wait;
                        return Ok(true);
                    }
                }
            }
        }
        Ok(true)
    }

    /// Source by number, name, „vorschau“ or „sendung“.
    pub(super) fn input_by(&self, w: Option<&str>) -> Result<u32, String> {
        let w = w.ok_or("Nummer oder Name der Quelle fehlt")?;
        if let Ok(n) = w.parse::<usize>() {
            return self.inputs.get(n.wrapping_sub(1)).map(|i| i.id).ok_or_else(|| format!("Quelle {n} gibt es nicht"));
        }
        if let Some(i) = self.inputs.iter().find(|i| i.name.to_lowercase() == w) {
            return Ok(i.id);
        }
        match w {
            "vorschau" => self.preview.ok_or_else(|| "In der Vorschau ist keine Quelle".into()),
            "sendung" => self.program.ok_or_else(|| "Auf Sendung ist keine Quelle".into()),
            _ => Err(format!("Quelle „{w}“ gibt es nicht (Nummer oder Name in Anführungszeichen)")),
        }
    }

    /// Replaces {name} by the variable or a value of the program.
    pub(super) fn fill_in(&self, line: &str) -> String {
        let mut out = String::new();
        let mut rest = line;
        while let Some(a) = rest.find('{') {
            let Some(b) = rest[a..].find('}').map(|b| a + b) else { break };
            out.push_str(&rest[..a]);
            match self.value_of(rest[a + 1..b].trim()) {
                Some(v) => out.push_str(&v),
                None => out.push_str(&rest[a..=b]),
            }
            rest = &rest[b + 1..];
        }
        out + rest
    }

    fn value_of(&self, name: &str) -> Option<String> {
        let low = name.to_lowercase();
        if let Some(v) = self.vars.get(&low) {
            return Some(v.clone());
        }
        let num = |id: Option<u32>| id.and_then(|id| self.inputs.iter().position(|i| i.id == id)).map_or(0, |p| p + 1).to_string();
        let yes = |b: bool| Some(if b { "an" } else { "aus" }.to_string());
        let w: Vec<String> = words(&low).into_iter().map(|w| w.0).collect();
        let arg = w.get(1).map(|s| s.as_str());
        let inp = || self.input_by(arg).ok().and_then(|id| self.get(Some(id)));
        match w.first()?.as_str() {
            "sendung" => Some(num(self.program)),
            "vorschau" => Some(num(self.preview)),
            "aufnahme" => yes(self.recording.is_some()),
            "stream" => yes(self.stream != StreamState::Off),
            "schwarz" => yes(self.ftb_on),
            "einblendung" => Some(num(self.overlays.get(arg?.parse::<usize>().ok()?.wrapping_sub(1))?.id)),
            "quellen" => Some(self.inputs.len().to_string()),
            "uhr" => Some(chrono::Local::now().format("%H:%M:%S").to_string()),
            "stunde" => Some(chrono::Local::now().format("%H").to_string()),
            "minute" => Some(chrono::Local::now().format("%M").to_string()),
            "datum" => Some(chrono::Local::now().format("%d.%m.%Y").to_string()),
            "name" => inp().map(|i| i.name.clone()),
            "text" => inp().and_then(|i| self.text_field(i, w.get(2).and_then(|n| n.parse().ok()).unwrap_or(1))),
            "position" => inp().map(|i| format!("{:.1}", i.position(self.now))),
            "rest" => inp().and_then(|i| match i.kind {
                SourceKind::Countdown { .. } => Some(format!("{:.0}", i.time_left(self.now))),
                _ => i.duration.map(|d| format!("{:.1}", (d - i.position(self.now)).max(0.0))),
            }),
            "läuft" => inp().and_then(|i| yes(!i.paused && self.feeds.contains_key(&i.id))),
            "lautstärke" => inp().map(|i| format!("{:.0}", i.volume * 100.0)),
            "zufall" => {
                let (a, b): (i64, i64) = (arg?.parse().ok()?, w.get(2)?.parse().ok()?);
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.subsec_nanos() as i64 / 100;
                Some((a + t.rem_euclid((b - a).max(0) + 1)).to_string())
            }
            _ => None,
        }
    }

    /// Text field `n` (from 1) of a title.
    fn text_field(&self, i: &Input, n: usize) -> Option<String> {
        match &i.kind {
            SourceKind::Title { text, .. } | SourceKind::Ticker { text, .. } | SourceKind::Countdown { text, .. } => text.lines().nth(n.max(1) - 1).map(|s| s.to_string()),
            SourceKind::Design { data, .. } => data.get(n.max(1) - 1).cloned(),
            _ => None,
        }
    }

    fn set_text_field(&mut self, id: u32, n: usize, new: String) -> Result<(), String> {
        let n = n.clamp(1, 50) - 1;
        let i = self.inputs.iter_mut().find(|i| i.id == id).ok_or("Quelle fehlt")?;
        match &mut i.kind {
            SourceKind::Title { text, .. } | SourceKind::Ticker { text, .. } | SourceKind::Countdown { text, .. } => {
                let mut l: Vec<String> = text.lines().map(|s| s.to_string()).collect();
                l.resize(l.len().max(n + 1), String::new());
                l[n] = new;
                *text = l.join("\n");
            }
            SourceKind::Design { data, .. } => {
                data.resize(data.len().max(n + 1), String::new());
                data[n] = new;
            }
            _ => return Err("Diese Quelle hat keinen Text".into()),
        }
        Ok(())
    }

    /// Commands beyond the basic ones. None = not known here.
    pub(super) fn exec_more(&mut self, line: &str, w: &[&str]) -> Option<Result<Option<f64>, String>> {
        Some(self.exec_more_in(line, w).transpose()?)
    }

    fn exec_more_in(&mut self, line: &str, w: &[&str]) -> Result<Option<Option<f64>>, String> {
        let fl = |i: usize| -> Result<f32, String> { w.get(i).and_then(|s| s.trim_end_matches(['%', '°']).replace(',', ".").parse::<f32>().ok()).filter(|v| v.is_finite()).ok_or_else(|| format!("Zahl fehlt in „{line}“")) };
        let after = |k: usize| words(line).get(k).map_or("", |x| &line[x.1..]).trim().to_string();
        match w[0] {
            "setze" => {
                // setze NAME = WERT | setze NAME + 1
                let rest = after(0);
                let p = rest.find(['=', '+', '-', '*', '/']).ok_or("setze NAME = WERT oder setze NAME + 1")?;
                let name = rest[..p].trim().to_lowercase();
                if name.is_empty() {
                    return Err("Name der Variablen fehlt".into());
                }
                let op = rest.as_bytes()[p];
                let v = rest[p + 1..].trim().to_string();
                let new = if op == b'=' {
                    v
                } else {
                    let f = |s: &str| s.trim().replace(',', ".").parse::<f64>().unwrap_or(0.0);
                    let (a, b) = (f(self.vars.get(&name).map_or("0", |s| s)), f(&v));
                    let r = match op {
                        b'+' => a + b,
                        b'-' => a - b,
                        b'*' => a * b,
                        _ if b == 0.0 => return Err("Teilen durch 0".into()),
                        _ => a / b,
                    };
                    format!("{}", (r * 1000.0).round() / 1000.0)
                };
                self.vars.insert(name, new);
            }
            "ablauf" => {
                let which = after(0);
                let low = which.trim_matches('"').to_lowercase();
                if let Some(n) = low.strip_prefix("stopp") {
                    let n = n.trim().trim_matches('"').to_string();
                    self.scripts_running.retain(|r| !n.is_empty() && r.name.to_lowercase() != n);
                    self.script_stop = Some(n);
                    return Ok(Some(None));
                }
                let k = low.parse::<usize>().ok().map(|n| n.wrapping_sub(1)).or_else(|| self.settings.scripts.iter().position(|s| s.name.to_lowercase() == low));
                let sc = k.and_then(|k| self.settings.scripts.get(k)).cloned().ok_or(format!("Ablauf „{which}“ gibt es nicht"))?;
                self.start_script(&sc.name, &sc.text);
            }
            "zähler" | "zaehler" => {
                // zähler N +1 [Feld] | zähler N 0 [Feld]
                let id = self.input_by(w.get(1).copied())?;
                let v = w.get(2).ok_or("Zahl fehlt, z. B. +1, -1 oder 0")?;
                let field = w.get(3).and_then(|n| n.parse().ok()).unwrap_or(1);
                let amount: i64 = v.trim_start_matches('+').parse().map_err(|_| format!("„{v}“ ist keine Zahl"))?;
                let old: i64 = self.get(Some(id)).and_then(|i| self.text_field(i, field)).and_then(|t| t.trim().parse().ok()).unwrap_or(0);
                let new = if v.starts_with(['+', '-']) { old + amount } else { amount };
                self.set_text_field(id, field, new.to_string())?;
            }
            "feld" => {
                let id = self.input_by(w.get(1).copied())?;
                let n = fl(2)? as usize;
                self.set_text_field(id, n, after(2))?;
            }
            "einblendungen" => {
                for n in 0..8 {
                    self.set_overlay(n, None);
                }
            }
            "hebel" => {
                self.finish_auto(true);
                self.tbar = (fl(1)? / 100.0).clamp(0.0, 1.0);
                if self.tbar >= 0.995 {
                    let (from, to) = (self.program, self.preview);
                    self.complete_switch(from, to);
                    self.tbar = 0.0;
                }
            }
            "ausgabefenster" => {
                let t = (fl(1)? as usize).clamp(1, 2) - 1;
                let on = match w.get(2).copied() {
                    Some("an") => true,
                    Some("aus") => false,
                    _ => !self.fullscreen_on[t],
                };
                if on != self.fullscreen_on[t] {
                    self.toggle_fullscreen(t);
                }
            }
            "bild" => {
                // bild N zoom|x|y|drehung|helligkeit|kontrast|sättigung|gamma|farbton WERT [ms] | bild N zurück
                let id = self.input_by(w.get(1).copied())?;
                let what = w.get(2).copied().unwrap_or("");
                if matches!(what, "zurück" | "zurueck") {
                    self.look_moves.retain(|m| m.0 != id);
                    if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                        i.look = Look { lut: i.look.lut.clone(), lut_amount: i.look.lut_amount, ..Look::default() };
                    }
                    return Ok(Some(None));
                }
                let field = LOOK_FIELDS.iter().position(|f| f.0 == what || f.1 == what).ok_or(format!("„{what}“ – möglich: zoom, x, y, drehung, helligkeit, kontrast, sättigung, gamma, farbton, zurück"))?;
                let v = (fl(3)? / LOOK_FIELDS[field].2).clamp(LOOK_FIELDS[field].3, LOOK_FIELDS[field].4);
                let secs = w.get(4).map_or(Ok(0.0), |_| fl(4))? as f64 / 1000.0;
                self.look_moves.retain(|m| m.0 != id || m.1 != field);
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    let old = *look_field(&mut i.look, field);
                    if secs > 0.0 {
                        self.look_moves.push((id, field, old, v, self.now, secs));
                    } else {
                        *look_field(&mut i.look, field) = v;
                    }
                }
            }
            "tonblende" => {
                // tonblende N PROZENT MS
                let id = self.input_by(w.get(1).copied())?;
                let to = (fl(2)? / 100.0).clamp(0.0, 1.0);
                let secs = (fl(3).unwrap_or(1000.0) as f64 / 1000.0).max(0.01);
                let from = self.get(Some(id)).map_or(1.0, |i| i.volume);
                self.look_moves.retain(|m| m.0 != id || m.1 != VOLUME);
                self.look_moves.push((id, VOLUME, from, to, self.now, secs));
            }
            "vorhören" | "vorhoeren" => {
                let id = self.input_by(w.get(1).copied())?;
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.solo = match w.get(2).copied() {
                        Some("an") => true,
                        Some("aus") => false,
                        _ => !i.solo,
                    };
                }
            }
            "standbild" => {
                let id = self.input_by(w.get(1).copied())?;
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.frozen = match w.get(2).copied() {
                        Some("an") => true,
                        Some("aus") => false,
                        _ => !i.frozen,
                    };
                }
            }
            "umbenennen" => {
                let id = self.input_by(w.get(1).copied())?;
                let name = after(1);
                if name.is_empty() {
                    return Err("neuer Name fehlt".into());
                }
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == id) {
                    i.name = name;
                }
            }
            "virtuellekamera" => {
                let on = match w.get(1).copied() {
                    Some("an") => true,
                    Some("aus") => false,
                    _ => !self.settings.vcam_on,
                };
                if on != self.settings.vcam_on {
                    self.toggle_vcam();
                }
            }
            "meldung" => self.say(after(0)),
            _ => return Ok(None),
        }
        Ok(Some(None))
    }

    /// Slow changes started by „bild … MS“ and „tonblende“.
    pub(super) fn step_moves(&mut self) {
        let now = self.now;
        let mut moves = std::mem::take(&mut self.look_moves);
        moves.retain(|(id, field, from, to, start, secs)| {
            let Some(i) = self.inputs.iter_mut().find(|i| i.id == *id) else { return false };
            let x = ((now - start) / secs).clamp(0.0, 1.0) as f32;
            if *field == VOLUME {
                i.volume = from + (to - from) * x;
            } else {
                *look_field(&mut i.look, *field) = from + (to - from) * ease(x);
            }
            x < 1.0
        });
        self.look_moves = moves;
    }
}

const VOLUME: usize = usize::MAX;
/// Name, other name, how much the entered number is divided by, smallest and largest value.
const LOOK_FIELDS: [(&str, &str, f32, f32, f32); 9] = [
    ("zoom", "größe", 100.0, 0.05, 8.0),
    ("x", "links-rechts", 100.0, -2.0, 2.0),
    ("y", "hoch-runter", 100.0, -2.0, 2.0),
    ("drehung", "winkel", 1.0, -3600.0, 3600.0),
    ("helligkeit", "hell", 100.0, -1.0, 1.0),
    ("kontrast", "kontraste", 100.0, 0.0, 3.0),
    ("sättigung", "saettigung", 100.0, 0.0, 3.0),
    ("gamma", "mitten", 100.0, 0.1, 5.0),
    ("farbton", "farbe", 1.0, -180.0, 180.0),
];

fn look_field(l: &mut Look, k: usize) -> &mut f32 {
    match k {
        0 => &mut l.zoom,
        1 => &mut l.x,
        2 => &mut l.y,
        3 => &mut l.rotate,
        4 => &mut l.brightness,
        5 => &mut l.contrast,
        6 => &mut l.saturation,
        7 => &mut l.gamma,
        _ => &mut l.hue,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_conditions_words() {
        let l = |t: &str| t.lines().map(|s| s.trim().to_string()).collect::<Vec<_>>();
        let j = plan(&l("wiederhole 3\nwenn 1 = 1\nschnitt\nsonst\nstream\nende\nende\nschnitt")).unwrap();
        assert_eq!((j[0].miss, j[1].miss, j[3].miss, j[6].back, j[5].back), (7, 4, 6, 0, usize::MAX));
        assert!(plan(&l("wenn 1 = 1\nschnitt")).unwrap_err().contains("fehlt „ende“"));
        assert!(plan(&l("ende")).is_err() && plan(&l("sonst")).is_err());
        assert!(holds("10 > 9").unwrap() && !holds("10 < 9").unwrap() && holds("an = an").unwrap());
        assert!(holds("1 = 1 und 2 >= 2").unwrap() && holds("1 = 2 oder a = A").unwrap() && holds("Hallo Welt enthält welt").unwrap());
        assert!(holds("quatsch").is_err());
        let w = words("text \"Kamera 1\" Hallo  Welt");
        assert_eq!(w.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["text", "Kamera 1", "Hallo", "Welt"]);
    }

    #[test]
    fn key_names() {
        let m = egui::Modifiers { ctrl: true, command: true, shift: true, ..Default::default() };
        assert_eq!(key_name(Key::Exclamationmark, Some(Key::Num1), m), "Strg+Umschalt+1");
        assert_eq!(key_name(Key::Z, Some(Key::Y), Default::default()), "Z");
        assert_eq!(key_name(Key::F5, None, egui::Modifiers::ALT), "Alt+F5");
    }
}
