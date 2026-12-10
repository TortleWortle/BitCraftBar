//! Downloaded terrain for traderun routes, kept on disk for a day (user
//! request: "the terrain can likely be cached for a day or so, make a
//! 'clear terrain cache' to clear it"). `<config dir>/bitcraft-tracker/
//! terrain_cache.json`: per chunk its cells and paved tiles, per region
//! its river platforms, each with when it was downloaded.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::core::route::{Chunk, Terrain};
use crate::net::terrain::Fetched;

/// How long downloaded terrain is used (terrain rarely changes; roads and
/// platforms get built).
pub const MAX_AGE: f64 = 24.0 * 3600.0;
/// A chunk no region had (off the map) is asked for again after this.
const MISSING_RETRY: f64 = 3600.0;

#[derive(Clone, Serialize, Deserialize)]
struct CachedChunk {
    at: f64,
    region: i64,
    chunk: Chunk,
    paved: Vec<(i32, i32)>,
}

#[derive(Clone, Serialize, Deserialize)]
struct CachedPlatforms {
    at: f64,
    centers: Vec<(f64, f64)>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct TerrainCache {
    chunks: HashMap<u64, CachedChunk>,
    platforms: HashMap<i64, CachedPlatforms>,
    #[serde(skip)]
    missing: HashMap<u64, f64>,
}

impl TerrainCache {
    fn path() -> Option<std::path::PathBuf> {
        Some(dirs::config_dir()?.join("bitcraft-tracker").join("terrain_cache.json"))
    }

    /// The cache on disk, without what's older than a day.
    pub fn load(now: f64) -> Self {
        let mut cache: TerrainCache = Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        cache.expire(now);
        cache
    }

    fn expire(&mut self, now: f64) {
        self.chunks.retain(|_, c| now - c.at < MAX_AGE);
        self.platforms.retain(|_, p| now - p.at < MAX_AGE);
    }

    /// Writes it (on a thread: a few MB).
    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        let Ok(text) = serde_json::to_string(self) else { return };
        std::thread::spawn(move || {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, text);
        });
    }

    /// Forget everything (the main window's "Clear terrain cache").
    pub fn clear(&mut self) {
        *self = TerrainCache::default();
        if let Some(path) = Self::path() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Chunks cached.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Of these chunks, the ones to download (not cached, or older than a
    /// day; not ones no region had in the last hour).
    pub fn missing(&self, chunks: &[u64], now: f64) -> Vec<u64> {
        chunks
            .iter()
            .copied()
            .filter(|i| self.chunks.get(i).is_none_or(|c| now - c.at >= MAX_AGE))
            .filter(|i| self.missing.get(i).is_none_or(|at| now - at >= MISSING_RETRY))
            .collect()
    }

    pub fn add(&mut self, fetched: Fetched, now: f64) {
        for c in fetched.chunks {
            self.missing.remove(&c.index);
            self.chunks.insert(c.index, CachedChunk { at: now, region: c.region, chunk: c.chunk, paved: c.paved });
        }
        for i in fetched.missing {
            self.missing.insert(i, now);
        }
        for (region, centers) in fetched.platforms {
            self.platforms.insert(region, CachedPlatforms { at: now, centers });
        }
    }

    /// The terrain of these chunks (those cached), with every cached
    /// region's river platforms.
    pub fn terrain(&self, chunks: &[u64]) -> Terrain {
        let mut t = Terrain::default();
        for i in chunks {
            if let Some(c) = self.chunks.get(i) {
                t.chunks.insert(*i, c.chunk.clone());
                t.add_paved(c.paved.iter().copied());
            }
        }
        t.add_platforms(self.platforms.values().flat_map(|p| p.centers.iter().copied()));
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::route::CELLS;
    use crate::net::terrain::FetchedChunk;

    #[test]
    fn missing_expired_and_off_the_map() {
        let mut cache = TerrainCache::default();
        let chunk = Chunk { elevations: vec![0; CELLS], water: vec![0; CELLS], body: vec![0; CELLS] };
        cache.add(
            Fetched {
                chunks: vec![FetchedChunk { index: 5, region: 14, chunk, paved: vec![(1, 1)] }],
                missing: vec![6],
                platforms: vec![(14, vec![(3.0, 3.0)])],
            },
            1000.0,
        );
        assert_eq!(cache.missing(&[5, 6, 7], 1001.0), vec![7]);
        // A day later the chunk is stale; an hour later the missing one is
        // asked again.
        assert_eq!(cache.missing(&[5, 6, 7], 1000.0 + MAX_AGE), vec![5, 6, 7]);
        assert_eq!(cache.terrain(&[5]).chunks.len(), 1);
        cache.expire(1000.0 + MAX_AGE);
        assert_eq!(cache.len(), 0);
    }
}
