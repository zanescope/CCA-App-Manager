//! Binary payloads inside the versioned, authenticated analysis cache. Require
//! both the wire representation and the decoded allocations to fit the budget.
use super::{
    archive::ModuleScan, prepass::LocalScan, ArchiveJsModule, LiteralEvent, ModuleSyntax,
    ProtectedSpans, VisitMode,
};
use std::mem::size_of;

const LIMIT: usize = 32 * 1024 * 1024;
const MIN_SPEC_BYTES: usize = 2; // length and ESM bit, excluding UTF-8 text
const MIN_EVENT_BYTES: usize = 4; // start, length, dictionary slot and visit mode
const MIN_SPAN_BYTES: usize = 2; // graph gap and length

// Keep the same UTF-8 boundary checks for sources released before the graph
// cache lookup. Only pages containing multibyte characters need a bitmap.
const PAGE_BYTES: usize = 512;
const ASCII_PAGE: usize = usize::MAX;

pub(super) struct SourceBounds {
    len: usize,
    pages: Box<[usize]>,
    continuations: Box<[[u64; PAGE_BYTES / 64]]>,
}

impl SourceBounds {
    pub(super) fn new(source: &str) -> Self {
        let mut pages = Vec::new();
        let mut continuations = Vec::new();
        for (page, bytes) in source.as_bytes().chunks(PAGE_BYTES).enumerate() {
            if bytes.is_ascii() {
                continue;
            }
            // Omit both trailing ASCII pages and the index for all-ASCII files.
            pages.resize(page, ASCII_PAGE);
            pages.push(continuations.len());
            let mut bits = [0; PAGE_BYTES / 64];
            for (i, chunk) in bytes.chunks(64).enumerate() {
                if !chunk.is_ascii() {
                    for (j, byte) in chunk.iter().enumerate() {
                        if byte & 0xc0 == 0x80 {
                            bits[i] |= 1 << j;
                        }
                    }
                }
            }
            continuations.push(bits);
        }
        Self {
            len: source.len(),
            pages: pages.into_boxed_slice(),
            continuations: continuations.into_boxed_slice(),
        }
    }

    fn is_char_boundary(&self, offset: usize) -> bool {
        if offset >= self.len {
            return offset == self.len;
        }
        match self.pages.get(offset / PAGE_BYTES) {
            None | Some(&ASCII_PAGE) => true,
            Some(&page) => {
                let word = self.continuations[page][offset % PAGE_BYTES / 64];
                word & (1 << (offset % 64)) == 0
            }
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    budget: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        (bytes.len() <= LIMIT).then_some(Self {
            bytes,
            budget: LIMIT,
        })
    }

    fn number(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(
            self.bytes.split_off(..4)?.try_into().ok()?,
        ))
    }

