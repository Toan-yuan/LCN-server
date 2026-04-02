use anyhow::Result;
use arboard::Clipboard;
use std::hash::{Hash, Hasher};

pub struct ClipboardSync {
    last_content_hash: u64,
}

impl ClipboardSync {
    pub fn new() -> Self {
        Self {
            last_content_hash: 0,
        }
    }

    pub fn get_text(&self) -> Option<String> {
        let mut clipboard = Clipboard::new().ok()?;
        clipboard.get_text().ok()
    }

    pub fn set_text(&mut self, text: &str) -> Result<()> {
        let mut clipboard = Clipboard::new()?;
        clipboard.set_text(text)?;
        self.last_content_hash = Self::hash_str(text);
        Ok(())
    }

    pub fn has_changed(&mut self) -> Option<String> {
        let text = self.get_text()?;
        let hash = Self::hash_str(&text);
        if hash != self.last_content_hash {
            self.last_content_hash = hash;
            Some(text)
        } else {
            None
        }
    }

    fn hash_str(s: &str) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        s.hash(&mut hasher);
        hasher.finish()
    }
}
