
use std::path::PathBuf;

#[derive(Clone)]
pub struct Config {
    pub json_path: PathBuf,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub bg_alpha: u8,
    pub click_through: bool,
    pub llm_env_dir: PathBuf,
    pub trello_env_dir: PathBuf,
    pub trello_poll_secs: u64,
}

impl Default for Config {
    fn default() -> Self {
        let json_path = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("daily-routine-widget")
            .join("tasks.json");
        let llm_env_dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("projects")
            .join("work-autopilot");
        Self {
            json_path,
            x: 40.0,
            y: 60.0,
            width: 460.0,
            height: 320.0,
            bg_alpha: 220,
            click_through: false,
            trello_env_dir: llm_env_dir.clone(),
            llm_env_dir,
            trello_poll_secs: 60,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut c = Config::default();
        if let Ok(v) = std::env::var("ROUTINE_JSON") {
            c.json_path = PathBuf::from(v);
        }
        if let Some(v) = env_f32("ROUTINE_X") {
            c.x = v;
        }
        if let Some(v) = env_f32("ROUTINE_Y") {
            c.y = v;
        }
        if let Some(v) = env_f32("ROUTINE_W") {
            c.width = v;
        }
        if let Some(v) = env_f32("ROUTINE_H") {
            c.height = v;
        }
        if let Some(v) = env_f32("ROUTINE_BG_ALPHA") {
            c.bg_alpha = v.clamp(0.0, 255.0) as u8;
        }
        if let Some(v) = env_bool("ROUTINE_CLICK_THROUGH") {
            c.click_through = v;
        }
        if let Ok(v) = std::env::var("ROUTINE_LLM_ENV_DIR") {
            c.llm_env_dir = PathBuf::from(v);
            c.trello_env_dir = c.llm_env_dir.clone();
        }
        if let Ok(v) = std::env::var("ROUTINE_TRELLO_ENV_DIR") {
            c.trello_env_dir = PathBuf::from(v);
        }
        if let Some(v) = env_u64("ROUTINE_TRELLO_POLL_SECS") {
            c.trello_poll_secs = v;
        }
        c
    }
}

fn env_f32(k: &str) -> Option<f32> {
    std::env::var(k).ok()?.trim().parse().ok()
}

fn env_u64(k: &str) -> Option<u64> {
    std::env::var(k).ok()?.trim().parse().ok()
}

fn env_bool(k: &str) -> Option<bool> {
    let v = std::env::var(k).ok()?;
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}
