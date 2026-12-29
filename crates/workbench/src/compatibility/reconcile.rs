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

impl RecoveryPlugin {
    pub fn expected(&self) -> ExpectedPlugin<'_> {
        match self {
            Self::Claude(config) => ExpectedPlugin::Claude(config),
            Self::Antigravity(config) => ExpectedPlugin::Antigravity(config),
            Self::Codex(assets, policy) => ExpectedPlugin::Codex(*assets, policy),
        }
    }

    fn native_module(&self) -> Result<Option<(String, Option<String>)>, WorkbenchError> {
        self.expected().native_module()
    }

    fn fingerprint(&self) -> Result<String, WorkbenchError> {
        let data = match self {
            Self::Claude(config) => serde_json::to_vec(config),
            Self::Antigravity(config) => serde_json::to_vec(config),
            Self::Codex(assets, policy) => serde_json::to_vec(&(
                policy,
                tx_engine::sha256_hex(assets.main),
                tx_engine::sha256_hex(assets.preload),
                assets.route_switch.map(|(script, addon)| {
                    (tx_engine::sha256_hex(script), tx_engine::sha256_hex(addon))
                }),
            )),
        }
        .map_err(|_| WorkbenchError::precondition("插件配置无法验证。"))?;
        Ok(tx_engine::sha256_hex(&data))
    }

    fn matches_app(&self, app: TargetApp) -> bool {
        matches!(
            (self, app),
            (Self::Codex(..), TargetApp::Codex)
                | (Self::Claude(_), TargetApp::Claude)
                | (Self::Antigravity(_), TargetApp::Antigravity)
        )
    }
}

fn probe_plugin(
    app: TargetApp,
    path: &Path,
    host: &dyn PluginHost,
    expected: Option<&RecoveryPlugin>,
) -> Option<Probe> {
    // Probe results are hints for the UI only. The transactional planners run
    // again under lock, including the launcher's embedded ASAR hash check.
    if let Some(config) = expected {
        if !config.matches_app(app) {
            return None;
        }
        let (installed, outdated) = match config {
            RecoveryPlugin::Codex(assets, policy) => {
                let p =
                    adapter_codex::account_portal::probe_plugin_for_policy(path, *assets, policy)
                        .ok()?;
                (p.installed, p.outdated)
            }
            RecoveryPlugin::Claude(config) => {
                let p = adapter_claude::portal_patch::probe_plugin_for_config(path, config).ok()?;
                (p.installed, p.outdated)
            }
            RecoveryPlugin::Antigravity(config) => {
                let p = adapter_antigravity::portal_patch::probe_plugin_for_config(path, config)
                    .ok()?;
                (p.installed, p.outdated)
            }
        };
        return Some(Probe {
            installed,
            outdated,
        });
    }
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

#[derive(Clone, Default)]
struct ProbeReport {
    plugin: Option<Probe>,
    language_failed: bool,
    skipped: Vec<String>,
    plugin_skipped: Vec<String>,
}

struct Review<'a> {
    baseline: &'a electron_state::BaselineClassification,
    host: &'a str,
    policy: Policy,
    pack: Option<&'a i18n_pack::LocalizationPack>,
    intent: &'a Intent,
    plugin: Option<&'a RecoveryPlugin>,
    native: &'a Option<(String, Option<String>)>,
    plugin_enabled: bool,
    addon: Option<&'static [u8]>,
}

