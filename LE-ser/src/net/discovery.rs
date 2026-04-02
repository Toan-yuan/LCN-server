use crate::core::types::DeviceInfo;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tracing::{error, info, warn};

const MULTICAST_ADDR: &str = "239.255.17.52";
const MULTICAST_PORT: u16 = 17521;
const ANNOUNCE_INTERVAL_SECS: u64 = 5;
#[allow(dead_code)]
const DEVICE_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct DiscoveredDevice {
    info: DeviceInfo,
    last_seen: Instant,
}

pub struct Discovery {
    devices: Arc<Mutex<HashMap<String, DiscoveredDevice>>>,
    device_name: String,
    host_enabled: bool,
    service_port: u16,
}

impl Discovery {
    pub fn new(device_name: &str) -> Self {
        Self {
            devices: Arc::new(Mutex::new(HashMap::new())),
            device_name: device_name.to_string(),
            host_enabled: false,
            service_port: 0,
        }
    }

    pub fn set_device_name(&mut self, name: &str) {
        self.device_name = name.to_string();
    }

    pub fn set_host_enabled(&mut self, enabled: bool) {
        self.host_enabled = enabled;
    }

    pub fn set_service_port(&mut self, port: u16) {
        self.service_port = port;
    }

    #[allow(dead_code)]
    pub fn get_discovered_devices(&self) -> Vec<DeviceInfo> {
        let devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        devices
            .values()
            .filter(|d| d.last_seen.elapsed().as_secs() < DEVICE_TIMEOUT_SECS)
            .map(|d| d.info.clone())
            .collect()
    }

    pub fn start_browsing(
        &self,
        on_found: impl Fn(&DeviceInfo) + Send + 'static,
        _on_lost: impl Fn(&str) + Send + 'static,
    ) {
        let devices = self.devices.clone();
        let device_name = self.device_name.clone();

        tokio::spawn(async move {
            let socket = match tokio::net::UdpSocket::bind(format!("0.0.0.0:{}", MULTICAST_PORT)).await {
                Ok(s) => s,
                Err(e) => {
                    error!("Failed to bind discovery socket: {}", e);
                    return;
                }
            };

            let multicast_addr: std::net::Ipv4Addr = MULTICAST_ADDR.parse().unwrap();
            if let Err(e) = socket.join_multicast_v4(multicast_addr, std::net::Ipv4Addr::UNSPECIFIED) {
                tracing::warn!("Failed to join multicast group {}: {}", MULTICAST_ADDR, e);
            }

            let mut buf = vec![0u8; 1024];
            let mut query_interval = tokio::time::interval(
                tokio::time::Duration::from_secs(ANNOUNCE_INTERVAL_SECS),
            );
            let mut cleanup_interval = tokio::time::interval(
                tokio::time::Duration::from_secs(DEVICE_TIMEOUT_SECS),
            );

            loop {
                tokio::select! {
                    _ = cleanup_interval.tick() => {
                        let mut devs = devices.lock().unwrap_or_else(|e| e.into_inner());
                        devs.retain(|_, d| d.last_seen.elapsed().as_secs() < DEVICE_TIMEOUT_SECS);
                    }
                    result = socket.recv_from(&mut buf) => {
                        match result {
                            Ok((len, addr)) => {
                                let msg = String::from_utf8_lossy(&buf[..len]);
                                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&msg) {
                                    let msg_type = j.get("type")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("");

                                    if msg_type == "announce" {
                                        let proto = j.get("proto")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        let version = j.get("version")
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(0);
                                        if proto != "lcnp" || version < 1 {
                                            continue;
                                        }
                                        let dev = DeviceInfo {
                                            name: j.get("name")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("unknown")
                                                .to_string(),
                                            ip: addr.ip().to_string(),
                                            port: j.get("port")
                                                .and_then(|v| v.as_u64())
                                                .and_then(|v| u16::try_from(v).ok())
                                                .unwrap_or(0),
                                            os: j.get("os")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("unknown")
                                                .to_string(),
                                            host_enabled: j.get("host_enabled")
                                                .and_then(|v| v.as_bool())
                                                .unwrap_or(false),
                                        };

                                        if dev.port == 0 {
                                            continue;
                                        }
                                        if dev.name != device_name {
                                            let key = format!("{}:{}", dev.ip, dev.port);
                                            let mut devs = devices.lock().unwrap_or_else(|e| e.into_inner());
                                            let is_new = !devs.contains_key(&key);
                                            devs.insert(key, DiscoveredDevice {
                                                info: dev.clone(),
                                                last_seen: Instant::now(),
                                            });
                                            if is_new {
                                                on_found(&dev);
                                            }
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                warn!("Discovery recv error: {}", e);
                            }
                        }
                    }
                    _ = query_interval.tick() => {
                        let query = serde_json::json!({
                            "type": "query",
                            "name": device_name,
                        });
                        let msg = query.to_string();
                        let target: std::net::SocketAddr =
                            format!("{}:{}", MULTICAST_ADDR, MULTICAST_PORT)
                                .parse()
                                .unwrap();
                        let _ = socket.send_to(msg.as_bytes(), target).await;
                    }
                }
            }
        });

        info!("Discovery: browsing started");
    }

    pub fn start_advertising(&self) {
        let device_name = self.device_name.clone();
        let service_port = self.service_port;
        let host_enabled = self.host_enabled;

        let os_name = if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "unknown"
        };

        tokio::spawn(async move {
            let socket = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
                Ok(s) => s,
                Err(e) => {
                    error!("Failed to bind advertise socket: {}", e);
                    return;
                }
            };

            let target: std::net::SocketAddr =
                format!("{}:{}", MULTICAST_ADDR, MULTICAST_PORT)
                    .parse()
                    .unwrap();

            let mut interval = tokio::time::interval(
                tokio::time::Duration::from_secs(ANNOUNCE_INTERVAL_SECS),
            );

            loop {
                interval.tick().await;

                let announce = serde_json::json!({
                    "type": "announce",
                    "proto": "lcnp",
                    "version": 1,
                    "name": device_name,
                    "port": service_port,
                    "host_enabled": host_enabled,
                    "os": os_name,
                    "tls": true,
                });

                let msg = announce.to_string();
                if let Err(e) = socket.send_to(msg.as_bytes(), target).await {
                    warn!("Discovery announce error: {}", e);
                }
            }
        });

        info!(
            "Discovery: advertising as '{}' on port {}",
            self.device_name, self.service_port
        );
    }
}
