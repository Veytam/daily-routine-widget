
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod build;
mod config;
mod data;
mod deepseek;
mod instance;
mod state;
mod theme;
mod winctl;

use config::Config;
use data::Metrics;

const GRIP: f32 = 16.0;
const PRESENT_SIZE: f32 = 30.0;
const MARGIN: f32 = 12.0;

struct Shared {
    user_visible: AtomicBool,
    pos: std::sync::Mutex<Option<(i32, i32)>>,
    shutdown: AtomicBool,
}

struct App {
    cfg: Config,
    shared: Arc<Shared>,
    metrics: Metrics,
    last_mtime: Option<std::time::SystemTime>,
    currently_visible: bool,
    pinned: bool,
    theme: theme::Theme,
    palette: theme::Palette,
    build: Arc<std::sync::Mutex<build::BuildStatus>>,
    last_saved: state::State,
    prev_state: state::State,
    stable_since: Instant,
    llm_provider: deepseek::Provider,
    present_mode: bool,
    present_size_before: Option<egui::Vec2>,
    present_resize_logs: u8,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, cfg: Config, shared: Arc<Shared>, st: state::State) -> Self {
        let (metrics, last_mtime) = data::load(&cfg.json_path);

        {
            let shared = shared.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                let mut signals =
                    signal_hook::iterator::Signals::new([signal_hook::consts::SIGUSR1])
                        .expect("cannot register signal handler");
                for _sig in signals.forever() {
                    let prev = shared.user_visible.load(Ordering::Relaxed);
                    shared.user_visible.store(!prev, Ordering::Relaxed);
                    ctx.request_repaint();
                }
            });
        }

        {
            let shared = shared.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                let mut signals = signal_hook::iterator::Signals::new([
                    signal_hook::consts::SIGTERM,
                    signal_hook::consts::SIGINT,
                ])
                .expect("cannot register SIGTERM/SIGINT handler");
                if signals.forever().next().is_some() {
                    shared.shutdown.store(true, Ordering::Relaxed);
                    ctx.request_repaint();
                }
            });
        }

        {
            let want_pin = st.pinned;
            let pos = st.x.zip(st.y).map(|(x, y)| (x as i32, y as i32));
            if want_pin || pos.is_some() {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(800));
                    for _ in 0..2 {
                        if want_pin {
                            winctl::set_keep_above(true);
                        }
                        if let Some((x, y)) = pos {
                            winctl::set_position(x, y);
                        }
                        std::thread::sleep(Duration::from_millis(600));
                    }
                });
            }
        }

        {
            let shared = shared.clone();
            winctl::follow_geometry(move |ev| match ev {
                winctl::GeomEvent::Main(x, y) => {
                    if let Ok(mut g) = shared.pos.lock() {
                        *g = Some((x, y));
                    }
                }
            });
        }

        let theme = st
            .theme
            .as_deref()
            .map(theme::Theme::from_label)
            .unwrap_or(theme::Theme::Dark);
        let palette = theme.palette(cfg.bg_alpha);

        let llm_provider = st
            .llm_provider
            .as_deref()
            .map(deepseek::Provider::from_str)
            .unwrap_or(deepseek::Provider::DeepSeek);

        Self {
            cfg,
            shared,
            metrics,
            last_mtime,
            currently_visible: true,
            pinned: st.pinned,
            theme,
            palette,
            build: Arc::new(std::sync::Mutex::new(build::BuildStatus::Idle)),
            last_saved: st.clone(),
            prev_state: st,
            stable_since: Instant::now(),
            llm_provider,
            present_mode: false,
            present_size_before: None,
            present_resize_logs: 0,
        }
    }

    fn current_state(&self, ctx: &egui::Context) -> state::State {
        let size = ctx.screen_rect().size();
        let (x, y) = match self.shared.pos.lock().ok().and_then(|g| *g) {
            Some((px, py)) => (Some(px as f32), Some(py as f32)),
            None => (self.last_saved.x, self.last_saved.y),
        };
        state::State {
            x,
            y,
            width: Some(size.x),
            height: Some(size.y),
            pinned: self.pinned,
            llm_provider: Some(self.llm_provider.to_string()),
            theme: Some(self.theme.label().to_string()),
        }
    }

    fn maybe_reload(&mut self) {
        if let Ok(meta) = std::fs::metadata(&self.cfg.json_path) {
            if let Ok(mtime) = meta.modified() {
                if self.last_mtime != Some(mtime) {
                    let (metrics, mt) = data::load(&self.cfg.json_path);
                    self.metrics = metrics;
                    self.last_mtime = mt;
                }
            }
        }
    }

    fn draw_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let p = self.palette;
        let title = self.metrics.title.clone();
        let pinned = self.pinned;
        let mut toggle_pin = false;
        let mut toggle_theme = false;
        let mut do_restart = false;
        ui.horizontal(|ui| {
            if let Some(t) = &title {
                ui.label(
                    egui::RichText::new(t)
                        .size(15.0)
                        .strong()
                        .color(p.accent),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hint = if pinned {
                    "Закреплено поверх всех — открепить"
                } else {
                    "Закрепить поверх всех окон"
                };
                if ui.selectable_label(pinned, "📌").on_hover_text(hint).clicked() {
                    toggle_pin = true;
                }
                self.draw_present_button(ui);
                if ui
                    .button(self.theme.icon())
                    .on_hover_text(self.theme.hint())
                    .clicked()
                {
                    toggle_theme = true;
                }
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for p in [deepseek::Provider::DeepSeek, deepseek::Provider::OpenAi] {
                        if ui
                            .selectable_label(self.llm_provider == p, p.label())
                            .on_hover_text(format!("LLM: {p}"))
                            .clicked()
                        {
                            self.llm_provider = p;
                        }
                    }
                });
                self.draw_build_button(ui, ctx);
                if ui
                    .button("⟳")
                    .on_hover_text("Перезапустить виджет (собрать — соседняя 🔨)")
                    .clicked()
                {
                    do_restart = true;
                }
                ui.label(
                    egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(10.0)
                        .color(p.dim),
                )
                .on_hover_text(format!(
                    "daily-routine-widget v{}\ncommit {}\nсборка {}",
                    env!("CARGO_PKG_VERSION"),
                    env!("GIT_HASH"),
                    env!("BUILD_TIME"),
                ));
            });
        });
        if toggle_pin {
            self.pinned = !self.pinned;
            winctl::set_keep_above(self.pinned);
        }
        if toggle_theme {
            self.theme = self.theme.toggled();
        }
        if do_restart {
            restart_widget();
        }
        ui.add_space(2.0);
    }

    fn draw_present_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .selectable_label(false, "🎬")
            .on_hover_text("Режим презентации: свернуть виджет до одной кнопки")
            .clicked()
        {
            self.set_present_mode(true);
        }
    }

    fn draw_present_button_filling(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let button = egui::Button::new(egui::RichText::new("🎬").size(15.0))
            .frame(false)
            .fill(egui::Color32::TRANSPARENT);
        if ui.put(rect, button).clicked() {
            self.set_present_mode(false);
        }
    }

    fn set_present_mode(&mut self, on: bool) {
        self.present_mode = on;
        self.present_resize_logs = 6;
    }

    fn draw_build_button(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let p = self.palette;
        let status = self.build.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (color, hint) = match &status {
            build::BuildStatus::Idle => (
                p.text,
                "Пересобрать (--release) с текущих исходников".to_string(),
            ),
            build::BuildStatus::Running => (p.warn, "Собираю…".to_string()),
            build::BuildStatus::Ok(secs) => (
                p.ok,
                format!("Собрано за {secs:.1} с — жми ⟳, чтобы перезапуститься на новом бинаре"),
            ),
            build::BuildStatus::Failed(e) => {
                let log = build::log_path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                (p.err, format!("{e}\nлог: {log}"))
            }
        };
        let running = matches!(status, build::BuildStatus::Running);
        if ui
            .add_enabled(
                !running,
                egui::Button::new(egui::RichText::new("🔨").color(color)),
            )
            .on_hover_text(hint)
            .clicked()
        {
            build::start(self.build.clone(), ctx.clone());
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.shared.shutdown.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.palette = self.theme.palette(self.cfg.bg_alpha);
        ctx.set_visuals(self.theme.egui_visuals());

        self.maybe_reload();

        let want_visible = self.shared.user_visible.load(Ordering::Relaxed);
        if want_visible != self.currently_visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(want_visible));
            self.currently_visible = want_visible;
        }

        if want_visible {
            let p = self.palette;
            let bg = p.bg;
            let frame = egui::Frame::default()
                .fill(bg)
                .inner_margin(egui::Margin::same(MARGIN as i8))
                .corner_radius(10);

            if self.present_mode {
                if self.present_size_before.is_none() {
                    self.present_size_before = Some(ctx.screen_rect().size());
                }
                let present_frame = egui::Frame::default()
                    .fill(bg)
                    .inner_margin(egui::Margin::same(0))
                    .corner_radius(6);
                egui::CentralPanel::default().frame(present_frame).show(ctx, |ui| {
                    let panel = ui.max_rect();
                    let drag = ui.interact(
                        panel,
                        ui.id().with("drag-move-present"),
                        egui::Sense::click_and_drag(),
                    );
                    if drag.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    self.draw_present_button_filling(ui, panel);
                });

                let target = egui::vec2(PRESENT_SIZE, PRESENT_SIZE);
                let cur = ctx.screen_rect().size();
                if (target.x - cur.x).abs() > 0.5 || (target.y - cur.y).abs() > 0.5 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
                    if self.present_resize_logs > 0 {
                        self.present_resize_logs -= 1;
                        eprintln!("present: resize {cur:?} → {target:?}");
                    }
                }

                ctx.request_repaint_after(Duration::from_millis(500));
                return;
            }

            if let Some(size) = self.present_size_before.take() {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            }

            let inner = egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                let panel = ui.max_rect();
                let grip_rect =
                    egui::Rect::from_min_max(panel.max - egui::vec2(GRIP, GRIP), panel.max);

                let drag =
                    ui.interact(panel, ui.id().with("drag-move"), egui::Sense::click_and_drag());
                if drag.drag_started()
                    && !drag
                        .interact_pointer_pos()
                        .is_some_and(|p| grip_rect.contains(p))
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }

                ui.spacing_mut().item_spacing.y = 6.0;

                self.draw_header(ui, ctx);

                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(
                        egui::RichText::new("дела на сегодня — скоро здесь")
                            .size(12.0)
                            .color(p.dim),
                    );
                    ui.add_space(24.0);
                });

                draw_resize_grip(p, ui, ctx, grip_rect);

                ui.min_rect().size()
            });

            let content = inner.inner + egui::vec2(2.0 * MARGIN, 2.0 * MARGIN);
            let cur = ctx.screen_rect().size();
            let target = egui::vec2(content.x.max(cur.x), content.y.max(cur.y));
            if (target.x - cur.x).abs() > 0.5 || (target.y - cur.y).abs() > 0.5 {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
            }
        }

        let now = Instant::now();
        let cur = self.current_state(ctx);
        if cur != self.prev_state {
            self.prev_state = cur.clone();
            self.stable_since = now;
        }
        if cur != self.last_saved && now.duration_since(self.stable_since) > Duration::from_millis(700) {
            state::save(&cur);
            self.last_saved = cur;
        }

        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn draw_resize_grip(p: theme::Palette, ui: &mut egui::Ui, ctx: &egui::Context, grip: egui::Rect) {
    let resp = ui.interact(
        grip,
        ui.id().with("resize-grip"),
        egui::Sense::click_and_drag(),
    );
    if resp.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(
            egui::ResizeDirection::SouthEast,
        ));
    }
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
    }

    let color = if resp.hovered() {
        p.accent
    } else {
        p.muted
    };
    let painter = ui.painter_at(grip);
    for i in 1..=3 {
        let off = i as f32 * 4.0;
        painter.line_segment(
            [
                egui::pos2(grip.right() - off, grip.bottom()),
                egui::pos2(grip.right(), grip.bottom() - off),
            ],
            egui::Stroke::new(1.5_f32, color),
        );
    }
}

