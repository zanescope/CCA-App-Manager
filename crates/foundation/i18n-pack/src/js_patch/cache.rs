//! Bounded analysis metadata. Never retain the archive, AST,
//! translations, caller predicates, or the mutable points-to graph.
use super::{archive::ModuleScan, ArchiveJsModule, ProtectedSpans};
use hashlink::LinkedHashMap;
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicU64, Ordering::Relaxed},
    Arc, LazyLock, Mutex, OnceLock,
};

pub(super) type Key = [u8; 32];
pub(super) const MIN_ARCHIVE: usize = 1024 * 1024;

/// Trusted host storage. Implementations must authenticate bytes against the
/// supplied key, keep them private, and treat all I/O failures as misses.
pub trait AnalysisCacheStore: Send + Sync {
    fn load(&self, key: &Key) -> Option<Vec<u8>>;
    fn store(&self, key: &Key, bytes: Vec<u8>);
}

static DISK: OnceLock<Box<dyn AnalysisCacheStore>> = OnceLock::new();

/// Install once at manager startup. Library users default to memory only.
pub fn install_analysis_cache(store: Box<dyn AnalysisCacheStore>) -> bool {
    DISK.set(store).is_ok()
}

pub(super) fn disk() -> Option<&'static dyn AnalysisCacheStore> {
    DISK.get().map(Box::as_ref)
}

pub(super) fn disk_key(kind: u8, digest: Key) -> Key {
    Sha256::new()
        .chain_update(b"CCA/js-analysis/v1")
        .chain_update(env!("CCA_ANALYSIS_FINGERPRINT"))
        .chain_update([kind])
        .chain_update(digest)
        .finalize()
        .into()
}

pub(super) fn module_key(module: &ArchiveJsModule) -> Key {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    hash.update(&[u8::from(module.read_only)]);
    hash.update(&(module.relative_path.len() as u64).to_le_bytes());
    hash.update(module.relative_path.as_bytes());
    hash.update(module.source.as_bytes());
    hash.finish()
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

static GRAPH_HITS: AtomicU64 = AtomicU64::new(0);
static GRAPH_DISK_HITS: AtomicU64 = AtomicU64::new(0);
pub(super) static MODULE_DISK_HITS: AtomicU64 = AtomicU64::new(0);
static GRAPH_MISSES: AtomicU64 = AtomicU64::new(0);
pub(super) static MODULE_HITS: AtomicU64 = AtomicU64::new(0);
pub(super) static MODULE_MISSES: AtomicU64 = AtomicU64::new(0);

/// Aggregate counters only, with no file names or input data. Take deltas
/// around an isolated operation when measuring actual reuse.
#[derive(Debug, Copy, Clone, serde::Serialize)]
pub struct AnalysisCacheStats {
    pub graph_hits: u64,
    pub graph_disk_hits: u64,
    pub graph_misses: u64,
    pub module_hits: u64,
    pub module_disk_hits: u64,
    pub module_misses: u64,
}

pub fn analysis_cache_stats() -> AnalysisCacheStats {
    AnalysisCacheStats {
        graph_hits: GRAPH_HITS.load(Relaxed),
        graph_disk_hits: GRAPH_DISK_HITS.load(Relaxed),
        module_disk_hits: MODULE_DISK_HITS.load(Relaxed),
        graph_misses: GRAPH_MISSES.load(Relaxed),
        module_hits: MODULE_HITS.load(Relaxed),
        module_misses: MODULE_MISSES.load(Relaxed),
    }
}

/// Bound both retained variable-size payloads and bookkeeping for tiny entries.
pub(super) struct Cache<T> {
    entries: LinkedHashMap<Key, (Arc<T>, usize)>,
    bytes: usize,
    max_bytes: usize,
    max_entries: usize,
}

impl<T> Cache<T> {
    pub(super) fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            entries: LinkedHashMap::new(),
            bytes: 0,
            max_bytes,
            max_entries,
        }
    }

    pub(super) fn get(&mut self, key: &Key) -> Option<Arc<T>> {
        self.entries
            .to_back(key)
            .map(|(value, _)| Arc::clone(value))
    }

    pub(super) fn insert(&mut self, key: Key, value: &Arc<T>, bytes: usize) {
        if bytes > self.max_bytes {
            return;
        }
        if let Some((_, old)) = self.entries.insert(key, (Arc::clone(value), bytes)) {
            self.bytes -= old;
        }
        self.bytes += bytes;
        while self.entries.len() > self.max_entries || self.bytes > self.max_bytes {
            if let Some((_, (_, removed))) = self.entries.pop_front() {
                self.bytes -= removed;
            }
        }
    }
}

