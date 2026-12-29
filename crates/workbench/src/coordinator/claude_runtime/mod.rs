//! Prepare Claude Desktop's per-user host runtime independently of the terminal CLI.
mod manifest;
mod payload;
#[cfg(test)]
mod tests;

#[cfg(not(windows))]
use super::connections::{claude_desktop_homes, select_desktop_home};
use super::OperationCoordinator;
use crate::{
    download::resolve_with_mirror_prefix, operation_guard::OperationPhase, ErrorCode,
    WorkbenchError,
};
use installer::{
    fetch_bounded_bytes_with_policy, AddressPolicy, CatalogAppEntry, CatalogAppKind, CatalogSource,
    InstallerKind,
};
use manifest::{Pin, BASE, MANIFEST, META_LIMIT, SIGNATURE};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tx_engine::{checked_path, file_sha256_hex};

#[derive(ts_rs::TS, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeRuntimeRequest {
    pub asar_path: String,
    pub offline_only: bool,
    pub export: bool,
    pub catalog: Option<String>,
    pub manifest_sha256: Option<String>,
    pub mirror_prefix: Option<String>,
}

#[derive(ts_rs::TS, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeRuntimeStatus {
    pub version: String,
    pub platform: String,
    pub folder: String,
    pub already_ready: bool,
    pub exported: bool,
}

fn invalid() -> WorkbenchError {
    WorkbenchError::new(
        ErrorCode::IntegrityMismatch,
        "Claude Code 组件签名、版本、架构或文件校验失败。",
    )
}

#[cfg(any(windows, test))]
fn collect_existing_or_default(
    candidates: &[PathBuf],
    default_fallback: PathBuf,
) -> Result<Vec<PathBuf>, WorkbenchError> {
    let mut existing = Vec::new();
    for path in candidates {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() && !fs_guard::is_redirect(path, &meta)? => {
                existing.push(path.clone());
            }
            Ok(_) => {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "Claude 数据或第三方配置目录无效或指向链接。",
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
        }
    }
    if existing.is_empty() {
        existing.push(default_fallback);
    }
    Ok(existing)
}

#[cfg(any(windows, test))]
fn collect_windows_scoped_runtime_homes(
    local: &Path,
    roaming: &Path,
    family: Option<&str>,
) -> Result<Vec<PathBuf>, WorkbenchError> {
    let (third_candidates, third_default, first_candidates, first_default) =
        if let Some(family) = family {
            let package = local.join("Packages").join(family).join("LocalCache");
            (
                vec![
                    package.join("Local/Claude-3p"),
                    package.join("Roaming/Claude-3p"),
                ],
                package.join("Local/Claude-3p"),
                vec![
                    package.join("Local/Claude-Data"),
                    package.join("Roaming/Claude"),
                ],
                package.join("Roaming/Claude"),
            )
        } else {
            (
                vec![local.join("Claude-3p"), roaming.join("Claude-3p")],
                local.join("Claude-3p"),
                vec![local.join("Claude-Data"), roaming.join("Claude")],
                roaming.join("Claude"),
            )
        };
    let mut out = collect_existing_or_default(&third_candidates, third_default)?;
    for dir in collect_existing_or_default(&first_candidates, first_default.clone())? {
        if !out.contains(&dir) {
            out.push(dir);
        }
    }
    if !out.contains(&first_default) {
        out.push(first_default);
    }
    Ok(out)
}

