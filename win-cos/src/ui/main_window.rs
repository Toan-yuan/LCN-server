use crate::app::application::{Application, ConnectStatus};
use crate::ui::viewer_window::ViewerWindowState;
use eframe::egui;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

pub struct LcnScreenApp {
    app: Arc<Mutex<Application>>,
    connect_ip: String,
    connect_port: String,
    connect_password: String,
    show_settings: bool,
    connect_error: String,
    viewer_state: Arc<Mutex<Option<ViewerWindowState>>>,
    disconnected_reason: String,
    pending_connect_password: Option<String>,
    viewer_viewport_initialized: bool,
    selected_resolution: String,
}

impl LcnScreenApp {
    pub fn new(app: Application) -> Self {
        let initial_res = app.settings.get().max_resolution.clone();
        Self {
            app: Arc::new(Mutex::new(app)),
            connect_ip: String::new(),
            connect_port: "17520".into(),
            connect_password: String::new(),
            show_settings: false,
            connect_error: String::new(),
            viewer_state: Arc::new(Mutex::new(None)),
            disconnected_reason: String::new(),
            pending_connect_password: None,
            viewer_viewport_initialized: false,
            selected_resolution: initial_res,
        }
    }

    fn check_connect_status(&mut self) {
        let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
        let mut status = app.connect_status.lock().unwrap_or_else(|e| e.into_inner());
        match &*status {
            ConnectStatus::Connected(_) => {
                let old = std::mem::replace(&mut *status, ConnectStatus::Idle);
                drop(status);
                drop(app);
                if let ConnectStatus::Connected(result) = old {
                    let server_name = result.server_name.clone();
                    let width = result.width;
                    let height = result.height;
                    let connected = result.connected.clone();

                    let connect_ip = result.connect_params.host.clone();
                    let connect_port = result.connect_params.port;
                    let raw_password = self
                        .pending_connect_password
                        .take()
                        .unwrap_or_else(|| result.connect_params.password.clone());

                    {
                        let mut app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                        app.record_successful_connection(
                            &connect_ip,
                            connect_port,
                            &server_name,
                            &raw_password,
                        );
                    }

                    let state = ViewerWindowState::new(
                        result.event_rx,
                        result.input_tx,
                        result.clipboard_tx,
                        result.file_tx,
                        result.session_ctrl_tx,
                        connected,
                        server_name,
                        width,
                        height,
                        result.monitors,
                        result.latest_frame,
                    );
                    *self.viewer_state.lock().unwrap_or_else(|e| e.into_inner()) = Some(state);
                    self.connect_error.clear();
                    self.connect_password.clear();
                }
            }
            ConnectStatus::Failed(msg) => {
                self.connect_error = msg.clone();
                *status = ConnectStatus::Idle;
            }
            _ => {}
        }
    }

    fn has_viewer(&self) -> bool {
        self.viewer_state.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }
}

impl eframe::App for LcnScreenApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.check_connect_status();

        {
            let vs = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = vs.as_ref() {
                if !state.connected.load(Ordering::Relaxed) {
                    let reason = state.status_msg.clone();
                    drop(vs);
                    *self.viewer_state.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    self.viewer_viewport_initialized = false;
                    if !reason.is_empty() && reason != "Connected" {
                        self.disconnected_reason = reason;
                    } else {
                        self.disconnected_reason = "Connection lost".into();
                    }
                }
            }
        }

        let has_viewer = self.has_viewer();
        if has_viewer {
            let server_name = {
                let vs = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
                vs.as_ref()
                    .map(|s| s.server_name.clone())
                    .unwrap_or_default()
            };

            let viewer_state = self.viewer_state.clone();
            let mut vp_builder = egui::ViewportBuilder::default()
                .with_title(format!("Remote Desktop - {}", server_name));
            if !self.viewer_viewport_initialized {
                vp_builder = vp_builder
                    .with_inner_size([1280.0, 720.0])
                    .with_min_inner_size([640.0, 480.0]);
            }
            self.viewer_viewport_initialized = true;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("viewer_viewport"),
                vp_builder,
                |ctx, _class| {
                    let mut vs = viewer_state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(state) = vs.as_mut() {
                        if state.fullscreen_requested {
                            state.fullscreen_requested = false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(state.is_fullscreen));
                        }
                        state.show(ctx);
                    }

                    if ctx.input(|i| i.viewport().close_requested()) {
                        if let Some(state) = vs.as_ref() {
                            state.connected.store(false, Ordering::Relaxed);
                        }
                    }
                },
            );
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading(
                    egui::RichText::new("LCN-Viewer")
                        .color(egui::Color32::from_rgb(102, 204, 255)),
                );
                ui.label(egui::RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).color(egui::Color32::GRAY));
                if has_viewer {
                    ui.separator();
                    ui.colored_label(egui::Color32::from_rgb(51, 230, 77), "Connected");
                }
            });
            ui.separator();

            self.render_device_list(ui, has_viewer);
            ui.add_space(8.0);
            self.render_connection_history(ui, has_viewer);
            ui.add_space(8.0);
            self.render_quick_connect(ui, has_viewer);
            ui.add_space(8.0);

            if !self.connect_error.is_empty() {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 80, 80),
                    &self.connect_error,
                );
                ui.add_space(4.0);
            }

            self.render_status_bar(ui, has_viewer);
        });

        if self.show_settings {
            self.render_settings_window(ctx);
        }

        if has_viewer {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        {
            let vs = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = vs.as_ref() {
                state.connected.store(false, Ordering::Relaxed);
            }
        }
        let mut app = self.app.lock().unwrap_or_else(|e| e.into_inner());
        app.shutdown();
    }
}

