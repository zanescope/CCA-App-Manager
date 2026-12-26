//! Publish a user-local zero-Node Codex global sidebar MCP plugin backed directly by
//! `cca-app-manager --cca-codex-mcp-stdio ./server` (no Node.js runtime, no resident CCA GUI).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use fs_guard::{is_symlink_or_reparse, metadata_is_link};
use serde::{Deserialize, Serialize};
use serde_json::json;
use ts_rs::TS;

use super::{OperationCoordinator, OperationPhase};
use crate::{ErrorCode, WorkbenchError};

const BUNDLE_DIGEST_FILE: &str = ".cca-bundle-sha256";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodexNativeMcpInstallReport {
    pub plugin_name: String,
    pub install_dir: String,
    pub marketplace_command: String,
    pub already_installed: bool,
}

fn validate_plugin_name(name: &str) -> Result<(), WorkbenchError> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && !name.starts_with('-')
        && name.starts_with("cca-portal-");
    if !valid {
        return Err(WorkbenchError::precondition("Codex 插件名称无效。"));
    }
    Ok(())
}

fn format_marketplace_command(dest: &Path, plugin_name: &str) -> String {
    let raw = dest.to_string_lossy();
    if cfg!(target_os = "macos") {
        // Registering a local market alone leaves Codex's cached .mcp.json pointing
        // at the previous app location. Re-add the validated plugin to refresh it.
        let quoted = raw.replace('\'', "'\\''");
        return format!(
            "codex plugin marketplace add '{quoted}' && codex plugin add {plugin_name}@{plugin_name}"
        );
    }
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let escaped = clean.replace('"', "\\\"");
    format!("codex plugin marketplace add \"{escaped}\"")
}

fn check_not_symlink_or_non_dir(path: &Path, label: &str) -> Result<bool, WorkbenchError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if metadata_is_link(&meta) || !meta.is_dir() {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    format!("{label}为符号链接、重解析点或非目录文件，已拒绝操作。"),
                ));
            }
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

struct DirCleanupGuard(Option<PathBuf>);
impl DirCleanupGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for DirCleanupGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

