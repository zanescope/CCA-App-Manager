//! Compact adjacency and partitioned reachability for the settled points-to graph.
//! Fixed-point budgets, import resolution and graph construction remain archive-wide.
use super::KeyTaintAnalyzer;
use std::collections::{HashMap, HashSet};

// A node without an assignment can still receive a constant. A node assigned
// an unknown value must not regain one merely by observing a later assignment
// or by following an alias. Keep these frequent unknowns out of the value map.
pub(super) struct NodeConstants<T> {
    known: HashMap<usize, T>,
    unknown: Vec<u64>,
}

impl<T> Default for NodeConstants<T> {
    fn default() -> Self {
        Self {
            known: HashMap::new(),
            unknown: Vec::new(),
        }
    }
}

impl<T> NodeConstants<T> {
    pub(super) fn insert(&mut self, node: usize, value: Option<T>) {
        let word = node / 64;
        let mask = 1_u64 << (node % 64);
        if let Some(value) = value {
            if let Some(bits) = self.unknown.get_mut(word) {
                *bits &= !mask;
            }
            self.known.insert(node, value);
        } else {
            self.known.remove(&node);
            if word >= self.unknown.len() {
                self.unknown.resize(word + 1, 0);
            }
            self.unknown[word] |= mask;
        }
    }

    // Match HashMap<usize, Option<T>>: absent, explicitly unknown, or known.
    pub(super) fn get(&self, node: usize) -> Option<Option<&T>> {
        if self
            .unknown
            .get(node / 64)
            .is_some_and(|bits| bits & (1_u64 << (node % 64)) != 0)
        {
            Some(None)
        } else {
            self.known.get(&node).map(Some)
        }
    }
}

/// One byte per node. 0 is empty, 1..=127 are relative singleton IDs
/// (-63..=63), and 128..=255 index the spill slots of a 128-node page.
/// In particular, seeding an allocation with its own ID touches no page.
#[derive(Default)]
pub(super) struct PointsTo {
    slots: Vec<u8>,
    pages: Vec<Vec<usize>>,
    many: Vec<Multiple>,
}

enum Multiple {
    Pair([usize; 2]),
    List(Vec<usize>),
}

impl Multiple {
    fn as_slice(&self) -> &[usize] {
        match self {
            Self::Pair(pair) => pair,
            Self::List(values) => values,
        }
    }

    fn push(&mut self, value: usize) {
        match self {
            Self::Pair([a, b]) => *self = Self::List(vec![*a, *b, value]),
            Self::List(values) => values.push(value),
        }
    }
}

/// A relative singleton is decoded into the view, never into a heap buffer.
/// The other cases borrow their storage directly.
pub(super) enum PtsValues<'a> {
    One(usize),
    Slice(&'a [usize]),
}

impl std::ops::Deref for PtsValues<'_> {
    type Target = [usize];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Slice(values) => values,
        }
    }
}

