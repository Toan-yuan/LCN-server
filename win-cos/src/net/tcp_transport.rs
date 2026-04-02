use super::protocol::*;
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, BufWriter, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tracing::{info, warn};

use std::time::Duration;

const MAX_PAYLOAD_SIZE: u32 = 32 * 1024 * 1024; // 32MB
const WRITE_BUF_SIZE: usize = 512 * 1024;
const READ_BUF_SIZE: usize = 1024 * 1024;
const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const RECV_TIMEOUT: Duration = Duration::from_secs(60);

struct SendState {
    writer: BufWriter<WriteHalf<tokio_rustls::client::TlsStream<TcpStream>>>,
    seq: u32,
}

pub struct TcpTransport {
    reader: Arc<Mutex<BufReader<ReadHalf<tokio_rustls::client::TlsStream<TcpStream>>>>>,
    sender: Arc<Mutex<SendState>>,
}

impl TcpTransport {
    pub async fn connect(host: &str, port: u16) -> Result<Self> {
        let addr = format!("{}:{}", host, port);
        let stream = TcpStream::connect(&addr).await?;
        stream.set_nodelay(true)?;

        let sock_ref = socket2::SockRef::from(&stream);
        let _ = sock_ref.set_send_buffer_size(2 * 1024 * 1024);
        let _ = sock_ref.set_recv_buffer_size(4 * 1024 * 1024);
        let keepalive = socket2::TcpKeepalive::new()
            .with_time(std::time::Duration::from_secs(30))
            .with_interval(std::time::Duration::from_secs(10));
        let _ = sock_ref.set_tcp_keepalive(&keepalive);
        info!("TCP connected to {}", addr);

        let host_key = format!("{}:{}", host, port);
        let fingerprint_store = FingerprintStore::load();
        let known_fp = fingerprint_store.get(&host_key);
        let verifier = TofuVerifier::new(known_fp.clone());

        let config = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();

        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let domain = rustls::pki_types::ServerName::try_from("lcn-server".to_string())?;
        let tls_stream = connector.connect(domain, stream).await?;
        info!("TLS handshake completed with {}", addr);

        let (_, conn) = tls_stream.get_ref();
        let certs = conn.peer_certificates()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Server presented no TLS certificate, rejecting connection"))?;
        if let Some(cert) = certs.first() {
            let fp = cert_fingerprint(cert.as_ref());
            if known_fp.is_none() {
                let mut store = FingerprintStore::load();
                store.set(&host_key, &fp);
                store.save();
                info!("TOFU: saved certificate fingerprint for {}", host_key);
            }
        }

        let (reader, writer) = tokio::io::split(tls_stream);

        Ok(Self {
            reader: Arc::new(Mutex::new(BufReader::with_capacity(READ_BUF_SIZE, reader))),
            sender: Arc::new(Mutex::new(SendState {
                writer: BufWriter::with_capacity(WRITE_BUF_SIZE, writer),
                seq: 0,
            })),
        })
    }

    pub async fn send(&self, msg_type: MessageType, payload: &[u8]) -> Result<()> {
        let mut state = self.sender.lock().await;
        let hdr = PacketBuilder::build_header(msg_type, state.seq, payload.len())
            .ok_or_else(|| anyhow::anyhow!("Payload too large: {} bytes", payload.len()))?;
        state.seq += 1;

        tokio::time::timeout(SEND_TIMEOUT, async {
            state.writer.write_all(&hdr).await?;
            state.writer.write_all(payload).await?;
            state.writer.flush().await?;
            Ok::<(), anyhow::Error>(())
        })
        .await
        .map_err(|_| anyhow::anyhow!("Send timed out after {:?}", SEND_TIMEOUT))??;
        Ok(())
    }

    pub async fn recv(&self) -> Result<(MessageType, Vec<u8>)> {
        let mut reader = self.reader.lock().await;

        let mut header_buf = [0u8; LCNP_HEADER_SIZE];
        tokio::time::timeout(RECV_TIMEOUT, reader.read_exact(&mut header_buf))
            .await
            .map_err(|_| anyhow::anyhow!("Recv header timed out after {:?}", RECV_TIMEOUT))??;

        let header = PacketBuilder::parse_header(&header_buf)
            .map_err(|e| anyhow::anyhow!("Invalid header: {}", e))?;

        let msg_type = MessageType::try_from(header.msg_type)
            .map_err(|e| anyhow::anyhow!("Unknown message type: {}", e))?;

        if header.payload_length > MAX_PAYLOAD_SIZE {
            return Err(anyhow::anyhow!(
                "Payload too large: {} bytes (max {})",
                header.payload_length,
                MAX_PAYLOAD_SIZE
            ));
        }

        let mut payload = vec![0u8; header.payload_length as usize];
        if !payload.is_empty() {
            tokio::time::timeout(RECV_TIMEOUT, reader.read_exact(&mut payload))
                .await
                .map_err(|_| anyhow::anyhow!("Recv payload timed out after {:?}", RECV_TIMEOUT))??;
        }

        Ok((msg_type, payload))
    }
}

fn cert_fingerprint(der: &[u8]) -> String {
    let hash = Sha256::digest(der);
    hex::encode(hash)
}

#[derive(Debug)]
struct TofuVerifier {
    known_fingerprint: Option<String>,
}

impl TofuVerifier {
    fn new(known_fingerprint: Option<String>) -> Self {
        Self { known_fingerprint }
    }
}

impl rustls::client::danger::ServerCertVerifier for TofuVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if let Some(ref known) = self.known_fingerprint {
            let fp = cert_fingerprint(end_entity.as_ref());
            if fp != *known {
                warn!(
                    "TLS certificate fingerprint mismatch! Expected: {}, Got: {}",
                    known, fp
                );
                return Err(rustls::Error::General(
                    "Certificate fingerprint changed since first connection (possible MITM)"
                        .into(),
                ));
            }
            info!("TLS certificate fingerprint verified (TOFU)");
        }
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

struct FingerprintStore {
    map: HashMap<String, String>,
    path: PathBuf,
}

impl FingerprintStore {
    fn store_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("lcn-viewer")
            .join("known_hosts.json")
    }

    fn load() -> Self {
        let path = Self::store_path();
        let map = if path.exists() {
            match std::fs::read_to_string(&path) {
                Ok(content) => match serde_json::from_str::<HashMap<String, String>>(&content) {
                    Ok(m) => m,
                    Err(e) => {
                        warn!("known_hosts.json is corrupted ({}), refusing to clear — fix or delete the file manually: {:?}", e, path);
                        HashMap::new()
                    }
                },
                Err(e) => {
                    warn!("Failed to read known_hosts.json: {} — {:?}", e, path);
                    HashMap::new()
                }
            }
        } else {
            HashMap::new()
        };
        Self { map, path }
    }

    fn get(&self, host_key: &str) -> Option<String> {
        self.map.get(host_key).cloned()
    }

    fn set(&mut self, host_key: &str, fingerprint: &str) {
        self.map
            .insert(host_key.to_string(), fingerprint.to_string());
    }

    fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.map) {
            if let Err(e) = std::fs::write(&self.path, json) {
                warn!("Failed to save known_hosts: {}", e);
            }
        }
    }
}
