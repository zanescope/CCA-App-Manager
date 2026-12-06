//! Guarded coordinator operations for Claude Code's official zero-patch `statusLine`
//! entry in `~/.claude/settings.json`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use adapter_claude::{
    plan_claude_code_statusline_patch, plan_claude_code_statusline_remove, ClaudeStatusLinePlan,
};
use fs_guard::is_symlink_or_reparse;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use super::connections::claude_code_home;
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeStatusLineApplyResult {
    pub settings_path: String,
    pub command: String,
    pub already_up_to_date: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeStatusLineRemoveResult {
    pub settings_path: String,
    pub removed: bool,
}

fn read_settings_json_safe(settings_path: &Path) -> Result<Value, WorkbenchError> {
    if settings_path.exists() {
        if is_symlink_or_reparse(settings_path).unwrap_or(true) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Claude Code settings.json 为符号链接或重解析点，已拒绝写入。",
            ));
        }
        let raw = fs::read(settings_path)?;
        serde_json::from_slice(&raw)
            .map_err(|e| WorkbenchError::precondition(format!("settings.json 解析失败：{e}")))
    } else {
        Ok(Value::Null)
    }
}

impl OperationCoordinator {
    fn resolve_claude_code_settings_path(&self) -> Result<PathBuf, WorkbenchError> {
        let home = claude_code_home()
            .ok_or_else(|| WorkbenchError::precondition("无法定位 Claude Code 配置目录。"))?;
        if !home.is_absolute() || home.parent().is_none() {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Claude Code 配置目录必须为绝对路径。",
            ));
        }
        self.path_guard.reject_read_only_overlap(&home)?;
        if home.exists() && is_symlink_or_reparse(&home).unwrap_or(true) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Claude Code 配置目录为符号链接或重解析点，已拒绝写入。",
            ));
        }
        Ok(home.join("settings.json"))
    }

    /// Install or idempotently update CCA's official Claude Code `statusLine` entry in
    /// `~/.claude/settings.json` (or `$CLAUDE_CONFIG_DIR/settings.json`).
    /// Refuses to overwrite a user-authored custom `statusLine`.
    pub fn apply_claude_code_statusline(
        &self,
        helper_command: &str,
    ) -> Result<ClaudeStatusLineApplyResult, WorkbenchError> {
        let settings_path = self.resolve_claude_code_settings_path()?;
        self.apply_claude_code_statusline_at(&settings_path, helper_command)
    }

    pub fn apply_claude_code_statusline_at(
        &self,
        settings_path: &Path,
        helper_command: &str,
    ) -> Result<ClaudeStatusLineApplyResult, WorkbenchError> {
        let existing = read_settings_json_safe(settings_path)?;
        let plan: ClaudeStatusLinePlan =
            plan_claude_code_statusline_patch(&existing, helper_command)?;
        if !plan.already_up_to_date {
            if let Some(parent) = settings_path.parent() {
                tx_engine::create_synced_directories(parent)?;
            }
            let tx_id = tx_engine::next_tx_id("claude-statusline-install");
            tx_engine::write_atomic_json(settings_path, &plan.settings_json, &tx_id)?;
            self.audit_store.try_push(AuditRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                app: "claude-code".into(),
                action: "statusline-install".into(),
                root_id: None,
                tx_id: Some(tx_id),
                target_path: settings_path.display().to_string(),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: "已配置 Claude Code 原生 statusLine".into(),
            })?;
        }
        Ok(ClaudeStatusLineApplyResult {
            settings_path: settings_path.display().to_string(),
            command: plan.command,
            already_up_to_date: plan.already_up_to_date,
        })
    }

    /// Remove CCA's managed `statusLine` entry while preserving custom user `statusLine` values.
    pub fn remove_claude_code_statusline(
        &self,
    ) -> Result<ClaudeStatusLineRemoveResult, WorkbenchError> {
        let settings_path = self.resolve_claude_code_settings_path()?;
        self.remove_claude_code_statusline_at(&settings_path)
    }

    pub fn remove_claude_code_statusline_at(
        &self,
        settings_path: &Path,
    ) -> Result<ClaudeStatusLineRemoveResult, WorkbenchError> {
        if !settings_path.exists() {
            return Ok(ClaudeStatusLineRemoveResult {
                settings_path: settings_path.display().to_string(),
                removed: false,
            });
        }
        let existing = read_settings_json_safe(settings_path)?;
        let (next, removed) = plan_claude_code_statusline_remove(&existing)?;
        if removed {
            let tx_id = tx_engine::next_tx_id("claude-statusline-remove");
            tx_engine::write_atomic_json(settings_path, &next, &tx_id)?;
            self.audit_store.try_push(AuditRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                app: "claude-code".into(),
                action: "statusline-remove".into(),
                root_id: None,
                tx_id: Some(tx_id),
                target_path: settings_path.display().to_string(),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: "已移除 Claude Code 原生 statusLine".into(),
            })?;
        }
        Ok(ClaudeStatusLineRemoveResult {
            settings_path: settings_path.display().to_string(),
            removed,
        })
    }
}
