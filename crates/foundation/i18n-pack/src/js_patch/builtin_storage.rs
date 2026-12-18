//! Built-in calls retain their insertion order and indices across solve rounds.
//! Store one tag per call and only its actual operands. Argument and key lists
//! live in shared buffers borrowed by the solver, including during later walks.
use super::TaintPropKey;

type Arg = (usize, bool);
type StaticKey = Option<String>;
type Borrowed<'a> = PendingBuiltinOp<&'a [Arg], &'a [StaticKey], &'a TaintPropKey>;

macro_rules! field_type {
    (node) => { usize };
    (optional) => { Option<usize> };
    (flag) => { bool };
    (args) => { Args };
    (keys) => { Keys };
    (key) => { Key };
}

// A single declaration fixes the operand order in both directions. The graph
// builder passes owned values and the solver visits borrowed views.
macro_rules! builtins {
    ($($kind:ident { $($field:ident: $column:ident),+ $(,)? }),+ $(,)?) => {
        /// Apply built-in semantics only when the receiver's resolved type matches.
        /// A plain object with its own .get(), .slice(), etc. keeps its user method.
        pub(super) enum PendingBuiltinOp<Args = Vec<Arg>, Keys = Vec<StaticKey>, Key = TaintPropKey> {
            $($kind { $($field: field_type!($column)),+ }),+
        }

        #[derive(Clone, Copy)]
        enum Tag { $($kind),+ }

        impl Block {
            fn push(&mut self, op: PendingBuiltinOp) {
                match op {
                    $(PendingBuiltinOp::$kind { $($field),+ } => {
                        self.tags.push(Tag::$kind);
                        $(self.$column($field);)+
                    }),+
                }
            }
        }

        impl<'a> Reader<'a> {
            fn read(&mut self, tag: Tag) -> Borrowed<'a> {
                match tag {
                    $(Tag::$kind => PendingBuiltinOp::$kind {
                        $($field: self.$column()),+
                    }),+
                }
            }
        }
    };
}

builtins! {
    MapSet { recv: node, key_arg: optional, key: key, val_arg: optional, result: node },
    MapGet { recv: node, key_arg: optional, key: key, result: node },
    SetAdd { recv: node, elem_arg: optional, result: node },
    LookupPredicate {
        recv: node, key_arg: optional,
        allow_map: flag, allow_set: flag, allow_array: flag, allow_string: flag,
    },
    ArrayPush { recv: node, args: args },
    ArraySplice { recv: node, inserted: args, removed_arr: node, result: node },
    ArrayElemRead { recv: node, allow_string: flag, result: node },
    ContainerValues { recv: node, iter_arr: node, result: node },
    ContainerEntries { recv: node, iter_arr: node, pair: node, result: node },
    StringTransform { recv: node, result: node },
    ArrayTransform {
        recv: node, concat_args: args, allow_string: flag, allow_array_like: flag,
        flatten_once: flag, out_arr: node, result: node,
    },
    ContainerCallback {
        recv: node, cb: optional, this_arg: optional, allow_map_set: flag, elem: node,
        cb_res: node, out_arr: optional, out_arr_copies_elem: flag, returns_elem: flag, result: node,
    },
    ArrayReduce {
        recv: node, cb: optional, init: optional, elem: node, acc: node, cb_res: node, result: node,
    },
    FnCall {
        recv: node, this_arg: optional, shifted_raw_args: args, shifted_static_keys: keys, result: node,
    },
    FnApply {
        recv: node, this_arg: optional, args_arr: optional, args_arr_from_spread: flag, result: node,
    },
    FnBind {
        recv: node, this_arg: optional, shifted_raw_args: args, shifted_static_keys: keys, result: node,
    },
    ModuleCreateRequire { arg0: optional, caller_mod: node, result: node },
}

const BLOCK_ROWS: usize = 4096;
const NONE: u32 = u32::MAX - 1;
const WIDE: u32 = u32::MAX;

#[derive(Default)]
pub(super) struct BuiltinOps {
    blocks: Vec<Block>,
    len: usize,
}

impl BuiltinOps {
    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn push(&mut self, op: PendingBuiltinOp) {
        if self
            .blocks
            .last()
            .is_none_or(|b| b.tags.len() == BLOCK_ROWS)
        {
            self.blocks.push(Block::default());
        }
        self.blocks.last_mut().unwrap().push(op);
        self.len += 1;
    }

    // Delegated calls become visible next round. Move whole blocks, without
    // decoding or copying their arguments, even when the last block is short.
    pub(super) fn append(&mut self, staged: &mut Self) {
        self.blocks.append(&mut staged.blocks);
        self.len += std::mem::take(&mut staged.len);
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = Borrowed<'_>> {
        self.blocks.iter().flat_map(Block::iter)
    }
}

#[derive(Default)]
struct Block {
    tags: Vec<Tag>,
    words: Vec<u32>,
    wide: Vec<usize>,
    flags: Vec<bool>,
    args: Vec<Arg>,
    keys: Vec<StaticKey>,
    props: Vec<TaintPropKey>,
}

impl Block {
    // Reserve both sentinels even on 32-bit targets. Some(NONE), Some(WIDE)
    // and all larger IDs are real values stored verbatim in the overflow list.
    fn node(&mut self, value: usize) {
        if value < NONE as usize {
            self.words.push(value as u32);
        } else {
            self.wide.push(value);
            self.words.push(WIDE);
        }
    }

    fn optional(&mut self, value: Option<usize>) {
        if let Some(id) = value {
            self.node(id);
        } else {
            self.words.push(NONE);
        }
    }

