//! Exercise the production store across manager lifetimes, with no resets of
//! process-global caches or counters and no access to the user's cache.
use i18n_pack::js_patch::{
    analysis_cache_stats, ArchiveAnalysisLimits, ArchiveJsModule, JsModuleBatch, JsPatchOptions,
};
use std::{cell::Cell, collections::BTreeMap, env, path::Path, process::Command};

#[derive(PartialEq)]
enum Case {
    Normal,
    SkipLabel,
    StructuralLabel,
    LabelAsKey,
}

/// Return (memory hits, disk hits, computations) for modules and for the graph.
fn patch(case: Case, title: &str) -> ([u64; 3], [u64; 3]) {
    i18n_pack::js_patch::with_analysis_cache_writes(|| analyze(case, title))
}

fn analyze(case: Case, title: &str) -> ([u64; 3], [u64; 3]) {
    let consumer = if case == Case::LabelAsKey {
        "import { item } from './source.js'; const id = item.label; void table[id];"
    } else {
        "import './source.js';"
    };
    // Exceed the 1 MiB analysis threshold without adding graph work.
    let source = "export const item = {label: 'Quit Claude'}; const menu = {title: 'Show report'};";
    let modules = vec![
        ArchiveJsModule {
            relative_path: "source.js".into(),
            source: format!("{source} /*{}*/", " ".repeat(1024 * 1024)),
            read_only: false,
        },
        ArchiveJsModule {
            relative_path: "consumer.js".into(),
            source: consumer.into(),
            read_only: true,
        },
    ];
    // Both targets already have slots before 'Show report' is indexed.
    // Changing its translation leaves the ordered literal roles unchanged.
    let dictionary = BTreeMap::from([
        ("Display report".into(), "显示报告".into()),
        ("Open report".into(), "查看报告".into()),
        ("Quit Claude".into(), "退出".into()),
        ("Show report".into(), title.into()),
    ]);
    let saw_label = Cell::new(false);
    let predicate = |literal: &str, context: &str| {
        if literal != "Quit Claude" {
            return false;
        }
        assert!(context.ends_with("label: "));
        saw_label.set(true);
        case == Case::SkipLabel
    };
    let options = JsPatchOptions {
        extra_structural_props: if case == Case::StructuralLabel {
            &["label"]
        } else {
            &[]
        },
        extra_skip_literal: Some(&predicate),
    };
    let before = analysis_cache_stats();
    let mut batch = JsModuleBatch::new(modules, &dictionary, &options);
    let specs = batch.prefetch_explicit_specs();
    assert_eq!(specs[1], [("./source.js".to_owned(), true)]);
    let mut visited = 0;
    batch
        .visit(
            &BTreeMap::new(),
            &ArchiveAnalysisLimits::default(),
            |_| false,
            |index, stats, result, _| {
                visited += 1;
                if index == 0 {
                    let translate = case == Case::Normal;
                    let label = if translate { "退出" } else { "Quit Claude" };
                    let expected = source
                        .replace("Quit Claude", label)
                        .replace("Show report", title);
                    let result = result.unwrap();
                    assert_eq!(result.split_once(" /*").unwrap().0, expected);
                    assert_eq!(stats.replaced_count, if translate { 2 } else { 1 });
                    assert_eq!(stats.skipped_trap_count, usize::from(!translate));
                } else {
                    assert!(result.is_none());
                }
                Ok::<(), ()>(())
            },
        )
        .unwrap();
    assert_eq!(visited, 2);
    assert_eq!(saw_label.get(), case != Case::StructuralLabel);
    let after = analysis_cache_stats();
    (
        [
            after.module_hits - before.module_hits,
            after.module_disk_hits - before.module_disk_hits,
            after.module_misses - before.module_misses,
        ],
        [
            after.graph_hits - before.graph_hits,
            after.graph_disk_hits - before.graph_disk_hits,
            after.graph_misses - before.graph_misses,
        ],
    )
}