impl<'a> IntoIterator for &'a PtsValues<'_> {
    type Item = &'a usize;
    type IntoIter = std::slice::Iter<'a, usize>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl PointsTo {
    // Node IDs and indices into many are bounded by the capacity of vectors
    // of nonzero-sized elements. Neither can use the high bit.
    const MANY: usize = 1 << (usize::BITS - 1);
    const PAGE: usize = 128;
    const BIAS: usize = Self::PAGE / 2;

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn is_empty_at(&self, node: usize) -> bool {
        self.slots[node] == 0
    }

    pub(super) fn add_node(&mut self) -> usize {
        let id = self.len();
        self.slots.push(0);
        id
    }

    fn spill(&mut self, node: usize, value: usize) {
        let page_id = node / Self::PAGE;
        if page_id >= self.pages.len() {
            self.pages.resize_with(page_id + 1, Vec::new);
        }
        let page = &mut self.pages[page_id];
        debug_assert!(page.len() < Self::PAGE);
        self.slots[node] = (Self::PAGE + page.len()) as u8;
        page.push(value);
    }

    fn seed(&mut self, node: usize, alloc: usize) {
        debug_assert!(alloc < self.len());
        // The high bit of each ID is clear, so only a genuine nearby ID
        // can yield a value in this range, even across zero.
        let offset = alloc.wrapping_sub(node).wrapping_add(Self::BIAS);
        if (1..Self::PAGE).contains(&offset) {
            self.slots[node] = offset as u8;
        } else {
            self.spill(node, alloc);
        }
    }

    pub(super) fn append(&mut self, node: usize, alloc: usize) {
        debug_assert!(alloc < self.len());
        let offset = usize::from(self.slots[node]);
        if offset == 0 {
            self.seed(node, alloc);
        } else if offset < Self::PAGE {
            let first = node + offset - Self::BIAS;
            let idx = self.many.len();
            self.many.push(Multiple::Pair([first, alloc]));
            self.spill(node, Self::MANY | idx);
        } else {
            let slot = &mut self.pages[node / Self::PAGE][offset - Self::PAGE];
            if *slot & Self::MANY == 0 {
                let idx = self.many.len();
                self.many.push(Multiple::Pair([*slot, alloc]));
                *slot = Self::MANY | idx;
            } else {
                self.many[*slot ^ Self::MANY].push(alloc);
            }
        }
    }

    pub(super) fn propagate_one(&mut self, dst: usize, alloc: usize, truncated: &mut bool) -> bool {
        if self.is_empty_at(dst) {
            self.seed(dst, alloc);
            return true;
        }
        self.propagate(dst, &[alloc], truncated)
    }

    pub(super) fn propagate(&mut self, dst: usize, delta: &[usize], truncated: &mut bool) -> bool {
        let mut changed = false;
        for &alloc in delta {
            let existing = self.values(dst);
            if existing.contains(&alloc) {
                continue;
            }
            if existing.len() >= KeyTaintAnalyzer::MAX_PTS_PER_NODE {
                changed |= !*truncated;
                *truncated = true;
                break;
            }
            self.append(dst, alloc);
            changed = true;
        }
        changed
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = PtsValues<'_>> {
        (0..self.len()).map(|id| self.values(id))
    }

    #[inline]
    pub(super) fn values(&self, node: usize) -> PtsValues<'_> {
        let offset = usize::from(self.slots[node]);
        if offset == 0 {
            return PtsValues::Slice(&[]);
        }
        if offset < Self::PAGE {
            return PtsValues::One(node + offset - Self::BIAS);
        }
        let slot = self.pages[node / Self::PAGE][offset - Self::PAGE];
        if slot & Self::MANY == 0 {
            PtsValues::One(slot)
        } else {
            PtsValues::Slice(self.many[slot ^ Self::MANY].as_slice())
        }
    }
}

/// Nodes are allocated consecutively within each module. The solver can
/// return to earlier modules, so record every run, ordered by exclusive end.
#[derive(Default)]
pub(super) struct NodeModules {
    runs: Vec<(usize, usize)>,
}

impl NodeModules {
    // Close a whole consecutive run at each module boundary instead of
    // updating the last entry for every allocation.
    pub(super) fn finish(&mut self, end: usize, module: usize) {
        if let Some((last, owner)) = self.runs.last_mut() {
            debug_assert!(end >= *last);
            if end == *last {
                return;
            }
            if *owner == module {
                *last = end;
                return;
            }
        } else if end == 0 {
            return;
        }
        self.runs.push((end, module));
    }

    pub(super) fn get(&self, node: usize) -> Option<&usize> {
        let idx = self.runs.partition_point(|&(end, _)| end <= node);
        self.runs.get(idx).map(|(_, module)| module)
    }
}

/// Nearby edges share a base per 256 records. In a bundle, both endpoints
/// usually refer to nodes in the current function or its surrounding scopes.
/// An outlier occupies a numbered escape in the same stream, never a reordered
/// side pass. Once a node exceeds u32 the remaining tail uses machine words.
#[derive(Default)]
pub(super) struct ValueEdges {
    compact: Vec<(u16, u16)>,
    blocks: Vec<EdgeBlock>,
    far: Vec<(u32, u32)>,
    wide: Vec<(usize, usize)>,
}

