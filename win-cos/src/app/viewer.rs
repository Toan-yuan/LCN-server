use crate::core::file_transfer::{FileAckPayload, FileChunkPayload, FileHeaderPayload, FileReceiver, FileSender};
use crate::core::types::InputEvent;
use crate::net::session::*;
use crate::net::tcp_transport::TcpTransport;
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{info, warn};

pub enum ViewerEvent {
    VideoFrame(Vec<u8>),
    Clipboard(String),
    FileProgress { file_name: String, progress: f32 },
    FileReceived { file_name: String, path: String },
    FileError { file_name: String, error: String },
    ResolutionChanged { width: u32, height: u32 },
    Disconnected(String),
}

pub struct ConnectResult {
    pub event_rx: mpsc::Receiver<ViewerEvent>,
    pub input_tx: mpsc::Sender<InputEvent>,
    pub clipboard_tx: mpsc::Sender<String>,
    pub file_tx: mpsc::Sender<std::path::PathBuf>,
    pub session_ctrl_tx: mpsc::Sender<SessionCtrlPayload>,
    pub connected: Arc<AtomicBool>,
    pub server_name: String,
    pub width: u32,
    pub height: u32,
    pub monitors: Vec<MonitorInfoPayload>,
    pub connect_params: ConnectParams,
    pub latest_frame: Arc<LatestFrame>,
}

#[derive(Clone)]
#[allow(dead_code)]
pub struct ConnectParams {
    pub host: String,
    pub port: u16,
    pub password: String,
    pub device_name: String,
}

pub struct LatestFrame {
    data: std::sync::Mutex<Option<Vec<u8>>>,
    version: std::sync::atomic::AtomicU64,
}

