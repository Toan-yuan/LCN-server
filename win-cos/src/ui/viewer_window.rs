use crate::app::viewer::{LatestFrame, ViewerEvent};
use crate::core::clipboard::ClipboardSync;
use crate::core::types::{InputEvent, InputEventType};
use crate::net::session::{MonitorInfoPayload, SessionCtrlPayload};
use eframe::egui;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::info;

struct DecodedFrame {
    image: egui::ColorImage,
    width: u32,
    height: u32,
}

struct SharedDecodedFrame {
    frame: Mutex<Option<DecodedFrame>>,
    version: AtomicU64,
}

impl SharedDecodedFrame {
    fn new() -> Self {
        Self {
            frame: Mutex::new(None),
            version: AtomicU64::new(0),
        }
    }

    fn store(&self, f: DecodedFrame) {
        if let Ok(mut guard) = self.frame.lock() {
            *guard = Some(f);
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    fn take(&self) -> Option<DecodedFrame> {
        self.frame.lock().ok()?.take()
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }
}

pub struct ViewerWindowState {
    pub input_tx: mpsc::Sender<InputEvent>,
    pub clipboard_tx: mpsc::Sender<String>,
    pub file_tx: mpsc::Sender<std::path::PathBuf>,
    pub session_ctrl_tx: mpsc::Sender<SessionCtrlPayload>,
    pub connected: Arc<AtomicBool>,
    pub server_name: String,
    pub screen_width: u32,
    pub screen_height: u32,
    pub monitors: Vec<MonitorInfoPayload>,

    decoded_frame: Arc<SharedDecodedFrame>,
    last_decoded_version: u64,
    texture: Option<egui::TextureHandle>,
    frame_count: u64,
    last_fps_time: Instant,
    display_fps: f32,
    clipboard: ClipboardSync,
    last_clipboard_check: Instant,
    pub status_msg: String,
    file_progress: Option<(String, f32)>,
    file_notification: Option<String>,
    file_notification_time: Instant,
    event_rx: Option<mpsc::Receiver<ViewerEvent>>,
    pub is_fullscreen: bool,
    pub fullscreen_requested: bool,
    show_download_dialog: bool,
    download_path: String,
    last_mouse_pos: (f32, f32),
    last_mouse_send: Instant,
    selected_monitor: usize,
    use_nearest_filter: bool,
    input_drop_count: u64,
    last_drop_warn: Instant,
    file_pick_rx: Option<std::sync::mpsc::Receiver<std::path::PathBuf>>,
    _decode_thread: Option<std::thread::JoinHandle<()>>,
}

impl ViewerWindowState {
    pub fn new(
        event_rx: mpsc::Receiver<ViewerEvent>,
        input_tx: mpsc::Sender<InputEvent>,
        clipboard_tx: mpsc::Sender<String>,
        file_tx: mpsc::Sender<std::path::PathBuf>,
        session_ctrl_tx: mpsc::Sender<SessionCtrlPayload>,
        connected: Arc<AtomicBool>,
        server_name: String,
        screen_width: u32,
        screen_height: u32,
        monitors: Vec<MonitorInfoPayload>,
        latest_frame: Arc<LatestFrame>,
    ) -> Self {
        let decoded_frame = Arc::new(SharedDecodedFrame::new());

        let df_clone = decoded_frame.clone();
        let lf_clone = latest_frame.clone();
        let conn_clone = connected.clone();

        let decode_handle = std::thread::Builder::new()
            .name("jpeg-decoder".into())
            .spawn(move || {
                Self::decode_thread(lf_clone, df_clone, conn_clone);
            })
            .expect("Failed to spawn decode thread");

        let initial_monitor = monitors.first().map(|m| m.index).unwrap_or(0);

        Self {
            input_tx,
            clipboard_tx,
            file_tx,
            session_ctrl_tx,
            connected,
            server_name,
            screen_width,
            screen_height,
            monitors,
            decoded_frame,
            last_decoded_version: 0,
            texture: None,
            frame_count: 0,
            last_fps_time: Instant::now(),
            display_fps: 0.0,
            clipboard: ClipboardSync::new(),
            last_clipboard_check: Instant::now(),
            status_msg: "Connected".into(),
            file_progress: None,
            file_notification: None,
            file_notification_time: Instant::now(),
            event_rx: Some(event_rx),
            is_fullscreen: false,
            fullscreen_requested: false,
            show_download_dialog: false,
            download_path: String::new(),
            last_mouse_pos: (-1.0, -1.0),
            last_mouse_send: Instant::now(),
            selected_monitor: initial_monitor,
            use_nearest_filter: false,
            input_drop_count: 0,
            last_drop_warn: Instant::now(),
            file_pick_rx: None,
            _decode_thread: Some(decode_handle),
        }
    }

    fn decode_thread(
        latest_frame: Arc<LatestFrame>,
        decoded: Arc<SharedDecodedFrame>,
        connected: Arc<AtomicBool>,
    ) {
        let mut last_version: u64 = 0;
        let mut spin_count: u32 = 0;
        while connected.load(Ordering::Relaxed) {
            let ver = latest_frame.version();
            if ver == last_version {
                spin_count += 1;
                if spin_count > 10 {
                    std::thread::sleep(Duration::from_millis(1));
                } else {
                    std::hint::spin_loop();
                }
                continue;
            }
            last_version = ver;
            spin_count = 0;

            if let Some(raw) = latest_frame.take() {
                if let Some(img) = Self::decode_jpeg_fast(&raw) {
                    let w = img.size[0] as u32;
                    let h = img.size[1] as u32;
                    decoded.store(DecodedFrame {
                        image: img,
                        width: w,
                        height: h,
                    });
                }
            }
        }
    }

    fn decode_jpeg_fast(frame_data: &[u8]) -> Option<egui::ColorImage> {
        if frame_data.len() < 2 || frame_data[0] != 0xFF || frame_data[1] != 0xD8 {
            return None;
        }

        use zune_core::colorspace::ColorSpace;
        use zune_core::options::DecoderOptions;
        use zune_jpeg::JpegDecoder;

        let options = DecoderOptions::default()
            .jpeg_set_out_colorspace(ColorSpace::RGBA);
        let cursor = std::io::Cursor::new(frame_data);
        let mut decoder = JpegDecoder::new_with_options(cursor, options);
        let pixels: Vec<u8> = match decoder.decode() {
            Ok(p) => p,
            Err(_) => return None,
        };
        let (w, h) = decoder.dimensions().unwrap_or((0, 0));
        let w = w as usize;
        let h = h as usize;
        if w == 0 || h == 0 || w > 7680 || h > 4320 {
            return None;
        }

        let expected = w * h * 4;
        if pixels.len() != expected {
            return None;
        }

        Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels))
    }

