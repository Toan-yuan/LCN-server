use anyhow::Result;
use tracing::warn;

pub struct EncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: i32,
    pub bitrate_kbps: i32,
    pub keyframe_interval: i32,
    pub codec_name: String,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate_kbps: 10000,
            keyframe_interval: 60,
            codec_name: "h264".into(),
        }
    }
}

pub struct EncodedPacket {
    pub data: Vec<u8>,
    pub pts: i64,
    pub dts: i64,
    pub is_keyframe: bool,
}

pub struct VideoEncoder {
    config: EncoderConfig,
    initialized: bool,
}

impl VideoEncoder {
    pub fn new(config: EncoderConfig) -> Self {
        Self {
            config,
            initialized: false,
        }
    }

    pub fn initialize(&mut self) -> Result<()> {
        warn!("VideoEncoder: stub implementation");
        self.initialized = true;
        Ok(())
    }

    pub fn encode(&mut self, _data: &[u8], _width: u32, _height: u32) -> Option<EncodedPacket> {
        if !self.initialized {
            return None;
        }
        None
    }

    pub fn request_keyframe(&mut self) {
        // TODO
    }

    pub fn shutdown(&mut self) {
        self.initialized = false;
    }
}
