//! Share the loader's AST with candidate collection. Keep a second parse for
//! cross-file analysis after all imports and module kinds have been registered.
use super::{
    cache, has_typescript_extension, index_literals, loader_hints, parse_js, parse_js_for_path,
    prepass, protected_spans, ArchiveAnalysisLimits, ArchiveJsModule, AstPatcher,
    JsLiteralPatchStats, JsPatchOptions, LiteralIndex, ModuleLoaderHints, ModuleSyntax,
};
use oxc_allocator::Allocator;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

type Edit = (usize, usize, String);
type ScanResult = (cache::Key, Arc<prepass::LocalScan>);

// Overlap reading and verifying the archive on the caller with hashing and
// looking up the previous block. Scanner also parses isolated cache misses.
// Only owned sources cross the thread boundary. Predicates, replay and the
// input iterator stay on the caller, with each callback in source order.
fn scan_stream(
    scanner: &prepass::Scanner<'_>,
    input: impl Iterator<Item = ArchiveJsModule>,
    mut accept: impl FnMut(ArchiveJsModule, ScanResult),
) {
    const BLOCK_BYTES: usize = 512 * 1024;
    const BLOCK_FILES: usize = 96;
    let parallel = input.size_hint().1.is_none_or(|n| n > 1)
        && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1);
    let mut input = input.fuse();
    std::thread::scope(|scope| {
        let (send, requests) = std::sync::mpsc::sync_channel::<Vec<ArchiveJsModule>>(1);
        let (reply, results) = std::sync::mpsc::sync_channel(1);
        let worker = parallel.then(|| {
            std::thread::Builder::new()
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || {
                    let mut arena = Allocator::default();
                    for block in requests {
                        let ready: Vec<_> = block
                            .into_iter()
                            .map(|module| {
                                let scan = scanner.scan(&module, &mut arena);
                                (module, scan)
                            })
                            .collect();
                        if reply.send(ready).is_err() {
                            break;
                        }
                    }
                })
        });
        if !matches!(worker, Some(Ok(_))) {
            let mut arena = Allocator::default();
            for module in input {
                let scan = scanner.scan(&module, &mut arena);
                accept(module, scan);
            }
            return;
        }
        let mut consume = || {
            for (module, scan) in results.recv().expect("module scanner stopped") {
                accept(module, scan);
            }
        };
        let mut pending = false;
        loop {
            let mut block = Vec::new();
            let mut bytes = 0;
            for module in input.by_ref().take(BLOCK_FILES) {
                bytes += module.source.len();
                block.push(module);
                if bytes >= BLOCK_BYTES {
                    break;
                }
            }
            if block.is_empty() {
                break;
            }
            send.send(block).expect("module scanner stopped");
            if pending {
                consume();
            }
            // A single minified bundle can exceed the block budget. Drain it
            // before reading again so two oversized sources never overlap.
            pending = bytes <= 2 * BLOCK_BYTES;
            if !pending {
                consume();
            }
        }
        if pending {
            consume();
        }
    });
}

#[derive(Default)]
pub(super) struct ModuleScan {
    pub(super) key: Option<cache::Key>,
    pub(super) syntax: Option<ModuleSyntax>,
    pub(super) discard_source: bool,
    pub(super) released: Option<super::codec::SourceBounds>,
    decision: Option<(JsLiteralPatchStats, Vec<Edit>)>,
}

/// Scans stay attached to their input, dictionary and predicates. Appending
/// dependencies never invalidates existing module indices or earlier decisions.
pub struct JsModuleBatch<'a, Retain = ()> {
    modules: Cow<'a, [ArchiveJsModule]>,
    scans: Vec<ModuleScan>,
    index: LiteralIndex<'a>,
    options: &'a JsPatchOptions<'a>,
    retain: Retain,
}

impl<'a> JsModuleBatch<'a> {
    pub fn new(
        modules: Vec<ArchiveJsModule>,
        dictionary: &'a BTreeMap<String, String>,
        options: &'a JsPatchOptions<'a>,
    ) -> Self {
        Self::with_sources(Cow::Owned(modules), dictionary, options)
    }

    fn with_sources(
        modules: Cow<'a, [ArchiveJsModule]>,
        dictionary: &'a BTreeMap<String, String>,
        options: &'a JsPatchOptions<'a>,
    ) -> Self {
        Self {
            scans: (0..modules.len()).map(|_| ModuleScan::default()).collect(),
            modules,
            index: index_literals(dictionary),
            options,
            retain: (),
        }
    }

