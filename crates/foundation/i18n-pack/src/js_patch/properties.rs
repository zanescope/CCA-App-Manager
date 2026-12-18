//! Ordered property reads and writes for the cross-module taint graph.
use super::{TaintPropKey, ValueEdges};
use compact_str::ToCompactString;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::Arc;

// The first block grows normally for small scripts. Additional blocks keep
// multi-million-edge tables from doubling their entire reserved capacity.
const BLOCK: usize = 16 * 1024;
const INTERN_LIMIT: usize = 65_536;
const INDEX_LIMIT: usize = 4096;
const SHORT_BITS: u32 = 11;

// Seven UTF-8 bytes plus their length form an exact key, including embedded
// zeros. Multiplication only picks a cache slot; different keys in the same
// slot still use the regular interner.
fn short_key(name: &str) -> (usize, u64) {
    let mut bytes = [0; 8];
    bytes[..name.len()].copy_from_slice(name.as_bytes());
    bytes[7] = name.len() as u8;
    let key = u64::from_le_bytes(bytes);
    let slot = key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - SHORT_BITS);
    (slot as usize, key)
}

// Most dynamic writes target arguments[i] or a wildcard. Keep their exact
// identities in one word without storing a second copy of the string key.
// Encoding depends only on the triple, never on the state of the interner.
#[derive(Default)]
pub(super) struct WriteIndex {
    compact: HashSet<u64>,
    other: HashSet<(usize, usize, TaintPropKey)>,
}

impl WriteIndex {
    fn pack(value: usize, alloc: usize, key: &TaintPropKey) -> Option<u64> {
        const BITS: u32 = 29;
        if (value | alloc) >= 1 << BITS {
            return None;
        }
        let tag = match key {
            TaintPropKey::Any => 0,
            TaintPropKey::Named(name) => match name.as_bytes() {
                [n @ b'0'..=b'9'] => 1 + (n - b'0'),
                [t @ b'1'..=b'5', n @ b'0'..=b'9'] => 1 + 10 * (t - b'0') + (n - b'0'),
                _ => return None,
            },
        };
        Some((u64::from(tag) << (2 * BITS)) | ((alloc as u64) << BITS) | value as u64)
    }

    pub(super) fn insert(&mut self, value: usize, alloc: usize, key: &TaintPropKey) -> bool {
        if let Some(id) = Self::pack(value, alloc, key) {
            self.compact.insert(id)
        } else {
            self.other.insert((value, alloc, key.clone()))
        }
    }
}

// Keep early, widely shared names in the primary index. Later modules also
// repeat local names. Two slots per bucket keep a hot name through single
// collisions, with at most 2 MiB of additional index per property table.
const MAX_RECENT_BUCKETS: usize = 1 << 17;
#[derive(Clone, Copy, Default)]
struct NameSlot {
    hash: u32,
    id: u32,
}

#[derive(Default)]
struct RecentNames(Vec<[NameSlot; 2]>);

impl RecentNames {
    fn bucket(&mut self, hash: u32, count: usize) -> &mut [NameSlot; 2] {
        let len = self.0.len();
        if len < MAX_RECENT_BUCKETS && count >= len {
            let size = (len * 2).max(64);
            let mut grown = vec![[NameSlot::default(); 2]; size];
            // On doubling, buckets can only split. Replay older entries first
            // to preserve recency without hashing the original strings again.
            for &[newer, older] in &self.0 {
                for entry in [older, newer] {
                    if entry.id != 0 {
                        let bucket = &mut grown[entry.hash as usize & (size - 1)];
                        *bucket = [entry, bucket[0]];
                    }
                }
            }
            self.0 = grown;
        }
        let index = hash as usize & (self.0.len() - 1);
        &mut self.0[index]
    }
}

