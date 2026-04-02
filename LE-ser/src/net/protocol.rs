use bytes::{Buf, BufMut, Bytes, BytesMut};
use thiserror::Error;

pub const LCNP_MAGIC: [u8; 3] = [0x4C, 0x43, 0x4E]; // "LCN"
pub const LCNP_VERSION: u8 = 1;
pub const LCNP_DEFAULT_PORT: u16 = 17520;
pub const LCNP_HEADER_SIZE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageType {
    Handshake = 0x01,
    Auth = 0x02,
    AuthChallenge = 0x05,
    SessionCtrl = 0x03,
    Capability = 0x04,
    VideoFrame = 0x10,
    VideoKeyframeReq = 0x11,
    InputEvent = 0x20,
    Clipboard = 0x30,
    FileHeader = 0x40,
    FileChunk = 0x41,
    FileAck = 0x42,
    Heartbeat = 0xF0,
    Disconnect = 0xFF,
}

impl TryFrom<u8> for MessageType {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::Handshake),
            0x02 => Ok(Self::Auth),
            0x05 => Ok(Self::AuthChallenge),
            0x03 => Ok(Self::SessionCtrl),
            0x04 => Ok(Self::Capability),
            0x10 => Ok(Self::VideoFrame),
            0x11 => Ok(Self::VideoKeyframeReq),
            0x20 => Ok(Self::InputEvent),
            0x30 => Ok(Self::Clipboard),
            0x40 => Ok(Self::FileHeader),
            0x41 => Ok(Self::FileChunk),
            0x42 => Ok(Self::FileAck),
            0xF0 => Ok(Self::Heartbeat),
            0xFF => Ok(Self::Disconnect),
            _ => Err(ProtocolError::UnknownMessageType(value)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PacketHeader {
    pub magic: [u8; 3],
    pub version: u8,
    pub msg_type: u8,
    pub reserved: u8,
    pub flags: u16,
    pub sequence: u32,
    pub payload_length: u32,
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("invalid magic bytes")]
    InvalidMagic,
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("unknown message type: 0x{0:02X}")]
    UnknownMessageType(u8),
    #[error("buffer too short: need {need} bytes, got {got}")]
    BufferTooShort { need: usize, got: usize },
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub struct PacketBuilder;

pub const MAX_PAYLOAD_SEND: usize = 32 * 1024 * 1024;

impl PacketBuilder {
    pub fn build(msg_type: MessageType, seq: u32, payload: &[u8]) -> Option<Bytes> {
        if payload.len() > MAX_PAYLOAD_SEND {
            return None;
        }
        let mut buf = BytesMut::with_capacity(LCNP_HEADER_SIZE + payload.len());

        buf.put_slice(&LCNP_MAGIC);
        buf.put_u8(LCNP_VERSION);
        buf.put_u8(msg_type as u8);
        buf.put_u8(0); // reserved
        buf.put_u16(0); // flags
        buf.put_u32(seq);
        buf.put_u32(payload.len() as u32);
        buf.put_slice(payload);

        Some(buf.freeze())
    }

    pub fn build_header(msg_type: MessageType, seq: u32, payload_len: usize) -> Option<[u8; LCNP_HEADER_SIZE]> {
        if payload_len > MAX_PAYLOAD_SEND {
            return None;
        }
        let mut hdr = [0u8; LCNP_HEADER_SIZE];
        hdr[0..3].copy_from_slice(&LCNP_MAGIC);
        hdr[3] = LCNP_VERSION;
        hdr[4] = msg_type as u8;
        hdr[5] = 0; // reserved
        hdr[6..8].copy_from_slice(&0u16.to_be_bytes()); // flags
        hdr[8..12].copy_from_slice(&seq.to_be_bytes());
        hdr[12..16].copy_from_slice(&(payload_len as u32).to_be_bytes());
        Some(hdr)
    }

    pub fn parse_header(data: &[u8]) -> Result<PacketHeader, ProtocolError> {
        if data.len() < LCNP_HEADER_SIZE {
            return Err(ProtocolError::BufferTooShort {
                need: LCNP_HEADER_SIZE,
                got: data.len(),
            });
        }

        let mut buf = &data[..LCNP_HEADER_SIZE];

        let mut magic = [0u8; 3];
        magic.copy_from_slice(&buf[..3]);
        buf.advance(3);

        if magic != LCNP_MAGIC {
            return Err(ProtocolError::InvalidMagic);
        }

        let version = buf.get_u8();
        if version != LCNP_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }

