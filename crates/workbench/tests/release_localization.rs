//! Read-only smoke tests for release archives. Supply unmodified client resources.
// SPDX-License-Identifier: AGPL-3.0-only

use asar_core::spooled_replacements;
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use std::{collections::BTreeMap, path::PathBuf};

/// The baseline measures CN + TW. Test the additional HK request separately
/// to keep both the workload and memory comparison reproducible.
fn release_locales() -> impl Iterator<Item = PackLocale> {
    let region = std::env::var("CCA_MEASURE_REGION").ok();
    PackLocale::bundled()
        .iter()
        .copied()
        .filter(move |&locale| match region.as_deref() {
            Some("baseline") => locale != PackLocale::ZhHk,
            Some("zh-HK") => locale == PackLocale::ZhHk,
            _ => true,
        })
}

/// Compare every emitted byte without writing a modified client to disk.
fn record_plan(client: &str, locale: PackLocale, archive: &str, spec: &asar_core::AsarPatchSpec) {
    if std::env::var_os("CCA_MEASURE_PLANS").is_none() {
        return;
    }
    let mut files = BTreeMap::new();
    for (name, data) in &spec.replacements {
        files.insert(
            format!("replace/{name}"),
            tx_engine::sha256_hex(&data.read_bytes().unwrap()),
        );
    }
    for (name, data) in &spec.insertions {
        files.insert(
            format!("insert/{name}"),
            tx_engine::sha256_hex(&data.read_bytes().unwrap()),
        );
    }
    // Compare the archive each planner actually used with the input digest
    // from the launcher, without introducing an extra timed file read.
    println!(
        "SOURCE {client} {} {archive} {}",
        locale.as_str(),
        spec.source_archive_sha256.as_deref().unwrap()
    );
    println!(
        "PLAN {client} {} {archive} {}",
        locale.as_str(),
        serde_json::to_string(&files).unwrap()
    );
}

#[test]
#[ignore = "Set CCA_AG_ASAR to the original 2.40.0 standalone app.asar"]
fn antigravity_release() {
    run_case("antigravity", check_antigravity);
}

