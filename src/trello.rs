use crate::envfile;
use crate::tasks::Status;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub type CreateSlot = Arc<Mutex<Vec<CreateResult>>>;
pub type PullSlot = Arc<Mutex<Option<Result<Vec<RemoteCard>, String>>>>;

pub struct CreateResult {
    pub date: String,
    pub text: String,
    pub outcome: Result<(String, i64), String>,
}

#[derive(Clone)]
pub struct RemoteCard {
    pub id: String,
    pub name: String,
    pub status: Status,
    pub last_activity: i64,
}

#[derive(Clone)]
struct Marker {
    name: String,
    label_id: String,
}

#[derive(Clone)]
pub struct TrelloContext {
    list_ids: HashMap<Status, String>,
    markers: Vec<Marker>,
}

impl TrelloContext {
    fn list_id(&self, s: Status) -> &str {
        self.list_ids.get(&s).map(String::as_str).unwrap_or_default()
    }
}

static CTX_CACHE: Mutex<Option<TrelloContext>> = Mutex::new(None);

fn creds(env_dir: &Path) -> Result<(String, String), String> {
    let env = envfile::read(&env_dir.join(".env"));
    let key = env.get("TRELLO_API_KEY").cloned().unwrap_or_default();
    let token = env.get("TRELLO_TOKEN").cloned().unwrap_or_default();
    let mut missing = Vec::new();
    if key.is_empty() {
        missing.push("TRELLO_API_KEY");
    }
    if token.is_empty() {
        missing.push("TRELLO_TOKEN");
    }
    if !missing.is_empty() {
        return Err(format!("нет {} в .env", missing.join(", ")));
    }
    Ok((key, token))
}

pub fn creds_present(env_dir: &Path) -> bool {
    creds(env_dir).is_ok()
}

pub fn context(env_dir: &Path) -> Result<TrelloContext, String> {
    if let Some(ctx) = CTX_CACHE.lock().ok().and_then(|g| g.clone()) {
        return Ok(ctx);
    }
    let (key, token) = creds(env_dir)?;
    let ctx = resolve(&key, &token, env_dir)?;
    if let Ok(mut g) = CTX_CACHE.lock() {
        *g = Some(ctx.clone());
    }
    Ok(ctx)
}

fn resolve(key: &str, token: &str, env_dir: &Path) -> Result<TrelloContext, String> {
    let board_id = find_board_id(key, token, env_dir)?;
    let lists_resp = trello_get(
        key,
        token,
        &format!("/1/boards/{board_id}/lists"),
        &[("fields", "id,name,pos")],
    )?;
    let lists = lists_resp.as_array().cloned().unwrap_or_default();

    let mut list_ids = HashMap::new();
    for status in [Status::Today, Status::InProgress, Status::Done] {
        let found = lists.iter().find(|l| {
            l.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(status.label()))
        });
        let Some(found) = found else {
            return Err(format!("на доске Trello нет списка «{}»", status.label()));
        };
        let id = found
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Trello: список без id".to_string())?;
        list_ids.insert(status, id.to_string());
    }

    let legend = lists
        .iter()
        .min_by(|a, b| pos_of(a).partial_cmp(&pos_of(b)).unwrap_or(std::cmp::Ordering::Equal))
        .ok_or_else(|| "на доске Trello нет ни одного списка".to_string())?;
    let legend_id = legend
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Trello: список-легенда без id".to_string())?;

    let cards_resp = trello_get(
        key,
        token,
        &format!("/1/lists/{legend_id}/cards"),
        &[("fields", "name,idLabels")],
    )?;
    let cards = cards_resp.as_array().cloned().unwrap_or_default();
    let markers = build_markers(&cards);
    if markers.is_empty() {
        return Err("в легенде Trello нет ни одной карточки-маркера с лейблом".to_string());
    }

    Ok(TrelloContext { list_ids, markers })
}

fn pos_of(v: &Value) -> f64 {
    v.get("pos").and_then(Value::as_f64).unwrap_or(f64::MAX)
}