fn probe_stamp(
    run: &Run<'_>,
    target: &InstallTargetFiles,
    version: &str,
    root_id: &str,
    review: &Review<'_>,
) -> Result<String, WorkbenchError> {
    let webview = if target.app == "codex" {
        let path = target.primary_asar.with_file_name("webview.asar");
        if path.try_exists()? {
            Some((
                adapter_codex::account_portal::sidebar_webview_sha256(&target.primary_asar)?,
                asar_core::compute_unpacked_tree_digest(&path)?,
            ))
        } else {
            None
        }
    } else {
        None
    };
    let baseline = review.baseline;
    let backup = baseline
        .active_backup
        .as_ref()
        .map(|b| (&b.backup_id, &b.last_patched_files, &b.files));
    let policy = review.policy;
    let stamp = serde_json::to_vec(&(
        root_id,
        version,
        (
            &baseline.current_file_hashes,
            &baseline.current_header_hashes,
            &baseline.unpacked_tree_digest,
            &baseline.signature_status,
            &baseline.state,
            backup,
        ),
        webview,
        review.host,
        (
            std::env::consts::ARCH,
            std::env::consts::OS,
            env!("CARGO_PKG_VERSION"),
        ),
        (
            review.intent,
            review.pack.map(|p| p.fingerprint_sha256()).transpose()?,
            &run.feed.manifest_sha256,
        ),
        (
            review.plugin_enabled,
            review.plugin.map(RecoveryPlugin::fingerprint).transpose()?,
            review.native,
            review.addon.map(tx_engine::sha256_hex),
        ),
        (
            policy.exact,
            policy.localization,
            policy.plugin,
            policy.revision,
            policy.verified,
        ),
        (
            run.feed.revision,
            run.feed.veto_floor,
            run.feed.expired,
            run.feed.pending_assets,
            run.feed.confirmed_expiry,
        ),
    ))
    .map_err(|_| WorkbenchError::precondition("无法计算兼容性探测摘要。"))?;
    Ok(tx_engine::sha256_hex(&stamp))
}

fn summarize_skips(skipped: &[String]) -> Vec<String> {
    // Only stable, localized labels cross IPC. Archive paths, translation
    // keys and parser diagnostics can contain identifying strings.
    let mut labels = std::collections::BTreeSet::new();
    for raw in skipped {
        // The dependency inventory also lists unparsed assets (images, native
        // executables and vendor compile caches). These are not edits. A
        // bytecode refusal from an actual enhancement has its own group ID.
        if let Some((path, reason)) = raw.rsplit_once(':') {
            if matches!(
                reason,
                "unreadable"
                    | "unpacked"
                    | "symlink"
                    | "size_budget_bounded_imports"
                    | "size_budget_exceeded"
            ) && !matches!(
                path.rsplit('.').next(),
                Some("js" | "mjs" | "cjs" | "jsx" | "ts" | "cts" | "mts" | "tsx" | "json")
            ) {
                continue;
            }
        }
        let group = if raw.contains("model_hooks") || raw.contains("模型") {
            "模型选择"
        } else if raw.contains("token_count") {
            "输入用量统计"
        } else if raw.contains("subscription") {
            "订阅状态"
        } else if raw.contains("reviewed") {
            "审阅提示"
        } else if raw.contains("secret") || raw.contains("gated") {
            "短消息翻译"
        } else if raw.contains("usage") || raw.contains("用量") {
            "用量菜单"
        } else if raw.contains("菜单") || raw.contains("windows_menu") {
            "原生菜单"
        } else if raw.contains("i18n") || raw.contains("ICU") {
            "部分界面译文"
        } else if raw.contains("renderer") || raw.contains("渲染") {
            "渲染界面增强"
        } else {
            "部分脚本翻译"
        };
        let reason = if raw.contains("bytecode") || raw.contains("字节码") || raw.contains(".jsc")
        {
            "（存在编译字节码）"
        } else {
            ""
        };
        labels.insert(format!("{group}{reason}"));
    }
    labels.into_iter().collect()
}

#[derive(Default)]
pub(super) struct RunState {
    expiry: Option<ExpiryProof>,
    versions: HashMap<TargetApp, (String, Option<String>)>,
    probes: HashMap<(TargetApp, String), (String, ProbeReport, Instant)>,
    retry: HashMap<TargetApp, (String, Instant)>,
}

const SIGNATURE_PENDING: &str = "官方签名检查暂未完成，已暂停自动恢复。请稍后重试。";

