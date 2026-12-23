use super::*;
use crate::coordinator::{AntigravityLocalizeOptions, ClaudeLocalizeOptions, CodexLocalizeOptions};
use electron_state::{BaselineProvenance, InstallBaselineState};

#[cfg(test)]
#[path = "reconcile_tests.rs"]
mod tests;

pub(super) struct Run<'a> {
    pub coordinator: &'a OperationCoordinator,
    pub process: &'a dyn ProcessProbe,
    pub plugins: &'a dyn PluginHost,
    pub feed: &'a CompatibilityFeed,
    pub settings: Settings,
}

struct Client<'a> {
    app: TargetApp,
    version: Option<&'a str>,
    kind: &'a str,
    path: Option<&'a str>,
    localized: bool,
    backed: bool,
    marked: bool,
}

fn clients(scan: &AllAppsScanReport) -> [Client<'_>; 3] {
    let c = &scan.codex;
    let l = &scan.claude;
    let a = &scan.antigravity;
    [
        Client {
            app: TargetApp::Codex,
            version: c.app_version.as_deref(),
            kind: &c.install_kind,
            path: c.asar_path.as_deref(),
            localized: c.localized,
            backed: c.has_backup,
            marked: c.portal_installed,
        },
        Client {
            app: TargetApp::Claude,
            version: l.app_version.as_deref(),
            kind: &l.install_kind,
            path: l
                .app_asar_path
                .as_deref()
                .or(l.frontend_asar_path.as_deref()),
            localized: l.localized,
            backed: l.has_backup,
            marked: l.portal_installed,
        },
        Client {
            app: TargetApp::Antigravity,
            version: a.app_version.as_deref(),
            kind: &a.install_kind,
            path: a.asar_path.as_deref(),
            localized: a.localized,
            backed: a.has_backup,
            marked: a.portal_installed,
        },
    ]
}

#[derive(Clone, Copy)]
struct Probe {
    installed: bool,
    outdated: bool,
}

fn probe_plugin(app: TargetApp, path: &Path, host: &dyn PluginHost) -> Option<Probe> {
    // Probe results are hints for the UI only. The transactional planners run
    // again under lock, including the launcher's embedded ASAR hash check.
    match app {
        TargetApp::Codex => {
            adapter_codex::account_portal::probe_plugin_with_assets(path, host.codex_assets())
                .ok()
                .map(|p| Probe {
                    installed: p.installed,
                    outdated: p.outdated,
                })
        }
        TargetApp::Claude => adapter_claude::portal_patch::probe_plugin(path)
            .ok()
            .map(|p| Probe {
                installed: p.installed,
                outdated: p.outdated,
            }),
        TargetApp::Antigravity => adapter_antigravity::portal_patch::probe_plugin(path)
            .ok()
            .map(|p| Probe {
                installed: p.installed,
                outdated: p.outdated,
            }),
    }
}

#[derive(Default)]
pub(super) struct RunState {
    versions: HashMap<TargetApp, (String, Option<String>)>,
    probes: HashMap<TargetApp, (String, Option<Probe>)>,
    retry: HashMap<TargetApp, (String, Instant)>,
}

impl RunState {
    pub(super) fn inspect(
        &mut self,
        run: &Run<'_>,
        scan: &AllAppsScanReport,
    ) -> (Vec<ClientCompatibility>, bool) {
        let mut changed = false;
        let mut reports = Vec::new();
        for client in clients(scan) {
            let version = client.version.map(str::to_owned);
            let identity = (client.path.unwrap_or_default().to_owned(), version.clone());
            changed |= self
                .versions
                .insert(client.app, identity.clone())
                .is_some_and(|prior| prior != identity);
            let mut status = ClientCompatibility {
                app: client.app.as_str().into(),
                version,
                match_kind: "unknown".into(),
                localization: "unknown".into(),
                plugin: "unsupported".into(),
                plugin_revision: 0,
                message: None,
            };
            if client.kind == "msix-store" {
                status.localization = "unsupported".into();
                status.message = Some("商店目录只读，请先创建受管便携副本。".into());
            } else if let Some(asar) = client.path {
                match self.check_client(run, &client, Path::new(asar), &mut status) {
                    Ok(written) => changed |= written,
                    Err(_) => {
                        status.match_kind = "unknown".into();
                        status.message =
                            Some("无法安全识别当前安装或本地记录，请重新扫描。".into());
                    }
                }
            } else {
                status.message = Some("未找到可检查的客户端。".into());
            }
            reports.push(status);
        }
        (reports, changed)
    }

