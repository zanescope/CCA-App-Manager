//! Compact pending calls for the archive solver. Preserve evaluation order,
//! including materialized calls appended during a fixed-point round.
use super::storage::NodeRows;

pub(super) struct Call<A, K> {
    pub(super) callee: usize,
    pub(super) receiver: Option<usize>,
    pub(super) raw_args: A,
    pub(super) static_arg_keys: Option<K>,
    pub(super) result: usize,
    pub(super) is_new: bool,
    pub(super) builtin_op_idx: Option<usize>,
    // Speculative descriptor getters with empty points-to sets are plain data
    // descriptors, not unresolved external calls.
    pub(super) optional_synthetic: bool,
}

// Arguments live here only while evaluating one call. The common zero-, one-
// and two-argument cases can go straight into the shared pool without a heap
// allocation. Longer lists and the rare wide representation stay lossless.
pub(super) type RawArgs = smallvec::SmallVec<[(usize, bool); 2]>;
pub(super) type TaintPendingCall = Call<RawArgs, Vec<Option<String>>>;
pub(super) type CallRef<'a> = Call<Args<'a>, StaticKeys<'a>>;

impl<'a> CallRef<'a> {
    pub(super) fn first_static_key(&self) -> Option<&'a str> {
        match self.static_arg_keys? {
            StaticKeys::Packed(pool, start) => pool.get(start as usize),
            StaticKeys::Wide(keys) => keys.first()?.as_deref(),
        }
    }

    pub(super) fn append_arguments(
        &self,
        args: &mut Vec<(usize, bool)>,
        keys: &mut Vec<Option<String>>,
    ) {
        args.extend(self.raw_args.iter());
        match self.static_arg_keys {
            Some(StaticKeys::Packed(pool, start)) => {
                let start = start as usize;
                keys.extend(
                    (start..start + self.raw_args.len()).map(|i| pool.get(i).map(str::to_owned)),
                );
            }
            Some(StaticKeys::Wide(known)) => keys.extend_from_slice(known),
            None => keys.resize(keys.len() + self.raw_args.len(), None),
        }
    }
}

const FLAG: u32 = 1 << 31;
const ID: u32 = FLAG - 1;
const ABSENT: u32 = u32::MAX;