impl LcnScreenApp {
    fn render_device_list(&mut self, ui: &mut egui::Ui, has_viewer: bool) {
        let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
        let devices = app.discovery.get_discovered_devices();
        drop(app);

        egui::CollapsingHeader::new("Discovered Devices")
            .default_open(true)
            .show(ui, |ui| {
                if devices.is_empty() {
                    ui.colored_label(egui::Color32::GRAY, "No devices found. Searching...");
                } else {
                    egui::Grid::new("device_grid")
                        .num_columns(4)
                        .striped(true)
                        .spacing([20.0, 4.0])
                        .show(ui, |ui| {
                            ui.strong("Name");
                            ui.strong("IP");
                            ui.strong("OS");
                            ui.strong("Action");
                            ui.end_row();

                            for dev in &devices {
                                ui.label(&dev.name);
                                ui.label(&dev.ip);
                                ui.label(&dev.os);
                                if dev.host_enabled {
                                    if ui
                                        .add_enabled(!has_viewer, egui::Button::new("Connect"))
                                        .clicked()
                                    {
                                        self.connect_ip = dev.ip.clone();
                                        self.connect_port = dev.port.to_string();
                                        let port: u16 = dev.port;
                                        self.pending_connect_password =
                                            Some(self.connect_password.clone());
                                        let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                                        app.start_connect(
                                            dev.ip.clone(),
                                            port,
                                            self.connect_password.clone(),
                                        );
                                    }
                                } else {
                                    ui.colored_label(egui::Color32::GRAY, "N/A");
                                }
                                ui.end_row();
                            }
                        });
                }
            });
    }

