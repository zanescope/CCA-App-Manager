//! Pure per-file work can run ahead of archive registration. Replay literal
//! visits on the caller's thread in source visitation order: predicates need
//! not be Sync, pure, or identical across two uses of the same dictionary.
use super::{
    cache::{self, Cache, Key},
    explicit_loader_specs, has_typescript_extension, parse_js, parse_js_for_path, recycle_arena,
    ArchiveJsModule, AstPatcher, JsPatchOptions, LiteralEvent, LiteralIndex, ModuleSyntax,
};
use oxc_allocator::Allocator;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    Arc, LazyLock, Mutex, OnceLock,
};

pub(super) type Specs = Vec<(String, bool)>;

pub(super) struct LocalScan {
    pub syntax: ModuleSyntax,
    pub specs: Specs,
    pub events: Box<[LiteralEvent]>,
}

impl LocalScan {
    fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + std::mem::size_of_val(&*self.events)
            + self.specs.capacity() * std::mem::size_of::<(String, bool)>()
            + self.specs.iter().map(|(s, _)| s.capacity()).sum::<usize>()
    }
}

// Authenticate a whole batch once, then look up each module independently.
// A changed source must not invalidate the other thousands of records.
const MAX_SCANS: usize = 16_384;
struct Snapshot {
    data: Vec<u8>,
    ranges: HashMap<Key, std::ops::Range<usize>>,
}

impl Snapshot {
    fn open(data: Vec<u8>) -> Option<Self> {
        let mut ranges = HashMap::new();
        let mut rest = data.as_slice();
        while !rest.is_empty() {
            if ranges.len() >= MAX_SCANS {
                return None;
            }
            let key: Key = rest.split_off(..32)?.try_into().ok()?;
            let len = u32::from_le_bytes(rest.split_off(..4)?.try_into().ok()?) as usize;
            let start = data.len() - rest.len();
            rest.split_off(..len)?;
            if len == 0 || ranges.insert(key, start..start + len).is_some() {
                return None;
            }
        }
        Some(Self { data, ranges })
    }

    fn encode(results: &[(usize, Key, Arc<LocalScan>)]) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        let mut keys = HashSet::new();
        for (_, key, scan) in results {
            if !keys.insert(*key) {
                continue;
            }
            if keys.len() > MAX_SCANS {
                return None;
            }
            data.extend_from_slice(key);
            let pos = data.len();
            data.extend_from_slice(&[0; 4]);
            super::codec::encode_scan(scan, &mut data)?;
            let len = (data.len() - pos - 4) as u32;
            data[pos..pos + 4].copy_from_slice(&len.to_le_bytes());
        }
        Some(data)
    }
}

pub(super) struct Scanner<'a> {
    index: &'a LiteralIndex<'a>,
    props: &'a [&'a str],
    explicit: bool,
    policy_key: Key,
    snapshot: OnceLock<Option<Snapshot>>,
    dirty: AtomicBool,
    // Scan workers only flag misses. The owning thread saves the snapshot.
    writing: bool,
}

impl<'a> Scanner<'a> {
    pub(super) fn new(index: &'a LiteralIndex<'a>, props: &'a [&'a str], explicit: bool) -> Self {
        // Include slots in deterministic order, not the hash table's order.
        // Predicate results are *never* cached, so no function identities are needed.
        let mut hash = Sha256::new();
        hash.update([u8::from(explicit)]);
        hash.update((props.len() as u64).to_le_bytes());
        for prop in props {
            hash.update((prop.len() as u64).to_le_bytes());
            hash.update(prop.as_bytes());
        }
        for (text, translation) in &index.entries {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
            hash.update([u8::from(translation.is_some())]);
        }
        Self {
            index,
            props,
            explicit,
            policy_key: hash.finalize().into(),
            snapshot: OnceLock::new(),
            dirty: AtomicBool::new(false),
            writing: cache::writer().is_some(),
        }
    }

    fn restore(&self, module: &ArchiveJsModule, key: &Key) -> Option<LocalScan> {
        let store = cache::disk()?;
        let snapshot = self
            .snapshot
            .get_or_init(|| Snapshot::open(store.load(&cache::disk_key(b'm', self.policy_key))?))
            .as_ref()?;
        let range = snapshot.ranges.get(key)?;
        super::codec::decode_scan(
            &snapshot.data[range.clone()],
            &module.source,
            self.index.entries.len(),
            module.read_only,
        )
    }

    pub(super) fn save(&mut self, results: &[(usize, Key, Arc<LocalScan>)]) {
        // Drop the previous buffer before encoding a replacement or solving the graph.
        self.snapshot.take();
        if let Some(store) = cache::writer().filter(|_| self.dirty.load(Relaxed)) {
            if let Some(bytes) = Snapshot::encode(results) {
                store.store(&cache::disk_key(b'm', self.policy_key), bytes);
            }
        }
    }

    fn lookup(
        &self,
        module: &ArchiveJsModule,
        arena: Option<&mut Allocator>,
    ) -> Option<(Key, Arc<LocalScan>)> {
        static SCANS: LazyLock<Mutex<Cache<LocalScan>>> =
            LazyLock::new(|| Mutex::new(Cache::new(24 * 1024 * 1024, MAX_SCANS)));
        let source_key = cache::module_key(module);
        let key = Sha256::new()
            .chain_update(self.policy_key)
            .chain_update(source_key)
            .finalize()
            .into();
        let mut cache = SCANS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(scan) = cache.get(&key) {
            cache::MODULE_HITS.fetch_add(1, Relaxed);
            if self.writing && cache.take_pending(&key) {
                self.dirty.store(true, Relaxed);
            }
            return Some((source_key, scan));
        }
        drop(cache);
        let (scan, pending) = if let Some(scan) = self.restore(module, &source_key) {
            cache::MODULE_DISK_HITS.fetch_add(1, Relaxed);
            (Arc::new(scan), false)
        } else {
            let arena = arena?;
            cache::MODULE_MISSES.fetch_add(1, Relaxed);
            self.dirty.store(true, Relaxed);
            let scan = Arc::new(self.parse(module, arena));
            recycle_arena(arena);
            (scan, !self.writing)
        };
        SCANS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, &scan, scan.bytes(), pending);
        Some((source_key, scan))
    }

    pub(super) fn cached(&self, module: &ArchiveJsModule) -> Option<(Key, Arc<LocalScan>)> {
        self.lookup(module, None)
    }

    pub(super) fn scan(
        &self,
        module: &ArchiveJsModule,
        arena: &mut Allocator,
    ) -> (Key, Arc<LocalScan>) {
        self.lookup(module, Some(arena))
            .expect("an allocator permits parsing on a miss")
    }

    fn parse(&self, module: &ArchiveJsModule, arena: &Allocator) -> LocalScan {
        let typed = has_typescript_extension(&module.relative_path);
        let js = if self.explicit || !typed {
            parse_js(arena, &module.source)
        } else {
            None
        };
        let specs = if self.explicit {
            explicit_loader_specs(js.as_ref())
        } else {
            Vec::new()
        };
        // Loader hints always use JS grammar; actual writable syntax prefers TS.
        let program = if typed {
            parse_js_for_path(arena, &module.relative_path, &module.source)
        } else {
            js
        };
        let syntax = ModuleSyntax::from_program(module, program.as_ref());
        let events = if let Some(program) = program.as_ref().filter(|_| !module.read_only) {
            let options = JsPatchOptions {
                extra_structural_props: self.props,
                extra_skip_literal: None,
            };
            let mut collector = AstPatcher::new(&module.source, self.index, &options);
            collector.events = Some(Vec::new());
            collector.visit_program(program);
            let mut events = collector.events.unwrap();
            // Unknown protected literals have no output of their own. Keep
            // them only if the same span can also produce a dictionary hit.
            if events.iter().any(|e| e.slot == u32::MAX) {
                let matched: std::collections::HashSet<_> = events
                    .iter()
                    .filter(|e| e.slot != u32::MAX)
                    .map(|e| (e.start, e.end))
                    .collect();
                events.retain(|e| e.slot != u32::MAX || matched.contains(&(e.start, e.end)));
            }
            events.into_boxed_slice()
        } else {
            Box::default()
        };
        LocalScan {
            syntax,
            specs,
            events,
        }
    }
}

