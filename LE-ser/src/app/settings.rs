use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tracing::info;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub device_name: String,
    pub language: String,
    pub host_enabled: bool,
    pub host_password: String,
    pub port: u16,
    pub capture_fps: u32,
    pub monitor_index: i32,
    pub auto_connect: bool,
    pub clipboard_sync: bool,
    pub file_transfer_enabled: bool,
    pub preferred_codec: String,
    pub bitrate_kbps: i32,
    pub auto_discovery: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        let device_name = hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "LCN-Device".into());

        Self {
            device_name,
            language: "zh-CN".into(),
            host_enabled: false,
            host_password: String::new(),
            port: 17520,
            capture_fps: 30u32,
            monitor_index: 0,
            auto_connect: false,
            clipboard_sync: true,
            file_transfer_enabled: true,
            preferred_codec: "jpeg".into(),
            bitrate_kbps: 10000,
            auto_discovery: true,
        }
    }
}

pub struct Settings {
    config: AppSettings,
    config_path: PathBuf,
}

impl Settings {
    pub fn new() -> Self {
        let config_path = Self::default_config_path();
        Self {
            config: AppSettings::default(),
            config_path,
        }
    }

    pub fn load(&mut self) -> Result<()> {
        if !self.config_path.exists() {
            info!("No config file found at {:?}, using defaults", self.config_path);
            return Ok(());
        }

        let content = std::fs::read_to_string(&self.config_path)?;
        self.config = serde_json::from_str(&content)?;
        self.validate();
        info!("Settings loaded from {:?}", self.config_path);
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
            self.config.device_name = "LCN-Device".into();
        }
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

    pub fn get(&self) -> &AppSettings {
        &self.config
    }

    pub fn get_mut(&mut self) -> &mut AppSettings {
        &mut self.config
    }

    fn default_config_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("lcn-server")
            .join("config.json")
    }
}