#[derive(Default)]
pub(super) struct PropertyEdges {
    // Keep the same packed endpoint representation as the value graph.
    // Once protection no longer needs property names, hand over the entire
    // table without re-encoding the read edges or copying their endpoints.
    pairs: ValueEdges,
    key_blocks: Vec<Vec<u32>>,
    wide: Vec<(usize, usize, TaintPropKey)>,
    keys: Vec<TaintPropKey>,
    names: HashMap<Arc<str>, u32>,
    recent: RecentNames,
    short: Vec<(u64, u32)>,
    // Numeric property names used by array literals and mapped arguments.
    // Zero is Any and can never be a named key.
    positions: Vec<u32>,
}

impl PropertyEdges {
    pub(super) fn into_endpoints(self) -> impl Iterator<Item = (usize, usize)> {
        self.pairs
            .into_iter()
            .chain(self.wide.into_iter().map(|(a, b, _)| (a, b)))
    }

    pub(super) fn into_pairs(mut self) -> ValueEdges {
        for (src, dst, _) in self.wide {
            self.pairs.push((src, dst));
        }
        self.pairs
    }

    pub(super) fn len(&self) -> usize {
        self.pairs.len() + self.wide.len()
    }

    fn named_id(&mut self, name: &str, own: impl FnOnce() -> Arc<str>) -> Option<u32> {
        // Minified bundles repeat short names across millions of accesses.
        // Keep small modules on the single-index path.
        if name.len() <= 7 && self.names.len() >= 1024 {
            let (slot, packed) = short_key(name);
            if self.short.is_empty() {
                self.short.resize(1 << SHORT_BITS, (0, 0));
            }
            let (cached, id) = self.short[slot];
            if cached == packed && id != 0 {
                return Some(id);
            }
            let id = self.intern_name(name, own)?;
            self.short[slot] = (packed, id);
            return Some(id);
        }
        self.intern_name(name, own)
    }

    fn intern_name(&mut self, name: &str, own: impl FnOnce() -> Arc<str>) -> Option<u32> {
        if let Some(&id) = self.names.get(name) {
            return Some(id);
        }
        // Reserve zero for Any, distinct even from a literal "*" or an empty name.
        if self.keys.is_empty() {
            self.keys.push(TaintPropKey::Any);
        }
        let recent = if self.names.len() == INTERN_LIMIT {
            let hash = self.names.hasher().hash_one(name) as u32;
            let bucket = self.recent.bucket(hash, self.keys.len() - INTERN_LIMIT - 1);
            for (i, &slot) in bucket.iter().enumerate() {
                // A matching fingerprint is only a hint. Exact comparison is
                // required even for embedded NULs and synthetic getter names.
                if slot.id != 0
                    && slot.hash == hash
                    && matches!(&self.keys[slot.id as usize], TaintPropKey::Named(s) if s.as_ref() == name)
                {
                    if i != 0 {
                        bucket.swap(0, i);
                    }
                    return Some(slot.id);
                }
            }
            Some((bucket, hash))
        } else {
            None
        };
        let id = u32::try_from(self.keys.len()).ok()?;
        let name = own();
        if let Some((bucket, hash)) = recent {
            *bucket = [NameSlot { hash, id }, bucket[0]];
        } else {
            self.names.insert(Arc::clone(&name), id);
        }
        self.keys.push(TaintPropKey::Named(name));
        Some(id)
    }

    fn key_id(&mut self, key: &TaintPropKey) -> Option<u32> {
        if let TaintPropKey::Named(name) = key {
            return self.named_id(name, || Arc::clone(name));
        }
        if self.keys.is_empty() {
            self.keys.push(TaintPropKey::Any);
        }
        Some(0)
    }

    // A static property borrows its name directly from the AST. Allocate
    // only when this table has not already interned it.
    pub(super) fn push_named(&mut self, src: usize, dst: usize, name: &str) {
        if self.wide.is_empty() {
            if let (Ok(a), Ok(b)) = (u32::try_from(src), u32::try_from(dst)) {
                if let Some(id) = self.named_id(name, || name.into()) {
                    self.push_compact([a, b, id]);
                    return;
                }
            }
        }
        self.wide.push((src, dst, TaintPropKey::Named(name.into())));
    }