impl OperationCoordinator {
    /// Extract the deterministic Codex sidebar plugin package into a user-local CCA-managed
    /// directory and point `.mcp.json` directly at `<cca_exe> --cca-codex-mcp-stdio ./server`
    /// so Codex executes the native Rust stdio MCP server without Node.js or resident CCA GUI.
    pub fn install_codex_native_mcp_plugin(
        &self,
        plugin_name: &str,
        archive: &[u8],
        cca_exe: &Path,
    ) -> Result<CodexNativeMcpInstallReport, WorkbenchError> {
        validate_plugin_name(plugin_name)?;
        if !cca_exe.is_absolute() || !cca_exe.is_file() {
            return Err(WorkbenchError::precondition(
                "无法定位当前 CCA 可执行文件，已中止本地 MCP 插件部署。",
            ));
        }
        for anc in cca_exe.ancestors() {
            if anc.file_name().is_some() && is_symlink_or_reparse(anc).unwrap_or(true) {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "CCA 可执行文件路径包含符号链接或重解析点，已拒绝写入 MCP 配置。",
                ));
            }
        }

        #[cfg(target_os = "macos")]
        crate::path_guard::require_persistent_manager_path(cca_exe)?;

        let base_dir = self.shared_state.base_dir().join("codex-native-mcp");
        let tx_id = tx_engine::next_tx_id("codex-native-mcp");
        let phase = self.operation_tracker.try_enter(
            "codex-native-mcp-install",
            &tx_id,
            OperationPhase::Preparing,
        )?;
        phase.checkpoint()?;
        let _lock = self.shared_state.try_acquire_lock(
            &base_dir,
            &self.flavor_id,
            &tx_id,
            "codex-native-mcp-install",
        )?;

        check_not_symlink_or_non_dir(&base_dir, "Codex 本地 MCP 插件根目录")?;
        tx_engine::create_synced_directories(&base_dir)?;

        let dest = base_dir.join(plugin_name);
        let dest_exists = check_not_symlink_or_non_dir(&dest, "目标插件目录")?;

        let exe_display = cca_exe.to_string_lossy();
        let clean_exe = exe_display.strip_prefix(r"\\?\").unwrap_or(&exe_display);
        let mcp_json_value = json!({
            "mcpServers": {
                "cca_portal": {
                    "command": clean_exe,
                    "args": ["--cca-codex-mcp-stdio", "./server"],
                    "cwd": "."
                }
            }
        });

        let marketplace_command = format_marketplace_command(&dest, plugin_name);
        let mut digest_input = Vec::with_capacity(archive.len() + clean_exe.len() + 1);
        digest_input.extend_from_slice(archive);
        digest_input.push(0);
        digest_input.extend_from_slice(clean_exe.as_bytes());
        if cfg!(target_os = "macos") {
            // Refresh the bundled instructions once for existing deployments.
            digest_input.push(0);
            digest_input.extend_from_slice(marketplace_command.as_bytes());
        }
        let expected_bundle_digest = tx_engine::sha256_hex(&digest_input);

        let rel_mcp = Path::new("plugins").join(plugin_name).join(".mcp.json");
        let existing_mcp = dest.join(&rel_mcp);
        let existing_digest_path = dest.join(BUNDLE_DIGEST_FILE);

        if dest_exists
            && existing_mcp.is_file()
            && !is_symlink_or_reparse(&existing_mcp).unwrap_or(true)
            && existing_digest_path.is_file()
            && !is_symlink_or_reparse(&existing_digest_path).unwrap_or(true)
        {
            let current_mcp = fs::read(&existing_mcp)
                .ok()
                .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok());
            let current_digest = fs::read_to_string(&existing_digest_path)
                .ok()
                .map(|s| s.trim().to_string());
            if current_mcp.as_ref() == Some(&mcp_json_value)
                && current_digest.as_deref() == Some(expected_bundle_digest.as_str())
            {
                return Ok(CodexNativeMcpInstallReport {
                    plugin_name: plugin_name.to_string(),
                    install_dir: dest.display().to_string(),
                    marketplace_command,
                    already_installed: true,
                });
            }
        }

        let staged = tempfile::Builder::new()
            .prefix(".cca-codex-mcp-")
            .tempdir_in(&base_dir)?;
        installer::extract_zip_bytes_safely(
            archive,
            staged.path(),
            installer::ExtractLimits::default(),
        )?;
        tx_engine::ensure_tree_has_no_links(staged.path())?;

        let staged_mcp = staged.path().join(&rel_mcp);
        if !staged_mcp.is_file() {
            return Err(WorkbenchError::precondition(
                "导出的 Codex 侧栏包缺少 .mcp.json 声明，已中止安装。",
            ));
        }
        tx_engine::write_atomic_json(&staged_mcp, &mcp_json_value, &tx_id)?;
        fs::write(
            staged.path().join(BUNDLE_DIGEST_FILE),
            format!("{expected_bundle_digest}\n").as_bytes(),
        )?;

        let instruction = if cfg!(target_os = "macos") {
            "运行下面的命令安装侧栏插件。移动管理器后，请重新部署并执行新命令，更新 Codex 缓存中的启动路径。".to_owned()
        } else {
            format!("运行下面的命令添加本地市场，再从 Codex 桌面版的插件目录安装 {plugin_name}。")
        };
        let readme = format!(
            "# {plugin_name}（免 Node.js 原生 Rust stdio MCP）\n\n\
            {instruction}\n\n\
            ```sh\n\
            {marketplace_command}\n\
            ```\n\n\
            该插件由本机 CCA 原生可执行文件直接提供 stdio MCP 服务，不依赖 Node.js，也不要求 CCA 管理器保持常驻。\n"
        );
        fs::write(staged.path().join("README.md"), readme.as_bytes())?;

        phase.transition(OperationPhase::Committing)?;
        let staged_path = staged.keep();
        let mut staged_guard = DirCleanupGuard(Some(staged_path.clone()));

        if dest_exists {
            let backup_old = base_dir.join(format!(".{plugin_name}.old.{tx_id}"));
            fs::rename(&dest, &backup_old)?;
            if let Err(err) = fs::rename(&staged_path, &dest) {
                let _ = fs::rename(&backup_old, &dest);
                return Err(err.into());
            }
            staged_guard.disarm();
            let _ = fs::remove_dir_all(&backup_old);
        } else {
            fs::rename(&staged_path, &dest)?;
            staged_guard.disarm();
        }
        tx_engine::sync_parent(&dest)?;

        phase.transition(OperationPhase::Finishing)?;
        self.audit_store.try_push(electron_state::AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: "codex".into(),
            action: "codex-native-mcp-install".into(),
            root_id: None,
            tx_id: Some(tx_id),
            target_path: dest.display().to_string(),
            before_sha256: None,
            after_sha256: Some(expected_bundle_digest),
            backup_path: None,
            files: vec![],
            note: if dest_exists {
                "更新 Codex 免 Node 原生 stdio MCP 侧栏插件".into()
            } else {
                "部署 Codex 免 Node 原生 stdio MCP 侧栏插件".into()
            },
        })?;

        Ok(CodexNativeMcpInstallReport {
            plugin_name: plugin_name.to_string(),
            install_dir: dest.display().to_string(),
            marketplace_command,
            already_installed: false,
        })
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_registration_refreshes_the_installed_codex_copy() {
    let plugin = "cca-portal-demo-sidebar";
    let root = Path::new("/tmp/工作 目录/owner's $dir/cca-portal-demo-sidebar");
    assert_eq!(
        format_marketplace_command(root, plugin),
        "codex plugin marketplace add '/tmp/工作 目录/owner'\\''s $dir/cca-portal-demo-sidebar' && codex plugin add cca-portal-demo-sidebar@cca-portal-demo-sidebar"
    );
}