fn check_antigravity() {
    let file = PathBuf::from(std::env::var_os("CCA_AG_ASAR").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
        let pack = builtin_pack(TargetApp::Antigravity, locale).unwrap();
        let plan = adapter_antigravity::plan_antigravity_asar_file(
            &file,
            &pack,
            adapter_antigravity::BrandTitleMode::English,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        record_plan("antigravity", locale, "app", &plan.spec);
        assert_eq!(plan.preload_entry_path, "dist/preload.js");
        assert!(plan.spec.source_archive_sha256.is_some());
        assert!(plan
            .spec
            .replacements
            .contains_key(&plan.preload_entry_path));
        assert!(plan.spec.replacements.contains_key("dist/main.js"));
        assert!(plan.spec.replacements.contains_key("dist/menu.js"));
        println!(
            "AG {locale:?}: {} entries, {} files",
            plan.entry_count,
            plan.spec.replacements.len()
        );
    }
}

#[test]
#[ignore = "Set CCA_CODEX_ASAR to a reviewed 26.1209 or 26.1212 app.asar or primary_asar.bak"]
fn codex_release() {
    run_case("codex", check_codex);
}

fn check_codex() {
    let file = PathBuf::from(std::env::var_os("CCA_CODEX_ASAR").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
        let pack = builtin_pack(TargetApp::Codex, locale).unwrap();
        let plan =
            adapter_codex::plan_codex_asar_file(&file, &pack, &spooled_replacements(dir.path()))
                .unwrap();
        println!(
            "Codex {locale:?}: {:?}, {:?}, {} files",
            plan.i18n_gate,
            plan.menu_stats,
            plan.patched_entries.len()
        );
        record_plan("codex", locale, "app", &plan.spec);
        assert_eq!(
            plan.spec.source_archive_sha256,
            Some(asar_core::file_sha256_hex(&file).unwrap())
        );
        assert!(plan.menu_stats.replaced_count >= 53);
        let name = format!("native-menu-locales/{}.json", locale.as_str());
        let catalog: BTreeMap<String, String> =
            serde_json::from_slice(&plan.spec.replacements[&name].read_bytes().unwrap()).unwrap();
        assert_eq!(catalog.len(), 328);
        // The context tooltip and goal thumbnail belong to the webview, not native menus.
        let preload = plan.spec.replacements[".vite/build/preload.js"]
            .read_bytes()
            .unwrap();
        let preload = std::str::from_utf8(&preload).unwrap();
        assert_eq!(preload.matches("function localizeCodexUsage(").count(), 1);
        let current = plan
            .spec
            .replacements
            .contains_key(".vite/build/early-bootstrap-916-bfeb7a0114e5adf2.js");
        assert_eq!(preload.contains("function localizeCodexRenderer("), current);
        if current {
            let chunk = match plan.spec.source_archive_sha256.as_deref() {
                Some("3c17629d3a291dd014859ca59dab112688c67ef479586476f063a098e9084d1e") => {
                    "785732.d12e4064ba.js"
                }
                _ => "785732.dc176e03e0.js",
            };
            assert!(preload.contains(chunk));
            assert_eq!(
                plan.i18n_gate.status,
                adapter_codex::I18nGateStatus::Patched
            );
            for entry in pack
                .entries
                .iter()
                .filter(|e| e.key.starts_with("ui.renderer."))
            {
                assert!(preload.contains(&entry.target), "{}", entry.key);
            }
        }
        for entry in pack
            .entries
            .iter()
            .filter(|e| e.key.starts_with("ui.usage."))
        {
            assert!(preload.contains(&entry.target), "{}", entry.key);
        }
        let module = |prefix: &str| {
            let mut files = plan
                .spec
                .replacements
                .keys()
                .filter(|path| path.starts_with(prefix));
            let path = files.next().unwrap();
            assert!(files.next().is_none());
            &plan.spec.replacements[path]
        };
        let menu = module(".vite/build/early-bootstrap-916-")
            .read_bytes()
            .unwrap();
        let menu = std::str::from_utf8(&menu).unwrap();
        assert!(menu.contains(if locale.is_traditional() {
            "複製(&C)"
        } else {
            "复制(&C)"
        }));
        assert!(menu.contains("enabled:l(\"Copy\")"));
        let dictation = if locale.is_traditional() {
            "聽寫"
        } else {
            "听写"
        };
        assert!(menu.contains(&format!("title:\"{dictation}\"")));
        assert!(menu.contains("appearance:\"globalDictation\""));
        let worker = module(".vite/build/worker-862-").read_bytes().unwrap();
        let worker = std::str::from_utf8(&worker).unwrap();
        let terminal = if locale.is_traditional() {
            "終端機"
        } else {
            "终端"
        };
        assert!(worker.contains(&format!("label:\"{terminal}\",icon:\"apps/microsoft-")));
        assert_eq!(
            catalog["codex.command.newTab"],
            catalog["codex.commandMenuTitle.newTab"]
        );
        assert!(catalog["codex.command.showMiniOverlay"].contains("迷你"));
        assert!(!catalog.contains_key("codex.commandMenuTitle.quickChat"));
        assert!(!catalog.contains_key("codex.commandMenuTitle.closeTabOrWindow"));
        assert!(
            catalog["desktop.remoteHostedPIP.sendToPetControlTooltip"].contains(
                if locale.is_traditional() {
                    "寵物"
                } else {
                    "宠物"
                }
            )
        );
        for (k, v) in &pack.json_catalog {
            assert_eq!(catalog.get(k), Some(v), "{k}");
        }
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_BACKUP to the reviewed 19.9903.1 active backup files directory"]
fn claude_relocalization() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_BACKUP").unwrap());
    let primary = root.join("primary_asar.bak");
    let secondary = root.join("secondary_asar.bak");
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
        let pack = builtin_pack(TargetApp::Claude, locale).unwrap();
        let plan = adapter_claude::plan_claude_asar_files(
            &primary,
            Some(&secondary),
            &pack,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        for (spec, path) in [
            (&plan.primary_spec, &primary),
            (plan.secondary_spec.as_ref().unwrap(), &secondary),
        ] {
            assert_eq!(
                spec.source_archive_sha256,
                Some(asar_core::file_sha256_hex(path).unwrap())
            );
        }
        check_subscription_preload(&plan.primary_spec, locale);
        let secondary = plan.secondary_spec.as_ref().unwrap();
        let mut token_modules = 0;
        for (file, data) in &secondary.replacements {
            if !file.starts_with("assets/v1/") || !file.ends_with(".js") {
                continue;
            }
            let bytes = data.read_bytes().unwrap();
            let js = std::str::from_utf8(&bytes).unwrap();
            if js.contains("function ccaClaudeTokenCount(") {
                assert_eq!(js.matches("function ccaClaudeTokenCount(").count(), 1);
                assert!(js.matches("ccaClaudeTokenCount(").count() > 1, "{file}");
                token_modules += 1;
            }
        }
        assert_eq!(token_modules, 18, "Claude 19.9903.1 token formatters");
        let file = ".vite/build/index.chunk-K_OoaTDe.js";
        let js = plan.primary_spec.replacements[file].read_bytes().unwrap();
        let js = std::str::from_utf8(&js).unwrap();
        check_gated_messages(js, &pack.json_catalog);
        assert!(js.contains("\"secret:1excnuh\":\"Save exactly this text as the whole file.\""));
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_DIR to 19.9903.1 resources containing both original archives"]
fn claude_release() {
    run_case("claude", check_claude);
}

fn check_subscription_preload(spec: &asar_core::AsarPatchSpec, locale: PackLocale) {
    let bytes = spec.replacements[".vite/build/mainView.js"]
        .read_bytes()
        .unwrap();
    let js = std::str::from_utf8(&bytes).unwrap();
    for marker in [
        "CCA_CLAUDE_SUBSCRIPTION_BEGIN",
        "CCA_CLAUDE_SUBSCRIPTION_END",
    ] {
        assert_eq!(js.matches(marker).count(), 1);
    }
    assert!(js.contains("function alignClaudeSubscription("));
    let serialized = js
        .split_once("/* CCA_CLAUDE_SUBSCRIPTION_END */")
        .unwrap()
        .0
        .rsplit_once(&format!(")(\"{}\", ", locale.as_str()))
        .unwrap()
        .1;
    let data: String = serde_json::from_str(serialized.split_once(",\n").unwrap().0).unwrap();
    let labels: BTreeMap<String, String> = serde_json::from_str(&data).unwrap();
    assert!(labels["ApZ+pPbl3l"].contains("{access, select,"));
    assert!(labels["T/mYgn/tX0"].contains("</a>"));
    assert!(labels["4Ra8/3GqME"].contains("{privacyCenter}"));
    assert!(labels["zI4J/bY/sY"].contains("</learnMoreLink>"));
    assert!(js.contains(&format!(")(\"{}\", ", locale.as_str())));
    assert!(js.contains(if locale.is_traditional() {
        "極致"
    } else {
        "极致"
    }));
}

fn check_gated_messages(js: &str, catalog: &BTreeMap<String, String>) {
    let messages: Vec<(usize, String, String)> = serde_json::from_str(include_str!(
        "../../adapters/claude/src/reviewed/gated.json"
    ))
    .unwrap();
    for (_, key, _) in messages {
        let text = serde_json::to_string(&catalog[&key]).unwrap();
        assert!(js.contains(&format!("\"{key}\":{text}")), "{key}");
    }
}

fn check_claude() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_DIR").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
        let pack = builtin_pack(TargetApp::Claude, locale).unwrap();
        let plan = adapter_claude::plan_claude_asar_files(
            &root.join("app.asar"),
            Some(&root.join("ion-dist.asar")),
            &pack,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        println!(
            "Claude {locale:?}: {:?}, {}+{} files",
            plan.total_stats,
            plan.patched_primary_entries.len(),
            plan.patched_secondary_entries.len()
        );
        let spec = plan.secondary_spec.unwrap();
        for (archive, sites) in [
            (
                &plan.primary_spec,
                include_str!("../../adapters/claude/src/reviewed/app.json"),
            ),
            (
                &spec,
                include_str!("../../adapters/claude/src/reviewed/ion.json"),
            ),
        ] {
            let reviewed: BTreeMap<String, Vec<(usize, String)>> =
                serde_json::from_str(sites).unwrap();
            for (file, labels) in reviewed {
                let js = archive.replacements[&file].read_bytes().unwrap();
                let js = std::str::from_utf8(&js).unwrap();
                for (_, source) in labels {
                    let entry = pack.entries.iter().find(|e| e.source == source).unwrap();
                    assert!(
                        js.contains(&serde_json::to_string(&entry.target).unwrap()),
                        "{file}: {source}"
                    );
                }
            }
        }
        check_subscription_preload(&plan.primary_spec, locale);
        let gated = plan.primary_spec.replacements[".vite/build/index.chunk-K_OoaTDe.js"]
            .read_bytes()
            .unwrap();
        let gated = std::str::from_utf8(&gated).unwrap();
        check_gated_messages(gated, &pack.json_catalog);
        let shell_path = if locale.is_traditional() {
            "resources/i18n/zh-Hant.json"
        } else {
            "resources/i18n/zh-Hans.json"
        };
        for path in ["resources/i18n/en-US.json", shell_path] {
            let shell = plan.primary_spec.replacements[path].read_bytes().unwrap();
            let body = std::str::from_utf8(&shell).unwrap();
            for duplicate in ["資料資料夾", "连接连接器", "連接連接器", "電子電子郵件"]
            {
                assert!(!body.contains(duplicate), "{path}: {duplicate}");
            }
            if locale == PackLocale::ZhHk {
                assert!(body.contains("網絡"));
                assert!(body.contains("數據資料夾"));
                assert!(!body.contains("網路"));
            }
        }
        record_plan("claude", locale, "app", &plan.primary_spec);
        record_plan("claude", locale, "ion-dist", &spec);
        let tag = if locale.is_traditional() {
            "zh-Hant"
        } else {
            "zh-Hans"
        };
        let mut gaps = Vec::new();
        for (base, count) in [("i18n", 53085), ("i18n/dynamic", 52)] {
            let path = format!("{base}/{tag}.json");
            let body = spec
                .insertions
                .get(&path)
                .or_else(|| spec.replacements.get(&path))
                .unwrap()
                .read_bytes()
                .unwrap();
            let map: BTreeMap<String, String> = serde_json::from_slice(&body).unwrap();
            assert_eq!(map.len(), count);
            if base == "i18n" {
                assert_eq!(map["9SUDUxrxDf"], "Code");
                assert_eq!(map["BPoWPAUC+Q"], "Code");
                for id in [
                    "6EdxEG0tzI",
                    "8Z5Kge95xg",
                    "E/KD3+FGCG",
                    "LBE/W6OxOW",
                    "SACMjw+UYS",
                    "VTg+qYan+F",
                    "Y6VCqhATaw",
                    "cnepiIXCF5",
                    "gwOvH57M47",
                    "lelEUn+dXw",
                    "u5uiOxT/g9",
                    "wbd7PtnBAu",
                    "gP3cCy28nB",
                    "56hPEQgkbm",
                    "KvUgAu+GGB",
                    "wUV2EbNd4F",
                ] {
                    assert_eq!(map[id], pack.json_catalog[id], "{id}");
                }
                assert_eq!(map["BootstrapHdrKeyPh"], "Authorization");
                assert_eq!(map["McpBuiltinM365CaePh"], "enabled");
                assert_eq!(map["xtiAZTB83A"], "Linear");
                assert_eq!(map["8VYHC7fnjL"], "Control");
                assert_eq!(map["NZ9+vvlgrj"], "控制");
                assert_eq!(map["h6ir7jilEZ"], "原子");
                assert_eq!(
                    map["xX14rECk4J"],
                    if locale.is_traditional() {
                        "程式碼"
                    } else {
                        "代码"
                    }
                );
                assert_eq!(
                    map["1HhWlBNklk"],
                    match locale {
                        PackLocale::ZhCn => "电子表格",
                        PackLocale::ZhTw => "試算表",
                        PackLocale::ZhHk => "電子表格",
                    }
                );
            }
            for (k, s) in &map {
                if pack.json_catalog.get(k).is_some_and(|t| t != s) {
                    gaps.push(k.clone());
                }
            }
        }
        println!(
            "Skipped keyed values {} {:?}",
            gaps.len(),
            gaps.iter().take(40).collect::<Vec<_>>()
        );
        assert!(gaps.is_empty());
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_DIR to 19.9903.1 resources containing both original archives"]
fn catalog_arguments_match_original_resources() {
    run_case("all", check_catalog_arguments);
}

fn check_catalog_arguments() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_DIR").unwrap());
    for locale in release_locales() {
        let pack = builtin_pack(TargetApp::Claude, locale).unwrap();
        for (file, path) in [
            ("app.asar", "resources/i18n/en-US.json"),
            ("ion-dist.asar", "i18n/en-US.json"),
            ("ion-dist.asar", "i18n/dynamic/en-US.json"),
        ] {
            let archive = asar_core::open_header(&root.join(file)).unwrap();
            let catalog: BTreeMap<String, String> =
                serde_json::from_slice(&archive.read_entry_bytes(path).unwrap()).unwrap();
            let mut skipped = Vec::new();
            let mut translated = 0;
            for (id, s) in &catalog {
                if let Some(t) = pack.json_catalog.get(id) {
                    if !i18n_pack::message_compatible(s, t) {
                        skipped.push(id);
                    }
                    translated += 1;
                }
            }
            println!(
                "{locale:?} {path}: {translated}/{} mapped, {} incompatible",
                catalog.len(),
                skipped.len()
            );
            assert!(
                skipped.is_empty(),
                "{:?}",
                skipped.iter().take(30).collect::<Vec<_>>()
            );
        }
    }
}

// Preserve the four original ignored tests. The measurement script selects
// exactly one entry point in a fresh process. Only the combined case includes
// the extra catalog validation, just like the ordinary four-test invocation.
fn run_case(client: &str, check: fn()) {
    if let Ok(selected) = std::env::var("CCA_MEASURE_PAIR") {
        assert_eq!(selected, client, "select one benchmark using --exact");
        #[cfg(any(windows, target_os = "macos"))]
        measurement::passes(client, check);
        #[cfg(not(any(windows, target_os = "macos")))]
        panic!("process sampling requires Windows or macOS");
    } else {
        check();
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod measurement {
    use super::*;
    use i18n_pack::js_patch::analysis_cache_stats;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc::{self, RecvTimeoutError},
        },
        thread,
        time::{Duration, Instant},
    };
    #[cfg(windows)]
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };

    fn check_all() {
        // Match libtest's name order and two workers. Finish the entire first
        // pass before starting the next, never mixing warm and cold samples.
        let jobs: [fn(); 4] = [
            check_antigravity,
            check_catalog_arguments,
            check_claude,
            check_codex,
        ];
        let next = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        job();
                    }
                });
            }
        });
    }

    #[cfg(target_os = "macos")]
    fn working_set() -> usize {
        // Sample the current RSS. ru_maxrss would carry the cold peak into
        // the warm pass. proc_pidinfo returns the number of bytes written.
        let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
        let len = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        // SAFETY: the buffer has the exact size requested for our own PID.
        let bytes = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTASKINFO,
                0,
                info.as_mut_ptr().cast(),
                len,
            )
        };
        assert_eq!(bytes, len, "{}", std::io::Error::last_os_error());
        // SAFETY: a full proc_taskinfo was returned.
        unsafe { info.assume_init().pti_resident_size as usize }
    }

    #[cfg(target_os = "macos")]
    fn cpu_ticks() -> u64 {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: getrusage initializes the complete buffer on success.
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        // SAFETY: success checked above. Match Windows' 100 ns output units.
        let usage = unsafe { usage.assume_init() };
        let ticks = |v: libc::timeval| (v.tv_sec as u64 * 1_000_000 + v.tv_usec as u64) * 10;
        ticks(usage.ru_utime) + ticks(usage.ru_stime)
    }

    #[test]
    fn process_sampler_reports_resident_memory_and_monotonic_cpu() {
        let before = cpu_ticks();
        assert!(working_set() > 0);
        assert!(cpu_ticks() >= before);
    }

    #[cfg(windows)]
    fn working_set() -> usize {
        let len = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: len,
            ..Default::default()
        };
        // SAFETY: current-process pseudo-handle and a writable buffer of len bytes.
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, len) };
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        // PeakWorkingSetSize would carry the cold high-water mark into the warm run.
        counters.WorkingSetSize
    }

    #[cfg(windows)]
    fn cpu_ticks() -> u64 {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the four distinct FILETIMEs outlive the current-process query.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut start,
                &mut end,
                &mut kernel,
                &mut user,
            )
        };
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        ticks(kernel) + ticks(user)
    }

    pub(super) fn passes(client: &str, check: fn()) {
        let check = if client == "all" { check_all } else { check };
        let mut cache = std::env::var_os("CCA_MEASURE_CACHE_DIR").map(PathBuf::from);
        let phases: &[&str] = if std::env::var_os("CCA_MEASURE_RESTART").is_some() {
            assert!(cache.is_some(), "restart requires the first pass's cache");
            &["restart"]
        } else {
            &["cold", "warm"]
        };
        for &phase in phases {
            let before = analysis_cache_stats();
            let (elapsed, cpu, peak) = thread::scope(|scope| {
                let (done, stop) = mpsc::channel::<()>();
                let sampler = scope.spawn(move || {
                    let mut peak = working_set();
                    while let Err(RecvTimeoutError::Timeout) =
                        stop.recv_timeout(Duration::from_millis(20))
                    {
                        peak = peak.max(working_set());
                    }
                    peak.max(working_set())
                });
                let cpu = cpu_ticks();
                let start = Instant::now();
                // Include cache initialization and maintenance once per process.
                if let Some(root) = cache.take() {
                    assert!(
                        workbench::configure_analysis_cache(&root),
                        "cache setup failed"
                    );
                }
                check();
                let elapsed = start.elapsed();
                let cpu = cpu_ticks() - cpu;
                drop(done);
                (elapsed, cpu, sampler.join().unwrap())
            });
            let after = analysis_cache_stats();
            let graph_hits = after.graph_hits - before.graph_hits;
            let graph_disk_hits = after.graph_disk_hits - before.graph_disk_hits;
            let graph_misses = after.graph_misses - before.graph_misses;
            let module_hits = after.module_hits - before.module_hits;
            let module_disk_hits = after.module_disk_hits - before.module_disk_hits;
            let module_misses = after.module_misses - before.module_misses;
            let row = serde_json::json!({
                "client": client,
                "pid": std::process::id(),
                "elapsedMs": elapsed.as_millis(),
                "cpuMs": cpu / 10_000,
                "peakBytes": peak,
                "cache": {
                    "graph_hits": graph_hits, "graph_disk_hits": graph_disk_hits,
                    "graph_misses": graph_misses,
                    "module_hits": module_hits, "module_disk_hits": module_disk_hits,
                    "module_misses": module_misses
                }
            });
            println!("\nMEASURE {phase} {row}");
            if phase == "cold" {
                assert_eq!((graph_disk_hits, module_disk_hits), (0, 0), "{row}");
            }
            if matches!(client, "claude" | "all") && release_locales().eq([PackLocale::ZhCn]) {
                match phase {
                    "cold" => assert!(
                        graph_misses > 0 && module_misses > 0,
                        "expected fresh Claude analysis: {row}"
                    ),
                    "warm" => assert!(
                        graph_hits > 0 && graph_misses == 0 && module_hits > 0,
                        "expected graph and module reuse in memory: {row}"
                    ),
                    "restart" => assert!(
                        graph_disk_hits > 0 && graph_misses == 0 && module_disk_hits > 0,
                        "expected graph and module reuse from disk: {row}"
                    ),
                    _ => unreachable!(),
                }
            }
        }
    }
}
