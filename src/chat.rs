use crate::tasks;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const HISTORY_CAP: usize = 50;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Message {
    pub mine: bool,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct History {
    pub messages: Vec<Message>,
}

impl History {
    pub fn push(&mut self, mine: bool, text: String) {
        self.messages.push(Message { mine, text });
        if self.messages.len() > HISTORY_CAP {
            let drop = self.messages.len() - HISTORY_CAP;
            self.messages.drain(0..drop);
        }
    }
}

fn path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("daily-routine-widget")
        .join("chat.json")
}

pub fn load() -> History {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(h: &History) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(s) = serde_json::to_string_pretty(h) {
        let _ = std::fs::write(&p, s);
    }
}

pub fn system_prompt(today_key: &str, today_label: &str, tasks: &tasks::Store) -> String {
    let existing = existing_tasks_json(tasks);
    format!(
        "Сегодня {today_key} ({today_label}). Текущий список задач (JSON, date/text/status): \
         {existing}\n\
         Пользователь присылает дела вперемешку — на сегодня, завтра, другой день недели, \
         иногда без даты (тогда дата — сегодня) — либо просит удалить/отменить/убрать что-то \
         из списка, либо очистить весь список сразу (за день или вообще всё). Ответь ТОЛЬКО \
         JSON-массивом без markdown и пояснений, каждый элемент вида \
         {{\"action\":\"add\"|\"delete\"|\"delete_all\",\"date\":\"YYYY-MM-DD\",\"text\":\"...\"}}. \
         Дата — абсолютная, посчитанная от сегодняшней. Для \"delete\" date и text должны ТОЧНО \
         совпадать с существующей задачей из списка выше. Для \"delete_all\" text не нужен; date — \
         либо конкретный день, чтобы очистить только его, либо литерал \"all\", чтобы удалить \
         вообще все задачи из списка выше. Текст для \"add\" — кратко переформулированная задача \
         на русском, без даты внутри."
    )
}

fn existing_tasks_json(tasks: &tasks::Store) -> String {
    #[derive(Serialize)]
    struct Item<'a> {
        date: &'a str,
        text: &'a str,
        status: &'static str,
    }
    let items: Vec<Item> = tasks
        .days
        .iter()
        .flat_map(|(date, list)| {
            list.iter().map(move |t| Item {
                date,
                text: &t.text,
                status: status_key(t.status),
            })
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}

fn status_key(status: tasks::Status) -> &'static str {
    match status {
        tasks::Status::Today => "today",
        tasks::Status::InProgress => "in_progress",
        tasks::Status::Done => "done",
    }
}

fn default_action() -> String {
    "add".to_string()
}

#[derive(Deserialize)]
pub struct ParsedTask {
    #[serde(default = "default_action")]
    pub action: String,
    pub date: String,
    #[serde(default)]
    pub text: String,
}

pub fn parse_tasks(reply: &str) -> Result<Vec<ParsedTask>, String> {
    let cleaned = strip_fence(reply);
    if let Ok(tasks) = serde_json::from_str::<Vec<ParsedTask>>(cleaned) {
        return Ok(tasks);
    }
    let (Some(start), Some(end)) = (cleaned.find('['), cleaned.rfind(']')) else {
        return Err(format!("не нашёл JSON-массив в ответе: {reply}"));
    };
    if end < start {
        return Err(format!("не нашёл JSON-массив в ответе: {reply}"));
    }
    serde_json::from_str::<Vec<ParsedTask>>(&cleaned[start..=end])
        .map_err(|e| format!("не разобрал JSON ({e}): {reply}"))
}

fn strip_fence(text: &str) -> &str {
    let t = text.trim();
    let Some(rest) = t.strip_prefix("```") else {
        return t;
    };
    let rest = rest.strip_prefix("json").unwrap_or(rest);
    rest.strip_suffix("```").unwrap_or(rest).trim()
}

pub fn confirmation(added: &[(String, String)], removed: &[(String, String)]) -> String {
    if added.is_empty() && removed.is_empty() {
        return "Ничего не изменилось — не нашёл, что добавить или удалить.".to_string();
    }
    let mut out = String::new();
    if !added.is_empty() {
        let mut sorted = added.to_vec();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        out.push_str(&format!("Сохранено ({}):\n", sorted.len()));
        for (date, text) in sorted {
            out.push_str(&format!("{date} — {text}\n"));
        }
    }
    if !removed.is_empty() {
        let mut sorted = removed.to_vec();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        out.push_str(&format!("Удалено ({}):\n", sorted.len()));
        for (date, text) in sorted {
            out.push_str(&format!("{date} — {text}\n"));
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_json_array() {
        let tasks = parse_tasks(r#"[{"date":"2026-08-16","text":"позвонить в банк"}]"#).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].date, "2026-08-16");
        assert_eq!(tasks[0].text, "позвонить в банк");
    }

    #[test]
    fn parses_fenced_json_array() {
        let reply = "```json\n[{\"date\":\"2026-08-15\",\"text\":\"купить хлеб\"}]\n```";
        let tasks = parse_tasks(reply).unwrap();
        assert_eq!(tasks.len(), 1);
    }

    #[test]
    fn parses_json_with_surrounding_prose() {
        let reply = "Вот задачи:\n[{\"date\":\"2026-08-15\",\"text\":\"x\"}]\nготово";
        let tasks = parse_tasks(reply).unwrap();
        assert_eq!(tasks.len(), 1);
    }

    #[test]
    fn malformed_json_returns_error() {
        assert!(parse_tasks("не могу помочь").is_err());
    }

    #[test]
    fn history_caps_at_fifty() {
        let mut h = History::default();
        for i in 0..60 {
            h.push(true, format!("msg {i}"));
        }
        assert_eq!(h.messages.len(), 50);
        assert_eq!(h.messages[0].text, "msg 10");
    }

    #[test]
    fn confirmation_groups_and_sorts_by_date() {
        let added = vec![
            ("2026-08-16".to_string(), "b".to_string()),
            ("2026-08-15".to_string(), "a".to_string()),
        ];
        let msg = confirmation(&added, &[]);
        assert!(msg.find("2026-08-15").unwrap() < msg.find("2026-08-16").unwrap());
    }

    #[test]
    fn confirmation_reports_removed_tasks() {
        let removed = vec![("2026-08-15".to_string(), "купить хлеб".to_string())];
        let msg = confirmation(&[], &removed);
        assert!(msg.contains("Удалено"));
        assert!(msg.contains("купить хлеб"));
    }

    #[test]
    fn confirmation_empty_is_friendly() {
        assert!(!confirmation(&[], &[]).contains('{'));
    }

    #[test]
    fn parse_tasks_defaults_action_to_add() {
        let tasks = parse_tasks(r#"[{"date":"2026-08-16","text":"позвонить в банк"}]"#).unwrap();
        assert_eq!(tasks[0].action, "add");
    }

    #[test]
    fn parse_tasks_reads_delete_action() {
        let tasks =
            parse_tasks(r#"[{"action":"delete","date":"2026-08-16","text":"купить хлеб"}]"#)
                .unwrap();
        assert_eq!(tasks[0].action, "delete");
    }
}