    /// Read a complete, explicitly resolved batch in file order. Try an
    /// initial cache hit before choosing the low-memory replay path. On a
    /// cold start keep the parallel parser and avoid rereading the archive.
    /// If the returned spec list is nonempty it covers the entire initial
    /// batch. Use it instead of requesting loader hints for those indices.
    pub fn from_reader<F: Fn(&ArchiveJsModule) -> bool>(
        mut input: impl Iterator<Item = ArchiveJsModule>,
        dictionary: &'a BTreeMap<String, String>,
        options: &'a JsPatchOptions<'a>,
        explicit: bool,
        retain: F,
    ) -> (JsModuleBatch<'a, F>, Vec<prepass::Specs>) {
        let mut batch = JsModuleBatch {
            modules: Cow::Owned(Vec::new()),
            scans: Vec::new(),
            index: index_literals(dictionary),
            options,
            retain,
        };
        let mut specs = Vec::new();
        if explicit
            && !batch.index.entries.is_empty()
            && batch.index.entries.len() < u32::MAX as usize
        {
            // Wait for the same size threshold as pre_scan, including when
            // some proposed entries failed integrity checks or UTF-8 decoding.
            let mut bytes = 0;
            for module in input.by_ref() {
                bytes += module.source.len();
                batch.push(module);
                if bytes >= cache::MIN_ARCHIVE {
                    break;
                }
            }
            if bytes >= cache::MIN_ARCHIVE {
                let mut scanner =
                    prepass::Scanner::new(&batch.index, options.extra_structural_props, true);
                if let Some(first) = scanner.cached(&batch.modules[0]) {
                    let mut results = Vec::new();
                    let mut stream = std::mem::take(batch.modules.to_mut())
                        .into_iter()
                        .chain(input);
                    batch.scans.clear();
                    let mut consume = |mut module: ArchiveJsModule, (key, local): ScanResult| {
                        let mut scan = ModuleScan::default();
                        scan.replay(&module, &batch.index, options, key, &local);
                        specs.push(local.specs.clone());
                        results.push((results.len(), key, local));
                        if !(batch.retain)(&module) {
                            // Read-only modules must have zero graph spans.
                            // The graph decoder rejects any other row before
                            // consulting its boundary map.
                            scan.released =
                                Some(super::codec::SourceBounds::new(if module.read_only {
                                    ""
                                } else {
                                    &module.source
                                }));
                            module.source = String::new();
                        }
                        batch.modules.to_mut().push(module);
                        batch.scans.push(scan);
                    };
                    consume(stream.next().expect("first cached module"), first);
                    scan_stream(&scanner, stream, consume);
                    scanner.save(&results);
                    return (batch, specs);
                }
            }
        }
        for module in input {
            batch.push(module);
        }
        (batch, specs)
    }

    pub fn visit<E>(
        self,
        package_jsons_raw: &BTreeMap<String, String>,
        limits: &ArchiveAnalysisLimits,
        retain_original: impl Fn(&ArchiveJsModule) -> bool,
        emit: impl FnMut(usize, JsLiteralPatchStats, Option<String>, Option<&str>) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.finish(
            package_jsons_raw,
            limits,
            |_| unreachable!("owned sources"),
            |_| unreachable!(),
            |_, m| retain_original(m),
            emit,
        )
    }
}

impl ModuleScan {
    fn protect(&mut self, spans: &[(u32, u32)]) {
        let Some((stats, edits)) = &mut self.decision else {
            return;
        };
        let candidates = edits.len();
        edits.retain(|&(start, end, _)| spans.binary_search(&(start as u32, end as u32)).is_err());
        let skipped = candidates - edits.len();
        stats.skipped_trap_count += skipped;
        stats.replaced_count -= skipped;
    }

    fn can_discard(&self) -> bool {
        self.decision
            .as_ref()
            .is_none_or(|(_, edits)| edits.is_empty())
    }

    fn replay(
        &mut self,
        module: &ArchiveJsModule,
        index: &LiteralIndex<'_>,
        options: &JsPatchOptions<'_>,
        key: cache::Key,
        cached: &prepass::LocalScan,
    ) {
        self.key = Some(key);
        self.syntax = Some(cached.syntax);
        if !module.read_only && !cached.syntax.parse_failed && !cached.events.is_empty() {
            let mut patcher = AstPatcher::new(&module.source, index, options);
            for e in cached.events.iter() {
                let slot = (e.slot != u32::MAX).then_some(e.slot as usize);
                patcher.apply_candidate(e.start, e.end, slot, e.mode);
            }
            self.decision = Some(patcher.finalize());
        }
    }
}

