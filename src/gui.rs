use crate::api::{
    fetch_and_save_apps, load_apps_from_file, load_or_fetch_apps, resolve_default_cache_path,
    search_indexed_apps, DatabaseMeta, IndexedApp,
};
use crate::models::NormalizedExecutable;
use crate::rpc::is_discord_ipc_available;
use crate::runner::{start_quest_runner, QuestRunnerHandle, QuestState, RunnerConfig};
use chrono::Local;
use eframe::egui::{
    self, Align, Color32, FontFamily, FontId, Frame, Layout, Margin, RichText, Rounding,
    ScrollArea, Sense, Stroke, TextEdit, Vec2, ViewportCommand,
};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

// Modern clean dark palette
const BG_BASE: Color32 = Color32::from_rgb(15, 17, 22);
const BG_PANEL: Color32 = Color32::from_rgb(23, 26, 33);
const BG_CARD: Color32 = Color32::from_rgb(28, 32, 41);
const BG_INPUT: Color32 = Color32::from_rgb(19, 22, 29);
const BG_HOVER: Color32 = Color32::from_rgb(36, 41, 54);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(43, 48, 62);

const ACCENT_BLURPLE: Color32 = Color32::from_rgb(88, 101, 242);
const ACCENT_BLURPLE_DIM: Color32 = Color32::from_rgb(45, 52, 115);
const ACCENT_GREEN: Color32 = Color32::from_rgb(35, 165, 90);
const ACCENT_RED: Color32 = Color32::from_rgb(237, 66, 69);
const ACCENT_AMBER: Color32 = Color32::from_rgb(240, 178, 50);

const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 244, 248);
const TEXT_MUTED: Color32 = Color32::from_rgb(142, 149, 165);
const TEXT_DIM: Color32 = Color32::from_rgb(102, 109, 125);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DurationPreset {
    Min15,
    Min30,
    Min5,
    Sec15,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    ActivityLog,
    DetectionGuide,
}

enum DbWorkerMsg {
    Loaded {
        apps: Vec<IndexedApp>,
        meta: DatabaseMeta,
        previous_count: Option<usize>,
    },
    Error(String),
}

pub struct FQuestsApp {
    apps: Vec<IndexedApp>,
    db_meta: Option<DatabaseMeta>,
    db_loading: bool,
    db_rx: Receiver<DbWorkerMsg>,
    db_tx: Sender<DbWorkerMsg>,

    search_query: String,
    windows_only_filter: bool,
    filtered_indices: Vec<usize>,

    selected_app_idx: Option<usize>,
    selected_exec_idx: usize,

    duration_preset: DurationPreset,
    custom_minutes_str: String,
    heartbeat_buffer: bool,
    background_no_activate: bool,
    minimize_gui_on_start: bool,
    enable_rpc_bridge: bool,

    runner: Option<QuestRunnerHandle>,
    last_observed_state: Option<QuestState>,

    discord_ipc_online: bool,
    last_ipc_check: Instant,

    bottom_tab: BottomTab,
    logs: Vec<String>,
}

impl FQuestsApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_refresh: bool) -> Self {
        configure_visuals(&cc.egui_ctx);

        let (db_tx, db_rx) = mpsc::channel();

        let mut app = Self {
            apps: Vec::new(),
            db_meta: None,
            db_loading: true,
            db_rx,
            db_tx,

            search_query: String::new(),
            windows_only_filter: true,
            filtered_indices: Vec::new(),

            selected_app_idx: None,
            selected_exec_idx: 0,

            duration_preset: DurationPreset::Min15,
            custom_minutes_str: "15".to_string(),
            heartbeat_buffer: true,
            background_no_activate: true,
            minimize_gui_on_start: false,
            enable_rpc_bridge: false,

            runner: None,
            last_observed_state: None,

            discord_ipc_online: is_discord_ipc_available(),
            last_ipc_check: Instant::now(),

            bottom_tab: BottomTab::ActivityLog,
            logs: Vec::new(),
        };

