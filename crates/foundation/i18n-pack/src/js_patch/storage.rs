//! Dense metadata for nodes created while visiting module bodies. Call resolution
//! borrows parameter slices directly, even for signatures beyond the compact range.
use super::{ContainerKind, TaintFnSig};

// Allocations get dense node IDs, but nested functions and arrays finish
// inside-out. Keep the original row order and index groups of 64 nodes
// directly. Each link packs a 1-based row and the six remaining node bits.
// Fresh allocations give a hard bound of 64 probes, usually just one or two.
#[derive(Default)]
pub(super) struct NodeRows {
    pages: Vec<Vec<u32>>,
    previous: Vec<u32>,
}

impl NodeRows {
    const SHIFT: u32 = 6;
    const MASK: u32 = (1 << Self::SHIFT) - 1;
    const GROUPS: usize = 1024;
    const MAX_ROWS: usize = (u32::MAX >> Self::SHIFT) as usize;

    // Sparse high IDs only allocate their own page, not all intervening
    // groups. Grow the first page normally for small single-file patches.
    pub(super) fn try_insert(&mut self, node: usize) -> bool {
        if node > u32::MAX as usize || self.previous.len() >= Self::MAX_ROWS {
            return false;
        }
        let group = node >> Self::SHIFT;
        let page = group / Self::GROUPS;
        let slot = group % Self::GROUPS;
        if page >= self.pages.len() {
            self.pages.resize_with(page + 1, Vec::new);
        }
        let heads = &mut self.pages[page];
        if slot >= heads.len() {
            heads.resize(if page == 0 { slot + 1 } else { Self::GROUPS }, 0);
        }
        let head = &mut heads[slot];
        self.previous.push(*head);
        *head = ((self.previous.len() as u32) << Self::SHIFT) | (node as u32 & Self::MASK);
        true
    }

    pub(super) fn get(&self, node: usize) -> Option<usize> {
        let group = node >> Self::SHIFT;
        let mut link = *self
            .pages
            .get(group / Self::GROUPS)?
            .get(group % Self::GROUPS)?;
        while link != 0 {
            let row = (link >> Self::SHIFT) as usize - 1;
            if link & Self::MASK == node as u32 & Self::MASK {
                return Some(row);
            }
            link = self.previous[row];
        }
        None
    }
}

#[derive(Default)]
pub(super) struct FunctionTable {
    by_node: NodeRows,
    entries: Vec<Signature>,
    params: Vec<usize>,
    // Preserve insertion order for the unresolved-return guard after a wide ID.
    wide: hashlink::LinkedHashMap<usize, WideSignature>,
}

struct Signature {
    this_param: u32,
    rest_param: u32,
    arguments_node: u32,
    ret: u32,
    params_end: u32,
}

struct WideSignature {
    this_param: Option<usize>,
    rest_param: Option<usize>,
    arguments_node: Option<usize>,
    ret: usize,
    params: Box<[usize]>,
}

impl FunctionTable {
    pub(super) fn insert(&mut self, node: usize, sig: TaintFnSig<'_>) {
        const LIMIT: usize = u32::MAX as usize;
        if !self.wide.is_empty()
            || sig.params.len() > LIMIT - self.params.len()
            || sig.ret > LIMIT
            || sig.this_param.is_some_and(|v| v >= LIMIT)
            || sig.rest_param.is_some_and(|v| v >= LIMIT)
            || sig.arguments_node.is_some_and(|v| v >= LIMIT)
            || !self.by_node.try_insert(node)
        {
            self.wide.insert(
                node,
                WideSignature {
                    this_param: sig.this_param,
                    rest_param: sig.rest_param,
                    arguments_node: sig.arguments_node,
                    ret: sig.ret,
                    params: sig.params.into(),
                },
            );
            return;
        }
        self.params.extend_from_slice(sig.params);
        self.entries.push(Signature {
            this_param: sig.this_param.unwrap_or(LIMIT) as u32,
            rest_param: sig.rest_param.unwrap_or(LIMIT) as u32,
            arguments_node: sig.arguments_node.unwrap_or(LIMIT) as u32,
            ret: sig.ret as u32,
            params_end: self.params.len() as u32,
        });
    }

    pub(super) fn get(&self, node: &usize) -> Option<TaintFnSig<'_>> {
        if !self.wide.is_empty() {
            if let Some(sig) = self.wide.get(node) {
                return Some(TaintFnSig {
                    this_param: sig.this_param,
                    rest_param: sig.rest_param,
                    arguments_node: sig.arguments_node,
                    ret: sig.ret,
                    params: &sig.params,
                });
            }
        }
        let i = self.by_node.get(*node)?;
        let record = &self.entries[i];
        let start = if i == 0 {
            0
        } else {
            self.entries[i - 1].params_end as usize
        };
        let present = |id| (id != u32::MAX).then_some(id as usize);
        Some(TaintFnSig {
            this_param: present(record.this_param),
            rest_param: present(record.rest_param),
            arguments_node: present(record.arguments_node),
            ret: record.ret as usize,
            params: &self.params[start..record.params_end as usize],
        })
    }

    pub(super) fn contains_key(&self, node: &usize) -> bool {
        self.by_node.get(*node).is_some() || (!self.wide.is_empty() && self.wide.contains_key(node))
    }

    pub(super) fn returns(&self) -> impl Iterator<Item = usize> + '_ {
        self.entries
            .iter()
            .map(|s| s.ret as usize)
            .chain(self.wide.values().map(|s| s.ret))
    }
}