        let msg_type = buf.get_u8();
        let reserved = buf.get_u8();
        let flags = buf.get_u16();
        let sequence = buf.get_u32();
        let payload_length = buf.get_u32();

        Ok(PacketHeader {
            magic,
            version,
            msg_type,
            reserved,
            flags,
            sequence,
            payload_length,
        })
    }

    pub fn validate_header(header: &PacketHeader) -> bool {
        header.magic == LCNP_MAGIC && header.version == LCNP_VERSION
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_header_size() {
        assert_eq!(LCNP_HEADER_SIZE, 16);
    }

    #[test]
    fn test_build_and_parse() {
        let payload = vec![0x01, 0x02, 0x03, 0x04];
        let packet = PacketBuilder::build(MessageType::Handshake, 42, &payload).unwrap();

        assert_eq!(packet.len(), LCNP_HEADER_SIZE + payload.len());

        let header = PacketBuilder::parse_header(&packet).unwrap();
        assert_eq!(header.magic, LCNP_MAGIC);
        assert_eq!(header.version, LCNP_VERSION);
        assert_eq!(header.msg_type, MessageType::Handshake as u8);
        assert_eq!(header.sequence, 42);
        assert_eq!(header.payload_length, 4);
    }

    #[test]
    fn test_empty_payload() {
        let packet = PacketBuilder::build(MessageType::Heartbeat, 1, &[]).unwrap();
        assert_eq!(packet.len(), LCNP_HEADER_SIZE);

        let header = PacketBuilder::parse_header(&packet).unwrap();
        assert_eq!(header.payload_length, 0);
        assert_eq!(header.msg_type, MessageType::Heartbeat as u8);
    }

    #[test]
    fn test_invalid_magic() {
        let bad_data = vec![0u8; LCNP_HEADER_SIZE];
        assert!(PacketBuilder::parse_header(&bad_data).is_err());
    }

    #[test]
    fn test_too_short_data() {
        let short_data = vec![0x4C, 0x43];
        assert!(PacketBuilder::parse_header(&short_data).is_err());
    }

    #[test]
    fn test_build_header_roundtrip() {
        let hdr = PacketBuilder::build_header(MessageType::VideoFrame, 99, 4096).unwrap();
        let parsed = PacketBuilder::parse_header(&hdr).unwrap();
        assert_eq!(parsed.magic, LCNP_MAGIC);
        assert_eq!(parsed.version, LCNP_VERSION);
        assert_eq!(parsed.msg_type, MessageType::VideoFrame as u8);
        assert_eq!(parsed.sequence, 99);
        assert_eq!(parsed.payload_length, 4096);
    }

    #[test]
    fn test_build_header_matches_build() {
        let payload = vec![0xAA; 128];
        let full = PacketBuilder::build(MessageType::Clipboard, 7, &payload).unwrap();
        let hdr_only = PacketBuilder::build_header(MessageType::Clipboard, 7, payload.len()).unwrap();
        assert_eq!(&full[..LCNP_HEADER_SIZE], &hdr_only[..]);
    }

    #[test]
    fn test_build_header_too_large() {
        assert!(PacketBuilder::build_header(MessageType::FileChunk, 0, MAX_PAYLOAD_SEND + 1).is_none());
    }

    #[test]
    fn test_all_message_types() {
        let types = [
            MessageType::Handshake,
            MessageType::Auth,
            MessageType::SessionCtrl,
            MessageType::VideoFrame,
            MessageType::InputEvent,
            MessageType::Clipboard,
            MessageType::FileHeader,
            MessageType::Heartbeat,
            MessageType::Disconnect,
        ];

        for (seq, msg_type) in types.iter().enumerate() {
            let packet = PacketBuilder::build(*msg_type, seq as u32, &[]).unwrap();
            let header = PacketBuilder::parse_header(&packet).unwrap();
            assert_eq!(header.msg_type, *msg_type as u8);
        }
    }
}
