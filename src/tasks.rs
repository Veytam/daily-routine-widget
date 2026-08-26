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

    pub fn remove(&mut self, date: &str, text: &str) -> bool {
        let text = text.trim().to_lowercase();
        let Some(list) = self.days.get_mut(date) else {
            return false;
        };
        let before = list.len();
        list.retain(|t| t.text.to_lowercase() != text);
        list.len() != before
    }

    pub fn clear_day(&mut self, date: &str) -> Vec<(String, String)> {
        self.days
            .remove(date)
            .unwrap_or_default()
            .into_iter()
            .map(|t| (date.to_string(), t.text))
            .collect()
    }

    pub fn clear_all(&mut self) -> Vec<(String, String)> {
        let removed: Vec<(String, String)> = self
            .days
            .iter()
            .flat_map(|(date, list)| list.iter().map(move |t| (date.clone(), t.text.clone())))
            .collect();
        self.days.clear();
        removed
    }

    pub fn seed_if_empty(&mut self, date: &str, texts: &[&str]) {
        if self.days.contains_key(date) {
            return;
        }
        for text in texts {
            self.merge(date, text);
        }
    }

    pub fn carry_over_unfinished(&mut self, today: &str) -> bool {
        let mut moved = Vec::new();
        for (day, list) in self.days.iter_mut() {
            if day.as_str() >= today {
                continue;
            }
            let mut i = 0;
            while i < list.len() {
                if !list[i].done {
                    moved.push(list.remove(i));
                } else {
                    i += 1;
                }
            }
        }
        if moved.is_empty() {
            return false;
        }
        let today_list = self.days.entry(today.to_string()).or_default();
        for task in moved {
            if !today_list.iter().any(|t| t.text.to_lowercase() == task.text.to_lowercase()) {
                today_list.push(task);
            }
        }
        true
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

    #[test]
    fn remove_deletes_matching_task_case_insensitively() {
        let mut s = Store::default();
        s.merge("2026-08-15", "Купить хлеб");
        assert!(s.remove("2026-08-15", "купить хлеб"));
        assert!(s.days.get("2026-08-15").unwrap().is_empty());
    }

    #[test]
    fn remove_missing_task_returns_false() {
        let mut s = Store::default();
        s.merge("2026-08-15", "купить хлеб");
        assert!(!s.remove("2026-08-15", "погладить кота"));
        assert!(!s.remove("2026-08-16", "купить хлеб"));
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 1);
    }

    #[test]
    fn carry_over_moves_unfinished_tasks_to_today() {
        let mut s = Store::default();
        s.merge("2026-08-15", "незавершённая задача");
        s.merge("2026-08-15", "готовая задача");
        s.days.get_mut("2026-08-15").unwrap()[1].done = true;
        assert!(s.carry_over_unfinished("2026-08-16"));
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 1);
        assert!(s.days.get("2026-08-15").unwrap()[0].done);
        let today = s.days.get("2026-08-16").unwrap();
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].text, "незавершённая задача");
        assert!(!today[0].done);
    }

    #[test]
    fn carry_over_skips_duplicate_already_on_today() {
        let mut s = Store::default();
        s.merge("2026-08-15", "созвон");
        s.merge("2026-08-16", "созвон");
        assert!(s.carry_over_unfinished("2026-08-16"));
        assert!(s.days.get("2026-08-15").unwrap().is_empty());
        assert_eq!(s.days.get("2026-08-16").unwrap().len(), 1);
    }

    #[test]
    fn carry_over_noop_when_nothing_unfinished() {
        let mut s = Store::default();
        assert!(!s.carry_over_unfinished("2026-08-16"));
        assert!(s.days.is_empty());
    }

    #[test]
    fn clear_day_removes_only_that_day() {
        let mut s = Store::default();
        s.merge("2026-08-15", "a");
        s.merge("2026-08-15", "b");
        s.merge("2026-08-16", "c");
        let removed = s.clear_day("2026-08-15");
        assert_eq!(removed.len(), 2);
        assert!(s.days.get("2026-08-15").is_none());
        assert_eq!(s.days.get("2026-08-16").unwrap().len(), 1);
    }

    #[test]
    fn clear_day_missing_returns_empty() {
        let mut s = Store::default();
        assert!(s.clear_day("2026-08-15").is_empty());
    }

    #[test]
    fn clear_all_wipes_every_day() {
        let mut s = Store::default();
        s.merge("2026-08-15", "a");
        s.merge("2026-08-16", "b");
        let removed = s.clear_all();
        assert_eq!(removed.len(), 2);
        assert!(s.days.is_empty());
    }
}