    pub(super) fn push_index(&mut self, src: usize, dst: usize, index: usize) {
        if self.wide.is_empty() && index < INDEX_LIMIT {
            if let (Ok(a), Ok(b)) = (u32::try_from(src), u32::try_from(dst)) {
                let mut id = self.positions.get(index).copied().unwrap_or(0);
                if id == 0 {
                    let name = index.to_compact_string();
                    let Some(new_id) = self.named_id(&name, || name.as_str().into()) else {
                        self.wide
                            .push((src, dst, TaintPropKey::Named(name.as_str().into())));
                        return;
                    };
                    id = new_id;
                    if index >= self.positions.len() {
                        self.positions.resize(index + 1, 0);
                    }
                    self.positions[index] = id;
                }
                self.push_compact([a, b, id]);
                return;
            }
        }
        self.push_named(src, dst, &index.to_compact_string());
    }

    fn push_compact(&mut self, [src, dst, id]: [u32; 3]) {
        let index = self.pairs.len();
        if index.is_multiple_of(BLOCK) {
            self.key_blocks.push(if index == 0 {
                Vec::new()
            } else {
                Vec::with_capacity(BLOCK)
            });
        }
        self.key_blocks[index / BLOCK].push(id);
        self.pairs.push((src as usize, dst as usize));
    }

    pub(super) fn push(&mut self, (src, dst, key): (usize, usize, TaintPropKey)) {
        if self.wide.is_empty() {
            if let (Ok(a), Ok(b)) = (u32::try_from(src), u32::try_from(dst)) {
                if let Some(id) = self.key_id(&key) {
                    self.push_compact([a, b, id]);
                    return;
                }
            }
        }
        // Keep a wide tail once any endpoint or key index exceeds u32.
        // Mixing later compact records into the prefix would reorder writes.
        self.wide.push((src, dst, key));
    }

    pub(super) fn release_index(&mut self) {
        self.names = HashMap::new();
        self.recent = RecentNames::default();
        self.short = Vec::new();
        self.positions = Vec::new();
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (usize, usize, &TaintPropKey)> {
        self.iter_from(0)
    }

    pub(super) fn iter_from(
        &self,
        start: usize,
    ) -> impl Iterator<Item = (usize, usize, &TaintPropKey)> {
        let cut = start.min(self.pairs.len());
        let ids = self.key_blocks[cut / BLOCK..]
            .iter()
            .flatten()
            .skip(cut % BLOCK);
        self.pairs
            .iter_from(cut)
            .zip(ids)
            .map(move |((a, b), &id)| (a, b, &self.keys[id as usize]))
            .chain(self.wide[start - cut..].iter().map(|(a, b, k)| (*a, *b, k)))
    }

    // The adjacency builder visits the same edges several times without keys.
    pub(super) fn endpoints(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.pairs
            .iter()
            .chain(self.wide.iter().map(|(a, b, _)| (*a, *b)))
    }
}

#[cfg(test)]
mod tests {
    use super::TaintPropKey::{Any, Named};
    use super::{NameSlot, PropertyEdges, RecentNames, BLOCK, INTERN_LIMIT, MAX_RECENT_BUCKETS};
    use std::hash::BuildHasher;

    #[test]
    fn dynamic_write_index_preserves_wide_ids_and_noncanonical_keys() {
        let mut index = super::WriteIndex::default();
        let mut reference = std::collections::HashSet::new();
        let mut keys = vec![
            Any,
            Named("".into()),
            Named("00".into()),
            Named("*".into()),
            Named("+1".into()),
        ];
        keys.extend((0..=68).map(|n| Named(n.to_string().into())));
        for _ in 0..2 {
            for id in [0, 1, (1 << 29) - 1, 1 << 29, usize::MAX] {
                for (v, a) in [(0, id), (id, 0), (id, id)] {
                    for key in &keys {
                        assert_eq!(
                            index.insert(v, a, key),
                            reference.insert((v, a, key.clone()))
                        );
                    }
                }
            }
        }
        assert!(!index.compact.is_empty() && !index.other.is_empty());
    }

