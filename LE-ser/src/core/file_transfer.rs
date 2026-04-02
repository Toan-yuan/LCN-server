use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const FILE_CHUNK_SIZE: usize = 256 * 1024; // 256KB per chunk
pub const MAX_FILE_SIZE: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileHeaderPayload {
    pub file_id: String,
    pub file_name: String,
    pub file_size: u64,
    pub chunk_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChunkPayload {
    pub file_id: String,
    pub chunk_index: u32,
    #[serde(with = "base64_vec")]
    pub data: Vec<u8>,
}

mod base64_vec {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(data: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(data))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let val = serde::de::Deserialize::deserialize(d)?;
        match val {
            serde_json::Value::String(ref b64) => STANDARD
                .decode(b64)
                .map_err(serde::de::Error::custom),
            serde_json::Value::Array(arr) => arr
                .iter()
                .map(|v| v.as_u64().map(|n| n as u8).ok_or_else(|| serde::de::Error::custom("invalid byte")))
                .collect(),
            _ => Err(serde::de::Error::custom("expected string or array")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileAckPayload {
    pub file_id: String,
    pub accepted: bool,
    pub chunks_received: u32,
    pub error: String,
}

pub struct FileReceiver {
    pub file_id: String,
    pub file_name: String,
    pub file_size: u64,
    pub chunk_count: u32,
    pub chunks_received: u32,
    pub data: Vec<u8>,
    pub save_dir: PathBuf,
    received_set: Vec<bool>,
}

impl FileReceiver {
    pub fn new(header: &FileHeaderPayload, save_dir: PathBuf) -> Self {
        if header.file_size > MAX_FILE_SIZE {
            return Self {
                file_id: header.file_id.clone(),
                file_name: header.file_name.clone(),
                file_size: header.file_size,
                chunk_count: 0,
                chunks_received: 0,
                data: Vec::new(),
                save_dir,
                received_set: Vec::new(),
            };
        }

        let file_size_usize = header.file_size as usize;
        let expected_chunks = if header.file_size == 0 {
            0u32
        } else {
            ((file_size_usize + FILE_CHUNK_SIZE - 1) / FILE_CHUNK_SIZE) as u32
        };
        let chunk_count = if header.chunk_count == expected_chunks {
            header.chunk_count
        } else {
            expected_chunks
        };

        let mut data = Vec::new();
        data.resize(file_size_usize, 0u8);
        Self {
            file_id: header.file_id.clone(),
            file_name: header.file_name.clone(),
            file_size: header.file_size,
            chunk_count,
            chunks_received: 0,
            data,
            save_dir,
            received_set: vec![false; chunk_count as usize],
        }
    }

    pub fn receive_chunk(&mut self, chunk: &FileChunkPayload) -> bool {
        if chunk.file_id != self.file_id {
            return false;
        }
        if self.file_size > MAX_FILE_SIZE {
            return false;
        }
        if self.chunk_count == 0 {
            return true;
        }
        if chunk.chunk_index >= self.chunk_count {
            return false;
        }
        if self.received_set[chunk.chunk_index as usize] {
            return false;
        }
        let offset = chunk.chunk_index as usize * FILE_CHUNK_SIZE;
        let end = offset + chunk.data.len();
        if end > self.data.len() {
            return false;
        }
        self.data[offset..end].copy_from_slice(&chunk.data);
        self.received_set[chunk.chunk_index as usize] = true;
        self.chunks_received += 1;
        self.chunks_received >= self.chunk_count
    }

    pub fn save(&self) -> std::io::Result<PathBuf> {
        if self.data.len() as u64 != self.file_size {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "File size mismatch: expected {} bytes, got {}",
                    self.file_size,
                    self.data.len()
                ),
            ));
        }

        let safe_name = std::path::Path::new(&self.file_name)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();

        if safe_name.is_empty() || safe_name == "." || safe_name == ".." {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid file name",
            ));
        }

        std::fs::create_dir_all(&self.save_dir)?;
        let path = self.save_dir.join(&safe_name);
        let path = if path.exists() {
            let stem = std::path::Path::new(&safe_name)
                .file_stem().unwrap_or_default().to_string_lossy().to_string();
            let ext = std::path::Path::new(&safe_name)
                .extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            let mut n = 1u32;
            loop {
                let candidate = self.save_dir.join(format!("{}_{}{}", stem, n, ext));
                if !candidate.exists() { break candidate; }
                n += 1;
                if n > 9999 {
                    return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "Too many files with same name"));
                }
            }
        } else {
            path
        };
        std::fs::write(&path, &self.data)?;
        Ok(path)
    }

    pub fn progress(&self) -> f32 {
        if self.chunk_count == 0 {
            return 1.0;
        }
        self.chunks_received as f32 / self.chunk_count as f32
    }
}

pub struct FileSender {
    pub file_id: String,
    pub file_name: String,
    pub file_size: u64,
    pub chunk_count: u32,
    pub data: Vec<u8>,
}

impl FileSender {
    pub fn from_path(path: &std::path::Path) -> std::io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        if meta.len() > MAX_FILE_SIZE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "File too large: {} bytes (max {} bytes)",
                    meta.len(),
                    MAX_FILE_SIZE
                ),
            ));
        }
        let data = std::fs::read(path)?;
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let file_size = data.len() as u64;
        let chunk_count = ((file_size as usize + FILE_CHUNK_SIZE - 1) / FILE_CHUNK_SIZE) as u32;
        let file_id = uuid::Uuid::new_v4().to_string();

        Ok(Self {
            file_id,
            file_name,
            file_size,
            chunk_count,
            data,
        })
    }

    pub fn header(&self) -> FileHeaderPayload {
        FileHeaderPayload {
            file_id: self.file_id.clone(),
            file_name: self.file_name.clone(),
            file_size: self.file_size,
            chunk_count: self.chunk_count,
        }
    }

    pub fn chunk(&self, index: u32) -> Option<FileChunkPayload> {
        let start = index as usize * FILE_CHUNK_SIZE;
        if start >= self.data.len() {
            return None;
        }
        let end = (start + FILE_CHUNK_SIZE).min(self.data.len());
        Some(FileChunkPayload {
            file_id: self.file_id.clone(),
            chunk_index: index,
            data: self.data[start..end].to_vec(),
        })
    }
}