struct EdgeBlock {
    base: u32,
    first_far: usize,
}

impl EdgeBlock {
    const SIZE: usize = 256;

    #[inline]
    fn expand(&self, (a, b): (u16, u16), far: &[(u32, u32)]) -> (usize, usize) {
        if a == u16::MAX {
            let (src, dst) = far[self.first_far + b as usize];
            (src as usize, dst as usize)
        } else {
            (
                (self.base + a as u32) as usize,
                (self.base + b as u32) as usize,
            )
        }
    }
}

impl ValueEdges {
    pub(super) fn len(&self) -> usize {
        self.compact.len() + self.wide.len()
    }

    #[inline]
    pub(super) fn push(&mut self, (src, dst): (usize, usize)) {
        if !self.wide.is_empty() || (src | dst) > u32::MAX as usize {
            self.wide.push((src, dst));
            return;
        }
        let (src, dst) = (src as u32, dst as u32);
        if self.compact.len().is_multiple_of(EdgeBlock::SIZE) {
            // Leave room for forward growth as well as references back to
            // earlier declarations. A range ending at u32::MAX must not wrap.
            self.blocks.push(EdgeBlock {
                base: src
                    .max(dst)
                    .saturating_sub(49_152)
                    .min(u32::MAX - u16::MAX as u32),
                first_far: self.far.len(),
            });
        }
        let block = self.blocks.last().unwrap();
        let a = src.wrapping_sub(block.base);
        let b = dst.wrapping_sub(block.base);
        if a < u16::MAX as u32 && b <= u16::MAX as u32 {
            self.compact.push((a as u16, b as u16));
        } else {
            // At most one escape per record in this block.
            let slot = self.far.len() - block.first_far;
            self.far.push((src, dst));
            self.compact.push((u16::MAX, slot as u16));
        }
    }

    pub(super) fn get(&self, index: usize) -> (usize, usize) {
        if index < self.compact.len() {
            self.blocks[index / EdgeBlock::SIZE].expand(self.compact[index], &self.far)
        } else {
            self.wide[index - self.compact.len()]
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.iter_from(0)
    }

    pub(super) fn iter_from(&self, start: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        let cut = start.min(self.compact.len());
        self.compact[cut..]
            .iter()
            .enumerate()
            .map(move |(i, &edge)| self.blocks[(cut + i) / EdgeBlock::SIZE].expand(edge, &self.far))
            .chain(self.wide[start - cut..].iter().copied())
    }

    pub(super) fn into_iter(self) -> impl Iterator<Item = (usize, usize)> {
        self.compact
            .into_iter()
            .enumerate()
            .map(move |(i, edge)| self.blocks[i / EdgeBlock::SIZE].expand(edge, &self.far))
            .chain(self.wide)
    }

    // Materialized calls replay their new edges through the budget checks.
    // Remove exactly that suffix, including its escapes, before replay.
    pub(super) fn take_tail(&mut self, start: usize) -> Vec<(usize, usize)> {
        let tail = (start..self.len()).map(|i| self.get(i)).collect();
        if start < self.compact.len() {
            let escaped = self.compact[start..]
                .iter()
                .filter(|e| e.0 == u16::MAX)
                .count();
            self.far.truncate(self.far.len() - escaped);
            self.blocks.truncate(start.div_ceil(EdgeBlock::SIZE));
            self.compact.truncate(start);
        }
        self.wide.truncate(start - self.compact.len());
        tail
    }
}

// Every edge endpoint is a dense node ID. Keep the wide path for graphs whose IDs
// or edge offsets cannot fit in u32; never wrap a target or discard a large graph.
enum Indices {
    Compact(Vec<u32>),
    Wide(Vec<usize>),
}

impl Indices {
    fn zeroed(len: usize, max: usize) -> Self {
        if u32::try_from(max).is_ok() {
            Self::Compact(vec![0; len])
        } else {
            Self::Wide(vec![0; len])
        }
    }