impl<'a, F> JsModuleBatch<'a, F> {
    /// Paths and read-only flags remain valid. Streamed sources that have
    /// already been released are represented by empty strings.
    pub fn modules(&self) -> &[ArchiveJsModule] {
        &self.modules
    }

    pub fn push(&mut self, module: ArchiveJsModule) -> usize {
        let idx = self.modules.len();
        self.modules.to_mut().push(module);
        self.scans.push(ModuleScan::default());
        idx
    }

    /// Collect only explicit load edges for the already complete package set.
    /// On small inputs the caller can continue to request hints on demand.
    pub fn prefetch_explicit_specs(&mut self) -> Vec<Vec<(String, bool)>> {
        self.pre_scan(true)
    }

    fn pre_scan(&mut self, explicit: bool) -> Vec<prepass::Specs> {
        let mut specs = Vec::new();
        if self.index.entries.is_empty()
            || self.index.entries.len() >= u32::MAX as usize
            || self.scans.iter().any(|scan| scan.syntax.is_some())
            || self.modules.iter().map(|m| m.source.len()).sum::<usize>() < cache::MIN_ARCHIVE
        {
            return specs;
        }
        let scans = &mut self.scans;
        prepass::scan_modules(
            &self.modules,
            &self.index,
            self.options.extra_structural_props,
            explicit,
            |idx, key, cached| {
                let module = &self.modules[idx];
                let scan = &mut scans[idx];
                scan.replay(module, &self.index, self.options, key, cached);
                if explicit {
                    specs.push(cached.specs.clone());
                }
            },
        );
        specs
    }

    /// # Panics
    /// The index must refer to a loaded source. Re-parsing an already
    /// released source would overwrite valid decisions with an empty scan.
    pub fn loader_hints(&mut self, idx: usize) -> ModuleLoaderHints {
        assert!(
            self.scans[idx].released.is_none(),
            "use the explicit specs returned by from_reader for released modules"
        );
        let module = &self.modules[idx];
        let arena = Allocator::default();
        let program = parse_js(&arena, &module.source);
        let hints = loader_hints(&module.source, program.as_ref());
        // Hints always use JS grammar. The patcher must prefer TS/TSX for
        // TypeScript consumers, even if the JS grammar accepted that file.
        if !has_typescript_extension(&module.relative_path) && !self.index.entries.is_empty() {
            Self::record(
                &mut self.scans[idx],
                module,
                program.as_ref(),
                &self.index,
                self.options,
            );
        }
        hints
    }

    fn record(
        scan: &mut ModuleScan,
        module: &ArchiveJsModule,
        program: Option<&oxc_ast::ast::Program<'_>>,
        index: &LiteralIndex<'_>,
        options: &JsPatchOptions<'_>,
    ) {
        scan.syntax = Some(ModuleSyntax::from_program(module, program));
        if let Some(program) = program.filter(|_| !module.read_only) {
            let mut patcher = AstPatcher::new(&module.source, index, options);
            patcher.visit_program(program);
            scan.decision = Some(patcher.finalize());
        }
    }

    /// The last callback argument is the original text when retained or edited.
    /// Unedited sources not needed by the adapter can be dropped as soon as
    /// their graph has been collected, before allocating the solver indices.
    pub fn visit_reloading<E>(
        self,
        packages: &BTreeMap<String, String>,
        limits: &ArchiveAnalysisLimits,
        reload: impl FnMut(usize) -> Result<String, E>,
        changed: impl FnOnce(usize) -> E,
        emit: impl FnMut(usize, JsLiteralPatchStats, Option<String>, Option<&str>) -> Result<(), E>,
    ) -> Result<bool, E>
    where
        F: Fn(&ArchiveJsModule) -> bool,
    {
        self.finish(
            packages,
            limits,
            reload,
            changed,
            |retain, module| retain(module),
            emit,
        )
    }

