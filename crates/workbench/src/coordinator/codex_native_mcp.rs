//! Publish a user-local zero-Node Codex global sidebar MCP plugin backed directly by
//! `cca-app-manager --cca-codex-mcp-stdio ./server` (no Node.js runtime, no resident CCA GUI).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use fs_guard::is_symlink_or_reparse;
use serde::{Deserialize, Serialize};
use serde_json::json;
use ts_rs::TS;

use super::{OperationCoordinator, OperationPhase};
use crate::{ErrorCode, WorkbenchError};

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
        if is_symlink_or_reparse(cca_exe).unwrap_or(true) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "CCA 可执行文件路径为符号链接或重解析点，已拒绝写入 MCP 配置。",
            ));
        }

        let base_dir = self.shared_state.base_dir().join("codex-native-mcp");
        if base_dir.exists() && is_symlink_or_reparse(&base_dir).unwrap_or(true) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Codex 本地 MCP 插件根目录为符号链接或重解析点，已拒绝操作。",
            ));
        }
        tx_engine::create_synced_directories(&base_dir)?;

        let tx_id = tx_engine::next_tx_id("codex-native-mcp");
        let phase = self.operation_tracker.enter(
            "安装 Codex 免 Node 原生 MCP 侧栏插件",
            &tx_id,
            OperationPhase::Preparing,
        );
        phase.checkpoint()?;
        let _lock = self.shared_state.try_acquire_lock(
            &base_dir,
            &self.flavor_id,
            &tx_id,
            "codex-native-mcp-install",
        )?;

        let dest = base_dir.join(plugin_name);
        if dest.exists() && is_symlink_or_reparse(&dest).unwrap_or(true) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "目标插件目录为符号链接或重解析点，已拒绝覆盖。",
            ));
        }

        let mcp_json_value = json!({
            "mcpServers": {
                "cca_portal": {
                    "command": cca_exe.to_string_lossy(),
                    "args": ["--cca-codex-mcp-stdio", "./server"],
                    "cwd": "."
                }
            }
        });
        let rel_mcp = Path::new("plugins").join(plugin_name).join(".mcp.json");
        let existing_mcp = dest.join(&rel_mcp);

        if dest.is_dir() && existing_mcp.is_file() && !is_symlink_or_reparse(&existing_mcp)? {
            let current = fs::read(&existing_mcp)
                .ok()
                .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok());
            if current.as_ref() == Some(&mcp_json_value) {
                return Ok(CodexNativeMcpInstallReport {
                    plugin_name: plugin_name.to_string(),
                    install_dir: dest.display().to_string(),
                    marketplace_command: format!(
                        "codex plugin marketplace add \"{}\"",
                        dest.display()
                    ),
                    already_installed: true,
                });
            }
            phase.transition(OperationPhase::Committing)?;
            tx_engine::write_atomic_json(&existing_mcp, &mcp_json_value, &tx_id)?;
            phase.transition(OperationPhase::Finishing)?;
            self.audit_store.try_push(electron_state::AuditRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                app: "codex".into(),
                action: "codex-native-mcp-install".into(),
                root_id: None,
                tx_id: Some(tx_id),
                target_path: existing_mcp.display().to_string(),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: "更新 Codex 免 Node 原生 stdio MCP 插件入口".into(),
            })?;
            return Ok(CodexNativeMcpInstallReport {
                plugin_name: plugin_name.to_string(),
                install_dir: dest.display().to_string(),
                marketplace_command: format!("codex plugin marketplace add \"{}\"", dest.display()),
                already_installed: false,
            });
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

        let readme = format!(
            "# {plugin_name}（免 Node.js 原生 Rust stdio MCP）\n\n\
            运行以下命令将本目录添加到 Codex 本地插件市场：\n\n\
            ```sh\n\
            codex plugin marketplace add \"{}\"\n\
            ```\n\n\
            然后在 Codex 桌面版的插件目录中安装 `{plugin_name}`。\n\
            该插件由本机 CCA 原生可执行文件直接提供 stdio MCP 服务，不依赖 Node.js，也不要求 CCA 管理器保持常驻。\n",
            dest.display()
        );
        fs::write(staged.path().join("README.md"), readme.as_bytes())?;

        phase.transition(OperationPhase::Committing)?;
        match tx_engine::publish_new(staged.path(), &dest) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                return Ok(CodexNativeMcpInstallReport {
                    plugin_name: plugin_name.to_string(),
                    install_dir: dest.display().to_string(),
                    marketplace_command: format!(
                        "codex plugin marketplace add \"{}\"",
                        dest.display()
                    ),
                    already_installed: true,
                });
            }
            Err(e) => return Err(e.into()),
        }

        phase.transition(OperationPhase::Finishing)?;
        self.audit_store.try_push(electron_state::AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: "codex".into(),
            action: "codex-native-mcp-install".into(),
            root_id: None,
            tx_id: Some(tx_id),
            target_path: dest.display().to_string(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: "部署 Codex 免 Node 原生 stdio MCP 侧栏插件".into(),
        })?;

        Ok(CodexNativeMcpInstallReport {
            plugin_name: plugin_name.to_string(),
            install_dir: dest.display().to_string(),
            marketplace_command: format!("codex plugin marketplace add \"{}\"", dest.display()),
            already_installed: false,
        })
    }
}
