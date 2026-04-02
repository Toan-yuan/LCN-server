use anyhow::{Context, Result};
use scrap::{Capturer, Display};
use std::io::ErrorKind::WouldBlock;
use std::time::Instant;
use tracing::{error, info, warn};

#[allow(dead_code)]
pub struct CapturedFrame {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub timestamp: Instant,
}

pub struct ScreenCapturer {
    capturer: Option<Capturer>,
    width: u32,
    height: u32,
    monitor_index: usize,
}

impl ScreenCapturer {
    pub fn new() -> Self {
        Self {
            capturer: None,
            width: 0,
            height: 0,
            monitor_index: 0,
        }
    }

    pub fn initialize(&mut self, monitor_index: i32) -> Result<()> {
        self.monitor_index = monitor_index.max(0) as usize;

        let displays = Display::all().context("Failed to enumerate displays")?;
        if displays.is_empty() {
            return Err(anyhow::anyhow!("No displays found"));
        }

        let idx = self.monitor_index.min(displays.len() - 1);
        let display = displays
            .into_iter()
            .nth(idx)
            .context("Display index out of range")?;

        self.width = display.width() as u32;
        self.height = display.height() as u32;

        let capturer = Capturer::new(display).context("Failed to create screen capturer")?;

        info!(
            "Screen capturer initialized: monitor={}, resolution={}x{}",
            idx, self.width, self.height
        );

        self.capturer = Some(capturer);
        Ok(())
    }

    #[allow(dead_code)]
    pub fn capture(&mut self) -> Option<CapturedFrame> {
        let capturer = self.capturer.as_mut()?;
        if self.height == 0 || self.width == 0 {
            return None;
        }

        match capturer.frame() {
            Ok(frame) => {
                let h = self.height as usize;
                if frame.len() % h != 0 {
                    warn!("capture(): frame length {} not divisible by height {}, skipping", frame.len(), h);
                    return None;
                }
                let stride = frame.len() / h;
                Some(CapturedFrame {
                    data: frame.to_vec(),
                    width: self.width,
                    height: self.height,
                    stride,
                    timestamp: Instant::now(),
                })
            }
            Err(e) => {
                if e.kind() == WouldBlock {
                    return None;
                }
                warn!("Capture error: {}", e);
                None
            }
        }
    }

    /// Capture into a pre-allocated buffer, avoiding repeated large allocations.
    /// Returns (width, height, stride) on success, or None if no frame available.
    pub fn capture_into(&mut self, buf: &mut Vec<u8>) -> Option<(u32, u32, usize)> {
        let capturer = self.capturer.as_mut()?;
        if self.height == 0 || self.width == 0 {
            return None;
        }

        match capturer.frame() {
            Ok(frame) => {
                let h = self.height as usize;
                if frame.len() % h != 0 {
                    warn!("Frame data length {} not divisible by height {}, skipping", frame.len(), h);
                    return None;
                }
                let stride = frame.len() / h;
                buf.clear();
                buf.extend_from_slice(&frame);
                Some((self.width, self.height, stride))
            }
            Err(e) => {
                if e.kind() == WouldBlock {
                    return None;
                }
                warn!("Capture error: {}", e);
                None
            }
        }
    }

    #[allow(dead_code)]
    pub fn resolution(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[allow(dead_code)]
    pub fn is_initialized(&self) -> bool {
        self.capturer.is_some()
    }

    pub fn list_monitors() -> Vec<(usize, u32, u32)> {
        match Display::all() {
            Ok(displays) => displays
                .iter()
                .enumerate()
                .map(|(i, d)| (i, d.width() as u32, d.height() as u32))
                .collect(),
            Err(e) => {
                error!("Failed to list monitors: {}", e);
                Vec::new()
            }
        }
    }

    #[allow(dead_code)]
    pub fn shutdown(&mut self) {
        self.capturer = None;
        info!("Screen capturer shut down");
    }
}
