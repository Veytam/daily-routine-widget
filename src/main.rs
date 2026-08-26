
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod build;
mod chat;
mod config;
mod deepseek;
mod instance;
mod menubar;
mod state;
mod tasks;
mod theme;
mod winctl;

use config::Config;

const SEED_DATE: &str = "2026-08-15";
const SEED_TASKS: &[&str] = &[
    "Разобраться с моделью в осциллограмме, попробовать меньшую",
    "Сделать резюме для LLM",
    "Сделать раздел в виджете с делами на сегодня",
    "Запустить бота на hh",
    "Подумать над ботом, который бы анализировал чат в ТГ с расписанием и выдавал полное расписание, плюс что нужно подготовить (для Уника)",
    "Въебать удлинитель к столу",
];

const GRIP: f32 = 16.0;
const PRESENT_SIZE: f32 = 30.0;
const MARGIN: f32 = 12.0;
const CONTENT_MAX_W: f32 = 340.0;
const CHAT_W: f32 = 360.0;
const CHAT_H: f32 = 420.0;

struct Shared {
    user_visible: AtomicBool,
    pos: std::sync::Mutex<Option<(i32, i32)>>,
    shutdown: AtomicBool,
}

struct App {
    cfg: Config,
    shared: Arc<Shared>,
    tasks: tasks::Store,
    last_mtime: Option<std::time::SystemTime>,
    last_carry_day: String,
    today: Arc<std::sync::Mutex<String>>,
    today_label: Arc<std::sync::Mutex<String>>,
    chat: chat::History,
    chat_input: String,
    chat_open: bool,
    task_input: String,
    deepseek: Option<deepseek::Job>,
    deepseek_since: Option<Instant>,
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
    menubar: Option<menubar::Menubar>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, cfg: Config, shared: Arc<Shared>, st: state::State) -> Self {
        let mut tasks = tasks::load(&cfg.json_path);
        tasks.seed_if_empty(SEED_DATE, SEED_TASKS);
        tasks::save(&cfg.json_path, &tasks);
        let last_mtime = std::fs::metadata(&cfg.json_path).and_then(|m| m.modified()).ok();

        let chat = chat::load();

        let today = Arc::new(std::sync::Mutex::new(tasks::today_key()));
        let today_label = Arc::new(std::sync::Mutex::new(tasks::today_label()));
        {
            let today = today.clone();
            let today_label = today_label.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(30));
                let key = tasks::today_key();
                let label = tasks::today_label();
                let changed = today.lock().map(|mut g| {
                    let changed = *g != key;
                    *g = key;
                    changed
                }).unwrap_or(false);
                if let Ok(mut g) = today_label.lock() {
                    *g = label;
                }
                if changed {
                    ctx.request_repaint();
                }
            });
        }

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
            tasks,
            last_mtime,
            last_carry_day: String::new(),
            today,
            today_label,
            chat,
            chat_input: String::new(),
            chat_open: st.chat_open,
            task_input: String::new(),
            deepseek: None,
            deepseek_since: None,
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
            menubar: menubar::Menubar::spawn(),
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
            chat_open: self.chat_open,
        }
    }

    fn maybe_reload(&mut self) {
        if let Ok(meta) = std::fs::metadata(&self.cfg.json_path) {
            if let Ok(mtime) = meta.modified() {
                if self.last_mtime != Some(mtime) {
                    self.tasks = tasks::load(&self.cfg.json_path);
                    self.last_mtime = Some(mtime);
                }
            }
        }
    }

    fn maybe_carry_over(&mut self) {
        let today = self.today.lock().ok().map(|g| g.clone()).unwrap_or_default();
        if today.is_empty() || today == self.last_carry_day {
            return;
        }
        self.last_carry_day = today.clone();
        if self.tasks.carry_over_unfinished(&today) {
            self.save_tasks();
        }
    }

    fn save_tasks(&mut self) {
        tasks::save(&self.cfg.json_path, &self.tasks);
        self.last_mtime = std::fs::metadata(&self.cfg.json_path).and_then(|m| m.modified()).ok();
    }

    fn draw_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let p = self.palette;
        let title = self.today_label.lock().ok().map(|g| g.clone());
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
                if ui
                    .selectable_label(self.chat_open, "💬")
                    .on_hover_text("Чат-планировщик: открыть/закрыть отдельным окном")
                    .clicked()
                {
                    self.chat_open = !self.chat_open;
                }
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for p in [deepseek::Provider::DeepSeek, deepseek::Provider::OpenAi] {
                        let model = deepseek::model_for(&self.cfg.llm_env_dir, p);
                        if ui
                            .selectable_label(self.llm_provider == p, p.label())
                            .on_hover_text(format!("LLM: {p} ({model})"))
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

    fn draw_tasks(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        let today = self.today.lock().ok().map(|g| g.clone()).unwrap_or_default();
        let mut changed = false;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height())
            .id_salt("tasks-scroll")
            .show(ui, |ui| {
                let Some(list) = self.tasks.days.get_mut(&today) else {
                    ui.label(
                        egui::RichText::new("На сегодня пока пусто — добавь дело ниже")
                            .size(12.0)
                            .color(p.dim),
                    );
                    return;
                };
                if list.is_empty() {
                    ui.label(
                        egui::RichText::new("На сегодня пока пусто — добавь дело ниже")
                            .size(12.0)
                            .color(p.dim),
                    );
                }
                for task in list.iter_mut() {
                    let was_done = task.done;
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut task.done, "").changed() {
                            changed = true;
                        }
                        let mut text = egui::RichText::new(&task.text);
                        text = if was_done {
                            text.strikethrough().color(p.dim)
                        } else {
                            text.color(p.text)
                        };
                        ui.add(egui::Label::new(text).wrap());
                    });
                }
            });
        if changed {
            self.save_tasks();
        }
    }

    fn draw_task_input(&mut self, ui: &mut egui::Ui) {
        let today = self.today.lock().ok().map(|g| g.clone()).unwrap_or_default();
        let mut submitted = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let clicked = ui.button("➕").clicked();
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.task_input)
                    .hint_text("новое дело на сегодня…")
                    .desired_width(ui.available_width()),
            );
            let enter_sent = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            submitted = (clicked || enter_sent) && !self.task_input.trim().is_empty();
        });
        if submitted {
            let text = std::mem::take(&mut self.task_input);
            if self.tasks.merge(&today, &text) {
                self.save_tasks();
            }
        }
    }

    fn draw_chat(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let p = self.palette;
        let scroll_h = (ui.available_height() - 56.0).max(60.0);
        egui::ScrollArea::vertical()
            .max_height(scroll_h)
            .id_salt("chat-scroll")
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for m in &self.chat.messages {
                    let (prefix, color) = if m.mine {
                        ("вы", p.text)
                    } else {
                        ("план", p.accent)
                    };
                    ui.add(egui::Label::new(
                        egui::RichText::new(format!("{prefix}: {}", m.text))
                            .size(12.0)
                            .color(color),
                    ).wrap());
                }
            });

        let has_key = deepseek::key_present(&self.cfg.llm_env_dir, self.llm_provider);
        let busy = self.deepseek.is_some();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let clicked = ui
                .add_enabled(has_key && !busy, egui::Button::new("➤"))
                .clicked();
            let resp = ui.add_enabled(
                has_key && !busy,
                egui::TextEdit::singleline(&mut self.chat_input)
                    .hint_text("удалить дело, добавить на завтра…")
                    .desired_width(ui.available_width()),
            );
            let enter_sent = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (enter_sent || clicked) && has_key && !busy && !self.chat_input.trim().is_empty() {
                self.send_chat(ctx);
            }
        });
        if !has_key {
            ui.label(
                egui::RichText::new(format!("нет ключа в .env: {}", self.cfg.llm_env_dir.display()))
                    .size(10.0)
                    .color(p.err),
            );
        } else if busy {
            ui.label(egui::RichText::new("думаю…").size(10.0).color(p.dim));
        }
    }

    fn send_chat(&mut self, ctx: &egui::Context) {
        let text = std::mem::take(&mut self.chat_input);
        self.chat.push(true, text.clone());
        chat::save(&self.chat);
        let today = self.today.lock().ok().map(|g| g.clone()).unwrap_or_default();
        let today_label = self.today_label.lock().ok().map(|g| g.clone()).unwrap_or_default();
        let system = chat::system_prompt(&today, &today_label, &self.tasks);
        let history = vec![(true, text)];
        self.deepseek = Some(deepseek::ask(
            ctx.clone(),
            self.cfg.llm_env_dir.clone(),
            self.llm_provider,
            system,
            history,
            false,
        ));
        self.deepseek_since = Some(Instant::now());
    }

    fn poll_deepseek(&mut self) {
        let Some(job) = &self.deepseek else {
            return;
        };
        if let Some(started) = self.deepseek_since {
            if started.elapsed() >= deepseek::GIVE_UP {
                job.kill();
                self.deepseek = None;
                self.deepseek_since = None;
                self.chat.push(false, "ошибка: не дождался ответа, прервал запрос".to_string());
                chat::save(&self.chat);
                return;
            }
        }
        let Some(result) = job.take() else {
            return;
        };
        self.deepseek = None;
        self.deepseek_since = None;
        let reply = match result {
            Ok(r) => r,
            Err(e) => {
                self.chat.push(false, format!("ошибка: {e}"));
                chat::save(&self.chat);
                return;
            }
        };
        match chat::parse_tasks(&reply) {
            Ok(parsed) => {
                let mut added = Vec::new();
                let mut removed = Vec::new();
                for t in parsed {
                    match t.action.as_str() {
                        "delete" => {
                            if self.tasks.remove(&t.date, &t.text) {
                                removed.push((t.date, t.text));
                            }
                        }
                        "delete_all" => {
                            let cleared = if t.date == "all" {
                                self.tasks.clear_all()
                            } else {
                                self.tasks.clear_day(&t.date)
                            };
                            removed.extend(cleared);
                        }
                        _ => {
                            if self.tasks.merge(&t.date, &t.text) {
                                added.push((t.date, t.text));
                            }
                        }
                    }
                }
                self.save_tasks();
                self.chat.push(false, chat::confirmation(&added, &removed));
            }
            Err(e) => {
                self.chat.push(false, e);
            }
        }
        chat::save(&self.chat);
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

        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }

        self.palette = self.theme.palette(self.cfg.bg_alpha);
        ctx.set_visuals(self.theme.egui_visuals());

        self.maybe_reload();
        self.maybe_carry_over();
        self.poll_deepseek();

        if self.menubar.as_ref().is_some_and(|m| m.poll_click()) {
            let prev = self.shared.user_visible.load(Ordering::Relaxed);
            self.shared.user_visible.store(!prev, Ordering::Relaxed);
        }

        let want_visible = self.shared.user_visible.load(Ordering::Relaxed);
        if want_visible != self.currently_visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(want_visible));
            self.currently_visible = want_visible;
            if want_visible {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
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
                ui.set_max_width(CONTENT_MAX_W);

                self.draw_header(ui, ctx);

                egui::TopBottomPanel::bottom("task-input-panel")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        self.draw_task_input(ui);
                    });

                self.draw_tasks(ui);

                draw_resize_grip(p, ui, ctx, grip_rect);

                ui.min_rect().size()
            });

            let content = inner.inner + egui::vec2(2.0 * MARGIN, 2.0 * MARGIN);
            let cur = ctx.screen_rect().size();
            let target = egui::vec2(content.x.max(cur.x), content.y.max(cur.y));
            if (target.x - cur.x).abs() > 0.5 || (target.y - cur.y).abs() > 0.5 {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
            }

            if self.chat_open {
                let mut want_close = false;
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of("chat-window"),
                    egui::ViewportBuilder::default()
                        .with_title("Чат — план на день")
                        .with_inner_size([CHAT_W, CHAT_H])
                        .with_resizable(false)
                        .with_always_on_top(),
                    |ctx, _class| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            self.draw_chat(ui, ctx);
                        });
                        if ctx.input(|i| i.viewport().close_requested()) {
                            want_close = true;
                        }
                    },
                );
                if want_close {
                    self.chat_open = false;
                }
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

    let mut native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        native_options.event_loop_builder = Some(Box::new(|builder| {
            builder.with_default_menu(false);
        }));
    }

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