fn build_markers(cards: &[Value]) -> Vec<Marker> {
    cards
        .iter()
        .filter_map(|c| {
            let name = c.get("name").and_then(Value::as_str)?.trim();
            if name.is_empty() {
                return None;
            }
            let label_id = c
                .get("idLabels")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(Value::as_str)?;
            Some(Marker {
                name: name.to_string(),
                label_id: label_id.to_string(),
            })
        })
        .collect()
}

fn find_board_id(key: &str, token: &str, env_dir: &Path) -> Result<String, String> {
    let resp = trello_get(
        key,
        token,
        "/1/members/me/boards",
        &[("filter", "open"), ("fields", "id,name")],
    )?;
    let boards = resp.as_array().cloned().unwrap_or_default();
    let override_id = envfile::read(&env_dir.join(".env")).get("TRELLO_BOARD_ID").cloned();
    pick_board_id(&boards, override_id.as_deref())
}

fn pick_board_id(boards: &[Value], override_id: Option<&str>) -> Result<String, String> {
    let with_override = || {
        override_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    match boards.len() {
        1 => boards[0]
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "Trello: доска без id".to_string()),
        0 => with_override()
            .ok_or_else(|| "не нашёл ни одной открытой доски Trello — укажи TRELLO_BOARD_ID в .env".to_string()),
        n => with_override().ok_or_else(|| {
            format!("нашёл {n} открытых досок Trello — укажи нужную через TRELLO_BOARD_ID в .env")
        }),
    }
}

fn trello_request(
    method: &str,
    key: &str,
    token: &str,
    path: &str,
    params: &[(&str, &str)],
) -> Result<Value, String> {
    let url = format!("https://api.trello.com{path}");
    let mut cmd = Command::new("curl");
    cmd.arg("-sS")
        .args(["--connect-timeout", "10"])
        .args(["--max-time", "20"])
        .arg("-G")
        .args(["-X", method])
        .arg(&url)
        .args(["--data-urlencode", &format!("key={key}")])
        .args(["--data-urlencode", &format!("token={token}")]);
    for (k, v) in params {
        cmd.args(["--data-urlencode", &format!("{k}={v}")]);
    }
    let child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl не запустился: {e}"))?;
    let out = child.wait_with_output().map_err(|e| format!("curl не дождался: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&text)
        .map_err(|_| format!("Trello: не JSON: {}", text.chars().take(200).collect::<String>()))
}

fn trello_get(key: &str, token: &str, path: &str, params: &[(&str, &str)]) -> Result<Value, String> {
    trello_request("GET", key, token, path, params)
}

fn trello_post(key: &str, token: &str, path: &str, params: &[(&str, &str)]) -> Result<Value, String> {
    trello_request("POST", key, token, path, params)
}

fn trello_put(key: &str, token: &str, path: &str, params: &[(&str, &str)]) -> Result<Value, String> {
    trello_request("PUT", key, token, path, params)
}

pub fn create_card(env_dir: &Path, status: Status, name: &str) -> Result<String, String> {
    let (key, token) = creds(env_dir)?;
    let ctx = context(env_dir)?;
    let resp = trello_post(&key, &token, "/1/cards", &[("idList", ctx.list_id(status)), ("name", name)])?;
    resp.get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "Trello не вернул id карточки".to_string())
}

pub fn move_card(env_dir: &Path, card_id: &str, status: Status) -> Result<(), String> {
    let (key, token) = creds(env_dir)?;
    let ctx = context(env_dir)?;
    trello_put(&key, &token, &format!("/1/cards/{card_id}"), &[("idList", ctx.list_id(status))])?;
    Ok(())
}

pub fn spawn_move(env_dir: PathBuf, card_id: String, status: Status) {
    std::thread::spawn(move || {
        if let Err(e) = move_card(&env_dir, &card_id, status) {
            eprintln!("trello: не удалось переместить карточку {card_id}: {e}");
        }
    });
}

pub fn archive_card(env_dir: &Path, card_id: &str) -> Result<(), String> {
    let (key, token) = creds(env_dir)?;
    trello_put(&key, &token, &format!("/1/cards/{card_id}"), &[("closed", "true")])?;
    Ok(())
}

pub fn spawn_archive(env_dir: PathBuf, card_id: String) {
    std::thread::spawn(move || {
        if let Err(e) = archive_card(&env_dir, &card_id) {
            eprintln!("trello: не удалось архивировать карточку {card_id}: {e}");
        }
    });
}

pub fn spawn_create(
    ctx: egui::Context,
    env_dir: PathBuf,
    mailbox: CreateSlot,
    date: String,
    text: String,
    provider: crate::deepseek::Provider,
) {
    std::thread::spawn(move || {
        let outcome = create_and_label(&env_dir, &text, provider);
        if let Ok(mut g) = mailbox.lock() {
            g.push(CreateResult { date, text, outcome });
        }
        ctx.request_repaint();
    });
}

fn create_and_label(
    env_dir: &Path,
    name: &str,
    provider: crate::deepseek::Provider,
) -> Result<(String, i64), String> {
    let card_id = create_card(env_dir, Status::Today, name)?;
    if let Err(e) = classify_and_label(env_dir, name, provider, &card_id) {
        eprintln!("trello: не выбрал метку для «{name}»: {e}");
    }
    Ok((card_id, crate::tasks::now_unix()))
}

fn classify_and_label(
    env_dir: &Path,
    name: &str,
    provider: crate::deepseek::Provider,
    card_id: &str,
) -> Result<(), String> {
    let (key, token) = creds(env_dir)?;
    let ctx = context(env_dir)?;
    let names: Vec<&str> = ctx.markers.iter().map(|m| m.name.as_str()).collect();
    let system = format!(
        "Есть задача «{name}». Выбери ОДНУ метку, которая ей больше всего подходит: {}. \
         Если не уверен — выбери ближайшую по смыслу, но обязательно выбери одну из списка. \
         Ответь только точным названием метки, без пояснений и кавычек.",
        names.join(", ")
    );
    let reply = crate::deepseek::ask_blocking(env_dir, provider, system, vec![], false)?;
    let marker = pick_marker(&reply, &ctx.markers).ok_or_else(|| "нет меток-легенды".to_string())?;
    trello_post(&key, &token, &format!("/1/cards/{card_id}/idLabels"), &[("value", &marker.label_id)])?;
    Ok(())
}

fn pick_marker<'a>(reply: &str, markers: &'a [Marker]) -> Option<&'a Marker> {
    let picked = reply.trim().trim_matches('"');
    markers
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(picked))
        .or_else(|| {
            markers.iter().find(|m| {
                let a = picked.to_lowercase();
                let b = m.name.to_lowercase();
                a.contains(&b) || b.contains(&a)
            })
        })
        .or_else(|| markers.first())
}