    fn boolean(&mut self) -> Option<bool> {
        match self.bytes.split_off_first()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    // Canonical unsigned LEB128. Reject truncated, overlong and overflowing
    // integers rather than allowing distinct encodings of the same span.
    fn varint(&mut self) -> Option<u32> {
        let first = *self.bytes.split_off_first()?;
        if first < 128 {
            return Some(u32::from(first));
        }
        let mut value = u32::from(first & 127);
        for shift in [7, 14, 21, 28] {
            let byte = *self.bytes.split_off_first()?;
            if byte == 0 || (shift == 28 && byte > 15) {
                return None;
            }
            value |= u32::from(byte & 127) << shift;
            if byte < 128 {
                return Some(value);
            }
        }
        None
    }

    fn reserve<T>(&mut self, count: usize, width: usize) -> Option<Vec<T>> {
        if count > self.bytes.len() / width {
            return None;
        }
        self.budget = self
            .budget
            .checked_sub(count.checked_mul(size_of::<T>())?)?;
        let mut items = Vec::new();
        items.try_reserve_exact(count).ok()?;
        Some(items)
    }
}

fn varint_len(n: u32) -> usize {
    (u32::BITS - n.leading_zeros()).div_ceil(7).max(1) as usize
}

fn put_varint(mut n: u32, out: &mut Vec<u8>) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Append a complete record or leave the existing pack untouched.
pub(super) fn encode_scan(scan: &LocalScan, out: &mut Vec<u8>) -> Option<()> {
    let specs = scan.specs.len();
    let events = scan.events.len();
    let text = scan
        .specs
        .iter()
        .try_fold(0usize, |len, (s, _)| len.checked_add(s.len()))?;
    let heap = text
        .checked_add(specs.checked_mul(size_of::<(String, bool)>())?)?
        .checked_add(events.checked_mul(size_of::<LiteralEvent>())?)?;
    if heap > LIMIT {
        return None;
    }
    let mut len = 9 + text + specs + events;
    for (spec, _) in &scan.specs {
        len += varint_len(spec.len() as u32);
    }
    for e in &scan.events {
        if e.end <= e.start {
            return None;
        }
        len += varint_len(e.start) + varint_len(e.end - e.start) + varint_len(e.slot);
    }
    if len > LIMIT.checked_sub(out.len())? {
        return None;
    }
    out.try_reserve(len).ok()?;
    out.push(u8::from(scan.syntax.esm) | (u8::from(scan.syntax.parse_failed) << 1));
    out.extend_from_slice(&(specs as u32).to_le_bytes());
    for (spec, esm) in &scan.specs {
        put_varint(spec.len() as u32, out);
        out.push(u8::from(*esm));
        out.extend_from_slice(spec.as_bytes());
    }
    out.extend_from_slice(&(events as u32).to_le_bytes());
    for event in &scan.events {
        put_varint(event.start, out);
        put_varint(event.end - event.start, out);
        put_varint(event.slot, out);
        out.push(match event.mode {
            VisitMode::Preserve => 0,
            VisitMode::Translate => 1,
            VisitMode::Protected => 2,
        });
    }
    Some(())
}

pub(super) fn decode_scan(
    bytes: &[u8],
    source: &str,
    slots: usize,
    read_only: bool,
) -> Option<LocalScan> {
    let mut input = Reader::new(bytes)?;
    let flags = *input.bytes.split_off_first()?;
    let syntax = ModuleSyntax {
        esm: flags == 1,
        parse_failed: flags == 2,
    };
    let count = input.number()? as usize;
    if flags > 2 || (source.is_empty() && (flags != 0 || count != 0)) {
        return None;
    }
    let mut specs = input.reserve(count, MIN_SPEC_BYTES)?;
    for _ in 0..count {
        let len = input.varint()? as usize;
        let esm = input.boolean()?;
        input.budget = input.budget.checked_sub(len)?;
        let spec = std::str::from_utf8(input.bytes.split_off(..len)?).ok()?;
        specs.push((spec.to_owned(), esm));
    }
    let count = input.number()? as usize;
    if count != 0 && (read_only || syntax.parse_failed) {
        return None;
    }
    // Unlike graph spans, visits may repeat and arrive out of source order.
    // Sticky protection and caller predicates depend on the original sequence.
    let mut events = input.reserve(count, MIN_EVENT_BYTES)?;
    for _ in 0..count {
        let start = input.varint()?;
        let end = start.checked_add(input.varint()?)?;
        if start >= end
            || !source.is_char_boundary(start as usize)
            || !source.is_char_boundary(end as usize)
        {
            return None;
        }
        let slot = input.varint()?;
        let mode = match input.bytes.split_off_first()? {
            0 => VisitMode::Preserve,
            1 => VisitMode::Translate,
            2 => VisitMode::Protected,
            _ => return None,
        };
        if slot == u32::MAX {
            if mode != VisitMode::Protected {
                return None;
            }
        } else if slot as usize >= slots {
            return None;
        }
        events.push(LiteralEvent {
            start,
            end,
            slot,
            mode,
        });
    }
    input.bytes.is_empty().then_some(LocalScan {
        syntax,
        specs,
        events: events.into_boxed_slice(),
    })
}

// Graph rows are sorted and disjoint, so most adjacent gaps and lengths
// fit in one byte. Keep the decoded size limit independent of wire size.
fn decode_spans(
    input: &mut Reader<'_>,
    count: usize,
    row: &mut Vec<(u32, u32)>,
    valid: impl Fn(usize, usize) -> bool,
) -> Option<()> {
    let mut previous_end = 0u32;
    for _ in 0..count {
        let start = previous_end.checked_add(input.varint()?)?;
        let end = start.checked_add(input.varint()?)?;
        if start == end || !valid(start as usize, end as usize) {
            return None;
        }
        previous_end = end;
        row.push((start, end));
    }
    Some(())
}

pub(super) fn encode_graph(spans: &ProtectedSpans) -> Option<Vec<u8>> {
    if spans.storage_bytes() > LIMIT {
        return None;
    }
    let count = spans.modules.len();
    // Bound allocations before writing. The decoded limit also bounds
    // this sum to at most ten bytes per eight-byte span, including on x86.
    let mut len = 5 + count * 4;
    for row in &spans.modules {
        let mut previous_end = 0;
        for &(start, end) in row {
            if end <= start {
                return None;
            }
            len += varint_len(start.checked_sub(previous_end)?) + varint_len(end - start);
            previous_end = end;
        }
    }
    if len > LIMIT {
        return None;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    out.push(u8::from(spans.conservative_export_protection));
    out.extend_from_slice(&(count as u32).to_le_bytes());
    for row in &spans.modules {
        out.extend_from_slice(&(row.len() as u32).to_le_bytes());
        let mut previous_end = 0;
        for &(start, end) in row {
            put_varint(start - previous_end, &mut out);
            put_varint(end - start, &mut out);
            previous_end = end;
        }
    }
    debug_assert_eq!(len, out.len());
    Some(out)
}

pub(super) fn decode_graph_checked(
    bytes: &[u8],
    modules: &[ArchiveJsModule],
    scans: &[ModuleScan],
) -> Option<ProtectedSpans> {
    let mut input = Reader::new(bytes)?;
    let conservative_export_protection = input.boolean()?;
    if input.number()? as usize != modules.len() || scans.len() != modules.len() {
        return None;
    }
    let mut rows = input.reserve(modules.len(), 4)?;
    for (module, scan) in modules.iter().zip(scans) {
        let count = input.number()? as usize;
        if count == 0 {
            rows.push(Box::<[(u32, u32)]>::default());
            continue;
        }
        if module.read_only {
            return None;
        }
        let mut row = input.reserve(count, MIN_SPAN_BYTES)?;
        match &scan.released {
            // With no continuation bytes every offset is a UTF-8 boundary;
            // start < end means the single upper bound covers both offsets.
            Some(bounds) if bounds.pages.is_empty() => {
                decode_spans(&mut input, count, &mut row, |_, end| end <= bounds.len)?;
            }
            Some(bounds) => decode_spans(&mut input, count, &mut row, |start, end| {
                bounds.is_char_boundary(start) && bounds.is_char_boundary(end)
            })?,
            None => decode_spans(&mut input, count, &mut row, |start, end| {
                module.source.is_char_boundary(start) && module.source.is_char_boundary(end)
            })?,
        }
        rows.push(row.into_boxed_slice());
    }
    input.bytes.is_empty().then_some(ProtectedSpans {
        modules: rows,
        conservative_export_protection,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "'中';'x'";

    fn decode_graph(bytes: &[u8], modules: &[ArchiveJsModule]) -> Option<ProtectedSpans> {
        let scans = modules
            .iter()
            .map(|_| ModuleScan::default())
            .collect::<Vec<_>>();
        decode_graph_checked(bytes, modules, &scans)
    }

    fn scan_bytes() -> Vec<u8> {
        let scan = LocalScan {
            syntax: ModuleSyntax {
                esm: true,
                parse_failed: false,
            },
            specs: vec![("./入口".into(), true), ("pkg".into(), false)],
            events: Box::new([
                LiteralEvent {
                    start: 6,
                    end: 9,
                    slot: 1,
                    mode: VisitMode::Preserve,
                },
                LiteralEvent {
                    start: 0,
                    end: 5,
                    slot: 0,
                    mode: VisitMode::Translate,
                },
                LiteralEvent {
                    start: 0,
                    end: 5,
                    slot: u32::MAX,
                    mode: VisitMode::Protected,
                },
            ]),
        };
        let mut bytes = vec![42];
        encode_scan(&scan, &mut bytes).unwrap();
        assert_eq!(bytes.remove(0), 42);
        bytes
    }

    #[test]
    fn scan_roundtrip_keeps_visit_order_and_checks_current_context() {
        let bytes = scan_bytes();
        let scan = decode_scan(&bytes, SOURCE, 2, false).unwrap();
        assert!(scan.syntax.esm && !scan.syntax.parse_failed);
        assert_eq!(
            scan.specs,
            [("./入口".to_owned(), true), ("pkg".to_owned(), false)]
        );
        assert_eq!(scan.events[0].start, 6);
        assert_eq!(scan.events[1].mode, VisitMode::Translate);
        assert_eq!(scan.events[2].slot, u32::MAX);
        let mut encoded = Vec::new();
        encode_scan(&scan, &mut encoded).unwrap();
        assert_eq!(encoded, bytes);
        assert!(decode_scan(&bytes, SOURCE, 1, false).is_none());
        assert!(decode_scan(&bytes, SOURCE, 2, true).is_none());
        assert!(decode_scan(&bytes, "'中'", 2, false).is_none());
    }

    #[test]
    fn invalid_scans_are_misses() {
        let bytes = scan_bytes();
        let invalid = |data: &[u8]| decode_scan(data, SOURCE, 2, false).is_none();
        for n in 0..bytes.len() {
            assert!(invalid(&bytes[..n]));
        }
        let event = bytes.len() - 8; // final event uses the five-byte unknown slot
        assert_eq!(&bytes[event..], &[0, 5, 255, 255, 255, 255, 15, 2]);
        for (offset, value) in [
            (0, 2),
            (0, 3), // events after parse failure, impossible flags
            (6, 2),
            (7, 255), // invalid spec type or UTF-8
            (event, 2),
            (event + 1, 0),  // split codepoint or empty span
            (event + 6, 16), // slot overflows u32
            (event + 7, 1),
            (event + 7, 3), // unknown slot in UI, invalid mode
        ] {
            let mut bad = bytes.clone();
            bad[offset] = value;
            assert!(invalid(&bad));
        }
        for offset in [1, 5, 20] {
            let mut bad = bytes.clone();
            bad[offset..offset + 4].fill(255);
            assert!(invalid(&bad));
        }
        let mut bad = bytes;
        bad.push(0);
        assert!(invalid(&bad));
    }

    #[test]
    fn released_boundaries_match_utf8_across_words_and_pages() {
        let ascii = "x".repeat(PAGE_BYTES * 3);
        let bounds = SourceBounds::new(&ascii);
        assert!(bounds.pages.is_empty() && bounds.continuations.is_empty());
        for source in [
            String::new(),
            ascii.clone(),
            format!("{}🙂{ascii}中{ascii}", "a".repeat(PAGE_BYTES - 1)),
            format!("{}é{ascii}🤖", "b".repeat(63)),
            "aю中🙂".repeat(PAGE_BYTES),
        ] {
            let bounds = SourceBounds::new(&source);
            for offset in 0..=source.len() + 1 {
                assert_eq!(
                    bounds.is_char_boundary(offset),
                    source.is_char_boundary(offset)
                );
            }
            assert!(!bounds.is_char_boundary(usize::MAX));
        }
    }

    #[test]
    fn graph_checks_ranges_for_mixed_released_and_retained_modules() {
        let modules = [
            ArchiveJsModule {
                relative_path: "one.js".into(),
                source: String::new(),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "two.js".into(),
                source: SOURCE.into(),
                read_only: false,
            },
        ];
        let mut scans = [ModuleScan::default(), ModuleScan::default()];
        scans[0].released = Some(SourceBounds::new(SOURCE));
        let mut spans = ProtectedSpans {
            modules: vec![Box::new([(0, 5)]), Box::new([(6, 9)])],
            conservative_export_protection: false,
        };
        let bytes = encode_graph(&spans).unwrap();
        assert!(decode_graph_checked(&bytes, &modules, &scans[..1]).is_none());
        assert_eq!(
            decode_graph_checked(&bytes, &modules, &scans)
                .unwrap()
                .modules,
            spans.modules
        );
        for idx in 0..2 {
            for range in [(2, 5), (0, 3), (0, 10)] {
                spans.modules[idx][0] = range;
                let bad = encode_graph(&spans).unwrap();
                assert!(decode_graph_checked(&bad, &modules, &scans).is_none());
            }
            spans.modules[idx][0] = (0, 5);
        }
    }

    #[test]
    fn released_ascii_rows_check_bounds_order_and_read_only_roles() {
        let modules = [ArchiveJsModule {
            relative_path: "ascii.js".into(),
            source: String::new(),
            read_only: false,
        }];
        let mut scans = [ModuleScan::default()];
        scans[0].released = Some(SourceBounds::new("'a';'b'"));
        let mut spans = ProtectedSpans {
            modules: vec![Box::new([(0, 3), (4, 7)])],
            conservative_export_protection: true,
        };
        let bytes = encode_graph(&spans).unwrap();
        let decoded = decode_graph_checked(&bytes, &modules, &scans).unwrap();
        assert_eq!(decoded.modules, spans.modules);
        for bad in [(2, 7), (4, 4), (7, 4), (0, 3), (0, u32::MAX)] {
            spans.modules[0][1] = bad;
            assert!(encode_graph(&spans).is_none());
        }
        spans.modules[0][1] = (4, 8);
        let beyond_end = encode_graph(&spans).unwrap();
        assert!(decode_graph_checked(&beyond_end, &modules, &scans).is_none());
        let mut readonly = modules;
        readonly[0].read_only = true;
        scans[0].released = Some(SourceBounds::new(""));
        assert!(decode_graph_checked(&bytes, &readonly, &scans).is_none());
    }

    #[test]
    fn graph_roundtrip_checks_module_roles_and_sorted_disjoint_utf8_ranges() {
        let module = |read_only| ArchiveJsModule {
            relative_path: "entry.js".into(),
            source: SOURCE.into(),
            read_only,
        };
        let modules = [module(false), module(true)];
        let spans = ProtectedSpans {
            modules: vec![Box::new([(0, 5), (6, 9)]), Box::default()],
            conservative_export_protection: true,
        };
        let bytes = encode_graph(&spans).unwrap();
        let decoded = decode_graph(&bytes, &modules).unwrap();
        assert!(decoded.conservative_export_protection);
        assert_eq!(decoded.modules, spans.modules);
        assert!(decode_graph(&bytes, &modules[..1]).is_none());
        assert!(decode_graph(&bytes, &[module(true), module(false)]).is_none());
        for n in 0..bytes.len() {
            assert!(decode_graph(&bytes[..n], &modules).is_none());
        }
        // Header, row size, two gap/length pairs, empty read-only row.
        assert_eq!(&bytes[9..13], &[0, 5, 1, 3]);
        for (offset, value) in [(0, 2), (9, 2), (10, 0), (11, 2), (12, 0), (13, 4)] {
            let mut bad = bytes.clone();
            bad[offset] = value;
            assert!(decode_graph(&bad, &modules).is_none());
        }
        let mut bad = bytes.clone();
        bad[5..9].fill(255);
        assert!(decode_graph(&bad, &modules).is_none());
        let mut bad = bytes;
        bad.push(0);
        assert!(decode_graph(&bad, &modules).is_none());
    }

    #[test]
    fn compact_graph_checks_overflow_canonical_encoding_and_decoded_budget() {
        for n in [0, 1, 127, 128, 16383, 16384, 1 << 21, 1 << 28, u32::MAX] {
            let mut bytes = Vec::new();
            put_varint(n, &mut bytes);
            assert_eq!(bytes.len(), varint_len(n));
            let mut input = Reader::new(&bytes).unwrap();
            assert_eq!(input.varint(), Some(n));
            assert!(input.bytes.is_empty());
        }
        let invalid = |data: &[u8], count| {
            let mut input = Reader::new(data).unwrap();
            decode_spans(&mut input, count, &mut Vec::new(), |_, _| true).is_none()
        };
        assert!(invalid(&[0, 0], 1));
        assert!(invalid(&[0x80, 0, 1], 1));
        assert!(invalid(&[0, 0x80], 1));
        assert!(invalid(&[0xff, 0xff, 0xff, 0xff, 16, 1], 1));
        assert!(invalid(&[0xff, 0xff, 0xff, 0xff, 15, 1], 1));
        assert!(invalid(&[0, 1, 0xff, 0xff, 0xff, 0xff, 15, 1], 2));
        let mut input = Reader::new(&[0, 1, 0, 1]).unwrap();
        input.budget = 15;
        assert!(input.reserve::<(u32, u32)>(2, MIN_SPAN_BYTES).is_none());
    }

    #[test]
    fn compact_scan_checks_multibyte_fields_and_unsigned_end_overflow() {
        let source = "a".repeat(100_000);
        let scan = LocalScan {
            syntax: ModuleSyntax {
                esm: false,
                parse_failed: false,
            },
            specs: vec![("模块".repeat(100), false)],
            events: Box::new([LiteralEvent {
                start: 65_536,
                end: 100_000,
                slot: 40_000,
                mode: VisitMode::Translate,
            }]),
        };
        let mut bytes = Vec::new();
        encode_scan(&scan, &mut bytes).unwrap();
        let decoded = decode_scan(&bytes, &source, 40_001, false).unwrap();
        assert_eq!(decoded.specs, scan.specs);
        let mut encoded = Vec::new();
        encode_scan(&decoded, &mut encoded).unwrap();
        assert_eq!(encoded, bytes);
        let mut overflow = vec![0, 0, 0, 0, 0, 1, 0, 0, 0];
        put_varint(1, &mut overflow);
        put_varint(u32::MAX, &mut overflow);
        overflow.extend_from_slice(&[0, 0]);
        assert!(decode_scan(&overflow, &source, 1, false).is_none());
    }

    #[test]
    fn compact_graph_handles_large_gaps_long_spans_and_adjacent_literals() {
        let modules = [ArchiveJsModule {
            relative_path: "compact.js".into(),
            source: "a".repeat(100_000),
            read_only: false,
        }];
        let spans = ProtectedSpans {
            modules: vec![Box::new([(0, 128), (128, 129), (20_000, 100_000)])],
            conservative_export_protection: false,
        };
        let bytes = encode_graph(&spans).unwrap();
        assert_eq!(
            decode_graph(&bytes, &modules).unwrap().modules,
            spans.modules
        );
    }
}