    fn drain_events(&mut self) {
        let rx = match self.event_rx.as_mut() {
            Some(r) => r,
            None => return,
        };

        let mut processed = 0u32;
        const MAX_EVENTS_PER_FRAME: u32 = 128;
        loop {
            if processed >= MAX_EVENTS_PER_FRAME {
                break;
            }
            processed += 1;
            match rx.try_recv() {
                Ok(ViewerEvent::Clipboard(text)) => {
                    let _ = self.clipboard.set_text(&text);
                }
                Ok(ViewerEvent::FileProgress { file_name, progress }) => {
                    self.file_progress = Some((file_name, progress));
                }
                Ok(ViewerEvent::FileReceived { file_name, path }) => {
                    self.file_progress = None;
                    self.file_notification =
                        Some(format!("File received: {} -> {}", file_name, path));
                    self.file_notification_time = Instant::now();
                }
                Ok(ViewerEvent::FileError { file_name, error }) => {
                    self.file_progress = None;
                    self.file_notification =
                        Some(format!("File error: {} - {}", file_name, error));
                    self.file_notification_time = Instant::now();
                }
                Ok(ViewerEvent::ResolutionChanged { width, height }) => {
                    self.screen_width = width;
                    self.screen_height = height;
                    info!("Remote resolution changed to {}x{}", width, height);
                }
                Ok(ViewerEvent::Disconnected(reason)) => {
                    self.status_msg = format!("Disconnected: {}", reason);
                    self.connected.store(false, Ordering::Relaxed);
                }
                Ok(ViewerEvent::VideoFrame(_)) => {}
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    if self.connected.load(Ordering::Relaxed) {
                        self.status_msg = "Disconnected: event channel closed".into();
                        self.connected.store(false, Ordering::Relaxed);
                    }
                    break;
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.connected.load(Ordering::Relaxed) {
            if self.status_msg == "Connected" {
                self.status_msg = "Disconnected".into();
            }
        }

        self.drain_events();
        self.try_update_texture(ctx);
        self.check_clipboard();

        if let Some(ref rx) = self.file_pick_rx {
            match rx.try_recv() {
                Ok(path) => {
                    if self.file_tx.try_send(path).is_err() {
                        tracing::warn!("File send queue full");
                    }
                    self.file_pick_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.file_pick_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        if self.input_drop_count > 0 && self.last_drop_warn.elapsed() >= Duration::from_secs(3) {
            tracing::warn!("Input queue full, dropped {} events in last 3s", self.input_drop_count);
            self.input_drop_count = 0;
            self.last_drop_warn = Instant::now();
        }

        if self.file_notification.is_some()
            && self.file_notification_time.elapsed() > Duration::from_secs(5)
        {
            self.file_notification = None;
        }

        ctx.input(|i| {
            for file in &i.raw.dropped_files {
                if let Some(path) = &file.path {
                    if self.file_tx.try_send(path.clone()).is_err() {
                        tracing::warn!("File send queue full, dropped: {:?}", path);
                    }
                }
            }
        });

        let f11_pressed = ctx.input(|i| {
            i.events.iter().any(|e| matches!(e,
                egui::Event::Key { key: egui::Key::F11, pressed: true, repeat: false, .. }
            ))
        });
        if f11_pressed {
            self.is_fullscreen = !self.is_fullscreen;
            self.fullscreen_requested = true;
        }

        if !self.is_fullscreen {
            egui::TopBottomPanel::top("viewer_toolbar").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("Remote: {}", self.server_name)).strong(),
                    );
                    ui.separator();
                    ui.label(format!(
                        "{}x{} | Display {:.0} FPS",
                        self.screen_width, self.screen_height, self.display_fps
                    ));
                    ui.separator();
                    ui.label(&self.status_msg);

                    if let Some((ref name, progress)) = self.file_progress {
                        ui.separator();
                        ui.label(format!("{}: {:.0}%", name, progress * 100.0));
                        ui.add(egui::ProgressBar::new(progress).desired_width(100.0));
                    }

                    if let Some(ref note) = self.file_notification {
                        ui.separator();
                        ui.colored_label(egui::Color32::from_rgb(51, 230, 77), note);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Disconnect").clicked() {
                            self.connected.store(false, Ordering::Relaxed);
                            self.status_msg = "Disconnected".into();
                        }
                    if ui.button("Send File").clicked() && self.file_pick_rx.is_none() {
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.file_pick_rx = Some(rx);
                        std::thread::spawn(move || {
                            if let Some(path) = rfd::FileDialog::new().pick_file() {
                                let _ = tx.send(path);
                            }
                        });
                    }
                    if ui.button("Receive File").clicked() {
                        self.show_download_dialog = !self.show_download_dialog;
                    }
                        if ui.button("Fullscreen (F11)").clicked() {
                            self.is_fullscreen = true;
                            self.fullscreen_requested = true;
                        }
                        if ui.checkbox(&mut self.use_nearest_filter, "Pixel-perfect").changed() {
                            self.texture = None;
                        }
                        if self.monitors.len() > 1 {
                            let sel_label = self.monitors.iter()
                                .find(|m| m.index == self.selected_monitor)
                                .map(|m| format!("#{} ({}x{})", m.index, m.width, m.height))
                                .unwrap_or_else(|| "Monitor".into());
                            egui::ComboBox::from_id_salt("monitor_select")
                                .selected_text(sel_label)
                                .show_ui(ui, |ui| {
                                    for m in &self.monitors {
                                        let label =
                                            format!("#{} ({}x{})", m.index, m.width, m.height);
                                        if ui.selectable_label(
                                            m.index == self.selected_monitor,
                                            &label,
                                        ).clicked() {
                                            self.selected_monitor = m.index;
                                            let _ = self.session_ctrl_tx.try_send(
                                                SessionCtrlPayload {
                                                    action: "switch_monitor".into(),
                                                    monitor_index: m.index as i32,
                                                    path: None,
                                                },
                                            );
                                        }
                                    }
                                });
                        }
                    });
                });
            });
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(texture) = &self.texture {
                let available = ui.available_size();
                let tex_aspect =
                    self.screen_width as f32 / self.screen_height.max(1) as f32;
                let avail_aspect = available.x / available.y.max(1.0);

                let (disp_w, disp_h) = if tex_aspect > avail_aspect {
                    (available.x, available.x / tex_aspect)
                } else {
                    (available.y * tex_aspect, available.y)
                };

                let offset_x = (available.x - disp_w) / 2.0;
                let offset_y = (available.y - disp_h) / 2.0;
                let image_rect = egui::Rect::from_min_size(
                    ui.min_rect().min + egui::vec2(offset_x, offset_y),
                    egui::vec2(disp_w, disp_h),
                );

                let response =
                    ui.allocate_rect(image_rect, egui::Sense::click_and_drag());

                let uv = egui::Rect::from_min_max(
                    egui::pos2(0.0, 0.0),
                    egui::pos2(1.0, 1.0),
                );
                ui.painter()
                    .image(texture.id(), image_rect, uv, egui::Color32::WHITE);

                self.handle_mouse_input(&response, image_rect);
                self.handle_keyboard_input(ui);
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        egui::RichText::new("Waiting for video frames...")
                            .size(18.0)
                            .color(egui::Color32::GRAY),
                    );
                });
            }
        });

        if self.is_fullscreen {
            #[allow(deprecated)]
            let screen_rect = ctx.screen_rect();
            let overlay_x = (screen_rect.width() - 280.0) / 2.0;
            egui::Area::new(egui::Id::new("fullscreen_exit_overlay"))
                .fixed_pos(egui::pos2(overlay_x.max(8.0), 12.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_black_alpha(180))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(16, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}x{} | {:.0} FPS",
                                        self.screen_width, self.screen_height, self.display_fps
                                    ))
                                    .color(egui::Color32::WHITE)
                                    .size(13.0),
                                );
                                ui.separator();
                                if ui
                                    .button(
                                        egui::RichText::new("退出全屏 (F11)")
                                            .color(egui::Color32::WHITE)
                                            .size(13.0),
                                    )
                                    .clicked()
                                {
                                    self.is_fullscreen = false;
                                    self.fullscreen_requested = true;
                                }
                            });
                        });
                });
        }

        if self.show_download_dialog {
            self.render_download_dialog(ctx);
        }

        if self.connected.load(Ordering::Relaxed) {
            if self.decoded_frame.version() != self.last_decoded_version {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(8));
            }
        }
    }

    fn try_update_texture(&mut self, ctx: &egui::Context) {
        let ver = self.decoded_frame.version();
        if ver == self.last_decoded_version {
            self.update_fps_counter();
            return;
        }

        if let Some(decoded) = self.decoded_frame.take() {
            self.last_decoded_version = ver;
            self.screen_width = decoded.width;
            self.screen_height = decoded.height;

            let tex_opts = if self.use_nearest_filter {
                egui::TextureOptions::NEAREST
            } else {
                egui::TextureOptions::LINEAR
            };
            match &mut self.texture {
                Some(tex) => tex.set(decoded.image, tex_opts),
                None => {
                    self.texture = Some(ctx.load_texture(
                        "remote_screen",
                        decoded.image,
                        tex_opts,
                    ));
                }
            }

            self.frame_count += 1;
        }

        self.update_fps_counter();
    }

    fn update_fps_counter(&mut self) {
        let elapsed = self.last_fps_time.elapsed().as_secs_f32();
        if elapsed >= 1.0 {
            self.display_fps = self.frame_count as f32 / elapsed;
            self.frame_count = 0;
            self.last_fps_time = Instant::now();
        }
    }

    fn handle_mouse_input(&mut self, response: &egui::Response, image_rect: egui::Rect) {
        if image_rect.width() <= 1.0 || image_rect.height() <= 1.0 {
            return;
        }

        let now_us = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as i64;

        let pointer_pos = response.ctx.input(|i| i.pointer.hover_pos());
        let in_rect = pointer_pos
            .map(|p| image_rect.contains(p))
            .unwrap_or(false);

        let any_down = response.ctx.input(|i| i.pointer.any_down());

        if let Some(pos) = pointer_pos {
            if in_rect {
                let norm_x =
                    ((pos.x - image_rect.min.x) / image_rect.width()).clamp(0.0, 1.0);
                let norm_y =
                    ((pos.y - image_rect.min.y) / image_rect.height()).clamp(0.0, 1.0);

                let dx = (norm_x - self.last_mouse_pos.0).abs();
                let dy = (norm_y - self.last_mouse_pos.1).abs();
                let moved = dx > 0.001 || dy > 0.001;
                let elapsed = self.last_mouse_send.elapsed();
                let throttle_ms = if any_down { 8 } else { 16 };

                if moved && elapsed >= Duration::from_millis(throttle_ms) {
                    self.last_mouse_pos = (norm_x, norm_y);
                    self.last_mouse_send = Instant::now();
                    if self.input_tx.try_send(InputEvent {
                        event_type: InputEventType::MouseMove,
                        timestamp_us: now_us,
                        mouse_x: norm_x,
                        mouse_y: norm_y,
                        button: 0,
                        button_down: any_down,
                        scroll_dx: 0,
                        scroll_dy: 0,
                        scancode: 0,
                        modifiers: 0,
                    }).is_err() {
                        self.input_drop_count += 1;
                    }
                }
            }
        }

        response.ctx.input(|i| {
            for event in &i.events {
                match event {
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } => {
                        if !image_rect.contains(*pos) {
                            continue;
                        }
                        let norm_x =
                            ((pos.x - image_rect.min.x) / image_rect.width()).clamp(0.0, 1.0);
                        let norm_y =
                            ((pos.y - image_rect.min.y) / image_rect.height()).clamp(0.0, 1.0);

                        let btn = match button {
                            egui::PointerButton::Primary => 0u8,
                            egui::PointerButton::Secondary => 2u8,
                            egui::PointerButton::Middle => 1u8,
                            _ => 0u8,
                        };
                        self.send_mouse_button(norm_x, norm_y, btn, *pressed, now_us);
                    }
                    _ => {}
                }
            }
        });

        let scroll = response.ctx.input(|i| i.smooth_scroll_delta);
        if in_rect && (scroll.y.abs() > 0.1 || scroll.x.abs() > 0.1)
            && self.last_mouse_send.elapsed() >= Duration::from_millis(8)
        {
            if self.input_tx.try_send(InputEvent {
                event_type: InputEventType::MouseScroll,
                timestamp_us: now_us,
                mouse_x: 0.0,
                mouse_y: 0.0,
                button: 0,
                button_down: false,
                scroll_dx: (scroll.x / 10.0).clamp(i16::MIN as f32, i16::MAX as f32) as i16,
                scroll_dy: (scroll.y / 10.0).clamp(i16::MIN as f32, i16::MAX as f32) as i16,
                scancode: 0,
                modifiers: 0,
            }).is_err() {
                self.input_drop_count += 1;
            }
        }
    }

    fn send_mouse_button(&self, x: f32, y: f32, button: u8, down: bool, ts: i64) {
        if let Err(e) = self.input_tx.try_send(InputEvent {
            event_type: InputEventType::MouseButton,
            timestamp_us: ts,
            mouse_x: x,
            mouse_y: y,
            button,
            button_down: down,
            scroll_dx: 0,
            scroll_dy: 0,
            scancode: 0,
            modifiers: 0,
        }) {
            tracing::warn!("Mouse button event dropped (btn={}, down={}): {}", button, down, e);
        }
    }

    fn handle_keyboard_input(&mut self, ui: &egui::Ui) {
        let now_us = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as i64;

        ui.input(|input| {
            for event in &input.events {
                match event {
                    egui::Event::Key {
                        key,
                        pressed,
                        modifiers,
                        ..
                    } => {
                        if *key == egui::Key::F11 {
                            continue;
                        }
                        let mod_bits = modifiers_to_bits(modifiers);

                        if let Some(scancode) = egui_key_to_scancode(key) {
                            if self.input_tx.try_send(InputEvent {
                                event_type: if *pressed {
                                    InputEventType::KeyDown
                                } else {
                                    InputEventType::KeyUp
                                },
                                timestamp_us: now_us,
                                mouse_x: 0.0,
                                mouse_y: 0.0,
                                button: 0,
                                button_down: false,
                                scroll_dx: 0,
                                scroll_dy: 0,
                                scancode,
                                modifiers: mod_bits,
                            }).is_err() {
                                self.input_drop_count += 1;
                            }
                        }
                    }
                    egui::Event::Text(text) => {
                        for ch in text.chars() {
                            if ch.is_control() || ch.is_ascii() {
                                continue;
                            }
                            if self.input_tx.try_send(InputEvent {
                                event_type: InputEventType::KeyDown,
                                timestamp_us: now_us,
                                mouse_x: 0.0,
                                mouse_y: 0.0,
                                button: 0,
                                button_down: false,
                                scroll_dx: 0,
                                scroll_dy: 0,
                                scancode: ch as u32 | 0x10000,
                                modifiers: 0,
                            }).is_err() {
                                self.input_drop_count += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
        });
    }

    fn check_clipboard(&mut self) {
        if self.last_clipboard_check.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last_clipboard_check = Instant::now();

        if !self.connected.load(Ordering::Relaxed) {
            return;
        }

        if let Some(text) = self.clipboard.has_changed() {
            if let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) = self.clipboard_tx.try_send(text) {
                tracing::warn!("Clipboard sync channel full, will retry next cycle");
            }
        }
    }

    fn render_download_dialog(&mut self, ctx: &egui::Context) {
        let mut open = self.show_download_dialog;
        egui::Window::new("Receive File from Remote")
            .open(&mut open)
            .resizable(false)
            .default_width(400.0)
            .show(ctx, |ui| {
                ui.label("Enter the remote file path:");
                ui.add_space(4.0);
                if self.download_path.len() > 512 {
                    self.download_path.truncate(512);
                }
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.download_path)
                        .desired_width(360.0)
                        .hint_text("/path/to/file on remote host"),
                );

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let can_download = !self.download_path.trim().is_empty();
                    if ui.add_enabled(can_download, egui::Button::new("Download")).clicked()
                        || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && can_download)
                    {
                        let path = self.download_path.trim().to_string();
                        if self.session_ctrl_tx.try_send(SessionCtrlPayload {
                            action: "download_file".into(),
                            monitor_index: 0,
                            path: Some(path),
                        }).is_err() {
                            tracing::warn!("Session ctrl queue full for download request");
                        }
                        self.download_path.clear();
                        self.show_download_dialog = false;
                    }
                    if ui.button("Cancel").clicked() {
                        self.show_download_dialog = false;
                    }
                });
            });
        self.show_download_dialog = open;
    }
}

