
use std::process::{Command, Stdio};
use std::time::Duration;

const RESOURCE_CLASS: &str = "daily-routine-widget";

fn for_our_window(inner: &str) -> String {
    format!(
        "var l = workspace.windowList ? workspace.windowList() : workspace.clientList();\n\
         for (var i = 0; i < l.length; i++) {{ var w = l[i];\n\
         if (w && w.resourceClass && String(w.resourceClass) === \"{RESOURCE_CLASS}\") {{ {inner} }} }}\n"
    )
}

pub fn set_keep_above(on: bool) -> bool {
    run_kwin_script(&for_our_window(&format!("w.keepAbove = {on};")), "keepabove")
}

pub fn set_position(x: i32, y: i32) -> bool {
    let body = for_our_window(&format!(
        "var g = w.frameGeometry; w.frameGeometry = {{ x: {x}, y: {y}, width: g.width, height: g.height }}; \
         var g2 = w.frameGeometry; \
         print(\"HW-GEOM x=\" + Math.round(g2.x) + \" y=\" + Math.round(g2.y));"
    ));
    run_kwin_script(&body, "move")
}

#[allow(dead_code)]
pub fn move_by(dx: i32, dy: i32) -> bool {
    let body = for_our_window(&format!(
        "var g = w.frameGeometry; w.frameGeometry = {{ x: g.x + {dx}, y: g.y + {dy}, width: g.width, height: g.height }}; \
         var g2 = w.frameGeometry; \
         print(\"HW-GEOM x=\" + Math.round(g2.x) + \" y=\" + Math.round(g2.y));"
    ));
    run_kwin_script(&body, "moveby")
}

pub fn parse_geom_line(line: &str) -> Option<GeomEvent> {
    let i = line.find("HW-GEOM ")?;
    let rest = &line[i..];
    Some(GeomEvent::Main(parse_field(rest, "x=")?, parse_field(rest, "y=")?))
}

#[derive(Debug, PartialEq)]
pub enum GeomEvent {
    Main(i32, i32),
}

pub fn follow_geometry(mut on_event: impl FnMut(GeomEvent) + Send + 'static) {
    std::thread::spawn(move || loop {
        let child = Command::new("journalctl")
            .args(["--user", "-f", "-n", "80", "-o", "cat"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            std::thread::sleep(Duration::from_secs(10));
            continue;
        };
        if let Some(out) = child.stdout.take() {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(out);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if let Some(ev) = parse_geom_line(&line) {
                    on_event(ev);
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn parse_field(line: &str, key: &str) -> Option<i32> {
    let rest = &line[line.find(key)? + key.len()..];
    let tok: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    tok.parse().ok()
}

fn run_kwin_script(body: &str, tag: &str) -> bool {
    let path = std::env::temp_dir().join(format!("daily-routine-widget-{tag}.js"));
    if std::fs::write(&path, body).is_err() {
        return false;
    }
    let p = path.to_string_lossy();

    let id = match qdbus(&[
        "org.kde.KWin",
        "/Scripting",
        "org.kde.kwin.Scripting.loadScript",
        &p,
    ]) {
        Some(out) => out.trim().to_string(),
        None => return false,
    };
    if id.parse::<i32>().is_err() {
        return false;
    }

    let obj = format!("/Scripting/Script{id}");
    let ran = qdbus(&["org.kde.KWin", &obj, "org.kde.kwin.Script.run"]).is_some();

    let _ = qdbus(&[
        "org.kde.KWin",
        "/Scripting",
        "org.kde.kwin.Scripting.unloadScript",
        &p,
    ]);
    ran
}

fn qdbus(args: &[&str]) -> Option<String> {
    let out = Command::new("qdbus6").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{parse_field, parse_geom_line, GeomEvent};

    #[test]
    fn geom_line_main_window() {
        assert_eq!(
            parse_geom_line("js: HW-GEOM x=1512 y=139"),
            Some(GeomEvent::Main(1512, 139))
        );
    }

    #[test]
    fn geom_line_other_is_none() {
        assert_eq!(parse_geom_line("обычная строка журнала"), None);
    }

    #[test]
    fn reads_positive_int_after_key() {
        let line = "HW-GEOM x=1918 y=741";
        assert_eq!(parse_field(line, "x="), Some(1918));
        assert_eq!(parse_field(line, "y="), Some(741));
    }

    #[test]
    fn reads_negative_int() {
        assert_eq!(parse_field("x=-5 y=10", "x="), Some(-5));
    }

    #[test]
    fn missing_key_is_none() {
        assert_eq!(parse_field("нет координат", "x="), None);
    }

    #[test]
    fn non_numeric_value_is_none() {
        assert_eq!(parse_field("x=abc", "x="), None);
    }
}
