// SPDX-License-Identifier: AGPL-3.0-only
use asar_core::{fixture::AsarFixtureBuilder, memory_replacement, open_header, AsarOverlay};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use std::{fs, path::PathBuf};

struct Sample(PathBuf);
impl Drop for Sample {
    fn drop(&mut self) {
        for file in ["app.asar", "webview.asar"] {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

impl Sample {
    fn reserve(tick: u128) -> Self {
        // Concurrent tests can observe the same clock tick. Only own a directory
        // after creating it exclusively, never reuse or remove another sample.
        let base = std::env::temp_dir().join(format!("cca-codex-{}-{tick}", std::process::id()));
        for slot in 0..256 {
            let root = base.with_extension(slot.to_string());
            match fs::create_dir(&root) {
                Ok(()) => return Self(root),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create Codex sample directory: {e}"),
            }
        }
        panic!("no available Codex sample directory for this clock tick");
    }
}

#[test]
fn samples_created_at_the_same_tick_are_isolated() {
    let first = Sample::reserve(0);
    let marker = first.0.join("app.asar");
    fs::write(&marker, b"first").unwrap();
    let second = Sample::reserve(0);
    assert_ne!(first.0, second.0);
    fs::write(second.0.join("app.asar"), b"second").unwrap();
    drop(second);
    assert_eq!(fs::read(marker).unwrap(), b"first");
}

fn sample(
    version: &str,
    extension: &str,
    missing: bool,
    duplicate: bool,
    shadowed: bool,
) -> Sample {
    let sample = Sample::reserve(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    );
    let root = &sample.0;
    let mut app = AsarFixtureBuilder::new();
    let bridge = if extension == "mjs" {
        r#"import {contextBridge as host} from "electron";host.exposeInMainWorld("electronBridge",{});host.exposeInMainWorld("codexWindowType",{});"#
    } else {
        r#"api.contextBridge.exposeInMainWorld("electronBridge",{});api.contextBridge.exposeInMainWorld("codexWindowType",{});"#
    };
    app.with_package_version("openai-codex-electron", version)
        .add_text(format!(".vite/build/preload.{extension}"), bridge)
        .add_text(
            ".vite/build/early-bootstrap.js",
            "this.appServerConnectionRegistry.addConnection('local',R);",
        )
        .add_text(
            ".vite/build/early-bootstrap-rebuilt.js",
            r#"const a=[{label:"Bundled plugin marketplace"},{label:"Bundled skill"}];"#,
        );
    for locale in ["zh-CN", "zh-TW", "zh-HK"] {
        app.add_text(
            format!("native-menu-locales/{locale}.json"),
            r#"{"codex.command.newTab":"新建标签页"}"#,
        );
    }
    if shadowed {
        app.add_file(".vite/build/early-bootstrap-rebuilt.jsc", vec![1]);
    }
    app.write_to_disk(&root.join("app.asar")).unwrap();
    let mut web = AsarFixtureBuilder::new();
    let code = r#"export const __webpack_modules__={gateNew(a,b,$load){const api=$load("flagNew"),{initialMessages:msgs}=input,location=store.old.localeOverride,x=api.next("909000");x?.get("enable_i18n",false);x?.get("locale_source","IDE");settings.ideLocale;settings.systemLocale}}"#;
    if !missing {
        web.add_text("webview/assets/async/gateNew.rebuilt.js", code);
    }
    if duplicate {
        web.add_text("webview/assets/async/repeated.js", code);
    }
    web.add_text(
        "webview/assets/async/strings.rebuilt.js",
        r#"const data=[
        {id:"appUpdate.relaunchNotice.titleMinutes",defaultMessage:"<n>{minutes}</n> remain"},
        {id:"tabThumbnail.goal.tokens",defaultMessage:"{used} / {budget} tokens"}];"#,
    )
    .add_text("webview/assets/locales/keys.new.json.codex-gzip", "keys");
    for locale in ["zh-CN", "zh-TW", "zh-HK"] {
        let table = format!("assets/locales/{locale}.keys.new.XY.json.codex-gzip");
        web.add_text(format!("webview/{table}"),"values")
            .add_text(format!("webview/assets/async/{locale}.rebuilt.js"),
                format!(r#"export const __webpack_modules__={{dict(a,b,n){{const files=["assets/locales/keys.new.json.codex-gzip","{table}"];b.default=Object.fromEntries(files)}}}}"#));
    }
    web.write_to_disk(&root.join("webview.asar")).unwrap();
    sample
}

#[test]
fn moved_hashes_dynamic_locale_and_per_message_fallback() {
    for (version, ext, shadowed) in [("310.12.3", "js", false), ("981.99.30", "mjs", true)] {
        let input = sample(version, ext, false, false, shadowed);
        let stock = input.0.join("app.asar");
        let before = fs::read(&stock).unwrap();
        for locale in PackLocale::bundled() {
            let pack = builtin_pack(TargetApp::Codex, *locale).unwrap();
            let mut plan = crate::plan_codex_asar_file(&stock, &pack, &memory_replacement).unwrap();
            crate::adapt_split_renderer(&stock, &stock, &pack, &mut plan, &memory_replacement)
                .unwrap();
            let entry = format!(".vite/build/preload.{ext}");
            let preload =
                String::from_utf8(plan.spec.replacements[&entry].read_bytes().unwrap()).unwrap();
            assert!(preload.contains("gateNew.rebuilt.js") && preload.contains("flagNew"));
            assert!(preload.contains("localizeCodexUsage("));
            assert_eq!(
                preload.matches("CCA_I18N_BEGIN:codex-renderer:v1").count(),
                1
            );
            assert!(preload.contains(&format!("{}.rebuilt.js", locale.as_str())));
            assert!(preload
                .contains(r#""appUpdate.relaunchNotice.titleMinutes":"<n>{minutes}</n> remain""#));
            assert!(preload.contains(r#""tabThumbnail.goal.tokens":"{used} / {budget} Token""#));
            assert!(!plan.analysis_degradations.is_empty());
            if ext == "mjs" {
                assert!(preload.contains(" from \"electron\""));
                assert!(!preload.contains("require(\"electron\")"));
            }
            if shadowed {
                assert!(!plan
                    .spec
                    .replacements
                    .contains_key(".vite/build/early-bootstrap-rebuilt.js"));
                assert!(plan
                    .analysis_degradations
                    .iter()
                    .any(|v| v.contains("字节码")));
            }
            let staged = AsarOverlay::new(open_header(&stock).unwrap())
                .apply(plan.spec)
                .unwrap();
            assert_eq!(staged.view().read_entry_utf8(&entry).unwrap(), preload);
        }
        assert_eq!(before, fs::read(&stock).unwrap());
    }
}

#[test]
fn current_hook_replays_once_and_unrecognized_boundaries_are_read_only_failures() {
    let input = sample("310.12.3", "js", false, false, false);
    let stock = input.0.join("app.asar");
    let before = fs::read(&stock).unwrap();
    let pack = builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
    // The file planner already projects the sibling webview. Start with
    // just the stock bytes so every case exercises the actual hook gate.
    let original = crate::asar_patch::build_codex_asar_patch_spec(&before, &pack).unwrap();
    assert_eq!(original.i18n_gate.status, crate::I18nGateStatus::Missing);
    let mut first = original.clone();
    let apply = |plan: &mut crate::CodexAsarPatchPlan| {
        crate::adapt_split_renderer(&stock, &stock, &pack, plan, &memory_replacement)
    };
    apply(&mut first).unwrap();
    let source = String::from_utf8(
        first.spec.replacements[super::PRELOAD]
            .read_bytes()
            .unwrap(),
    )
    .unwrap();
    let mut retry = original.clone();
    retry
        .spec
        .replace(super::PRELOAD, source.as_bytes().to_vec());
    apply(&mut retry).unwrap();
    assert_eq!(
        retry.spec.replacements[super::PRELOAD]
            .read_bytes()
            .unwrap(),
        source.as_bytes()
    );
    for invalid in [
        source.replace("codex-renderer:v1", "codex-renderer:unsupported"),
        source.replace(super::GATE.end, ""),
        source.replace(super::GATE.begin, ""),
    ] {
        let mut plan = original.clone();
        plan.spec
            .replace(super::PRELOAD, invalid.as_bytes().to_vec());
        assert!(apply(&mut plan).is_err());
        assert_eq!(
            plan.spec.replacements[super::PRELOAD].read_bytes().unwrap(),
            invalid.as_bytes()
        );
    }
    assert_eq!(fs::read(&stock).unwrap(), before);
}

#[test]
fn missing_and_ambiguous_providers_are_read_only_failures() {
    for (missing, duplicate) in [(true, false), (false, true)] {
        let input = sample("423.21.1", "js", missing, duplicate, false);
        let path = input.0.join("app.asar");
        let before = fs::read(&path).unwrap();
        let pack = builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
        let plan =
            crate::plan_codex_asar_file(&path, &pack, &memory_replacement).and_then(|mut plan| {
                crate::adapt_split_renderer(&path, &path, &pack, &mut plan, &memory_replacement)
            });
        assert!(plan.is_err());
        assert_eq!(before, fs::read(&path).unwrap());
    }
}

#[test]
fn missing_sibling_is_fatal_only_for_an_explicit_split_entry_without_a_fallback() {
    for (mode, required) in [
        ("split", true),
        ("fallback", false),
        ("standalone", false),
        ("sealed", false),
    ] {
        let input = sample("1200.4.1", "js", false, false, false);
        let path = input.0.join("app.asar");
        let mut app = AsarFixtureBuilder::new();
        let host = if mode == "standalone" {
            "/* path.join(root,'webview.asar') */ start();"
        } else {
            r#"function assets(p){let candidate=(0,r.join)((0,r.dirname)(p),"webview.asar");if(fs.lstatSync(candidate)?.isFile())return (0,r.join)(candidate,"webview");return r.join(p,"webview")}"#
        };
        app.with_package_version("openai-codex-electron", "1200.4.1")
            .add_text(".vite/build/early-bootstrap.js", host)
            .add_text(".vite/build/preload.js", "void 0;")
            .add_text(
                "native-menu-locales/zh-CN.json",
                r#"{"codex.command.newTab":"新建分页"}"#,
            );
        if mode == "fallback" {
            app.add_text("webview/index.html", "<html></html>");
        }
        fs::write(&path, app.build_bytes().unwrap().0).unwrap();
        fs::remove_file(input.0.join("webview.asar")).unwrap();
        let live = if mode == "sealed" {
            input.0.join("ChatGPT.app/Contents/Resources/app.asar")
        } else {
            path.clone()
        };
        let pack = builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
        let mut plan = crate::plan_codex_asar_file(&path, &pack, &memory_replacement).unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(
            crate::adapt_split_renderer(&path, &live, &pack, &mut plan, &memory_replacement)
                .is_err(),
            required,
            "{mode}"
        );
        assert!(plan.spec.is_empty());
        assert_eq!(before, fs::read(&path).unwrap());
    }
}