#[test]
fn preview_populates_only_memory_until_a_patch_explicitly_saves_it() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("js-analysis-cache");
    assert!(workbench::configure_analysis_cache(&dir));
    assert_eq!(analyze(Case::Normal, "显示报告"), ([0, 0, 2], [0, 0, 1]));
    assert!(!dir.exists());
    assert_eq!(patch(Case::Normal, "显示报告"), ([2, 0, 0], [1, 0, 0]));
    let snapshots = || asar_core::fixture::snapshot_dir_sha256(&dir, false).unwrap();
    let before = snapshots();
    assert_eq!(
        before.keys().filter(|name| name.ends_with(".bin")).count(),
        2
    );
    assert_eq!(
        analyze(Case::LabelAsKey, "显示报告"),
        ([1, 0, 1], [0, 0, 1])
    );
    assert_eq!(snapshots(), before);
}

#[test]
fn analysis_cache_across_processes() {
    const ROOT: &str = "CCA_TEST_ANALYSIS_CACHE_ROOT";
    const PHASE: &str = "CCA_TEST_ANALYSIS_CACHE_PHASE";
    if let Ok(phase) = env::var(PHASE) {
        assert!(workbench::configure_analysis_cache(Path::new(
            &env::var_os(ROOT).unwrap()
        )));
        match phase.as_str() {
            "cold" => {
                assert_eq!(patch(Case::Normal, "显示报告"), ([0, 0, 2], [0, 0, 1]));
                assert_eq!(patch(Case::Normal, "显示报告"), ([2, 0, 0], [1, 0, 0]));
            }
            "restart" => {
                assert_eq!(patch(Case::SkipLabel, "查看报告"), ([0, 2, 0], [0, 1, 0]));
                assert_eq!(patch(Case::Normal, "查看报告"), ([2, 0, 0], [1, 0, 0]));
            }
            "policy" => {
                assert_eq!(
                    patch(Case::StructuralLabel, "显示报告"),
                    ([0, 0, 2], [0, 1, 0])
                );
            }
            "consumer" => {
                assert_eq!(patch(Case::LabelAsKey, "显示报告"), ([0, 1, 1], [0, 0, 1]));
            }
            "protected" => {
                assert_eq!(patch(Case::LabelAsKey, "显示报告"), ([0, 2, 0], [0, 1, 0]));
            }
            "corrupt" => {
                assert_eq!(patch(Case::LabelAsKey, "显示报告"), ([0, 0, 2], [0, 0, 1]));
            }
            _ => panic!("unexpected cache test phase {phase}"),
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("analysis");
    for phase in [
        "cold",
        "restart",
        "policy",
        "consumer",
        "protected",
        "corrupt",
        "protected",
    ] {
        if phase == "corrupt" {
            for file in std::fs::read_dir(&cache).unwrap() {
                let path = file.unwrap().path();
                if path.extension().is_some_and(|ext| ext == "bin") {
                    std::fs::write(path, b"truncated").unwrap();
                }
            }
        }
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "analysis_cache_across_processes",
                "--test-threads=1",
            ])
            .env(ROOT, &cache)
            .env(PHASE, phase)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{phase}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn streamed_patch(protect_label: bool, tamper: Option<usize>) -> ([u64; 3], [u64; 3]) {
    i18n_pack::js_patch::with_analysis_cache_writes(|| streamed_analyze(protect_label, tamper))
}

fn streamed_analyze(protect_label: bool, tamper: Option<usize>) -> ([u64; 3], [u64; 3]) {
    let consumer = if protect_label {
        "import { item } from './source.js'; const id = item.label; void table[id];"
    } else {
        "import './source.js';"
    };
    // Reach the scan threshold before the reader encounters the dependency.
    let first = format!(
        "/*菜单*/ export const item = {{label: 'Quit Claude'}}; /*{}*/",
        " ".repeat(1024 * 1024)
    );
    let files = [
        ("source.js", first.as_str(), false),
        ("consumer.js", consumer, true),
        ("menu.js", "const menu = {title: 'Show report'};", false),
        ("keep.js", "const value = 42;", false),
    ];
    let input = files
        .iter()
        .map(|&(path, source, read_only)| ArchiveJsModule {
            relative_path: path.into(),
            source: source.into(),
            read_only,
        });
    let dictionary = BTreeMap::from([
        ("Quit Claude".into(), "退出".into()),
        ("Show report".into(), "查看报告".into()),
    ]);
    let options = JsPatchOptions::default();
    let before = analysis_cache_stats();
    let (mut batch, mut specs) =
        JsModuleBatch::from_reader(input, &dictionary, &options, true, |m| {
            m.relative_path == "keep.js"
        });
    if specs.is_empty() {
        specs = batch.prefetch_explicit_specs();
    }
    assert_eq!(specs[1], [("./source.js".to_owned(), true)]);
    let mut reads = Vec::new();
    let mut emitted = Vec::new();
    let result = batch.visit_reloading(
        &BTreeMap::new(),
        &ArchiveAnalysisLimits::default(),
        |idx| {
            reads.push(idx);
            let mut source = files[idx].1.to_owned();
            if tamper == Some(idx) {
                // A same-size edit must fail even if the earlier module is ready.
                source.replace_range(0..1, " ");
            }
            Ok(source)
        },
        |idx| idx,
        |idx, stats, updated, original| {
            if updated.is_some() || idx == 3 {
                assert_eq!(original, Some(files[idx].1));
            }
            emitted.push((idx, stats, updated));
            Ok(())
        },
    );
    let after = analysis_cache_stats();
    let graphs = [
        after.graph_hits - before.graph_hits,
        after.graph_disk_hits - before.graph_disk_hits,
        after.graph_misses - before.graph_misses,
    ];
    if let Some(idx) = tamper {
        assert_eq!(result, Err(idx));
        assert!(
            emitted.is_empty(),
            "no partial batch can escape a failed reload"
        );
    } else {
        result.unwrap();
        assert_eq!(emitted.len(), files.len());
        for (index, (idx, stats, updated)) in emitted.into_iter().enumerate() {
            assert_eq!(idx, index);
            let expected = match idx {
                0 if !protect_label => Some(first.replace("Quit Claude", "退出")),
                2 => Some(files[idx].1.replace("Show report", "查看报告")),
                _ => None,
            };
            assert_eq!(stats.replaced_count, usize::from(expected.is_some()));
            assert_eq!(stats.already_localized_count, 0);
            assert_eq!(
                stats.skipped_trap_count,
                usize::from(idx == 0 && protect_label)
            );
            assert_eq!(updated, expected);
        }
        if graphs[0] + graphs[1] > 0 {
            reads.sort_unstable();
            assert_eq!(reads, if protect_label { vec![2] } else { vec![0, 2] });
        }
    }
    (
        [
            after.module_hits - before.module_hits,
            after.module_disk_hits - before.module_disk_hits,
            after.module_misses - before.module_misses,
        ],
        graphs,
    )
}

#[test]
fn streaming_analysis_cache_across_processes() {
    const ROOT: &str = "CCA_TEST_STREAMING_CACHE_ROOT";
    const PHASE: &str = "CCA_TEST_STREAMING_CACHE_PHASE";
    if let Ok(phase) = env::var(PHASE) {
        assert!(workbench::configure_analysis_cache(Path::new(
            &env::var_os(ROOT).unwrap()
        )));
        match phase.as_str() {
            "cold" => {
                assert_eq!(streamed_patch(false, None), ([0, 0, 4], [0, 0, 1]));
                assert_eq!(streamed_patch(false, None), ([4, 0, 0], [1, 0, 0]));
            }
            "restart" => {
                assert_eq!(streamed_patch(false, None), ([0, 4, 0], [0, 1, 0]));
                streamed_patch(false, Some(2));
                assert_eq!(streamed_patch(false, None), ([4, 0, 0], [1, 0, 0]));
            }
            "dependency" => {
                // Change only the read-only consumer. The first module now
                // supplies a structural key and must remain in English.
                assert_eq!(streamed_patch(true, None), ([0, 3, 1], [0, 0, 1]));
            }
            "protected" => {
                assert_eq!(streamed_patch(true, None), ([0, 4, 0], [0, 1, 0]));
                assert_eq!(streamed_patch(true, None), ([4, 0, 0], [1, 0, 0]));
            }
            _ => panic!("unexpected streaming test phase {phase}"),
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    for phase in ["cold", "restart", "dependency", "protected"] {
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "streaming_analysis_cache_across_processes",
                "--test-threads=1",
            ])
            .env(ROOT, root.path().join("analysis"))
            .env(PHASE, phase)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{phase}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