    fn check_client(
        &mut self,
        run: &Run<'_>,
        client: &Client<'_>,
        path: &Path,
        status: &mut ClientCompatibility,
    ) -> Result<bool, WorkbenchError> {
        let coord = run.coordinator;
        let app = client.app;
        let target = coord.resolve_install_target_from_asar(app.as_str(), path)?;
        if let Some(reason) = electron_state::macos_bundle_write_restriction(&target) {
            status.match_kind = "blocked".into();
            status.localization = "blocked".into();
            status.message = Some(reason.into());
            return Ok(false);
        }
        let parsed = asar_core::open_header(&target.primary_asar)?;
        let version = parsed.extract_package_version();
        let Some(version) = version
            .as_deref()
            .map(|s| s.trim().trim_start_matches(['v', 'V']))
            .filter(|v| Some(*v) == client.version && compare_dotted_versions(v, v).is_some())
        else {
            status.message = Some("暂时无法核对内部版本，已暂停自动恢复。".into());
            return Ok(false);
        };
        let stamp = format!(
            "{}:{}:{}",
            run.feed.revision,
            version,
            parsed.header_sha256()
        );
        let policy = Policy::resolve(coord, run.feed, &target, Some(version))?;
        let enabled = cfg!(windows)
            && run.plugins.enabled(app)
            && (app != TargetApp::Codex || client.kind == "portable");
        let probe = if enabled && policy.plugin {
            if let Some((_, result)) = self.probes.get(&app).filter(|(key, _)| key == &stamp) {
                *result
            } else {
                let result = probe_plugin(app, &target.primary_asar, run.plugins);
                self.probes.insert(app, (stamp.clone(), result));
                result
            }
        } else {
            None
        };
        let history = preferences::key(coord, &target)?;
        let has_plugin = client.marked || probe.is_some_and(|p| p.installed);
        let intent = if !history.try_exists()? && client.backed && (client.localized || has_plugin)
        {
            // Migration from versions without history. A combined backup flag alone
            // cannot distinguish a plugin-only installation from a localization.
            let mut first = Intent::default();
            if has_plugin && enabled && probe.is_some_and(|p| p.installed) {
                first.plugin = Some(Plugin {
                    version: version.into(),
                    revision: 1,
                });
            }
            if client.localized {
                first.language = Some(Language {
                    version: version.into(),
                    locale: PackLocale::ZhCn,
                    brand: BrandTitleMode::English,
                    patch_config: false,
                    manifest: None,
                });
            }
            preferences::update(&history, |current: &mut Intent| {
                if *current == Intent::default() {
                    *current = first;
                }
            })?
        } else {
            preferences::read::<Intent>(&history)?
        };

        let translated = client.localized && client.backed;
        status.match_kind = if policy.upgrade_manager || (!policy.localization && !policy.plugin) {
            "blocked"
        } else if policy.verified {
            "verified"
        } else {
            "dynamic"
        }
        .into();
        status.localization = if !policy.localization {
            "blocked"
        } else if translated {
            "installed"
        } else {
            "available"
        }
        .into();
        let revision = intent.plugin.as_ref().map_or(0, |p| p.revision);
        status.plugin_revision = if has_plugin { revision } else { 0 };
        status.plugin = if !enabled {
            "unsupported"
        } else if !policy.plugin {
            "blocked"
        } else if probe.is_none() && has_plugin {
            "damaged"
        } else if probe.is_none() {
            "unsupported"
        } else if has_plugin && (probe.is_some_and(|p| p.outdated) || revision < policy.revision) {
            "outdated"
        } else if has_plugin {
            "installed"
        } else {
            "available"
        }
        .into();
        if !policy.localization || (enabled && !policy.plugin) {
            status.message = Some(policy.blocked_message().into());
        } else if enabled && probe.is_none() {
            status.message = Some("无法唯一识别插件入口，请保留原文件并等待适配。".into());
        }
        let newer = |old: &str| compare_dotted_versions(version, old) == Some(Ordering::Greater);
        let language = intent.language.as_ref().filter(|l| {
            policy.localization
                && (newer(&l.version)
                    || (translated
                        && run.feed.manifest_sha256.is_some()
                        && l.manifest != run.feed.manifest_sha256
                        && coord
                            .resolve_localization_pack(None, app, l.locale)
                            .is_ok_and(|(_, source)| {
                                source == crate::pack_updates::SIGNED_CHANNEL
                            })))
        });
        let plugin = enabled
            && policy.plugin
            && probe.is_some()
            && intent.plugin.as_ref().is_some_and(|p| {
                newer(&p.version)
                    || (p.version == version && has_plugin && status.plugin == "outdated")
            });
        if language.is_none() && !plugin {
            return Ok(false);
        }
        if !automatic_allowed(coord, run.feed, run.settings) {
            let reason =
                if run.settings.auto_restore && run.feed.configured && run.feed.revision == 0 {
                    "已保留功能选择，等待验证兼容规则后恢复。"
                } else {
                    "保留之前的功能选择，自动恢复已暂停。"
                };
            status.defer(language.is_some(), plugin, reason);
            return Ok(false);
        }
        if self.retry.get(&app).is_some_and(|(prior, when)| {
            prior == &stamp && when.elapsed() < Duration::from_secs(600)
        }) {
            status.defer(
                language.is_some(),
                plugin,
                "上次恢复未完成，稍后重试或手动更新。",
            );
            return Ok(false);
        }
        if coord.operation_snapshot().busy
            || crate::process_guard::check_app_processes_for_target_with_probe(
                &target.app,
                Some(&target.install_root),
                target.exe_path.as_deref(),
                run.process,
            )
            .blocking
        {
            status.defer(
                language.is_some(),
                plugin,
                "客户端或其他任务正在运行，退出后自动重试。",
            );
            return Ok(false);
        }

        let verifier = coord.signature_verifier_for(&target.app);
        let baseline = coord.inspect_baseline(&target, verifier.as_ref())?;
        if baseline.app_version != version || !trusted_for_recovery(&baseline) {
            status.defer(
                language.is_some(),
                plugin,
                "需要核对官方签名与版本基线，请在应用管理中检查。",
            );
            return Ok(false);
        }
        if preferences::read::<Intent>(&history)? != intent {
            status.defer(language.is_some(), plugin, "本地选择已改变，等待重新检查。");
            return Ok(false);
        }
        // Reuse the same on-disk validation, locks, process checks, backups and WAL
        // as manual operations. Never close a client or accept a new local baseline.
        let mut changed = false;
        if let Some(language) = language {
            match recovery::apply(
                &history,
                version,
                run.feed.revision,
                recovery::Feature::Language(language.clone()),
                || run.localize(&target, app, language),
            ) {
                Ok(Some(notice)) => {
                    status.localization = "deferred".into();
                    status.message = Some(notice.into());
                }
                Ok(None) => status.localization = "restored".into(),
                Err(error) => {
                    status.localization = failed_state(&error).into();
                    if plugin {
                        status.plugin = "deferred".into();
                    }
                    status.message =
                        Some("自动汉化未完成，已暂停后续操作，请检查客户端和备份。".into());
                    self.retry.insert(app, (stamp, Instant::now()));
                    return Ok(false);
                }
            }
            changed = true;
        }
        if let Some(choice) = intent.plugin.filter(|_| plugin) {
            match recovery::apply(
                &history,
                version,
                run.feed.revision,
                recovery::Feature::Plugin(choice),
                || run.plugins.install(app, path),
            ) {
                Ok(()) => {
                    status.plugin = "restored".into();
                    status.plugin_revision = policy.revision;
                    changed = true;
                }
                Err(error) => {
                    status.plugin = failed_state(&error).into();
                    status.message = Some("插件恢复未完成，已保留其他已成功的操作。".into());
                    self.retry.insert(app, (stamp, Instant::now()));
                    return Ok(changed);
                }
            }
        }
        self.retry.remove(&app);
        if changed {
            self.probes.remove(&app);
        }
        Ok(changed)
    }
}