pub fn fetch_tracked_cards(env_dir: &Path) -> Result<Vec<RemoteCard>, String> {
    let (key, token) = creds(env_dir)?;
    let ctx = context(env_dir)?;
    let mut out = Vec::new();
    for status in [Status::Today, Status::InProgress, Status::Done] {
        let resp = trello_get(
            &key,
            &token,
            &format!("/1/lists/{}/cards", ctx.list_id(status)),
            &[("fields", "id,name,dateLastActivity")],
        )?;
        for c in resp.as_array().cloned().unwrap_or_default() {
            let id = c.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
            if id.is_empty() {
                continue;
            }
            let name = c.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let last_activity = c
                .get("dateLastActivity")
                .and_then(Value::as_str)
                .and_then(iso8601_to_unix)
                .unwrap_or(0);
            out.push(RemoteCard { id, name, status, last_activity });
        }
    }
    Ok(out)
}

const PULL_REMOVE_GRACE_SECS: i64 = 120;

pub fn reconcile(store: &mut crate::tasks::Store, today: &str, remote: &[RemoteCard]) -> bool {
    let mut changed = false;
    let remote_ids: std::collections::HashSet<&str> = remote.iter().map(|c| c.id.as_str()).collect();
    let now = crate::tasks::now_unix();

    for list in store.days.values_mut() {
        let before = list.len();
        list.retain(|t| match &t.trello_card_id {
            Some(id) if !remote_ids.contains(id.as_str()) => {
                now - t.updated_at <= PULL_REMOVE_GRACE_SECS
            }
            _ => true,
        });
        if list.len() != before {
            changed = true;
        }
    }

    for card in remote {
        let existing = store
            .days
            .values_mut()
            .flatten()
            .find(|t| t.trello_card_id.as_deref() == Some(card.id.as_str()));
        match existing {
            Some(t)
                if card.last_activity > t.updated_at
                    && (t.status != card.status || t.text != card.name) =>
            {
                t.status = card.status;
                t.text = card.name.clone();
                t.updated_at = card.last_activity;
                changed = true;
            }
            Some(_) => {}
            None => {
                let day = store.days.entry(today.to_string()).or_default();
                if !day.iter().any(|t| t.trello_card_id.as_deref() == Some(card.id.as_str())) {
                    day.push(crate::tasks::Task {
                        text: card.name.clone(),
                        status: card.status,
                        trello_card_id: Some(card.id.clone()),
                        updated_at: card.last_activity,
                    });
                    changed = true;
                }
            }
        }
    }
    changed
}