// Dense node IDs include a fresh arguments array for each ordinary function.
// Two bits per node distinguish unknown, Array, Map and Set without hashing.
#[derive(Default)]
pub(super) struct Containers(Vec<u8>);

impl Containers {
    pub(super) fn insert(&mut self, node: usize, kind: ContainerKind) {
        let index = node / 4;
        if index >= self.0.len() {
            self.0.resize(index + 1, 0);
        }
        let bits = match kind {
            ContainerKind::Array => 1,
            ContainerKind::Map => 2,
            ContainerKind::Set => 3,
        };
        let shift = (node % 4) * 2;
        self.0[index] = (self.0[index] & !(3 << shift)) | (bits << shift);
    }

    pub(super) fn get(&self, node: &usize) -> Option<&ContainerKind> {
        match (self.0.get(*node / 4)? >> ((*node % 4) * 2)) & 3 {
            1 => Some(&ContainerKind::Array),
            2 => Some(&ContainerKind::Map),
            3 => Some(&ContainerKind::Set),
            _ => None,
        }
    }

    pub(super) fn contains_key(&self, node: &usize) -> bool {
        self.get(node).is_some()
    }

    pub(super) fn arrays(&self) -> impl Iterator<Item = usize> + '_ {
        self.0
            .iter()
            .enumerate()
            .filter(|(_, b)| **b != 0)
            .flat_map(|(i, b)| {
                (0..4).filter_map(move |j| ((b >> (j * 2)) & 3 == 1).then_some(i * 4 + j))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn node_rows_match_a_map_across_inside_out_pages_and_sparse_ids() {
        let mut rows = NodeRows::default();
        let mut reference = HashMap::new();
        let page = NodeRows::GROUPS << NodeRows::SHIFT;
        for id in (0..128)
            .rev()
            .chain((page - 32..page + 32).rev())
            .chain((2 * page..3 * page).step_by(43))
            .chain([u32::MAX as usize])
        {
            assert!(rows.try_insert(id));
            reference.insert(id, reference.len());
        }
        for id in (0..3 * page).chain([u32::MAX as usize - 1, u32::MAX as usize, usize::MAX]) {
            assert_eq!(rows.get(id), reference.get(&id).copied());
        }
        #[cfg(target_pointer_width = "64")]
        {
            assert!(!rows.try_insert(u32::MAX as usize + 1));
            assert_eq!(rows.get(u32::MAX as usize + 1), None);
            assert_eq!(rows.get(0), reference.get(&0).copied());
        }
    }

    #[test]
    fn nested_functions_keep_parameters_and_wide_optional_ids() {
        let mut fns = FunctionTable::default();
        let max = u32::MAX as usize;
        for (node, id, params) in [
            (8, 1, &[3, 4][..]),
            (0, 2, &[]),
            (7, max, &[7]),
            (5, 8, &[1, 3, 2]),
        ] {
            fns.insert(
                node,
                TaintFnSig {
                    this_param: Some(id),
                    arguments_node: None,
                    rest_param: Some(id - 1),
                    ret: id,
                    params,
                },
            );
            let sig = fns.get(&node).unwrap();
            assert_eq!(sig.params, params);
            assert_eq!(sig.this_param, Some(id));
            assert_eq!(sig.arguments_node, None);
            assert_eq!(sig.rest_param, Some(id - 1));
            assert!(fns.contains_key(&node));
        }
        assert_eq!(fns.returns().collect::<Vec<_>>(), [1, 2, max, 8]);
        assert_eq!(fns.get(&8).unwrap().params, [3, 4]);
        #[cfg(target_pointer_width = "64")]
        assert!(!fns.contains_key(&(max + 1)));
    }

    #[test]
    fn container_kinds_overwrite_without_aliasing_neighbors() {
        use ContainerKind::*;
        let mut table = Containers::default();
        let mut expected = HashMap::new();
        for (node, kind) in [
            (4, Array),
            (1, Map),
            (3, Set),
            (0, Array),
            (1, Array),
            (4, Map),
            (511, Array),
        ] {
            table.insert(node, kind);
            expected.insert(node, kind);
        }
        for i in 0..520 {
            assert_eq!(table.get(&i), expected.get(&i));
        }
        assert_eq!(table.arrays().collect::<Vec<_>>(), [0, 1, 511]);
    }
}