    fn render_connection_history(&mut self, ui: &mut egui::Ui, has_viewer: bool) {
        let connections = {
            let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
            app.settings.history().connections.clone()
        };

        if connections.is_empty() {
            return;
        }

        egui::CollapsingHeader::new(format!(
            "Connection History ({})",
            connections.len()
        ))
        .default_open(true)
        .show(ui, |ui| {
            let mut to_remove: Option<(String, u16)> = None;

            egui::Grid::new("history_grid")
                .num_columns(5)
                .striped(true)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("Server");
                    ui.strong("Address");
                    ui.strong("Last Connected");
                    ui.strong("Count");
                    ui.strong("Actions");
                    ui.end_row();

                    for record in &connections {
                        let display_name = if record.server_name.is_empty() {
                            &record.ip
                        } else {
                            &record.server_name
                        };
                        ui.label(display_name);
                        ui.label(format!("{}:{}", record.ip, record.port));
                        ui.label(&record.last_connected);
                        ui.label(record.connect_count.to_string());

                        ui.horizontal(|ui| {
                            let is_connecting = {
                                let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                                let status = app.connect_status.lock().unwrap_or_else(|e| e.into_inner());
                                matches!(&*status, ConnectStatus::Connecting)
                            };

                            let btn_text = "Connect";

                            if ui
                                .add_enabled(
                                    !has_viewer && !is_connecting,
                                    egui::Button::new(btn_text),
                                )
                                .clicked()
                            {
                                self.connect_ip = record.ip.clone();
                                self.connect_port = record.port.to_string();

                                let password = self.connect_password.clone();
                                self.pending_connect_password = Some(password.clone());

                                let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                                app.start_connect(
                                    record.ip.clone(),
                                    record.port,
                                    password,
                                );
                            }

                            if ui
                                .small_button("X")
                                .on_hover_text("Remove from history")
                                .clicked()
                            {
                                to_remove = Some((record.ip.clone(), record.port));
                            }
                        });
                        ui.end_row();
                    }
                });

            if let Some((ip, port)) = to_remove {
                let mut app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                app.settings.history_mut().remove(&ip, port);
                let _ = app.settings.save_history();
            }
        });
    }

    fn render_quick_connect(&mut self, ui: &mut egui::Ui, has_viewer: bool) {
        let is_connecting = {
            let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
            let status = app.connect_status.lock().unwrap_or_else(|e| e.into_inner());
            matches!(&*status, ConnectStatus::Connecting)
        };

        egui::CollapsingHeader::new("Quick Connect")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("IP:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.connect_ip)
                            .desired_width(160.0),
                    );
                    ui.label("Port:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.connect_port)
                            .desired_width(60.0),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Password:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.connect_password)
                            .password(true)
                            .desired_width(120.0),
                    );
                    ui.separator();
                    ui.label("Max Res:");
                    let res_options = ["Original", "4K", "2K", "1080p", "720p"];
                    egui::ComboBox::from_id_salt("resolution_select")
                        .selected_text(&self.selected_resolution)
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            for opt in &res_options {
                                if ui.selectable_label(self.selected_resolution == *opt, *opt).clicked() {
                                    self.selected_resolution = opt.to_string();
                                    let mut app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                                    app.settings.get_mut().max_resolution = opt.to_string();
                                    let _ = app.settings.save();
                                }
                            }
                        });

                    if is_connecting {
                        ui.spinner();
                        ui.label("Connecting...");
                    } else {
                        let can_connect = !has_viewer && !self.connect_ip.is_empty();
                        if ui
                            .add_enabled(can_connect, egui::Button::new("Connect"))
                            .clicked()
                        {
                            match self.connect_port.parse::<u16>() {
                                Ok(port) if port > 0 => {
                                    self.pending_connect_password =
                                        Some(self.connect_password.clone());
                                    let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                                    app.start_connect(
                                        self.connect_ip.clone(),
                                        port,
                                        self.connect_password.clone(),
                                    );
                                }
                                _ => {
                                    self.connect_error = "Invalid port number".into();
                                }
                            }
                        }
                    }
                });
            });
    }

    fn render_status_bar(&mut self, ui: &mut egui::Ui, has_viewer: bool) {
        ui.separator();
        ui.horizontal(|ui| {
            if has_viewer {
                ui.colored_label(egui::Color32::from_rgb(51, 230, 77), "1 active session");
                if ui.small_button("Disconnect").clicked() {
                    let vs = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(state) = vs.as_ref() {
                        state.connected.store(false, Ordering::Relaxed);
                    }
                }
            } else if !self.disconnected_reason.is_empty() {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 180, 50),
                    &self.disconnected_reason,
                );
                ui.separator();
                let can_reconnect = {
                    let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                    app.has_reconnect_params()
                };
                if can_reconnect {
                    if ui
                        .button(
                            egui::RichText::new("Reconnect")
                                .color(egui::Color32::from_rgb(102, 204, 255)),
                        )
                        .clicked()
                    {
                        let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                        app.reconnect();
                        drop(app);
                        self.disconnected_reason.clear();
                    }
                }
                if ui.small_button("Dismiss").clicked() {
                    self.disconnected_reason.clear();
                }
            } else {
                ui.colored_label(egui::Color32::GRAY, "No active sessions");
            }

            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if ui.small_button("Settings").clicked() {
                        self.show_settings = true;
                    }
                },
            );
        });
    }

    fn render_settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let mut action: Option<&str> = None;
        egui::Window::new("Settings")
            .open(&mut open)
            .resizable(false)
            .default_width(400.0)
            .show(ctx, |ui| {
                let mut app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                let cfg = app.settings.get_mut();

                ui.horizontal(|ui| {
                    ui.label("Device Name:");
                    ui.text_edit_singleline(&mut cfg.device_name);
                });

                ui.add(
                    egui::Slider::new(&mut cfg.bitrate_kbps, 1000..=30000)
                        .text("Bitrate (kbps)"),
                );

                ui.checkbox(&mut cfg.clipboard_sync, "Clipboard Sync");
                ui.checkbox(&mut cfg.file_transfer_enabled, "File Transfer");
                ui.checkbox(&mut cfg.auto_discovery, "Auto Discovery");

                ui.horizontal(|ui| {
                    ui.label("Max Resolution:");
                    let res_options = ["Original", "4K", "2K", "1080p", "720p"];
                    egui::ComboBox::from_id_salt("settings_resolution")
                        .selected_text(&cfg.max_resolution)
                        .show_ui(ui, |ui| {
                            for opt in &res_options {
                                if ui.selectable_label(cfg.max_resolution == *opt, *opt).clicked() {
                                    cfg.max_resolution = opt.to_string();
                                }
                            }
                        });
                });

                ui.add(
                    egui::Slider::new(&mut cfg.capture_fps, 1..=120)
                        .text("Max FPS"),
                );

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        action = Some("save");
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some("cancel");
                    }
                });
            });
        
        if action == Some("save") {
            let app = self.app.lock().unwrap_or_else(|e| e.into_inner());
            self.selected_resolution = app.settings.get().max_resolution.clone();
            match app.settings.save() {
                Ok(()) => self.show_settings = false,
                Err(e) => {
                    self.connect_error = format!("⚠ Settings save failed: {}", e);
                    tracing::warn!("Settings save failed: {}", e);
                }
            }
        } else if action == Some("cancel") {
            let mut app = self.app.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = app.settings.load() {
                tracing::warn!("Settings reload on cancel failed: {}", e);
            }
            self.selected_resolution = app.settings.get().max_resolution.clone();
            self.show_settings = false;
        }
        
        self.show_settings = open;
    }
}
