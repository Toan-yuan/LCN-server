use anyhow::Result;
use sha2::{Digest, Sha256};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tracing::info;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub device_name: String,
    pub language: String,
    pub port: u16,
    pub auto_connect: bool,
    pub clipboard_sync: bool,
    pub file_transfer_enabled: bool,
    pub preferred_codec: String,
    pub bitrate_kbps: i32,
    pub auto_discovery: bool,
    pub capture_fps: u32,
    pub max_resolution: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        let device_name = hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "LCN-Viewer".into());

        Self {
            device_name,
            language: "zh-CN".into(),
            port: 17520,
            auto_connect: false,
            clipboard_sync: true,
            file_transfer_enabled: true,
            preferred_codec: "jpeg".into(),
            bitrate_kbps: 10000,
            auto_discovery: true,
            capture_fps: 30u32,
            max_resolution: "2K".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConnectionRecord {
    pub ip: String,
    pub port: u16,
    pub server_name: String,
    #[serde(alias = "password_md5")]
    pub password_hash: String,
    pub last_connected: String,
    pub connect_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConnectionHistory {
    pub connections: Vec<ConnectionRecord>,
}

impl ConnectionHistory {
    pub fn add_or_update(
        &mut self,
        ip: &str,
        port: u16,
        server_name: &str,
        password: &str,
    ) {
        let password_hash = if password.is_empty() {
            String::new()
        } else {
            let salt = uuid::Uuid::new_v4().to_string();
            let mut hasher = Sha256::new();
            hasher.update(salt.as_bytes());
            hasher.update(password.as_bytes());
            format!("{}:{:x}", salt, hasher.finalize())
        };

        let now = chrono_timestamp();

        if let Some(record) = self
            .connections
            .iter_mut()
            .find(|r| r.ip == ip && r.port == port)
        {
            record.server_name = server_name.to_string();
            record.password_hash = password_hash;
            record.last_connected = now;
            record.connect_count += 1;
        } else {
            self.connections.push(ConnectionRecord {
                ip: ip.to_string(),
                port,
                server_name: server_name.to_string(),
                password_hash,
                last_connected: now,
                connect_count: 1,
            });
        }

        self.connections
            .sort_by(|a, b| b.last_connected.cmp(&a.last_connected));

        if self.connections.len() > 50 {
            self.connections.truncate(50);
        }
    }

    pub fn remove(&mut self, ip: &str, port: u16) {
        self.connections.retain(|r| !(r.ip == ip && r.port == port));
    }
}

fn chrono_timestamp() -> String {
    crate::chrono_now()
}

pub struct Settings {
    config: AppSettings,
    config_path: PathBuf,
    history: ConnectionHistory,
    history_path: PathBuf,
}

impl Settings {
    pub fn new() -> Self {
        let config_path = Self::default_config_path();
        let history_path = Self::default_history_path();
        Self {
            config: AppSettings::default(),
            config_path,
            history: ConnectionHistory::default(),
            history_path,
        }
    }

    pub fn load(&mut self) -> Result<()> {
        if self.config_path.exists() {
            let content = std::fs::read_to_string(&self.config_path)?;
            self.config = serde_json::from_str(&content)?;
            self.validate();
            info!("Settings loaded from {:?}", self.config_path);
        } else {
            info!(
                "No config file found at {:?}, using defaults",
                self.config_path
            );
        }

        if self.history_path.exists() {
            let content = std::fs::read_to_string(&self.history_path)?;
            self.history = serde_json::from_str(&content)?;
            if self.history.connections.len() > 50 {
                self.history.connections.truncate(50);
            }
            info!(
                "Connection history loaded: {} records",
                self.history.connections.len()
            );
        }

        Ok(())
    }

    fn validate(&mut self) {
        self.config.capture_fps = self.config.capture_fps.clamp(1, 240);
        if self.config.port == 0 {
            self.config.port = 17520;
        }
        if self.config.bitrate_kbps <= 0 {
            self.config.bitrate_kbps = 10000;
        }
        if self.config.device_name.trim().is_empty() {
            self.config.device_name = "LCN-Viewer".into();
        }
        fn truncate_str(s: &mut String, max: usize) {
            if s.len() > max {
                s.truncate(max);
            }
        }
        truncate_str(&mut self.config.device_name, 64);
        truncate_str(&mut self.config.language, 16);
        truncate_str(&mut self.config.preferred_codec, 32);
        truncate_str(&mut self.config.max_resolution, 16);
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let json = serde_json::to_string_pretty(&self.config)?;
        std::fs::write(&self.config_path, json)?;
        info!("Settings saved to {:?}", self.config_path);
        Ok(())
    }

    pub fn save_history(&self) -> Result<()> {
        if let Some(parent) = self.history_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let json = serde_json::to_string_pretty(&self.history)?;
        std::fs::write(&self.history_path, json)?;
        info!("Connection history saved to {:?}", self.history_path);
        Ok(())
    }

    pub fn get(&self) -> &AppSettings {
        &self.config
    }

    pub fn get_mut(&mut self) -> &mut AppSettings {
        &mut self.config
    }

    pub fn history(&self) -> &ConnectionHistory {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut ConnectionHistory {
        &mut self.history
    }

    pub fn record_connection(
        &mut self,
        ip: &str,
        port: u16,
        server_name: &str,
        password: &str,
    ) {
        self.history
            .add_or_update(ip, port, server_name, password);
        if let Err(e) = self.save_history() {
            tracing::warn!("Failed to save connection history: {}", e);
        }
    }

    fn default_config_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("lcn-viewer")
            .join("config.json")
    }

    fn default_history_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("lcn-viewer")
            .join("connections.json")
    }
}
