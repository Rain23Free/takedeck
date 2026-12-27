//! Data sources: tables from CSV/TXT/Excel/JSON/RSS-XML files or web addresses.
//! Titles take their text from a chosen row; rows can step on by themselves.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct DataSource {
    pub name: String,
    /// File path or web address (http/https).
    pub path: String,
    /// Excel: the sheet (0 = first).
    pub sheet: usize,
    pub row: usize,
    /// Go to the next row every … seconds (0 = by hand).
    pub auto_secs: f32,
    /// Read the source again every … seconds (0 = only by hand) – for live data.
    pub reload_secs: f32,
    /// After the last row start again at the first.
    pub looping: bool,
}

impl Default for DataSource {
    fn default() -> Self {
        DataSource { name: "Datenquelle".into(), path: String::new(), sheet: 0, row: 0, auto_secs: 0.0, reload_secs: 0.0, looping: true }
    }
}

/// Which input fields come from which data source column.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Default)]
#[serde(default)]
pub struct DataLink {
    /// Number of the data source + 1 (0 = not linked).
    pub source: usize,
    /// Column for line 1 / line 2 (+1, 0 = keep the text).
    pub col1: usize,
    pub col2: usize,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    #[cfg(test)]
    pub fn cell(&self, row: usize, col: usize) -> String {
        self.rows.get(row).and_then(|r| r.get(col)).cloned().unwrap_or_default()
    }
}