// Use the same comparison as a plugin removal, only once for pre-history installs.
pub(super) fn combined_localization(
    coord: &OperationCoordinator,
    app: TargetApp,
    target: &InstallTargetFiles,
    parsed: &asar_core::ParsedAsar,
) -> Result<bool, WorkbenchError> {
    let (root_id, dir) = coord.shared_state.install_dir_for(&target.install_root)?;
    let backups = coord.shared_state.backups_dir_for(&dir);
    Ok(match app {
        TargetApp::Codex => {
            adapter_codex::account_portal::installed_sidebar_info(&target.primary_asar, None)
                .ok()
                .flatten()
                .filter(|info| info.schema_version >= 3)
                .is_some_and(|info| {
                    coord.has_coexisting_codex_localization(
                        &root_id,
                        &backups,
                        target,
                        None,
                        info.main_chunk.as_deref(),
                    )
                })
        }
        TargetApp::Claude => {
            crate::coordinator::has_coexisting_claude_localization(&backups, target)
        }
        TargetApp::Antigravity => {
            adapter_antigravity::portal_patch::inspect_antigravity_portal_in_archive(parsed)
                .is_ok_and(|p| p.1)
        }
    })
}

fn failed_state(error: &WorkbenchError) -> &'static str {
    if matches!(
        error.code,
        ErrorCode::ProcessRunning | ErrorCode::OperationBusy
    ) {
        "deferred"
    } else {
        "failed"
    }
}