    fn set(&mut self, index: usize, value: usize) {
        match self {
            Self::Compact(items) => {
                items[index] = u32::try_from(value).expect("bounded graph index")
            }
            Self::Wide(items) => items[index] = value,
        }
    }

    fn get(&self, index: usize) -> usize {
        match self {
            Self::Compact(items) => items[index] as usize,
            Self::Wide(items) => items[index],
        }
    }
}

// Rank a nonempty row within its 64-node block. Empty rows cost one bit
// rather than a pointer-sized offset in every traversal graph.
#[derive(Clone, Default)]
struct RowBlock {
    mask: u64,
    first: usize,
}

impl RowBlock {
    fn row(&self, node: usize) -> Option<usize> {
        let bit = 1u64 << (node % 64);
        (self.mask & bit != 0).then(|| self.first + (self.mask & (bit - 1)).count_ones() as usize)
    }
}

pub(super) struct Adjacency {
    rows: Vec<RowBlock>,
    offsets: Indices,
    targets: Indices,
    // Zero selects ordinary CSR. Otherwise singletons hold a target ID and
    // larger rows hold nodes + the position of their trailing degree word.
    inline_limit: usize,
}

impl Adjacency {
    pub(super) fn build(nodes: usize, mut edges: impl FnMut(&mut dyn FnMut(usize, usize))) -> Self {
        // Count degrees in the first pass over calls, properties and value
        // edges. A nibble per node suffices for most degrees. Preserve the full
        // count for large rows, including repeated edges to the same target.
        let mut degrees = vec![0u8; nodes.div_ceil(2)];
        let mut overflow = HashMap::<usize, usize>::new();
        let mut total = 0usize;
        let mut count = 0usize;
        let mut multiple = 0usize;
        edges(&mut |src, _| {
            let pair = &mut degrees[src / 2];
            let shift = (src & 1) * 4;
            let current = (*pair >> shift) & 15;
            if current < 15 {
                *pair += 1 << shift;
            } else {
                *overflow.entry(src).or_default() += 1;
            }
            count += usize::from(current == 0);
            multiple += usize::from(current == 1);
            total += 1;
        });

        // Inline only if removing the singletons saves more than the length
        // words cost. Sparse and dense representations both retain row order.
        let inline = count - multiple > multiple && nodes.checked_add(total).is_some();
        let inline_limit = if inline { nodes } else { 0 };
        let mut offsets = Indices::zeroed(count, inline_limit + total);
        let mut rows = Vec::with_capacity(nodes.div_ceil(64));
        let mut next = 0;
        for block in degrees.chunks(32) {
            let mut row = RowBlock {
                mask: 0,
                first: next,
            };
            for (index, &pair) in block.iter().enumerate() {
                if pair == 0 {
                    continue;
                }
                for (pos, degree) in [(2 * index, pair & 15), (2 * index + 1, pair >> 4)] {
                    if degree == 0 {
                        continue;
                    }
                    let mut value = usize::from(degree);
                    if degree == 15 {
                        let node = rows.len() * 64 + pos;
                        value += overflow.get(&node).copied().unwrap_or(0);
                    }
                    row.mask |= 1u64 << pos;
                    offsets.set(next, value);
                    next += 1;
                }
            }
            rows.push(row);
        }
        debug_assert_eq!(next, count);
        drop(degrees);
        drop(overflow);

        let words = if inline {
            total - count + 2 * multiple
        } else {
            total
        };
        let mut targets = Indices::zeroed(words, total.max(nodes.saturating_sub(1)));
        let mut start = 0;
        for i in 0..count {
            let degree = offsets.get(i);
            if inline && degree == 1 {
                // The only edge to this row will overwrite the placeholder.
                offsets.set(i, 0);
                continue;
            }
            offsets.set(i, inline_limit + start);
            start += degree;
            if inline {
                targets.set(start, degree);
                start += 1;
            }
        }
        debug_assert_eq!(start, words);
        edges(&mut |src, dst| {
            let i = rows[src / 64].row(src).expect("stable graph row");
            let cursor = offsets.get(i);
            if cursor < inline_limit {
                offsets.set(i, dst);
            } else {
                targets.set(cursor - inline_limit, dst);
                offsets.set(i, cursor + 1);
            }
        });
        Self {
            rows,
            offsets,
            targets,
            inline_limit,
        }
    }