    #[test]
    fn cached_positions_share_exact_keys_with_static_names() {
        let mut edges = PropertyEdges::default();
        edges.push_named(1, 2, "0");
        edges.push_index(1, 3, 0);
        edges.push_index(1, 4, 31);
        edges.push_index(1, 5, 32);
        edges.push_index(1, 6, 31);
        edges.push_named(1, 7, "00");
        assert_eq!(edges.keys.len(), 5);
        assert_eq!(edges.recent.0.capacity(), 0);
        edges.release_index();
        let expected = ["0", "0", "31", "32", "31", "00"].map(|s| Named(s.into()));
        assert!(edges.iter().map(|(_, _, key)| key).eq(expected.iter()));
    }

    #[test]
    fn numeric_positions_match_decimal_names_inside_and_outside_the_cache() {
        let mut table = PropertyEdges::default();
        let mut expected = Vec::new();
        for i in [
            0,
            31,
            32,
            63,
            super::INDEX_LIMIT - 1,
            super::INDEX_LIMIT,
            usize::MAX,
        ] {
            let text = i.to_string();
            table.push_index(1, 2, i);
            table.push_named(2, 3, &text);
            table.push_index(3, 4, i);
            expected.extend(std::iter::repeat_n(Named(text.into()), 3));
        }
        assert_eq!(table.positions.len(), super::INDEX_LIMIT);
        table.release_index();
        assert_eq!(table.positions.capacity(), 0);
        assert!(table.iter().map(|(_, _, key)| key).eq(expected.iter()));
    }

    #[test]
    fn short_names_match_full_strings_through_collisions_and_release() {
        let mut table = PropertyEdges::default();
        let mut expected = Vec::new();
        // More distinct short names than slots guarantees replacements.
        for i in 0..(2 << super::SHORT_BITS) {
            let text = format!("x{i}");
            table.push_named(1, 2, &text);
            expected.push(Named(text.into()));
        }
        assert!(!table.short.is_empty());
        let count = table.keys.len();
        for i in (0..(2 << super::SHORT_BITS)).rev() {
            let key = Named(format!("x{i}").into());
            table.push((2, 3, key.clone()));
            expected.push(key);
        }
        assert_eq!(table.keys.len(), count);
        for _ in 0..2 {
            for text in [
                "", "\0", "\0\0", "a", "a\0", "中文a", "中文ab", "length", "Length",
            ] {
                table.push_named(3, 4, text);
                expected.push(Named(text.into()));
            }
        }
        table.release_index();
        assert!(table.short.is_empty());
        assert!(table.iter().map(|(_, _, key)| key).eq(expected.iter()));
    }

    #[test]
    fn property_keys_keep_exact_text_and_duplicates_after_releasing_index() {
        let mut edges = PropertyEdges::default();
        let keys = [
            Any,
            Named("*".into()),
            Named("".into()),
            Named("label".into()),
            Named("Label".into()),
            Named("\0__getter__:label".into()),
            Named("label".into()),
        ];
        for key in &keys {
            edges.push((4, 7, key.clone()));
        }
        assert_eq!(edges.keys.len(), keys.len() - 1);
        edges.release_index();
        assert!(edges.iter().map(|(_, _, key)| key).eq(keys.iter()));
        assert!(edges.endpoints().all(|edge| edge == (4, 7)));
    }

    #[test]
    fn property_cursors_cross_blocks_and_preserve_late_names() {
        let mut edges = PropertyEdges::default();
        for i in 0..INTERN_LIMIT + 2 {
            edges.push((i, i + 1, Named(i.to_string().into())));
        }
        assert_eq!(edges.names.len(), INTERN_LIMIT);
        for offset in [0, BLOCK - 1, BLOCK, INTERN_LIMIT, edges.len()] {
            let mut tail = edges.iter_from(offset);
            for i in offset..(offset + 2).min(edges.len()) {
                assert_eq!(tail.next(), Some((i, i + 1, &Named(i.to_string().into()))));
            }
            assert_eq!(tail.count(), edges.len().saturating_sub(offset + 2));
        }
    }