#[derive(Clone, Copy)]
pub(super) enum StaticKeys<'a> {
    Packed(&'a KeyPool, u32),
    Wide(&'a [Option<String>]),
}

// A nonempty list has one word per argument. Each word stores its end byte
// offset and a presence bit, so Some("") and None can share the same offset.
// Offsets always come from String::len() after appending complete UTF-8 strings.
#[derive(Default)]
pub(super) struct KeyPool {
    text: String,
    ends: Vec<u32>,
}

impl KeyPool {
    fn fits(slots: usize, bytes: usize, keys: &[Option<String>]) -> bool {
        keys.len() <= (ABSENT - 1) as usize - slots
            && keys
                .iter()
                .flatten()
                .try_fold(ID as usize - bytes, |left, key| left.checked_sub(key.len()))
                .is_some()
    }

    // 0 is an explicit empty list and ABSENT is an implicit list of unknowns.
    // Return None before changing either pool if the row needs wide storage.
    fn push(&mut self, keys: Option<&[Option<String>]>, argc: usize) -> Option<u32> {
        let Some(keys) = keys else {
            return Some(ABSENT);
        };
        if keys.is_empty() {
            return Some(0);
        }
        if keys.len() != argc || !Self::fits(self.ends.len(), self.text.len(), keys) {
            return None;
        }
        let index = self.ends.len() as u32 + 1;
        self.ends.reserve(keys.len());
        for key in keys {
            if let Some(value) = key {
                self.text.push_str(value);
                self.ends.push(self.text.len() as u32 | FLAG);
            } else {
                self.ends.push(self.text.len() as u32);
            }
        }
        Some(index)
    }

    fn get(&self, i: usize) -> Option<&str> {
        let end = self.ends[i];
        if end & FLAG == 0 {
            return None;
        }
        let start = if i == 0 { 0 } else { self.ends[i - 1] & ID };
        Some(&self.text[start as usize..(end & ID) as usize])
    }
}

#[derive(Clone, Copy)]
pub(super) enum Args<'a> {
    Packed(&'a [u32]),
    Wide(&'a [(usize, bool)]),
}

impl<'a> Args<'a> {
    fn len(self) -> usize {
        match self {
            Self::Packed(s) => s.len(),
            Self::Wide(s) => s.len(),
        }
    }

    pub(super) fn iter(self) -> impl ExactSizeIterator<Item = (usize, bool)> + 'a {
        (0..self.len()).map(move |i| match self {
            Self::Packed(s) => ((s[i] & ID) as usize, s[i] & FLAG != 0),
            Self::Wide(s) => s[i],
        })
    }

    // Everything after the first spread is non-positional, even plain arguments.
    pub(super) fn split(
        self,
    ) -> (
        impl ExactSizeIterator<Item = usize> + 'a,
        impl Iterator<Item = usize> + 'a,
    ) {
        let fixed = self
            .iter()
            .position(|(_, spread)| spread)
            .unwrap_or(self.len());
        (
            self.iter().take(fixed).map(|(n, _)| n),
            self.iter().skip(fixed).map(|(n, _)| n),
        )
    }
}

// Most calls have neither a builtin nor static argument keys. Pack their
// optional indices after the raw arguments, in order (key, builtin), and
// tag the exclusive end. A call without either needs only four words.
// The high bits of callee and result hold is_new and optional_synthetic.
const HAS_KEYS: u32 = 1 << 30;
const HAS_BUILTIN: u32 = 1 << 31;
const END_MASK: u32 = HAS_KEYS - 1;

struct PackedCall {
    callee: u32,
    receiver: u32,
    result: u32,
    args_end: u32,
}

// A call target can be inspected before its callee is known to have any
// allocations. Neither that lookup nor forward propagation needs the pool.
pub(super) struct CallHeader {
    pub(super) callee: usize,
    pub(super) receiver: Option<usize>,
    pub(super) result: usize,
    pub(super) is_new: bool,
}

impl PackedCall {
    fn header(&self) -> CallHeader {
        CallHeader {
            callee: (self.callee & ID) as usize,
            receiver: (self.receiver != ABSENT).then_some(self.receiver as usize),
            result: (self.result & ID) as usize,
            is_new: self.callee & FLAG != 0,
        }
    }
}

impl TaintPendingCall {
    fn header(&self) -> CallHeader {
        CallHeader {
            callee: self.callee,
            receiver: self.receiver,
            result: self.result,
            is_new: self.is_new,
        }
    }
}

#[derive(Default)]
pub(super) struct PendingCalls {
    calls: Vec<PackedCall>,
    args: Vec<u32>,
    keys: KeyPool,
    keys_discarded_before: usize,
    wide: Vec<TaintPendingCall>,
}

impl PendingCalls {
    pub(super) fn len(&self) -> usize {
        self.calls.len() + self.wide.len()
    }

    pub(super) fn push(&mut self, call: TaintPendingCall) {
        // Switch permanently at the first unrepresentable row. Never truncate
        // a node, argument range or builtin ID, even on 64-bit inputs.
        if !self.wide.is_empty()
            || call.callee > ID as usize
            || call.result > ID as usize
            || call.receiver.is_some_and(|id| id >= ABSENT as usize)
            || call.builtin_op_idx.is_some_and(|id| id >= ABSENT as usize)
            || call.raw_args.len()
                + usize::from(call.static_arg_keys.is_some())
                + usize::from(call.builtin_op_idx.is_some())
                > END_MASK as usize - self.args.len()
            || call.raw_args.iter().any(|&(id, _)| id > ID as usize)
        {
            self.wide.push(call);
            return;
        }
        let Some(keys) = self
            .keys
            .push(call.static_arg_keys.as_deref(), call.raw_args.len())
        else {
            self.wide.push(call);
            return;
        };
        self.args.extend(call.raw_args.iter().map(pack_arg));
        let mut flags = 0;
        if keys != ABSENT {
            flags |= HAS_KEYS;
            self.args.push(keys);
        }
        if let Some(index) = call.builtin_op_idx {
            flags |= HAS_BUILTIN;
            self.args.push(index as u32);
        }
        self.calls.push(PackedCall {
            callee: call.callee as u32 | if call.is_new { FLAG } else { 0 },
            receiver: call.receiver.map_or(ABSENT, |id| id as u32),
            result: call.result as u32 | if call.optional_synthetic { FLAG } else { 0 },
            args_end: self.args.len() as u32 | flags,
        });
    }

    pub(super) fn get(&self, index: usize) -> CallRef<'_> {
        self.lookup::<true>(index)
    }

    pub(super) fn header(&self, index: usize) -> CallHeader {
        if let Some(row) = self.calls.get(index) {
            row.header()
        } else {
            self.wide[index - self.calls.len()].header()
        }
    }

    pub(super) fn headers(&self) -> impl Iterator<Item = CallHeader> + '_ {
        self.calls
            .iter()
            .map(PackedCall::header)
            .chain(self.wide.iter().map(TaintPendingCall::header))
    }

    pub(super) fn get_without_keys(&self, index: usize) -> CallRef<'_> {
        self.lookup::<false>(index)
    }

    fn lookup<const WITH_KEYS: bool>(&self, index: usize) -> CallRef<'_> {
        if index >= self.calls.len() {
            let call = &self.wide[index - self.calls.len()];
            return Call {
                callee: call.callee,
                receiver: call.receiver,
                raw_args: Args::Wide(&call.raw_args),
                static_arg_keys: if WITH_KEYS {
                    call.static_arg_keys.as_deref().map(StaticKeys::Wide)
                } else {
                    None
                },
                result: call.result,
                is_new: call.is_new,
                builtin_op_idx: call.builtin_op_idx,
                optional_synthetic: call.optional_synthetic,
            };
        }
        let row = &self.calls[index];
        let start = if index == 0 {
            0
        } else {
            (self.calls[index - 1].args_end & END_MASK) as usize
        };
        let end = (row.args_end & END_MASK) as usize;
        let has_builtin = row.args_end & HAS_BUILTIN != 0;
        let has_keys = row.args_end & HAS_KEYS != 0;
        let args_end = end - usize::from(has_builtin) - usize::from(has_keys);
        let header = row.header();
        Call {
            callee: header.callee,
            receiver: header.receiver,
            raw_args: Args::Packed(&self.args[start..args_end]),
            static_arg_keys: if WITH_KEYS && has_keys && index >= self.keys_discarded_before {
                match self.args[args_end] {
                    0 => Some(StaticKeys::Wide(&[])),
                    n => Some(StaticKeys::Packed(&self.keys, n - 1)),
                }
            } else {
                None
            },
            result: header.result,
            is_new: header.is_new,
            builtin_op_idx: has_builtin.then(|| self.args[end - 1] as usize),
            optional_synthetic: row.result & FLAG != 0,
        }
    }

    // The propagation passes only inspect nodes and argument flags. Forget
    // packed keys in O(1) without rewriting every call in the archive.
    pub(super) fn release_keys(&mut self) {
        self.keys = KeyPool::default();
        self.keys_discarded_before = self.calls.len();
        for call in &mut self.wide {
            call.static_arg_keys = None;
        }
    }

    pub(super) fn iter_without_keys(&self) -> impl Iterator<Item = CallRef<'_>> {
        (0..self.len()).map(|index| self.get_without_keys(index))
    }

    #[cfg(test)]
    fn iter(&self) -> impl Iterator<Item = CallRef<'_>> {
        (0..self.len()).map(|index| self.get(index))
    }
}