    pub(super) fn neighbors(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        let (data, range) = match self.rows[node / 64].row(node) {
            None => (&self.targets, 0..0),
            Some(i) if self.inline_limit == 0 => {
                let start = if i == 0 { 0 } else { self.offsets.get(i - 1) };
                (&self.targets, start..self.offsets.get(i))
            }
            Some(i) => {
                let slot = self.offsets.get(i);
                if slot < self.inline_limit {
                    (&self.offsets, i..i + 1)
                } else {
                    let end = slot - self.inline_limit;
                    (&self.targets, end - self.targets.get(end)..end)
                }
            }
        };
        range.map(move |i| data.get(i))
    }

    // A partition owns 64K consecutive node IDs. Only the low 16 bits live in
    // its worklist. Drain local edges first and schedule cross-partition targets
    // on first discovery. A previously drained partition can be scheduled again.
    pub(super) fn propagate(&self, seen: &mut NodeSet, pending: &mut Frontier) {
        while let Some(part) = pending.ready.pop() {
            let mut local = std::mem::take(&mut pending.work[part]);
            while let Some(offset) = local.pop() {
                let node = (part << 16) | usize::from(offset);
                for next in self.neighbors(node) {
                    if seen.insert(next) {
                        if next >> 16 == part {
                            local.push(next as u16);
                        } else {
                            pending.push(next);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct NodeSet(Vec<u64>);

impl NodeSet {
    pub(super) fn new(nodes: usize) -> Self {
        Self(vec![0; nodes.div_ceil(64)])
    }

    pub(super) fn insert_growing(&mut self, node: usize) {
        if node / 64 >= self.0.len() {
            self.0.resize(node / 64 + 1, 0);
        }
        self.insert(node);
    }

    pub(super) fn nodes(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, &word)| {
            let mut bits = word;
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let bit = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                Some(i * 64 + bit)
            })
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().all(|&word| word == 0)
    }

    pub(super) fn resize(&mut self, len: usize) {
        if len == 0 {
            self.0 = Vec::new();
            return;
        }
        self.0.resize(len.div_ceil(64), 0);
        // Never resurrect a removed bit on later growth within the same word.
        let tail = len % 64;
        if tail != 0 {
            self.0[len / 64] &= (1u64 << tail) - 1;
        }
    }

    pub(super) fn contains(&self, node: usize) -> bool {
        self.0[node / 64] & (1u64 << (node % 64)) != 0
    }

    pub(super) fn insert(&mut self, node: usize) -> bool {
        let word = &mut self.0[node / 64];
        let bit = 1u64 << (node % 64);
        let fresh = *word & bit == 0;
        *word |= bit;
        fresh
    }
}

pub(super) struct Frontier {
    ready: Vec<usize>,
    work: Vec<Vec<u16>>,
}

impl Frontier {
    pub(super) fn new(nodes: usize) -> Self {
        Self {
            ready: Vec::new(),
            work: vec![Vec::new(); nodes.div_ceil(1 << 16)],
        }
    }

    pub(super) fn push(&mut self, node: usize) {
        let part = node >> 16;
        if self.work[part].is_empty() {
            self.ready.push(part);
        }
        self.work[part].push(node as u16);
    }
}

// Component identity scopes the incomplete-source guards only. A dynamic import
// joins the entire archive; materializing its all-to-all edges is unnecessary.
pub(super) fn module_components(
    count: usize,
    edges: &[(usize, usize)],
    dynamic: &HashSet<usize>,
) -> Vec<usize> {
    if dynamic.iter().any(|&id| id < count) {
        return vec![0; count];
    }
    fn root(parent: &mut [usize], mut id: usize) -> usize {
        while id != parent[id] {
            parent[id] = parent[parent[id]];
            id = parent[id];
        }
        id
    }
    let mut parent: Vec<_> = (0..count).collect();
    for &(left, right) in edges {
        if left < count && right < count {
            let a = root(&mut parent, left);
            let b = root(&mut parent, right);
            parent[a.max(b)] = a.min(b);
        }
    }
    for id in 0..count {
        parent[id] = root(&mut parent, id);
    }
    parent
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_set_resize_preserves_members_and_clears_removed_bits() {
        let mut set = NodeSet::new(1);
        let mut reference = vec![false];
        for len in [1, 63, 64, 65, 137, 66, 128, 64, 130, 0, 137] {
            set.resize(len);
            reference.resize(len, false);
            assert_eq!(set.is_empty(), !reference.contains(&true));
            for (id, present) in reference.iter_mut().enumerate() {
                assert_eq!(set.contains(id), *present);
                assert_eq!(set.insert(id), !*present);
                *present = true;
            }
        }
    }

    #[test]
    fn node_constants_preserve_unknowns_across_overwrites_and_word_boundaries() {
        let mut constants = NodeConstants::default();
        let mut reference = HashMap::new();
        for (node, value) in [
            (63, None),
            (64, Some("known")),
            (129, None),
            (64, None),
            (63, Some("restored")),
            (129, Some("changed")),
            (63, None),
        ] {
            constants.insert(node, value);
            reference.insert(node, value);
            for i in 0..132 {
                assert_eq!(constants.get(i), reference.get(&i).map(Option::as_ref));
            }
        }
    }

    #[test]
    fn packed_edges_reuse_partial_blocks_after_replay() {
        let mut edges = ValueEdges::default();
        let mut reference = Vec::new();
        for round in 0..6 {
            for i in 0..789usize {
                let n = round * 100_000 + i;
                let pair = match i % 5 {
                    0 => (n, n + 1),
                    1 => (0, n),
                    2 => (n + 65_535, n + 1),
                    3 => (u32::MAX as usize, n),
                    _ => (n, n),
                };
                edges.push(pair);
                reference.push(pair);
            }
            for start in [0, 1, 255, 256, 257, 766, reference.len()] {
                assert!(edges
                    .iter_from(start)
                    .eq(reference[start..].iter().copied()));
            }
            let cut = [255, 256, 257, 512, 0, 777][round];
            assert_eq!(edges.take_tail(cut), reference.split_off(cut));
            assert!(edges.iter().eq(reference.iter().copied()));
        }
        assert!(edges.into_iter().eq(reference));
    }

    #[test]
    fn value_edges_preserve_order_and_drain_across_id_widths() {
        let max = u32::MAX as usize;
        let mut edges = ValueEdges::default();
        edges.push((0, max));
        edges.push((max, 0));
        assert_eq!(edges.compact.len(), 2);
        assert_eq!(edges.get(0), (0, max));
        assert_eq!(edges.take_tail(2).len(), 0);
        #[cfg(target_pointer_width = "64")]
        {
            let tail = [(1, max + 1), (1, 2), (usize::MAX, 3), (1, 2)];
            for edge in tail {
                edges.push(edge);
            }
            assert_eq!(edges.len(), 6);
            assert_eq!(edges.get(2), tail[0]);
            assert_eq!(edges.iter().skip(2).collect::<Vec<_>>(), tail);
            assert_eq!(edges.take_tail(4), tail[2..]);
            assert_eq!(edges.take_tail(1), [(max, 0), tail[0], tail[1]]);
            edges.push((max + 1, 0));
            assert_eq!(edges.get(1), (max + 1, 0));
        }
        assert_eq!(edges.len(), 2);
        assert_eq!(edges.iter().next(), Some((0, max)));
    }

    #[test]
    fn sparse_points_to_survives_full_pages_and_out_of_order_population() {
        let mut pts = PointsTo::default();
        let size = PointsTo::PAGE;
        for _ in 0..4 * size {
            pts.add_node();
        }
        pts.append(3 * size, 0);
        for i in (0..size).rev() {
            pts.append(i, i);
        }
        pts.append(0, 1);
        pts.append(size, 0);
        assert_eq!(&*pts.values(0), &[0, 1]);
        assert_eq!(&*pts.values(size - 1), &[size - 1]);
        assert_eq!(&*pts.values(size), &[0]);
        assert!(pts.values(size * 2).is_empty());
        assert_eq!(&*pts.values(3 * size), &[0]);
    }

    #[test]
    fn inline_points_to_preserves_delta_order_and_truncation() {
        let mut pts = PointsTo::default();
        let limit = KeyTaintAnalyzer::MAX_PTS_PER_NODE;
        let ids: Vec<_> = (0..=limit).map(|_| pts.add_node()).collect();
        let dst = pts.add_node();
        let mut truncated = false;
        assert!(pts.values(dst).is_empty());
        assert!(pts.is_empty_at(dst));
        assert!(pts.propagate_one(dst, 0, &mut truncated));
        assert!(!pts.is_empty_at(dst));
        assert!(!pts.propagate_one(dst, 0, &mut truncated));
        assert_eq!(&*pts.values(dst), &[0]);
        assert!(pts.many.is_empty());
        assert!(!pts.propagate(dst, &[0], &mut truncated));
        assert!(pts.propagate(dst, &[2, 1, 2], &mut truncated));
        assert_eq!(&*pts.values(dst), &[0, 2, 1]);
        assert_eq!(pts.many.len(), 1);
        assert!(pts.propagate(dst, &ids[3..limit], &mut truncated));
        assert!(!pts.propagate(dst, &[0, 2], &mut truncated));
        assert!(!truncated);
        assert!(pts.propagate_one(dst, limit, &mut truncated));
        assert!(truncated);
        assert!(!pts.propagate(dst, &[limit], &mut truncated));
        assert_eq!(pts.values(dst).len(), limit);
        assert_eq!(&pts.values(dst)[3..], &ids[3..limit]);
        assert!(pts.iter().take(dst).all(|p| p.is_empty()));
    }

    #[test]
    fn relative_and_spilled_points_match_a_flat_reference_after_each_delta() {
        let n = PointsTo::PAGE * 5 + 1;
        let mut pts = PointsTo::default();
        let mut expected = vec![Vec::new(); n];
        for (id, row) in expected.iter_mut().enumerate() {
            assert_eq!(pts.add_node(), id);
            if id < PointsTo::PAGE {
                row.push(id);
                pts.append(id, id);
            }
        }
        assert!(pts.pages.is_empty());
        let mut apply = |dst: usize, delta: &[usize]| {
            let row = &mut expected[dst];
            let mut truncated = false;
            let mut changed = false;
            for &value in delta {
                if row.contains(&value) {
                    continue;
                }
                if row.len() == KeyTaintAnalyzer::MAX_PTS_PER_NODE {
                    truncated = true;
                    changed = true;
                    break;
                }
                changed = true;
                row.push(value);
            }
            let mut actual_truncated = false;
            let actual_changed = if let &[value] = delta {
                pts.propagate_one(dst, value, &mut actual_truncated)
            } else {
                pts.propagate(dst, delta, &mut actual_truncated)
            };
            assert_eq!(actual_changed, changed);
            assert_eq!(actual_truncated, truncated);
            assert_eq!(&*pts.values(dst), row.as_slice());
        };
        // Fill entire pages with near and far IDs in reverse order; promote
        // all their singleton slots to pairs and selected pairs to vectors.
        for dst in (0..n).rev() {
            let value = match dst % 5 {
                0 => (dst + 63) % n,
                1 => (dst + 64) % n,
                2 => (dst + n - 63) % n,
                3 => (dst + n - 64) % n,
                _ => dst,
            };
            apply(dst, &[value]);
            apply(dst, &[value, (value + 1) % n, value]);
            if dst % 3 == 0 {
                apply(dst, &[dst, 0, 0, 1, 2, dst]);
            }
        }
        apply(n - 1, &(0..n).rev().collect::<Vec<_>>());
        for (actual, row) in pts.iter().zip(&expected) {
            assert_eq!(&*actual, row.as_slice());
        }
    }

    #[test]
    fn adjacency_preserves_row_order_duplicates_and_large_degrees_in_both_layouts() {
        for nodes in [0, 1, 2, 63, 64, 65, 127, 128, 129, 4097] {
            for dense in [false, true] {
                let mut rows = vec![Vec::new(); nodes];
                let mut edges = Vec::new();
                for i in 0..300 {
                    for (src, row) in rows.iter_mut().enumerate().rev() {
                        let degree = match src % 32 {
                            0 => 0,
                            1 => 300,
                            2 => 15,
                            3 => 16,
                            4 => 14,
                            _ if dense => 2,
                            _ => 1,
                        };
                        if i < degree {
                            let dst = (src + i % 7) % nodes;
                            row.push(dst);
                            edges.push((src, dst));
                        }
                    }
                }
                let graph = Adjacency::build(nodes, |add| {
                    for &(src, dst) in &edges {
                        add(src, dst);
                    }
                });
                if nodes > 32 {
                    assert_eq!(graph.inline_limit == 0, dense);
                }
                for (src, expected) in rows.into_iter().enumerate() {
                    assert_eq!(graph.neighbors(src).collect::<Vec<_>>(), expected);
                }
            }
        }
    }

    #[test]
    fn node_modules_preserve_run_boundaries_and_late_allocations() {
        let mut modules = NodeModules::default();
        assert_eq!(modules.get(0), None);
        for (end, owner) in [(0, 7), (1, 0), (2, 0), (2, 7), (3, 4), (5, 2), (6, 0)] {
            modules.finish(end, owner);
        }
        assert_eq!(modules.runs.len(), 4);
        for (id, owner) in [0, 0, 4, 2, 2, 0].iter().enumerate() {
            assert_eq!(modules.get(id), Some(owner));
        }
        assert_eq!(modules.get(6), None);
        assert_eq!(modules.get(usize::MAX), None);
    }

    #[test]
    fn partitioned_closure_matches_global_search_across_cycles_and_restarts() {
        let n = (2 << 16) + 9;
        let edges = [
            (0, 65535),
            (65535, 65536),
            (65536, 131072),
            (131072, 2),
            (2, 65536),
            (65536, 65537),
            (65537, 65537),
            (7, 8),
            (8, 131080),
            (131080, 0),
        ];
        let graph = Adjacency::build(n, |add| {
            for (src, dst) in edges {
                add(src, dst);
            }
        });
        let mut actual = NodeSet::new(n);
        let mut expected = vec![false; n];
        let mut frontier = Frontier::new(n);
        for root in [0, 7] {
            actual.insert(root);
            frontier.push(root);
            graph.propagate(&mut actual, &mut frontier);
            let mut stack = vec![root];
            while let Some(node) = stack.pop() {
                if !expected[node] {
                    expected[node] = true;
                    stack.extend(edges.iter().filter(|(src, _)| *src == node).map(|e| e.1));
                }
            }
            assert!(actual.nodes().eq((0..n).filter(|&id| expected[id])));
        }
    }

    #[test]
    fn component_guards_merge_dynamic_imports_and_keep_unrelated_files_separate() {
        let links = [(2, 1), (4, 3), (3, 1), (8, 0)];
        assert_eq!(
            module_components(6, &links, &HashSet::new()),
            [0, 1, 1, 1, 1, 5]
        );
        assert_eq!(module_components(6, &links, &HashSet::from([4])), [0; 6]);
    }
}
