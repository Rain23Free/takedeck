//! File windows and other slow jobs run beside the program, so the broadcast never stands
//! still. Every place asks again on each picture until the answer is there.

use std::any::Any;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

type Slot = Arc<Mutex<Option<Box<dyn Any + Send>>>>;

fn jobs() -> &'static Mutex<HashMap<String, Slot>> {
    static J: OnceLock<Mutex<HashMap<String, Slot>>> = OnceLock::new();
    J.get_or_init(Default::default)
}

fn note() -> &'static Mutex<Option<String>> {
    static N: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    N.get_or_init(Default::default)
}

/// Something to tell the user (asked once per picture by the main window).
pub fn take_note() -> Option<String> {
    note().lock().unwrap().take()
}

/// Is the job of this name still running (or its answer not fetched yet)?
pub fn busy(key: &str) -> bool {
    jobs().lock().unwrap().contains_key(key)
}

/// Starts `job` beside the program when `start` is set; gives the answer once when it is there.
pub fn work<T: Send + 'static>(key: &str, start: bool, job: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let mut all = jobs().lock().unwrap();
    if let Some(s) = all.get(key).cloned() {
        let done = s.lock().unwrap().take();
        if let Some(v) = done {
            all.remove(key);
            return v.downcast::<T>().ok().map(|v| *v);
        }
        if start {
            *note().lock().unwrap() = Some("Das ist schon offen oder läuft noch – ein Auswahlfenster liegt vielleicht hinter dem Programm.".into());
        }
        return None;
    }
    if start {
        let slot: Slot = Default::default();
        all.insert(key.to_string(), slot.clone());
        std::thread::spawn(move || {
            let v = job();
            *slot.lock().unwrap() = Some(Box::new(v));
        });
    }
    None
}

fn dialog(title: &str, filter: Option<(&str, &[&str])>) -> rfd::FileDialog {
    let mut d = rfd::FileDialog::new();
    if !title.is_empty() {
        d = d.set_title(title);
    }
    if let Some((n, e)) = filter {
        d = d.add_filter(n, e);
    }
    d
}

pub fn file(key: &str, hit: bool, title: &str, filter: (&str, &[&str])) -> Option<PathBuf> {
    let d = dialog(title, Some(filter));
    work(key, hit, move || d.pick_file()).flatten()
}

pub fn files(key: &str, hit: bool, title: &str, filter: Option<(&str, &[&str])>) -> Option<Vec<PathBuf>> {
    let d = dialog(title, filter);
    work(key, hit, move || d.pick_files()).flatten()
}

pub fn folder(key: &str, hit: bool, title: &str) -> Option<PathBuf> {
    let d = dialog(title, None);
    work(key, hit, move || d.pick_folder()).flatten()
}

pub fn save(key: &str, hit: bool, title: &str, filter: (&str, &[&str]), name: &str) -> Option<PathBuf> {
    let d = dialog(title, Some(filter)).set_file_name(name);
    work(key, hit, move || d.save_file()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_beside_the_program() {
        assert_eq!(work("t1", false, || 1), None);
        assert_eq!(work("t1", true, || { std::thread::sleep(std::time::Duration::from_millis(80)); 7 }), None);
        assert!(busy("t1"));
        assert_eq!(work("t1", true, || 9), None);
        assert!(take_note().is_some());
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(work("t1", false, || 1), Some(7));
        assert!(!busy("t1"));
    }
}
