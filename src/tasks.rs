use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Task {
    pub text: String,
    pub done: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct Store {
    pub days: BTreeMap<String, Vec<Task>>,
}

impl Store {
    pub fn merge(&mut self, date: &str, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        let day = self.days.entry(date.to_string()).or_default();
        if day.iter().any(|t| t.text.to_lowercase() == text.to_lowercase()) {
            return false;
        }
        day.push(Task {
            text: text.to_string(),
            done: false,
        });
        true
    }

    pub fn seed_if_empty(&mut self, date: &str, texts: &[&str]) {
        if self.days.contains_key(date) {
            return;
        }
        for text in texts {
            self.merge(date, text);
        }
    }
}

pub fn load(path: &Path) -> Store {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, store: &Store) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(s) = serde_json::to_string_pretty(store) {
        let _ = std::fs::write(path, s);
    }
}

pub fn today_key() -> String {
    shell_date("+%Y-%m-%d")
}

pub fn today_label() -> String {
    let key = shell_date("+%Y-%m-%d");
    let dow = shell_date("+%a");
    format!("{key} ({dow})")
}

fn shell_date(fmt: &str) -> String {
    std::process::Command::new("date")
        .arg(fmt)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_adds_new_task() {
        let mut s = Store::default();
        assert!(s.merge("2026-08-15", "купить хлеб"));
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 1);
    }

    #[test]
    fn merge_dedups_exact_text_same_day() {
        let mut s = Store::default();
        assert!(s.merge("2026-08-15", "купить хлеб"));
        assert!(!s.merge("2026-08-15", "купить хлеб"));
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 1);
    }

    #[test]
    fn merge_dedups_case_insensitive() {
        let mut s = Store::default();
        assert!(s.merge("2026-08-15", "Погладить Юлю"));
        assert!(!s.merge("2026-08-15", "погладить юлю"));
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 1);
    }

    #[test]
    fn merge_same_text_different_days_both_kept() {
        let mut s = Store::default();
        assert!(s.merge("2026-08-15", "созвон"));
        assert!(s.merge("2026-08-16", "созвон"));
        assert_eq!(s.days.len(), 2);
    }

    #[test]
    fn seed_only_runs_once() {
        let mut s = Store::default();
        s.seed_if_empty("2026-08-15", &["a", "b"]);
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 2);
        s.days.get_mut("2026-08-15").unwrap()[0].done = true;
        s.seed_if_empty("2026-08-15", &["a", "b", "c"]);
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 2);
        assert!(s.days.get("2026-08-15").unwrap()[0].done);
    }

    #[test]
    fn blank_text_is_ignored() {
        let mut s = Store::default();
        assert!(!s.merge("2026-08-15", "   "));
        assert!(s.days.get("2026-08-15").is_none());
    }
}