// Flat literal arguments are needed only when materializing .apply calls.
// Stage nested arrays on one stack and commit each completed array as a slice
// of the same packed argument format used by PendingCalls. A hole anywhere in
// the array disqualifies that array, without discarding its nested children.
#[derive(Default)]
pub(super) struct ArrayLiterals {
    staged: Vec<(usize, bool)>,
    args: Vec<u32>,
    rows: NodeRows,
    ends: Vec<u32>,
    wide: std::collections::HashMap<usize, Vec<(usize, bool)>>,
}

impl ArrayLiterals {
    pub(super) fn start(&self) -> usize {
        self.staged.len()
    }

    pub(super) fn push(&mut self, node: usize, spread: bool) {
        self.staged.push((node, spread));
    }

    pub(super) fn finish(&mut self, alloc: usize, start: usize, elided: bool) {
        if !elided {
            let items = &self.staged[start..];
            if items.len() <= u32::MAX as usize - self.args.len()
                && items.iter().all(|&(node, _)| node <= ID as usize)
                && self.rows.try_insert(alloc)
            {
                self.args.extend(items.iter().map(pack_arg));
                self.ends.push(self.args.len() as u32);
            } else {
                self.wide.insert(alloc, items.to_vec());
            }
        }
        self.staged.truncate(start);
    }

