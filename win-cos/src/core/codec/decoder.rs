use anyhow::Result;
use tracing::warn;

pub struct DecoderConfig {
    pub codec_name: String,
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            codec_name: "h264".into(),
        }
    }
}

pub struct DecodedFrame {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub pts: i64,
}

pub struct VideoDecoder {
    config: DecoderConfig,
    initialized: bool,
}

impl VideoDecoder {
    pub fn new(config: DecoderConfig) -> Self {
        Self {
            config,
            initialized: false,
        }
    }

    pub fn initialize(&mut self) -> Result<()> {
        warn!("VideoDecoder: stub implementation");
        self.initialized = true;
        Ok(())
    }

    pub fn decode(&mut self, _packet_data: &[u8]) -> Option<DecodedFrame> {
        if !self.initialized {
            return None;
        }
        None
    }

    pub fn shutdown(&mut self) {
        self.initialized = false;
    }
}
