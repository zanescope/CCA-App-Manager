//! During collection each literal needs its span and its node. Both locations
//! normally increase together, even across nested lexical scopes. Keep a full
//! record for long strings, large gaps, and syntax evaluated out of order.
use super::NodeSet;

#[derive(Default)]
pub(super) struct LiteralSpans {
    rows: Vec<u32>,
    escapes: Vec<(u32, u32, usize)>,
    last_start: u32,
    last_node: usize,
    unordered: bool,
}

impl LiteralSpans {
    pub(super) fn push(&mut self, (start, end, node): (u32, u32, usize)) {
        let gap = start.wrapping_sub(self.last_start);
        let len = end.wrapping_sub(start);
        let step = node.wrapping_sub(self.last_node);
        let ordered = start > self.last_start;
        if ordered && gap < 4096 && len < 1024 && step < 1024 {
            self.rows.push((gap << 20) | (len << 10) | step as u32);
        } else {
            self.unordered |= !ordered && !self.rows.is_empty();
            self.rows.push(0);
            self.escapes.push((start, end, node));
        }
        self.last_start = start;
        self.last_node = node;
    }

    pub(super) fn protected(self, tainted: &NodeSet) -> Box<[(u32, u32)]> {
        let mut escapes = self.escapes.into_iter();
        let (mut start, mut node) = (0u32, 0usize);
        let records = self.rows.into_iter().map(|packed| {
            if packed == 0 {
                let record = escapes.next().expect("one escape per full literal span");
                (start, node) = (record.0, record.2);
                record
            } else {
                start += packed >> 20;
                node = node.wrapping_add((packed & 1023) as usize);
                (start, start.wrapping_add((packed >> 10) & 1023), node)
            }
        });
        let select = |(start, end, node)| tainted.contains(node).then_some((start, end));
        if !self.unordered {
            return records.filter_map(select).collect();
        }
        // Repeated evaluation gives a span multiple nodes. As in the full
        // representation, choose its newest node *before* checking taint.
        let mut entries: Vec<_> = records.collect();
        entries.sort_unstable_by_key(|&(a, b, id)| (a, b, std::cmp::Reverse(id)));
        entries.dedup_by_key(|entry| (entry.0, entry.1));
        entries.into_iter().filter_map(select).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_literals_match_latest_node_before_filtering() {
        let mut nodes = NodeSet::new(12000);
        for id in (0..12000).step_by(2) {
            nodes.insert(id);
        }
        for entries in [
            vec![
                (0, 2, 2),
                (2, 1025, 4),
                (4097, 4100, 1027),
                (8193, 14000, 2052),
            ],
            vec![
                (50, 55, 2),
                (40, 42, 1026),
                (50, 55, 1027),
                (50, 57, 1028),
                (51, 90, 1030),
            ],
            vec![(1, 17, 4), (u32::MAX - 100, u32::MAX - 4, 8), (1, 17, 10)],
        ] {
            let mut expected = std::collections::BTreeMap::new();
            let mut rows = LiteralSpans::default();
            for (start, end, node) in entries {
                expected.insert((start, end), node);
                rows.push((start, end, node));
            }
            let expected: Vec<_> = expected
                .into_iter()
                .filter_map(|(span, node)| nodes.contains(node).then_some(span))
                .collect();
            assert_eq!(&*rows.protected(&nodes), expected);
        }
    }
}
