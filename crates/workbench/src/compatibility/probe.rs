//! Read-only projections from authenticated stock. No lock creation, scratch
//! folder, backup, native deployment, preferences, or installation writes.
use super::*;
use crate::coordinator::{
    archive_guard::{checked_overlay, on_parser_stack},
    TranslationInput,
};
use asar_core::{memory_replacement, open_header, AsarOverlay, AsarPatchSpec};
use i18n_pack::LocalizationPack;

pub(super) struct Inputs<'a> {
    target: &'a InstallTargetFiles,
    primary: TranslationInput,
    secondary: Option<TranslationInput>,
    exe: Option<TranslationInput>,
}

impl<'a> Inputs<'a> {
    pub(super) fn read(
        coord: &OperationCoordinator,
        target: &'a InstallTargetFiles,
        baseline: &electron_state::BaselineClassification,
    ) -> Result<Self, WorkbenchError> {
        let (id, dir) = coord.shared_state.install_dir_for(&target.install_root)?;
        let backups = coord.shared_state.backups_dir_for(&dir);
        if baseline.state == electron_state::InstallBaselineState::PatchedByCca {
            let active = baseline
                .active_backup
                .as_ref()
                .ok_or_else(|| WorkbenchError::precondition("缺少可核验的活动备份。"))?;
            electron_state::baseline::verify_backup_contents(&backups, active)?;
        }
        let input = |role: &str, p: &Path| -> Result<_, WorkbenchError> {
            let source = TranslationInput::from_backup(backups.clone(), &id, &target.app, role, p)?;
            if baseline.current_file_hashes.get(role) != Some(&source.live_sha) {
                return Err(WorkbenchError::precondition(
                    "预探测期间安装已变化，请重新扫描。",
                ));
            }
            Ok(source)
        };
        Ok(Self {
            target,
            primary: input("primary_asar", &target.primary_asar)?,
            secondary: target
                .secondary_asar
                .as_deref()
                .map(|p| input("secondary_asar", p))
                .transpose()?,
            exe: target
                .exe_path
                .as_deref()
                .map(|p| input("exe", p))
                .transpose()?,
        })
    }

    fn project(
        &self,
        source: &TranslationInput,
        spec: AsarPatchSpec,
    ) -> Result<AsarOverlay, WorkbenchError> {
        checked_overlay(open_header(&source.path)?, spec)
    }

    pub(super) fn probe_localization(
        &self,
        pack: &LocalizationPack,
        brand: BrandTitleMode,
    ) -> Result<(AsarOverlay, Vec<String>), WorkbenchError> {
        on_parser_stack(|| {
            let primary = &self.primary.path;
            let (spec, skipped) = match pack.app {
                TargetApp::Claude => {
                    let plan = adapter_claude::plan_claude_asar_files(
                        primary,
                        self.secondary.as_ref().map(|s| s.path.as_path()),
                        pack,
                        &memory_replacement,
                    )?;
                    if let Some(spec) = plan.secondary_spec {
                        let source = self
                            .secondary
                            .as_ref()
                            .ok_or_else(|| WorkbenchError::precondition("缺少受改副包。"))?;
                        self.project(source, spec)?;
                    }
                    (plan.primary_spec, plan.analysis_degradations)
                }
                TargetApp::Codex => {
                    let mut plan =
                        adapter_codex::plan_codex_asar_file(primary, pack, &memory_replacement)?;
                    if !self
                        .target
                        .install_root
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("app"))
                    {
                        adapter_codex::adapt_split_renderer(
                            primary,
                            &self.target.primary_asar,
                            pack,
                            &mut plan,
                            &memory_replacement,
                        )?;
                    }
                    (plan.spec, plan.analysis_degradations)
                }
                TargetApp::Antigravity => {
                    let plan = adapter_antigravity::plan_antigravity_asar_file(
                        primary,
                        pack,
                        brand,
                        &memory_replacement,
                    )?;
                    (plan.spec, plan.skipped_enhancements)
                }
            };
            // Validate the language layer by itself, but derive HTML exactly
            // once from stock for each final composition, as ClientDriver does.
            self.project(&self.primary, spec.clone())?;
            let raw = AsarOverlay::new(open_header(&self.primary.path)?).apply(spec)?;
            Ok((raw, skipped))
        })
    }

    pub(super) fn probe_plugin(
        &self,
        config: ExpectedPlugin<'_>,
        language: Option<&AsarOverlay>,
    ) -> Result<Vec<String>, WorkbenchError> {
        on_parser_stack(|| {
            let stock = open_header(&self.primary.path)?;
            let view = language.map_or(&stock, AsarOverlay::view);
            let (spec, skipped) = match config {
                ExpectedPlugin::Claude(c) => {
                    let plan =
                        adapter_claude::portal_patch::plan_on_view(view, c, &memory_replacement)?;
                    (plan.spec, plan.analysis_degradations)
                }
                ExpectedPlugin::Antigravity(c) => (
                    adapter_antigravity::portal_patch::plan_on_view(view, c, &memory_replacement)?
                        .spec,
                    vec![],
                ),
                ExpectedPlugin::Codex(assets, policy) => {
                    use adapter_codex::account_portal::*;
                    let exe = self
                        .exe
                        .as_ref()
                        .ok_or_else(|| WorkbenchError::precondition("缺少侧栏主程序。"))?;
                    let path = &self.target.primary_asar;
                    let webview = sidebar_webview_sha256(path)?;
                    let version = verified_plan_version(
                        path,
                        &self.primary.original_sha,
                        &exe.original_sha,
                        webview.as_deref(),
                    )?;
                    let mut skipped = vec![];
                    if serde_json::to_value(policy)
                        .ok()
                        .is_some_and(|v| v["windowsMenu"] == true)
                        && inspect_sidebar_layout_in_parsed(view)?
                            .windows_menu
                            .is_none()
                    {
                        skipped.push("windows_menu".to_owned());
                    }
                    (
                        plan_on_view(
                            view,
                            policy,
                            assets,
                            version,
                            self.target.exe_path.as_deref(),
                        )?,
                        skipped,
                    )
                }
            };
            let flat = AsarOverlay::new(view.clone()).apply(spec)?.into_spec();
            checked_overlay(stock, flat)?;
            Ok(skipped)
        })
    }
}

pub(super) fn pack(
    coord: &OperationCoordinator,
    app: TargetApp,
    intent: &Intent,
) -> Option<(LocalizationPack, BrandTitleMode)> {
    if intent.custom_language.is_some() {
        let saved = intent.custom_snapshot.as_ref()?;
        return Some((language::restore_pack(coord, app, saved).ok()?, saved.brand));
    }
    let (locale, brand) = intent
        .language
        .as_ref()
        .map(|l| (l.locale, l.brand))
        .unwrap_or((PackLocale::ZhCn, BrandTitleMode::English));
    Some((
        coord.resolve_localization_pack(None, app, locale).ok()?.0,
        brand,
    ))
}
