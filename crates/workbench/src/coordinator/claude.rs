//! M2.2: Guarded Claude Desktop (3P API mode) dual-ASAR localization and restore use cases.
//!
//! Enforces the complete M1 safety pipeline:
//! `PathGuard` -> `OperationPhaseGuard` -> `TargetLock` -> lock-inner journal re-read
//! -> `ProcessGuard` (blocking both `Claude.exe` and `cowork-svc.exe`) -> verified `i18n-pack`
//! -> structural-trap-safe dual-ASAR (`app.asar` + optional `ion-dist.asar`) planning
//! -> version-bound `BackupSet` + `Claude.exe` dual-hash sync + WAL commit & audit.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use adapter_claude::{plan_claude_asar_files, JsLiteralPatchStats as ClaudeJsLiteralPatchStats};

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLocalizeOptions {
    pub locale: PackLocale,
    pub override_pack_dir: Option<PathBuf>,
}

impl Default for ClaudeLocalizeOptions {
    fn default() -> Self {
        Self {
            locale: PackLocale::ZhCn,
            override_pack_dir: None,
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLocalizeResult {
    pub patch: VersionedPatchResult,
    pub primary_stats: ClaudeJsLiteralPatchStats,
    pub secondary_stats: Option<ClaudeJsLiteralPatchStats>,
    pub total_stats: ClaudeJsLiteralPatchStats,
    pub patched_primary_entries: Vec<String>,
    pub patched_secondary_entries: Vec<String>,
    pub pack_version: String,
    pub pack_source_kind: String,
    /// Only Ion's unavailable main catalog counts here. A JS-only renderer
    /// and intentionally protected structural literals are both normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ion_catalog_unavailable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skipped_message_count: Option<u32>,
}

impl ClaudeLocalizeResult {
    pub(crate) fn language_notice(&self) -> Option<String> {
        let mut notice = String::new();
        if self.ion_catalog_unavailable == Some(true) {
            notice.push_str("Claude 仅完成部分汉化，未能加载前端主词库，部分界面可能仍显示英文。");
        }
        if let Some(count) = self.skipped_message_count.filter(|n| *n > 0) {
            notice.push_str(&format!("{count} 条消息参数不匹配，已保留原文。"));
        }
        (!notice.is_empty()).then_some(notice)
    }
}

impl OperationCoordinator {
    /// M2.2: Full guarded Claude Desktop (3P API mode) dual-ASAR localization transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_claude_localize(
        &self,
        target: &InstallTargetFiles,
        options: &ClaudeLocalizeOptions,
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudeLocalizeResult, WorkbenchError> {
        let session = self.begin_mutation(
            target,
            InstallMutation::Localize(TargetApp::Claude),
            tx_id,
            options.override_pack_dir.as_deref(),
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;

        // Load verified i18n pack (explicit override, managed hot-update override, or builtin).
        let (pack, pack_source_kind) = self.requested_language_pack(
            options.override_pack_dir.as_deref(),
            session.adapter.kind,
            options.locale,
        )?;
        session.phase.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let driver = ClientDriver::open(self, &session, sig_verifier)?;
        let sink = asar_core::spooled_replacements(scratch.path());
        let primary = &driver.primary;
        let secondary = &driver.secondary;
        let mut plan = i18n_pack::js_patch::with_analysis_cache_writes(|| {
            plan_claude_asar_files(
                &primary.path,
                secondary.as_ref().map(|s| s.path.as_path()),
                &pack,
                &asar_core::spooled_replacements(scratch.path()),
            )
        })?;

        let layers = driver.layers(
            std::mem::take(&mut plan.primary_spec),
            plan.secondary_spec.take(),
        )?;
        let (archives, _) = driver.keep_plugin(layers, &sink)?;
        let choice = self.language_choice(
            &pack,
            crate::BrandTitleMode::English,
            false,
            options.override_pack_dir.as_deref(),
            &pack_source_kind,
        )?;

        if archives.unchanged() {
            plan.total_stats.already_localized_count += plan.total_stats.replaced_count;
            plan.total_stats.replaced_count = 0;
            plan.patched_primary_entries.clear();
            plan.patched_secondary_entries.clear();
        }
        let mut note = format!(
            "Claude Desktop 汉化（词库 {} / {}，替换 {} 处，跳过结构陷阱 {} 处，主包 {} 文件 / 前端包 {} 文件）",
            plan.pack_version,
            pack_source_kind,
            plan.total_stats.replaced_count,
            plan.total_stats.skipped_trap_count,
            plan.patched_primary_entries.len(),
            plan.patched_secondary_entries.len(),
        );

        let ion_catalog_unavailable = plan.ion_catalog_unavailable().then_some(true);
        if ion_catalog_unavailable.is_some() {
            note.push_str("，未能加载前端主词库，部分界面可能仍显示英文");
        }
        let mismatches = plan
            .analysis_degradations
            .iter()
            .filter_map(|reason| reason.strip_prefix("i18n-arguments:"))
            .collect::<Vec<_>>();
        if !mismatches.is_empty() {
            let ids = mismatches
                .iter()
                .take(5)
                .map(|s| s.chars().take(80).collect::<String>())
                .collect::<Vec<_>>();
            note.push_str(&format!(
                "，{} 条消息参数不匹配，已保留原文（{}）",
                mismatches.len(),
                ids.join("、")
            ));
        }
        let existing =
            if archives.unchanged() && tx_engine::fault_injection::current() == CrashPoint::None {
                self.verified_noop(&session, sig_verifier, "localize", &note, || {
                    format!("幂等复核通过（零字节重写）；{note}")
                })?
            } else {
                None
            };
        let patch = if let Some(patch) = existing {
            patch
        } else {
            let patch =
                self.commit_archives(&session, &archives, &[], None, sig_verifier, &note)?;
            session.enter_finishing()?;
            self.clear_client_code_cache(&session.target);
            patch
        };
        self.remember_compatibility(&session.target, choice);
        Ok(ClaudeLocalizeResult {
            patch,
            primary_stats: plan.primary_stats,
            secondary_stats: plan.secondary_stats,
            total_stats: plan.total_stats,
            patched_primary_entries: plan.patched_primary_entries,
            patched_secondary_entries: plan.patched_secondary_entries,
            pack_version: plan.pack_version,
            pack_source_kind,
            ion_catalog_unavailable,
            skipped_message_count: (!mismatches.is_empty())
                .then(|| u32::try_from(mismatches.len()).unwrap_or(u32::MAX)),
        })
    }

    /// M2.2: Guarded Claude Desktop restore transaction (restores both `app.asar`, optional
    /// `ion-dist.asar`, and `Claude.exe` from the version-bound `BackupSet`).
    pub fn execute_guarded_claude_restore(
        &self,
        target: &InstallTargetFiles,
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<TxJournal, WorkbenchError> {
        if target.app != "claude" {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "execute_guarded_claude_restore 仅适用于 Claude 安装目标。",
            ));
        }
        self.execute_guarded_restore(target, &[], tx_id, sig_verifier, probe)
    }
}
