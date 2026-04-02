use crate::core::capture::ScreenCapturer;
use crate::core::file_transfer::{FileAckPayload, FileChunkPayload, FileHeaderPayload, FileReceiver};
use crate::core::input::InputInjector;
use crate::core::types::InputEvent;
use crate::net::session::{
    CapabilityPayload, MonitorInfoPayload, SessionCtrlPayload, SessionEvent, SessionProtocol,
};
use crate::net::tcp_transport::{TcpServer, TcpTransport};
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn};

pub struct HostService {
    port: u16,
    password: String,
    device_name: String,
    running: Arc<AtomicBool>,
    active_sessions: Arc<std::sync::atomic::AtomicU32>,
    capture_fps: u32,
    monitor_index: i32,
}

impl HostService {
    pub fn new(
        port: u16,
        password: &str,
        device_name: &str,
        capture_fps: u32,
        monitor_index: i32,
    ) -> Self {
        Self {
            port,
            password: password.to_string(),
            device_name: device_name.to_string(),
            running: Arc::new(AtomicBool::new(false)),
            active_sessions: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            capture_fps,
            monitor_index,
        }
    }

    #[allow(dead_code)]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub async fn start(&self) -> Result<()> {
        if self.running.load(Ordering::Acquire) {
            return Ok(());
        }
        self.running.store(true, Ordering::Release);

        let server = TcpServer::bind(self.port).await?;
        info!("Host service started on port {}", self.port);

        let running = self.running.clone();
        let password = self.password.clone();
        let device_name = self.device_name.clone();
        let capture_fps = self.capture_fps;
        let monitor_index = self.monitor_index;
        let active_sessions = self.active_sessions.clone();