impl LatestFrame {
    pub fn new() -> Self {
        Self {
            data: std::sync::Mutex::new(None),
            version: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn store(&self, frame: Vec<u8>) {
        if let Ok(mut guard) = self.data.lock() {
            *guard = Some(frame);
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn take(&self) -> Option<Vec<u8>> {
        self.data.lock().ok()?.take()
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }
}

pub fn resolution_label_to_wh(label: &str) -> (u32, u32) {
    match label {
        "720p" => (1280, 720),
        "1080p" => (1920, 1080),
        "2K" => (2560, 1440),
        "4K" => (3840, 2160),
        _ => (0, 0),
    }
}

pub async fn connect_to_host(
    host: &str,
    port: u16,
    password: &str,
    device_name: &str,
    clipboard_sync: bool,
    file_transfer: bool,
    max_fps: u32,
    max_resolution: &str,
) -> Result<ConnectResult> {
    let transport = TcpTransport::connect(host, port).await?;
    let session = SessionProtocol::new(transport);

    let server_info = session.handshake_as_client(device_name).await?;

    let auth_ok = session.authenticate_as_client(password).await?;
    if !auth_ok {
        return Err(anyhow::anyhow!("Authentication failed"));
    }

    let (req_w, req_h) = resolution_label_to_wh(max_resolution);
    let local_cap = CapabilityPayload {
        screen_width: req_w,
        screen_height: req_h,
        preferred_codec: "jpeg".into(),
        max_fps,
        supports_clipboard: clipboard_sync,
        supports_file_transfer: file_transfer,
        monitors: Vec::new(),
    };

    let server_cap = session.exchange_capabilities_as_client(&local_cap).await?;

    let connected = Arc::new(AtomicBool::new(true));
    let session = Arc::new(session);
    let (event_tx, event_rx) = mpsc::channel::<ViewerEvent>(64);
    let latest_frame = Arc::new(LatestFrame::new());

    let session_recv = session.clone();
    let recv_connected = connected.clone();
    let recv_event_tx = event_tx.clone();
    let recv_latest_frame = latest_frame.clone();
    tokio::spawn(async move {
        let mut file_receiver: Option<FileReceiver> = None;
        let save_dir = dirs::download_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("lcn-received");
        while recv_connected.load(Ordering::Relaxed) {
            if recv_event_tx.is_closed() {
                info!("Event channel closed, stopping recv task");
                recv_connected.store(false, Ordering::Relaxed);
                break;
            }
            match session_recv.recv_event().await {
                Ok(SessionEvent::VideoFrame(data)) => {
                    recv_latest_frame.store(data);
                }
                Ok(SessionEvent::Clipboard(text)) => {
                    let _ = recv_event_tx.send(ViewerEvent::Clipboard(text)).await;
                }
                Ok(SessionEvent::FileHeader(data)) => {
                    match serde_json::from_slice::<FileHeaderPayload>(&data) {
                        Ok(header) => {
                            info!("Receiving file: {} ({} bytes)", header.file_name, header.file_size);
                            if header.file_size > crate::core::file_transfer::MAX_FILE_SIZE {
                                warn!("File too large, rejecting: {} bytes", header.file_size);
                                let ack = FileAckPayload {
                                    file_id: header.file_id.clone(),
                                    accepted: false,
                                    chunks_received: 0,
                                    error: format!("File too large: {} bytes", header.file_size),
                                };
                                if let Ok(ack_json) = serde_json::to_vec(&ack) {
                                    let _ = session_recv.send_file_ack(&ack_json).await;
                                }
                                let _ = recv_event_tx
                                    .send(ViewerEvent::FileError {
                                        file_name: header.file_name.clone(),
                                        error: format!("File too large: {} bytes", header.file_size),
                                    })
                                    .await;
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
                                        Ok(path) => {
                                            info!("Empty file saved: {:?}", path);
                                            let _ = recv_event_tx
                                                .send(ViewerEvent::FileReceived {
                                                    file_name: header.file_name.clone(),
                                                    path: path.to_string_lossy().to_string(),
                                                })
                                                .await;
                                        }
                                        Err(e) => {
                                            let _ = recv_event_tx
                                                .send(ViewerEvent::FileError {
                                                    file_name: header.file_name.clone(),
                                                    error: e.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                } else {
                                    let _ = recv_event_tx
                                        .send(ViewerEvent::FileProgress {
                                            file_name: header.file_name.clone(),
                                            progress: 0.0,
                                        })
                                        .await;
                                    file_receiver = Some(FileReceiver::new(&header, save_dir.clone()));
                                }
                            }
                        }
                        Err(e) => {
                            warn!("Failed to parse FileHeader: {}", e);
                            let ack = FileAckPayload {
                                file_id: String::new(),
                                accepted: false,
                                chunks_received: 0,
                                error: format!("Invalid file header: {}", e),
                            };
                            if let Ok(ack_json) = serde_json::to_vec(&ack) {
                                let _ = session_recv.send_file_ack(&ack_json).await;
                            }
                        }
                    }
                }
                Ok(SessionEvent::FileChunk(data)) => {
                    match serde_json::from_slice::<FileChunkPayload>(&data) {
                        Ok(chunk) => {
                            if file_receiver.is_none() {
                                warn!("Received FileChunk without prior FileHeader (file_id={}), ignoring", chunk.file_id);
                                continue;
                            }
                            if let Some(ref mut receiver) = file_receiver {
                                let name = receiver.file_name.clone();
                                let complete = receiver.receive_chunk(&chunk);
                                let _ = recv_event_tx
                                    .send(ViewerEvent::FileProgress {
                                        file_name: name.clone(),
                                        progress: receiver.progress(),
                                    })
                                    .await;
                                if complete {
                                    match receiver.save() {
                                        Ok(path) => {
                                            info!("File saved: {:?}", path);
                                            let _ = recv_event_tx
                                                .send(ViewerEvent::FileReceived {
                                                    file_name: name,
                                                    path: path.to_string_lossy().to_string(),
                                                })
                                                .await;
                                        }
                                        Err(e) => {
                                            let _ = recv_event_tx
                                                .send(ViewerEvent::FileError {
                                                    file_name: name,
                                                    error: e.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                    file_receiver = None;
                                }
                            }
                        }
                        Err(e) => warn!("Failed to parse FileChunk: {}", e),
                    }
                }
                Ok(SessionEvent::FileAck(data)) => {
                    match serde_json::from_slice::<FileAckPayload>(&data) {
                        Err(e) => warn!("Failed to parse FileAck: {}", e),
                        Ok(ack) => {
                            if !ack.accepted {
                                let file_name = if ack.file_id.is_empty() {
                                    "(unknown)".into()
                                } else {
                                    ack.file_id.clone()
                                };
                                let err = if ack.error.is_empty() {
                                    "File rejected by server".into()
                                } else {
                                    ack.error.clone()
                                };
                                let _ = recv_event_tx
                                    .send(ViewerEvent::FileError {
                                        file_name,
                                        error: err,
                                    })
                                    .await;
                            }
                        }
                    }
                }
                Ok(SessionEvent::SessionCtrl(data)) => {
                    if let Ok(ctrl) = serde_json::from_slice::<SessionCtrlPayload>(&data) {
                        if ctrl.action == "resolution_changed" {
                            if let Some(m) = ctrl.path.as_ref().and_then(|p| {
                                serde_json::from_str::<std::collections::HashMap<String, u32>>(p).ok()
                            }) {
                                let nw = m.get("width").copied().unwrap_or(0);
                                let nh = m.get("height").copied().unwrap_or(0);
                                if nw > 0 && nh > 0 {
                                    let _ = recv_event_tx
                                        .send(ViewerEvent::ResolutionChanged { width: nw, height: nh })
                                        .await;
                                }
                            }
                        }
                    }
                }
                Ok(SessionEvent::Heartbeat) | Ok(SessionEvent::VideoKeyframeReq) => {}
                Ok(SessionEvent::Disconnect) => {
                    info!("Server disconnected");
                    recv_connected.store(false, Ordering::Relaxed);
                    let _ = recv_event_tx
                        .send(ViewerEvent::Disconnected("Server closed connection".into()))
                        .await;
                    break;
                }
                Err(e) => {
                    let msg = format!("{:#}", e);
                    let is_clean_close = e.downcast_ref::<std::io::Error>()
                        .map(|io_err| io_err.kind() == std::io::ErrorKind::UnexpectedEof)
                        .unwrap_or(false)
                        || msg.contains("close_notify")
                        || msg.contains("CloseNotify");
                    if is_clean_close {
                        info!("Server closed TLS connection");
                    } else {
                        warn!("Connection error: {}", msg);
                    }
                    recv_connected.store(false, Ordering::Relaxed);
                    let _ = recv_event_tx
                        .send(ViewerEvent::Disconnected(
                            if is_clean_close {
                                "Server closed connection".into()
                            } else {
                                msg
                            },
                        ))
                        .await;
                    break;
                }
                Ok(_other) => {}
            }
        }
    });

    let hb_session = session.clone();
    let hb_connected = connected.clone();
    let hb_event_tx = event_tx.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        while hb_connected.load(Ordering::Relaxed) {
            interval.tick().await;
            if hb_session.send_heartbeat().await.is_err() {
                hb_connected.store(false, Ordering::Relaxed);
                let _ = hb_event_tx
                    .send(ViewerEvent::Disconnected("Heartbeat failed".into()))
                    .await;
                break;
            }
        }
    });

    let (input_tx, mut input_rx) = mpsc::channel::<InputEvent>(512);
    let input_session = session.clone();
    let input_connected = connected.clone();
    tokio::spawn(async move {
        while input_connected.load(Ordering::Relaxed) {
            match input_rx.recv().await {
                Some(event) => {
                    if let Ok(json) = serde_json::to_vec(&event) {
                        if let Err(e) = input_session.send_input_event(&json).await {
                            warn!("Send input error: {}", e);
                            input_connected.store(false, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                None => break,
            }
        }
    });

    let (clipboard_tx, mut clipboard_rx) = mpsc::channel::<String>(16);
    let clip_session = session.clone();
    let clip_connected = connected.clone();
    tokio::spawn(async move {
        while clip_connected.load(Ordering::Relaxed) {
            match clipboard_rx.recv().await {
                Some(text) => {
                    if let Err(e) = clip_session.send_clipboard(&text).await {
                        warn!("Send clipboard error: {}", e);
                        clip_connected.store(false, Ordering::Relaxed);
                        break;
                    }
                }
                None => break,
            }
        }
    });

    let (file_tx, mut file_rx) = mpsc::channel::<std::path::PathBuf>(32);
    let file_session = session.clone();
    let file_connected = connected.clone();
    let file_event_tx = event_tx.clone();
    tokio::spawn(async move {
        while file_connected.load(Ordering::Relaxed) {
            match file_rx.recv().await {
                Some(path) => {
                    match FileSender::from_path(&path) {
                        Ok(sender) => {
                            let header = sender.header();
                            let file_name = header.file_name.clone();
                            info!("Sending file: {} ({} bytes)", file_name, sender.file_size);

                            let header_json = match serde_json::to_vec(&header) {
                                Ok(j) => j,
                                Err(e) => {
                                    warn!("Serialize file header error: {}", e);
                                    continue;
                                }
                            };
                            if let Err(e) = file_session.send_file_header(&header_json).await {
                                warn!("Send file header error (connection lost?): {}", e);
                                file_connected.store(false, Ordering::Relaxed);
                                break;
                            }

                            let mut send_ok = true;
                            for i in 0..sender.chunk_count {
                                if !file_connected.load(Ordering::Relaxed) {
                                    send_ok = false;
                                    break;
                                }
                                match sender.chunk(i) {
                                    Some(chunk) => {
                                        let json = match serde_json::to_vec(&chunk) {
                                            Ok(j) => j,
                                            Err(e) => {
                                                warn!("Serialize file chunk {} error: {}", i, e);
                                                send_ok = false;
                                                break;
                                            }
                                        };
                                        if let Err(e) = file_session.send_file_chunk(&json).await {
                                            warn!("Send file chunk {} error (connection lost?): {}", i, e);
                                            file_connected.store(false, Ordering::Relaxed);
                                            send_ok = false;
                                            break;
                                        }
                                        let progress = (i + 1) as f32 / sender.chunk_count as f32;
                                        let _ = file_event_tx
                                            .send(ViewerEvent::FileProgress {
                                                file_name: file_name.clone(),
                                                progress,
                                            })
                                            .await;
                                    }
                                    None => {
                                        warn!("Missing chunk {} for file {}", i, file_name);
                                        send_ok = false;
                                        break;
                                    }
                                }
                            }

                            if send_ok {
                                info!("File sent: {}", file_name);
                            } else {
                                warn!("File send incomplete: {}", file_name);
                                let _ = file_event_tx
                                    .send(ViewerEvent::FileError {
                                        file_name: file_name.clone(),
                                        error: "File send interrupted".into(),
                                    })
                                    .await;
                            }
                        }
                        Err(e) => {
                            warn!("Read file error: {}", e);
                        }
                    }
                }
                None => break,
            }
        }
    });

    let (session_ctrl_tx, mut ctrl_rx) = mpsc::channel::<SessionCtrlPayload>(32);
    let ctrl_session = session.clone();
    let ctrl_connected = connected.clone();
    tokio::spawn(async move {
        while ctrl_connected.load(Ordering::Relaxed) {
            match ctrl_rx.recv().await {
                Some(ctrl) => {
                    if let Ok(json) = serde_json::to_vec(&ctrl) {
                        if let Err(e) = ctrl_session.send_session_ctrl(&json).await {
                            warn!("Send session ctrl error: {}", e);
                            ctrl_connected.store(false, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                None => break,
            }
        }
    });

    let disc_session = session.clone();
    let disc_connected = connected.clone();
    tokio::spawn(async move {
        loop {
            if !disc_connected.load(Ordering::Relaxed) {
                let _ = disc_session.send_disconnect().await;
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });

    info!("Connected to {} ({})", server_info.device_name, host);

    Ok(ConnectResult {
        event_rx,
        input_tx,
        clipboard_tx,
        file_tx,
        session_ctrl_tx,
        connected,
        server_name: server_info.device_name,
        width: server_cap.screen_width,
        height: server_cap.screen_height,
        monitors: server_cap.monitors,
        connect_params: ConnectParams {
            host: host.to_string(),
            port,
            password: password.to_string(),
            device_name: device_name.to_string(),
        },
        latest_frame,
    })
}