pub(super) fn trusted_for_recovery(baseline: &electron_state::BaselineClassification) -> bool {
    match baseline.state {
        InstallBaselineState::VerifiedOfficialBaseline
        | InstallBaselineState::VerifiedUpstreamUpgrade => true,
        InstallBaselineState::PatchedByCca => baseline
            .active_backup
            .as_ref()
            .is_some_and(|b| b.baseline_provenance == BaselineProvenance::VerifiedOfficialBaseline),
        _ => false,
    }
}

impl ClientCompatibility {
    fn defer(&mut self, language: bool, plugin: bool, reason: &str) {
        if language {
            self.localization = "deferred".into();
        }
        if plugin {
            self.plugin = "deferred".into();
        }
        self.message = Some(reason.into());
    }
}

impl Run<'_> {
    fn localize(
        &self,
        target: &InstallTargetFiles,
        app: TargetApp,
        language: &Language,
    ) -> Result<Option<&'static str>, WorkbenchError> {
        if !language.locale.is_bundled() {
            return Err(WorkbenchError::precondition(
                "此发行版未包含原有的汉化语言。",
            ));
        }
        let tx = tx_engine::next_tx_id("upgrade-localize");
        let verifier = self.coordinator.signature_verifier_for(app.as_str());
        let loc = language.locale;
        match app {
            TargetApp::Codex => self
                .coordinator
                .execute_guarded_codex_localize(
                    target,
                    &CodexLocalizeOptions {
                        locale: loc,
                        patch_config_toml: language.patch_config,
                        ..Default::default()
                    },
                    &tx,
                    verifier.as_ref(),
                    self.process,
                )
                .map(|result| result.language_notice()),
            TargetApp::Claude => self
                .coordinator
                .execute_guarded_claude_localize(
                    target,
                    &ClaudeLocalizeOptions {
                        locale: loc,
                        override_pack_dir: None,
                    },
                    &tx,
                    verifier.as_ref(),
                    self.process,
                )
                .map(|_| None),
            TargetApp::Antigravity => self
                .coordinator
                .execute_guarded_antigravity_localize(
                    target,
                    &AntigravityLocalizeOptions {
                        locale: loc,
                        brand_title_mode: language.brand,
                        clear_caches: false,
                        ..Default::default()
                    },
                    &tx,
                    verifier.as_ref(),
                    self.process,
                )
                .map(|_| None),
        }
    }
}
