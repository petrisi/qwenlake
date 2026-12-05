//! Persistent embedding cache keyed by a hash of (model, text): embed each chunk once, ever.
//! File format: repeated records of [u64 key LE][dim × f32 LE]; append-only.

use std::collections::HashMap;

use std::io::{Read, Write};
use std::path::PathBuf;

pub struct EmbeddingCache {
    path: PathBuf,
    dim: usize,
    map: HashMap<u64, Vec<f32>>,
    pending: Vec<u64>,
}

pub fn key(model: &str, text: &str) -> u64 {
    // FNV-1a is stable across runs and platforms (DefaultHasher is not guaranteed to be).
    let mut h: u64 = 0xcbf29ce484222325;
    for b in model.bytes().chain([0u8]).chain(text.bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}


impl EmbeddingCache {
    pub fn open(model: &str, dim: usize) -> Self {
        let dir = dirs::cache_dir().unwrap_or_else(|| PathBuf::from(".")).join("qwenlake").join("embeddings");
        let path = dir.join(format!("{model}-{dim}.bin"));
        let mut map = HashMap::new();
        if let Ok(mut f) = std::fs::File::open(&path) {
            let mut bytes = vec![];
            let _ = f.read_to_end(&mut bytes);
            let rec = 8 + dim * 4;
            for r in bytes.chunks_exact(rec) {
                let k = u64::from_le_bytes(r[..8].try_into().unwrap());
                let v = r[8..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                map.insert(k, v);
            }
        }
        Self { path, dim, map, pending: vec![] }
    }

    pub fn get(&self, k: u64) -> Option<&Vec<f32>> {
        self.map.get(&k)
    }

    pub fn insert(&mut self, k: u64, v: Vec<f32>) {
        if v.len() == self.dim && self.map.insert(k, v).is_none() {
            self.pending.push(k);
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Append new entries to disk.
    pub fn flush(&mut self) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(self.path.parent().unwrap())?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        let mut buf = Vec::with_capacity(self.pending.len() * (8 + self.dim * 4));
        for k in self.pending.drain(..) {
            buf.extend_from_slice(&k.to_le_bytes());
            for x in &self.map[&k] {
                buf.extend_from_slice(&x.to_le_bytes());
            }
        }
        f.write_all(&buf)
    }
}
