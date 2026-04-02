use super::settings::Settings;
use crate::net::discovery::Discovery;
use tracing::{error, info};

pub struct Application {
    pub settings: Settings,
    pub discovery: Discovery,
    host_enabled: bool,
}

impl Application {
    pub fn new() -> Self {
        let mut settings = Settings::new();
        if let Err(e) = settings.load() {
            tracing::warn!("Failed to load settings: {}", e);
        }

        let device_name = settings.get().device_name.clone();

        Self {
            settings,
            discovery: Discovery::new(&device_name),
            host_enabled: false,
        }
    }

    pub fn update_discovery_name(&mut self, name: &str) {
        self.discovery.set_device_name(name);
    }

    pub fn enable_host(&mut self, enable: bool) {
        if enable == self.host_enabled {
            return;
        }
        self.host_enabled = enable;
        self.settings.get_mut().host_enabled = enable;
        self.discovery.set_host_enabled(enable);

        if enable {
            let port = self.settings.get().port;
            self.discovery.set_service_port(port);
            self.discovery.start_advertising();
            info!("Host mode enabled on port {}", port);
        } else {
            info!("Host mode disabled");
        }
    }

    #[allow(dead_code)]
    pub fn is_host_enabled(&self) -> bool {
        self.host_enabled
    }

    pub fn start_discovery(&self) {
        if self.settings.get().auto_discovery {
            self.discovery.start_browsing(
                |dev| info!("Device found: {} ({})", dev.name, dev.ip),
                |ip| info!("Device lost: {}", ip),
            );
        }
    }

    pub fn shutdown(&mut self) {
        if let Err(e) = self.settings.save() {
            error!("Failed to save settings: {}", e);
        }
        info!("Application shut down");
    }
}