fn restart_script(pid: u32, exe: &std::path::Path) -> String {
    format!(
        "while kill -0 {pid} 2>/dev/null; do sleep 0.1; done; exec '{}'",
        exe.display(),
    )
}

fn restart_widget() {
    let Ok(mut exe) = std::env::current_exe() else {
        return;
    };
    if let Some(clean) = exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        exe = std::path::PathBuf::from(clean);
    }
    let script = restart_script(std::process::id(), &exe);
    let spawned = if cfg!(target_os = "macos") {
        std::process::Command::new("sh").arg("-c").arg(script).spawn()
    } else {
        std::process::Command::new("setsid")
            .arg("sh")
            .arg("-c")
            .arg(script)
            .spawn()
    };
    let _ = spawned;
    std::process::exit(0);
}

fn main() -> eframe::Result<()> {
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!(
            "daily-routine-widget v{} (commit {}, сборка {})",
            env!("CARGO_PKG_VERSION"),
            env!("GIT_HASH"),
            env!("BUILD_TIME"),
        );
        std::process::exit(0);
    }

    instance::acquire_or_replace();

    let cfg = Config::load();
    let st = state::load();

    let shared = Arc::new(Shared {
        user_visible: AtomicBool::new(true),
        shutdown: AtomicBool::new(false),
        pos: std::sync::Mutex::new(st.x.zip(st.y).map(|(x, y)| (x as i32, y as i32))),
    });

    let base_w = st.width.unwrap_or(cfg.width);
    let size = [base_w, st.height.unwrap_or(cfg.height)];
    let pos = [st.x.unwrap_or(cfg.x), st.y.unwrap_or(cfg.y)];

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("daily-routine-widget")
        .with_inner_size(size)
        .with_position(pos)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_resizable(true);

    if cfg.click_through {
        viewport = viewport.with_mouse_passthrough(true);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let cfg_for_app = cfg.clone();
    eframe::run_native(
        "daily-routine-widget",
        native_options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, cfg_for_app, shared, st)))),
    )
}

#[cfg(test)]
mod restart_tests {
    use super::restart_script;
    use std::path::Path;

    #[test]
    fn restart_waits_for_death_then_execs_same_binary() {
        let s = restart_script(42, Path::new("/home/u/proj/target/release/daily-routine-widget"));
        assert!(s.contains("kill -0 42"), "{s}");
        assert!(
            s.trim_end().ends_with("exec '/home/u/proj/target/release/daily-routine-widget'"),
            "{s}"
        );
    }

    #[test]
    fn restart_never_builds() {
        let s = restart_script(7, Path::new("/opt/daily-routine-widget"));
        assert!(!s.contains("cargo"), "{s}");
        assert!(!s.contains("build"), "{s}");
    }
}
