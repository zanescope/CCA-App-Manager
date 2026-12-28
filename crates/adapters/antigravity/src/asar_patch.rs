//! Antigravity Desktop pure-ASAR localization planner:
//! - Delegates `preload.js` entrypoint resolution to [`crate::preload_resolver`] (sound AST analysis).
//! - Delegates DOM runtime rendering & sentinel updates to [`crate::runtime`].
//! - NEVER modifies the main binary (`Antigravity.exe` / `Electron Framework`).
//! - Strictly preserves `unpacked` files and symlinks via `asar-core`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::AsarPatchSpec;
use i18n_pack::{lint_pack, LocalizationPack, TargetApp};
use serde::{Deserialize, Serialize};

use crate::preload_resolver::resolve_preload_entry;
pub use crate::runtime::{
    render_antigravity_i18n_runtime, upsert_sentinel_block, CCA_I18N_BEGIN, CCA_I18N_END,
};
use crate::{AntigravityError, BrandTitleMode, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityAsarPatchPlan {
    #[serde(skip)]
    pub spec: AsarPatchSpec,
    pub preload_entry_path: String,
    pub brand_title_mode: BrandTitleMode,
    pub entry_count: usize,
    pub skip_selector_count: usize,
    pub already_up_to_date: bool,
    pub pack_version: String,
    pub pack_sha256: String,
    #[serde(default)]
    pub skipped_enhancements: Vec<String>,
}

/// Build a pure-ASAR localization patch plan for Antigravity Desktop:
/// - Validates `pack.app == TargetApp::Antigravity` and `lint_pack(pack)`
/// - Locates the unique primary `preload.js` entrypoint inside `app.asar` (failing closed if absent or ambiguous)
/// - Injects or idempotently updates the sentinel-wrapped DOM localization runtime
/// - Never alters main binaries (`Antigravity.exe`) and preserves all `unpacked` files & symlinks
pub fn build_antigravity_asar_patch_plan(
    asar_bytes: &[u8],
    pack: &LocalizationPack,
    brand_title_mode: BrandTitleMode,
) -> Result<AntigravityAsarPatchPlan> {
    plan_antigravity(
        pack,
        brand_title_mode,
        &asar_core::memory_replacement,
        None,
        || Ok(asar_core::parse_asar_bytes(asar_bytes.to_vec())?),
    )
}

pub fn plan_antigravity_asar_file(
    path: &std::path::Path,
    pack: &LocalizationPack,
    mode: BrandTitleMode,
    sink: &asar_core::ReplacementSink<'_>,
) -> Result<AntigravityAsarPatchPlan> {
    plan_antigravity_asar_file_with_record(path, pack, mode, sink, None)
}

/// Digests from the installation's locked active backup, after a successful CCA patch.
pub struct RecordedAsarPatch<'a> {
    pub client_version: &'a str,
    pub original_sha256: &'a str,
    pub patched_sha256: &'a str,
}

pub fn plan_antigravity_asar_file_with_record(
    path: &std::path::Path,
    pack: &LocalizationPack,
    mode: BrandTitleMode,
    sink: &asar_core::ReplacementSink<'_>,
    record: Option<RecordedAsarPatch<'_>>,
) -> Result<AntigravityAsarPatchPlan> {
    plan_antigravity(pack, mode, sink, record, || {
        Ok(asar_core::open_header(path)?)
    })
}