        app.push_log(if initial_refresh {
            "Fetching latest Discord detectable applications catalog..."
        } else {
            "Loading Discord detectable applications catalog..."
        });
        app.spawn_initial_load(initial_refresh);
        app
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        let ts = Local::now().format("%H:%M:%S");
        self.logs.push(format!("[{}] {}", ts, msg.into()));
    }

    fn spawn_initial_load(&self, force_refresh: bool) {
        let tx = self.db_tx.clone();
        thread::spawn(move || match load_or_fetch_apps(None, force_refresh) {
            Ok((apps, meta)) => {
                let _ = tx.send(DbWorkerMsg::Loaded {
                    apps,
                    meta,
                    previous_count: None,
                });
            }
            Err(e) => {
                let _ = tx.send(DbWorkerMsg::Error(e));
            }
        });
    }

    fn trigger_json_network_update(&mut self) {
        if self.db_loading {
            return;
        }
        self.db_loading = true;
        let target_path = self
            .db_meta
            .as_ref()
            .map(|m| m.path.clone())
            .unwrap_or_else(resolve_default_cache_path);
        let prev_count = self.db_meta.as_ref().map(|m| m.total_apps);

        self.push_log(format!(
            "Updating JSON from Discord API -> {:?}...",
            target_path
        ));

        let tx = self.db_tx.clone();
        thread::spawn(move || match fetch_and_save_apps(&target_path) {
            Ok((apps, meta)) => {
                let _ = tx.send(DbWorkerMsg::Loaded {
                    apps,
                    meta,
                    previous_count: prev_count,
                });
            }
            Err(e) => {
                let _ = tx.send(DbWorkerMsg::Error(e));
            }
        });
    }

    fn trigger_import_custom_json(&mut self) {
        if self.db_loading {
            return;
        }
        let Some(picked) = rfd::FileDialog::new()
            .set_title("Select detectable_apps.json")
            .add_filter("JSON Database", &["json"])
            .pick_file()
        else {
            return;
        };

        self.db_loading = true;
        let prev_count = self.db_meta.as_ref().map(|m| m.total_apps);
        self.push_log(format!("Loading custom JSON database {:?}...", picked));

        let tx = self.db_tx.clone();
        thread::spawn(move || match load_apps_from_file(&picked, false) {
            Ok((apps, meta)) => {
                let _ = tx.send(DbWorkerMsg::Loaded {
                    apps,
                    meta,
                    previous_count: prev_count,
                });
            }
            Err(e) => {
                let _ = tx.send(DbWorkerMsg::Error(e));
            }
        });
    }

    fn refresh_search_results(&mut self) {
        self.filtered_indices = search_indexed_apps(
            &self.apps,
            &self.search_query,
            self.windows_only_filter,
            400,
        );

        if let Some(cur) = self.selected_app_idx {
            if cur >= self.apps.len() {
                self.selected_app_idx = None;
            }
        }
        if self.selected_app_idx.is_none() {
            if let Some(&first_idx) = self.filtered_indices.first() {
                self.select_app(first_idx);
            }
        }
    }

    fn select_app(&mut self, app_idx: usize) {
        if app_idx >= self.apps.len() {
            return;
        }
        self.selected_app_idx = Some(app_idx);
        self.selected_exec_idx = 0;
    }

    fn target_base_seconds(&self) -> u64 {
        match self.duration_preset {
            DurationPreset::Min15 => 15 * 60,
            DurationPreset::Min30 => 30 * 60,
            DurationPreset::Min5 => 5 * 60,
            DurationPreset::Sec15 => 15,
            DurationPreset::Custom => {
                let mins = self
                    .custom_minutes_str
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(15.0)
                    .clamp(0.05, 360.0);
                (mins * 60.0).round() as u64
            }
        }
    }

    fn buffer_seconds(&self) -> u64 {
        if self.heartbeat_buffer && self.duration_preset != DurationPreset::Sec15 {
            60
        } else {
            0
        }
    }

    fn start_selected_quest(&mut self, ctx: &egui::Context) {
        let Some(app_idx) = self.selected_app_idx else {
            return;
        };
        if self.runner.as_ref().is_some_and(|r| r.is_active()) {
            return;
        }

        let item = &self.apps[app_idx];
        let selected_exec: Option<NormalizedExecutable> =
            item.win_execs.get(self.selected_exec_idx).cloned();

        let cfg = RunnerConfig {
            app: item.app.clone(),
            executable: selected_exec,
            target_duration_secs: self.target_base_seconds(),
            heartbeat_buffer_secs: self.buffer_seconds(),
            background_no_activate: self.background_no_activate,
            enable_rpc_bridge: self.enable_rpc_bridge || item.win_execs.is_empty(),
        };

        match start_quest_runner(cfg) {
            Ok(handle) => {
                let init_logs = handle.take_new_logs();
                for l in init_logs {
                    self.push_log(l);
                }
                self.last_observed_state = Some(QuestState::Running);
                self.runner = Some(handle);

                if self.minimize_gui_on_start {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            }
            Err(e) => {
                self.push_log(format!("ERROR: {}", e));
            }
        }
    }

    fn stop_active_quest(&mut self) {
        let should_cancel = if let Some(r) = &self.runner {
            if r.is_active() {
                r.cancel();
                true
            } else {
                false
            }
        } else {
            false
        };
        if should_cancel {
            self.push_log("Stopping active quest session...");
        }
    }

    fn poll_background_events(&mut self, ctx: &egui::Context) {
        // 1. Poll DB updates
        while let Ok(msg) = self.db_rx.try_recv() {
            self.db_loading = false;
            match msg {
                DbWorkerMsg::Loaded {
                    apps,
                    meta,
                    previous_count,
                } => {
                    let summary = if meta.updated_from_network {
                        if let Some(prev) = previous_count {
                            let diff = meta.total_apps as isize - prev as isize;
                            format!(
                                "Updated JSON from Discord API: {} total apps ({:+} change, {} Windows games).",
                                meta.total_apps, diff, meta.windows_apps
                            )
                        } else {
                            format!(
                                "Downloaded fresh detectable_apps.json: {} total apps ({} Windows games).",
                                meta.total_apps, meta.windows_apps
                            )
                        }
                    } else {
                        format!(
                            "Loaded {} apps ({} Windows games) from {:?}.",
                            meta.total_apps, meta.windows_apps, meta.path
                        )
                    };
                    self.push_log(summary);
                    self.apps = apps;
                    self.db_meta = Some(meta);
                    self.refresh_search_results();
                }
                DbWorkerMsg::Error(err) => {
                    self.push_log(format!("Database error: {}", err));
                }
            }
        }

        // 2. Poll active Quest Runner
        let mut restore_window = false;
        let runner_poll = self
            .runner
            .as_ref()
            .map(|r| (r.take_new_logs(), r.snapshot()));

        if let Some((new_logs, snap)) = runner_poll {
            for line in new_logs {
                self.push_log(line);
            }

            if self.last_observed_state.as_ref() != Some(&snap.state) {
                if matches!(
                    snap.state,
                    QuestState::Completed | QuestState::ProcessExitedEarly
                ) && self.minimize_gui_on_start
                {
                    restore_window = true;
                }
                self.last_observed_state = Some(snap.state.clone());
            }

            if matches!(snap.state, QuestState::Running) {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }

        if restore_window {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        // 3. Refresh Discord IPC status every 3 seconds
        if self.last_ipc_check.elapsed() >= Duration::from_secs(3) {
            self.discord_ipc_online = is_discord_ipc_available();
            self.last_ipc_check = Instant::now();
        }

        if self.db_loading {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl eframe::App for FQuestsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background_events(ctx);

        egui::TopBottomPanel::top("top_header")
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(18.0, 12.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                self.render_top_bar(ui);
            });

        egui::SidePanel::left("catalog_sidebar")
            .resizable(true)
            .default_width(320.0)
            .width_range(270.0..=440.0)
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::same(14.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                self.render_sidebar(ui);
            });

        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(BG_BASE)
                    .inner_margin(Margin::symmetric(20.0, 16.0)),
            )
            .show(ctx, |ui| {
                self.render_main_workspace(ui, ctx);
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(r) = &self.runner {
            if r.is_active() {
                r.cancel();
            }
        }
    }
}

impl FQuestsApp {
    fn render_top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            Frame::none()
                .fill(ACCENT_BLURPLE)
                .rounding(Rounding::same(7.0))
                .inner_margin(Margin::symmetric(9.0, 4.0))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("FQ")
                            .font(FontId::new(14.0, FontFamily::Proportional))
                            .strong()
                            .color(Color32::WHITE),
                    );
                });

            ui.add_space(4.0);
            ui.label(
                RichText::new("FQuests")
                    .font(FontId::new(18.0, FontFamily::Proportional))
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                RichText::new("v2.0 • Rust")
                    .font(FontId::new(11.5, FontFamily::Proportional))
                    .color(TEXT_DIM),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let load_btn = egui::Button::new(
                    RichText::new("Load JSON…")
                        .size(12.0)
                        .color(TEXT_PRIMARY),
                )
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .rounding(Rounding::same(6.0));

                if ui
                    .add_enabled(!self.db_loading, load_btn)
                    .on_hover_text("Load a custom detectable_apps.json file from disk")
                    .clicked()
                {
                    self.trigger_import_custom_json();
                }

                ui.add_space(4.0);

                let update_label = if self.db_loading {
                    "⟳ Updating JSON..."
                } else {
                    "↻ Update JSON"
                };
                let update_btn = egui::Button::new(
                    RichText::new(update_label)
                        .size(12.5)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(if self.db_loading {
                    ACCENT_BLURPLE_DIM
                } else {
                    ACCENT_BLURPLE
                })
                .rounding(Rounding::same(6.0));

                if ui
                    .add_enabled(!self.db_loading, update_btn)
                    .on_hover_text(
                        "Fetch the latest detectable games catalog from Discord's API and update detectable_apps.json",
                    )
                    .clicked()
                {
                    self.trigger_json_network_update();
                }

                ui.add_space(10.0);

                if let Some(meta) = &self.db_meta {
                    let size_mb = meta.file_size_bytes as f64 / (1024.0 * 1024.0);
                    let db_text = format!(
                        "{} Win / {} Total  •  {}",
                        meta.windows_apps, meta.total_apps, meta.last_modified_display
                    );
                    Frame::none()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(10.0, 5.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(db_text).size(11.5).color(TEXT_MUTED))
                                .on_hover_text(format!(
                                    "JSON Path: {:?}\nSize: {:.2} MB",
                                    meta.path, size_mb
                                ));
                        });
                }

                ui.add_space(6.0);

                let (dot_color, ipc_label, ipc_tip) = if self.discord_ipc_online {
                    (
                        ACCENT_GREEN,
                        "● Discord Active",
                        "Local Discord Desktop IPC pipe detected and ready for Quest heartbeats.",
                    )
                } else {
                    (
                        ACCENT_AMBER,
                        "○ Discord Offline",
                        "Discord Desktop IPC pipe not detected. Open the Discord Desktop app before starting a quest.",
                    )
                };
                Frame::none()
                    .fill(BG_INPUT)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .rounding(Rounding::same(6.0))
                    .inner_margin(Margin::symmetric(10.0, 5.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(ipc_label).size(11.5).strong().color(dot_color))
                            .on_hover_text(ipc_tip);
                    });
            });
        });
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("GAME CATALOG")
                .size(11.0)
                .strong()
                .color(TEXT_MUTED),
        );
        ui.add_space(6.0);

        let mut search_changed = false;
        Frame::none()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(10.0, 6.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⌕").size(14.0).color(TEXT_MUTED));
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.search_query)
                            .frame(false)
                            .hint_text("Search game, .exe, or App ID...")
                            .desired_width(ui.available_width() - 24.0),
                    );
                    if resp.changed() {
                        search_changed = true;
                    }
                    if !self.search_query.is_empty()
                        && ui
                            .add(
                                egui::Button::new(RichText::new("✕").size(11.0).color(TEXT_MUTED))
                                    .frame(false),
                            )
                            .on_hover_text("Clear search")
                            .clicked()
                    {
                        self.search_query.clear();
                        search_changed = true;
                    }
                });
            });

        ui.add_space(8.0);

        ui.horizontal(|ui| {
            if ui
                .checkbox(
                    &mut self.windows_only_filter,
                    RichText::new("Windows .exe only")
                        .size(12.0)
                        .color(TEXT_MUTED),
                )
                .on_hover_text(
                    "Hide mobile/console/SDK-only entries that have no Windows executable definitions (uncheck to use RPC mode for SDK games)",
                )
                .changed()
            {
                search_changed = true;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} shown", self.filtered_indices.len()))
                        .size(11.0)
                        .color(TEXT_DIM),
                );
            });
        });

        if search_changed {
            self.refresh_search_results();
        }

        ui.add_space(8.0);

        if self.db_loading && self.apps.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.spinner();
                ui.add_space(8.0);
                ui.label(RichText::new("Loading Discord catalog...").color(TEXT_MUTED));
            });
            return;
        }

        if self.filtered_indices.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(36.0);
                ui.label(RichText::new("No matching games found").color(TEXT_MUTED));
                if self.windows_only_filter {
                    ui.add_space(6.0);
                    if ui
                        .link(RichText::new("Include non-Windows / RPC apps").size(12.0))
                        .clicked()
                    {
                        self.windows_only_filter = false;
                        self.refresh_search_results();
                    }
                }
            });
            return;
        }

        let row_height = 48.0;
        let total_rows = self.filtered_indices.len();
        let mut newly_clicked: Option<usize> = None;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, row_height, total_rows, |ui, row_range| {
                for row_i in row_range {
                    let app_idx = self.filtered_indices[row_i];
                    let item = &self.apps[app_idx];
                    let is_selected = self.selected_app_idx == Some(app_idx);

                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_height - 4.0),
                        Sense::click(),
                    );

                    if ui.is_rect_visible(rect) {
                        let bg = if is_selected {
                            ACCENT_BLURPLE_DIM
                        } else if resp.hovered() {
                            BG_HOVER
                        } else {
                            BG_CARD
                        };
                        let border = if is_selected {
                            Stroke::new(1.0_f32, ACCENT_BLURPLE)
                        } else {
                            Stroke::new(1.0_f32, Color32::TRANSPARENT)
                        };

                        ui.painter().rect(rect, Rounding::same(7.0), bg, border);

                        let title_pos = egui::pos2(rect.left() + 10.0, rect.top() + 7.0);
                        let sub_pos = egui::pos2(rect.left() + 10.0, rect.top() + 26.0);

                        let name_str = truncate_str(&item.app.name, 34);
                        ui.painter().text(
                            title_pos,
                            egui::Align2::LEFT_TOP,
                            name_str,
                            FontId::new(13.0, FontFamily::Proportional),
                            if is_selected {
                                Color32::WHITE
                            } else {
                                TEXT_PRIMARY
                            },
                        );

                        let sub_str = match item.win_execs.first() {
                            Some(ex) => {
                                let clean = ex.clean_rel_path.replace('\\', "/");
                                truncate_str(&clean, 38)
                            }
                            None => "RPC Mode (No Win32 .exe)".to_string(),
                        };
                        ui.painter().text(
                            sub_pos,
                            egui::Align2::LEFT_TOP,
                            sub_str,
                            FontId::new(11.0, FontFamily::Monospace),
                            if is_selected {
                                Color32::from_rgb(195, 202, 255)
                            } else {
                                TEXT_DIM
                            },
                        );
                    }

                    if resp.clicked() {
                        newly_clicked = Some(app_idx);
                    }
                    ui.add_space(4.0);
                }
            });

        if let Some(idx) = newly_clicked {
            self.select_app(idx);
        }
    }

    fn render_main_workspace(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(app_idx) = self.selected_app_idx else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(
                        "Select a game from the catalog on the left to configure a Quest.",
                    )
                    .size(15.0)
                    .color(TEXT_MUTED),
                );
            });
            return;
        };

        let is_running = self.runner.as_ref().is_some_and(|r| r.is_active());

        self.render_game_hero_card(ui, app_idx);
        ui.add_space(12.0);

        self.render_config_card(ui, app_idx, is_running);
        ui.add_space(12.0);

        self.render_timer_and_actions_card(ui, ctx, is_running);
        ui.add_space(12.0);

        self.render_bottom_drawer(ui);
    }

    fn render_game_hero_card(&self, ui: &mut egui::Ui, app_idx: usize) {
        let item = &self.apps[app_idx];
        let selected_exec = item.win_execs.get(self.selected_exec_idx);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(&item.app.name)
                        .size(21.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
            });

            ui.add_space(4.0);

            ui.horizontal_wrapped(|ui| {
                let id_label = format!("App ID: {}", item.app.id);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(&id_label)
                                .size(11.5)
                                .family(FontFamily::Monospace)
                                .color(TEXT_MUTED),
                        )
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .rounding(Rounding::same(5.0)),
                    )
                    .on_hover_text("Click to copy Discord Application ID")
                    .clicked()
                {
                    ui.ctx().copy_text(item.app.id.clone());
                }

                if let Some(ex) = selected_exec {
                    if !ex.is_launcher {
                        render_badge(
                            ui,
                            "✓ Native Process Match",
                            ACCENT_GREEN,
                            "Uses authentic non-launcher executable path matching Discord's RunningGameStore",
                        );
                    } else {
                        render_badge(
                            ui,
                            "⚠ Launcher Binary",
                            ACCENT_AMBER,
                            "Discord flags this executable with is_launcher=true, which may not advance gameplay quests",
                        );
                    }

                    if let Some(args) = &ex.arguments {
                        render_badge(
                            ui,
                            &format!("✓ CLI Args: {}", args),
                            ACCENT_BLURPLE,
                            "Automatically passes Discord's required command-line arguments verbatim",
                        );
                    }
                } else {
                    render_badge(
                        ui,
                        "⚡ RPC IPC Mode",
                        ACCENT_AMBER,
                        "No Windows executable in Discord's catalog; uses local Discord RPC IPC bridge with Application ID",
                    );
                }

                render_badge(
                    ui,
                    "✓ WGC Stream Surface",
                    Color32::from_rgb(80, 165, 242),
                    "Renders live 20 FPS animated frames so Discord Go Live (Stream Quests) captures a smooth video feed",
                );

                for dist in item.app.distributors().into_iter().take(4) {
                    render_badge(ui, &dist, TEXT_DIM, "Registered platform distributor");
                }
            });
        });
    }

    fn render_config_card(&mut self, ui: &mut egui::Ui, app_idx: usize, is_running: bool) {
        let win_execs = self.apps[app_idx].win_execs.clone();

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(!is_running, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Target Executable:")
                            .size(12.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(6.0);

                    if win_execs.is_empty() {
                        ui.label(
                            RichText::new(
                                "Virtual Host Process + Discord RPC IPC Handshake (Auto)",
                            )
                            .size(12.5)
                            .color(ACCENT_AMBER),
                        );
                    } else {
                        let current_label = win_execs
                            .get(self.selected_exec_idx)
                            .map(|e| e.display_label())
                            .unwrap_or_default();

                        egui::ComboBox::from_id_salt("exec_selector")
                            .width((ui.available_width() - 12.0).max(180.0))
                            .selected_text(
                                RichText::new(current_label)
                                    .size(12.5)
                                    .family(FontFamily::Monospace),
                            )
                            .show_ui(ui, |ui| {
                                for (i, ex) in win_execs.iter().enumerate() {
                                    ui.selectable_value(
                                        &mut self.selected_exec_idx,
                                        i,
                                        RichText::new(ex.display_label())
                                            .size(12.0)
                                            .family(FontFamily::Monospace),
                                    );
                                }
                            });
                    }
                });

                ui.add_space(10.0);

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Quest Duration:")
                            .size(12.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(10.0);

                    for (preset, label) in [
                        (DurationPreset::Min15, "15m (Quest)"),
                        (DurationPreset::Min30, "30m (Long)"),
                        (DurationPreset::Min5, "5m"),
                        (DurationPreset::Sec15, "15s (Test)"),
                        (DurationPreset::Custom, "Custom"),
                    ] {
                        let active = self.duration_preset == preset;
                        let btn = egui::Button::new(
                            RichText::new(label).size(12.0).strong().color(if active {
                                Color32::WHITE
                            } else {
                                TEXT_MUTED
                            }),
                        )
                        .fill(if active { ACCENT_BLURPLE } else { BG_INPUT })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if active { ACCENT_BLURPLE } else { BORDER_SUBTLE },
                        ))
                        .rounding(Rounding::same(6.0));

                        if ui.add(btn).clicked() {
                            self.duration_preset = preset;
                        }
                    }

                    if self.duration_preset == DurationPreset::Custom {
                        ui.add_space(4.0);
                        ui.add(
                            TextEdit::singleline(&mut self.custom_minutes_str)
                                .desired_width(48.0)
                                .font(FontId::new(12.5, FontFamily::Monospace)),
                        );
                        ui.label(RichText::new("min").size(12.0).color(TEXT_MUTED));
                    }
                });

                ui.add_space(10.0);

                ui.columns(2, |cols| {
                    cols[0]
                        .checkbox(
                            &mut self.heartbeat_buffer,
                            RichText::new("+1m Heartbeat Safety Buffer")
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                        )
                        .on_hover_text(
                            "Discord sends Quest heartbeats every ~30-60s. Running 60 extra seconds prevents quests from stopping at 99%.",
                        );

                    cols[0]
                        .checkbox(
                            &mut self.background_no_activate,
                            RichText::new("Background Window (No Focus Steal)")
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                        )
                        .on_hover_text(
                            "Spawns the game window visibly behind active windows without stealing keyboard/mouse focus.",
                        );

                    cols[1]
                        .checkbox(
                            &mut self.enable_rpc_bridge,
                            RichText::new("Also Send Discord RPC IPC Presence")
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                        )
                        .on_hover_text(
                            "Connects to discord-ipc-0 with the game's Application ID and PID. Auto-enabled when a game has no .exe.",
                        );

                    cols[1]
                        .checkbox(
                            &mut self.minimize_gui_on_start,
                            RichText::new("Minimize FQuests While Running")
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                        )
                        .on_hover_text(
                            "Minimizes FQuests to the taskbar when started and restores it once the quest finishes.",
                        );
                });
            });
        });
    }

    fn render_timer_and_actions_card(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        is_running: bool,
    ) {
        let snap = self.runner.as_ref().map(|r| r.snapshot());

        let (status_str, status_color, rem_secs, progress, active_meta) = match &snap {
            Some(s) => {
                let rem = s.total_duration_secs.saturating_sub(s.elapsed_secs);
                let pct = if s.total_duration_secs > 0 {
                    (s.elapsed_secs as f32 / s.total_duration_secs as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                match &s.state {
                    QuestState::Running => (
                        format!("● QUEST ACTIVE — {}", s.app_name),
                        ACCENT_GREEN,
                        rem,
                        pct,
                        Some((s.pid, s.rpc_active, s.app_id.clone(), s.target_exe_path.clone())),
                    ),
                    QuestState::Completed => (
                        format!("✓ QUEST COMPLETED — {}", s.app_name),
                        ACCENT_GREEN,
                        0,
                        1.0,
                        None,
                    ),
                    QuestState::Cancelled => (
                        "■ QUEST CANCELLED".to_string(),
                        ACCENT_RED,
                        self.target_base_seconds() + self.buffer_seconds(),
                        0.0,
                        None,
                    ),
                    QuestState::ProcessExitedEarly => (
                        "⚠ STOPPED (Game Window Closed)".to_string(),
                        ACCENT_AMBER,
                        self.target_base_seconds() + self.buffer_seconds(),
                        0.0,
                        None,
                    ),
                    QuestState::Failed(err) => (
                        format!("✕ ERROR: {}", err),
                        ACCENT_RED,
                        self.target_base_seconds() + self.buffer_seconds(),
                        0.0,
                        None,
                    ),
                }
            }
            None => (
                "READY TO START".to_string(),
                TEXT_MUTED,
                self.target_base_seconds() + self.buffer_seconds(),
                0.0,
                None,
            ),
        };

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&status_str)
                                .size(12.5)
                                .strong()
                                .color(status_color),
                        );
                        if let Some((pid_opt, rpc_on, ref aid, ref exe_path)) = active_meta {
                            let tag = match (pid_opt, rpc_on) {
                                (Some(pid), true) => format!("(PID {} • RPC Active)", pid),
                                (Some(pid), false) => format!("(PID {})", pid),
                                (None, _) => String::new(),
                            };
                            if !tag.is_empty() {
                                ui.label(
                                    RichText::new(tag)
                                        .size(11.5)
                                        .family(FontFamily::Monospace)
                                        .color(TEXT_DIM),
                                )
                                .on_hover_text(format!(
                                    "App ID: {}\nSandbox Binary: {:?}",
                                    aid, exe_path
                                ));
                            }
                        }
                    });

                    let mins = rem_secs / 60;
                    let secs = rem_secs % 60;
                    ui.label(
                        RichText::new(format!("{:02}:{:02}", mins, secs))
                            .font(FontId::new(38.0, FontFamily::Monospace))
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if is_running {
                        let stop_btn = egui::Button::new(
                            RichText::new("■   Stop Quest")
                                .size(14.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(ACCENT_RED)
                        .min_size(Vec2::new(170.0, 46.0))
                        .rounding(Rounding::same(8.0));

                        if ui.add(stop_btn).clicked() {
                            self.stop_active_quest();
                        }
                    } else {
                        let start_btn = egui::Button::new(
                            RichText::new("▶   Start Quest")
                                .size(14.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(ACCENT_GREEN)
                        .min_size(Vec2::new(170.0, 46.0))
                        .rounding(Rounding::same(8.0));

                        if ui.add(start_btn).clicked() {
                            self.start_selected_quest(ctx);
                        }
                    }
                });
            });

            ui.add_space(6.0);

            let bar_height = 8.0;
            let (bar_rect, _) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), bar_height),
                Sense::hover(),
            );
            ui.painter()
                .rect_filled(bar_rect, Rounding::same(4.0), BG_INPUT);
            if progress > 0.0 {
                let mut fill_rect = bar_rect;
                fill_rect.set_width((bar_rect.width() * progress).max(6.0));
                ui.painter().rect_filled(
                    fill_rect,
                    Rounding::same(4.0),
                    if progress >= 1.0 {
                        ACCENT_GREEN
                    } else {
                        ACCENT_BLURPLE
                    },
                );
            }
        });
    }

    fn render_bottom_drawer(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height().max(110.0));

            ui.horizontal(|ui| {
                for (tab, label) in [
                    (BottomTab::ActivityLog, "Activity Log"),
                    (
                        BottomTab::DetectionGuide,
                        "Detection Insights & Troubleshooting",
                    ),
                ] {
                    let active = self.bottom_tab == tab;
                    let btn = egui::Button::new(
                        RichText::new(label).size(12.0).strong().color(if active {
                            TEXT_PRIMARY
                        } else {
                            TEXT_MUTED
                        }),
                    )
                    .fill(if active {
                        BG_HOVER
                    } else {
                        Color32::TRANSPARENT
                    })
                    .rounding(Rounding::same(6.0));

                    if ui.add(btn).clicked() {
                        self.bottom_tab = tab;
                    }
                }

                if self.bottom_tab == BottomTab::ActivityLog {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Clear").size(11.0).color(TEXT_DIM),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            self.logs.clear();
                        }
                    });
                }
            });

            ui.add_space(6.0);

            Frame::none()
                .fill(BG_INPUT)
                .rounding(Rounding::same(6.0))
                .inner_margin(Margin::same(10.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_height(ui.available_height());

                    match self.bottom_tab {
                        BottomTab::ActivityLog => {
                            ScrollArea::vertical()
                                .stick_to_bottom(true)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for line in &self.logs {
                                        let color = if line.contains("ERROR")
                                            || line.contains("failed")
                                            || line.contains("cancelled")
                                        {
                                            ACCENT_RED
                                        } else if line.contains("COMPLETED")
                                            || line.contains("Updated JSON")
                                        {
                                            ACCENT_GREEN
                                        } else {
                                            Color32::from_rgb(175, 184, 200)
                                        };
                                        ui.label(
                                            RichText::new(line)
                                                .size(11.5)
                                                .family(FontFamily::Monospace)
                                                .color(color),
                                        );
                                    }
                                });
                        }
                        BottomTab::DetectionGuide => {
                            ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    guide_item(
                                        ui,
                                        "1. Accept the Quest First",
                                        "Open Discord > User Settings > Gift Inventory / Quests and click 'Accept Quest' before pressing Start.",
                                    );
                                    guide_item(
                                        ui,
                                        "2. Play Quests vs. Stream Quests",
                                        "• Play Quests (PLAY_ON_DESKTOP): FQuests clones a native binary matching the exact relative folder hierarchy, non-launcher exe name, and CLI arguments in an isolated %TEMP% sandbox.\n• Stream Quests (STREAM_ON_DESKTOP): Join a Discord Voice Channel with at least 1 friend watching, click 'Share Screen', and select the spawned game window. Do NOT minimize the game window while streaming so Windows Graphics Capture keeps receiving 20 FPS frames.",
                                    );
                                    guide_item(
                                        ui,
                                        "3. Why +1m Heartbeat Buffer?",
                                        "Discord's client sends POST /quests/{id}/heartbeat every ~30–60 seconds. Stopping at exactly 15:00 can miss the final terminal heartbeat; +60s ensures 100% completion.",
                                    );
                                    guide_item(
                                        ui,
                                        "4. Privacy Toggle & Reload",
                                        "Ensure Discord > User Settings > Data & Privacy > 'In-game Rewards (aka Quests)' is enabled. If Discord doesn't pick up the game within 30s, press Ctrl+R in Discord.",
                                    );
                                });
                        }
                    }
                });
        });
    }
}