        let conn_semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_CONNECTIONS));

        tokio::spawn(async move {
            while running.load(Ordering::Acquire) {
                match server.accept().await {
                    Ok(transport) => {
                        let permit = match conn_semaphore.clone().try_acquire_owned() {
                            Ok(p) => p,
                            Err(_) => {
                                warn!("Connection rejected: max concurrent connections ({}) reached", MAX_CONCURRENT_CONNECTIONS);
                                tokio::spawn(async move {
                                    let session = crate::net::session::SessionProtocol::new(transport);
                                    let _ = session.send_disconnect().await;
                                });
                                continue;
                            }
                        };
                        let server_running = running.clone();
                        let pw = password.clone();
                        let dn = device_name.clone();
                        let sessions = active_sessions.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            if let Err(e) = Self::handle_client(
                                transport,
                                &pw,
                                &dn,
                                capture_fps,
                                monitor_index,
                                server_running,
                                sessions,
                            )
                            .await
                            {
                                warn!("Client session error: {}", e);
                            }
                        });
                    }
                    Err(e) => {
                        if running.load(Ordering::Acquire) {
                            error!("Accept error: {}", e);
                        }
                    }
                }
            }
        });

        Ok(())
    }

    async fn handle_client(
        transport: TcpTransport,
        password: &str,
        device_name: &str,
        capture_fps: u32,
        monitor_index: i32,
        server_running: Arc<AtomicBool>,
        active_sessions: Arc<std::sync::atomic::AtomicU32>,
    ) -> Result<()> {
        let client_running = Arc::new(AtomicBool::new(true));

        let session = SessionProtocol::new(transport);

        let client_info = session.handshake_as_server(device_name).await?;
        info!("Client connected: {}", client_info.device_name);

        let auth_ok = session.authenticate_as_server(password).await?;
        if !auth_ok {
            warn!("Authentication failed for {}", client_info.device_name);
            tokio::time::sleep(Duration::from_secs(2)).await;
            session.send_disconnect().await?;
            return Ok(());
        }

        let prev = active_sessions.fetch_add(1, Ordering::SeqCst);
        if prev >= 1 {
            active_sessions.fetch_sub(1, Ordering::SeqCst);
            warn!(
                "Rejected {}: another session is already active",
                client_info.device_name
            );
            session.send_disconnect().await?;
            return Ok(());
        }

        struct SessionGuard(Arc<std::sync::atomic::AtomicU32>);
        impl Drop for SessionGuard {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let _session_guard = SessionGuard(active_sessions);

        let monitors = ScreenCapturer::list_monitors();
        let (w, h) = monitors
            .get(monitor_index.max(0) as usize)
            .map(|m| (m.1, m.2))
            .unwrap_or((1920, 1080));

        let monitor_list: Vec<MonitorInfoPayload> = monitors
            .iter()
            .map(|(idx, mw, mh)| MonitorInfoPayload {
                index: *idx,
                width: *mw,
                height: *mh,
            })
            .collect();

        let local_cap = CapabilityPayload {
            screen_width: w,
            screen_height: h,
            preferred_codec: "jpeg".into(),
            max_fps: capture_fps,
            supports_clipboard: true,
            supports_file_transfer: true,
            monitors: monitor_list,
        };

        let remote_cap = session
            .exchange_capabilities_as_server(&local_cap)
            .await?;

        let negotiated_fps = if remote_cap.max_fps > 0 && remote_cap.max_fps < capture_fps {
            info!(
                "Negotiated FPS: {} (client requested {}, server max {})",
                remote_cap.max_fps, remote_cap.max_fps, capture_fps
            );
            remote_cap.max_fps
        } else {
            capture_fps
        }
        .clamp(1, 240);

        let (max_send_w, max_send_h) = if remote_cap.screen_width > 0 && remote_cap.screen_height > 0 {
            let cw = remote_cap.screen_width.min(MAX_SEND_WIDTH);
            let ch = remote_cap.screen_height.min(MAX_SEND_HEIGHT);
            info!("Client requested max resolution: {}x{}, using {}x{}", remote_cap.screen_width, remote_cap.screen_height, cw, ch);
            (cw, ch)
        } else {
            info!("Client did not specify max resolution, using server default {}x{}", MAX_SEND_WIDTH, MAX_SEND_HEIGHT);
            (MAX_SEND_WIDTH, MAX_SEND_HEIGHT)
        };

        let mut input_injector = InputInjector::new();
        let input_init_ok = match input_injector.initialize(w, h) {
            Ok(()) => true,
            Err(e) => {
                warn!("Input injector init failed: {}", e);
                let ctrl = SessionCtrlPayload {
                    action: "warning".into(),
                    monitor_index: 0,
                    path: Some(format!("Remote input unavailable: {}", e)),
                };
                if let Ok(json) = serde_json::to_vec(&ctrl) {
                    let _ = session.send_session_ctrl(&json).await;
                }
                false
            }
        };
        let _ = input_init_ok;

        let session = Arc::new(session);
        let frame_interval = Duration::from_millis(1000 / negotiated_fps as u64);

        let shared_monitor = Arc::new(std::sync::atomic::AtomicI32::new(monitor_index));
        let shared_width = Arc::new(std::sync::atomic::AtomicU32::new(w));
        let shared_height = Arc::new(std::sync::atomic::AtomicU32::new(h));

        let (frame_tx, mut frame_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(CHANNEL_SIZE);

        let session_send = session.clone();
        let send_running = client_running.clone();
        let send_server_running = server_running.clone();
        let mut video_send_task = tokio::spawn(async move {
            while send_running.load(Ordering::Relaxed)
                && send_server_running.load(Ordering::Relaxed)
            {
                match frame_rx.recv().await {
                    Some(data) => {
                        if session_send.send_video_frame(&data).await.is_err() {
                            warn!("Video send error, stopping");
                            break;
                        }
                    }
                    None => break,
                }
            }
        });

        let capture_running = client_running.clone();
        let capture_server_running = server_running.clone();
        let capture_monitor = shared_monitor.clone();
        let capture_width = shared_width.clone();
        let capture_height = shared_height.clone();
        let cap_max_w = max_send_w;
        let cap_max_h = max_send_h;
        let capture_task = std::thread::spawn(move || {
            let mut capturer = ScreenCapturer::new();
            let mut current_monitor = monitor_index;
            if let Err(e) = capturer.initialize(current_monitor) {
                tracing::error!("Capturer init failed in thread: {}", e);
                return;
            }
            let mut rgb_buf: Vec<u8> = Vec::new();
            let mut jpeg_buf: Vec<u8> = Vec::new();
            let mut cap_buf: Vec<u8> = Vec::with_capacity(
                cap_max_w as usize * cap_max_h as usize * 4,
            );
            let mut scale_buf: Vec<u8> = Vec::new();
            let mut frame_count: u64 = 0;
            let mut capture_fail_count: u64 = 0;
            let mut drop_count: u64 = 0;
            let mut sent_count: u64 = 0;
            let mut skip_frames: u32 = 0;
            let stats_interval = std::time::Duration::from_secs(5);
            let mut last_stats = std::time::Instant::now();
            let mut last_stats_sent: u64 = 0;
            let mut jpeg_quality: i32 = QUALITY_INIT;
            let mut adaptive_interval = frame_interval;
            let max_interval = Duration::from_millis(200);
            let mut consecutive_drops: u32 = 0;
            while capture_running.load(Ordering::Relaxed)
                && capture_server_running.load(Ordering::Relaxed)
            {
                let loop_start = std::time::Instant::now();

                let requested_monitor = capture_monitor.load(Ordering::Relaxed);
                if requested_monitor != current_monitor {
                    info!("Switching to monitor {}", requested_monitor);
                    let mut new_capturer = ScreenCapturer::new();
                    if let Err(e) = new_capturer.initialize(requested_monitor) {
                        warn!("Monitor switch failed: {}", e);
                        capture_monitor.store(current_monitor, Ordering::Relaxed);
                    } else {
                        let (nw, nh) = new_capturer.resolution();
                        capturer = new_capturer;
                        current_monitor = requested_monitor;
                        capture_width.store(nw, Ordering::Relaxed);
                        capture_height.store(nh, Ordering::Relaxed);
                        info!("Monitor switched: {}x{}", nw, nh);
                    }
                }

                let cap_result = capturer.capture_into(&mut cap_buf);

                if let Some((fw, fh, stride)) = cap_result {
                    frame_count += 1;

                    if skip_frames > 0 {
                        skip_frames -= 1;
                        let work_time = loop_start.elapsed();
                        if work_time < adaptive_interval {
                            std::thread::sleep(adaptive_interval - work_time);
                        }
                        continue;
                    }

                    let tight_stride = fw as usize * 4;
                    let src_stride = stride;

                    let (enc_data, enc_w, enc_h, enc_stride) =
                        if fw > cap_max_w || fh > cap_max_h {
                            let scale_x = cap_max_w as f64 / fw as f64;
                            let scale_y = cap_max_h as f64 / fh as f64;
                            let scale = scale_x.min(scale_y);
                            let dw = (fw as f64 * scale) as u32;
                            let dh = (fh as f64 * scale) as u32;
                            downscale_bgra(&cap_buf, fw, fh, src_stride, dw, dh, &mut scale_buf);
                            let ds = dw as usize * 4;
                            (&scale_buf[..], dw, dh, ds)
                        } else if src_stride != tight_stride {
                            if !strip_stride(&cap_buf, fw, fh, src_stride, &mut scale_buf) {
                                continue;
                            }
                            (&scale_buf[..], fw, fh, tight_stride)
                        } else {
                            (&cap_buf[..], fw, fh, tight_stride)
                        };

                    if !encode_bgra_to_jpeg(
                        enc_data, enc_w, enc_h, enc_stride, jpeg_quality as u8, &mut rgb_buf, &mut jpeg_buf,
                    ) {
                        warn!("JPEG encode failed, skipping frame");
                        continue;
                    }
                    let encoded_size = jpeg_buf.len();

                    let frame_data = std::mem::take(&mut jpeg_buf);
                    match frame_tx.try_send(frame_data) {
                        Ok(()) => {
                            sent_count += 1;
                            if consecutive_drops > 0 {
                                consecutive_drops = 0;
                            }
                            if adaptive_interval > frame_interval {
                                adaptive_interval = adaptive_interval
                                    .saturating_sub(Duration::from_millis(5))
                                    .max(frame_interval);
                            }
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Full(returned)) => {
                            jpeg_buf = returned;
                            jpeg_buf.clear();
                            drop_count += 1;
                            consecutive_drops += 1;
                            jpeg_quality = (jpeg_quality - 5).max(QUALITY_MIN);
                            skip_frames = 1;
                            if consecutive_drops >= 3 {
                                adaptive_interval = (adaptive_interval + Duration::from_millis(10))
                                    .min(max_interval);
                            }
                        }
                        Err(_) => {
                            break;
                        }
                    }

                    if encoded_size > TARGET_FRAME_SIZE {
                        jpeg_quality = (jpeg_quality - 1).max(QUALITY_MIN);
                    } else if encoded_size < TARGET_FRAME_SIZE * 6 / 10
                        && jpeg_quality < QUALITY_MAX
                    {
                        jpeg_quality = (jpeg_quality + 1).min(QUALITY_MAX);
                    }

                    if frame_count <= 5 || frame_count % 300 == 0 {
                        info!(
                            "Frame #{}: {}x{}->{}x{}, {}KB, q={}",
                            frame_count, fw, fh, enc_w, enc_h,
                            encoded_size / 1024, jpeg_quality
                        );
                    }
                } else {
                    capture_fail_count += 1;
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }

                if last_stats.elapsed() >= stats_interval {
                    let fps = (sent_count - last_stats_sent) as f64
                        / last_stats.elapsed().as_secs_f64();
                    info!(
                        "Stats: sent={}, fps={:.1}, q={}, drop={}, skip={}, fail={}",
                        sent_count, fps, jpeg_quality, drop_count,
                        frame_count - sent_count - drop_count, capture_fail_count
                    );
                    last_stats_sent = sent_count;
                    last_stats = std::time::Instant::now();
                }

                let work_time = loop_start.elapsed();
                if work_time < adaptive_interval {
                    std::thread::sleep(adaptive_interval - work_time);
                }
            }
            info!(
                "Capture ended: captured={}, sent={}, drop={}, fail={}",
                frame_count, sent_count, drop_count, capture_fail_count
            );
        });

        let session_recv = session.clone();
        let recv_running = client_running.clone();
        let recv_server_running = server_running.clone();
        let recv_monitor = shared_monitor.clone();
        let recv_width = shared_width.clone();
        let recv_height = shared_height.clone();
        let mut recv_task = tokio::spawn(async move {
            let mut file_receiver: Option<FileReceiver> = None;
            let save_dir = dirs::download_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join("lcn-received");
            let mut recv_clipboard = crate::core::clipboard::ClipboardSync::new();
            let mut current_w = w;
            let mut current_h = h;

            while recv_running.load(Ordering::Relaxed)
                && recv_server_running.load(Ordering::Relaxed)
            {
                let new_w = recv_width.load(Ordering::Relaxed);
                let new_h = recv_height.load(Ordering::Relaxed);
                if new_w != current_w || new_h != current_h {
                    current_w = new_w;
                    current_h = new_h;
                    input_injector.update_screen_size(current_w, current_h);
                    let ctrl = SessionCtrlPayload {
                        action: "resolution_changed".into(),
                        monitor_index: recv_monitor.load(Ordering::Relaxed),
                        path: Some(format!("{{\"width\":{},\"height\":{}}}", current_w, current_h)),
                    };
                    if let Ok(json) = serde_json::to_vec(&ctrl) {
                        let _ = session_recv.send_session_ctrl(&json).await;
                    }
                    info!("Input injector updated to {}x{}", current_w, current_h);
                }

                match session_recv.recv_event().await {
                    Ok(SessionEvent::InputEvent(data)) => {
                        match serde_json::from_slice::<InputEvent>(&data) {
                            Ok(event) => input_injector.inject(&event),
                            Err(e) => tracing::debug!("Failed to parse InputEvent: {}", e),
                        }
                    }
                    Ok(SessionEvent::Clipboard(text)) => {
                        let _ = recv_clipboard.set_text(&text);
                    }
                    Ok(SessionEvent::SessionCtrl(data)) => {
                        if let Ok(ctrl) = serde_json::from_slice::<SessionCtrlPayload>(&data) {
                            match ctrl.action.as_str() {
                                "switch_monitor" => {
                                    info!("Client requested monitor switch to {}", ctrl.monitor_index);
                                    recv_monitor.store(ctrl.monitor_index, Ordering::Relaxed);
                                }
                                "download_file" => {
                                    if let Some(ref path_str) = ctrl.path {
                                        let share_root_raw = dirs::download_dir()
                                            .or_else(|| dirs::home_dir())
                                            .unwrap_or_else(|| std::path::PathBuf::from("/"));
                                        let share_root = share_root_raw.canonicalize()
                                            .unwrap_or(share_root_raw);
                                        info!("File download request: {:?} (share root: {:?})", path_str, share_root);
                                        let raw_path = std::path::Path::new(path_str);
                                        let path = if raw_path.is_relative() {
                                            share_root.join(raw_path)
                                        } else {
                                            raw_path.to_path_buf()
                                        };
                                        let safe = match path.canonicalize() {
                                            Ok(canonical) => canonical.starts_with(&share_root),
                                            Err(_) => false,
                                        };
                                        if !safe {
                                            warn!("Download rejected: path {:?} outside share root {:?}", path_str, share_root);
                                        } else if !path.is_file() {
                                            warn!("Requested file not found: {}", path_str);
                                        } else if path.is_file() {
                                            if let Ok(sender) = crate::core::file_transfer::FileSender::from_path(&path) {
                                                let header = sender.header();
                                                info!("Sending file to client: {} ({} bytes)", header.file_name, sender.file_size);
                                                let header_json = match serde_json::to_vec(&header) {
                                                    Ok(j) => j,
                                                    Err(e) => {
                                                        warn!("File header serialize failed: {}", e);
                                                        continue;
                                                    }
                                                };
                                                if let Err(e) = session_recv.send_file_header(&header_json).await {
                                                    warn!("send_file_header failed: {}", e);
                                                    continue;
                                                }
                                                let mut send_aborted = false;
                                                for i in 0..sender.chunk_count {
                                                    if let Some(chunk) = sender.chunk(i) {
                                                        let chunk_json = match serde_json::to_vec(&chunk) {
                                                            Ok(j) => j,
                                                            Err(e) => {
                                                                warn!("File chunk serialize failed: {}", e);
                                                                send_aborted = true;
                                                                break;
                                                            }
                                                        };
                                                        if let Err(e) = session_recv.send_file_chunk(&chunk_json).await {
                                                            warn!("send_file_chunk failed: {}", e);
                                                            send_aborted = true;
                                                            break;
                                                        }
                                                    }
                                                }
                                                if send_aborted {
                                                    continue;
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(SessionEvent::FileHeader(data)) => {
                        match serde_json::from_slice::<FileHeaderPayload>(&data) {
                            Ok(header) => {
                                info!(
                                    "Receiving file: {} ({} bytes, {} chunks)",
                                    header.file_name, header.file_size, header.chunk_count
                                );
                                if header.file_size > crate::core::file_transfer::MAX_FILE_SIZE {
                                    warn!("File too large, rejecting: {} bytes", header.file_size);
                                    let ack = FileAckPayload {
                                        file_id: header.file_id.clone(),
                                        accepted: false,
                                        chunks_received: 0,
                                        error: format!("File too large: {} bytes (max {} bytes)", header.file_size, crate::core::file_transfer::MAX_FILE_SIZE),
                                    };
                                    if let Ok(ack_json) = serde_json::to_vec(&ack) {
                                        let _ = session_recv.send_file_ack(&ack_json).await;
                                    }
                                } else {
                                    let ack = FileAckPayload {
                                        file_id: header.file_id.clone(),
                                        accepted: true,
                                        chunks_received: 0,
                                        error: String::new(),
                                    };
                                    if let Ok(ack_json) = serde_json::to_vec(&ack) {
                                        let _ = session_recv.send_file_ack(&ack_json).await;
                                    }
                                    if header.file_size == 0 {
                                        let receiver = FileReceiver::new(&header, save_dir.clone());
                                        match receiver.save() {
                                            Ok(path) => info!("Empty file saved: {:?}", path),
                                            Err(e) => warn!("Failed to save empty file: {}", e),
                                        }
                                    } else {
                                        file_receiver = Some(FileReceiver::new(&header, save_dir.clone()));
                                    }
                                }
                            }
                            Err(e) => warn!("Failed to parse FileHeader: {}", e),
                        }
                    }
                    Ok(SessionEvent::FileChunk(data)) => {
                        match serde_json::from_slice::<FileChunkPayload>(&data) {
                            Ok(chunk) => {
                                if let Some(ref mut receiver) = file_receiver {
                                    let complete = receiver.receive_chunk(&chunk);
                                    if complete {
                                        match receiver.save() {
                                            Ok(path) => {
                                                info!("File saved: {:?}", path);
                                                let ack = FileAckPayload {
                                                    file_id: receiver.file_id.clone(),
                                                    accepted: true,
                                                    chunks_received: receiver.chunks_received,
                                                    error: String::new(),
                                                };
                                                if let Ok(ack_json) = serde_json::to_vec(&ack) {
                                                    let _ = session_recv.send_file_ack(&ack_json).await;
                                                }
                                            }
                                            Err(e) => {
                                                warn!("File save error: {}", e);
                                                let ack = FileAckPayload {
                                                    file_id: receiver.file_id.clone(),
                                                    accepted: false,
                                                    chunks_received: receiver.chunks_received,
                                                    error: e.to_string(),
                                                };
                                                if let Ok(ack_json) = serde_json::to_vec(&ack) {
                                                    let _ = session_recv.send_file_ack(&ack_json).await;
                                                }
                                            }
                                        }
                                        file_receiver = None;
                                    }
                                }
                            }
                            Err(e) => {
                                warn!("Failed to parse FileChunk: {}", e);
                                if let Some(ref receiver) = file_receiver {
                                    let ack = FileAckPayload {
                                        file_id: receiver.file_id.clone(),
                                        accepted: false,
                                        chunks_received: receiver.chunks_received,
                                        error: format!("Malformed chunk: {}", e),
                                    };
                                    if let Ok(ack_json) = serde_json::to_vec(&ack) {
                                        let _ = session_recv.send_file_ack(&ack_json).await;
                                    }
                                }
                                file_receiver = None;
                            }
                        }
                    }
                    Ok(SessionEvent::Heartbeat) => {}
                    Ok(SessionEvent::VideoKeyframeReq) => {
                        tracing::debug!("Client requested keyframe (not yet implemented)");
                    }
                    Ok(SessionEvent::Disconnect) => {
                        info!("Client disconnected");
                        break;
                    }
                    Err(e) => {
                        warn!("Recv error: {}", e);
                        break;
                    }
                    Ok(other) => {
                        tracing::debug!("Unhandled session event: {:?}", std::mem::discriminant(&other));
                    }
                }
            }
        });

        let heartbeat_session = session.clone();
        let hb_running = client_running.clone();
        let hb_server_running = server_running.clone();
        let mut heartbeat_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(5));
            while hb_running.load(Ordering::Relaxed)
                && hb_server_running.load(Ordering::Relaxed)
            {
                interval.tick().await;
                if heartbeat_session.send_heartbeat().await.is_err() {
                    break;
                }
            }
        });

        let clip_session = session.clone();
        let clip_running = client_running.clone();
        let clip_server_running = server_running.clone();
        let mut clipboard_push_task = tokio::spawn(async move {
            let mut clipboard = crate::core::clipboard::ClipboardSync::new();
            let mut interval = tokio::time::interval(Duration::from_millis(500));
            while clip_running.load(Ordering::Relaxed)
                && clip_server_running.load(Ordering::Relaxed)
            {
                interval.tick().await;
                if let Some(text) = clipboard.has_changed() {
                    if let Err(e) = clip_session.send_clipboard(&text).await {
                        warn!("Clipboard push error: {}", e);
                        break;
                    }
                }
            }
        });

        tokio::select! {
            _ = &mut recv_task => {},
            _ = &mut heartbeat_task => {},
            _ = &mut clipboard_push_task => {},
            _ = &mut video_send_task => {},
        }

        client_running.store(false, Ordering::Release);

        recv_task.abort();
        heartbeat_task.abort();
        clipboard_push_task.abort();
        video_send_task.abort();

        let _ = session.send_disconnect().await;
        match tokio::task::spawn_blocking(move || capture_task.join()).await {
            Ok(Err(e)) => warn!("Capture thread panicked: {:?}", e),
            Err(e) => warn!("spawn_blocking for capture join failed: {}", e),
            Ok(Ok(())) => {}
        }

        info!(
            "Client session ended: {} ({})",
            client_info.device_name, client_info.os
        );
        Ok(())
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        info!("Host service stopped");
    }
}

const MAX_CONCURRENT_CONNECTIONS: usize = 8;
const MAX_SEND_WIDTH: u32 = 2560;
const MAX_SEND_HEIGHT: u32 = 1440;
const TARGET_FRAME_SIZE: usize = 400 * 1024;
const QUALITY_MIN: i32 = 30;
const QUALITY_MAX: i32 = 80;
const QUALITY_INIT: i32 = 60;
const CHANNEL_SIZE: usize = 8;

fn strip_stride(
    src: &[u8],
    width: u32,
    height: u32,
    src_stride: usize,
    dst: &mut Vec<u8>,
) -> bool {
    let tight = width as usize * 4;
    let h = height as usize;
    let required = if h > 0 { (h - 1) * src_stride + tight } else { 0 };
    if src.len() < required {
        tracing::warn!("strip_stride: src too small ({} < {}), skipping frame", src.len(), required);
        return false;
    }
    dst.resize(tight * h, 0);
    for y in 0..h {
        let s = y * src_stride;
        let d = y * tight;
        dst[d..d + tight].copy_from_slice(&src[s..s + tight]);
    }
    true
}

fn downscale_bgra(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    dst_w: u32,
    dst_h: u32,
    dst_buf: &mut Vec<u8>,
) {
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let dst_stride = dw * 4;
    dst_buf.resize(dst_stride * dh, 0);

    let sw = src_w as usize;
    let sh = src_h as usize;

    let x_scale = ((sw - 1) << 16) / dw.max(1);
    let y_scale = ((sh - 1) << 16) / dh.max(1);

    for dy in 0..dh {
        let sy = ((dy * y_scale) >> 16).min(sh - 1);
        let src_row = &src[sy * src_stride..];
        let dst_row = &mut dst_buf[dy * dst_stride..(dy + 1) * dst_stride];

        for dx in 0..dw {
            let sx = ((dx * x_scale) >> 16).min(sw - 1);
            let si = sx * 4;
            let di = dx * 4;
            dst_row[di..di + 4].copy_from_slice(&src_row[si..si + 4]);
        }
    }
}

fn encode_bgra_to_jpeg(
    bgra: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    quality: u8,
    rgb_buf: &mut Vec<u8>,
    jpeg_buf: &mut Vec<u8>,
) -> bool {
    let w = width as usize;
    let h = height as usize;
    let pixel_count = w * h;
    if bgra.len() < h * stride {
        return false;
    }

    let rgb_len = pixel_count * 3;
    rgb_buf.resize(rgb_len, 0);

    let mut di = 0usize;
    for y in 0..h {
        let row_start = y * stride;
        let row = &bgra[row_start..row_start + w * 4];
        let mut si = 0usize;
        let row_end = w * 4;
        while si < row_end {
            rgb_buf[di] = row[si + 2];
            rgb_buf[di + 1] = row[si + 1];
            rgb_buf[di + 2] = row[si];
            di += 3;
            si += 4;
        }
    }

    jpeg_buf.clear();
    jpeg_buf.reserve(pixel_count / 2);
    let encoder = jpeg_encoder::Encoder::new(jpeg_buf, quality);
    encoder
        .encode(rgb_buf, width as u16, height as u16, jpeg_encoder::ColorType::Rgb)
        .is_ok()
}