/// Keep tree lifetimes thread-local. The graph itself remains fully ordered.
/// Only the main thread invokes the callback and it sees the original indices.
pub(super) fn scan_modules(
    modules: &[ArchiveJsModule],
    index: &LiteralIndex<'_>,
    props: &[&str],
    explicit: bool,
    mut accept: impl FnMut(usize, Key, &LocalScan),
) {
    let mut scanner = Scanner::new(index, props, explicit);
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(3)
        .min(modules.len());
    let next = AtomicUsize::new(0);
    let work = || {
        let mut arena = Allocator::default();
        let mut output = Vec::new();
        loop {
            let i = next.fetch_add(1, Relaxed);
            let Some(module) = modules.get(i) else { break };
            let (key, scan) = scanner.scan(module, &mut arena);
            output.push((i, key, scan));
        }
        output
    };
    let mut results = std::thread::scope(|scope| {
        let handles: Vec<_> = (1..workers)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(8 * 1024 * 1024)
                    .spawn_scoped(scope, work)
                    .ok()
            })
            .collect();
        let mut results = work();
        for handle in handles {
            results.extend(handle.join().expect("module scan panicked"));
        }
        results
    });
    results.sort_unstable_by_key(|(idx, ..)| *idx);
    scanner.save(&results);
    for (idx, key, scan) in results {
        accept(idx, key, &scan);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_patch::index_literals;
    use std::collections::BTreeMap;

    #[test]
    fn scan_reuse_includes_path_role_policy_and_ordered_slots() {
        let dictionary = BTreeMap::from([("Quit".to_owned(), "Exit".to_owned())]);
        let index = index_literals(&dictionary);
        let scanner = Scanner::new(&index, &[], true);
        let mut arena = Allocator::default();
        let mut module = ArchiveJsModule {
            relative_path: "policy/cache-spec.js".into(),
            source: "import './side'; const view = {label: 'Quit'}".into(),
            read_only: false,
        };
        let (key, first) = scanner.scan(&module, &mut arena);
        assert_eq!(first.specs, [("./side".to_owned(), true)]);
        assert!(!first.events.is_empty());
        let (_, second) = scanner.scan(&module, &mut arena);
        assert!(Arc::ptr_eq(&first, &second));
        let (_, changed) = Scanner::new(&index, &["label"], true).scan(&module, &mut arena);
        assert!(!Arc::ptr_eq(&first, &changed));
        let (_, no_loader) = Scanner::new(&index, &[], false).scan(&module, &mut arena);
        assert!(no_loader.specs.is_empty());
        let other = BTreeMap::from([("New".to_owned(), "新建".to_owned())]);
        let (_, other) = Scanner::new(&index_literals(&other), &[], true).scan(&module, &mut arena);
        assert!(!Arc::ptr_eq(&first, &other));
        module.read_only = true;
        let (read_key, read) = scanner.scan(&module, &mut arena);
        assert!(read.events.is_empty());
        assert_ne!(key, read_key);
        module.relative_path.push('x');
        assert_ne!(read_key, cache::module_key(&module));
    }
}