    fn finish<E>(
        mut self,
        package_jsons_raw: &BTreeMap<String, String>,
        limits: &ArchiveAnalysisLimits,
        mut reload: impl FnMut(usize) -> Result<String, E>,
        changed: impl FnOnce(usize) -> E,
        retain_original: impl Fn(&F, &ArchiveJsModule) -> bool,
        mut emit: impl FnMut(usize, JsLiteralPatchStats, Option<String>, Option<&str>) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.pre_scan(false);
        for idx in 0..self.modules.len() {
            let module = &self.modules[idx];
            if !self.index.entries.is_empty()
                && self.scans[idx].syntax.is_none()
                && !module.read_only
            {
                let arena = Allocator::default();
                let program = (!module.source.is_empty())
                    .then(|| parse_js_for_path(&arena, &module.relative_path, &module.source))
                    .flatten();
                Self::record(
                    &mut self.scans[idx],
                    module,
                    program.as_ref(),
                    &self.index,
                    self.options,
                );
            }
            let scan = &mut self.scans[idx];
            scan.discard_source = scan.can_discard()
                && (scan.released.is_some() || !retain_original(&self.retain, module));
        }

        drop(self.index);
        let mut modules = self.modules;
        let mut scans = self.scans;
        let mut protection = None;
        if scans.iter().any(|scan| !scan.can_discard()) {
            if scans.iter().any(|s| s.released.is_some()) {
                protection = super::graph_key(&modules, &scans, package_jsons_raw, limits)
                    .and_then(|key| cache::lookup_graph(key, &modules, &scans));
                // With a validated graph, only actual edits need the original.
                // Without it, restore every module before solving. Verify all
                // second reads against the first pass before emitting anything.
                for (idx, scan) in scans.iter_mut().enumerate() {
                    if let Some(graph) = &protection {
                        scan.protect(&graph.modules[idx]);
                    }
                    if scan.released.take().is_some() {
                        scan.discard_source = scan.can_discard();
                        if protection.is_none() || !scan.discard_source {
                            let module = &mut modules.to_mut()[idx];
                            module.source = reload(idx)?;
                            if Some(cache::module_key(module)) != scan.key {
                                return Err(changed(idx));
                            }
                        }
                    }
                }
            }
            if protection.is_none() {
                let graph = protected_spans(&mut modules, &scans, package_jsons_raw, limits);
                for (idx, scan) in scans.iter_mut().enumerate() {
                    scan.protect(&graph.modules[idx]);
                }
                protection = Some(graph);
            }
        }
        let conservative_export_protection = protection
            .as_ref()
            .is_some_and(|p| p.conservative_export_protection);
        drop(protection);
        for (idx, scan) in scans.into_iter().enumerate() {
            // All second reads must be verified before the first callback.
            // Release each owned body after its callback, including untouched
            // originals, without copying borrowed input or shortening its life.
            let source: Cow<'_, str> = match &mut modules {
                Cow::Owned(items) => Cow::Owned(std::mem::take(&mut items[idx].source)),
                Cow::Borrowed(items) => Cow::Borrowed(&items[idx].source),
            };
            let original = (!scan.discard_source).then_some(source.as_ref());
            let Some((stats, edits)) = scan.decision else {
                emit(idx, JsLiteralPatchStats::default(), None, original)?;
                continue;
            };
            if edits.is_empty() {
                emit(idx, stats, None, original)?;
                continue;
            }

            // A few dozen translations can exceed a fixed allowance and force
            // a second allocation for an entire multi-megabyte bundle.
            let mut output_size = source.len();
            let mut cursor = 0;
            for (start, end, replacement) in &edits {
                if *start >= cursor {
                    output_size = output_size - (end - start) + replacement.len();
                    cursor = *end;
                }
            }
            let mut out = String::with_capacity(output_size);
            let mut cursor = 0;
            for (start, end, replacement) in edits {
                if start < cursor {
                    continue;
                }
                out.push_str(&source[cursor..start]);
                out.push_str(&replacement);
                cursor = end;
            }
            out.push_str(&source[cursor..]);
            emit(idx, stats, Some(out), original)?;
        }
        Ok(conservative_export_protection)
    }
}