fn homes(package: Option<&Path>) -> Result<Vec<PathBuf>, WorkbenchError> {
    if std::env::var_os("CLAUDE_USER_DATA_DIR").is_some_and(|s| !s.is_empty()) {
        return Err(WorkbenchError::precondition(
            "Claude 正在使用自定义数据目录，无法安全确定组件安装位置。",
        ));
    }
    #[cfg(windows)]
    {
        let dirs = directories::BaseDirs::new().ok_or_else(invalid)?;
        let family = if let Some(root) = package {
            crate::store_family::claude_family(Some(root))?
        } else {
            None
        };
        collect_windows_scoped_runtime_homes(
            dirs.data_local_dir(),
            dirs.data_dir(),
            family.as_deref(),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = package;
        let candidates = claude_desktop_homes()?;
        let third = select_desktop_home(&candidates)?.ok_or_else(invalid)?;
        let first = third.with_file_name("Claude");
        Ok(vec![third, first])
    }
}

#[derive(Serialize, Deserialize)]
struct Release {
    manifest: String,
    signature: String,
}

fn read_small(path: &Path, limit: usize) -> Result<String, WorkbenchError> {
    let path = checked_path(path)?;
    if !path.is_file() || path.metadata()?.len() > limit as u64 {
        return Err(invalid());
    }
    Ok(fs::read_to_string(path)?)
}

impl Release {
    fn verify(&self, pin: &Pin) -> Result<(), WorkbenchError> {
        if self.manifest.len() > META_LIMIT || self.signature.len() > META_LIMIT {
            return Err(invalid());
        }
        manifest::authenticate(pin, self.manifest.as_bytes(), self.signature.as_bytes())
    }
    fn offline(dir: &Path) -> Result<Self, WorkbenchError> {
        Ok(Self {
            manifest: read_small(&dir.join(MANIFEST), META_LIMIT)?,
            signature: read_small(&dir.join(SIGNATURE), META_LIMIT)?,
        })
    }
    fn export(&self, dir: &Path, path: &Path, pin: &Pin) -> Result<(), WorkbenchError> {
        if dir.try_exists()? {
            return Err(WorkbenchError::precondition(
                "下载目录已有同名离线包，请先移走后重试。",
            ));
        }
        let parent = dir.parent().ok_or_else(invalid)?;
        let stage = tempfile::tempdir_in(parent)?;
        fs::write(stage.path().join(MANIFEST), &self.manifest)?;
        fs::write(stage.path().join(SIGNATURE), &self.signature)?;
        let out = stage.path().join(pin.archive);
        if fs::copy(path, &out)? != pin.size || file_sha256_hex(&out)? != pin.checksum {
            return Err(invalid());
        }
        fs::rename(stage.path(), dir)?;
        Ok(())
    }
}

// The caller has authenticated this release against the Desktop pin. Bind
// its receipt to an actual archive snapshot under the download writer's lock.
fn snapshot_cached_runtime(
    shared: &tx_engine::SharedStateRoot,
    flavor: &str,
    tx: &str,
    pin: &Pin,
    release: &Release,
) -> Result<fs::File, WorkbenchError> {
    let staging = checked_path(&shared.base_dir().join("downloads"))?;
    let _slot =
        shared.try_acquire_lock(&staging.join(&pin.checksum), flavor, tx, "runtime-cache")?;
    let archive = checked_path(&staging.join(format!("{}.verified", pin.checksum)))?;
    let receipt = checked_path(&staging.join(format!("{}.release.json", pin.checksum)))?;
    let snapshot = payload::snapshot(&archive, pin)?;
    tx_engine::write_atomic_json(&receipt, release, tx)?;
    crate::download::package_cache::touch(shared, flavor, "claude-code-runtime", &pin.checksum)?;
    Ok(snapshot)
}

struct Source {
    entry: CatalogAppEntry,
    redirects: Vec<String>,
    release: Option<Release>,
    catalog_runtime_version: Option<String>,
}

impl Source {
    fn official(pin: &Pin) -> Self {
        let url = format!("{BASE}/{}/{}/{}", pin.version, pin.platform, pin.archive);
        Self {
            entry: CatalogAppEntry {
                id: "claude-code-runtime".into(),
                kind: CatalogAppKind::Cli,
                platform: pin
                    .platform
                    .replace("win32-", "windows-")
                    .replace("darwin-", "macos-"),
                version: pin.version.clone(),
                installer_kind: InstallerKind::CliBinary,
                size_bytes: pin.size,
                sha256: pin.checksum.clone(),
                binary_name: None,
                release_notes_url: None,
                system_product_id: None,
                sources: vec![CatalogSource {
                    kind: "official".into(),
                    region_hint: None,
                    priority: 1,
                    url,
                }],
            },
            redirects: vec![],
            release: None,
            catalog_runtime_version: None,
        }
    }
    fn matches(&self, entry: &CatalogAppEntry) -> bool {
        entry.id == self.entry.id
            && entry.kind == self.entry.kind
            && entry.platform == self.entry.platform
            && entry.version == self.entry.version
            && entry.sha256.eq_ignore_ascii_case(&self.entry.sha256)
            && entry.size_bytes == self.entry.size_bytes
            && entry.installer_kind == self.entry.installer_kind
    }
}

impl OperationCoordinator {
    fn runtime_source(
        &self,
        req: &ClaudeRuntimeRequest,
        pin: &Pin,
    ) -> Result<Source, WorkbenchError> {
        let mut source = Source::official(pin);
        if let (Some(raw), Some(sha)) = (&req.catalog, &req.manifest_sha256) {
            // The catalog only locates bytes. It cannot change the Desktop pin or signing key.
            if let Ok(catalog) = self.catalog_evidence.recheck(raw, sha) {
                source.catalog_runtime_version = catalog
                    .manifest
                    .apps
                    .iter()
                    .find(|e| e.id == source.entry.id && e.platform == source.entry.platform)
                    .map(|e| e.version.clone());
                if let Some((index, entry)) = catalog
                    .manifest
                    .apps
                    .iter()
                    .enumerate()
                    .find(|(_, e)| source.matches(e))
                {
                    let has_prefix = req
                        .mirror_prefix
                        .as_deref()
                        .is_some_and(|p| !p.trim().is_empty());
                    let mut resolved: Vec<(bool, u32, CatalogSource)> = Vec::new();
                    for candidate in &entry.sources {
                        let url = resolve_with_mirror_prefix(
                            &candidate.url,
                            req.mirror_prefix.as_deref().filter(|_| {
                                crate::download::is_github_release_asset(&candidate.url)
                            }),
                        )?;
                        let proxied = has_prefix && url != candidate.url;
                        let mut next = candidate.clone();
                        next.url = url;
                        resolved.push((proxied, candidate.priority, next));
                    }
                    if resolved.is_empty() {
                        return Err(invalid());
                    }
                    resolved.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                    source.entry.sources = resolved.into_iter().map(|(_, _, s)| s).collect();
                    source.redirects = catalog.manifest.allowed_redirect_hosts;
                    let value: serde_json::Value = serde_json::from_str(raw)?;
                    if let Some(release) = value["apps"][index].get("claudeCodeRelease") {
                        source.release = Some(serde_json::from_value(release.clone())?);
                    }
                }
            }
        }
        Ok(source)
    }

    pub async fn prepare_claude_runtime(
        &self,
        req: ClaudeRuntimeRequest,
        downloads: Option<&Path>,
    ) -> Result<ClaudeRuntimeStatus, WorkbenchError> {
        let target = self
            .path_guard
            .installation_by_asar("claude", Path::new(&req.asar_path))?;
        let packaged = self
            .path_guard
            .install_root(&target.install_root)?
            .read_only;
        self.prepare_runtime_in(
            req,
            downloads,
            homes(packaged.then_some(&target.install_root))?,
        )
        .await
    }

    async fn prepare_runtime_in(
        &self,
        req: ClaudeRuntimeRequest,
        downloads: Option<&Path>,
        runtime_homes: Vec<PathBuf>,
    ) -> Result<ClaudeRuntimeStatus, WorkbenchError> {
        let tx = tx_engine::next_tx_id("claude-runtime");
        let guard = self.operation_tracker.try_enter(
            "catalog-download:claude",
            &tx,
            OperationPhase::Preparing,
        )?;
        // The renderer selects an already scanned application. It never chooses output paths,
        // a release version, arbitrary network URLs or an executable to run.
        let target = self
            .path_guard
            .installation_by_asar("claude", Path::new(&req.asar_path))?;
        self.validate_target_paths(&target)?;
        // macOS discovery records the .app root instead of a Windows-style executable.
        let exe = target
            .exe_path
            .clone()
            .unwrap_or_else(|| target.install_root.join("Contents/MacOS/Claude"));
        let platform = payload::architecture(&exe)?;
        let digest = file_sha256_hex(&target.primary_asar)?;
        let pin = manifest::discover(&target.primary_asar, platform)?;
        let mut result = ClaudeRuntimeStatus {
            version: pin.version.clone(),
            platform: pin.platform.clone(),
            folder: pin.folder(),
            already_ready: false,
            exported: false,
        };
        let dirs = runtime_homes
            .into_iter()
            .map(|home| payload::destination(&home, &pin))
            .collect::<Result<Vec<_>, _>>()?;
        let mut missing = vec![];
        for dir in dirs {
            if !payload::ready(&dir, &pin)? {
                missing.push(dir)
            }
        }
        result.already_ready = missing.is_empty();
        if result.already_ready && !req.export {
            return Ok(result);
        }
        let offline = downloads
            .map(|dir| dir.join(pin.folder()))
            .map(|p| checked_path(&p))
            .transpose()?;
        let import = !req.export && offline.as_ref().is_some_and(|dir| dir.is_dir());
        let source = self.runtime_source(&req, &pin)?;
        let hint = match source
            .catalog_runtime_version
            .as_deref()
            .filter(|ver| *ver != pin.version)
        {
            Some(catalog_ver) if !req.offline_only => format!(
                "当前 Claude 桌面端绑定组件 v{}（当前下载源仅提供最新版 v{catalog_ver}），直连官方源获取失败；可先将当前 Claude 副本更新到最新版，或将完整离线包放入系统下载目录的 {} 文件夹后离线安装。",
                pin.version,
                pin.folder()
            ),
            _ => format!(
                "请将完整离线包放在系统下载目录的 {} 文件夹中，再选择离线安装。",
                pin.folder()
            ),
        };
        let mut archive = if import {
            let dir = offline.as_ref().ok_or_else(invalid)?;
            let release = Release::offline(dir)?;
            release.verify(&pin)?;
            let mut archive = payload::snapshot(&dir.join(pin.archive), &pin)?;
            let cache_dir = checked_path(&self.shared_state.base_dir().join("downloads"))?;
            tx_engine::create_synced_directories(&cache_dir)?;
            let _slot = self.shared_state.try_acquire_lock(
                &cache_dir.join(&pin.checksum),
                &self.flavor_id,
                &tx,
                "runtime-cache",
            )?;
            let cache = checked_path(&cache_dir.join(format!("{}.verified", pin.checksum)))?;
            let release_file =
                checked_path(&cache_dir.join(format!("{}.release.json", pin.checksum)))?;
            if !cache.is_file() || file_sha256_hex(&cache)? != pin.checksum {
                let mut tmp = tempfile::NamedTempFile::new_in(&cache_dir)?;
                if std::io::copy(&mut archive, &mut tmp)? != pin.size
                    || file_sha256_hex(tmp.path())? != pin.checksum
                {
                    return Err(invalid());
                }
                tmp.as_file().sync_all()?;
                tmp.persist(&cache).map_err(|e| e.error)?;
            }
            tx_engine::write_atomic_json(&release_file, &release, &tx)?;
            crate::download::package_cache::touch(
                &self.shared_state,
                &self.flavor_id,
                "claude-code-runtime",
                &pin.checksum,
            )?;
            archive
        } else {
            let downloads_cache_dir = self.shared_state.base_dir().join("downloads");
            let cache =
                checked_path(&downloads_cache_dir.join(format!("{}.release.json", pin.checksum)))?;
            let verified_archive_cache =
                checked_path(&downloads_cache_dir.join(format!("{}.verified", pin.checksum)))?;
            let cached = read_small(&cache, 4 * META_LIMIT)
                .ok()
                .and_then(|s| serde_json::from_str::<Release>(&s).ok())
                .filter(|r| r.verify(&pin).is_ok());
            let local_verified_release =
                cached.or_else(|| source.release.filter(|r| r.verify(&pin).is_ok()));
            if req.offline_only {
                let Some(release) =
                    local_verified_release.filter(|_| verified_archive_cache.is_file())
                else {
                    return Err(WorkbenchError::precondition(hint));
                };
                release.verify(&pin)?;
                snapshot_cached_runtime(&self.shared_state, &self.flavor_id, &tx, &pin, &release)?
            } else {
                let release = if let Some(release) = local_verified_release {
                    release
                } else {
                    let fetch = |name: &'static str| {
                        let url = format!("{BASE}/{}/{name}", pin.version);
                        let token = guard.token();
                        async move {
                            let (bytes, _) = fetch_bounded_bytes_with_policy(
                                &url,
                                META_LIMIT,
                                20,
                                AddressPolicy::PublicHttps,
                                token,
                            )
                            .await?;
                            String::from_utf8(bytes).map_err(|_| invalid())
                        }
                    };
                    Release {
                        manifest: fetch(MANIFEST).await.map_err(|e| e.context(&hint))?,
                        signature: fetch(SIGNATURE).await.map_err(|e| e.context(&hint))?,
                    }
                };
                release.verify(&pin)?;
                let (artifact, _slot) = self
                    .download_catalog_entry(&source.entry, &source.redirects, &guard)
                    .await
                    .map_err(|e| e.context(&hint))?;
                tx_engine::write_atomic_json(&cache, &release, &tx)?;
                if req.export {
                    release.export(
                        &offline
                            .ok_or_else(|| WorkbenchError::precondition("系统下载目录不可用。"))?,
                        &artifact.path,
                        &pin,
                    )?;
                    result.exported = true;
                    return Ok(result);
                }
                payload::snapshot(&artifact.path, &pin)?
            }
        };
        guard.checkpoint()?;
        let mut resources = missing.clone();
        resources.push(target.install_root.clone());
        let _locks = self.shared_state.acquire_ordered_locks(
            &resources,
            &self.flavor_id,
            &tx,
            "claude-runtime",
        )?;
        if let Some(error) = crate::process_guard::check_app_processes_for_target_with_probe(
            "claude",
            Some(&target.install_root),
            Some(&exe),
            &crate::process_guard::SystemProcessProbe,
        )
        .into_blocking_error()
        {
            return Err(error);
        }
        if file_sha256_hex(&target.primary_asar)? != digest
            || payload::architecture(&exe)? != platform
        {
            return Err(WorkbenchError::precondition(
                "准备期间 Claude 已升级，请重新扫描后重试。",
            ));
        }
        guard.transition(OperationPhase::Committing)?;
        for (index, dir) in missing.into_iter().enumerate() {
            if !payload::ready(&dir, &pin)? {
                payload::install(&mut archive, &dir, &pin)?;
                self.audit_store.try_push(electron_state::AuditRecord {
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    app: "claude".into(),
                    action: "claude-runtime".into(),
                    tx_id: Some(format!("{tx}-{index}")),
                    root_id: Some(tx_engine::canonical_install_root_id(&target.install_root)?.1),
                    target_path: dir.display().to_string(),
                    before_sha256: None,
                    after_sha256: Some(file_sha256_hex(&dir.join(pin.executable()))?),
                    backup_path: None,
                    files: Vec::new(),
                    note: format!("Claude Code {} ({})", pin.version, pin.platform),
                })?;
            }
        }
        guard.transition(OperationPhase::Finishing)?;
        Ok(result)
    }
}