fn card_frame() -> Frame {
    Frame::none()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(16.0, 14.0))
}

fn render_badge(ui: &mut egui::Ui, text: &str, color: Color32, tooltip: &str) {
    Frame::none()
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .rounding(Rounding::same(5.0))
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(color))
                .on_hover_text(tooltip);
        });
}

fn guide_item(ui: &mut egui::Ui, heading: &str, body: &str) {
    ui.label(RichText::new(heading).size(12.5).strong().color(TEXT_PRIMARY));
    ui.label(RichText::new(body).size(11.5).color(TEXT_MUTED));
    ui.add_space(8.0);
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{}…", prefix)
    }
}

fn configure_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_BASE;
    visuals.window_fill = BG_PANEL;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.faint_bg_color = BG_CARD;

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.inactive.bg_fill = BG_INPUT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLURPLE);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.active.bg_fill = ACCENT_BLURPLE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLURPLE);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.selection.bg_fill = ACCENT_BLURPLE;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);

    ctx.set_visuals(visuals);
}

/// Generates a clean 64x64 RGBA Blurple rounded-square "F" icon in memory.
pub fn build_app_icon() -> egui::IconData {
    let size = 64usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let dx = if x < 14 {
                14 - x
            } else if x >= size - 14 {
                x - (size - 15)
            } else {
                0
            };
            let dy = if y < 14 {
                14 - y
            } else if y >= size - 14 {
                y - (size - 15)
            } else {
                0
            };
            if dx * dx + dy * dy > 14 * 14 {
                continue;
            }

            let is_f = (18..=24).contains(&x) && (16..=48).contains(&y)
                || (18..=45).contains(&x) && (16..=22).contains(&y)
                || (18..=39).contains(&x) && (29..=35).contains(&y);

            let idx = (y * size + x) * 4;
            if is_f {
                rgba[idx] = 255;
                rgba[idx + 1] = 255;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = 255;
            } else {
                rgba[idx] = 88;
                rgba[idx + 1] = 101;
                rgba[idx + 2] = 242;
                rgba[idx + 3] = 255;
            }
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

pub fn launch_gui(initial_refresh: bool) -> Result<(), String> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("FQuests")
        .with_inner_size([980.0, 660.0])
        .with_min_inner_size([820.0, 560.0])
        .with_icon(std::sync::Arc::new(build_app_icon()));

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "FQuests",
        options,
        Box::new(move |cc| Ok(Box::new(FQuestsApp::new(cc, initial_refresh)))),
    )
    .map_err(|e| format!("Failed to start GUI: {}", e))
}
