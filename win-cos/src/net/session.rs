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

    pub async fn handshake_as_client(
        &self,
        device_name: &str,
    ) -> Result<HandshakePayload> {
        let payload = HandshakePayload {
            device_name: device_name.to_string(),
            os: std::env::consts::OS.to_string(),
            protocol_version: LCNP_VERSION,
        };

        let json = serde_json::to_vec(&payload)?;
        self.transport
            .send(MessageType::Handshake, &json)
            .await
            .context("Failed to send handshake")?;

        let (msg_type, data) = self
            .transport
            .recv()
            .await
            .context("Failed to receive handshake response")?;

        if msg_type != MessageType::Handshake {
            return Err(anyhow::anyhow!(
                "Expected Handshake response, got {:?}",
                msg_type
            ));
        }

        let server_info: HandshakePayload = serde_json::from_slice(&data)?;
        if server_info.protocol_version != LCNP_VERSION {
            return Err(anyhow::anyhow!(
                "Protocol version mismatch: server {} client {}",
                server_info.protocol_version,
                LCNP_VERSION
            ));
        }
        info!(
            "Handshake completed with: {} ({})",
            server_info.device_name, server_info.os
        );
        Ok(server_info)
    }

    pub async fn authenticate_as_client(
        &self,
        password: &str,
    ) -> Result<bool> {
        let (challenge_type, challenge_data) = self.transport.recv().await?;

        if challenge_type == MessageType::Auth {
            let resp: AuthResponse = serde_json::from_slice(&challenge_data)?;
            if resp.success {
                info!("Server has no password configured, authentication skipped");
            } else {
                warn!("Authentication rejected before challenge: {}", resp.reason);
            }
            return Ok(resp.success);
        }

        if challenge_type != MessageType::AuthChallenge {
            return Err(anyhow::anyhow!(
                "Expected AuthChallenge, got {:?}",
                challenge_type
            ));
        }

        let challenge: AuthChallengePayload = serde_json::from_slice(&challenge_data)?;
        let nonce = &challenge.nonce;

        let hash = hmac_sha256(password, nonce);
        let auth = AuthPayload {
            password_hash: hash,
            nonce: nonce.to_string(),
        };

        let json = serde_json::to_vec(&auth)?;
        self.transport.send(MessageType::Auth, &json).await?;

        let (msg_type, data) = self.transport.recv().await?;
        if msg_type != MessageType::Auth {
            return Err(anyhow::anyhow!("Expected Auth response"));
        }

        let resp: AuthResponse = serde_json::from_slice(&data)?;
        if resp.success {
            info!("Authentication successful");
        } else {
            warn!("Authentication failed: {}", resp.reason);
        }
        Ok(resp.success)
    }

    pub async fn exchange_capabilities_as_client(
        &self,
        local_cap: &CapabilityPayload,
    ) -> Result<CapabilityPayload> {
        let json = serde_json::to_vec(local_cap)?;
        self.transport
            .send(MessageType::Capability, &json)
            .await?;

        let (msg_type, data) = self.transport.recv().await?;
        if msg_type != MessageType::Capability {
            return Err(anyhow::anyhow!("Expected Capability response"));
        }

        let remote: CapabilityPayload = serde_json::from_slice(&data)?;
        info!(
            "Remote capabilities: {}x{} codec={} fps={}",
            remote.screen_width, remote.screen_height, remote.preferred_codec, remote.max_fps
        );
        Ok(remote)
    }

    pub async fn send_input_event(&self, event_data: &[u8]) -> Result<()> {
        self.transport
            .send(MessageType::InputEvent, event_data)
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
            MessageType::VideoKeyframeReq => Ok(SessionEvent::VideoKeyframeReq),
            MessageType::Heartbeat => Ok(SessionEvent::Heartbeat),
            MessageType::Disconnect => Ok(SessionEvent::Disconnect),
            _ => Err(anyhow::anyhow!("Unexpected message type: {:?}", msg_type)),
        }
    }

}

fn hmac_sha256(password: &str, nonce: &str) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;
    let mac = match HmacSha256::new_from_slice(password.as_bytes()) {
        Ok(m) => m,
        Err(_) => return String::new(),
    };
    let mut mac = mac;
    mac.update(nonce.as_bytes());
    let result = mac.finalize().into_bytes();
    hex::encode(result)
}