    fn flag(&mut self, value: bool) {
        self.flags.push(value);
    }

    fn args(&mut self, mut values: Vec<Arg>) {
        self.node(values.len());
        self.args.append(&mut values);
    }

    fn keys(&mut self, mut values: Vec<StaticKey>) {
        self.node(values.len());
        self.keys.append(&mut values);
    }

    fn key(&mut self, value: TaintPropKey) {
        self.props.push(value);
    }

    fn iter(&self) -> impl Iterator<Item = Borrowed<'_>> {
        let mut reader = Reader {
            words: self.words.iter(),
            wide: self.wide.iter(),
            flags: self.flags.iter(),
            args: &self.args,
            keys: &self.keys,
            props: self.props.iter(),
        };
        self.tags.iter().map(move |&tag| reader.read(tag))
    }
}

struct Reader<'a> {
    words: std::slice::Iter<'a, u32>,
    wide: std::slice::Iter<'a, usize>,
    flags: std::slice::Iter<'a, bool>,
    args: &'a [Arg],
    keys: &'a [StaticKey],
    props: std::slice::Iter<'a, TaintPropKey>,
}

impl<'a> Reader<'a> {
    fn node(&mut self) -> usize {
        match *self.words.next().unwrap() {
            WIDE => *self.wide.next().unwrap(),
            n => n as usize,
        }
    }

    fn optional(&mut self) -> Option<usize> {
        match *self.words.next().unwrap() {
            NONE => None,
            WIDE => Some(*self.wide.next().unwrap()),
            n => Some(n as usize),
        }
    }

    fn flag(&mut self) -> bool {
        *self.flags.next().unwrap()
    }

    fn args(&mut self) -> &'a [Arg] {
        let len = self.node();
        self.args.split_off(..len).unwrap()
    }

    fn keys(&mut self) -> &'a [StaticKey] {
        let len = self.node();
        self.keys.split_off(..len).unwrap()
    }

    fn key(&mut self) -> &'a TaintPropKey {
        self.props.next().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_width_operands_and_staged_calls_preserve_indices_and_arguments() {
        use PendingBuiltinOp::*;
        let mut ops = BuiltinOps::default();
        for n in 0..BLOCK_ROWS + 1 {
            ops.push(StringTransform { recv: n, result: 0 });
        }
        let mut staged = BuiltinOps::default();
        let rows: Vec<PendingBuiltinOp> = vec![
            MapSet {
                recv: NONE as usize,
                key_arg: None,
                key: TaintPropKey::Named("名称".into()),
                val_arg: Some(WIDE as usize),
                result: usize::MAX,
            },
            FnBind {
                recv: usize::MAX,
                this_arg: Some(NONE as usize),
                shifted_raw_args: vec![(0, true), (usize::MAX, false)],
                shifted_static_keys: vec![Some("".into()), None],
                result: 0,
            },
            FnCall {
                recv: 0,
                this_arg: Some(0),
                shifted_raw_args: vec![(7, false)],
                shifted_static_keys: Vec::new(),
                result: 1,
            },
            LookupPredicate {
                recv: 3,
                key_arg: Some(usize::MAX),
                allow_map: true,
                allow_set: false,
                allow_array: false,
                allow_string: true,
            },
            MapGet {
                recv: 9,
                key_arg: Some(5),
                key: TaintPropKey::Any,
                result: 12,
            },
            ArrayTransform {
                recv: 12,
                concat_args: vec![(7, true)],
                allow_string: false,
                allow_array_like: true,
                flatten_once: false,
                out_arr: 15,
                result: 16,
            },
        ];
        for row in rows {
            staged.push(row);
        }
        let start = ops.len();
        ops.append(&mut staged);
        assert_eq!(staged.len(), 0);
        assert_eq!(staged.iter().count(), 0);
        assert_eq!(ops.len(), start + 6);
        for _ in 0..2 {
            let mut iter = ops.iter();
            for n in 0..start {
                assert!(
                    matches!(iter.next(), Some(StringTransform { recv, result: 0 }) if recv == n)
                );
            }
            assert!(matches!(iter.next(), Some(MapSet {
                recv, key_arg: None, key: TaintPropKey::Named(s), val_arg: Some(v), result: usize::MAX
            }) if recv == NONE as usize && v == WIDE as usize && &**s == "名称"));
            assert!(matches!(iter.next(), Some(FnBind {
                recv: usize::MAX, this_arg: Some(a), shifted_raw_args: [(0, true), (usize::MAX, false)],
                shifted_static_keys: [Some(s), None], result: 0
            }) if a == NONE as usize && s.is_empty()));
            assert!(matches!(
                iter.next(),
                Some(FnCall {
                    recv: 0,
                    this_arg: Some(0),
                    shifted_raw_args: [(7, false)],
                    shifted_static_keys: [],
                    result: 1
                })
            ));
            assert!(matches!(
                iter.next(),
                Some(LookupPredicate {
                    recv: 3,
                    key_arg: Some(usize::MAX),
                    allow_map: true,
                    allow_set: false,
                    allow_array: false,
                    allow_string: true
                })
            ));
            assert!(matches!(
                iter.next(),
                Some(MapGet {
                    recv: 9,
                    key_arg: Some(5),
                    key: TaintPropKey::Any,
                    result: 12
                })
            ));
            assert!(matches!(
                iter.next(),
                Some(ArrayTransform {
                    recv: 12,
                    concat_args: [(7, true)],
                    allow_string: false,
                    allow_array_like: true,
                    flatten_once: false,
                    out_arr: 15,
                    result: 16
                })
            ));
            assert!(iter.next().is_none());
        }
    }
}