fn ext_of(path: &str) -> String {
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    Path::new(clean).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Read a data source (blocking – call in a background thread).
pub fn load(src: &DataSource) -> Result<Table, String> {
    let path = src.path.trim();
    if path.is_empty() {
        return Err("Keine Datei / Adresse angegeben".into());
    }
    let ext = ext_of(path);
    let bytes = if path.starts_with("http://") || path.starts_with("https://") {
        fetch(path)?
    } else {
        std::fs::read(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?
    };
    if matches!(ext.as_str(), "xlsx" | "xlsm" | "xls" | "ods") {
        return excel(&bytes, src.sheet);
    }
    let text = decode(&bytes);
    let t = text.trim_start();
    if ext == "json" || t.starts_with('[') || t.starts_with('{') {
        return json(t);
    }
    if matches!(ext.as_str(), "xml" | "rss" | "atom") || t.starts_with("<?xml") || t.starts_with("<rss") || t.starts_with("<feed") {
        return Ok(xml(t));
    }
    if ext == "txt" {
        return Ok(Table { columns: vec!["Zeile".into()], rows: text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).map(|l| vec![l]).collect() });
    }
    Ok(csv(&text))
}

fn decode(b: &[u8]) -> String {
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        // older Windows files: Latin-1 / Windows-1252
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

/// Web addresses are fetched with Windows' own curl (HTTPS included).
fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args(["-sL", "--max-time", "15", "-A", "TakeDeck"]).arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("Abruf nicht möglich: {e}"))?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(format!("Adresse nicht erreichbar ({})", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// CSV with "," ";" or tab, quotes allowed; the first line holds the column names.
pub fn csv(text: &str) -> Table {
    let first = text.lines().next().unwrap_or("");
    let sep = [';', '\t', ','].into_iter().max_by_key(|c| first.matches(*c).count()).unwrap_or(',');
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cell.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
        } else if c == '"' {
            quoted = true;
        } else if c == sep {
            row.push(std::mem::take(&mut cell).trim().to_string());
        } else if c == '\n' {
            row.push(std::mem::take(&mut cell).trim().to_string());
            if row.iter().any(|c| !c.is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else if c != '\r' {
            cell.push(c);
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell.trim().to_string());
        rows.push(row);
    }
    if rows.is_empty() {
        return Table::default();
    }
    let columns = rows.remove(0);
    Table { columns, rows }
}

fn json_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// JSON: a list of objects (or an object holding such a list somewhere).
pub fn json(text: &str) -> Result<Table, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("JSON fehlerhaft: {e}"))?;
    fn find_list(v: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
        match v {
            serde_json::Value::Array(a) => Some(a),
            serde_json::Value::Object(o) => o.values().find_map(find_list),
            _ => None,
        }
    }
    let list = match find_list(&v) {
        Some(l) => l.clone(),
        None => vec![v.clone()],
    };
    let mut columns: Vec<String> = Vec::new();
    for item in &list {
        if let serde_json::Value::Object(o) = item {
            for k in o.keys() {
                if !columns.contains(k) {
                    columns.push(k.clone());
                }
            }
        }
    }
    if columns.is_empty() {
        return Ok(Table { columns: vec!["Wert".into()], rows: list.iter().map(|v| vec![json_text(v)]).collect() });
    }
    let rows = list.iter().map(|item| columns.iter().map(|c| item.get(c).map(json_text).unwrap_or_default()).collect()).collect();
    Ok(Table { columns, rows })
}

fn strip_tags(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(s);
    let mut out = String::new();
    let mut inside = false;
    for c in s.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").trim().to_string()
}

/// RSS/Atom/XML: every <item>/<entry> (or repeated element) is a row, its child elements the columns.
pub fn xml(text: &str) -> Table {
    let tag = ["item", "entry"].into_iter().find(|t| text.contains(&format!("<{t}>")) || text.contains(&format!("<{t} "))).unwrap_or("row");
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut columns: Vec<String> = Vec::new();
    let mut items: Vec<Vec<(String, String)>> = Vec::new();
    let mut rest = text;
    while let Some(a) = rest.find(&open) {
        let after = &rest[a..];
        let Some(gt) = after.find('>') else { break };
        let Some(b) = after.find(&close) else { break };
        let body = &after[gt + 1..b];
        let mut fields = Vec::new();
        let mut r = body;
        while let Some(s) = r.find('<') {
            let t = &r[s + 1..];
            if t.starts_with('/') || t.starts_with('!') || t.starts_with('?') {
                r = &t[1..];
                continue;
            }
            let name_end = t.find(|c: char| c == '>' || c == ' ' || c == '/').unwrap_or(t.len());
            let name = t[..name_end].to_string();
            let Some(gt2) = t.find('>') else { break };
            if t[..gt2].ends_with('/') {
                // <link href="…"/> (Atom): take the address
                let val = t[..gt2].split("href=\"").nth(1).and_then(|x| x.split('"').next()).unwrap_or("").to_string();
                fields.push((name, val));
                r = &t[gt2 + 1..];
                continue;
            }
            let endtag = format!("</{name}>");
            let Some(e) = t.find(&endtag) else {
                r = &t[gt2 + 1..];
                continue;
            };
            fields.push((name.clone(), strip_tags(&t[gt2 + 1..e])));
            r = &t[e + endtag.len()..];
        }
        for (n, _) in &fields {
            if !columns.contains(n) {
                columns.push(n.clone());
            }
        }
        items.push(fields);
        rest = &after[b + close.len()..];
    }
    let rows = items.iter().map(|f| columns.iter().map(|c| f.iter().find(|(n, _)| n == c).map(|x| x.1.clone()).unwrap_or_default()).collect()).collect();
    Table { columns, rows }
}

fn excel(bytes: &[u8], sheet: usize) -> Result<Table, String> {
    use calamine::{open_workbook_auto_from_rs, Data, Reader};
    let mut wb = open_workbook_auto_from_rs(std::io::Cursor::new(bytes.to_vec())).map_err(|e| format!("Tabelle nicht lesbar: {e}"))?;
    let names = wb.sheet_names().to_vec();
    let name = names.get(sheet).or(names.first()).cloned().ok_or("Die Tabelle hat kein Blatt")?;
    let range = wb.worksheet_range(&name).map_err(|e| format!("Blatt „{name}“: {e}"))?;
    let mut rows: Vec<Vec<String>> = range
        .rows()
        .map(|r| {
            r.iter()
                .map(|c| match c {
                    Data::Empty => String::new(),
                    Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
                    other => other.to_string(),
                })
                .collect::<Vec<String>>()
        })
        .filter(|r| r.iter().any(|c| !c.is_empty()))
        .collect();
    if rows.is_empty() {
        return Ok(Table::default());
    }
    let columns = rows.remove(0);
    Ok(Table { columns, rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_json_xml() {
        let t = csv("Name;Funktion\n\"Müller, Anna\";Leitung\nBernd Bauer;\"Technik \"\"Ton\"\"\"\n");
        assert_eq!(t.columns, vec!["Name", "Funktion"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.cell(0, 0), "Müller, Anna");
        assert_eq!(t.cell(1, 1), "Technik \"Ton\"");
        let j = json(r#"{"daten":[{"name":"A","punkte":3},{"name":"B","punkte":5,"extra":true}]}"#).unwrap();
        assert_eq!(j.columns, vec!["name", "punkte", "extra"]);
        assert_eq!(j.cell(1, 1), "5");
        let x = xml("<rss><channel><title>Kanal</title><item><title>Erste &amp; beste</title><description><![CDATA[<b>Text</b> eins]]></description></item><item><title>Zweite</title></item></channel></rss>");
        assert_eq!(x.columns, vec!["title", "description"]);
        assert_eq!(x.cell(0, 0), "Erste & beste");
        assert_eq!(x.cell(0, 1), "Text eins");
        assert_eq!(x.cell(1, 0), "Zweite");
    }

    /// A real Excel file (written with ffmpeg-free means: a minimal xlsx made by hand is too long,
    /// so an ODS/XLSX is only read when one exists in the test folder) and a text file from disk.
    #[test]
    fn files_from_disk() {
        let dir = std::env::temp_dir().join(format!("takedeck-data-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("namen.txt");
        std::fs::write(&p, "Anna\n\nBernd\n").unwrap();
        let t = load(&DataSource { path: p.to_string_lossy().to_string(), ..Default::default() }).unwrap();
        assert_eq!(t.rows.len(), 2);
        let p = dir.join("namen.csv");
        std::fs::write(&p, "a,b\n1,2\n").unwrap();
        let t = load(&DataSource { path: p.to_string_lossy().to_string(), ..Default::default() }).unwrap();
        assert_eq!(t.cell(0, 1), "2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A real Excel file (made by shots/make_xlsx.py): column names, text and numbers.
    #[test]
    fn excel_file() {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/shots/namen.xlsx");
        if !std::path::Path::new(p).exists() {
            return;
        }
        let t = load(&DataSource { path: p.into(), ..Default::default() }).unwrap();
        assert_eq!(t.columns, vec!["Name", "Punkte"]);
        assert_eq!(t.cell(0, 0), "Anna Müller");
        assert_eq!(t.cell(0, 1), "12");
        assert_eq!(t.cell(1, 1), "7.5");
    }
}
