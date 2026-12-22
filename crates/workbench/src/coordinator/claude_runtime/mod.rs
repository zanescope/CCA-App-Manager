//! Prepare Claude Desktop's per-user host runtime independently of the terminal CLI.
mod manifest;
mod payload;
#[cfg(test)]
mod tests;

use super::{
    connections::{claude_desktop_homes, select_desktop_home},
    OperationCoordinator,
};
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

fn homes() -> Result<Vec<PathBuf>, WorkbenchError> {
    if std::env::var_os("CLAUDE_USER_DATA_DIR").is_some_and(|s| !s.is_empty()) {
        return Err(WorkbenchError::precondition(
            "Claude 正在使用自定义数据目录，无法安全确定组件安装位置。",
        ));
    }
    let candidates = claude_desktop_homes();
    let third = select_desktop_home(&candidates)?.ok_or_else(invalid)?;
    #[cfg(windows)]
    let first = {
        let dirs = directories::BaseDirs::new().ok_or_else(invalid)?;
        let local = dirs.data_local_dir();
        let roaming = dirs.data_dir().join("Claude");
        let package = local.join("Packages/Claude_pzs8sxrjxfjjc/LocalCache");
        [
            local.join("Claude-Data"),
            package.join("Local/Claude-Data"),
            package.join("Roaming/Claude"),
        ]
        .into_iter()
        .find(|p| p.is_dir())
        .unwrap_or(roaming)
    };
    #[cfg(not(windows))]
    let first = third.with_file_name("Claude");
    Ok(vec![third, first])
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

struct Source {
    entry: CatalogAppEntry,
    redirects: Vec<String>,
    release: Option<Release>,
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
                if let Some((index, entry)) = catalog
                    .manifest
                    .apps
                    .iter()
                    .enumerate()
                    .find(|(_, e)| source.matches(e))
                {
                    let mut chosen = entry
                        .sources
                        .iter()
                        .min_by_key(|s| s.priority)
                        .ok_or_else(invalid)?
                        .clone();
                    chosen.url =
                        resolve_with_mirror_prefix(&chosen.url, req.mirror_prefix.as_deref())?;
                    source.entry.sources = vec![chosen];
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
        self.prepare_runtime_in(req, downloads, homes()?).await
    }

    async fn prepare_runtime_in(
        &self,
        req: ClaudeRuntimeRequest,
        downloads: Option<&Path>,
        runtime_homes: Vec<PathBuf>,
    ) -> Result<ClaudeRuntimeStatus, WorkbenchError> {
        let guard =
            self.operation_tracker
                .enter("catalog-download:claude", "", OperationPhase::Preparing);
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
        let hint = format!(
            "请将完整离线包放在系统下载目录的 {} 文件夹中，再选择离线安装。",
            pin.folder()
        );
        let mut archive = if import {
            let dir = offline.as_ref().ok_or_else(invalid)?;
            Release::offline(dir)?.verify(&pin)?;
            payload::snapshot(&dir.join(pin.archive), &pin)?
        } else {
            if req.offline_only {
                return Err(WorkbenchError::precondition(hint));
            }
            let source = self.runtime_source(&req, &pin)?;
            let cache = checked_path(
                &self
                    .shared_state
                    .base_dir()
                    .join("downloads")
                    .join(format!("{}.release.json", pin.checksum)),
            )?;
            let cached = read_small(&cache, 4 * META_LIMIT)
                .ok()
                .and_then(|s| serde_json::from_str::<Release>(&s).ok())
                .filter(|r| r.verify(&pin).is_ok());
            let release = if let Some(release) = cached.or(source.release) {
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
            tx_engine::write_atomic_json(&cache, &release, "runtime")?;
            if req.export {
                release.export(
                    &offline.ok_or_else(|| WorkbenchError::precondition("系统下载目录不可用。"))?,
                    &artifact.path,
                    &pin,
                )?;
                result.exported = true;
                return Ok(result);
            }
            payload::snapshot(&artifact.path, &pin)?
        };
        guard.checkpoint()?;
        let _lock = self.shared_state.try_acquire_lock(
            &target.install_root,
            &self.flavor_id,
            &tx_engine::next_tx_id("claude-runtime"),
            "claude-runtime",
        )?;
        if file_sha256_hex(&target.primary_asar)? != digest
            || payload::architecture(&exe)? != platform
        {
            return Err(WorkbenchError::precondition(
                "准备期间 Claude 已升级，请重新扫描后重试。",
            ));
        }
        guard.transition(OperationPhase::Committing)?;
        for dir in missing {
            if !payload::ready(&dir, &pin)? {
                payload::install(&mut archive, &dir, &pin)?;
            }
        }
        Ok(result)
    }
}