impl RunState {
    pub(super) fn review_expiry(
        &mut self,
        coord: &OperationCoordinator,
        feed: &CompatibilityFeed,
    ) -> Result<bool, WorkbenchError> {
        let actual = ExpiryProof::read(coord, feed);
        if feed.confirmed_expiry && (actual.is_none() || self.expiry != actual) {
            return Err(WorkbenchError::precondition(
                "兼容规则或已验证词库发生变化，请重新检查后确认。",
            ));
        }
        self.expiry = actual;
        Ok(self.expiry.is_some())
    }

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
                instance_id: scan
                    .capabilities
                    .iter()
                    .find(|c| c.app == client.app)
                    .and_then(|c| c.instance_id.clone()),
                version,
                preferred_locale: None,
                probe_level: None,
                skipped_enhancements: None,
                match_kind: "unknown".into(),
                localization: "unknown".into(),
                plugin: "unsupported".into(),
                plugin_revision: 0,
                message: None,
            };
            if client.kind == "msix-store" {
                status.localization = "unsupported".into();
                status.message = Some("商店目录只读，请先创建受管便携副本。".into());
            } else if matches!(client.kind, "linux-system" | "linux-appimage") {
                status.localization = "unsupported".into();
                status.message = Some("系统包或只读挂载仅供检查，请切换到可写副本。".into());
            } else if let Some(asar) = client.path {
                match self.check_client(run, &client, Path::new(asar), &mut status) {
                    Ok(written) => changed |= written,
                    Err(error) if error.signature_pending => {
                        status.match_kind = "unknown".into();
                        status.defer(
                            true,
                            cfg!(windows) && run.plugins.enabled(client.app),
                            SIGNATURE_PENDING,
                        );
                    }
                    Err(_) => {
                        status.match_kind = "unknown".into();
                        status.explain("无法安全识别当前安装或本地记录，请重新扫描。");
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
        // Protect the selected installation for the entire decision and
        // commit. A cached report may still describe a valid inactive root.
        let _selection = coord.hold_selection(app.as_str())?;
        let target = coord.resolve_install_target_from_asar(app.as_str(), path)?;
        if coord
            .require_active_root(app.as_str(), &target.install_root)
            .is_err()
        {
            status.explain("已切换安装副本，请重新扫描。");
            return Ok(false);
        }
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
            .filter(|v| compare_dotted_versions(v, v).is_some())
            .map(policy::unprefixed)
            .filter(|v| Some(*v) == client.version)
        else {
            status.message = Some("暂时无法核对内部版本，已暂停自动恢复。".into());
            return Ok(false);
        };
        let mut policy = Policy::resolve(coord, run.feed, &target, Some(version))?;
        let history = preferences::key(coord, &target)?;
        let intent = preferences::read::<Intent>(&history)?;
        let handoff = handoff::Authorization::resolve(coord, &target, &history, version, &intent)?;
        let revision_ahead = intent
            .plugin
            .as_ref()
            .is_some_and(|p| p.revision > policy.revision);
        if revision_ahead {
            policy.plugin = false;
        }
        let enabled = cfg!(windows)
            && run.plugins.enabled(app)
            && (app != TargetApp::Codex || client.kind == "portable");
        // Deriving expected configuration never deploys the native module.
        let binary = if enabled && policy.plugin {
            run.plugins.native_addon(app, path)
        } else {
            Ok(None)
        };
        let addon = binary.as_ref().ok().copied().flatten();
        let requested = if enabled && policy.plugin {
            binary.and_then(|bytes| run.plugins.recovery_plugin(app, bytes))
        } else {
            Ok(None)
        };
        let expected = requested.as_ref().ok().and_then(Option::as_ref);
        let legacy_codex = app == TargetApp::Codex
            && adapter_codex::account_portal::needs_sidebar_stock_restore(&parsed)?;
        let (_, root_id) = tx_engine::canonical_install_root_id(&target.install_root)?;
        if status.instance_id.as_ref().is_some_and(|id| id != &root_id) {
            return Err(WorkbenchError::precondition("已切换安装副本，请重新扫描。"));
        }
        status.instance_id = Some(root_id.clone());
        let module = expected
            .map(RecoveryPlugin::native_module)
            .transpose()?
            .flatten();
        let stale_module = module
            .as_ref()
            .is_some_and(|(expected, actual)| actual.as_ref() != Some(expected));
        let plugin_enabled = enabled && policy.plugin && requested.is_ok();
        let verifier = coord.signature_verifier_for(&target.app);
        let baseline = coord.inspect_baseline(&target, verifier.as_ref())?;
        let host = crate::coordinator::archive_guard::host_fingerprint(&target);
        let pack = policy
            .localization
            .then(|| probe::pack(coord, app, &intent))
            .flatten();
        let review = Review {
            baseline: &baseline,
            host: host.as_deref().unwrap_or("invalid"),
            policy,
            pack: pack.as_ref().map(|(p, _)| p),
            intent: &intent,
            plugin: expected,
            native: &module,
            addon,
            plugin_enabled,
        };
        let stamp = probe_stamp(run, &target, version, &root_id, &review)?;
        let eligible = host.is_ok()
            && !matches!(
                baseline.state,
                InstallBaselineState::UnknownModified
                    | InstallBaselineState::UpgradeIncomplete
                    | InstallBaselineState::UnverifiedVersionChange
            );
        // Even on a cache hit, independently verify the active backup. A
        // manifest digest is not evidence that its stored files still exist.
        let inputs = if eligible {
            probe::Inputs::read(coord, &target, &baseline).ok()
        } else {
            None
        };
        let cache_key = (app, root_id.clone());
        let projected = if let Some(inputs) = inputs.as_ref() {
            if let Some((_, report, used)) = self
                .probes
                .get_mut(&cache_key)
                .filter(|(key, _, _)| key == &stamp)
            {
                *used = Instant::now();
                report.clone()
            } else {
                let mut report = ProbeReport::default();
                let language = pack
                    .as_ref()
                    .and_then(|(pack, brand)| inputs.probe_localization(pack, *brand).ok());
                report.language_failed = pack.is_some() && language.is_none();
                if let Some((_, skipped)) = &language {
                    report.skipped.extend_from_slice(skipped);
                }
                if plugin_enabled {
                    let live = probe_plugin(app, &target.primary_asar, run.plugins, expected);
                    let native_ok=addon.is_none_or(|bytes|{
                        (module.is_none() && !matches!(expected,Some(RecoveryPlugin::Codex(assets,_)) if assets.route_switch.is_some()))
                            ||coord.validate_portal_native(&target.app,&target.primary_asar,bytes).is_ok()
                    });
                    let plan = expected
                        .map(|config| {
                            let mut skipped = inputs.probe_plugin(config.expected(), None)?;
                            if let Some((overlay, _)) = &language {
                                skipped
                                    .extend(inputs.probe_plugin(config.expected(), Some(overlay))?);
                            }
                            Ok::<_, WorkbenchError>(skipped)
                        })
                        .transpose();
                    if let Ok(skips) = plan {
                        if native_ok {
                            report.plugin_skipped = summarize_skips(&skips.unwrap_or_default());
                            report.plugin = live.map(|mut result| {
                                result.outdated |= result.installed && stale_module;
                                result
                            });
                        }
                    }
                }
                // A second installation must not evict the first. Keep only
                // one generation per physical copy and bound retired roots.
                const MAX_PROBES: usize = 12;
                if self.probes.len() >= MAX_PROBES && !self.probes.contains_key(&cache_key) {
                    if let Some(oldest) = self
                        .probes
                        .iter()
                        .min_by_key(|(_, (_, _, used))| *used)
                        .map(|(key, _)| key.clone())
                    {
                        self.probes.remove(&oldest);
                    }
                }
                self.probes.insert(
                    cache_key.clone(),
                    (stamp.clone(), report.clone(), Instant::now()),
                );
                report
            }
        } else {
            self.probes.remove(&cache_key);
            ProbeReport {
                language_failed: policy.localization,
                ..Default::default()
            }
        };
        let probe = projected.plugin;
        // A 30 s discovery result can belong to an earlier build at the
        // same path. Use the headers and baseline examined in this pass.
        let live_portal = language::portal_language(coord, app, &target, &parsed, version)?;
        let has_plugin = live_portal.is_some()
            || (legacy_codex && client.marked)
            || probe.is_some_and(|p| p.installed);
        // Legacy marks describe what is installed, but cannot establish
        // consent to replay a plugin or infer the user's original locale.
        status.preferred_locale = intent
            .language
            .as_ref()
            .map(|l| l.locale)
            .or_else(|| intent.custom_snapshot.as_ref().map(|s| s.locale))
            .filter(|locale| locale.is_bundled());

        let translated = if legacy_codex {
            client.localized && client.backed
        } else {
            match baseline.state {
                InstallBaselineState::PatchedByCca => live_portal.unwrap_or(true),
                // A native Mac locale edit can leave the signed bundle unchanged.
                InstallBaselineState::VerifiedOfficialBaseline
                    if app == TargetApp::Codex && cfg!(target_os = "macos") =>
                {
                    coord
                        .scan_backup_status(&target, verifier.as_ref())?
                        .is_patched
                }
                _ => false,
            }
        };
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
        if enabled && revision_ahead && policy.localization {
            status.message = Some("已安装的插件修订号较新，请先更新管理器及兼容规则。".into());
        } else if !policy.localization || (enabled && !policy.plugin) {
            status.message = Some(policy.blocked_message().into());
        } else if enabled && probe.is_none() && !legacy_codex {
            status.message = Some("配置插件未通过预探测，已暂停插件安装。".into());
        } else if !projected.plugin_skipped.is_empty() {
            status.message = Some(format!(
                "配置插件已跳过{}",
                projected.plugin_skipped.join("、")
            ));
        }
        let unsupported = projected.language_failed;
        let skipped = summarize_skips(&projected.skipped);
        status.probe_level = Some(
            if !policy.localization {
                "blocked"
            } else if legacy_codex && unsupported && host.is_ok() {
                "legacy"
            } else if unsupported {
                "unsupported"
            } else if pack.is_none() {
                "unavailable"
            } else if !skipped.is_empty() {
                "L2"
            } else if policy.exact {
                "L0"
            } else {
                "L1"
            }
            .to_owned(),
        );
        status.skipped_enhancements = (!skipped.is_empty()).then_some(skipped);
        if unsupported && !legacy_codex {
            status.localization =
                if baseline.state == InstallBaselineState::UnverifiedVersionChange
                    && host.is_ok()
                    && intent.language.is_some()
                {
                    "deferred"
                } else {
                    "unsupported"
                }
                .into();
            status.explain(if host.is_err() {
                "无法同步客户端归档完整性校验，已停止修改。"
            } else if inputs.is_none() {
                "安装基线或原版备份无法核验，请先检查当前安装。"
            } else {
                "汉化入口或脚本完整性未通过预探测，保留原版。"
            });
        }
        let newer = |old: &str| compare_dotted_versions(version, old) == Some(Ordering::Greater);
        let replacement = handoff.is_some();
        // A finalized WAL can precede the preference rename. A surviving
        // layer on the approved downgrade then has the *old* choice version.
        // Review it again as part of the same composition, including all
        // vetoes, locked authorization checks and the verified no-op path.
        let needs_handoff = |old: &str, present: bool| {
            replacement && (!present || policy::unprefixed(old) != version)
        };
        let custom = intent.custom_language.as_ref().filter(|old| {
            policy.localization && (replacement || old.as_str() == version || newer(old))
        });
        // Validate the referenced snapshot before cooldown, busy or paused
        // returns. Existence alone does not establish its digest, app or locale.
        // The transactional planner repeats the read under the mutation lock.
        let snapshot = custom
            .and(intent.custom_snapshot.as_ref())
            .filter(|snapshot| language::restore_pack(coord, app, snapshot).is_ok());
        let custom_choice = custom
            .filter(|old| newer(old) || needs_handoff(old, translated))
            .zip(snapshot)
            .map(|(version, snapshot)| Language {
                version: version.clone(),
                locale: snapshot.locale,
                brand: snapshot.brand,
                patch_config: snapshot.patch_config,
                manifest: None,
            });
        // A historical version alone cannot authorize switching to a built-in
        // pack. Leave that wish intact while allowing independent plugin work.
        if custom.is_some() && snapshot.is_none() {
            status.localization = "deferred".into();
            status.message = Some(language::UNAVAILABLE.into());
        }
        let desired = if intent.custom_language.is_some() {
            custom_choice.as_ref()
        } else {
            intent.language.as_ref()
        };
        let language = desired.filter(|l| {
            policy.localization
                && (!unsupported || legacy_codex)
                && (newer(&l.version)
                    || needs_handoff(&l.version, translated)
                    || (intent.custom_language.is_none()
                        && translated
                        && run.feed.manifest_sha256.is_some()
                        && l.manifest != run.feed.manifest_sha256
                        && coord
                            .resolve_localization_pack(None, app, l.locale)
                            .is_ok_and(|(_, source)| {
                                source == crate::pack_updates::SIGNED_CHANNEL
                            })))
        });
        // A marker alone never authorizes migration. In particular, do not
        // turn probe failures on arbitrary builds into automatic installations.
        let legacy_rebuild = if legacy_codex {
            let authorized = enabled
                && client.marked
                && policy.plugin
                && intent.plugin.as_ref().is_some_and(|p| {
                    compare_dotted_versions(version, &p.version).is_some_and(|o| !o.is_lt())
                });
            let Some(RecoveryPlugin::Codex(assets, sidebar)) = expected.filter(|_| authorized)
            else {
                if language.is_some() {
                    status.defer(true, false, "旧版侧栏尚未获准升级，已保留原有汉化选择。");
                } else if status.plugin == "damaged" {
                    status.explain("检测到旧版侧栏，请先核对备份和插件授权。");
                }
                return Ok(false);
            };
            // A plugin-only copy need not opt into language recovery. If
            // there is a language layer, rebuilding from stock must either
            // reproduce the user's choice with permission or leave it intact.
            let saved = intent.has_language_on(version);
            if (!policy.localization && (client.localized || saved))
                || (client.localized && !saved && language.is_none())
                || (intent.custom_language.as_deref() == Some(version) && snapshot.is_none())
            {
                status.defer(
                    false,
                    true,
                    "已保留原有汉化，旧版侧栏升级需先确认该版本的语言选择。",
                );
                return Ok(false);
            }
            Some((*assets, sidebar.as_ref()))
        } else {
            None
        };
        let plugin = legacy_rebuild.is_some()
            || (enabled
                && policy.plugin
                && probe.is_some()
                && intent.plugin.as_ref().is_some_and(|p| {
                    newer(&p.version)
                        || needs_handoff(&p.version, has_plugin)
                        || (p.version == version && has_plugin && status.plugin == "outdated")
                }));
        if language.is_none() && !plugin {
            return Ok(false);
        }
        if coord.pending_install_health(app.as_str())? {
            status.defer(language.is_some(), plugin, "请先确认本次安装可以正常启动。");
            return Ok(false);
        }
        if !automatic_allowed(coord, run.feed, run.settings) {
            let reason =
                if run.settings.auto_restore && run.feed.configured && run.feed.revision == 0 {
                    "已保留功能选择，等待验证兼容规则后恢复。"
                } else {
                    "保留之前的功能选择，自动恢复已暂停。"
                };
            status.defer(
                language.is_some(),
                plugin && (run.settings.auto_restore || status.plugin != "outdated"),
                reason,
            );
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

        if let Some((assets, policy)) = legacy_rebuild {
            if coord
                .review_legacy_codex_recovery(&target, version, policy, assets)
                .is_err()
            {
                status.defer(
                    language.is_some(),
                    true,
                    "旧版侧栏缺少可核验的原版备份或适配入口，已暂停自动升级。",
                );
                return Ok(false);
            }
        }
        let verifier = coord.signature_verifier_for(&target.app);
        let baseline = coord.inspect_baseline(&target, verifier.as_ref())?;
        if policy::unprefixed(&baseline.app_version) != version
            || !trusted_for_recovery(&baseline)
            || (legacy_codex && baseline.state != InstallBaselineState::PatchedByCca)
        {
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
        if let Some(receipt) = &handoff {
            if !receipt.matches(&target, &baseline, &intent)? {
                status.defer(
                    language.is_some(),
                    plugin,
                    "健康确认后安装已发生变化，请重新确认。",
                );
                return Ok(false);
            }
        }
        let approval = recovery::Approval {
            expired: if run.feed.confirmed_expiry {
                Some(ExpiryProof::read(coord, run.feed).ok_or_else(|| {
                    WorkbenchError::precondition("已验证词库已变化，请重新确认。")
                })?)
            } else {
                None
            },
            handoff: handoff.clone(),
        };
        // Reuse the same on-disk validation, locks, process checks, backups and WAL
        // as manual operations. Never close a client or accept a new local baseline.
        let mut changed = false;
        let mut standalone = plugin;
        let mut retry = false;
        if let Some(language) = language {
            let prepared = if plugin {
                expected
                    .filter(|_| run.plugins.prepare_recovery(app, path).is_ok())
                    .cloned()
            } else {
                None
            };
            if legacy_codex && prepared.is_none() {
                status.defer(true, true, "旧版侧栏的新插件尚未就绪，已保留原有功能选择。");
                return Ok(false);
            }
            let feature = if intent.custom_language.is_some() || plugin {
                recovery::Feature::Composition {
                    intent: Box::new(intent.clone()),
                    plugin: prepared,
                }
            } else {
                recovery::Feature::Language(language.clone())
            };
            match recovery::apply_reviewed(
                &history,
                version,
                run.feed.revision,
                feature,
                approval.clone(),
                || {
                    run.localize(&target, app, language)
                        .map(|notice| (notice, recovery::included_plugin()))
                },
            ) {
                Ok((notice, included)) => {
                    changed = true;
                    standalone = false;
                    if let Some(notice) = notice {
                        status.localization = match app {
                            TargetApp::Claude | TargetApp::Codex => "withNotice",
                            TargetApp::Antigravity => "deferred",
                        }
                        .into();
                        status.message = Some(notice);
                    } else {
                        status.localization = "restored".into();
                    }
                    if included {
                        run.plugins.finish_recovery(app);
                        status.plugin = "restored".into();
                        status.plugin_revision = policy.revision;
                    } else if plugin {
                        retry = true;
                        status.plugin = "deferred".into();
                        let note = "汉化已保留，插件未能安全叠加，稍后将重试。";
                        if status.localization == "withNotice" {
                            status.message.get_or_insert_default().push_str(note);
                        } else {
                            status.message = Some(note.into());
                        }
                    }
                }
                Err(error) if error.signature_pending => {
                    status.defer(true, plugin, SIGNATURE_PENDING);
                    return Ok(false);
                }
                Err(error) => {
                    retry = true;
                    if error.message == language::UNAVAILABLE {
                        status.localization = "deferred".into();
                        status.message = Some(language::UNAVAILABLE.into());
                    } else {
                        status.localization = failed_state(&error).into();
                        status.message =
                            Some("自动汉化未完成，已保留原有语言选择，请检查客户端和备份。".into());
                    }
                    // Retry only a planning error. A changed installation,
                    // pending WAL, recovery failure or cancellation must not
                    // trigger another mutation after an uncertain commit.
                    if !plugin
                        // A standalone legacy rebuild uses saved_language.
                        // Without an exact choice it would erase a live
                        // translation if the combined language plan failed.
                        || (legacy_codex && client.localized && !intent.has_language_on(version))
                        || error.code != ErrorCode::PreconditionFailed
                        || preferences::read::<Intent>(&history)? != intent
                        || !coord.discover_pending(&target.install_root)?.is_empty()
                        || !coord
                            .inspect_baseline(&target, verifier.as_ref())
                            .is_ok_and(|now| {
                                trusted_for_recovery(&now)
                                    && now.app_version == baseline.app_version
                                    && now.current_file_hashes == baseline.current_file_hashes
                                    && now.active_backup == baseline.active_backup
                            })
                    {
                        if plugin {
                            status.plugin = "deferred".into();
                        }
                        self.retry.insert(app, (stamp, Instant::now()));
                        return Ok(false);
                    }
                }
            }
        }
        if let Some(choice) = intent.plugin.as_ref().filter(|_| standalone) {
            let feature = if legacy_codex {
                recovery::Feature::LegacySidebar(Box::new(intent.clone()))
            } else {
                recovery::Feature::Plugin(choice.clone())
            };
            match recovery::apply_reviewed(
                &history,
                version,
                run.feed.revision,
                feature,
                approval,
                || run.plugins.install(app, path),
            ) {
                Ok(()) => {
                    status.plugin = "restored".into();
                    status.plugin_revision = policy.revision;
                    changed = true;
                }
                Err(error) if error.signature_pending => {
                    status.defer(false, true, SIGNATURE_PENDING);
                    return Ok(changed);
                }
                Err(error) => {
                    status.plugin = failed_state(&error).into();
                    status.explain("插件恢复未完成，已保留其他已成功的操作。");
                    self.retry.insert(app, (stamp, Instant::now()));
                    return Ok(changed);
                }
            }
        }
        if retry {
            self.retry.insert(app, (stamp, Instant::now()));
        } else {
            self.retry.remove(&app);
        }
        if changed {
            self.probes.remove(&cache_key);
            if let Some(receipt) = handoff {
                // A veto can suppress one request entirely. The missing
                // layer still belongs to the original approved installation.
                let pending_language = !translated
                    && (intent.language.is_some() || intent.custom_language.is_some())
                    && !matches!(status.localization.as_str(), "restored" | "withNotice");
                let pending_plugin =
                    !has_plugin && intent.plugin.is_some() && status.plugin != "restored";
                if retry || pending_language || pending_plugin {
                    receipt.after_partial(coord, &target, &history)?;
                } else {
                    receipt.finish(&history, None)?;
                }
            }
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
    let (_, dir) = coord.shared_state.install_dir_for(&target.install_root)?;
    let backups = coord.shared_state.backups_dir_for(&dir);
    Ok(match app {
        TargetApp::Codex => {
            adapter_codex::account_portal::installed_sidebar_info(&target.primary_asar, None)
                .ok()
                .flatten()
                .filter(|info| !info.requires_stock_restore)
                .is_some_and(|info| {
                    coord.has_coexisting_codex_localization(
                        &backups,
                        target,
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
    // The renderer uses this message to present both explicit replacement
    // choices. A plugin's separate status must not hide the language action.
    fn explain(&mut self, reason: &str) {
        if self.message.as_deref() != Some(language::UNAVAILABLE) {
            self.message = Some(reason.into());
        }
    }

    fn defer(&mut self, language: bool, plugin: bool, reason: &str) {
        if language {
            self.localization = "deferred".into();
        }
        if plugin {
            self.plugin = "deferred".into();
        }
        self.explain(reason);
    }
}

impl Run<'_> {
    fn localize(
        &self,
        target: &InstallTargetFiles,
        app: TargetApp,
        language: &Language,
    ) -> Result<Option<String>, WorkbenchError> {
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
                .map(|result| result.language_notice().map(str::to_owned)),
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
                .map(|result| result.language_notice()),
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
