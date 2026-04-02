use super::settings::Settings;
use super::viewer::{ConnectParams, ConnectResult};
use crate::net::discovery::Discovery;
use std::sync::{Arc, Mutex};
use tracing::{error, info, warn};

pub enum ConnectStatus {
    Idle,
    Connecting,
    Connected(ConnectResult),
    Failed(String),
}

pub struct Application {
    pub settings: Settings,
    pub discovery: Discovery,
    pub connect_status: Arc<Mutex<ConnectStatus>>,
    pub last_connect_params: Arc<Mutex<Option<ConnectParams>>>,
}

impl Application {
    pub fn new() -> Self {
        let mut settings = Settings::new();
        if let Err(e) = settings.load() {
            warn!("Failed to load settings: {}", e);
        }

        let device_name = settings.get().device_name.clone();

        Self {
            settings,
            discovery: Discovery::new(&device_name),
            connect_status: Arc::new(Mutex::new(ConnectStatus::Idle)),
            last_connect_params: Arc::new(Mutex::new(None)),
        }
    }

    pub fn start_discovery(&self) {
        if self.settings.get().auto_discovery {
            self.discovery.start_browsing(
                |dev| info!("Device found: {} ({})", dev.name, dev.ip),
                |ip| info!("Device lost: {}", ip),
            );
        }
    }

    pub fn start_connect(&self, host: String, port: u16, password: String) {
        let status = self.connect_status.clone();
        let last_params = self.last_connect_params.clone();
        let cfg = self.settings.get().clone();
        let device_name = cfg.device_name.clone();
        let clipboard_sync = cfg.clipboard_sync;
        let file_transfer = cfg.file_transfer_enabled;
        let max_fps = cfg.capture_fps.clamp(1, 240);
        let max_resolution = cfg.max_resolution.clone();

        {
            let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*s, ConnectStatus::Connecting | ConnectStatus::Connected(_)) {
                return;
            }
            *s = ConnectStatus::Connecting;
        }

        tokio::spawn(async move {
            match super::viewer::connect_to_host(&host, port, &password, &device_name, clipboard_sync, file_transfer, max_fps, &max_resolution).await {
                Ok(result) => {
                    info!("Connection established to {}", result.server_name);
                    *last_params.lock().unwrap_or_else(|e| e.into_inner()) = Some(result.connect_params.clone());
                    let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
                    *s = ConnectStatus::Connected(result);
                }
                Err(e) => {
                    error!("Connection failed: {:#}", e);
                    let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
                    *s = ConnectStatus::Failed(format!("{:#}", e));
                }
            }
        });
    }

    pub fn record_successful_connection(
        &mut self,
        ip: &str,
        port: u16,
        server_name: &str,
        password: &str,
    ) {
        self.settings
            .record_connection(ip, port, server_name, password);
    }

    pub fn reconnect(&self) {
        let params = self.last_connect_params.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(p) = params {
            info!("Reconnecting to {}:{}...", p.host, p.port);
            self.start_connect(p.host, p.port, p.password);
        } else {
            warn!("No previous connection to reconnect");
        }
    }

    pub fn has_reconnect_params(&self) -> bool {
        self.last_connect_params.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub fn shutdown(&mut self) {
        if let Err(e) = self.settings.save() {
            error!("Failed to save settings: {}", e);
        }
        info!("Application shut down");
    }
}