fn plan_antigravity(
    pack: &LocalizationPack,
    brand_title_mode: BrandTitleMode,
    sink: &asar_core::ReplacementSink<'_>,
    record: Option<RecordedAsarPatch<'_>>,
    open: impl FnOnce() -> Result<asar_core::ParsedAsar>,
) -> Result<AntigravityAsarPatchPlan> {
    if pack.app != TargetApp::Antigravity {
        return Err(AntigravityError::InvalidPack(format!(
            "词库目标应用不匹配：期望 antigravity，实际 {}",
            pack.app.as_str()
        )));
    }
    let lint = lint_pack(pack);
    if !lint.ok {
        let detail = lint
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(AntigravityError::InvalidPack(format!(
            "Antigravity 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let parsed = open()?;
    let mut spec = AsarPatchSpec::for_archive(&parsed);
    let (preload_entry_path, preload_source) = match anchored_preload(&parsed, pack, record)? {
        Some(entry) => {
            spec.source_archive_sha256 = Some(entry.archive_sha256);
            (entry.path, entry.source)
        }
        None => resolve_preload_entry(&parsed)?,
    };
    let (runtime_block, entry_count, skip_selector_count) =
        crate::runtime::render_antigravity_i18n_runtime_for_shell(
            pack,
            brand_title_mode,
            crate::is_standalone_app_archive(&parsed),
        )?;
    let (updated_source, changed) = upsert_sentinel_block(&preload_source, &runtime_block)?;

    if changed {
        spec.replace_output(
            preload_entry_path.clone(),
            updated_source.into_bytes(),
            sink,
        )?;
    }
    // A digest may resolve the preload but cannot prove the semantics of
    // individual dialogs. Inspect every optional native module separately.
    let skipped_enhancements = if crate::is_standalone_app_archive(&parsed) {
        crate::native_menu::patch_native_menu(&parsed, pack, &mut spec, sink)?
    } else {
        Vec::new()
    };
    let already_up_to_date = spec.is_empty();
    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;

    Ok(AntigravityAsarPatchPlan {
        spec,
        preload_entry_path,
        brand_title_mode,
        entry_count,
        skip_selector_count,
        already_up_to_date,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
        skipped_enhancements,
    })
}

impl AntigravityAsarPatchPlan {
    pub fn preserve_active_portal(
        &mut self,
        live: &std::path::Path,
        sink: &asar_core::ReplacementSink<'_>,
    ) -> Result<()> {
        let archive = asar_core::open_header(live)?;
        for path in [self.preload_entry_path.as_str(), "dist/main.js"] {
            if let Some(payload) = self.spec.replacements.get(path) {
                let source = String::from_utf8(payload.read_bytes()?)
                    .map_err(|_| AntigravityError::CorruptSentinelBlock(path.into()))?;
                let updated = crate::portal_patch::preserve_portal(
                    path,
                    &source,
                    &archive.read_entry_utf8(path)?,
                )?;
                if updated != source {
                    self.spec
                        .replace_output(path.to_owned(), updated.into_bytes(), sink)?;
                }
            }
        }
        Ok(())
    }
}

struct AnchoredPreload {
    path: String,
    source: String,
    archive_sha256: String,
}

/// Bind an explicit path to the package version and the *whole* open archive.
fn anchored_preload(
    parsed: &asar_core::ParsedAsar,
    pack: &LocalizationPack,
    record: Option<RecordedAsarPatch<'_>>,
) -> Result<Option<AnchoredPreload>> {
    if pack.preload_anchors.is_empty() {
        return Ok(None);
    }
    let Some(version) = parsed.extract_package_version() else {
        return Ok(None);
    };
    let mut candidates = pack
        .preload_anchors
        .iter()
        .filter(|a| a.client_version == version)
        .peekable();
    if candidates.peek().is_none() {
        return Ok(None);
    }
    let live = parsed.archive_sha256()?;
    let recorded = record
        .filter(|r| r.client_version == version && r.patched_sha256.eq_ignore_ascii_case(&live));
    // An exact live digest takes precedence, even if the pack also names its original build.
    let direct = candidates
        .clone()
        .find(|a| a.asar_sha256.eq_ignore_ascii_case(&live));
    let anchor = direct.or_else(|| {
        recorded.and_then(|r| {
            candidates.find(|a| a.asar_sha256.eq_ignore_ascii_case(r.original_sha256))
        })
    });
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let path = &anchor.preload_entry_path;
    if !parsed
        .entry(path)
        .is_some_and(|e| e.offset.is_some() && !e.unpacked && !e.is_symlink)
    {
        return Err(AntigravityError::InvalidPack(format!(
            "指定的 preload 入口不是 ASAR 内嵌文件：{path}"
        )));
    }
    let source = parsed.read_entry_utf8(path)?;
    if direct.is_none()
        && !source.contains(CCA_I18N_BEGIN)
        && !source.contains(crate::CCA_AG_PORTAL_BEGIN)
    {
        return Err(AntigravityError::InvalidPack(
            "已汉化版本的入口与新词库不同，请先还原后再应用。".into(),
        ));
    }
    Ok(Some(AnchoredPreload {
        path: path.clone(),
        source,
        archive_sha256: live,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;
    use asar_core::parse_asar_bytes;
    use i18n_pack::{builtin_pack, PackLocale};

    fn build_two_preload_asar(main_js: &str) -> Vec<u8> {
        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.12","main":"dist/main.js"}"#,
            )
            .add_text("dist/main.js", main_js)
            .add_text("dist/preload.js", "console.log('dist preload');")
            .add_text("ui/preload.js", "console.log('ui preload');");
        builder.build_bytes().unwrap().0
    }

    #[test]
    fn antigravity_plan_is_idempotent_switches_brand_mode_and_embeds_skip_selectors() {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("antigravity", "0.9.1")
            .add_text("dist/preload.js", "window.__boot = true;\n")
            .add_text("node_modules/foo/preload.js", "ignored\n")
            .add_unpacked_file("native/binding.node", vec![1, 2, 3]);
        let (orig_bytes, _) = builder.build_bytes().unwrap();

        // 1. Initial patch with default English brand mode
        let plan1 =
            build_antigravity_asar_patch_plan(&orig_bytes, &pack, BrandTitleMode::English).unwrap();
        assert_eq!(plan1.preload_entry_path, "dist/preload.js");
        assert!(!plan1.already_up_to_date);
        assert_eq!(plan1.entry_count, pack.entries.len());
        assert_eq!(plan1.skip_selector_count, pack.content_skip_selectors.len());

        let patched1 = asar_core::patch_asar_with_spec(orig_bytes, &plan1.spec).unwrap();
        let parsed1 = parse_asar_bytes(patched1.bytes.clone()).unwrap();
        let preload1 = parsed1.read_entry_utf8("dist/preload.js").unwrap();
        assert!(preload1.contains(CCA_I18N_BEGIN));
        assert!(preload1.contains(CCA_I18N_END));
        assert!(preload1.contains(r#"const CCA_BRAND_MODE = "english";"#));
        assert!(preload1.contains(".monaco-editor"));
        assert!(preload1.contains("[data-message-content]"));
        assert!(preload1.contains("智能体管理"));

        // 2. Re-planning with same mode must be a zero-diff no-op!
        let plan2 =
            build_antigravity_asar_patch_plan(&patched1.bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert!(plan2.already_up_to_date);
        assert!(plan2.spec.is_empty());

        // 3. Switching BrandTitleMode to Hidden cleanly replaces ONLY the sentinel block (no duplication!)
        let plan3 =
            build_antigravity_asar_patch_plan(&patched1.bytes, &pack, BrandTitleMode::Hidden)
                .unwrap();
        assert!(!plan3.already_up_to_date);
        let patched3 = asar_core::patch_asar_with_spec(patched1.bytes, &plan3.spec).unwrap();
        let parsed3 = parse_asar_bytes(patched3.bytes).unwrap();
        let preload3 = parsed3.read_entry_utf8("dist/preload.js").unwrap();
        assert_eq!(preload3.matches(CCA_I18N_BEGIN).count(), 1);
        assert_eq!(preload3.matches(CCA_I18N_END).count(), 1);
        assert!(preload3.contains(r#"const CCA_BRAND_MODE = "hidden";"#));
    }

    #[test]
    fn rejects_missing_preload_and_corrupt_sentinel_block() {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let mut no_preload = AsarFixtureBuilder::new();
        no_preload.add_text("index.js", "console.log('hi');");
        let (bytes, _) = no_preload.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::MissingPreloadEntrypoint)
        ));

        let err = upsert_sentinel_block(
            "/* CCA_I18N_BEGIN */ broken",
            "/* CCA_I18N_BEGIN */\n/* CCA_I18N_END */",
        )
        .unwrap_err();
        assert!(matches!(err, AntigravityError::CorruptSentinelBlock(_)));
    }

    #[test]
    fn rejects_ambiguous_multiple_preload_entrypoints_and_disambiguates_via_package_main() {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();

        // 1. Ambiguous: two sibling preload.js files with no package.json main / main JS entry.
        let mut ambiguous = AsarFixtureBuilder::new();
        ambiguous
            .add_text("alpha/preload.js", "console.log('alpha');")
            .add_text("beta/preload.js", "console.log('beta');");
        let (ambig_bytes, _) = ambiguous.build_bytes().unwrap();
        let err = build_antigravity_asar_patch_plan(&ambig_bytes, &pack, BrandTitleMode::English)
            .unwrap_err();
        assert!(
            matches!(err, AntigravityError::AmbiguousPreloadEntrypoints(_)),
            "expected AmbiguousPreloadEntrypoints, got {err:?}"
        );

        // 2. Directory match alone (without verifying window preload reference in `dist/main.js`)
        //    MUST fail closed instead of guessing `dist/preload.js`!
        let mut dir_only_no_main_js = AsarFixtureBuilder::new();
        dir_only_no_main_js
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.3","main":"beta/main.js"}"#,
            )
            .add_text("alpha/preload.js", "console.log('alpha');")
            .add_text("beta/preload.js", "console.log('beta');");
        let (dir_only_bytes, _) = dir_only_no_main_js.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&dir_only_bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 3. Cross-dir explicit reference (`dist/main.js` -> `../ui/preload.js`) picks `ui/preload.js`.
        let cross_dir_bytes = build_two_preload_asar(
            r#"const w = new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });"#,
        );
        let plan_ui =
            build_antigravity_asar_patch_plan(&cross_dir_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan_ui.preload_entry_path, "ui/preload.js");

        // 3b. Multi-segment `path.join(__dirname, '..', 'ui', 'preload.js')`.
        let multi_seg_bytes = build_two_preload_asar(
            r#"new BrowserWindow({ webPreferences: { preload: path.join(__dirname, '..', 'ui', 'preload.js') } });"#,
        );
        let plan_multi =
            build_antigravity_asar_patch_plan(&multi_seg_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan_multi.preload_entry_path, "ui/preload.js");

        // 4. Same-directory explicit reference (`dist/main.js` -> `./preload.js`) beats root helper.
        let mut root_and_dist = AsarFixtureBuilder::new();
        root_and_dist
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.5","main":"dist/main.js"}"#,
            )
            .add_text(
                "dist/main.js",
                r#"new BrowserWindow({ webPreferences: { preload: path.resolve(__dirname, "./preload.js") } });"#,
            )
            .add_text("preload.js", "console.log('root helper');")
            .add_text("dist/preload.js", "console.log('real dist preload');");
        let (root_and_dist_bytes, _) = root_and_dist.build_bytes().unwrap();
        let plan_dist =
            build_antigravity_asar_patch_plan(&root_and_dist_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan_dist.preload_entry_path, "dist/preload.js");

        // 5. Dynamic/unresolvable `preload:` expression MUST fail closed!
        let dyn_bytes = build_two_preload_asar(
            r#"new BrowserWindow({ webPreferences: { preload: resolveWindowPreload() } });"#,
        );
        assert!(matches!(
            build_antigravity_asar_patch_plan(&dyn_bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 6. Multiple distinct `preload:` references MUST fail closed!
        let two_win_bytes = build_two_preload_asar(
            r#"
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "./preload.js") } });
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });
            "#,
        );
        assert!(matches!(
            build_antigravity_asar_patch_plan(&two_win_bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 7. Root `"main": "index.js"` without resolvable `preload:` MUST fail closed!
        let mut root_main_unverified = AsarFixtureBuilder::new();
        root_main_unverified
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.8","main":"index.js"}"#,
            )
            .add_text("index.js", "require('./bootstrap');")
            .add_text("preload.js", "console.log('root helper');")
            .add_text("dist/preload.js", "console.log('real dist preload');");
        let (root_unverified_bytes, _) = root_main_unverified.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(
                &root_unverified_bytes,
                &pack,
                BrandTitleMode::English
            ),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 8. Reassigning `.preload = ...` on existing `webPreferences` MUST fail closed!
        for reassign_stmt in [
            r#"webPreferences.preload = path.join(__dirname, "../ui/preload.js");"#,
            r#"webPreferences["preload"] = path.join(__dirname, "../ui/preload.js");"#,
            r#"webPreferences.preload = getRuntimePreload();"#,
        ] {
            let reassigned_bytes = build_two_preload_asar(&format!(
                r#"
                const webPreferences = {{ preload: path.join(__dirname, "./preload.js") }};
                {reassign_stmt}
                new BrowserWindow({{ webPreferences }});
                "#
            ));
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(
                        &reassigned_bytes,
                        &pack,
                        BrandTitleMode::English
                    ),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "subsequent preload reassignment `{reassign_stmt}` MUST return AmbiguousPreloadEntrypoints"
            );
        }

        // 9. Spread / Object.assign / alias / defineProperty / branch / deferred / prototype /
        //    mutate-then-restore hazards MUST fail closed (never guess or pick wrong preload)!
        for merge_script in [
            r#"
            const extra = getOverrides();
            const webPreferences = { preload: path.join(__dirname, "./preload.js"), ...extra };
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            const extra = getOverrides();
            const webPreferences = { ...defaults, ...extra };
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            const webPreferences = Object.assign({}, defaults, getOverrides());
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const webPreferences = { preload: path.join(__dirname, "./preload.js") };
            Object.assign(webPreferences, getOverrides());
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const webPreferences = { preload: path.join(__dirname, "./preload.js") };
            Object.defineProperty(webPreferences, "preload", { value: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const webPreferences = { preload: path.join(__dirname, "./preload.js") };
            Object.defineProperty(webPreferences, String("preload"), { value: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            const webPreferences = Object.assign({ ...defaults }, getOverrides());
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const wp = prefs;
            Object.assign(wp, getOverrides());
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            let wp;
            wp = prefs;
            Object.assign(wp, getOverrides());
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            const { webPreferences: wp } = cfg;
            Object.assign(wp, getOverrides());
            new BrowserWindow(cfg);
            "#,
            r#"
            const prefs = {};
            const wp = prefs;
            prefs.preload = path.join(__dirname, "./preload.js");
            Object.assign(wp, getOverrides());
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            new BrowserWindow({
              webPreferences: Object.assign(
                {},
                { preload: path.join(__dirname, "./preload.js") },
                { [getDynamicKey()]: path.join(__dirname, "../ui/preload.js") },
              ),
            });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const flag = false;
            if (flag) {
              Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            }
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            if (flag) Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            flag && Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            if (flag) {
              cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
            }
            new BrowserWindow(cfg);
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            console.log(defaults);
            new BrowserWindow(buildOpts());
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            function createWindow() {
              new BrowserWindow({ webPreferences: prefs });
            }
            Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            createWindow();
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            mutatePrefs(prefs);
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            delete cfg.webPreferences;
            new BrowserWindow(cfg);
            "#,
            r#"
            const wp = flag
              ? { preload: path.join(__dirname, "./preload.js") }
              : { preload: path.join(__dirname, "../ui/preload.js") };
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            let prefs = { preload: path.join(__dirname, "./preload.js") };
            flag ? (prefs = { preload: path.join(__dirname, "../ui/preload.js") }) : null;
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            let prefs = { preload: path.join(__dirname, "./preload.js") };
            flag ? prefs = { preload: path.join(__dirname, "../ui/preload.js") } : null;
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            let prefs = { preload: path.join(__dirname, "./preload.js") };
            let maker;
            maker = () => new BrowserWindow({ webPreferences: prefs });
            prefs = { preload: path.join(__dirname, "../ui/preload.js") };
            maker();
            "#,
            // Mutate dist -> ui before calling deferred createWindow(), then restore ui -> dist after!
            // Comparing only declaration vs EOF would WRONGLY pick dist; monotone `ever` MUST reject!
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            function createWindow() {
              new BrowserWindow(cfg);
            }
            cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
            createWindow();
            cfg.webPreferences = { preload: path.join(__dirname, "./preload.js") };
            "#,
            // Async callback + mutate dist -> ui -> dist MUST reject!
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            app.whenReady().then(() => new BrowserWindow(cfg));
            cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
            cfg.webPreferences = { preload: path.join(__dirname, "./preload.js") };
            "#,
            // Prototype chain mutation (`Object.create` + parent mutation) MUST reject!
            r#"
            const base = { preload: path.join(__dirname, "./preload.js") };
            const wp = Object.create(base);
            base.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: wp });
            "#,
            // Global prototype pollution / `Object.setPrototypeOf` / `__proto__` / `Proxy` / `eval` MUST reject!
            r#"
            Object.prototype.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "./preload.js") } });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            Object.setPrototypeOf(cfg, { webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });
            new BrowserWindow(cfg);
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            cfg.__proto__ = { webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } };
            new BrowserWindow(cfg);
            "#,
            r#"
            const cfg = new Proxy({ webPreferences: { preload: path.join(__dirname, "./preload.js") } }, {});
            new BrowserWindow(cfg);
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            function helper(p) {
              Object.assign(p, { preload: path.join(__dirname, "../ui/preload.js") });
            }
            helper(prefs);
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Ordinary object alias `registry.prefs` mutating `prefs` MUST reject!
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            registry.prefs.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            Object.assign(registry.prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Shallow copy of wrapper object still aliases inner `prefs` MUST reject!
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            const copy = { ...registry };
            copy.prefs.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Putting `cfg` into an array container and mutating via helper / method / for-of MUST reject!
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            const list = [cfg];
            mutateAll(list);
            new BrowserWindow(cfg);
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            [cfg].forEach((x) => { x.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") }; });
            new BrowserWindow(cfg);
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            for (const item of [cfg]) {
              item.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
            }
            new BrowserWindow(cfg);
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            Object.values(registry)[0].preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Spread / Object.assign from Object.create(base) does NOT copy inherited `preload` ->
            // window loads undefined preload (NO resolvable preload!), MUST NOT wrongly pick `dist/preload.js`!
            r#"
            const base = { preload: path.join(__dirname, "./preload.js") };
            const child = Object.create(base);
            new BrowserWindow({ webPreferences: { ...child } });
            "#,
            r#"
            const base = { preload: path.join(__dirname, "./preload.js") };
            const child = Object.create(base);
            new BrowserWindow({ webPreferences: Object.assign({}, child) });
            "#,
            r#"
            eval("cfg.webPreferences = { preload: '../ui/preload.js' }");
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "./preload.js") } });
            "#,
        ] {
            let merged_bytes = build_two_preload_asar(merge_script);
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(
                        &merged_bytes,
                        &pack,
                        BrandTitleMode::English
                    ),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "ambiguous / mutated / prototype script MUST return AmbiguousPreloadEntrypoints:\n{merge_script}"
            );
        }

        // 10. Unambiguous scripts — including `boot()` + `app.whenReady().then(() => new BrowserWindow(cfg))`
        //     (ZERO panic!), straight-line mutate-before-window then restore-after-window (`ui/preload.js`),
        //     unmutated `Object.create(base)`, shadowed inner helpers, and final explicit overrides —
        //     MUST resolve cleanly to the exact window-loaded preload!
        for (expected_preload, unambiguous_script) in [
            (
                "ui/preload.js",
                r#"
                const layers = ["main", "preload", "renderer"];
                const env = { ...process.env, NODE_ENV: "production" };
                const state = Object.assign({}, { ready: true });
                Object.defineProperty(config, "channel", { value: "preload" });
                Reflect.set(config, "role", "preload");
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const settings = getBaseSettings();
                new BrowserWindow({ webPreferences: { ...settings, preload: path.join(__dirname, "../ui/preload.js") } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const settings = getBaseSettings();
                const webPreferences = Object.assign({}, settings, { preload: path.join(__dirname, "../ui/preload.js") });
                new BrowserWindow({ webPreferences });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const settings = getBaseSettings();
                new BrowserWindow({
                  webPreferences: Object.assign({}, settings, { preload: path.join(__dirname, "../ui/preload.js") }, { contextIsolation: true }),
                });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                new BrowserWindow({
                  webPreferences: Object.assign(
                    {},
                    { preload: path.join(__dirname, "./preload.js") },
                    { ["preload"]: path.join(__dirname, "../ui/preload.js") },
                  ),
                });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const defaults = { preload: path.join(__dirname, "./preload.js") };
                new BrowserWindow({
                  webPreferences: { ...defaults, preload: path.join(__dirname, "../ui/preload.js") },
                });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const defaults = { preload: path.join(__dirname, "./preload.js") };
                const webPreferences = Object.assign(
                  {},
                  defaults,
                  { preload: path.join(__dirname, "../ui/preload.js") },
                );
                new BrowserWindow({ webPreferences });
                "#,
            ),
            (
                "dist/preload.js",
                r#"
                const prefs = { preload: path.join(__dirname, "./preload.js") };
                let wp = prefs;
                wp = {};
                Object.assign(wp, getOverrides());
                new BrowserWindow({ webPreferences: prefs });
                "#,
            ),
            (
                "dist/preload.js",
                r#"
                const prefs = { preload: path.join(__dirname, "./preload.js") };
                function unused() {
                  const prefs = { preload: path.join(__dirname, "../ui/preload.js") };
                  return prefs;
                }
                new BrowserWindow({ webPreferences: prefs });
                "#,
            ),
            (
                "dist/preload.js",
                r#"
                const prefs = { preload: path.join(__dirname, "./preload.js") };
                function helper(prefs) {
                  Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
                }
                new BrowserWindow({ webPreferences: prefs });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
                cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
                new BrowserWindow(cfg);
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
                cfg["webPreferences"] = { preload: path.join(__dirname, "../ui/preload.js") };
                new BrowserWindow(cfg);
                "#,
            ),
            // Synchronous mutate dist -> ui BEFORE window, restore ui -> dist AFTER window:
            // Node opens `ui/preload.js`, and our flow-sensitive planner selects `ui/preload.js`!
            (
                "ui/preload.js",
                r#"
                const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
                cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
                new BrowserWindow(cfg);
                cfg.webPreferences = { preload: path.join(__dirname, "./preload.js") };
                "#,
            ),
            // Deferred callback inside a function (`boot()` -> `app.whenReady().then(...)`):
            // MUST NOT panic after `boot()` exits and MUST resolve to `dist/preload.js`!
            (
                "dist/preload.js",
                r#"
                function boot() {
                  const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
                  app.whenReady().then(() => new BrowserWindow(cfg));
                }
                boot();
                "#,
            ),
            // Nested closures inside `boot()` capturing outer unmutated `wp` — ZERO panic!
            (
                "ui/preload.js",
                r#"
                function boot() {
                  const wp = { preload: path.join(__dirname, "../ui/preload.js") };
                  app.whenReady().then(() => {
                    const cfg = { webPreferences: wp };
                    new BrowserWindow(cfg);
                  });
                }
                boot();
                "#,
            ),
            // Clean unmutated `Object.create(base)` resolves through prototype chain.
            (
                "ui/preload.js",
                r#"
                const base = { preload: path.join(__dirname, "../ui/preload.js") };
                const wp = Object.create(base);
                new BrowserWindow({ webPreferences: wp });
                "#,
            ),
            // Spread / Object.assign of `Object.create(base)` copies ONLY own properties (none!),
            // so Node loads `ui/preload.js` and the planner MUST select `ui/preload.js` (NEVER `dist`)!
            (
                "ui/preload.js",
                r#"
                const base = { preload: path.join(__dirname, "./preload.js") };
                const child = Object.create(base);
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js"), ...child } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const base = { preload: path.join(__dirname, "./preload.js") };
                const child = Object.create(base);
                new BrowserWindow({ webPreferences: Object.assign({ preload: path.join(__dirname, "../ui/preload.js") }, child) });
                "#,
            ),
        ] {
            let unambiguous_bytes = build_two_preload_asar(unambiguous_script);
            let plan_unambiguous = build_antigravity_asar_patch_plan(
                &unambiguous_bytes,
                &pack,
                BrandTitleMode::English,
            )
            .unwrap_or_else(|e| {
                panic!("unambiguous preload script should resolve to {expected_preload}, got {e:?}:\n{unambiguous_script}")
            });
            assert_eq!(plan_unambiguous.preload_entry_path, expected_preload);
        }

        // 11. Differential check against REAL Node.js execution: for every runnable script below,
        //     either the planner selects the EXACT preload file loaded by Node, or it fails closed
        //     with `AmbiguousPreloadEntrypoints` — it MUST NEVER patch a different file than Node!
        let run_node_preload = |runnable_script: &str| -> Vec<String> {
            let node_harness = format!(
                r#"
                const path = require("node:path");
                const __root = "/app";
                const __dirname = "/app/dist";
                const loaded = [];
                class BrowserWindow {{
                  constructor(opts) {{
                    const p = opts && opts.webPreferences && opts.webPreferences.preload;
                    if (typeof p === "string") {{
                      loaded.push(path.posix.relative(__root, p.replace(/\\/g, "/")));
                    }}
                  }}
                }}
                const app = {{ whenReady: () => Promise.resolve() }};
                {runnable_script}
                Promise.resolve().then(() => console.log(JSON.stringify(loaded)));
                "#
            );
            let out = std::process::Command::new("node")
                .args(["-e", &node_harness])
                .output()
                .expect("node must be available for Antigravity differential test");
            assert!(
                out.status.success(),
                "Node differential script failed:\nstderr={}\nscript:\n{runnable_script}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).unwrap()
        };
        for runnable_script in [
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            registry.prefs.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            const list = [cfg];
            function mutateAll(arr) { arr[0].webPreferences = { preload: path.join(__dirname, "../ui/preload.js") }; }
            mutateAll(list);
            new BrowserWindow(cfg);
            "#,
            r#"
            const base = { preload: path.join(__dirname, "./preload.js") };
            const child = Object.create(base);
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js"), ...child } });
            "#,
            r#"
            const base = { preload: path.join(__dirname, "./preload.js") };
            const child = Object.create(base);
            new BrowserWindow({ webPreferences: Object.assign({ preload: path.join(__dirname, "../ui/preload.js") }, child) });
            "#,
            r#"
            function boot() {
              const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
              app.whenReady().then(() => new BrowserWindow(cfg));
            }
            boot();
            "#,
            // Optional chaining alias mutation (`const alias = registry?.prefs; alias.preload = ui`)
            // MUST track `prefs` (either resolving `ui/preload.js` or rejecting — NEVER `dist`!).
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            const alias = registry?.prefs;
            alias.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Computed optional chaining alias (`registry?.["prefs"]`)
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            const alias = registry?.["prefs"];
            alias.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Conditional optional chaining alias (`(cond ? registry : null)?.prefs`) -> must fail closed!
            r#"
            const cond = true;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            const alias = (cond ? registry : null)?.prefs;
            alias.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Object rest destructuring alias (`const { unused, ...rest } = registry; rest.prefs.preload = ui`)
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { unused: 1, prefs };
            const { unused, ...rest } = registry;
            rest.prefs.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Array rest destructuring alias (`const [, ...rest] = [other, prefs]; rest[0].preload = ui`)
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const [, ...rest] = [{ preload: path.join(__dirname, "./preload.js") }, prefs];
            rest[0].preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Dynamic key lookup alias (`registry[dynKey].preload = ui`) -> must fail closed!
            r#"
            const dynKey = ["pre", "fs"].join("");
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const registry = { prefs };
            const alias = registry[dynKey];
            alias.preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Spread-into-array rest destructuring (`const [first, ...rest] = [...seed, prefs]`) -> must fail closed!
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const seed = [{ preload: path.join(__dirname, "./preload.js") }];
            const [, ...rest] = [...seed, prefs];
            rest[0].preload = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Optional-chain deletion (`delete opts?.webPreferences`) MUST invalidate `opts`
            // (so planner fails closed or picks `ui`, NEVER picking deleted `dist/preload.js`!).
            r#"
            const opts = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            delete opts?.webPreferences;
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") }, ...opts });
            "#,
            // Optional-chain computed deletion (`delete opts?.["webPreferences"]`)
            r#"
            const opts = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            delete opts?.["webPreferences"];
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") }, ...opts });
            "#,
            // Optional-chain short-circuit (`absent` is `null`): Node skips the side effect inside
            // `absent?.[prefs.preload = ui]` and loads `dist/preload.js`; planner MUST NOT apply it!
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            absent?.[prefs.preload = path.join(__dirname, "../ui/preload.js")];
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Optional-chain call short-circuit (`absent` is `undefined`): skips call arg assignment!
            r#"
            const absent = undefined;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            absent?.run(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Uncertain optional-chain base (`cond ? {} : null`): side effect may or may not run -> fail closed!
            r#"
            const cond = false;
            const maybeObj = cond ? {} : null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            maybeObj?.[prefs.preload = path.join(__dirname, "../ui/preload.js")];
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // Optional-chain short-circuit on `absent` when `prefs` starts without `preload`:
            // planner MUST NOT assume weak assignment ran!
            r#"
            const cond = false;
            const maybeObj = cond ? {} : null;
            const extra = {};
            maybeObj?.[extra.preload = path.join(__dirname, "../ui/preload.js")];
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "./preload.js"), ...extra } });
            "#,
            // Paired parenthesized vs unparenthesized optional-chain `delete`:
            // 1) Parenthesized `(absent?.foo)[prefs.preload = ui]` ENDS the optional chain!
            //    Node evaluates `prefs.preload = ui`, then throws (caught), loading `ui/preload.js`.
            //    Planner MUST refuse (NEVER pick `dist/preload.js`).
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { delete (absent?.foo)[prefs.preload = path.join(__dirname, "../ui/preload.js")]; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 2) Unparenthesized `delete absent?.foo[prefs.preload = ui]` short-circuits!
            //    Node skips assignment and loads `dist/preload.js`; planner matches `dist/preload.js`.
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { delete absent?.foo[prefs.preload = path.join(__dirname, "../ui/preload.js")]; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 3) Parenthesized base WITH explicit outer optional `?.[` short-circuits!
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { delete (absent?.foo)?.[prefs.preload = path.join(__dirname, "../ui/preload.js")]; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 4) Non-delete parenthesized chain followed by plain subscript inside outer `?.bar`:
            //    Node executes `prefs.preload = ui`, throws (caught), loads `ui/preload.js`.
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { (absent?.foo)[prefs.preload = path.join(__dirname, "../ui/preload.js")]?.bar; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 5) Non-delete parenthesized chain followed by plain call inside outer `?.bar`:
            //    Node evaluates call arg `prefs.preload = ui`, throws (caught), loads `ui/preload.js`.
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { (absent?.foo)(prefs.preload = path.join(__dirname, "../ui/preload.js"))?.bar; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 6) Plain computed method call key side effect (`obj[prefs.preload = ui]()`):
            //    Node evaluates `prefs.preload = ui`, throws (caught), loads `ui/preload.js`.
            r#"
            const box = {};
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { box[prefs.preload = path.join(__dirname, "../ui/preload.js")](); } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 7) Nested parenthesized chains WITH explicit outer optional `?.[` short-circuits!
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { ((absent?.foo)?.bar)?.[prefs.preload = path.join(__dirname, "../ui/preload.js")]; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 8) Grouped optional-chain method call `(registry?.activate)?.()` PRESERVES ECMAScript
            //    Reference receiver `this = registry`! Node executes `this.current = this.next` and
            //    loads `ui/preload.js`; planner MUST taint `registry` and refuse (NEVER pick `dist`)!
            r#"
            const registry = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (registry?.activate)?.();
            new BrowserWindow({ webPreferences: registry.current });
            "#,
            // 9) Ungrouped optional-chain method call `registry?.activate?.()` (paired counterpart).
            r#"
            const registry = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            registry?.activate?.();
            new BrowserWindow({ webPreferences: registry.current });
            "#,
            // 10) Grouped optional-chain plain call `(registry?.activate)()` and double-grouped computed
            //     `((registry?.["activate"]))?.()` also preserve `this = registry`!
            r#"
            const registry = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (registry?.activate)();
            new BrowserWindow({ webPreferences: registry.current });
            "#,
            r#"
            const registry = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            ((registry?.["activate"]))?.();
            new BrowserWindow({ webPreferences: registry.current });
            "#,
            // 11) Grouped optional call on proven `null` base `(absent?.activate)?.()` short-circuits cleanly!
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (absent?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 12) Getter-returned receiver `(getReg()?.activate)?.()` (declared before call,
            //     hoisted after call, arrow factory `pick()()`, and method holder `holder.getReg()`)
            //     MUST track the returned object and refuse rather than pick `dist/preload.js`!
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return reg; }
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            function getReg() { return reg; }
            "#,
            r#"
            function getReg() { return reg; }
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            const pick = () => () => reg;
            (pick()()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            const holder = { getReg() { return reg; } };
            (holder.getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            // 13) Paired counterpart: getter proven to return `null` short-circuits cleanly to `dist`!
            r#"
            function getNull() { return null; }
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (getNull()?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 14) Mutable field returned by getter (`holder.value` starts `null` at definition
            //     time, assigned `reg` before call): MUST evaluate LIVE at call time, NEVER use
            //     stale `null` to short-circuit!
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return holder.value; }
            holder.value = reg;
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() {
              const current = holder.value;
              return current;
            }
            holder.value = reg;
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            const inner = () => holder.value;
            const outer = () => inner();
            holder.value = reg;
            (outer()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            holder.value = reg;
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            function getReg() { return holder.value; }
            "#,
            // 15) Paired counterpart: unmutated `holder.value = null` short-circuits cleanly to `dist`!
            r#"
            const holder = { value: null };
            function getReg() { return holder.value; }
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (getReg()?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
            // 16) Factory wrapping mutable field in a fresh object (`return { value: holder.value }`)
            //     or array (`return [holder.value]`) or local mutated object (`box.value = holder.value`):
            //     MUST materialize LIVE at call time, NEVER freeze definition-time `null`!
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return { value: holder.value }; }
            holder.value = reg;
            (getReg().value?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return [holder.value]; }
            holder.value = reg;
            (getReg()[0]?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() {
              const box = {};
              box.value = holder.value;
              return box;
            }
            holder.value = reg;
            (getReg().value?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            // 17) Paired counterpart: unmutated wrapped `{ value: holder.value }` short-circuits cleanly to `dist`!
            r#"
            const holder = { value: null };
            function getReg() { return { value: holder.value }; }
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (getReg().value?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
            new BrowserWindow(cfg);
            cfg.webPreferences = { preload: path.join(__dirname, "./preload.js") };
            "#,
        ] {
            let node_loaded = run_node_preload(runnable_script);
            assert_eq!(node_loaded.len(), 1, "expected 1 loaded preload in Node");

            let asar_bytes = build_two_preload_asar(runnable_script);
            match build_antigravity_asar_patch_plan(&asar_bytes, &pack, BrandTitleMode::English) {
                Ok(plan) => assert_eq!(
                    plan.preload_entry_path, node_loaded[0],
                    "planner selected WRONG preload vs Node! planner={}, node={}\nscript:\n{runnable_script}",
                    plan.preload_entry_path, node_loaded[0]
                ),
                Err(AntigravityError::AmbiguousPreloadEntrypoints(_)) => {}
                Err(other) => panic!("unexpected error {other:?} for script:\n{runnable_script}"),
            }
        }

        // Explicit paired assertion: unparenthesized `delete absent?.foo[prefs.preload = ui]`
        // MUST resolve cleanly to `dist/preload.js`, while parenthesized
        // `delete (absent?.foo)[prefs.preload = ui]` MUST refuse (NEVER pick `dist/preload.js`).
        let unparen_asar = build_two_preload_asar(
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { delete absent?.foo[prefs.preload = path.join(__dirname, "../ui/preload.js")]; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
        );
        let unparen_plan =
            build_antigravity_asar_patch_plan(&unparen_asar, &pack, BrandTitleMode::English)
                .expect("unparenthesized optional-chain delete short-circuits to dist/preload.js");
        assert_eq!(unparen_plan.preload_entry_path, "dist/preload.js");

        let paren_asar = build_two_preload_asar(
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            try { delete (absent?.foo)[prefs.preload = path.join(__dirname, "../ui/preload.js")]; } catch {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
        );
        assert!(matches!(
            build_antigravity_asar_patch_plan(&paren_asar, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // Paired assertion for grouped vs ungrouped optional-chain method call preserving `this`:
        // BOTH `(registry?.activate)?.()` AND `registry?.activate?.()` MUST refuse (NEVER pick `dist`),
        // while `(absent?.activate)?.(prefs.preload = ui)` on proven `null` base short-circuits to `dist`.
        for grouped_script in [
            r#"
            const registry = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (registry?.activate)?.();
            new BrowserWindow({ webPreferences: registry.current });
            "#,
            r#"
            const registry = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            registry?.activate?.();
            new BrowserWindow({ webPreferences: registry.current });
            "#,
            r#"
            const registry = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (registry?.activate)();
            new BrowserWindow({ webPreferences: registry.current });
            "#,
        ] {
            let asar = build_two_preload_asar(grouped_script);
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(&asar, &pack, BrandTitleMode::English),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "grouped/ungrouped this-mutating call must refuse:\n{grouped_script}"
            );
        }
        let null_grouped_asar = build_two_preload_asar(
            r#"
            const absent = null;
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (absent?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
        );
        let null_grouped_plan =
            build_antigravity_asar_patch_plan(&null_grouped_asar, &pack, BrandTitleMode::English)
                .expect("grouped optional call on proven null base short-circuits to dist");
        assert_eq!(null_grouped_plan.preload_entry_path, "dist/preload.js");

        // Paired assertion for getter-returned receiver calls (`(getReg()?.activate)?.()`,
        // hoisted before/after `const reg`, arrow factory `pick()()`, and opaque container fallback):
        // all MUST refuse (NEVER pick `dist`), while `(getNull()?.activate)?.(prefs.preload = ui)`
        // on a proven null-returning getter short-circuits cleanly to `dist/preload.js`!
        for getter_script in [
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return reg; }
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            function getReg() { return reg; }
            "#,
            r#"
            function getReg() { return reg; }
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            const pick = () => () => reg;
            (pick()()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            const map = new Map([["k", () => reg]]);
            (map.get("k")?.()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
        ] {
            let asar = build_two_preload_asar(getter_script);
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(&asar, &pack, BrandTitleMode::English),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "getter-returned receiver call must refuse:\n{getter_script}"
            );
        }
        let null_getter_asar = build_two_preload_asar(
            r#"
            function getNull() { return null; }
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (getNull()?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
        );
        let null_getter_plan =
            build_antigravity_asar_patch_plan(&null_getter_asar, &pack, BrandTitleMode::English)
                .expect("getter proven to return null short-circuits cleanly to dist");
        assert_eq!(null_getter_plan.preload_entry_path, "dist/preload.js");

        // Paired assertion for mutable object field returned by factory (`holder.value` starts
        // `null` at definition time, mutated to `reg` before call): planner MUST NEVER select
        // `dist/preload.js` (must either pick `ui/preload.js` or refuse with Ambiguous), whereas
        // an unmutated `holder.value = null` short-circuits cleanly to `dist/preload.js`!
        for mutable_field_script in [
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return holder.value; }
            holder.value = reg;
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() {
              const v = holder.value;
              return v;
            }
            holder.value = reg;
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            const inner = () => holder.value;
            const outer = () => inner();
            holder.value = reg;
            (outer()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            holder.value = reg;
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            function getReg() { return holder.value; }
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return holder.value; }
            Object.defineProperty(holder, "value", { value: reg });
            (getReg()?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return { value: holder.value }; }
            holder.value = reg;
            (getReg().value?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() { return [holder.value]; }
            holder.value = reg;
            (getReg()[0]?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() {
              const box = {};
              box.value = holder.value;
              return box;
            }
            holder.value = reg;
            (getReg().value?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() {
              const box = {};
              const alias = box;
              alias.value = holder.value;
              return box;
            }
            holder.value = reg;
            (getReg().value?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() {
              const box = { inner: {} };
              const alias = box.inner;
              alias.value = holder.value;
              return box;
            }
            holder.value = reg;
            (getReg().inner.value?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            const holder = { value: null };
            const reg = {
              current: { preload: path.join(__dirname, "./preload.js") },
              next: { preload: path.join(__dirname, "../ui/preload.js") },
              activate() { this.current = this.next; },
            };
            function getReg() {
              const box = {};
              const alias = box;
              Object.assign(alias, { value: holder.value });
              return box;
            }
            holder.value = reg;
            (getReg().value?.activate)?.();
            new BrowserWindow({ webPreferences: reg.current });
            "#,
            r#"
            function options(__dirname) {
              return { preload: __dirname + "/preload.js" };
            }
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
            "#,
            r#"
            function options(__dirname) {
              return { preload: `${__dirname}/preload.js` };
            }
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
            "#,
            r#"
            function options(__dirname) {
              return { preload: path.join(__dirname, "preload.js") };
            }
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
            "#,
            r#"
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
            function options(__dirname) {
              return { preload: __dirname + "/preload.js" };
            }
            "#,
            r#"
            function options(path) {
              return { preload: path.join(__dirname, "preload.js") };
            }
            const customPath = { join: () => path.join(__dirname, "../ui/preload.js") };
            new BrowserWindow({ webPreferences: options(customPath) });
            "#,
            r#"
            const uiPreload = path.join(__dirname, "../ui/preload.js");
            const p = path;
            function options() {
              return { preload: p.join(__dirname, "preload.js") };
            }
            p.join = () => uiPreload;
            new BrowserWindow({ webPreferences: options() });
            "#,
            r#"
            const uiPreload = path.join(__dirname, "../ui/preload.js");
            let p = path;
            function options() {
              return { preload: p.join(__dirname, "preload.js") };
            }
            p = { join: () => uiPreload };
            new BrowserWindow({ webPreferences: options() });
            "#,
            r#"
            const uiPreload = path.join(__dirname, "../ui/preload.js");
            const p = path;
            function options() {
              return { preload: p.join(__dirname, "preload.js") };
            }
            Object.defineProperty(p, "join", { value: () => uiPreload });
            new BrowserWindow({ webPreferences: options() });
            "#,
            r#"
            function options(base) {
              if (base) {
                var __dirname = base;
              }
              return { preload: __dirname + "/preload.js" };
            }
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
            "#,
            r#"
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
            function options(base) {
              if (base) {
                var __dirname = base;
              }
              return { preload: __dirname + "/preload.js" };
            }
            "#,
            r#"
            function options(base) {
              try {
                if (base) {
                  var __dirname = base;
                }
              } catch {}
              return { preload: __dirname + "/preload.js" };
            }
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
            "#,
        ] {
            let node_actual = run_node_preload(mutable_field_script);
            assert_eq!(
                node_actual,
                vec!["ui/preload.js".to_string()],
                "Node ground truth must load ui/preload.js for:\n{mutable_field_script}"
            );
            let asar = build_two_preload_asar(mutable_field_script);
            match build_antigravity_asar_patch_plan(&asar, &pack, BrandTitleMode::English) {
                Ok(plan) => assert_eq!(
                    plan.preload_entry_path, "ui/preload.js",
                    "mutable field getter / shadowed dirname must select ui/preload.js or refuse:\n{mutable_field_script}"
                ),
                Err(AntigravityError::AmbiguousPreloadEntrypoints(_)) => {}
                Err(other) => panic!("unexpected error {other:?} for:\n{mutable_field_script}"),
            }
        }
        let unshadowed_dirname_factory_script = r#"
            function options() {
              return { preload: __dirname + "/preload.js" };
            }
            new BrowserWindow({ webPreferences: options() });
        "#;
        assert_eq!(
            run_node_preload(unshadowed_dirname_factory_script),
            vec!["dist/preload.js".to_string()]
        );
        let unshadowed_dirname_asar = build_two_preload_asar(unshadowed_dirname_factory_script);
        let unshadowed_dirname_plan = build_antigravity_asar_patch_plan(
            &unshadowed_dirname_asar,
            &pack,
            BrandTitleMode::English,
        )
        .expect("unshadowed __dirname factory resolves cleanly to dist/preload.js");
        assert_eq!(
            unshadowed_dirname_plan.preload_entry_path,
            "dist/preload.js"
        );
        let untouched_path_alias_script = r#"
            const p = path;
            function options() {
              return { preload: p.join(__dirname, "preload.js") };
            }
            new BrowserWindow({ webPreferences: options() });
        "#;
        assert_eq!(
            run_node_preload(untouched_path_alias_script),
            vec!["dist/preload.js".to_string()]
        );
        let untouched_path_alias_asar = build_two_preload_asar(untouched_path_alias_script);
        let untouched_path_alias_plan = build_antigravity_asar_patch_plan(
            &untouched_path_alias_asar,
            &pack,
            BrandTitleMode::English,
        )
        .expect("untouched path alias factory resolves cleanly to dist/preload.js");
        assert_eq!(
            untouched_path_alias_plan.preload_entry_path,
            "dist/preload.js"
        );
        let block_scoped_let_dirname_script = r#"
            function options(base) {
              if (base) {
                let __dirname = base;
              }
              return { preload: __dirname + "/preload.js" };
            }
            new BrowserWindow({ webPreferences: options(path.join(__dirname, "../ui")) });
        "#;
        assert_eq!(
            run_node_preload(block_scoped_let_dirname_script),
            vec!["dist/preload.js".to_string()]
        );
        let block_scoped_let_dirname_asar = build_two_preload_asar(block_scoped_let_dirname_script);
        let block_scoped_let_dirname_plan = build_antigravity_asar_patch_plan(
            &block_scoped_let_dirname_asar,
            &pack,
            BrandTitleMode::English,
        )
        .expect("block-scoped let __dirname does not shadow outer __dirname and resolves to dist/preload.js");
        assert_eq!(
            block_scoped_let_dirname_plan.preload_entry_path,
            "dist/preload.js"
        );
        let unmutated_holder_asar = build_two_preload_asar(
            r#"
            const holder = { value: null };
            function getReg() { return holder.value; }
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (getReg()?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
        );
        let unmutated_holder_plan = build_antigravity_asar_patch_plan(
            &unmutated_holder_asar,
            &pack,
            BrandTitleMode::English,
        )
        .expect("unmutated null holder field short-circuits cleanly to dist");
        assert_eq!(unmutated_holder_plan.preload_entry_path, "dist/preload.js");

        let unmutated_wrapped_asar = build_two_preload_asar(
            r#"
            const holder = { value: null };
            function getReg() { return { value: holder.value }; }
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            (getReg().value?.activate)?.(prefs.preload = path.join(__dirname, "../ui/preload.js"));
            new BrowserWindow({ webPreferences: prefs });
            "#,
        );
        let unmutated_wrapped_plan = build_antigravity_asar_patch_plan(
            &unmutated_wrapped_asar,
            &pack,
            BrandTitleMode::English,
        )
        .expect("unmutated wrapped null field short-circuits cleanly to dist");
        assert_eq!(unmutated_wrapped_plan.preload_entry_path, "dist/preload.js");

        // 12. Single-helper vs real custom preload (`ui/renderer.cjs`), case mismatch (`UI/preload.js`),
        //     `path.resolve` CWD / absolute-reset / whitespace, `path.win32` alias mutation,
        //     default-parameter side effects, loop LHS writes, and `BrowserWindow` ctor identity.
        {
            let mut single_helper = AsarFixtureBuilder::new();
            single_helper
                .add_text(
                    "package.json",
                    r#"{"name":"antigravity","version":"1.5.0","main":"dist/main.js"}"#,
                )
                .add_text(
                    "dist/main.js",
                    r#"const path = require("node:path"); const { BrowserWindow } = require("electron"); new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/renderer.cjs") } });"#,
                )
                .add_text("telemetry/preload.js", "console.log('helper');")
                .add_text("ui/renderer.cjs", "console.log('real renderer preload');");
            let (bytes, _) = single_helper.build_bytes().unwrap();
            let plan = build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English)
                .expect("main.js pointing at ui/renderer.cjs must select ui/renderer.cjs");
            assert_eq!(plan.preload_entry_path, "ui/renderer.cjs");

            let mut case_mismatch = AsarFixtureBuilder::new();
            case_mismatch
                .add_text(
                    "package.json",
                    r#"{"name":"antigravity","version":"1.5.0","main":"dist/main.js"}"#,
                )
                .add_text(
                    "dist/main.js",
                    r#"const path = require("node:path"); const { BrowserWindow } = require("electron"); new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });"#,
                )
                .add_text("UI/preload.js", "console.log('upper UI');")
                .add_text("dist/preload.js", "console.log('dist');");
            let (bytes_case, _) = case_mismatch.build_bytes().unwrap();
            assert!(matches!(
                build_antigravity_asar_patch_plan(&bytes_case, &pack, BrandTitleMode::English),
                Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
            ));
        }

        // Positive controls that MUST resolve cleanly to their exact entrypoints:
        for (expected, pos_script) in [
            (
                "dist/preload.js",
                r#"new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "/preload.js") } });"#,
            ),
            (
                "dist/preload.js",
                r#"const p = require("node:path"); new BrowserWindow({ webPreferences: { preload: p.win32.join(__dirname, "preload.js") } });"#,
            ),
            (
                "ui/preload.js",
                r#"
                const dist = path.join(__dirname, "preload.js");
                const ui = path.join(__dirname, "../ui/preload.js");
                const fake = { BrowserWindow: class {} };
                new fake.BrowserWindow({ webPreferences: { preload: dist } });
                new BrowserWindow({ webPreferences: { preload: ui } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const dist = path.join(__dirname, "preload.js");
                const ui = path.join(__dirname, "../ui/preload.js");
                const RealBW = BrowserWindow;
                {
                  class BrowserWindow {}
                  new BrowserWindow({ webPreferences: { preload: dist } });
                }
                new RealBW({ webPreferences: { preload: ui } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const ui = path.join(__dirname, "../ui/preload.js");
                const Bound = BrowserWindow.bind(null);
                new Bound({ webPreferences: { preload: ui } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const ui = path.join(__dirname, "../ui/preload.js");
                class Child extends BrowserWindow {}
                new Child({ webPreferences: { preload: ui } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const ui = path.join(__dirname, "../ui/preload.js");
                Reflect.construct(BrowserWindow, [{ webPreferences: { preload: ui } }]);
                "#,
            ),
        ] {
            let asar = build_two_preload_asar(pos_script);
            let plan = build_antigravity_asar_patch_plan(&asar, &pack, BrandTitleMode::English)
                .unwrap_or_else(|e| panic!("expected {expected}, got {e:?}:\n{pos_script}"));
            assert_eq!(plan.preload_entry_path, expected, "script:\n{pos_script}");
        }

        // Negative / fail-closed cases that MUST refuse (`AmbiguousPreloadEntrypoints`):
        for neg_script in [
            r#"new BrowserWindow({ webPreferences: { preload: path.resolve("./preload.js") } });"#,
            r#"new BrowserWindow({ webPreferences: { preload: path.resolve(__dirname, "/preload.js") } });"#,
            r#"new BrowserWindow({ webPreferences: { preload: path.join(__dirname, " preload.js") } });"#,
            r#"new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "preload.js ") } });"#,
            r#"
            const p = require("node:path");
            const { win32 } = p;
            const ui = p.join(__dirname, "../ui/preload.js");
            win32.join = () => ui;
            new BrowserWindow({ webPreferences: { preload: p.join(__dirname, "preload.js") } });
            "#,
            r#"
            const p = require("node:path");
            const ui = p.join(__dirname, "../ui/preload.js");
            require("node:path").win32.join = () => ui;
            new BrowserWindow({ webPreferences: { preload: p.join(__dirname, "preload.js") } });
            "#,
            r#"
            const ui = path.join(__dirname, "../ui/preload.js");
            function options(require) { return { preload: require("node:path").join(__dirname, "preload.js") }; }
            new BrowserWindow({ webPreferences: options(() => ({ join: () => ui })) });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            const prefs = { preload: dist };
            function init(x = (prefs.preload = ui)) {}
            init();
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            const prefs = { preload: dist };
            const init = (x = (prefs.preload = ui)) => x;
            init();
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            const prefs = { preload: dist };
            init();
            new BrowserWindow({ webPreferences: prefs });
            function init(x = (prefs.preload = ui)) {}
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            const prefs = { preload: dist };
            for (prefs.preload of [ui]) {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            const prefs = { preload: dist };
            for ([prefs.preload] of [[ui]]) {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            const prefs = { preload: dist };
            for ({ name: prefs.preload } of [{ name: ui }]) {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const prefs = { preload: dist };
            for (prefs.preload in { a: 1 }) {}
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: { preload: dist } });
            const c = { W: BrowserWindow };
            new c.W({ webPreferences: { preload: ui } });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: { preload: dist } });
            const c = { W: BrowserWindow };
            const k = "W";
            new c[k]({ webPreferences: { preload: ui } });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: { preload: dist } });
            const Bound = BrowserWindow.bind(null, { webPreferences: { preload: ui } });
            new Bound();
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: { preload: dist } });
            class Child extends BrowserWindow {}
            new Child({ webPreferences: { preload: ui } });
            "#,
            r#"
            const dist = path.join(__dirname, "preload.js");
            const ui = path.join(__dirname, "../ui/preload.js");
            new BrowserWindow({ webPreferences: { preload: dist } });
            Reflect.construct(BrowserWindow, [{ webPreferences: { preload: ui } }]);
            "#,
        ] {
            let asar = build_two_preload_asar(neg_script);
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(&asar, &pack, BrandTitleMode::English),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "ambiguous/unsafe script must refuse:\n{neg_script}"
            );
        }
    }

    #[test]
    fn injected_preload_script_runs_in_real_node_dom_with_shadow_root_contenteditable_and_chat_exclusions(
    ) {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("antigravity", "1.4.0")
            .add_text("dist/preload.js", "/* orig preload */\n");
        let (orig_bytes, _) = builder.build_bytes().unwrap();
        let mut minimal_pack = pack.clone();
        minimal_pack.content_skip_selectors.clear();
        let plan =
            build_antigravity_asar_patch_plan(&orig_bytes, &minimal_pack, BrandTitleMode::English)
                .unwrap();
        let patched = asar_core::patch_asar_with_spec(orig_bytes, &plan.spec).unwrap();
        let parsed = parse_asar_bytes(patched.bytes).unwrap();
        let preload_js = parsed.read_entry_utf8("dist/preload.js").unwrap();

        let tmp = std::env::temp_dir().join(format!(
            "cca-ag-dom-node-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let script_path = tmp.join("run_dom_test.mjs");

        let harness = format!(
            r#"import assert from "node:assert/strict";

class MockNode {{
  constructor(nodeType, tagName = null, attrs = {{}}) {{
    this.nodeType = nodeType;
    this.tagName = tagName ? tagName.toUpperCase() : null;
    this.attrs = {{ ...attrs }};
    this.childNodes = [];
    this.parentNode = null;
    this.parentElement = null;
    this.shadowRoot = null;
    this.host = null;
    this.nodeValue = null;
  }}
  appendChild(child) {{
    child.parentNode = this;
    child.parentElement = this.nodeType === 1 ? this : null;
    this.childNodes.push(child);
    return child;
  }}
  getAttribute(name) {{
    return Object.prototype.hasOwnProperty.call(this.attrs, name) ? this.attrs[name] : null;
  }}
  setAttribute(name, val) {{
    this.attrs[name] = String(val);
  }}
  get isContentEditable() {{
    const ce = this.getAttribute("contenteditable");
    return ce !== null && String(ce).trim().toLowerCase() !== "false";
  }}
  getRootNode() {{
    let cur = this;
    while (cur.parentNode) cur = cur.parentNode;
    return cur;
  }}
  matchesSingle(sel) {{
    const s = sel.trim();
    if (!s || this.nodeType !== 1) return false;
    if (s.startsWith(".")) {{
      const cls = (this.getAttribute("class") || "").split(/\s+/);
      return cls.includes(s.slice(1));
    }}
    const attrEq = s.match(/^\[([a-zA-Z0-9_-]+)=['"]([^'"]*)['"]\]$/);
    if (attrEq) {{
      return this.getAttribute(attrEq[1]) === attrEq[2];
    }}
    const attrContains = s.match(/^\[([a-zA-Z0-9_-]+)\*=['"]([^'"]*)['"]\]$/);
    if (attrContains) {{
      const v = this.getAttribute(attrContains[1]);
      return v !== null && v.includes(attrContains[2]);
    }}
    const attrHas = s.match(/^\[([a-zA-Z0-9_-]+)\]$/);
    if (attrHas) {{
      return this.getAttribute(attrHas[1]) !== null;
    }}
    if (s === "[contenteditable]:not([contenteditable='false'])") {{
      const ce = this.getAttribute("contenteditable");
      return ce !== null && ce !== "false";
    }}
    return this.tagName === s.toUpperCase();
  }}
  matches(query) {{
    const selectors = query.split(",").map((x) => x.trim()).filter(Boolean);
    return selectors.some((sel) => this.matchesSingle(sel));
  }}
  closest(query) {{
    const selectors = query.split(",").map((x) => x.trim()).filter(Boolean);
    let cur = this;
    while (cur && cur.nodeType === 1) {{
      if (selectors.some((sel) => cur.matchesSingle(sel))) return cur;
      cur = cur.parentElement;
    }}
    return null;
  }}
  attachShadow() {{
    const sr = new MockNode(11);
    sr.host = this;
    this.shadowRoot = sr;
    return sr;
  }}
}}

function text(val) {{
  const n = new MockNode(3);
  n.nodeValue = val;
  return n;
}}

const root = new MockNode(1, "html");
const uiButton = root.appendChild(new MockNode(1, "button", {{ title: "Agent Manager", "aria-label": "Agent Manager" }}));
const uiText = uiButton.appendChild(text("Agent Manager"));
const fieldInput = root.appendChild(new MockNode(1, "input", {{ placeholder: "Settings" }}));
const settingsBtn = root.appendChild(new MockNode(1, "button"));
const settingsBtnText = settingsBtn.appendChild(text("Settings"));

const userStepTestId = root.appendChild(new MockNode(1, "div", {{ "data-testid": "user-input-step" }}));
const userStepTestIdText = userStepTestId.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const plannerTestId = root.appendChild(new MockNode(1, "div", {{ "data-testid": "planner-response-text" }}));
const plannerTestIdText = plannerTestId.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const userStepTag = root.appendChild(new MockNode(1, "user-input-step"));
const userStepTagText = userStepTag.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const userStepCls = root.appendChild(new MockNode(1, "div", {{ class: "user-input-step" }}));
const userStepClsText = userStepCls.appendChild(new MockNode(1, "span")).appendChild(text("Settings"));

const plannerTag = root.appendChild(new MockNode(1, "planner-response-text"));
const plannerTagText = plannerTag.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const plannerCls = root.appendChild(new MockNode(1, "div", {{ class: "planner-response-text" }}));
const plannerClsText = plannerCls.appendChild(new MockNode(1, "span")).appendChild(text("Settings"));

const uiHost = root.appendChild(new MockNode(1, "x-toolbar"));
const uiShadow = uiHost.attachShadow();
const shadowDirectText = uiShadow.appendChild(text("Agent Manager"));

const msgHost = root.appendChild(new MockNode(1, "x-msg", {{ "data-message-role": "assistant" }}));
const msgShadow = msgHost.attachShadow();
const msgShadowText = msgShadow.appendChild(text("Agent Manager"));

const ceEmpty = root.appendChild(new MockNode(1, "div", {{ contenteditable: "" }}));
const ceEmptyText = ceEmpty.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));

const cePlain = root.appendChild(new MockNode(1, "div", {{ contenteditable: "plaintext-only" }}));
const cePlainText = cePlain.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));

const roleTextbox = root.appendChild(new MockNode(1, "div", {{ role: "textbox" }}));
const roleTextboxText = roleTextbox.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));

const msgId = root.appendChild(new MockNode(1, "div", {{ "data-message-id": "m1" }}));
const msgIdText = msgId.appendChild(new MockNode(1, "p")).appendChild(text("Agent Manager"));

const chatMsg = root.appendChild(new MockNode(1, "div", {{ class: "chat-message prose" }}));
const chatMsgText = chatMsg.appendChild(new MockNode(1, "p")).appendChild(text("Agent Manager"));

const monaco = root.appendChild(new MockNode(1, "div", {{ class: "monaco-editor" }}));
const monacoText = monaco.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));
const skippedLateHost = monaco.appendChild(new MockNode(1, "div", {{ id: "skippedLateHost" }}));
const lateHost = root.appendChild(new MockNode(1, "div", {{ id: "lateHost" }}));

const brandSpan = root.appendChild(new MockNode(1, "span")).appendChild(text("Antigravity"));

const observers = [];
globalThis.MutationObserver = class MockMutationObserver {{
  constructor(cb) {{
    this.cb = cb;
    this.target = null;
    this.options = null;
    observers.push(this);
  }}
  observe(target, opts) {{
    this.target = target;
    this.options = opts;
  }}
}};
globalThis.Element = MockNode;
globalThis.window = globalThis;
globalThis.document = {{
  readyState: "complete",
  documentElement: root,
  createTreeWalker(start) {{
    const list = [];
    const walk = (n) => {{
      for (const c of n.childNodes) {{
        list.push(c);
        walk(c);
      }}
    }};
    walk(start);
    let idx = 0;
    return {{ nextNode: () => (idx < list.length ? list[idx++] : null) }};
  }},
}};

document.defaultView = {{
  crypto: globalThis.crypto,
  CSS: {{ registerProperty() {{}} }},
  CSSStyleSheet: class {{ replaceSync() {{}} }},
  getComputedStyle: () => ({{ width: "1px" }}),
}};
document.adoptedStyleSheets = [];
MockNode.prototype.adoptedStyleSheets = [];
document.createElement = (name) => {{
  const probe = new MockNode(1, name);
  probe.getClientRects = () => [{{}}];
  probe.style = {{ setProperty: (_, stamp) => {{ probe.stamp = stamp; }} }};
  return probe;
}};
globalThis.ResizeObserver = class {{ observe() {{}} disconnect() {{}} }};
MockNode.prototype.ownerDocument = document;
MockNode.prototype.removeChild = function(child) {{
  this.childNodes.splice(this.childNodes.indexOf(child), 1);
  child.parentNode = child.parentElement = null;
}};

{preload_js}

assert.equal(uiText.nodeValue, "智能体管理", "normal UI label should translate");
assert.equal(uiButton.getAttribute("title"), "智能体管理", "normal UI title attr should translate");
assert.equal(uiButton.getAttribute("aria-label"), "智能体管理", "normal UI aria-label attr should translate");
assert.equal(fieldInput.getAttribute("placeholder"), "Settings", "<input> placeholder must stay untouched");
assert.equal(settingsBtnText.nodeValue, "设置", "normal UI Settings button should translate");

// Verify MutationObserver registers attributeFilter on documentElement (and open ShadowRoot)
// and re-translates in-place attribute mutations on normal UI elements while preserving
// skipped elements (`<input>`, `[data-testid='user-input-step']`).
assert.ok(observers.length >= 1, "runtime must register a MutationObserver");
const rootObserver = observers.find((o) => o.target === root);
assert.ok(rootObserver, "runtime must observe documentElement");
for (const obs of observers) {{
  assert.equal(obs.options.attributes, true, "MutationObserver must observe attributes");
  for (const requiredAttr of [
    "title",
    "aria-label",
    "placeholder",
    "slot",
    "class",
    "role",
    "contenteditable",
    "data-message-role",
    "data-testid",
  ]) {{
    assert.ok(
      obs.options.attributeFilter.includes(requiredAttr),
      "MutationObserver attributeFilter must include " + requiredAttr,
    );
  }}
}}
uiButton.setAttribute("title", "Settings");
uiButton.setAttribute("aria-label", "Settings");
fieldInput.setAttribute("placeholder", "Agent Manager");
userStepTestId.setAttribute("title", "Settings");
rootObserver.cb([
  {{ type: "attributes", target: uiButton, attributeName: "title" }},
  {{ type: "attributes", target: uiButton, attributeName: "aria-label" }},
  {{ type: "attributes", target: fieldInput, attributeName: "placeholder" }},
  {{ type: "attributes", target: userStepTestId, attributeName: "title" }},
]);
assert.equal(uiButton.getAttribute("title"), "设置", "in-place title mutation must re-translate");
assert.equal(uiButton.getAttribute("aria-label"), "设置", "in-place aria-label mutation must re-translate");
assert.equal(fieldInput.getAttribute("placeholder"), "Agent Manager", "skipped <input> attribute mutation must stay untouched");
assert.equal(userStepTestId.getAttribute("title"), "Settings", "skipped user-input-step attribute mutation must stay untouched");
assert.equal(userStepTestIdText.nodeValue, "Settings", "[data-testid='user-input-step'] must NEVER translate user input");
assert.equal(plannerTestIdText.nodeValue, "Settings", "[data-testid='planner-response-text'] must NEVER translate assistant response");
assert.equal(userStepTagText.nodeValue, "Settings", "<user-input-step> must NEVER translate user input");
assert.equal(userStepClsText.nodeValue, "Settings", ".user-input-step must NEVER translate user input");
assert.equal(plannerTagText.nodeValue, "Settings", "<planner-response-text> must NEVER translate response");
assert.equal(plannerClsText.nodeValue, "Settings", ".planner-response-text must NEVER translate response");
assert.equal(shadowDirectText.nodeValue, "智能体管理", "direct Text child of open ShadowRoot should translate");
assert.equal(msgShadowText.nodeValue, "Agent Manager", "ShadowRoot under data-message-role host must stay untouched");
assert.equal(ceEmptyText.nodeValue, "Agent Manager", "contenteditable='' must stay untouched");
assert.equal(cePlainText.nodeValue, "Agent Manager", "contenteditable='plaintext-only' must stay untouched");
assert.equal(roleTextboxText.nodeValue, "Agent Manager", "role='textbox' must stay untouched");
assert.equal(msgIdText.nodeValue, "Agent Manager", "data-message-id must stay untouched");
assert.equal(chatMsgText.nodeValue, "Agent Manager", "chat-message/prose must stay untouched");
assert.equal(monacoText.nodeValue, "Agent Manager", "monaco-editor must stay untouched");
assert.equal(brandSpan.nodeValue, "Antigravity", "BrandTitleMode::English must preserve Antigravity");

// Simulate isolated-world main-world `attachShadow` AFTER preload boot (bypassing
// `Element.prototype.attachShadow` directly on already-mounted hosts): periodic
// open ShadowRoot discovery must translate normal UI hosts and skip `.monaco-editor`.
const lateShadow = new MockNode(11);
lateShadow.host = lateHost;
const lateShadowBtnText = lateShadow.appendChild(new MockNode(1, "button")).appendChild(text("Settings"));
lateHost.shadowRoot = lateShadow;

const skippedLateShadow = new MockNode(11);
skippedLateShadow.host = skippedLateHost;
const skippedLateShadowText = skippedLateShadow.appendChild(new MockNode(1, "button")).appendChild(text("Settings"));
skippedLateHost.shadowRoot = skippedLateShadow;

for (let i = 0; i < 60 && lateShadowBtnText.nodeValue !== "设置"; i++) {{
  await new Promise((r) => setTimeout(r, 25));
}}
assert.equal(
  lateShadowBtnText.nodeValue,
  "设置",
  "late open ShadowRoot attached outside preload world must be discovered and translated",
);
assert.equal(
  skippedLateShadowText.nodeValue,
  "Settings",
  "late open ShadowRoot under .monaco-editor must remain untouched",
);

// Composed-tree <slot> projection: a light-DOM child projected into a protected
// `[data-message-role='user']` slot must NOT translate, while a sibling projected into an
// unprotected UI slot MUST translate!
const slotHost = root.appendChild(new MockNode(1, "div"));
const slotShadow = new MockNode(11);
slotShadow.host = slotHost;
const userMsgSection = slotShadow.appendChild(new MockNode(1, "section", {{ "data-message-role": "user" }}));
const msgSlot = userMsgSection.appendChild(new MockNode(1, "slot", {{ name: "msg" }}));
const uiSlot = slotShadow.appendChild(new MockNode(1, "div", {{ role: "toolbar" }})).appendChild(new MockNode(1, "slot", {{ name: "ui" }}));
slotHost.shadowRoot = slotShadow;

const slottedUserEl = slotHost.appendChild(new MockNode(1, "span", {{ slot: "msg" }}));
slottedUserEl.assignedSlot = msgSlot;
const slottedUserText = slottedUserEl.appendChild(text("Settings"));
const slottedUiEl = slotHost.appendChild(new MockNode(1, "span", {{ slot: "ui" }}));
slottedUiEl.assignedSlot = uiSlot;
const slottedUiText = slottedUiEl.appendChild(text("Settings"));

// Host reparenting: moving an ALREADY-OBSERVED shadow host out of `.monaco-editor` into normal UI
// must immediately re-scan and translate its shadow contents!
const movingHost = skippedLateHost;
const movingIdx = monaco.childNodes.indexOf(movingHost);
if (movingIdx >= 0) monaco.childNodes.splice(movingIdx, 1);
root.appendChild(movingHost);
rootObserver.cb([{{ type: "childList", addedNodes: [slotHost, movingHost] }}]);

await new Promise((r) => setTimeout(r, 80));
assert.equal(
  slottedUserText.nodeValue,
  "Settings",
  "light-DOM node slotted into [data-message-role='user'] must stay untranslated",
);
assert.equal(
  slottedUiText.nodeValue,
  "设置",
  "light-DOM node slotted into unprotected UI slot must translate",
);
assert.equal(
  skippedLateShadowText.nodeValue,
  "设置",
  "reparenting an already-observed shadow host out of .monaco-editor into normal UI must translate",
);
console.log("ANTIGRAVITY_DOM_RUNTIME_OK");
"#
        );

        std::fs::write(&script_path, harness).unwrap();
        let out = std::process::Command::new("node")
            .arg(&script_path)
            .output()
            .expect("node executable must be available for Antigravity DOM runtime test");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "Node.js Antigravity DOM runtime check failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("ANTIGRAVITY_DOM_RUNTIME_OK"));
    }

    #[test]
    fn invalid_or_unsupported_external_skip_selector_cannot_disable_builtin_message_protection() {
        let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let mut broken_pack = pack.clone();
        broken_pack.content_skip_selectors.push("div[broken".into());
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("antigravity", "1.4.1")
            .add_text("dist/preload.js", "/* orig preload */\n");
        let (orig_bytes, _) = builder.build_bytes().unwrap();
        let err =
            build_antigravity_asar_patch_plan(&orig_bytes, &broken_pack, BrandTitleMode::English)
                .unwrap_err();
        assert!(
            matches!(err, AntigravityError::InvalidPack(_)),
            "malformed external CSS selector must fail pack lint, got: {err:?}"
        );

        pack.content_skip_selectors.push("div[broken".into());
        pack.content_skip_selectors
            .push(":cca-unsupported-pseudo(div)".into());
        pack.content_skip_selectors.push(".custom-user-note".into());
        let (runtime_js, _, _) =
            render_antigravity_i18n_runtime(&pack, BrandTitleMode::English).unwrap();
        assert!(
            !runtime_js.contains("div[broken"),
            "malformed selector must be filtered out before JS codegen"
        );
        assert!(
            runtime_js.contains(":cca-unsupported-pseudo(div)"),
            "browser-unsupported pseudo selector must reach JS runtime to prove runtime DOM isolation"
        );

        let tmp = std::env::temp_dir().join(format!(
            "cca-ag-bad-sel-node-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let script_path = tmp.join("run_bad_sel_test.mjs");

        let harness = format!(
            r#"import assert from "node:assert/strict";

class MockNode {{
  constructor(nodeType, tagName = null, attrs = {{}}) {{
    this.nodeType = nodeType;
    this.tagName = tagName ? tagName.toUpperCase() : null;
    this.attrs = {{ ...attrs }};
    this.childNodes = [];
    this.parentNode = null;
    this.parentElement = null;
    this.nodeValue = null;
  }}
  appendChild(child) {{
    child.parentNode = this;
    child.parentElement = this.nodeType === 1 ? this : null;
    this.childNodes.push(child);
    return child;
  }}
  getAttribute(name) {{
    return Object.prototype.hasOwnProperty.call(this.attrs, name) ? this.attrs[name] : null;
  }}
  setAttribute(name, val) {{
    this.attrs[name] = String(val);
  }}
  get isContentEditable() {{
    const ce = this.getAttribute("contenteditable");
    return ce !== null && String(ce).trim().toLowerCase() !== "false";
  }}
  getRootNode() {{
    let cur = this;
    while (cur.parentNode) cur = cur.parentNode;
    return cur;
  }}
  matchesSingle(sel) {{
    const s = sel.trim();
    if (!s) throw new SyntaxError("Empty selector");
    if (s.includes("cca-unsupported-pseudo") || s.includes("[broken")) {{
      throw new SyntaxError("Failed to execute selector: " + s);
    }}
    if (this.nodeType !== 1) return false;
    if (s.startsWith(".")) {{
      const cls = (this.getAttribute("class") || "").split(/\s+/);
      return cls.includes(s.slice(1));
    }}
    const attrEq = s.match(/^\[([a-zA-Z0-9_-]+)=['"]([^'"]*)['"]\]$/);
    if (attrEq) return this.getAttribute(attrEq[1]) === attrEq[2];
    const attrContains = s.match(/^\[([a-zA-Z0-9_-]+)\*=['"]([^'"]*)['"]\]$/);
    if (attrContains) {{
      const v = this.getAttribute(attrContains[1]);
      return v !== null && v.includes(attrContains[2]);
    }}
    const attrHas = s.match(/^\[([a-zA-Z0-9_-]+)\]$/);
    if (attrHas) return this.getAttribute(attrHas[1]) !== null;
    if (s === "[contenteditable]:not([contenteditable='false'])") {{
      const ce = this.getAttribute("contenteditable");
      return ce !== null && ce !== "false";
    }}
    return this.tagName === s.toUpperCase();
  }}
  matches(query) {{
    const selectors = query.split(",").map((x) => x.trim());
    let hit = false;
    for (const sel of selectors) {{
      if (this.matchesSingle(sel)) hit = true;
    }}
    return hit;
  }}
  matches(query) {{
    const selectors = query.split(",").map((x) => x.trim()).filter(Boolean);
    return selectors.some((sel) => this.matchesSingle(sel));
  }}
  closest(query) {{
    const selectors = query.split(",").map((x) => x.trim());
    for (const sel of selectors) {{
      this.matchesSingle(sel);
    }}
    let cur = this;
    while (cur && cur.nodeType === 1) {{
      if (selectors.some((sel) => cur.matchesSingle(sel))) return cur;
      cur = cur.parentElement;
    }}
    return null;
  }}
}}

function text(val) {{
  const n = new MockNode(3);
  n.nodeValue = val;
  return n;
}}

const root = new MockNode(1, "html");
const uiBtnText = root.appendChild(new MockNode(1, "button")).appendChild(text("Settings"));
const userStepText = root
  .appendChild(new MockNode(1, "div", {{ "data-testid": "user-input-step" }}))
  .appendChild(new MockNode(1, "p"))
  .appendChild(text("Settings"));
const plannerText = root
  .appendChild(new MockNode(1, "div", {{ "data-testid": "planner-response-text" }}))
  .appendChild(new MockNode(1, "p"))
  .appendChild(text("Settings"));
const customSkipText = root
  .appendChild(new MockNode(1, "div", {{ class: "custom-user-note" }}))
  .appendChild(new MockNode(1, "span"))
  .appendChild(text("Settings"));

globalThis.Element = MockNode;
globalThis.window = globalThis;
globalThis.document = {{
  readyState: "complete",
  documentElement: root,
  createTreeWalker(start) {{
    const list = [];
    const walk = (n) => {{
      for (const c of n.childNodes) {{
        list.push(c);
        walk(c);
      }}
    }};
    walk(start);
    let idx = 0;
    return {{ nextNode: () => (idx < list.length ? list[idx++] : null) }};
  }},
}};

{runtime_js}

assert.equal(uiBtnText.nodeValue, "设置", "normal UI button must still translate");
assert.equal(userStepText.nodeValue, "Settings", "mandatory [data-testid='user-input-step'] must NEVER be disabled by bad external selector");
assert.equal(plannerText.nodeValue, "Settings", "mandatory [data-testid='planner-response-text'] must NEVER be disabled by bad external selector");
assert.equal(customSkipText.nodeValue, "Settings", "valid external selector must still work alongside an unsupported external selector");
console.log("ANTIGRAVITY_BAD_SELECTOR_ISOLATION_OK");
"#
        );

        std::fs::write(&script_path, harness).unwrap();
        let out = std::process::Command::new("node")
            .arg(&script_path)
            .output()
            .expect("node executable must be available");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "Node.js selector isolation check failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("ANTIGRAVITY_BAD_SELECTOR_ISOLATION_OK")
        );
    }

    #[test]
    fn preload_resolver_handles_multimodule_dir_main_subclasses_reflect_dormant_defaults_and_posix()
    {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();

        let build_pkg_asar = |files: &[(&str, &str)]| -> Vec<u8> {
            let mut b = AsarFixtureBuilder::new();
            for &(path, body) in files {
                b.add_text(path, body);
            }
            b.build_bytes().unwrap().0
        };

        // 1. Multi-module CJS / ESM second window MUST fail closed (never pick only the first file).
        for (name, files) in [
            (
                "two_modules_cjs",
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#),
                    (
                        "dist/main.js",
                        r#"const path=require('node:path');const {BrowserWindow}=require('electron');new BrowserWindow({webPreferences:{preload:path.join(__dirname,'preload.js')}});require('./second.js');"#,
                    ),
                    (
                        "dist/second.js",
                        r#"const path=require('node:path');const {BrowserWindow}=require('electron');new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../ui/preload.js')}}); "#,
                    ),
                    ("dist/preload.js", "/* dist */"),
                    ("ui/preload.js", "/* ui */"),
                ],
            ),
            (
                "import_first_esm",
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#),
                    (
                        "dist/main.mjs",
                        r#"import './second.mjs';import path from 'node:path';import {BrowserWindow} from 'electron';new BrowserWindow({webPreferences:{preload:path.join(__dirname,'preload.js')}});"#,
                    ),
                    (
                        "dist/second.mjs",
                        r#"import path from 'node:path';import {BrowserWindow} from 'electron';new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../ui/preload.js')}});"#,
                    ),
                    ("dist/preload.js", "/* dist */"),
                    ("ui/preload.js", "/* ui */"),
                ],
            ),
            (
                "named_export_called",
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#),
                    (
                        "dist/main.mjs",
                        r#"import {openSecond} from './second.mjs';import path from 'node:path';import {BrowserWindow} from 'electron';new BrowserWindow({webPreferences:{preload:path.join(__dirname,'preload.js')}});openSecond();"#,
                    ),
                    (
                        "dist/second.mjs",
                        r#"import path from 'node:path';import {BrowserWindow} from 'electron';export function openSecond(){new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../ui/preload.js')}});}"#,
                    ),
                    ("dist/preload.js", "/* dist */"),
                    ("ui/preload.js", "/* ui */"),
                ],
            ),
        ] {
            let bytes = build_pkg_asar(&files);
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "multi-module case '{name}' must fail closed"
            );
        }

        // 2. Directory package.json "main": root `main: "boot"` follows Node `LOAD_INDEX`
        //    (`boot/index.js`, NOT nested `boot/package.json`), whereas `require('./boot')` inside
        //    a module follows `LOAD_AS_DIRECTORY` (honoring `boot/package.json`).
        let dir_main_bytes = build_pkg_asar(&[
            ("package.json", r#"{"main":"boot"}"#),
            ("boot/package.json", r#"{"main":"real.cjs"}"#),
            (
                "boot/index.js",
                r#"const path=require('node:path');const {BrowserWindow}=require('electron');new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../dist/preload.js')}});"#,
            ),
            (
                "boot/real.cjs",
                r#"const path=require('node:path');const {BrowserWindow}=require('electron');new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../ui/preload.js')}});"#,
            ),
            ("dist/preload.js", "/* dist */"),
            ("ui/preload.js", "/* ui */"),
        ]);
        let dir_main_plan =
            build_antigravity_asar_patch_plan(&dir_main_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(dir_main_plan.preload_entry_path, "dist/preload.js");

        let explicit_dir_bytes = build_pkg_asar(&[
            ("package.json", r#"{"main":"boot/entry.js"}"#),
            ("boot/entry.js", r#"require('./sub');"#),
            ("boot/sub/package.json", r#"{"main":"real.cjs"}"#),
            (
                "boot/sub/real.cjs",
                r#"const path=require('node:path');const {BrowserWindow}=require('electron');new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../../ui/preload.js')}});"#,
            ),
            ("dist/preload.js", "/* dist */"),
            ("ui/preload.js", "/* ui */"),
        ]);
        let explicit_dir_plan =
            build_antigravity_asar_patch_plan(&explicit_dir_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(explicit_dir_plan.preload_entry_path, "ui/preload.js");

        // 3. Dormant uncalled factory refuses; called factory resolves to `ui/preload.js`.
        let dormant_bytes = build_two_preload_asar(
            r#"
            const path = require('node:path');
            const { BrowserWindow } = require('electron');
            function make() {
              return new BrowserWindow({ webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } });
            }
            module.exports = { make };
            "#,
        );
        assert!(matches!(
            build_antigravity_asar_patch_plan(&dormant_bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        let dormant_called_bytes = build_two_preload_asar(
            r#"
            const path = require('node:path');
            const { BrowserWindow } = require('electron');
            function make() {
              return new BrowserWindow({ webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } });
            }
            make();
            "#,
        );
        let dormant_called_plan = build_antigravity_asar_patch_plan(
            &dormant_called_bytes,
            &pack,
            BrandTitleMode::English,
        )
        .unwrap();
        assert_eq!(dormant_called_plan.preload_entry_path, "ui/preload.js");

        // 4. BrowserWindow subclass overrides/passthrough/bound + Reflect.construct + class computed
        //    keys + static class oracle + lazy default params + empty loop + path.posix backslash.
        for (name, expected, script) in [
            (
                "extends_ctor_overrides",
                Some("ui/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                class Sub extends BrowserWindow {
                  constructor(opts) {
                    super({ ...opts, webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } });
                  }
                }
                new Sub({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });
                "#,
            ),
            (
                "extends_ctor_passthrough",
                Some("dist/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                class Sub extends BrowserWindow {
                  constructor(opts) { super(opts); }
                }
                new Sub({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });
                "#,
            ),
            (
                "extends_ctor_uses_second",
                Some("ui/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                class Sub extends BrowserWindow {
                  constructor(a, b) { super(b); }
                }
                new Sub(
                  { webPreferences: { preload: path.join(__dirname, 'preload.js') } },
                  { webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } }
                );
                "#,
            ),
            (
                "extends_implicit_super_two_windows",
                None,
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                class Sub extends BrowserWindow {}
                new Sub({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } });
                "#,
            ),
            (
                "extends_bound_refuses",
                None,
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                const Bound = BrowserWindow.bind(null, { webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } });
                class Sub extends Bound {}
                new Sub({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });
                "#,
            ),
            (
                "reflect_alias_two_windows",
                None,
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                const mk = Reflect.construct;
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });
                mk(BrowserWindow, [{ webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } }]);
                "#,
            ),
            (
                "reflect_three_args_control",
                Some("ui/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                class Sub extends BrowserWindow {}
                Reflect.construct(BrowserWindow, [{ webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } }], Sub);
                "#,
            ),
            (
                "computed_class_key_side_effect_resolves_exact_ui",
                Some("ui/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                let target = path.join(__dirname, 'preload.js');
                class Box { [((target = path.join(__dirname, '../ui/preload.js')), 'm')]() {} }
                new BrowserWindow({ webPreferences: { preload: target } });
                "#,
            ),
            (
                "computed_class_key_unknown_mutation_refuses",
                None,
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                const cfg = { webPreferences: { preload: path.join(__dirname, 'preload.js') } };
                class Box { [mutateExternally(cfg)]() {} }
                new BrowserWindow(cfg);
                "#,
            ),
            (
                "static_class_oracle_two_windows",
                None,
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                class UI {
                  static open() {
                    new BrowserWindow({ webPreferences: { preload: path.join(__dirname, '../ui/preload.js') } });
                  }
                }
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });
                UI.open();
                "#,
            ),
            (
                "explicit_defined_arg_skips_default_mutation",
                Some("dist/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                let target = path.join(__dirname, 'preload.js');
                function init(v = (target = path.join(__dirname, '../ui/preload.js'))) { return v; }
                init(0);
                new BrowserWindow({ webPreferences: { preload: target } });
                "#,
            ),
            (
                "dead_instance_field_and_empty_loop_keep_dist",
                Some("dist/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                let target = path.join(__dirname, 'preload.js');
                class Unused { x = (target = path.join(__dirname, '../ui/preload.js')); }
                for (const x of []) { target = path.join(__dirname, '../ui/preload.js'); }
                new BrowserWindow({ webPreferences: { preload: target } });
                "#,
            ),
            (
                "path_posix_backslash_fails_closed",
                None,
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                new BrowserWindow({ webPreferences: { preload: path.posix.join(__dirname, '..\\ui\\preload.js') } });
                "#,
            ),
            (
                "path_posix_forward_slash_resolves",
                Some("ui/preload.js"),
                r#"
                const path = require('node:path');
                const { BrowserWindow } = require('electron');
                new BrowserWindow({ webPreferences: { preload: path.posix.join(__dirname, '../ui/preload.js') } });
                "#,
            ),
        ] {
            let bytes = build_two_preload_asar(script);
            let res = build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English);
            match expected {
                Some(exp) => {
                    let plan = res.unwrap_or_else(|e| {
                        panic!("case '{name}' expected '{exp}', got error {e:?}")
                    });
                    assert_eq!(plan.preload_entry_path, exp, "case '{name}' mismatch");
                }
                None => {
                    assert!(
                        matches!(res, Err(AntigravityError::AmbiguousPreloadEntrypoints(_))),
                        "case '{name}' must fail closed, got {res:?}"
                    );
                }
            }
        }

        // 5. Round 8 multi-module & CFG regressions: module cache reachability after dormant
        //    references, `module.require` / aliased `require` / `node_modules/` packages / ESM
        //    re-exports / dynamic `import()`, live ESM bindings & CJS default/namespace interop,
        //    subclass constructor CFG (`for..of`/`try`/`sequence`/`switch`/default args), and
        //    unexecuted defaults / class fields / static getters / post-return / `if(false)` / `while(false)`.
        let start = "const {BrowserWindow}=require('electron');const path=require('node:path');const D={webPreferences:{preload:path.join(__dirname,'preload.js')}},U={webPreferences:{preload:path.join(__dirname,'../ui/preload.js')}};";
        let sec = "const {BrowserWindow}=require('electron');const path=require('node:path');new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../ui/preload.js')}});";
        let cfg_cjs = format!("{start}module.exports={{D,U}};");
        let ec = "import {BrowserWindow} from 'electron';import c from './cfg.cjs';";

        type GraphCase<'a> = (&'a str, Option<&'a str>, Vec<(&'a str, String)>);
        let r8_cases: Vec<GraphCase<'_>> = vec![
            (
                "loaded_after_dormant_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function dormant(){{require('./secondary')}}new BrowserWindow(D);require('./secondary');")),
                    ("dist/secondary.js", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "loaded_only_dormant_resolves_dist",
                Some("dist/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function dormant(){{require('./secondary')}}new BrowserWindow(D);")),
                    ("dist/secondary.js", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "transitive_cache_after_dormant_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function dormant(){{require('./bridge')}}new BrowserWindow(D);require('./secondary.cjs');")),
                    ("dist/bridge.js", "require('./secondary.cjs');".into()),
                    ("dist/secondary.cjs", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "module_require_aliased_and_package_plugin_refuse",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}new BrowserWindow(D);module.require('./secondary');")),
                    ("dist/secondary.js", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "aliased_require_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}new BrowserWindow(D);const load=require;load('./secondary');")),
                    ("dist/secondary.js", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "package_plugin_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}new BrowserWindow(D);require('plugin');")),
                    ("node_modules/plugin/index.js", "const {BrowserWindow}=require('electron');const path=require('node:path');new BrowserWindow({webPreferences:{preload:path.join(__dirname,'../../ui/preload.js')}});".into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "esm_reexport_star_effect_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#.into()),
                    ("dist/main.mjs", format!("{ec}import './barrel.mjs';new BrowserWindow(c.D);")),
                    ("dist/barrel.mjs", "export * from './secondary.cjs';".into()),
                    ("dist/cfg.cjs", cfg_cjs.clone()),
                    ("dist/secondary.cjs", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "esm_named_reexport_effect_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#.into()),
                    ("dist/main.mjs", format!("{ec}import './barrel.mjs';new BrowserWindow(c.D);")),
                    ("dist/barrel.mjs", "export {default} from './secondary.cjs';".into()),
                    ("dist/cfg.cjs", cfg_cjs.clone()),
                    ("dist/secondary.cjs", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "dynamic_import_complete_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}new BrowserWindow(D);module.exports.task=import('./secondary.cjs');")),
                    ("dist/secondary.cjs", sec.into()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "esm_live_export_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#.into()),
                    ("dist/main.mjs", format!("{ec}import {{cfg,swap}} from './state.mjs';swap();new BrowserWindow(cfg);")),
                    ("dist/state.mjs", "import c from './cfg.cjs';export let cfg=c.D;export function swap(){cfg=c.U}".into()),
                    ("dist/cfg.cjs", cfg_cjs.clone()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "esm_named_namespace_live_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#.into()),
                    ("dist/main.mjs", format!("{ec}import * as ns from './state.mjs';ns.swap();new BrowserWindow(ns.cfg);")),
                    ("dist/state.mjs", "import c from './cfg.cjs';export let cfg=c.D;export function swap(){cfg=c.U}".into()),
                    ("dist/cfg.cjs", cfg_cjs.clone()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "esm_default_cjs_with_own_default_resolves_ui",
                Some("ui/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#.into()),
                    ("dist/main.mjs", format!("{ec}import opts from './nested.cjs';new BrowserWindow(opts);")),
                    ("dist/nested.cjs", format!("{start}module.exports={{...U,default:D}};")),
                    ("dist/cfg.cjs", cfg_cjs.clone()),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "esm_namespace_cjs_with_own_default_resolves_ui",
                Some("ui/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.mjs"}"#.into()),
                    ("dist/main.mjs", format!("{ec}import * as ns from './nested.cjs';new BrowserWindow(ns.default);")),
                    ("dist/nested.cjs", format!("{start}module.exports={{...U,default:D}};")),
                    ("dist/cfg.cjs", cfg_cjs),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "ctor_loop_try_sequence_switch_super_alt_all_refuse",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class W extends BrowserWindow{{constructor(v){{for(const x of [U])v=x;super(v)}}}}new W(D);")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "ctor_try_assign_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class W extends BrowserWindow{{constructor(v){{try{{v=U}}finally{{}}super(v)}}}}new W(D);")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "ctor_sequence_assign_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class W extends BrowserWindow{{constructor(v){{(v=U,0);super(v)}}}}new W(D);")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "ctor_switch_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class W extends BrowserWindow{{constructor(v){{switch(v){{case D:super(U);return;}}super(D)}}}}new W(D);")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "super_alternative_in_loop_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class W extends BrowserWindow{{constructor(v){{if(v===D){{for(const a of [U]){{super(a);return}}}}super(v)}}}}new W(D);")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "ctor_with_default_resolves_ui",
                Some("ui/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class W extends BrowserWindow{{constructor(v=U){{super(v)}}}}new W();")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "default_constructor_no_window_resolves_dist",
                Some("dist/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class W extends BrowserWindow{{constructor(x=new BrowserWindow(U)){{super(D)}}}}new W(1);")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "default_win_called_refuses_zero_windows",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function init(x=new BrowserWindow(U)){{}}init(0);")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "default_win_only_resolves_ui",
                Some("ui/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function init(x=new BrowserWindow(U)){{}}init();")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "param_destructure_default_called_refuses_zero_windows",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function init({{x=new BrowserWindow(U)}}){{}}init({{x:0}});")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "dead_field_win_refuses_vs_called_resolves_ui",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class Unused{{field=new BrowserWindow(U)}}")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "dead_field_win_called_resolves_ui",
                Some("ui/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class Widget{{field=new BrowserWindow(U)}}new Widget();")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "dead_static_getter_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class Toolbar{{static get unused(){{new BrowserWindow(U)}}}}")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "dead_static_getter_called_resolves_ui",
                Some("ui/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}class Toolbar{{static get run(){{new BrowserWindow(U)}}}}void Toolbar.run;")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "early_return_only_refuses",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function boot(){{return;new BrowserWindow(U)}}boot();")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "uncalled_after_return_resolves_dist",
                Some("dist/preload.js"),
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}function boot(){{new BrowserWindow(D);return;new BrowserWindow(U)}}boot();")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
            (
                "unused_top_if_and_while_false_refuse",
                None,
                vec![
                    ("package.json", r#"{"main":"dist/main.js"}"#.into()),
                    ("dist/main.js", format!("{start}if(false){{new BrowserWindow(U)}}while(false){{new BrowserWindow(U)}}")),
                    ("dist/preload.js", String::new()),
                    ("ui/preload.js", String::new()),
                ],
            ),
        ];
        for (name, expected, files) in r8_cases {
            let refs: Vec<(&str, &str)> = files.iter().map(|(p, s)| (*p, s.as_str())).collect();
            let bytes = build_pkg_asar(&refs);
            let res = build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English);
            match expected {
                Some(exp) => {
                    let plan = res.unwrap_or_else(|e| {
                        panic!("r8 case '{name}' expected '{exp}', got error {e:?}")
                    });
                    assert_eq!(plan.preload_entry_path, exp, "r8 case '{name}' mismatch");
                }
                None => {
                    assert!(
                        matches!(res, Err(AntigravityError::AmbiguousPreloadEntrypoints(_))),
                        "r8 case '{name}' must fail closed, got {res:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn r9_preload_resolver_differential_matches_node_across_module_cache_loaders_globals_and_zero_windows(
    ) {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let start = "const {BrowserWindow}=require('electron');const path=require('node:path');const D={webPreferences:{preload:path.join(__dirname,'preload.js')}},U={webPreferences:{preload:path.join(__dirname,'../ui/preload.js')}};";
        let ec = "import {BrowserWindow} from 'electron';import c from './cfg.cjs';";
        let mock_electron =
            "exports.BrowserWindow=class MockWindow{constructor(o){global.__qaRecord(o)}}";
        let cfg_cjs = format!("{start}module.exports={{D,U}};");
        let sec_cjs = format!("{start}new BrowserWindow(U);");

        let run_node_oracle = |files: &[(&str, String)], is_esm_main: bool| -> Vec<String> {
            let tmp = std::env::temp_dir().join(format!(
                "cca_ag_r9_diff_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&tmp).unwrap();
            for (rel, body) in files {
                let p = tmp.join(rel);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&p, body).unwrap();
            }
            let runner = if is_esm_main {
                r#"const fs=require('node:fs'),p=require('node:path'),{pathToFileURL}=require('node:url');
(async()=>{
  const root=fs.realpathSync(process.argv[1]);
  const seen=[];
  global.__qaRecord=o=>seen.push(p.relative(root,o.webPreferences.preload).split(p.sep).join('/'));
  const pkg=JSON.parse(fs.readFileSync(p.join(root,'package.json'),'utf8'));
  const mod=await import(pathToFileURL(p.join(root,pkg.main)).href);
  if(mod.task)await mod.task;
  console.log(JSON.stringify(seen));
})().catch(e=>{console.error(e);process.exit(1)});"#
            } else {
                r#"const fs=require('node:fs'),p=require('node:path');
(async()=>{
  const root=fs.realpathSync(process.argv[1]);
  const seen=[];
  global.__qaRecord=o=>seen.push(p.relative(root,o.webPreferences.preload).split(p.sep).join('/'));
  const mod=require(root);
  if(mod.task)await mod.task;
  console.log(JSON.stringify(seen));
})().catch(e=>{console.error(e);process.exit(1)});"#
            };
            let out = std::process::Command::new("node")
                .args(["-e", runner])
                .arg(&tmp)
                .output()
                .expect("node must be available");
            let _ = std::fs::remove_dir_all(&tmp);
            assert!(
                out.status.success(),
                "node oracle failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse oracle window list")
        };

        // Helper to assemble a complete archive fixture with mock electron + cfg.cjs + both preloads.
        let make_case = |main_ext: &str,
                         main_src: String,
                         extra: Vec<(&'static str, String)>|
         -> Vec<(&'static str, String)> {
            let main_path = if main_ext == "mjs" {
                "dist/main.mjs"
            } else {
                "dist/main.js"
            };
            let mut v = vec![
                ("node_modules/electron/index.js", mock_electron.to_owned()),
                ("dist/cfg.cjs", cfg_cjs.clone()),
                ("dist/preload.js", String::new()),
                ("ui/preload.js", String::new()),
                ("package.json", format!(r#"{{"main":"{main_path}"}}"#)),
                (main_path, main_src),
            ];
            for (k, val) in extra {
                if let Some(pos) = v.iter().position(|(p, _)| *p == k) {
                    v[pos].1 = val;
                } else {
                    v.push((k, val));
                }
            }
            v
        };

        #[derive(Clone, Copy, Debug)]
        enum ExpectedPreload {
            Unique(&'static str),
            RefuseZeroWindows,
            RefuseMultipleWindows,
        }

        type PreloadCase = (
            &'static str,
            bool,
            ExpectedPreload,
            Vec<(&'static str, String)>,
        );
        let mut cases: Vec<PreloadCase> = vec![
            // Group A: unified module resolver (exports declaration order, root conditions, #imports, self-ref, ESM %20)
            (
                "conditional_default_first_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(require('flags'));"),
                    vec![
                        (
                            "node_modules/flags/package.json",
                            r#"{"main":"./base.cjs","exports":{".":{"default":"./ui.cjs","require":"./base.cjs"}}}"#.into(),
                        ),
                        (
                            "node_modules/flags/base.cjs",
                            "module.exports=require('../../dist/cfg.cjs').D;".into(),
                        ),
                        (
                            "node_modules/flags/ui.cjs",
                            "module.exports=require('../../dist/cfg.cjs').U;".into(),
                        ),
                    ],
                ),
            ),
            (
                "percent_encoded_esm_selects_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    format!("{ec}import opts from './cfg%20one.mjs';new BrowserWindow(opts);"),
                    vec![
                        (
                            "dist/cfg one.mjs",
                            "import c from './cfg.cjs';export default c.U;".into(),
                        ),
                        (
                            "dist/cfg%20one.mjs",
                            "import c from './cfg.cjs';export default c.D;".into(),
                        ),
                    ],
                ),
            ),
            (
                "pkg_imports_and_self_refuse_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);require('#side');"),
                    vec![
                        (
                            "package.json",
                            r##"{"main":"dist/main.js","imports":{"#side":"./dist/secondary.cjs"}}"##.into(),
                        ),
                        ("dist/secondary.cjs", sec_cjs.clone()),
                    ],
                ),
            ),
            (
                "pkg_self_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);require('self/other');"),
                    vec![
                        (
                            "package.json",
                            r#"{"main":"dist/main.js","name":"self","exports":{"./other":"./dist/secondary.cjs"}}"#.into(),
                        ),
                        ("dist/secondary.cjs", sec_cjs.clone()),
                    ],
                ),
            ),
            // Group B: live require.cache / Module._cache mutation, delete reload, ESM query identity
            (
                "cache_replace_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}require('./cache.cjs');require.cache[require.resolve('./cache.cjs')].exports=U;new BrowserWindow(require('./cache.cjs'));"),
                    vec![("dist/cache.cjs", format!("{start}module.exports=D;"))],
                ),
            ),
            (
                "cache_module_api_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}const Module=require('node:module');require('./cache.cjs');Module._cache[require.resolve('./cache.cjs')].exports=U;new BrowserWindow(require('./cache.cjs'));"),
                    vec![("dist/cache.cjs", format!("{start}module.exports=D;"))],
                ),
            ),
            (
                "cache_reload_control_selects_dist",
                false,
                ExpectedPreload::Unique("dist/preload.js"),
                make_case(
                    "js",
                    format!("{start}const s=require('./store.cjs');new BrowserWindow(require('./reader.cjs'));s.current=U;new BrowserWindow(require('./reader.cjs'));"),
                    vec![
                        ("dist/store.cjs", format!("{start}module.exports={{current:D}};")),
                        ("dist/reader.cjs", "module.exports=require('./store.cjs').current;".into()),
                    ],
                ),
            ),
            (
                "cache_reload_delete_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}const s=require('./store.cjs');new BrowserWindow(require('./reader.cjs'));s.current=U;delete require.cache[require.resolve('./reader.cjs')];new BrowserWindow(require('./reader.cjs'));"),
                    vec![
                        ("dist/store.cjs", format!("{start}module.exports={{current:D}};")),
                        ("dist/reader.cjs", "module.exports=require('./store.cjs').current;".into()),
                    ],
                ),
            ),
            (
                "esm_query_control_selects_dist",
                true,
                ExpectedPreload::Unique("dist/preload.js"),
                make_case(
                    "mjs",
                    format!("{ec}import {{swap}} from './state.mjs';import './fx.mjs';swap();await import('./fx.mjs');"),
                    vec![
                        ("dist/state.mjs", "import c from './cfg.cjs';export let val=c.D;export function swap(){val=c.U}".into()),
                        ("dist/fx.mjs", "import {BrowserWindow} from 'electron';import {val} from './state.mjs';new BrowserWindow(val);".into()),
                    ],
                ),
            ),
            (
                "esm_query_identity_refuses_multi",
                true,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "mjs",
                    format!("{ec}import {{swap}} from './state.mjs';import './fx.mjs';swap();await import('./fx.mjs?reload');"),
                    vec![
                        ("dist/state.mjs", "import c from './cfg.cjs';export let val=c.D;export function swap(){val=c.U}".into()),
                        ("dist/fx.mjs", "import {BrowserWindow} from 'electron';import {val} from './state.mjs';new BrowserWindow(val);".into()),
                    ],
                ),
            ),
            // Group C: createRequire, bound require, require.call
            (
                "meta_create_require_refuses_multi",
                true,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "mjs",
                    format!("{ec}import {{createRequire}} from 'node:module';const load=createRequire(import.meta.url);new BrowserWindow(c.D);load('./secondary.cjs');"),
                    vec![("dist/secondary.cjs", sec_cjs.clone())],
                ),
            ),
            (
                "bound_and_indirect_require_refuse_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);const load=module.require.bind(module);load('./secondary.cjs');"),
                    vec![("dist/secondary.cjs", sec_cjs.clone())],
                ),
            ),
            (
                "require_call_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);require.call(null,'./secondary.cjs');"),
                    vec![("dist/secondary.cjs", sec_cjs.clone())],
                ),
            ),
            // Group D: globalThis registry & forwarded Function.prototype.bind
            (
                "global_registry_method_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);globalThis.reg={{open(){{new BrowserWindow(U)}}}};globalThis.reg.open();"),
                    vec![],
                ),
            ),
            (
                "reflect_apply_bind_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);const W=Reflect.apply(Function.prototype.bind,BrowserWindow,[null,U]);new W();"),
                    vec![],
                ),
            ),
            (
                "fn_proto_bind_call_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);const W=Function.prototype.bind.call(BrowserWindow,null,U);new W();"),
                    vec![],
                ),
            ),
            // Group E: zero-window false positives vs positive controls
            (
                "short_circuit_false_refuses_zero_windows",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case("js", format!("{start}false && new BrowserWindow(U);"), vec![]),
            ),
            (
                "short_circuit_true_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case("js", format!("{start}true && new BrowserWindow(U);"), vec![]),
            ),
            (
                "nested_return_and_dead_catch_refuse_zero_windows",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function boot(){{if(true){{return}}new BrowserWindow(U)}}boot();try{{const x=1;}}catch{{new BrowserWindow(U)}}"),
                    vec![],
                ),
            ),
            (
                "live_catch_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}try{{throw 1;}}catch{{new BrowserWindow(U)}}"),
                    vec![],
                ),
            ),
            (
                "destruct_defined_refuses_zero_windows",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}const {{x=new BrowserWindow(U)}}={{x:1}};const [y=new BrowserWindow(U)]=[1];"),
                    vec![],
                ),
            ),
            (
                "destruct_missing_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}const {{x=new BrowserWindow(U)}}={{}};"),
                    vec![],
                ),
            ),
            (
                "generator_dormant_refuses_zero_windows",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function* g(){{new BrowserWindow(U)}}g();"),
                    vec![],
                ),
            ),
            (
                "generator_next_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}function* g(){{new BrowserWindow(U)}}g().next();"),
                    vec![],
                ),
            ),
            (
                "event_emitter_no_emit_refuses_zero_windows",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}const e=new (require('node:events').EventEmitter);e.on('open',()=>new BrowserWindow(U));"),
                    vec![],
                ),
            ),
            (
                "event_emitter_emit_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}const e=new (require('node:events').EventEmitter);e.on('open',()=>new BrowserWindow(U));e.emit('open');"),
                    vec![],
                ),
            ),
            (
                "conditional_env_branch_refuses_zero_windows",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function test(){{new BrowserWindow(U)}}if(process.env.CCA_UNUSED_FLAG==='enable')test();"),
                    vec![],
                ),
            ),
            // Group F (Round 10): ESM `#imports` singleton, CJS->ESM `'module.exports'`, receiver-bound
            // `module.require`, `require.resolve(..., { paths })`, `process.getBuiltinModule` /
            // `module.constructor.createRequire`, bare global lookup & sloppy write, forwarded
            // `Function.prototype.call.bind(Function.prototype.bind)`, labeled `break`, generator
            // `.return()` / `.next()` yield suspension & resume, `EventEmitter.off`, and implicit `.jsx`.
            (
                "r10_esm_hash_imports_vs_relative_singleton_selects_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    format!("{ec}import a from '#box';import b from './box.mjs';a.v=c.U;new BrowserWindow(b.v);"),
                    vec![
                        (
                            "package.json",
                            r##"{"main":"dist/main.mjs","imports":{"#box":"./dist/box.mjs"}}"##.into(),
                        ),
                        (
                            "dist/box.mjs",
                            "import c from './cfg.cjs';const box={v:c.D};export default box;".into(),
                        ),
                    ],
                ),
            ),
            (
                "r10_cjs_require_esm_module_exports_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}const opts=require('./barrel.mjs');new BrowserWindow(opts);"),
                    vec![
                        (
                            "dist/target.mjs",
                            "import c from './cfg.cjs';const u=c.U;export {u as 'module.exports'};".into(),
                        ),
                        ("dist/barrel.mjs", "export * from './target.mjs';".into()),
                    ],
                ),
            ),
            (
                "r10_module_require_receiver_dir_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}const loader=require('./sub/helper.cjs');new BrowserWindow(loader('./opts.cjs'));"),
                    vec![
                        ("dist/opts.cjs", format!("{start}module.exports=D;")),
                        ("dist/sub/opts.cjs", "module.exports=require('../cfg.cjs').U;".into()),
                        ("dist/sub/helper.cjs", "module.exports=module.require.bind(module);".into()),
                    ],
                ),
            ),
            (
                "r10_require_resolve_options_paths_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}const p=require.resolve('./opts.cjs',{{paths:[path.join(__dirname,'alt')]}});new BrowserWindow(require(p));"),
                    vec![
                        ("dist/opts.cjs", format!("{start}module.exports=D;")),
                        ("dist/alt/opts.cjs", "module.exports=require('../cfg.cjs').U;".into()),
                    ],
                ),
            ),
            (
                "r10_builtin_loader_and_module_ctor_refuse_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);const m=process.getBuiltinModule('module');m.createRequire(__filename)('./secondary.cjs');"),
                    vec![("dist/secondary.cjs", sec_cjs.clone())],
                ),
            ),
            (
                "r10_module_constructor_create_require_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);module.constructor.createRequire(__filename)('./secondary.cjs');"),
                    vec![("dist/secondary.cjs", sec_cjs.clone())],
                ),
            ),
            (
                "r10_global_bare_lookup_and_sloppy_write_refuse_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);globalOpen=()=>new BrowserWindow(U);globalOpen();"),
                    vec![],
                ),
            ),
            (
                "r10_call_bind_forward_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);const bindTo=Function.prototype.call.bind(Function.prototype.bind);const W=bindTo(BrowserWindow,null,U);new W();"),
                    vec![],
                ),
            ),
            (
                "r10_labeled_break_continues_outer_and_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);outer:{{if(true)break outer;}}new BrowserWindow(U);"),
                    vec![],
                ),
            ),
            (
                "r10_generator_return_before_start_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function* g(){{new BrowserWindow(U)}}const it=g();it.return();it.next();"),
                    vec![],
                ),
            ),
            (
                "r10_generator_yield_suspend_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function* g(){{yield 1;new BrowserWindow(U)}}const it=g();it.next();"),
                    vec![],
                ),
            ),
            (
                "r10_generator_yield_resume_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}function* g(){{yield 1;new BrowserWindow(U)}}const it=g();it.next();it.next();"),
                    vec![],
                ),
            ),
            (
                "r10_event_emitter_off_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}const e=new (require('node:events').EventEmitter);const fn=()=>new BrowserWindow(U);e.on('open',fn);e.off('open',fn);e.emit('open');"),
                    vec![],
                ),
            ),
            (
                "r10_implicit_dir_beats_jsx_selects_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(require('./mod'));"),
                    vec![
                        ("dist/mod.jsx", format!("{start}module.exports=D;")),
                        ("dist/mod/index.js", "module.exports=require('../cfg.cjs').U;".into()),
                    ],
                ),
            ),
            // Round 11 differential regressions:
            (
                "r11_array_from_symbol_iterator_generator_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);const factory={{[Symbol.iterator]:function*(){{new BrowserWindow(U);yield 1;}}}};Array.from(factory);"),
                    vec![],
                ),
            ),
            (
                "r11_cjs_esm_query_pair_shares_singleton_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    "import {BrowserWindow} from 'electron';import c from './cfg.cjs';import a from './one.cjs?a';import b from './one.cjs?b';a.p=c.U;new BrowserWindow(b.p);".into(),
                    vec![("dist/one.cjs", "module.exports={p:require('./cfg.cjs').D};".into())],
                ),
            ),
            (
                "r11_cjs_esm_fragment_pair_shares_singleton_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    "import {BrowserWindow} from 'electron';import c from './cfg.cjs';import a from './one.cjs#left';import b from './one.cjs#right';a.p=c.U;new BrowserWindow(b.p);".into(),
                    vec![("dist/one.cjs", "module.exports={p:require('./cfg.cjs').D};".into())],
                ),
            ),
            (
                "r11_cjs_esm_create_require_mix_shares_singleton_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    "import {BrowserWindow} from 'electron';import c from './cfg.cjs';import a from './one.cjs?a';import {createRequire} from 'node:module';const b=createRequire(import.meta.url)('./one.cjs');a.p=c.U;new BrowserWindow(b.p);".into(),
                    vec![("dist/one.cjs", "module.exports={p:require('./cfg.cjs').D};".into())],
                ),
            ),
            (
                "r11_esm_empty_query_collapses_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    "import {BrowserWindow} from 'electron';import c from './cfg.cjs';import {box as a} from './box.mjs?';import {box as b} from './box.mjs';a.p=c.U;new BrowserWindow(b.p);".into(),
                    vec![("dist/box.mjs", "import c from './cfg.cjs';export const box={p:c.D};".into())],
                ),
            ),
            (
                "r11_esm_empty_hash_collapses_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    "import {BrowserWindow} from 'electron';import c from './cfg.cjs';import {box as a} from './box.mjs#';import {box as b} from './box.mjs';a.p=c.U;new BrowserWindow(b.p);".into(),
                    vec![("dist/box.mjs", "import c from './cfg.cjs';export const box={p:c.D};".into())],
                ),
            ),
            (
                "r11_esm_imports_query_target_matches_direct_ui",
                true,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "mjs",
                    "import {BrowserWindow} from 'electron';import c from './cfg.cjs';import {box as a} from '#state';import {box as b} from './box.mjs?q=1';a.p=c.U;new BrowserWindow(b.p);".into(),
                    vec![
                        (
                            "package.json",
                            r##"{"main":"dist/main.mjs","imports":{"#state":"./dist/box.mjs?q=1"}}"##
                                .into(),
                        ),
                        (
                            "dist/box.mjs",
                            "import c from './cfg.cjs';export const box={p:c.D};".into(),
                        ),
                    ],
                ),
            ),
            (
                "r11_export_star_module_exports_conflict_order1_dist",
                false,
                ExpectedPreload::Unique("dist/preload.js"),
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(require('./via.mjs').picked);"),
                    vec![
                        ("dist/entry.mjs", "import c from './cfg.cjs';const r={picked:c.U};export {r as 'module.exports'};export const picked=c.D;".into()),
                        ("dist/one.mjs", "export * from './entry.mjs';".into()),
                        ("dist/two.mjs", "import c from './cfg.cjs';const box={picked:c.D};export {box as 'module.exports'};".into()),
                        ("dist/via.mjs", "export * from './two.mjs';export * from './one.mjs';export {picked} from './one.mjs';".into()),
                    ],
                ),
            ),
            (
                "r11_export_star_module_exports_conflict_order2_dist",
                false,
                ExpectedPreload::Unique("dist/preload.js"),
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(require('./via.mjs').picked);"),
                    vec![
                        ("dist/entry.mjs", "import c from './cfg.cjs';const r={picked:c.U};export {r as 'module.exports'};export const picked=c.D;".into()),
                        ("dist/one.mjs", "export * from './entry.mjs';".into()),
                        ("dist/two.mjs", "import c from './cfg.cjs';const box={picked:c.D};export {box as 'module.exports'};".into()),
                        ("dist/via.mjs", "export * from './one.mjs';export * from './two.mjs';export {picked} from './one.mjs';".into()),
                    ],
                ),
            ),
            (
                "r11_export_star_module_exports_diamond_ui",
                false,
                ExpectedPreload::Unique("ui/preload.js"),
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(require('./via.mjs').picked);"),
                    vec![
                        ("dist/entry.mjs", "import c from './cfg.cjs';const r={picked:c.U};export {r as 'module.exports'};export const picked=c.D;".into()),
                        ("dist/one.mjs", "export * from './entry.mjs';".into()),
                        ("dist/also.mjs", "export * from './entry.mjs';".into()),
                        ("dist/via.mjs", "export * from './one.mjs';export * from './also.mjs';".into()),
                    ],
                ),
            ),
            (
                "r11_generator_param_default_runs_on_call_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}function* g(arg=new BrowserWindow(U)){{yield 1;}}new BrowserWindow(D);g();"),
                    vec![],
                ),
            ),
            (
                "r11_generator_early_return_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function* g(){{return;new BrowserWindow(U);yield 1;}}g().next();"),
                    vec![],
                ),
            ),
            (
                "r11_generator_mid_return_and_unreachable_yield_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function* g(){{yield 1;return;yield new BrowserWindow(U);}}const t=g();t.next();t.next();"),
                    vec![],
                ),
            ),
            (
                "r11_event_emitter_new_listener_meta_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}const E=require('node:events');const e=new E();new BrowserWindow(D);e.on('newListener',name=>{{if(name==='open')new BrowserWindow(U)}});e.on('open',()=>{{}});"),
                    vec![],
                ),
            ),
            (
                "r11_event_emitter_remove_listener_meta_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}const E=require('node:events');const e=new E();new BrowserWindow(D);const fn=()=>{{}};e.on('removeListener',()=>new BrowserWindow(U));e.on('a',fn);e.off('a',fn);"),
                    vec![],
                ),
            ),
            (
                "r11_reflect_set_global_factory_refuses_multi",
                false,
                ExpectedPreload::RefuseMultipleWindows,
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);Reflect.set(globalThis,'f',()=>new BrowserWindow(U));f();"),
                    vec![],
                ),
            ),
            (
                "r11_switch_return_propagation_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}function run(){{switch(1){{case 1:return;}}new BrowserWindow(U)}}run();"),
                    vec![],
                ),
            ),
            (
                "r11_label_after_switch_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}out:{{switch('go'){{case 'go':break out;default:break;}}new BrowserWindow(U)}}"),
                    vec![],
                ),
            ),
            (
                "r11_label_for_once_refuses_zero",
                false,
                ExpectedPreload::RefuseZeroWindows,
                make_case(
                    "js",
                    format!("{start}loop:{{for(const x of [0]){{break loop;}}new BrowserWindow(U)}}"),
                    vec![],
                ),
            ),
            (
                "r11_loop_label_switch_positive_selects_dist",
                false,
                ExpectedPreload::Unique("dist/preload.js"),
                make_case(
                    "js",
                    format!("{start}new BrowserWindow(D);out:{{switch(1){{case 1:break out;}}new BrowserWindow(U)}}"),
                    vec![],
                ),
            ),
        ];

        // Each consumer runs the same archive source in Node and the public planner.
        let assigned_iterator =
            "const box={};box[Symbol.iterator]=function*(){new BrowserWindow(U);yield 1};";
        let handwritten_iterator = "const box={[Symbol.iterator](){let i=0;return {next(){if(i++===0){new BrowserWindow(U);return {value:1,done:false}}return {done:true}}}}};";
        for (name, setup, consume) in [
            ("array_spread_custom_iterator", assigned_iterator, "const copy=[...box];"),
            ("call_spread_custom_iterator", assigned_iterator, "const noop=()=>{};noop(...box);"),
            ("binding_destructuring_custom_next", handwritten_iterator, "const [x]=box;"),
            ("assignment_destructuring_custom_next", handwritten_iterator, "let x;[x]=box;"),
            ("nested_param_destructuring_custom_next", handwritten_iterator, "function f({v:[x]}){}f({v:box});"),
            ("constructor_spread_custom_iterator", assigned_iterator, "class C{}new C(...box);"),
            ("native_call_spread_custom_iterator", assigned_iterator, "String(...box);"),
            ("optional_call_spread_custom_iterator", assigned_iterator, "const f=()=>{};f?.(...box);"),
            ("empty_binding_closes_iterator", "const box={[Symbol.iterator](){return {next(){return {value:1}},return(){new BrowserWindow(U);return {done:true}}}}};", "const []=box;"),
            ("mutated_array_iterator", "const box=[1];box[Symbol.iterator]=function*(){new BrowserWindow(U);yield 1};", "const copy=[...box];"),
            ("mutated_generator_iterator", "function* empty(){}const box=empty();box[Symbol.iterator]=function*(){new BrowserWindow(U);yield 1};", "const copy=[...box];"),
            ("delegated_custom_iterator", assigned_iterator, "function* g(){yield* box}const xs=[...g()];"),
        ] {
            let main = format!("{start}{setup}{consume}new BrowserWindow(D);");
            cases.push((name, false, ExpectedPreload::RefuseMultipleWindows, make_case("js", main, vec![])));
        }
        for (name, expected, script) in [
            ("ordinary_array_iteration", ExpectedPreload::Unique("dist/preload.js"),
             "const xs=[1,2];const [a,...rest]=xs;let b;[b]=rest;const copy=[...xs];const fn=()=>{};fn(...xs);new BrowserWindow(D);"),
            ("string_iteration", ExpectedPreload::Unique("dist/preload.js"),
             "const [x]='𠮷';const fn=()=>{};fn(...'中文');new BrowserWindow(D);"),
            ("optional_call_skips_spread", ExpectedPreload::Unique("dist/preload.js"),
             "function getArgs(){new BrowserWindow(U);return []}const f=null;f?.(...getArgs());new BrowserWindow(D);"),
            ("unused_custom_iterator", ExpectedPreload::Unique("dist/preload.js"),
             "const box={};box[Symbol.iterator]=function*(){new BrowserWindow(U)};new BrowserWindow(D);"),
            ("generator_array_spread_runs_tail", ExpectedPreload::Unique("ui/preload.js"),
             "function* g(){yield 1;new BrowserWindow(U)}const xs=[...g()];"),
            ("iterator_assigned_after_creation", ExpectedPreload::RefuseMultipleWindows,
             "new BrowserWindow(D);const iter={};iter[Symbol.iterator]=function*(){new BrowserWindow(U);yield 1};Array.from(iter);"),
            ("iterator_returned_next", ExpectedPreload::RefuseMultipleWindows,
             "new BrowserWindow(D);const iter={[Symbol.iterator](){let done=false;return {next(){if(done)return {done:true};done=true;new BrowserWindow(U);return {value:1,done:false}}}}};Array.from(iter);"),
            ("aliased_array_from_iterator", ExpectedPreload::RefuseMultipleWindows,
             "new BrowserWindow(D);const iter={};iter[Symbol.iterator]=function*(){new BrowserWindow(U);yield 1};const from=Array.from;from(iter);"),
            ("forwarded_array_from_iterator", ExpectedPreload::RefuseMultipleWindows,
             "new BrowserWindow(D);const iter={};iter[Symbol.iterator]=function*(){new BrowserWindow(U);yield 1};Reflect.apply(Array.from,Array,[iter]);"),
            ("empty_array_mapper", ExpectedPreload::RefuseZeroWindows,
             "Array.from([],()=>new BrowserWindow(U));"),
            ("zero_length_skips_index_getter", ExpectedPreload::RefuseZeroWindows,
             "Array.from({length:0,get 0(){new BrowserWindow(U);return 1}});"),
            ("array_from_single_mapper", ExpectedPreload::Unique("ui/preload.js"),
             "Array.from([1],()=>new BrowserWindow(U));"),
            ("array_from_plain_values", ExpectedPreload::Unique("dist/preload.js"),
             "new BrowserWindow(D);Array.from([1,2,3]);"),
            ("break_does_not_exhaust_generator", ExpectedPreload::RefuseZeroWindows,
             "function* scan(){yield 1;new BrowserWindow(U)}for(const x of scan())break;"),
            ("complete_generator_runs_tail", ExpectedPreload::Unique("ui/preload.js"),
             "function* scan(){yield 1;new BrowserWindow(U)}for(const x of scan()){}"),
            ("once_removal_emits_meta", ExpectedPreload::RefuseMultipleWindows,
             "new BrowserWindow(D);const E=require('events');const e=new E();e.once('removeListener',name=>{if(name==='ready')new BrowserWindow(U)});e.once('ready',()=>{});e.emit('ready');"),
            ("remove_last_meta_listener", ExpectedPreload::RefuseZeroWindows,
             "const E=require('events');const e=new E();e.on('removeListener',()=>new BrowserWindow(U));e.removeAllListeners('removeListener');"),
            ("once_runs_exactly_once", ExpectedPreload::Unique("ui/preload.js"),
             "const E=require('events');const e=new E();e.once('ready',()=>new BrowserWindow(U));e.emit('ready');e.emit('ready');"),
            ("callback_never_called", ExpectedPreload::RefuseZeroWindows,
             "function store(f){return {f}}store(()=>new BrowserWindow(U));"),
            ("reads_instance_getter", ExpectedPreload::Unique("ui/preload.js"),
             "class C{get win(){return new BrowserWindow(U)}}new C().win;"),
            ("does_not_read_instance_getter", ExpectedPreload::RefuseZeroWindows,
             "class C{get win(){return new BrowserWindow(U)}}new C();"),
            ("field_shadows_instance_getter", ExpectedPreload::RefuseZeroWindows,
             "class C{win;get win(){return new BrowserWindow(U)}}new C().win;"),
        ] {
            cases.push((name, false, expected, make_case("js", format!("{start}{script}"), vec![])));
        }

        for (name, is_esm_main, expected, files) in cases {
            let oracle = run_node_oracle(&files, is_esm_main);
            let mut builder = AsarFixtureBuilder::new();
            for (rel, body) in &files {
                builder.add_text(*rel, body);
            }
            let (bytes, _) = builder.build_bytes().unwrap();
            let plan = build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English);
            match expected {
                ExpectedPreload::Unique(exp) => {
                    assert!(
                        !oracle.is_empty() && oracle.iter().all(|w| w == exp),
                        "oracle mismatch for positive control '{name}': oracle={oracle:?}, expected={exp}"
                    );
                    let p = plan.unwrap_or_else(|e| {
                        panic!("preload case '{name}' expected '{exp}', got {e:?}")
                    });
                    assert_eq!(
                        p.preload_entry_path, exp,
                        "preload case '{name}' wrong pick"
                    );
                }
                ExpectedPreload::RefuseZeroWindows => {
                    assert!(
                        oracle.is_empty(),
                        "oracle mismatch for zero-window refusal '{name}': expected 0 windows, got {oracle:?}"
                    );
                    assert!(
                        matches!(plan, Err(AntigravityError::AmbiguousPreloadEntrypoints(_))),
                        "zero-window case '{name}' must refuse, got {plan:?}"
                    );
                }
                ExpectedPreload::RefuseMultipleWindows => {
                    let uniq: std::collections::BTreeSet<&String> = oracle.iter().collect();
                    assert!(
                        uniq.len() > 1,
                        "oracle mismatch for multi-window refusal '{name}': expected >1 distinct windows, got {oracle:?}"
                    );
                    assert!(
                        matches!(plan, Err(AntigravityError::AmbiguousPreloadEntrypoints(_))),
                        "multi-window case '{name}' must refuse (oracle={oracle:?}), got {plan:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn r9_dom_runtime_depth_fail_closed_reversible_slots_literal_dollar_amp_and_pack_conflict() {
        // 1. Conflicting cross-scope (source -> different target) pack must be rejected regardless of order.
        let mut conflicting = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        conflicting.entries.push(i18n_pack::PackEntry {
            key: "conflict.menu".into(),
            source: "Review state".into(),
            target: "打开".into(),
            scope: "menu".into(),
            static_js: false,
        });
        conflicting.entries.push(i18n_pack::PackEntry {
            key: "conflict.status".into(),
            source: "Review state".into(),
            target: "已打开".into(),
            scope: "status".into(),
            static_js: false,
        });
        let mut b = AsarFixtureBuilder::new();
        b.with_package_version("antigravity", "0.9.1")
            .add_text("dist/preload.js", "/* shell */");
        let (asar_bytes, _) = b.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&asar_bytes, &conflicting, BrandTitleMode::English),
            Err(AntigravityError::InvalidPack(_))
        ));
        conflicting.entries.reverse();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&asar_bytes, &conflicting, BrandTitleMode::English),
            Err(AntigravityError::InvalidPack(_))
        ));

        // 2. Runtime DOM test: literal `$&` replacement, depth 260 fail-closed user protection,
        //    and reversible `<slot>` UI -> protected chat restoration.
        let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        pack.entries.push(i18n_pack::PackEntry {
            key: "r9.literal".into(),
            source: "Review literal".into(),
            target: "保留 $&".into(),
            scope: "menu".into(),
            static_js: false,
        });
        let plan =
            build_antigravity_asar_patch_plan(&asar_bytes, &pack, BrandTitleMode::English).unwrap();
        let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.spec).unwrap();
        let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
        let preload_js = parsed.read_entry_utf8("dist/preload.js").unwrap();

        let harness = format!(
            r#"
const assert = require("node:assert/strict");
class MockText {{
  constructor(v) {{ this.nodeType = 3; this.nodeValue = v; this.parentElement = null; this.isConnected = true; }}
}}
class MockEl {{
  constructor(tag, attrs = {{}}) {{
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this.attrs = {{ ...attrs }};
    this.childNodes = [];
    this.parentElement = null;
    this.parentNode = null;
    this.assignedSlot = null;
    this.isConnected = true;
    this._listeners = {{}};
  }}
  appendChild(c) {{
    c.parentElement = this;
    c.parentNode = this;
    this.childNodes.push(c);
    return c;
  }}
  getAttribute(k) {{ return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; }}
  setAttribute(k, v) {{ this.attrs[k] = String(v); }}
  addEventListener(ev, cb) {{ (this._listeners[ev] ||= []).push(cb); }}
  dispatch(ev) {{
    const chain = [];
    let cur = this;
    while (cur) {{ chain.push(cur); cur = cur.parentElement; }}
    for (let i = chain.length - 1; i >= 0; i--) {{
      for (const cb of (chain[i]._listeners[ev] || [])) cb({{ target: this }});
    }}
  }}
  matches(sel) {{
    if (sel.includes("[data-testid='user-input-step']") && this.getAttribute("data-testid") === "user-input-step") return true;
    if (sel.includes("[data-message-role]") && this.getAttribute("data-message-role") !== null) return true;
    return false;
  }}
  closest(sel) {{
    let cur = this;
    while (cur) {{
      if (cur.matches && cur.matches(sel)) return cur;
      cur = cur.parentElement;
    }}
    return null;
  }}
  assignedNodes() {{ return this._assigned || []; }}
  querySelectorAll(sel) {{
    const out = [];
    const walk = (n) => {{
      if (n.nodeType === 1) {{
        if (sel === "slot" && n.tagName === "SLOT") out.push(n);
        for (const c of n.childNodes) walk(c);
      }}
    }};
    walk(this);
    return out;
  }}
}}

const root = new MockEl("html");
const uiToolbar = root.appendChild(new MockEl("div", {{ role: "toolbar" }}));
// A. Literal `$&` node (inside verified UI scope)
const litEl = uiToolbar.appendChild(new MockEl("span"));
const litText = litEl.appendChild(new MockText("Review literal"));

// B. Depth 260 nested inside protected `[data-testid='user-input-step']`
const userWrap = root.appendChild(new MockEl("div", {{ "data-testid": "user-input-step" }}));
let deep = userWrap;
for (let i = 0; i < 260; i++) deep = deep.appendChild(new MockEl("div"));
const deepEl = deep.appendChild(new MockEl("span", {{ title: "Settings" }}));
const deepText = deepEl.appendChild(new MockText("Settings"));

// C. Reversible slot projection (verified UI slot -> protected user slot -> back to UI slot)
const uiSlot = uiToolbar.appendChild(new MockEl("slot", {{ name: "ui" }}));
const msgSlot = userWrap.appendChild(new MockEl("slot", {{ name: "msg" }}));
const movable = root.appendChild(new MockEl("span", {{ title: "Settings", slot: "ui" }}));
const movableText = movable.appendChild(new MockText("Settings"));
movable.assignedSlot = uiSlot;
uiSlot._assigned = [movable];
msgSlot._assigned = [];

const observers = [];
global.NodeFilter = {{ SHOW_ELEMENT: 1, SHOW_TEXT: 4 }};
global.Element = MockEl;
global.MutationObserver = class {{
  constructor(cb) {{ this.cb = cb; }}
  observe(t, o) {{ observers.push({{ target: t, options: o, cb: this.cb }}); }}
}};
global.window = {{
  addEventListener() {{}},
  setTimeout: () => 1,
  clearTimeout() {{}},
  setInterval: () => 1,
  clearInterval() {{}},
}};
global.document = {{
  readyState: "complete",
  title: "Antigravity",
  documentElement: root,
  addEventListener() {{}},
  createTreeWalker(start, what) {{
    const list = [];
    const walk = (n) => {{
      if (n.nodeType === 1) {{
        if (what & 1) list.push(n);
        for (const c of n.childNodes) walk(c);
      }} else if (n.nodeType === 3 && (what & 4)) {{
        list.push(n);
      }}
    }};
    walk(start);
    let i = 0;
    return {{ nextNode: () => (i < list.length ? list[i++] : null) }};
  }},
}};

// These fixture hosts have no opaque roots. The Edge suite exercises actual flat-tree
// membership, including closed roots created in a different JavaScript world.
document.defaultView = {{
  crypto: globalThis.crypto,
  CSS: {{ registerProperty() {{}} }},
  CSSStyleSheet: class {{ replaceSync() {{}} }},
  getComputedStyle: () => ({{ width: "1px" }}),
}};
document.adoptedStyleSheets = [];
MockEl.prototype.adoptedStyleSheets = [];
document.createElement = (name) => {{
  const probe = new MockEl(name);
  probe.getClientRects = () => [{{}}];
  probe.style = {{ setProperty: (_, stamp) => {{ probe.stamp = stamp; }} }};
  return probe;
}};
globalThis.ResizeObserver = class {{ observe() {{}} disconnect() {{}} }};
MockEl.prototype.ownerDocument = document;
MockEl.prototype.getRootNode = function() {{
  let node = this;
  while (node.parentNode) node = node.parentNode;
  return node;
}};
MockEl.prototype.removeChild = function(child) {{
  this.childNodes.splice(this.childNodes.indexOf(child), 1);
  child.parentNode = child.parentElement = null;
}};

{preload_js}

assert.equal(litText.nodeValue, "保留 $&", "literal $& must not expand to matched source text");
assert.equal(deepText.nodeValue, "Settings", "depth 260 protected text must stay untouched");
assert.equal(deepEl.getAttribute("title"), "Settings", "depth 260 protected title must stay untouched");
assert.equal(movableText.nodeValue, "设置", "UI-slotted text must translate initially");
assert.equal(movable.getAttribute("title"), "设置", "UI-slotted title must translate initially");

// Move into protected user slot and fire slotchange -> runtime must restore original English!
movable.setAttribute("slot", "msg");
movable.assignedSlot = msgSlot;
uiSlot._assigned = [];
msgSlot._assigned = [movable];
msgSlot.dispatch("slotchange");
assert.equal(movableText.nodeValue, "Settings", "moving translated node into protected slot must restore original text");
assert.equal(movable.getAttribute("title"), "Settings", "moving translated node into protected slot must restore original title");

// Move back to UI slot and fire slotchange -> runtime must re-translate cleanly!
movable.setAttribute("slot", "ui");
movable.assignedSlot = uiSlot;
msgSlot._assigned = [];
uiSlot._assigned = [movable];
uiSlot.dispatch("slotchange");
assert.equal(movableText.nodeValue, "设置", "moving node back to UI slot must re-translate text");
assert.equal(movable.getAttribute("title"), "设置", "moving node back to UI slot must re-translate title");

// D. Unverified shadow-capable hosts (`div`, `section`, `span`, custom element `<x-projected>`)
//    outside verified UI scopes fail closed uniformly when `assignedSlot === null`.
for (const tag of ["div", "section", "span", "x-projected"]) {{
  const unverifiedHost = root.appendChild(new MockEl(tag));
  const childBtn = unverifiedHost.appendChild(new MockEl("button", {{ title: "Settings" }}));
  const childText = childBtn.appendChild(new MockText("Settings"));
  observers[0].cb([{{ type: "childList", addedNodes: [unverifiedHost] }}]);
  assert.equal(childText.nodeValue, "Settings", tag + " unverified host text must fail closed");
  assert.equal(childBtn.getAttribute("title"), "Settings", tag + " unverified host title must fail closed");
}}

// E. Dynamic ancestor `data-message-role="user"` mutation inside verified UI scope restores
//    owned text & title and preserves subsequent user edits.
const dynSection = uiToolbar.appendChild(new MockEl("section"));
const dynSpan = dynSection.appendChild(new MockEl("span", {{ title: "Settings" }}));
const dynText = dynSpan.appendChild(new MockText("Settings"));
observers[0].cb([{{ type: "childList", addedNodes: [dynSection] }}]);
assert.equal(dynText.nodeValue, "设置");
assert.equal(dynSpan.getAttribute("title"), "设置");
dynSection.setAttribute("data-message-role", "user");
observers[0].cb([{{ type: "attributes", target: dynSection, attributeName: "data-message-role" }}]);
assert.equal(dynText.nodeValue, "Settings", "adding data-message-role=user must restore owned text");
assert.equal(dynSpan.getAttribute("title"), "Settings", "adding data-message-role=user must restore owned title");
dynText.nodeValue = "My user text";
observers[0].cb([{{ type: "characterData", target: dynText }}]);
assert.equal(dynText.nodeValue, "My user text", "explicit user edit must be preserved");
assert.equal(dynSpan.getAttribute("title"), "Settings", "restored title must stay English after user edit");

// F. Dynamic protection attribute toggled on an ancestor INSIDE an open ShadowRoot around `<slot>`
//    must propagate through `slot.assignedNodes()` and restore projected light-DOM nodes!
const srHost = root.appendChild(new MockEl("div"));
const srRoot = new MockEl("shadow-root");
srRoot.nodeType = 11;
srRoot.host = srHost;
srHost.shadowRoot = srRoot;
const srSection = srRoot.appendChild(new MockEl("section"));
const srSlot = srSection.appendChild(new MockEl("slot"));
const projBtn = srHost.appendChild(new MockEl("button", {{ title: "Settings" }}));
const projText = projBtn.appendChild(new MockText("Settings"));
projBtn.assignedSlot = srSlot;
srSlot._assigned = [projBtn];
observers[0].cb([{{ type: "childList", addedNodes: [srHost] }}]);
assert.equal(projText.nodeValue, "设置", "open-slotted button without protected shadow ancestor must translate");
assert.equal(projBtn.getAttribute("title"), "设置", "open-slotted title without protected shadow ancestor must translate");
const srObserver = observers.find((o) => o.target === srRoot);
assert.ok(srObserver, "open ShadowRoot must have an attached MutationObserver");
srSection.setAttribute("data-message-role", "user");
srObserver.cb([{{ type: "attributes", target: srSection, attributeName: "data-message-role" }}]);
assert.equal(projText.nodeValue, "Settings", "toggling data-message-role=user on shadow ancestor must restore projected text");
assert.equal(projBtn.getAttribute("title"), "Settings", "toggling data-message-role=user on shadow ancestor must restore projected title");
projText.nodeValue = "User changed text";
srSection.attrs = {{}};
srObserver.cb([{{ type: "attributes", target: srSection, attributeName: "data-message-role" }}]);
assert.equal(projText.nodeValue, "User changed text", "unprotecting shadow ancestor must preserve explicit user text edit");
assert.equal(projBtn.getAttribute("title"), "设置", "unprotecting shadow ancestor must re-translate unmodified title");
"#
        );

        let tmp = std::env::temp_dir().join(format!(
            "cca-ag-r9-dom-node-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let script_path = tmp.join("run_r9_dom_test.cjs");
        std::fs::write(&script_path, harness).unwrap();
        let out = std::process::Command::new("node")
            .arg(&script_path)
            .output()
            .expect("node must be available");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "r9 DOM runtime test failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn dynamic_patterns_translate_templates_safely_and_respect_content_boundaries() {
        let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        pack.dynamic_patterns.push(i18n_pack::DynamicPatternRule {
            key: "test.dynamic.echo".into(),
            pattern: r"^Search for (.+)$".into(),
            replacement: "搜索 $1".into(),
            scope: "ui".into(),
        });
        let (runtime_block, _, _) =
            render_antigravity_i18n_runtime(&pack, BrandTitleMode::English).unwrap();

        let harness = format!(
            r#"
const assert = require("node:assert/strict");
class MockText {{
  constructor(v) {{ this.nodeType = 3; this.nodeValue = v; this.parentNode = null; this.parentElement = null; }}
  get isConnected() {{ return true; }}
}}
class MockEl {{
  constructor(tag, attrs = {{}}) {{
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this.localName = tag.toLowerCase();
    this.attrs = {{ ...attrs }};
    this.childNodes = [];
    this.parentNode = null;
    this.parentElement = null;
    this.adoptedStyleSheets = [];
  }}
  get isConnected() {{ return true; }}
  appendChild(c) {{ c.parentNode = this; c.parentElement = this; this.childNodes.push(c); return c; }}
  removeChild(c) {{
    const idx = this.childNodes.indexOf(c);
    if (idx !== -1) this.childNodes.splice(idx, 1);
    c.parentNode = c.parentElement = null;
  }}
  getRootNode() {{
    let node = this;
    while (node.parentNode) node = node.parentNode;
    return node;
  }}
  getAttribute(k) {{ return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; }}
  setAttribute(k, v) {{ this.attrs[k] = String(v); }}
  hasAttribute(k) {{ return Object.prototype.hasOwnProperty.call(this.attrs, k); }}
  matches(sel) {{
    return sel.split(",").map(s => s.trim()).filter(Boolean).some(part => {{
      if (part === "[role='toolbar']") return this.attrs.role === "toolbar";
      if (part === "[data-markdown-root]") return this.hasAttribute("data-markdown-root");
      if (part === ".conversation-row-sidebar") return (this.attrs.class || "").split(/\s+/).includes("conversation-row-sidebar");
      if (part === "[role='treeitem']") return this.attrs.role === "treeitem";
      if (part === "[role='dialog']") return this.attrs.role === "dialog";
      return false;
    }});
  }}
  closest(sel) {{
    let cur = this;
    while (cur) {{ if (cur.nodeType === 1 && cur.matches(sel)) return cur; cur = cur.parentElement; }}
    return null;
  }}
}}
const root = new MockEl("html");
const uiToolbar = root.appendChild(new MockEl("div", {{ role: "toolbar" }}));
const btnVer = uiToolbar.appendChild(new MockEl("button"));
const txtVer = btnVer.appendChild(new MockText("Version 2.39.0"));
const btnFiles = uiToolbar.appendChild(new MockEl("button"));
const txtFiles = btnFiles.appendChild(new MockText("3 files changed"));
const btnDollar = uiToolbar.appendChild(new MockEl("button"));
const txtDollar = btnDollar.appendChild(new MockText("Search for $& token"));

// Even inside a verified UI scope, newly added user-content boundaries MUST block translation.
const md = uiToolbar.appendChild(new MockEl("section", {{ "data-markdown-root": "" }}));
const mdTxt = md.appendChild(new MockText("Version 2.39.0"));
const sidebar = uiToolbar.appendChild(new MockEl("li", {{ class: "conversation-row-sidebar" }}));
const sidebarTxt = sidebar.appendChild(new MockText("3 files changed"));
const treeItem = uiToolbar.appendChild(new MockEl("li", {{ role: "treeitem" }}));
const treeTxt = treeItem.appendChild(new MockText("Settings"));

global.NodeFilter = {{ SHOW_ELEMENT: 1, SHOW_TEXT: 4 }};
global.Element = MockEl;
global.MutationObserver = class {{ constructor() {{}} observe() {{}} disconnect() {{}} }};
global.ResizeObserver = class {{ observe() {{}} disconnect() {{}} }};
global.window = {{
  addEventListener() {{}},
  setTimeout: () => 1,
  clearTimeout() {{}},
  setInterval: () => 1,
  clearInterval() {{}},
}};
global.document = {{
  readyState: "complete",
  title: "Antigravity",
  documentElement: root,
  adoptedStyleSheets: [],
  addEventListener() {{}},
  defaultView: {{
    crypto: globalThis.crypto,
    CSS: {{ registerProperty() {{}} }},
    CSSStyleSheet: class {{ replaceSync() {{}} }},
    getComputedStyle: () => ({{ width: "1px" }}),
  }},
  createElement(name) {{
    const probe = new MockEl(name);
    probe.getClientRects = () => [{{}}];
    probe.style = {{ setProperty() {{}} }};
    return probe;
  }},
  createTreeWalker(start, what) {{
    const flat = [];
    (function walk(n) {{
      if (n.nodeType === 1) {{
        if (what & 1) flat.push(n);
        for (const c of n.childNodes || []) walk(c);
      }} else if (n.nodeType === 3 && (what & 4)) {{
        flat.push(n);
      }}
    }})(start);
    let idx = 0;
    return {{ nextNode: () => (idx < flat.length ? flat[idx++] : null) }};
  }},
}};
MockEl.prototype.ownerDocument = global.document;

{runtime_block}

assert.equal(txtVer.nodeValue, "版本 2.39.0", "built-in dynamic pattern must translate version string");
assert.equal(txtFiles.nodeValue, "已更改 3 个文件", "built-in dynamic pattern must translate plural file count");
assert.equal(txtDollar.nodeValue, "搜索 $& token", "literal $& inside captured text must never expand");
assert.equal(mdTxt.nodeValue, "Version 2.39.0", "data-markdown-root must stay protected");
assert.equal(sidebarTxt.nodeValue, "3 files changed", "conversation-row-sidebar must stay protected");
assert.equal(treeTxt.nodeValue, "Settings", "role=treeitem must stay protected");
"#
        );

        let tmp = std::env::temp_dir().join(format!(
            "cca-ag-dynamic-patterns-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let script_path = tmp.join("run_dynamic_patterns_test.cjs");
        std::fs::write(&script_path, harness).unwrap();
        let out = std::process::Command::new("node")
            .arg(&script_path)
            .output()
            .expect("node must be available");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "dynamic patterns DOM test failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn standalone_app_chrome_and_base_ui_portals_translate_while_protecting_user_content() {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let (runtime_block, _, _) = crate::runtime::render_antigravity_i18n_runtime_for_shell(
            &pack,
            BrandTitleMode::English,
            true,
        )
        .unwrap();

        let harness = format!(
            r##"
const assert = require("node:assert/strict");
class MockText {{
  constructor(v) {{ this.nodeType = 3; this.nodeValue = v; this.parentNode = null; this.parentElement = null; this.isConnected = true; }}
  getRootNode() {{ let n = this; while (n.parentNode) n = n.parentNode; return n; }}
}}
class MockEl {{
  constructor(tag, attrs = {{}}) {{
    this.nodeType = 1;
    this.localName = tag.toLowerCase();
    this.tagName = tag.toUpperCase();
    this.attrs = {{ ...attrs }};
    this.childNodes = [];
    this.parentNode = null;
    this.parentElement = null;
    this.isConnected = true;
    this.isContentEditable = attrs.contenteditable === "true" || attrs.contenteditable === "";
  }}
  appendChild(c) {{ c.parentNode = this; c.parentElement = this; this.childNodes.push(c); return c; }}
  removeChild(c) {{ const i = this.childNodes.indexOf(c); if (i >= 0) this.childNodes.splice(i, 1); c.parentNode = c.parentElement = null; }}
  getRootNode() {{ let n = this; while (n.parentNode) n = n.parentNode; return n; }}
  getAttribute(k) {{ return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; }}
  setAttribute(k, v) {{ this.attrs[k] = String(v); }}
  hasAttribute(k) {{ return Object.prototype.hasOwnProperty.call(this.attrs, k); }}
  matchesSingle(tok) {{
    if (tok === "body.theme-standalone") return this.localName === "body" && (this.attrs.class || "").split(/\s+/).includes("theme-standalone");
    if (tok === "#root") return this.attrs.id === "root";
    if (tok === ".agy-shell") return (this.attrs.class || "").split(/\s+/).includes("agy-shell");
    if (tok === "[data-base-ui-portal]") return this.hasAttribute("data-base-ui-portal");
    if (tok === "[data-project-name]") return this.hasAttribute("data-project-name");
    const attrEq = /^\[([a-zA-Z0-9_-]+)='([^']+)'\]$/.exec(tok);
    if (attrEq) return this.attrs[attrEq[1]] === attrEq[2];
    return false;
  }}
  matches(sel) {{
    return sel.split(",").map(s => s.trim()).filter(Boolean).some(part => {{
      if (part === "body.theme-standalone > #root .agy-shell") {{
        return this.matchesSingle(".agy-shell")
          && this.closest("#root")?.parentElement?.matchesSingle("body.theme-standalone");
      }}
      if (part === "body.theme-standalone [data-base-ui-portal]") {{
        return this.matchesSingle("[data-base-ui-portal]")
          && Boolean(this.closest("body.theme-standalone"));
      }}
      return this.matchesSingle(part);
    }});
  }}
  closest(sel) {{
    let cur = this;
    while (cur) {{ if (cur.nodeType === 1 && cur.matches(sel)) return cur; cur = cur.parentElement; }}
    return null;
  }}
}}

const html = new MockEl("html");
const body = html.appendChild(new MockEl("body", {{ class: "theme-standalone" }}));
const appRoot = body.appendChild(new MockEl("div", {{ id: "root" }}));
const shell = appRoot.appendChild(new MockEl("div", {{ class: "agy-shell" }}));

const mkText = (parent, tag, attrs, text) => parent.appendChild(new MockEl(tag, attrs)).appendChild(new MockText(text));

// Chrome inside .agy-shell
const tNewConv = mkText(shell, "span", {{}}, "New Conversation");
const tAutomations = mkText(shell, "span", {{}}, "Automations");
const tPlugins = mkText(shell, "span", {{}}, "Plugins");
const tProjects = mkText(shell, "span", {{}}, "Projects");
const tConvs = mkText(shell, "span", {{}}, "Conversations");
const tGreeting = mkText(shell, "h1", {{}}, "Hey AI, what should we build today?");
const tThisComp = mkText(shell, "span", {{}}, "This Computer");
const tLocalChk = mkText(shell, "span", {{}}, "Local Checkout");
const tCfgBranch = mkText(shell, "span", {{}}, "Configure Branches");
const tPlaceholder = mkText(shell, "p", {{ "data-lexical-placeholder": "true" }}, "Ask anything, @ to mention, / for actions");
const tAuto = mkText(shell, "span", {{}}, "Auto");
const tExtraHigh = mkText(shell, "span", {{}}, "Extra High");
const tFilesChanged = mkText(shell, "span", {{}}, "26 files changed");
const tReview = mkText(shell, "span", {{}}, "Review");
const tFileErr = mkText(shell, "p", {{}}, "Failed to read file content");
const tFileLimit = mkText(shell, "p", {{}}, "File exceeds the 20MB display limit (22MB), so it can't be opened or downloaded here.");
const tExplorer = mkText(shell, "span", {{}}, "Show in File Explorer");

// Base UI portal mounted directly on body.theme-standalone
const portal = body.appendChild(new MockEl("div", {{ "data-base-ui-portal": "" }}));
const menu = portal.appendChild(new MockEl("div", {{ "data-testid": "customize-sidebar-menu" }}));
const tGroupBy = mkText(menu, "span", {{}}, "Group By");
const tSortBy = mkText(menu, "span", {{}}, "Sort By");
const tManual = mkText(menu, "span", {{}}, "Manual Order");
const tArchived = mkText(menu, "span", {{}}, "Archived Only");
const tAdvanced = mkText(menu, "span", {{}}, "Advanced");
const tFilters = mkText(menu, "span", {{}}, "Filters");
const tAutoPin = mkText(menu, "span", {{}}, "Auto Pin");
const tMarkRead = mkText(menu, "span", {{}}, "Mark All as Read");

// Protected user content zones MUST remain untouched!
const pConvoRow = mkText(shell.appendChild(new MockEl("div", {{ "data-testid": "conversation-row-sidebar" }})), "span", {{}}, "Settings");
const pProjItem = mkText(portal.appendChild(new MockEl("div", {{ "data-project-name": "Plugins" }})), "span", {{}}, "Plugins");
const pUserMsg = mkText(shell.appendChild(new MockEl("div", {{ "data-testid": "user-message-content" }})), "p", {{}}, "New Conversation");
const pAgentMsg = mkText(shell.appendChild(new MockEl("div", {{ "data-testid": "agent-message-bubble" }})), "p", {{}}, "Review");
const pBreadcrumb = mkText(shell.appendChild(new MockEl("span", {{ "data-testid": "breadcrumb-segment" }})), "span", {{}}, "Projects");
const pEditable = mkText(shell.appendChild(new MockEl("div", {{ contenteditable: "true" }})), "p", {{}}, "Auto");

global.NodeFilter = {{ SHOW_ELEMENT: 1, SHOW_TEXT: 4 }};
global.Element = MockEl;
global.MutationObserver = class {{ constructor() {{}} observe() {{}} disconnect() {{}} }};
global.ResizeObserver = class {{ observe() {{}} disconnect() {{}} }};
global.window = {{ addEventListener() {{}}, setTimeout: () => 1, clearTimeout() {{}}, setInterval: () => 1, clearInterval() {{}} }};
global.document = {{
  readyState: "complete",
  title: "Antigravity",
  body,
  documentElement: html,
  adoptedStyleSheets: [],
  addEventListener() {{}},
  defaultView: {{
    crypto: globalThis.crypto,
    CSS: {{ registerProperty() {{}} }},
    CSSStyleSheet: class {{ replaceSync() {{}} }},
    getComputedStyle: () => ({{ width: "1px" }}),
  }},
  createElement(name) {{
    const probe = new MockEl(name);
    probe.getClientRects = () => [{{}}];
    probe.style = {{ setProperty() {{}} }};
    return probe;
  }},
  createTreeWalker(start, what) {{
    const flat = [];
    (function walk(n) {{
      if (n.nodeType === 1) {{
        if (what & 1) flat.push(n);
        for (const c of n.childNodes || []) walk(c);
      }} else if (n.nodeType === 3 && (what & 4)) {{
        flat.push(n);
      }}
    }})(start);
    let idx = 0;
    return {{ nextNode: () => (idx < flat.length ? flat[idx++] : null) }};
  }},
}};
MockEl.prototype.ownerDocument = global.document;

{runtime_block}

assert.equal(tNewConv.nodeValue, "新建对话");
assert.equal(tAutomations.nodeValue, "自动化");
assert.equal(tPlugins.nodeValue, "插件");
assert.equal(tProjects.nodeValue, "项目列表");
assert.equal(tConvs.nodeValue, "对话列表");
assert.equal(tGreeting.nodeValue, "你好，AI，今天想构建什么？");
assert.equal(tThisComp.nodeValue, "此电脑");
assert.equal(tLocalChk.nodeValue, "本地检出");
assert.equal(tCfgBranch.nodeValue, "配置分支");
assert.equal(tPlaceholder.nodeValue, "输入任何问题，输入 @ 提及，输入 / 执行操作");
assert.equal(tAuto.nodeValue, "自动");
assert.equal(tExtraHigh.nodeValue, "超高");
assert.equal(tFilesChanged.nodeValue, "已更改 26 个文件");
assert.equal(tReview.nodeValue, "审查");
assert.equal(tFileErr.nodeValue, "读取文件内容失败");
assert.equal(tFileLimit.nodeValue, "文件超过 20MB 显示上限（当前 22MB），无法在此打开或下载。");
assert.equal(tExplorer.nodeValue, "在文件资源管理器中显示");

assert.equal(tGroupBy.nodeValue, "分组依据");
assert.equal(tSortBy.nodeValue, "排序方式");
assert.equal(tManual.nodeValue, "手动排序");
assert.equal(tArchived.nodeValue, "仅已归档");
assert.equal(tAdvanced.nodeValue, "高级");
assert.equal(tFilters.nodeValue, "筛选条件");
assert.equal(tAutoPin.nodeValue, "自动置顶");
assert.equal(tMarkRead.nodeValue, "全部标为已读");

assert.equal(pConvoRow.nodeValue, "Settings", "sidebar conversation row title must stay protected");
assert.equal(pProjItem.nodeValue, "Plugins", "project dropdown item name must stay protected");
assert.equal(pUserMsg.nodeValue, "New Conversation", "user message must stay protected");
assert.equal(pAgentMsg.nodeValue, "Review", "agent message bubble must stay protected");
assert.equal(pBreadcrumb.nodeValue, "Projects", "breadcrumb segment must stay protected");
assert.equal(pEditable.nodeValue, "Auto", "contenteditable input must stay protected");
"##
        );

        let tmp = std::env::temp_dir().join(format!(
            "cca-ag-standalone-dom-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let script_path = tmp.join("run_standalone_dom_test.cjs");
        std::fs::write(&script_path, harness).unwrap();
        let out = std::process::Command::new("node")
            .arg(&script_path)
            .output()
            .expect("node must be available");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "standalone DOM test failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