    pub(super) fn arguments(&self, alloc: usize) -> Option<Vec<(usize, bool)>> {
        if let Some(row) = self.rows.get(alloc) {
            let start = if row == 0 { 0 } else { self.ends[row - 1] };
            let slice = &self.args[start as usize..self.ends[row] as usize];
            Some(Args::Packed(slice).iter().collect())
        } else {
            self.wide.get(&alloc).cloned()
        }
    }
}

fn pack_arg(&(node, spread): &(usize, bool)) -> u32 {
    node as u32 | if spread { FLAG } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_out_array_rows_match_explicit_ranges_across_wide_and_elided_entries() {
        let mut table = ArrayLiterals::default();
        let mut expected = std::collections::HashMap::new();
        for page in [0, 65_536, 131_072] {
            for i in (0..256).rev() {
                let alloc = page + i;
                let items: Vec<_> = (0..i % 7)
                    .map(|j| {
                        (
                            if i % 19 == 0 {
                                FLAG as usize
                            } else {
                                alloc + j
                            },
                            j % 2 == 1,
                        )
                    })
                    .collect();
                let start = table.start();
                for &(node, spread) in &items {
                    table.push(node, spread);
                }
                table.finish(alloc, start, i % 11 == 0);
                if i % 11 != 0 {
                    expected.insert(alloc, items);
                }
            }
            for id in page..page + 257 {
                assert_eq!(table.arguments(id).as_ref(), expected.get(&id));
            }
        }
    }

    #[test]
    fn array_literals_keep_nested_spreads_wide_ids_empty_arrays_and_holes_distinct() {
        let mut table = ArrayLiterals::default();
        table.push(1, false);
        let inner = table.start();
        table.push(2, true);
        table.push(FLAG as usize, false);
        table.finish(7, inner, false);
        table.push(7, false);
        table.finish(8, 0, false);
        table.finish(9, 0, false);
        table.push(11, true);
        table.finish(10, 0, true);
        assert_eq!(
            table.arguments(7).unwrap(),
            [(2, true), (FLAG as usize, false)]
        );
        assert_eq!(table.arguments(8).unwrap(), [(1, false), (7, false)]);
        assert_eq!(table.arguments(9), Some(vec![]));
        assert_eq!(table.arguments(10), None);
        #[cfg(target_pointer_width = "64")]
        {
            let wide = (u32::MAX as usize) + 9;
            table.push(3, true);
            table.finish(wide, 0, false);
            assert_eq!(table.arguments(wide).unwrap(), [(3, true)]);
            assert_eq!(table.arguments(8).unwrap(), [(1, false), (7, false)]);
        }
    }

    #[test]
    fn lazy_key_lists_keep_positions_and_scope_boundaries() {
        use super::super::{parse_js, shift_call_args, Allocator, KeyTaintAnalyzer};

        let arena = Allocator::default();
        let ast = parse_js(
            &arena,
            r#"
                const key = "outer";
                function f(a, b, c) {
                    const key = "inner";
                    const nested = () => use(a, key, c);
                    f.call(a, b, c);
                }
                const next = (key) => use(key);
                use(dynamic, key, ...tail);
                new Box(dynamic, "ctor", other);
            "#,
        )
        .unwrap();
        let mut graph = KeyTaintAnalyzer::new();
        graph.eval_stmts(&ast.body, 0, None, None);
        assert_eq!(graph.envs.len(), 1);
        let keys: Vec<_> = graph
            .pending_calls
            .iter()
            .map(|c| {
                c.static_arg_keys.map(|_| {
                    let mut keys = Vec::new();
                    c.append_arguments(&mut Vec::new(), &mut keys);
                    keys
                })
            })
            .collect();
        let expected = |key: &str| [None, Some(key.to_owned()), None];
        assert_eq!(keys.len(), 5);
        assert_eq!(keys[0].as_deref().unwrap(), expected("inner"));
        assert!(keys[1].is_none());
        assert!(keys[2].is_none());
        assert_eq!(keys[3].as_deref().unwrap(), expected("outer"));
        assert_eq!(keys[4].as_deref().unwrap(), expected("ctor"));
        let args = [(0, false), (1, false), (2, true)];
        assert_eq!(
            shift_call_args(&args, &[]),
            (args[1..].to_vec(), vec![None; 2])
        );
        let spread = [(0, true), (1, false)];
        assert_eq!(
            shift_call_args(&spread, &[]),
            (spread.to_vec(), vec![None; 2])
        );
    }

    #[test]
    fn key_pool_checks_whole_rows_at_both_limits() {
        let keys = [Some("界".to_owned()), None, Some("a".to_owned())];
        let last_start = (ABSENT - 1) as usize - keys.len();
        assert!(KeyPool::fits(last_start, ID as usize - 4, &keys));
        assert!(!KeyPool::fits(last_start + 1, 0, &keys));
        assert!(!KeyPool::fits(0, ID as usize - 3, &keys));
    }

    #[test]
    fn compact_keys_match_wide_rows_and_can_be_released_before_propagation() {
        let mut packed = PendingCalls::default();
        let mut wide = PendingCalls::default();
        let row = |callee, keys| Call {
            callee,
            receiver: Some(5),
            raw_args: smallvec::smallvec![(3, false), (1, true), (2, false)],
            static_arg_keys: keys,
            result: 6,
            is_new: false,
            builtin_op_idx: None,
            optional_synthetic: false,
        };
        for keys in [
            None,
            Some(vec![]),
            Some(vec![None, None, None]),
            Some(vec![Some("中文🙂".to_owned()), None, Some("".to_owned())]),
            Some(vec![Some("".to_owned()), Some("\0".to_owned()), None]),
            Some(vec![None, Some("尾".to_owned()), Some("é".to_owned())]),
        ] {
            packed.push(row(1, keys.clone()));
            wide.push(row(FLAG as usize, keys));
        }
        assert!(packed.wide.is_empty());
        assert_eq!(packed.keys.ends.len(), 12);
        assert_eq!(packed.keys.text, "中文🙂\0尾é");
        assert_eq!(wide.wide.len(), packed.len());
        for (a, b) in packed.iter().zip(wide.iter()) {
            assert_eq!(a.first_static_key(), b.first_static_key());
            assert_eq!(a.static_arg_keys.is_some(), b.static_arg_keys.is_some());
            let (mut raw, mut keys) = (vec![(7, false)], vec![Some("head".to_owned())]);
            let (mut wide_raw, mut wide_keys) = (raw.clone(), keys.clone());
            a.append_arguments(&mut raw, &mut keys);
            b.append_arguments(&mut wide_raw, &mut wide_keys);
            assert_eq!((raw, keys), (wide_raw, wide_keys));
        }
        for table in [&mut packed, &mut wide] {
            for call in table.iter_without_keys() {
                assert!(call.static_arg_keys.is_none());
                assert_eq!(call.receiver, Some(5));
                assert_eq!(call.result, 6);
                assert_eq!(
                    call.raw_args.iter().collect::<Vec<_>>(),
                    [(3, false), (1, true), (2, false)]
                );
            }
            table.release_keys();
            assert_eq!(table.keys.ends.capacity(), 0);
            assert_eq!(table.keys.text.capacity(), 0);
            table.push(row(1, Some(vec![Some("new".to_owned()), None, None])));
            assert!(table.iter().take(6).all(|c| c.static_arg_keys.is_none()));
            assert_eq!(table.get(6).first_static_key(), Some("new"));
        }
        // A nonempty list whose length differs from argc cannot use implicit
        // lengths. It must retain exactly the original list in wide storage.
        packed.push(row(1, Some(vec![Some("only".to_owned())])));
        let mut keys = Vec::new();
        packed.get(7).append_arguments(&mut Vec::new(), &mut keys);
        assert_eq!(keys, [Some("only".to_owned())]);
    }

    #[test]
    fn optional_trailers_stay_out_of_arg_slices_across_all_flag_changes() {
        assert_eq!(std::mem::size_of::<PackedCall>(), 16);
        let mut table = PendingCalls::default();
        let mut words = 0;
        for i in 0..64usize {
            let count = i / 16;
            let keys = i & 1 != 0;
            let builtin = i & 2 != 0;
            let raw_args = (0..count).map(|j| (ID as usize - j, j == 0)).collect();
            table.push(Call {
                callee: i,
                receiver: None,
                raw_args,
                static_arg_keys: keys.then(|| vec![Some(i.to_string()); count]),
                result: 0,
                is_new: false,
                builtin_op_idx: builtin.then_some(ABSENT as usize - 1),
                optional_synthetic: false,
            });
            words += count + usize::from(keys) + usize::from(builtin);
            if i == 34 {
                table.release_keys();
            }
        }
        assert!(table.wide.is_empty());
        assert_eq!(table.args.len(), words);
        for (i, call) in table.iter().enumerate() {
            let count = i / 16;
            let keep_keys = i > 34 && i & 1 != 0;
            let builtin = (i & 2 != 0).then_some(ABSENT as usize - 1);
            assert_eq!(call.builtin_op_idx, builtin);
            assert_eq!(call.static_arg_keys.is_some(), keep_keys);
            let first = (keep_keys && count > 0).then(|| i.to_string());
            assert_eq!(call.first_static_key(), first.as_deref());
            let no_keys = table.get_without_keys(i);
            assert_eq!(no_keys.builtin_op_idx, builtin);
            assert!(no_keys.static_arg_keys.is_none());
            assert!(call.raw_args.iter().eq(no_keys.raw_args.iter()));
            assert!(call
                .raw_args
                .iter()
                .eq((0..count).map(|j| (ID as usize - j, j == 0))));
        }
    }

    #[test]
    fn packed_and_wide_calls_preserve_arguments_keys_and_flags() {
        let mut table = PendingCalls::default();
        for i in [0, 1, 2, 3, 4] {
            table.push(Call {
                callee: ID as usize,
                receiver: Some(0),
                raw_args: smallvec::smallvec![(i, false), (1, true), (2, false)],
                static_arg_keys: match i {
                    0 => Some(vec![]),
                    1 => None,
                    _ => Some(vec![Some("key".into()), None, None]),
                },
                result: if i == 3 { FLAG as usize } else { i },
                is_new: i == 1,
                builtin_op_idx: (i == 2).then_some(0),
                optional_synthetic: i == 0,
            });
        }
        assert_eq!(table.wide.len(), 2);
        assert_eq!(table.headers().count(), table.len());
        for (i, header) in table.headers().enumerate() {
            let call = table.get(i);
            for target in [header, table.header(i)] {
                assert_eq!(target.callee, call.callee);
                assert_eq!(target.receiver, call.receiver);
                assert_eq!(target.result, call.result);
                assert_eq!(target.is_new, call.is_new);
            }
        }
        for (i, call) in table.iter().enumerate() {
            assert_eq!(call.callee, ID as usize);
            assert_eq!(call.receiver, Some(0));
            assert_eq!(call.result, if i == 3 { FLAG as usize } else { i });
            assert_eq!(call.is_new, i == 1);
            assert_eq!(call.builtin_op_idx, (i == 2).then_some(0));
            assert_eq!(call.optional_synthetic, i == 0);
            let (args, spread) = call.raw_args.split();
            assert_eq!(args.collect::<Vec<_>>(), [i]);
            assert_eq!(spread.collect::<Vec<_>>(), [1, 2]);
            let (mut raw, mut keys) = (vec![], vec![]);
            call.append_arguments(&mut raw, &mut keys);
            assert_eq!(raw, [(i, false), (1, true), (2, false)]);
            match i {
                0 => assert!(keys.is_empty()),
                1 => assert_eq!(keys, [None, None, None]),
                _ => assert_eq!(keys, [Some("key".into()), None, None]),
            }
        }
    }
}
