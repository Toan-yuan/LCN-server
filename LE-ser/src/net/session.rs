use super::protocol::*;
use super::tcp_transport::TcpTransport;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandshakePayload {
    pub device_name: String,
    pub os: String,
    pub protocol_version: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthChallengePayload {
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthPayload {
    pub password_hash: String,
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    pub success: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfoPayload {
    pub index: usize,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityPayload {
    pub screen_width: u32,
    pub screen_height: u32,
    pub preferred_codec: String,
    pub max_fps: u32,
    pub supports_clipboard: bool,
    pub supports_file_transfer: bool,
    #[serde(default)]
    pub monitors: Vec<MonitorInfoPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionCtrlPayload {
    pub action: String,
    #[serde(default)]
    pub monitor_index: i32,
    #[serde(default)]
    pub path: Option<String>,
}

#[allow(dead_code)]
pub enum SessionEvent {
    VideoFrame(Vec<u8>),
    InputEvent(Vec<u8>),
    Clipboard(String),
    SessionCtrl(Vec<u8>),
    FileHeader(Vec<u8>),
    FileChunk(Vec<u8>),
    FileAck(Vec<u8>),
    VideoKeyframeReq,
    Heartbeat,
    Disconnect,
}

pub struct SessionProtocol {
    transport: Arc<TcpTransport>,
}

impl SessionProtocol {
    pub fn new(transport: TcpTransport) -> Self {
        Self {
            transport: Arc::new(transport),
        }
    }

    pub async fn handshake_as_server(
        &self,
        device_name: &str,
    ) -> Result<HandshakePayload> {
        let (msg_type, data) = self
            .transport
            .recv()
            .await
            .context("Waiting for client handshake")?;

        if msg_type != MessageType::Handshake {
            return Err(anyhow::anyhow!(
                "Expected Handshake, got {:?}",
                msg_type
            ));
        }

        let client_info: HandshakePayload = serde_json::from_slice(&data)?;
        info!(
            "Client handshake from: {} ({})",
            client_info.device_name, client_info.os
        );

        if client_info.protocol_version != LCNP_VERSION {
            return Err(anyhow::anyhow!(
                "Unsupported client protocol version {} (expected {})",
                client_info.protocol_version,
                LCNP_VERSION
            ));
        }

        let response = HandshakePayload {
            device_name: device_name.to_string(),
            os: std::env::consts::OS.to_string(),
            protocol_version: LCNP_VERSION,
        };
        let json = serde_json::to_vec(&response)?;
        self.transport.send(MessageType::Handshake, &json).await?;

        Ok(client_info)
    }

    pub async fn authenticate_as_server(
        &self,
        expected_password: &str,
    ) -> Result<bool> {
        if expected_password.is_empty() {
            warn!("⚠ No password configured! Any client can connect with full control. Set a password in server config for security.");
            let resp = AuthResponse {
                success: true,
                reason: String::new(),
            };
            let json = serde_json::to_vec(&resp)?;
            self.transport.send(MessageType::Auth, &json).await?;
            return Ok(true);
        }

        let nonce = uuid::Uuid::new_v4().to_string();
        let challenge = AuthChallengePayload { nonce: nonce.clone() };
        let challenge_json = serde_json::to_vec(&challenge)?;
        self.transport.send(MessageType::AuthChallenge, &challenge_json).await?;

        let (msg_type, data) = self.transport.recv().await?;
        if msg_type != MessageType::Auth {
            return Err(anyhow::anyhow!("Expected Auth request"));
        }

        let auth: AuthPayload = serde_json::from_slice(&data)?;

        if auth.nonce != nonce {
            let resp = AuthResponse {
                success: false,
                reason: "Nonce mismatch".into(),
            };
            let json = serde_json::to_vec(&resp)?;
            self.transport.send(MessageType::Auth, &json).await?;
            return Ok(false);
        }

        let expected_hash = match hmac_sha256(expected_password, &nonce) {
            Some(h) => h,
            None => {
                let resp = AuthResponse {
                    success: false,
                    reason: "Server internal error during authentication".into(),
                };
                let json = serde_json::to_vec(&resp)?;
                self.transport.send(MessageType::Auth, &json).await?;
                return Ok(false);
            }
        };
        let success = constant_time_eq(&auth.password_hash, &expected_hash);

        let resp = AuthResponse {
            success,
            reason: if success {
                String::new()
            } else {
                "Invalid password".into()
            },
        };

        let json = serde_json::to_vec(&resp)?;
        self.transport.send(MessageType::Auth, &json).await?;

        Ok(success)
    }

    pub async fn exchange_capabilities_as_server(
        &self,
        local_cap: &CapabilityPayload,
    ) -> Result<CapabilityPayload> {
        let (msg_type, data) = self.transport.recv().await?;
        if msg_type != MessageType::Capability {
            return Err(anyhow::anyhow!("Expected Capability request"));
        }

        let remote: CapabilityPayload = serde_json::from_slice(&data)?;
        info!(
            "Client capabilities: {}x{} codec={}",
            remote.screen_width, remote.screen_height, remote.preferred_codec
        );

        let json = serde_json::to_vec(local_cap)?;
        self.transport
            .send(MessageType::Capability, &json)
            .await?;

        Ok(remote)
    }

    pub async fn send_video_frame(&self, frame_data: &[u8]) -> Result<()> {
        self.transport
            .send_no_flush(MessageType::VideoFrame, frame_data)
            .await
    }

    pub async fn send_clipboard(&self, text: &str) -> Result<()> {
        self.transport
            .send(MessageType::Clipboard, text.as_bytes())
            .await
    }

    pub async fn send_heartbeat(&self) -> Result<()> {
        self.transport.send(MessageType::Heartbeat, &[]).await
    }

    #[allow(dead_code)]
    pub async fn send_session_ctrl(&self, data: &[u8]) -> Result<()> {
        self.transport.send(MessageType::SessionCtrl, data).await
    }

    pub async fn send_disconnect(&self) -> Result<()> {
        self.transport.send(MessageType::Disconnect, &[]).await
    }

    pub async fn send_file_header(&self, data: &[u8]) -> Result<()> {
        self.transport.send(MessageType::FileHeader, data).await
    }

    pub async fn send_file_chunk(&self, data: &[u8]) -> Result<()> {
        self.transport.send(MessageType::FileChunk, data).await
    }

    pub async fn send_file_ack(&self, data: &[u8]) -> Result<()> {
        self.transport.send(MessageType::FileAck, data).await
    }

    pub async fn recv_event(&self) -> Result<SessionEvent> {
        let (msg_type, data) = self.transport.recv().await?;

        match msg_type {
            MessageType::VideoFrame => Ok(SessionEvent::VideoFrame(data)),
            MessageType::InputEvent => Ok(SessionEvent::InputEvent(data)),
            MessageType::Clipboard => {
                let text = String::from_utf8_lossy(&data).to_string();
                Ok(SessionEvent::Clipboard(text))
            }
            MessageType::SessionCtrl => Ok(SessionEvent::SessionCtrl(data)),
            MessageType::FileHeader => Ok(SessionEvent::FileHeader(data)),
            MessageType::FileChunk => Ok(SessionEvent::FileChunk(data)),
            MessageType::FileAck => Ok(SessionEvent::FileAck(data)),
            MessageType::Heartbeat => Ok(SessionEvent::Heartbeat),
            MessageType::VideoKeyframeReq => Ok(SessionEvent::VideoKeyframeReq),
            MessageType::Disconnect => Ok(SessionEvent::Disconnect),
            _ => Err(anyhow::anyhow!("Unexpected message type: {:?}", msg_type)),
        }
    }

}

fn hmac_sha256(password: &str, nonce: &str) -> Option<String> {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;
    let mut mac = match HmacSha256::new_from_slice(password.as_bytes()) {
        Ok(m) => m,
        Err(e) => {
            warn!("HMAC key init failed: {}", e);
            return None;
        }
    };
    mac.update(nonce.as_bytes());
    let result = mac.finalize().into_bytes();
    Some(hex::encode(result))
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    if a.len() != b.len() {
        return false;
    }
    a.as_bytes().ct_eq(b.as_bytes()).into()
}
