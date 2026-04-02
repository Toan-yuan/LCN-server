use super::protocol::*;
use anyhow::Result;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, BufWriter, ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tracing::{info, warn};

use std::time::Duration;

const MAX_PAYLOAD_SIZE: u32 = 32 * 1024 * 1024; // 32MB
const WRITE_BUF_SIZE: usize = 1024 * 1024;
const READ_BUF_SIZE: usize = 512 * 1024;
const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const RECV_TIMEOUT: Duration = Duration::from_secs(60);

struct SendState {
    writer: BufWriter<WriteHalf<tokio_rustls::server::TlsStream<TcpStream>>>,
    seq: u32,
}

pub struct TcpTransport {
    reader: Arc<Mutex<BufReader<ReadHalf<tokio_rustls::server::TlsStream<TcpStream>>>>>,
    sender: Arc<Mutex<SendState>>,
}

impl TcpTransport {
    pub fn from_tls_stream(stream: tokio_rustls::server::TlsStream<TcpStream>) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self {
            reader: Arc::new(Mutex::new(BufReader::with_capacity(READ_BUF_SIZE, reader))),
            sender: Arc::new(Mutex::new(SendState {
                writer: BufWriter::with_capacity(WRITE_BUF_SIZE, writer),
                seq: 0,
            })),
        }
    }

    pub async fn send(&self, msg_type: MessageType, payload: &[u8]) -> Result<()> {
        self.send_inner(msg_type, payload, true).await
    }

    pub async fn send_no_flush(&self, msg_type: MessageType, payload: &[u8]) -> Result<()> {
        self.send_inner(msg_type, payload, false).await
    }

    async fn send_inner(&self, msg_type: MessageType, payload: &[u8], flush: bool) -> Result<()> {
        let mut state = self.sender.lock().await;
        let hdr = PacketBuilder::build_header(msg_type, state.seq, payload.len())
            .ok_or_else(|| anyhow::anyhow!("Payload too large: {} bytes", payload.len()))?;
        state.seq += 1;

        tokio::time::timeout(SEND_TIMEOUT, async {
            state.writer.write_all(&hdr).await?;
            state.writer.write_all(payload).await?;
            if flush {
                state.writer.flush().await?;
            }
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

pub struct TcpServer {
    listener: TcpListener,
    tls_acceptor: tokio_rustls::TlsAcceptor,
}

impl TcpServer {
    pub async fn bind(port: u16) -> Result<Self> {
        let addr = format!("0.0.0.0:{}", port);
        let listener = TcpListener::bind(&addr).await?;

        let tls_acceptor = Self::create_tls_acceptor()?;
        info!("TCP+TLS server listening on {}", addr);
        Ok(Self {
            listener,
            tls_acceptor,
        })
    }

    fn create_tls_acceptor() -> Result<tokio_rustls::TlsAcceptor> {
        let tls_dir = dirs::data_local_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("lcn-server")
            .join("tls");
        let cert_path = tls_dir.join("cert.pem");
        let key_path = tls_dir.join("key.pem");

        let (cert_der, key_der) = if cert_path.exists() && key_path.exists() {
            match Self::load_cert_key(&cert_path, &key_path) {
                Ok(pair) => {
                    info!("Loaded persistent TLS certificate from {:?}", tls_dir);
                    pair
                }
                Err(e) => {
                    warn!("Failed to load saved TLS cert, regenerating: {}", e);
                    Self::generate_and_save_cert(&tls_dir, &cert_path, &key_path)?
                }
            }
        } else {
            info!("Generating new TLS certificate (will persist to {:?})", tls_dir);
            Self::generate_and_save_cert(&tls_dir, &cert_path, &key_path)?
        };

        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)?;

        Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
    }

    fn generate_and_save_cert(
        tls_dir: &std::path::Path,
        cert_path: &std::path::Path,
        key_path: &std::path::Path,
    ) -> Result<(rustls::pki_types::CertificateDer<'static>, rustls::pki_types::PrivateKeyDer<'static>)> {
        let cert = rcgen::generate_simple_self_signed(vec!["lcn-server".to_string()])?;

        let cert_pem = cert.cert.pem();
        let key_pem = cert.key_pair.serialize_pem();

        let _ = std::fs::create_dir_all(tls_dir);
        if let Err(e) = std::fs::write(cert_path, &cert_pem) {
            warn!("Failed to save TLS cert: {}", e);
        }
        if let Err(e) = std::fs::write(key_path, &key_pem) {
            warn!("Failed to save TLS key: {}", e);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(key_path, std::fs::Permissions::from_mode(0o600));
        }

        let cert_der = rustls::pki_types::CertificateDer::from(cert.cert);
        let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()),
        );
        Ok((cert_der, key_der))
    }

    fn load_cert_key(
        cert_path: &std::path::Path,
        key_path: &std::path::Path,
    ) -> Result<(rustls::pki_types::CertificateDer<'static>, rustls::pki_types::PrivateKeyDer<'static>)> {
        let cert_pem = std::fs::read(cert_path)?;
        let key_pem = std::fs::read(key_path)?;

        let cert_der = rustls_pemfile::certs(&mut &cert_pem[..])
            .next()
            .ok_or_else(|| anyhow::anyhow!("No certificate found in PEM"))??;

        let key_der = rustls_pemfile::private_key(&mut &key_pem[..])
            .map_err(|e| anyhow::anyhow!("Failed to parse private key: {}", e))?
            .ok_or_else(|| anyhow::anyhow!("No private key found in PEM"))?;

        Ok((cert_der, key_der))
    }

    pub async fn accept(&self) -> Result<TcpTransport> {
        let (stream, addr) = self.listener.accept().await?;
        let _ = stream.set_nodelay(true);

        let sock_ref = socket2::SockRef::from(&stream);
        let _ = sock_ref.set_send_buffer_size(4 * 1024 * 1024);
        let _ = sock_ref.set_recv_buffer_size(2 * 1024 * 1024);
        let keepalive = socket2::TcpKeepalive::new()
            .with_time(std::time::Duration::from_secs(30))
            .with_interval(std::time::Duration::from_secs(10));
        let _ = sock_ref.set_tcp_keepalive(&keepalive);
        info!("New connection from {}", addr);

        let tls_stream = self.tls_acceptor.accept(stream).await?;
        info!("TLS handshake completed with {}", addr);

        Ok(TcpTransport::from_tls_stream(tls_stream))
    }
}