fn iso8601_to_unix(iso: &str) -> Option<i64> {
    let normalized = iso.find('.').map(|i| format!("{}Z", &iso[..i])).unwrap_or_else(|| iso.to_string());
    let out = if cfg!(target_os = "macos") {
        Command::new("date")
            .args(["-j", "-u", "-f", "%Y-%m-%dT%H:%M:%SZ", &normalized, "+%s"])
            .output()
    } else {
        Command::new("date").args(["-u", "-d", iso, "+%s"]).output()
    };
    out.ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{Store, Task};

    fn task(text: &str, status: Status, card_id: Option<&str>, updated_at: i64) -> Task {
        Task {
            text: text.to_string(),
            status,
            trello_card_id: card_id.map(str::to_string),
            updated_at,
        }
    }

    #[test]
    fn reconcile_creates_new_task_for_unknown_card() {
        let mut store = Store::default();
        let remote = vec![RemoteCard {
            id: "c1".to_string(),
            name: "новая из trello".to_string(),
            status: Status::Today,
            last_activity: 100,
        }];
        assert!(reconcile(&mut store, "2026-08-29", &remote));
        let today = store.days.get("2026-08-29").unwrap();
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].trello_card_id.as_deref(), Some("c1"));
    }

    #[test]
    fn reconcile_updates_status_when_remote_is_newer() {
        let mut store = Store::default();
        store
            .days
            .insert("2026-08-28".to_string(), vec![task("задача", Status::Today, Some("c1"), 50)]);
        let remote = vec![RemoteCard {
            id: "c1".to_string(),
            name: "задача".to_string(),
            status: Status::Done,
            last_activity: 200,
        }];
        assert!(reconcile(&mut store, "2026-08-29", &remote));
        assert_eq!(store.days.get("2026-08-28").unwrap()[0].status, Status::Done);
    }

    #[test]
    fn reconcile_ignores_stale_remote_update() {
        let mut store = Store::default();
        store.days.insert(
            "2026-08-28".to_string(),
            vec![task("задача", Status::InProgress, Some("c1"), 500)],
        );
        let remote = vec![RemoteCard {
            id: "c1".to_string(),
            name: "задача".to_string(),
            status: Status::Today,
            last_activity: 100,
        }];
        assert!(!reconcile(&mut store, "2026-08-29", &remote));
        assert_eq!(store.days.get("2026-08-28").unwrap()[0].status, Status::InProgress);
    }

    #[test]
    fn reconcile_no_duplicate_for_card_parked_in_past_day() {
        let mut store = Store::default();
        store.days.insert(
            "2026-08-01".to_string(),
            vec![task("старая готовая", Status::Done, Some("c1"), 999_999)],
        );
        let remote = vec![RemoteCard {
            id: "c1".to_string(),
            name: "старая готовая".to_string(),
            status: Status::Done,
            last_activity: 100,
        }];
        assert!(!reconcile(&mut store, "2026-08-29", &remote));
        assert!(store.days.get("2026-08-29").is_none());
    }

    #[test]
    fn reconcile_picks_up_rename_from_trello() {
        let mut store = Store::default();
        store
            .days
            .insert("2026-08-28".to_string(), vec![task("старое имя", Status::Today, Some("c1"), 50)]);
        let remote = vec![RemoteCard {
            id: "c1".to_string(),
            name: "новое имя".to_string(),
            status: Status::Today,
            last_activity: 200,
        }];
        assert!(reconcile(&mut store, "2026-08-29", &remote));
        assert_eq!(store.days.get("2026-08-28").unwrap()[0].text, "новое имя");
    }

    #[test]
    fn reconcile_removes_task_archived_in_trello_after_grace_period() {
        let mut store = Store::default();
        store.days.insert(
            "2026-08-28".to_string(),
            vec![task("удалённая в trello", Status::Today, Some("c1"), 0)],
        );
        assert!(reconcile(&mut store, "2026-08-29", &[]));
        assert!(store.days.get("2026-08-28").unwrap().is_empty());
    }

    #[test]
    fn reconcile_keeps_freshly_created_task_missing_from_stale_pull() {
        let mut store = Store::default();
        store.days.insert(
            "2026-08-28".to_string(),
            vec![task("только что создана", Status::Today, Some("c1"), crate::tasks::now_unix())],
        );
        assert!(!reconcile(&mut store, "2026-08-29", &[]));
        assert_eq!(store.days.get("2026-08-28").unwrap().len(), 1);
    }

    #[test]
    fn reconcile_never_touches_task_without_trello_id() {
        let mut store = Store::default();
        store
            .days
            .insert("2026-08-28".to_string(), vec![task("локальная задача", Status::Today, None, 0)]);
        assert!(!reconcile(&mut store, "2026-08-29", &[]));
        assert_eq!(store.days.get("2026-08-28").unwrap().len(), 1);
    }

    #[test]
    fn pick_board_id_single_open_board_wins() {
        let boards = serde_json::json!([{"id": "b1", "name": "Board"}]);
        assert_eq!(pick_board_id(boards.as_array().unwrap(), None).unwrap(), "b1");
    }

    #[test]
    fn pick_board_id_zero_requires_override() {
        assert!(pick_board_id(&[], None).is_err());
        assert_eq!(pick_board_id(&[], Some("manual")).unwrap(), "manual");
    }

    #[test]
    fn pick_board_id_many_requires_override() {
        let boards = serde_json::json!([{"id": "b1"}, {"id": "b2"}]);
        let boards = boards.as_array().unwrap();
        assert!(pick_board_id(boards, None).is_err());
        assert_eq!(pick_board_id(boards, Some("b2")).unwrap(), "b2");
    }

    #[test]
    fn build_markers_skips_cards_without_labels_or_name() {
        let cards = serde_json::json!([
            {"name": "Собесы", "idLabels": ["l1"]},
            {"name": "", "idLabels": ["l2"]},
            {"name": "Без лейбла", "idLabels": []},
        ]);
        let markers = build_markers(cards.as_array().unwrap());
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].name, "Собесы");
        assert_eq!(markers[0].label_id, "l1");
    }

    #[test]
    fn pick_marker_exact_match() {
        let markers = vec![
            Marker { name: "HH".to_string(), label_id: "red".to_string() },
            Marker { name: "Личное".to_string(), label_id: "green".to_string() },
        ];
        assert_eq!(pick_marker("HH", &markers).unwrap().label_id, "red");
    }

    #[test]
    fn pick_marker_falls_back_to_first_when_no_match() {
        let markers = vec![
            Marker { name: "HH".to_string(), label_id: "red".to_string() },
            Marker { name: "Личное".to_string(), label_id: "green".to_string() },
        ];
        assert_eq!(pick_marker("что-то совсем другое", &markers).unwrap().label_id, "red");
    }

    #[test]
    #[ignore]
    fn live_trello_roundtrip() {
        let env_dir = dirs::home_dir().unwrap().join("projects").join("work-autopilot");
        let name = format!("тест daily-routine-widget {}", crate::tasks::now_unix());
        let (card_id, _) =
            create_and_label(&env_dir, &name, crate::deepseek::Provider::DeepSeek).expect("create_and_label");

        let (key, token) = creds(&env_dir).expect("creds");
        let card = trello_get(&key, &token, &format!("/1/cards/{card_id}"), &[("fields", "idList,idLabels")])
            .expect("fetch created card");
        let ctx = context(&env_dir).expect("context");
        assert_eq!(card.get("idList").and_then(Value::as_str), Some(ctx.list_id(Status::Today)));
        let labels = card.get("idLabels").and_then(Value::as_array).cloned().unwrap_or_default();
        assert_eq!(labels.len(), 1, "карточка должна получить ровно одну метку");
        let label_id = labels[0].as_str().unwrap();
        assert!(
            ctx.markers.iter().any(|m| m.label_id == label_id),
            "проставленная метка должна быть одной из легенды"
        );

        move_card(&env_dir, &card_id, Status::InProgress).expect("move_card");
        let cards = fetch_tracked_cards(&env_dir).expect("fetch_tracked_cards");
        assert!(cards.iter().any(|c| c.id == card_id && c.status == Status::InProgress));

        move_card(&env_dir, &card_id, Status::Done).expect("move_card to done");
        let cards = fetch_tracked_cards(&env_dir).expect("fetch_tracked_cards after done");
        assert!(cards.iter().any(|c| c.id == card_id && c.status == Status::Done));

        let _ = trello_put(&key, &token, &format!("/1/cards/{card_id}"), &[("closed", "true")]);
    }

    #[test]
    #[ignore]
    fn live_trello_pull_picks_up_external_card() {
        let env_dir = dirs::home_dir().unwrap().join("projects").join("work-autopilot");
        let (key, token) = creds(&env_dir).expect("creds");
        let ctx = context(&env_dir).expect("context");
        let name = format!("тест pull daily-routine-widget {}", crate::tasks::now_unix());
        let resp = trello_post(&key, &token, "/1/cards", &[("idList", ctx.list_id(Status::Today)), ("name", &name)])
            .expect("create external card");
        let card_id = resp.get("id").and_then(Value::as_str).unwrap().to_string();

        let cards = fetch_tracked_cards(&env_dir).expect("fetch_tracked_cards");
        let mut store = crate::tasks::Store::default();
        assert!(reconcile(&mut store, "2026-08-29", &cards));
        let today = store.days.get("2026-08-29").unwrap();
        assert!(today.iter().any(|t| t.trello_card_id.as_deref() == Some(card_id.as_str()) && t.status == Status::Today));

        trello_put(&key, &token, &format!("/1/cards/{card_id}"), &[("idList", ctx.list_id(Status::Done))])
            .expect("move external card to done");
        std::thread::sleep(std::time::Duration::from_secs(2));
        let cards = fetch_tracked_cards(&env_dir).expect("fetch_tracked_cards after external move");
        assert!(reconcile(&mut store, "2026-08-29", &cards));
        let today = store.days.get("2026-08-29").unwrap();
        assert!(today.iter().any(|t| t.trello_card_id.as_deref() == Some(card_id.as_str()) && t.status == Status::Done));

        let _ = trello_put(&key, &token, &format!("/1/cards/{card_id}"), &[("closed", "true")]);
    }

    #[test]
    #[ignore]
    fn live_trello_archive_closes_card() {
        let env_dir = dirs::home_dir().unwrap().join("projects").join("work-autopilot");
        let name = format!("тест archive daily-routine-widget {}", crate::tasks::now_unix());
        let card_id = create_card(&env_dir, Status::Today, &name).expect("create_card");

        archive_card(&env_dir, &card_id).expect("archive_card");

        let (key, token) = creds(&env_dir).expect("creds");
        let card = trello_get(&key, &token, &format!("/1/cards/{card_id}"), &[("fields", "closed")])
            .expect("fetch archived card");
        assert_eq!(card.get("closed").and_then(Value::as_bool), Some(true));

        let cards = fetch_tracked_cards(&env_dir).expect("fetch_tracked_cards");
        assert!(!cards.iter().any(|c| c.id == card_id), "архивная карточка не должна попадать в трекинг");
    }
}
