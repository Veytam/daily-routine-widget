use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Today,
    InProgress,
    Done,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Today => "На сегодня",
            Status::InProgress => "В работе",
            Status::Done => "Сделано",
        }
    }
}

#[derive(Serialize, Clone, PartialEq)]
pub struct Task {
    pub text: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trello_card_id: Option<String>,
    #[serde(default)]
    pub updated_at: i64,
}

impl<'de> Deserialize<'de> for Task {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            text: String,
            #[serde(default)]
            status: Option<Status>,
            #[serde(default)]
            done: Option<bool>,
            #[serde(default)]
            trello_card_id: Option<String>,
            #[serde(default)]
            updated_at: i64,
        }
        let raw = Raw::deserialize(deserializer)?;
        let status = raw.status.unwrap_or(if raw.done.unwrap_or(false) {
            Status::Done
        } else {
            Status::Today
        });
        Ok(Task {
            text: raw.text,
            status,
            trello_card_id: raw.trello_card_id,
            updated_at: raw.updated_at,
        })
    }
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct Store {
    pub days: BTreeMap<String, Vec<Task>>,
}

impl Store {
    pub fn merge(&mut self, date: &str, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        merge_into(self.days.entry(date.to_string()).or_default(), text)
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
                if list[i].status != Status::Done {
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

pub fn apply_status_change(list: &mut [Task], text: &str, new_status: Status) -> Option<String> {
    let text = text.to_lowercase();
    let t = list.iter_mut().find(|t| t.text.to_lowercase() == text)?;
    if t.status == new_status {
        return None;
    }
    t.status = new_status;
    t.updated_at = now_unix();
    t.trello_card_id.clone()
}

pub fn merge_into(list: &mut Vec<Task>, text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    if list.iter().any(|t| t.text.to_lowercase() == text.to_lowercase()) {
        return false;
    }
    list.push(Task {
        text: text.to_string(),
        status: Status::Today,
        trello_card_id: None,
        updated_at: now_unix(),
    });
    true
}

pub fn remove_by_text(list: &mut Vec<Task>, text: &str) -> Option<String> {
    let text = text.to_lowercase();
    let idx = list.iter().position(|t| t.text.to_lowercase() == text)?;
    list.remove(idx).trello_card_id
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

pub fn now_unix() -> i64 {
    shell_date("+%s").parse().unwrap_or(0)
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
    fn merge_into_blank_text_leaves_list_untouched() {
        let mut list: Vec<Task> = Vec::new();
        assert!(!merge_into(&mut list, "   "));
        assert!(list.is_empty());
    }

    #[test]
    fn merge_into_adds_and_dedups_case_insensitively() {
        let mut list: Vec<Task> = Vec::new();
        assert!(merge_into(&mut list, "Погладить Юлю"));
        assert!(!merge_into(&mut list, "погладить юлю"));
        assert_eq!(list.len(), 1);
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
        s.days.get_mut("2026-08-15").unwrap()[0].status = Status::Done;
        s.seed_if_empty("2026-08-15", &["a", "b", "c"]);
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 2);
        assert_eq!(s.days.get("2026-08-15").unwrap()[0].status, Status::Done);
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
        s.days.get_mut("2026-08-15").unwrap()[1].status = Status::Done;
        assert!(s.carry_over_unfinished("2026-08-16"));
        assert_eq!(s.days.get("2026-08-15").unwrap().len(), 1);
        assert_eq!(s.days.get("2026-08-15").unwrap()[0].status, Status::Done);
        let today = s.days.get("2026-08-16").unwrap();
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].text, "незавершённая задача");
        assert_eq!(today[0].status, Status::Today);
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
    fn carry_over_preserves_in_progress_status() {
        let mut s = Store::default();
        s.merge("2026-08-15", "задача в работе");
        s.days.get_mut("2026-08-15").unwrap()[0].status = Status::InProgress;
        assert!(s.carry_over_unfinished("2026-08-16"));
        let today = s.days.get("2026-08-16").unwrap();
        assert_eq!(today[0].status, Status::InProgress);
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

    #[test]
    fn legacy_done_true_deserializes_as_done_status() {
        let t: Task = serde_json::from_str(r#"{"text":"старая задача","done":true}"#).unwrap();
        assert_eq!(t.status, Status::Done);
        assert_eq!(t.trello_card_id, None);
        assert_eq!(t.updated_at, 0);
    }

    #[test]
    fn legacy_done_false_deserializes_as_today_status() {
        let t: Task = serde_json::from_str(r#"{"text":"старая задача","done":false}"#).unwrap();
        assert_eq!(t.status, Status::Today);
    }

    #[test]
    fn new_format_status_round_trips() {
        let t = Task {
            text: "новая задача".to_string(),
            status: Status::InProgress,
            trello_card_id: Some("abc123".to_string()),
            updated_at: 1_700_000_000,
        };
        let json = serde_json::to_string(&t).unwrap();
        let back: Task = serde_json::from_str(&json).unwrap();
        assert!(back == t);
    }

    #[test]
    fn apply_status_change_returns_card_id_and_bumps_updated_at() {
        let mut list = vec![Task {
            text: "задача".to_string(),
            status: Status::Today,
            trello_card_id: Some("card1".to_string()),
            updated_at: 0,
        }];
        let card_id = apply_status_change(&mut list, "задача", Status::InProgress);
        assert_eq!(card_id, Some("card1".to_string()));
        assert_eq!(list[0].status, Status::InProgress);
        assert!(list[0].updated_at > 0);
    }

    #[test]
    fn remove_by_text_returns_card_id_and_removes_task() {
        let mut list = vec![Task {
            text: "задача".to_string(),
            status: Status::Today,
            trello_card_id: Some("card1".to_string()),
            updated_at: 0,
        }];
        assert_eq!(remove_by_text(&mut list, "ЗАДАЧА"), Some("card1".to_string()));
        assert!(list.is_empty());
    }

    #[test]
    fn remove_by_text_missing_returns_none() {
        let mut list: Vec<Task> = Vec::new();
        assert_eq!(remove_by_text(&mut list, "нет такой"), None);
    }

    #[test]
    fn apply_status_change_noop_when_status_unchanged() {
        let mut list = vec![Task {
            text: "задача".to_string(),
            status: Status::Today,
            trello_card_id: None,
            updated_at: 0,
        }];
        assert_eq!(apply_status_change(&mut list, "задача", Status::Today), None);
        assert_eq!(list[0].updated_at, 0);
    }
}