fn graph_cache() -> std::sync::MutexGuard<'static, Cache<ProtectedSpans>> {
    static GRAPHS: LazyLock<Mutex<Cache<ProtectedSpans>>> =
        LazyLock::new(|| Mutex::new(Cache::new(32 * 1024 * 1024, 4)));
    GRAPHS.lock().unwrap_or_else(|err| err.into_inner())
}

fn lookup_locked(
    cache: &mut Cache<ProtectedSpans>,
    key: Key,
    modules: &[ArchiveJsModule],
    scans: &[ModuleScan],
) -> Option<Arc<ProtectedSpans>> {
    if let Some(protected) = cache.get(&key) {
        GRAPH_HITS.fetch_add(1, Relaxed);
        return Some(protected);
    }
    let bytes = disk()?.load(&disk_key(b'g', key))?;
    let spans = Arc::new(super::codec::decode_graph_checked(&bytes, modules, scans)?);
    GRAPH_DISK_HITS.fetch_add(1, Relaxed);
    cache.insert(key, &spans, spans.storage_bytes());
    Some(spans)
}

// A streaming caller may already have released sources. It needs to restore
// them before falling back to a full solve. Only actual solves count as misses.
pub(super) fn lookup_graph(
    key: Key,
    modules: &[ArchiveJsModule],
    scans: &[ModuleScan],
) -> Option<Arc<ProtectedSpans>> {
    lookup_locked(&mut graph_cache(), key, modules, scans)
}

pub(super) fn graph<'a>(
    key: Key,
    modules: &mut std::borrow::Cow<'a, [ArchiveJsModule]>,
    scans: &[ModuleScan],
    analyze: impl FnOnce(&mut std::borrow::Cow<'a, [ArchiveJsModule]>) -> Arc<ProtectedSpans>,
) -> Arc<ProtectedSpans> {
    // Recheck under the solve lock. A concurrent call may have filled the
    // cache while the streaming caller was restoring missing sources.
    let mut cache = graph_cache();
    if let Some(spans) = lookup_locked(&mut cache, key, modules, scans) {
        return spans;
    }
    GRAPH_MISSES.fetch_add(1, Relaxed);
    let spans = analyze(modules);
    if let Some(store) = disk() {
        if let Some(bytes) = super::codec::encode_graph(&spans) {
            store.store(&disk_key(b'g', key), bytes);
        }
    }
    cache.insert(key, &spans, spans.storage_bytes());
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_refreshes_hits_accounts_for_replacements_and_rejects_oversize_entries() {
        let mut cache = Cache::new(10, 2);
        let entry = Arc::new(());
        cache.insert([1; 32], &entry, 6);
        cache.insert([2; 32], &entry, 4);
        cache.get(&[1; 32]).unwrap();
        cache.insert([3; 32], &entry, 1);
        assert!(cache.get(&[2; 32]).is_none());
        cache.insert([1; 32], &entry, 4);
        cache.insert([4; 32], &entry, 11);
        assert_eq!(cache.bytes, 5);
        cache.insert([5; 32], &entry, 7);
        assert_eq!(cache.bytes, 7);
        assert!(cache.get(&[1; 32]).is_none());
        assert!(cache.get(&[3; 32]).is_none());
    }
}