fn modifiers_to_bits(m: &egui::Modifiers) -> u16 {
    let mut bits: u16 = 0;
    if m.shift {
        bits |= 1;
    }
    if m.ctrl {
        bits |= 2;
    }
    if m.alt {
        bits |= 4;
    }
    if m.command {
        bits |= 8;
    }
    bits
}

fn egui_key_to_scancode(key: &egui::Key) -> Option<u32> {
    use egui::Key;
    match key {
        Key::Escape => Some(1),
        Key::Backspace => Some(14),
        Key::Tab => Some(15),
        Key::Enter => Some(28),
        Key::Space => Some(57),
        Key::OpenBracket => Some(26),
        Key::CloseBracket => Some(27),
        Key::Semicolon => Some(39),
        Key::Backslash => Some(43),
        Key::Comma => Some(51),
        Key::Period => Some(52),
        Key::Slash => Some(53),
        Key::Backtick => Some(41),
        Key::Minus => Some(12),
        Key::Equals => Some(13),
        Key::Home => Some(71),
        Key::ArrowUp => Some(72),
        Key::PageUp => Some(73),
        Key::ArrowLeft => Some(75),
        Key::ArrowRight => Some(77),
        Key::End => Some(79),
        Key::ArrowDown => Some(80),
        Key::PageDown => Some(81),
        Key::Insert => Some(82),
        Key::Delete => Some(83),
        Key::F1 => Some(59),
        Key::F2 => Some(60),
        Key::F3 => Some(61),
        Key::F4 => Some(62),
        Key::F5 => Some(63),
        Key::F6 => Some(64),
        Key::F7 => Some(65),
        Key::F8 => Some(66),
        Key::F9 => Some(67),
        Key::F10 => Some(68),
        Key::F11 => Some(87),
        Key::F12 => Some(88),
        Key::F13 => Some(100),
        Key::F14 => Some(101),
        Key::F15 => Some(102),
        Key::F16 => Some(103),
        Key::F17 => Some(104),
        Key::F18 => Some(105),
        Key::F19 => Some(106),
        Key::F20 => Some(107),
        Key::A => Some(30),
        Key::B => Some(48),
        Key::C => Some(46),
        Key::D => Some(32),
        Key::E => Some(18),
        Key::F => Some(33),
        Key::G => Some(34),
        Key::H => Some(35),
        Key::I => Some(23),
        Key::J => Some(36),
        Key::K => Some(37),
        Key::L => Some(38),
        Key::M => Some(50),
        Key::N => Some(49),
        Key::O => Some(24),
        Key::P => Some(25),
        Key::Q => Some(16),
        Key::R => Some(19),
        Key::S => Some(31),
        Key::T => Some(20),
        Key::U => Some(22),
        Key::V => Some(47),
        Key::W => Some(17),
        Key::X => Some(45),
        Key::Y => Some(21),
        Key::Z => Some(44),
        Key::Num0 => Some(11),
        Key::Num1 => Some(2),
        Key::Num2 => Some(3),
        Key::Num3 => Some(4),
        Key::Num4 => Some(5),
        Key::Num5 => Some(6),
        Key::Num6 => Some(7),
        Key::Num7 => Some(8),
        Key::Num8 => Some(9),
        Key::Num9 => Some(10),
        _ => None,
    }
}
