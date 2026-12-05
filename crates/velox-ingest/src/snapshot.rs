use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use arc_swap::{ArcSwap, Guard};
use serde::{Deserialize, Serialize};
use velox_core::{IndexStats, WatchlistEntity, WatchlistIndex};

use crate::error::IngestError;
use crate::load_watchlist_from_path;

/// Metadata describing the currently active watchlist snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotMetadata {
    pub version: u64,
    pub source: String,
    pub loaded_at_unix: u64,
    pub stats: IndexStats,
}

/// Immutable, atomically swappable watchlist snapshot containing the compiled
/// in-memory `WatchlistIndex` and its load metadata.
#[derive(Debug)]
pub struct WatchlistSnapshot {
    pub index: WatchlistIndex,
    pub metadata: SnapshotMetadata,
}

impl WatchlistSnapshot {
    pub fn build(entities: Vec<WatchlistEntity>, version: u64, source: impl Into<String>) -> Self {
        let index = WatchlistIndex::build(entities);
        let stats = index.stats();
        let loaded_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            index,
            metadata: SnapshotMetadata {
                version,
                source: source.into(),
                loaded_at_unix,
                stats,
            },
        }
    }
}

/// Lock-free atomic snapshot holder backed by `ArcSwap`, enabling zero-downtime
/// watchlist reloads while screening threads read concurrently without locks.
pub struct WatchlistStore {
    inner: ArcSwap<WatchlistSnapshot>,
    next_version: AtomicU64,
}

impl WatchlistStore {
    pub fn new_empty() -> Self {
        let snap = WatchlistSnapshot::build(Vec::new(), 0, "empty");
        Self {
            inner: ArcSwap::from_pointee(snap),
            next_version: AtomicU64::new(1),
        }
    }

    pub fn from_entities(entities: Vec<WatchlistEntity>, source: impl Into<String>) -> Self {
        let snap = WatchlistSnapshot::build(entities, 1, source);
        Self {
            inner: ArcSwap::from_pointee(snap),
            next_version: AtomicU64::new(2),
        }
    }

    pub fn from_path(path: &Path) -> Result<Self, IngestError> {
        let entities = load_watchlist_from_path(path)?;
        Ok(Self::from_entities(entities, path.display().to_string()))
    }

    /// Acquire a lock-free guard pointing to the current `WatchlistSnapshot`.
    #[inline]
    pub fn load(&self) -> Guard<Arc<WatchlistSnapshot>> {
        self.inner.load()
    }

    /// Build a new `WatchlistIndex` off the hot path and atomically swap the pointer.
    pub fn swap_entities(
        &self,
        entities: Vec<WatchlistEntity>,
        source: impl Into<String>,
    ) -> Arc<WatchlistSnapshot> {
        let version = self.next_version.fetch_add(1, Ordering::AcqRel);
        let new_snap = Arc::new(WatchlistSnapshot::build(entities, version, source));
        self.inner.store(Arc::clone(&new_snap));
        new_snap
    }

    /// Parse a watchlist file, compile its immutable index, and atomically swap it in.
    pub fn reload_from_path(&self, path: &Path) -> Result<Arc<WatchlistSnapshot>, IngestError> {
        let entities = load_watchlist_from_path(path)?;
        Ok(self.swap_entities(entities, path.display().to_string()))
    }
}
