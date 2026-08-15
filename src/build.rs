use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone)]
pub enum BuildStatus {
    Idle,
    Running,
    Ok(f32),
    Failed(String),
}

pub fn cargo_bin() -> String {
    match dirs::home_dir().map(|h| h.join(".cargo").join("bin").join("cargo")) {
        Some(p) if p.exists() => p.display().to_string(),
        _ => "cargo".to_string(),
    }
}

pub fn manifest_of(exe: &Path) -> Option<PathBuf> {
    exe.parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(|d| d.join("Cargo.toml"))
        .filter(|m| m.exists())
}

pub fn manifest() -> Option<PathBuf> {
    let mut exe = std::env::current_exe().ok()?;
    if let Some(clean) = exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        exe = PathBuf::from(clean);
    }
    manifest_of(&exe)
}

pub fn first_error(log: &str) -> String {
    log.lines()
        .find(|l| l.trim_start().starts_with("error"))
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| {
            log.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("сборка упала")
                .trim()
                .to_string()
        })
}

pub fn log_path() -> Option<PathBuf> {
    manifest().map(|m| m.with_file_name("target").join("build.log"))
}

pub fn start(status: Arc<Mutex<BuildStatus>>, ctx: egui::Context) {
    {
        let mut g = status.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(&*g, BuildStatus::Running) {
            return;
        }
        *g = BuildStatus::Running;
    }
    ctx.request_repaint();
    std::thread::spawn(move || {
        let started = Instant::now();
        let result = match manifest() {
            Some(m) => std::process::Command::new(cargo_bin())
                .args(["build", "--release", "--manifest-path"])
                .arg(&m)
                .output()
                .map_err(|e| e.to_string())
                .map(|out| {
                    let mut log = String::from_utf8_lossy(&out.stdout).into_owned();
                    log.push_str(&String::from_utf8_lossy(&out.stderr));
                    let _ = std::fs::write(m.with_file_name("target").join("build.log"), &log);
                    (out.status.success(), log)
                }),
            None => Err("нет Cargo.toml рядом с бинарём".to_string()),
        };
        let next = match result {
            Ok((true, _)) => BuildStatus::Ok(started.elapsed().as_secs_f32()),
            Ok((false, log)) => BuildStatus::Failed(first_error(&log)),
            Err(e) => BuildStatus::Failed(e),
        };
        *status.lock().unwrap_or_else(|e| e.into_inner()) = next;
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_is_two_levels_above_release_dir() {
        let tmp = std::env::temp_dir().join(format!("drw-build-{}", std::process::id()));
        let rel = tmp.join("target").join("release");
        std::fs::create_dir_all(&rel).unwrap();
        std::fs::write(tmp.join("Cargo.toml"), b"[package]").unwrap();

        assert_eq!(
            manifest_of(&rel.join("daily-routine-widget")),
            Some(tmp.join("Cargo.toml"))
        );
        assert_eq!(manifest_of(Path::new("/usr/bin/daily-routine-widget")), None);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn error_line_is_picked_over_noise() {
        let log = "   Compiling daily-routine-widget\nwarning: unused\nerror[E0308]: mismatched types\n  --> src/main.rs:12\n";
        assert_eq!(first_error(log), "error[E0308]: mismatched types");
    }

    #[test]
    fn without_error_line_last_line_is_used() {
        assert_eq!(first_error("бяда\nlinker failed\n\n"), "linker failed");
        assert_eq!(first_error(""), "сборка упала");
    }
}