/// Analyze cross-file keys together, then emit each edited body once. Callers
/// can spool it immediately. None denotes an unchanged or read-only module.
pub fn visit_js_module_patches<E>(
    modules: &[ArchiveJsModule],
    package_jsons_raw: &BTreeMap<String, String>,
    dictionary: &BTreeMap<String, String>,
    options: &JsPatchOptions<'_>,
    limits: &ArchiveAnalysisLimits,
    mut emit: impl FnMut(usize, JsLiteralPatchStats, Option<String>) -> Result<(), E>,
) -> Result<bool, E> {
    JsModuleBatch::with_sources(Cow::Borrowed(modules), dictionary, options).visit(
        package_jsons_raw,
        limits,
        |_| false,
        |idx, stats, body, _| emit(idx, stats, body),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_scans_keep_order_across_tiny_files_and_oversized_bundles() {
        let dictionary = BTreeMap::from([("Show report".into(), "查看报告".into())]);
        let index = index_literals(&dictionary);
        let scanner = prepass::Scanner::new(&index, &[], true);
        let caller = std::thread::current().id();
        let seen = std::cell::Cell::new(0);
        for pass in 0..2 {
            seen.set(0);
            let input = (0..230).map(|i| {
                assert_eq!(std::thread::current().id(), caller);
                let mut source = format!("import './item-{i}.js'; const label = 'Show report';");
                if i == 98 {
                    source.push_str(&" ".repeat(cache::MIN_ARCHIVE + 1));
                }
                if i == 195 && pass == 1 {
                    source.push_str("import './changed.js';");
                }
                ArchiveJsModule {
                    relative_path: format!("stream-{i}.js"),
                    source,
                    read_only: i % 7 == 0,
                }
            });
            scan_stream(&scanner, input, |module, (key, local)| {
                assert_eq!(std::thread::current().id(), caller);
                let i = seen.get();
                assert_eq!(module.relative_path, format!("stream-{i}.js"));
                assert_eq!(key, cache::module_key(&module));
                assert!(local.specs.contains(&(format!("./item-{i}.js"), true)));
                assert_eq!(
                    local.specs.contains(&("./changed.js".to_string(), true)),
                    i == 195 && pass == 1
                );
                assert_eq!(local.events.is_empty(), module.read_only);
                seen.set(i + 1);
            });
            assert_eq!(seen.get(), 230);
        }
    }

    #[test]
    fn reloaded_sources_are_verified_as_a_batch_and_emitted_in_order() {
        let dictionary = BTreeMap::from([("Quit Claude".into(), "退出".into())]);
        let options = JsPatchOptions::default();
        let inputs = [
            "const first = { label: 'Quit Claude' };",
            "const second = { label: 'Quit Claude' };",
        ];
        for stale in [true, false] {
            let modules = inputs
                .iter()
                .enumerate()
                .map(|(i, text)| ArchiveJsModule {
                    relative_path: format!("reload-{i}.js"),
                    source: (*text).into(),
                    read_only: false,
                })
                .collect();
            let mut batch = JsModuleBatch::new(modules, &dictionary, &options);
            // Simulate a released batch without depending on global LRU state.
            for i in 0..inputs.len() {
                batch.loader_hints(i);
                let module = &mut batch.modules.to_mut()[i];
                batch.scans[i].key = Some(cache::module_key(module));
                batch.scans[i].released =
                    Some(super::super::codec::SourceBounds::new(&module.source));
                module.source = String::new();
            }
            let mut emitted = Vec::new();
            let result = batch.finish(
                &BTreeMap::new(),
                &ArchiveAnalysisLimits::default(),
                |i| {
                    Ok(if stale && i == 1 {
                        String::new()
                    } else {
                        inputs[i].into()
                    })
                },
                |i| i,
                |_, _| false,
                |i, stats, updated, original| {
                    assert_eq!(original, Some(inputs[i]));
                    assert_eq!(stats.replaced_count, 1);
                    assert!(updated.unwrap().contains("退出"));
                    emitted.push(i);
                    Ok(())
                },
            );
            if stale {
                assert_eq!(result, Err(1));
                assert!(emitted.is_empty());
            } else {
                result.unwrap();
                assert_eq!(emitted, [0, 1]);
            }
        }
    }

    #[test]
    fn partial_change_invalidates_global_flow_but_reuses_unchanged_scans() {
        use std::cell::Cell;
        let skip = Cell::new(false);
        let calls = Cell::new(0);
        let predicate = |_: &str, _: &str| {
            calls.set(calls.get() + 1);
            skip.get()
        };
        let options = JsPatchOptions {
            extra_skip_literal: Some(&predicate),
            ..Default::default()
        };
        let mut modules = [
            ArchiveJsModule {
                relative_path: "source.js".into(),
                source: format!("export const item = {{label: 'Quit Claude'}}; /*{}*/", " ".repeat(cache::MIN_ARCHIVE)),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "consumer.ts".into(),
                source: "import { item } from './source.js'; const id: string = item.label; void table[id];".into(),
                read_only: true,
            },
        ];
        let run = |modules: &[ArchiveJsModule], target: &str| {
            let dictionary = BTreeMap::from([("Quit Claude".to_string(), target.to_string())]);
            let mut batch = JsModuleBatch::new(modules.to_vec(), &dictionary, &options);
            assert_eq!(batch.prefetch_explicit_specs().len(), modules.len());
            let mut first = None;
            batch
                .visit(
                    &BTreeMap::new(),
                    &ArchiveAnalysisLimits::default(),
                    |_| false,
                    |i, stats, result, _| {
                        if i == 0 {
                            first = Some((stats, result));
                        }
                        Ok::<(), ()>(())
                    },
                )
                .unwrap();
            first.unwrap()
        };
        let protected = run(&modules, "退出");
        assert!(protected.1.is_none());
        assert_eq!(protected.0.skipped_trap_count, 1);
        let before = super::super::analysis_cache_stats();
        modules[1].source = "export const other: number = 1;".to_owned();
        let translated = run(&modules, "退出");
        assert!(translated.1.unwrap().contains("退出"));
        let after = super::super::analysis_cache_stats();
        assert!(after.module_hits > before.module_hits);
        assert!(after.graph_misses > before.graph_misses);
        assert!(run(&modules, "離開").1.unwrap().contains("離開"));
        assert!(super::super::analysis_cache_stats().graph_hits > after.graph_hits);
        let previous = calls.get();
        skip.set(true);
        assert!(run(&modules, "離開").1.is_none());
        assert!(calls.get() > previous);
        skip.set(false);
        modules.swap(0, 1);
        let before = super::super::analysis_cache_stats();
        run(&modules, "離開");
        assert!(super::super::analysis_cache_stats().graph_misses > before.graph_misses);
    }

    #[test]
    fn loader_prepass_matches_borrowed_modules_and_keeps_required_originals() {
        let dictionary = BTreeMap::from([
            ("Quit Claude".into(), "Exit Claude".into()),
            ("Exit Claude".into(), "退出".into()),
        ]);
        let options = JsPatchOptions::default();
        let limits = ArchiveAnalysisLimits::default();
        let packages = BTreeMap::new();
        let mut modules: Vec<_> = [
            (
                "a.js",
                "export const entry = { label: 'Quit Claude' };",
                false,
            ),
            ("menu.js", "const menu = { label: 'Exit Claude' };", false),
            ("untouched.js", "const version = 2;", false),
            ("keep.js", "const locales = ['en-US'];", false),
            ("invalid.js", "function bad(", true),
            (
                "reader.ts",
                "import { entry } from './a.js'; const key: string = entry.label; void table[key];",
                true,
            ),
        ]
        .into_iter()
        .map(|(path, source, read_only)| ArchiveJsModule {
            relative_path: path.into(),
            source: source.into(),
            read_only,
        })
        .collect();

        let mut expected = Vec::new();
        let conservative = visit_js_module_patches(
            &modules,
            &packages,
            &dictionary,
            &options,
            &limits,
            |i, stats, body| {
                expected.push((i, stats, body));
                Ok::<_, ()>(())
            },
        )
        .unwrap();
        assert!(expected[0].2.is_none());
        assert!(expected[1].2.as_ref().unwrap().contains("退出"));
        let reader = modules.pop().unwrap();
        let mut batch = JsModuleBatch::new(modules, &dictionary, &options);
        for i in 0..batch.modules().len() {
            batch.loader_hints(i);
        }
        let idx = batch.push(reader);
        batch.loader_hints(idx);
        let mut actual = Vec::new();
        let result = batch
            .visit(
                &packages,
                &limits,
                |m| m.relative_path == "keep.js",
                |i, stats, body, original| {
                    if i == 2 || i >= 4 {
                        assert!(original.is_none());
                    }
                    if i == 3 {
                        assert_eq!(original, Some("const locales = ['en-US'];"));
                    }
                    actual.push((i, stats, body));
                    Ok::<_, ()>(())
                },
            )
            .unwrap();
        assert_eq!(result, conservative);
        assert_eq!(actual, expected);
    }
}