    #[test]
    fn endpoint_handoff_preserves_mixed_distances_and_key_block_alignment() {
        let mut table = PropertyEdges::default();
        let mut reference = Vec::new();
        for i in 0..2 * BLOCK + 1 {
            let base = (i / 256) * 131_072;
            let src = base + i % 256;
            let dst = if i % 513 == 0 {
                u32::MAX as usize - i
            } else {
                base
            };
            let key = if i % 5 == 0 { Any } else { Named("key".into()) };
            table.push((src, dst, key.clone()));
            reference.push((src, dst, key));
        }
        table.release_index();
        for start in [
            0,
            255,
            256,
            513,
            BLOCK - 1,
            BLOCK,
            BLOCK + 1,
            2 * BLOCK,
            table.len(),
        ] {
            assert!(table
                .iter_from(start)
                .eq(reference[start..].iter().map(|(a, b, k)| (*a, *b, k))));
        }
        let pairs = table.into_pairs();
        assert!(pairs.iter().eq(reference.iter().map(|(a, b, _)| (*a, *b))));
    }

    #[test]
    fn recent_names_split_buckets_without_growing_past_the_limit() {
        let mut recent = RecentNames::default();
        *recent.bucket(1, 0) = [NameSlot { hash: 1, id: 11 }, NameSlot { hash: 65, id: 22 }];
        assert_eq!(recent.bucket(1, 64)[0].id, 11);
        assert_eq!(recent.bucket(65, 64)[0].id, 22);
        for _ in 0..20 {
            assert_eq!(recent.bucket(1, usize::MAX)[0].id, 11);
        }
        assert_eq!(recent.0.len(), MAX_RECENT_BUCKETS);
        assert_eq!(recent.bucket(65, usize::MAX)[0].id, 22);
    }

    #[test]
    fn late_names_share_exact_ids_across_pushes_and_reject_fingerprint_collisions() {
        let mut edges = PropertyEdges::default();
        for i in 0..INTERN_LIMIT {
            edges.push_named(i, i + 1, &i.to_string());
        }
        assert_eq!(edges.recent.0.capacity(), 0);
        let start = edges.len();
        let name = "\0__getter__:label";
        edges.push_named(1, 2, name);
        let count = edges.keys.len();
        edges.push((2, 3, Named(name.into())));
        edges.push_named(3, 4, "0");
        assert_eq!(edges.keys.len(), count);

        // Simulate two different names with the exact same hash and a
        // subsequent hit on the older slot, without relying on a random seed.
        let hash = edges.names.hasher().hash_one(name) as u32;
        let bucket = edges.recent.bucket(hash, 1);
        *bucket = [NameSlot { hash, id: 1 }, bucket[0]];
        edges.push_named(4, 5, name);
        assert_eq!(edges.recent.bucket(hash, 1)[0].id as usize, count - 1);
        assert_eq!(edges.keys.len(), count);
        edges.release_index();
        assert!(edges.names.is_empty());
        assert_eq!(edges.recent.0.capacity(), 0);
        let expected = [name, name, "0", name].map(|s| Named(s.into()));
        assert!(edges
            .iter_from(start)
            .map(|(_, _, k)| k)
            .eq(expected.iter()));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn property_cursor_preserves_order_across_a_wide_tail() {
        let mut edges = PropertyEdges::default();
        let max = u32::MAX as usize;
        let records = [
            (max, max, Any),
            (max + 1, 3, Named("x".into())),
            (1, 2, Any),
            (4, usize::MAX, Named("y".into())),
        ];
        edges.push(records[0].clone());
        edges.push_named(max + 1, 3, "x");
        edges.push(records[2].clone());
        edges.push_named(4, usize::MAX, "y");
        assert_eq!(edges.pairs.len(), 1);
        for i in 0..=records.len() {
            assert!(edges
                .iter_from(i)
                .eq(records[i..].iter().map(|(a, b, k)| (*a, *b, k))));
        }
        assert!(edges
            .endpoints()
            .eq(records.iter().map(|(a, b, _)| (*a, *b))));
        assert!(edges
            .into_pairs()
            .iter()
            .eq(records.iter().map(|(a, b, _)| (*a, *b))));
    }
}
