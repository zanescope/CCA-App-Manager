//! Operation lifecycle phase tracking, point-of-no-return quit gating (`QuitPolicy`),
//! and stable backend error-code classification for dual-layer UI messaging.
//!
//! Long-running install, localization, restore, and uninstall operations progress through
//! explicit phases. Safe phases remain interruptible; once destructive file replacement or
//! post-commit finalization begins (`Committing` / `Finishing`), `QuitPolicy` blocks window
//! closure until the critical window completes or crash recovery takes over on next launch.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Lifecycle phase of the active mutating operation in this workbench process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum OperationPhase {
    #[default]
    Idle,
    Preparing,
    Downloading,
    Verifying,
    Applying,
    /// Destructive file replacement / directory swap / deletion — point of no return.
    Committing,
    /// Post-commit registration, audit, and cleanup — point of no return.
    Finishing,
}

impl OperationPhase {
    pub fn is_point_of_no_return(self) -> bool {
        matches!(self, Self::Committing | Self::Finishing)
    }

    pub fn interruptible(self) -> bool {
        !self.is_point_of_no_return()
    }

    pub fn reason_code(self) -> &'static str {
        match self {
            Self::Committing => "committing",
            Self::Finishing => "finishing",
            _ => "busy",
        }
    }

    pub fn user_reason(self, operation_kind: Option<&str>) -> String {
        let label = operation_kind.unwrap_or("关键操作");
        match self {
            Self::Committing => {
                format!("正在执行关键文件替换（{label}），强行退出可能导致安装不完整，请等待片刻。")
            }
            Self::Finishing => {
                format!("正在完成安装登记与审计收尾（{label}），请稍候完成后再关闭。")
            }
            Self::Downloading => format!("正在下载安装包（{label}），退出将中止本次下载。"),
            Self::Preparing | Self::Verifying | Self::Applying => {
                format!("正在准备操作（{label}），退出将取消本次操作。")
            }
            Self::Idle => "当前没有进行中的操作。".into(),
        }
    }
}

/// Serializable snapshot of the currently active operation (read-only query for UI / window close).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActiveOperationSnapshot {
    pub busy: bool,
    pub phase: OperationPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_id: Option<String>,
}

/// Backend裁决 for window close / app quit requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "decision")]
pub enum QuitPolicy {
    Allow,
    Confirm,
    Block {
        phase: OperationPhase,
        #[serde(rename = "reasonCode")]
        reason_code: String,
        reason: String,
        #[serde(rename = "operationKind", skip_serializing_if = "Option::is_none")]
        operation_kind: Option<String>,
    },
}

impl QuitPolicy {
    pub fn evaluate(
        force_quit: bool,
        confirm_close: bool,
        snapshot: &ActiveOperationSnapshot,
    ) -> Self {
        if force_quit {
            return Self::Allow;
        }
        if snapshot.busy && snapshot.phase.is_point_of_no_return() {
            return Self::Block {
                phase: snapshot.phase,
                reason_code: snapshot.phase.reason_code().to_string(),
                reason: snapshot
                    .phase
                    .user_reason(snapshot.operation_kind.as_deref()),
                operation_kind: snapshot.operation_kind.clone(),
            };
        }
        if confirm_close {
            Self::Confirm
        } else {
            Self::Allow
        }
    }
}

/// Thread-safe tracker for the currently executing workbench operation phase.
#[derive(Debug, Default)]
pub struct OperationStateTracker {
    state: Mutex<ActiveOperationSnapshot>,
}

impl OperationStateTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enter a tracked operation scope. The returned RAII guard automatically resets the tracker
    /// back to `Idle` on normal return, early `?`, or unwind — unless a newer operation took over.
    pub fn enter<'a>(
        &'a self,
        operation_kind: impl Into<String>,
        tx_id: impl Into<String>,
        initial_phase: OperationPhase,
    ) -> OperationPhaseGuard<'a> {
        let tx = tx_id.into();
        let kind = operation_kind.into();
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *guard = ActiveOperationSnapshot {
            busy: initial_phase != OperationPhase::Idle,
            phase: initial_phase,
            operation_kind: Some(kind),
            tx_id: Some(tx.clone()),
        };
        drop(guard);
        OperationPhaseGuard {
            tracker: self,
            tx_id: tx,
        }
    }

    pub fn snapshot(&self) -> ActiveOperationSnapshot {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    pub fn evaluate_quit_policy(&self, force_quit: bool, confirm_close: bool) -> QuitPolicy {
        let snap = self.snapshot();
        QuitPolicy::evaluate(force_quit, confirm_close, &snap)
    }

    fn set_phase_if_owner(&self, tx_id: &str, phase: OperationPhase) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if guard.tx_id.as_deref() == Some(tx_id) {
            guard.phase = phase;
            guard.busy = phase != OperationPhase::Idle;
        }
    }

    fn clear_if_owner(&self, tx_id: &str) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if guard.tx_id.as_deref() == Some(tx_id) {
            *guard = ActiveOperationSnapshot::default();
        }
    }
}

/// RAII scope guard for an active operation's lifecycle phase.
pub struct OperationPhaseGuard<'a> {
    tracker: &'a OperationStateTracker,
    tx_id: String,
}

impl OperationPhaseGuard<'_> {
    pub fn transition(&self, phase: OperationPhase) {
        self.tracker.set_phase_if_owner(&self.tx_id, phase);
    }
}

impl Drop for OperationPhaseGuard<'_> {
    fn drop(&mut self) {
        self.tracker.clear_if_owner(&self.tx_id);
    }
}

/// Classify a backend error string into a stable machine code for frontend dual-layer copy.
pub fn classify_error_code(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if raw.contains("正在运行")
        || raw.contains("请先完全退出")
        || lower.contains("process") && raw.contains("退出")
    {
        "process_running"
    } else if raw.contains("被占用")
        || raw.contains("目标目录已锁定")
        || lower.contains("targetlocked")
    {
        "operation_busy"
    } else if raw.contains("安装标识") && (raw.contains("已绑定到其他") || raw.contains("复用"))
    {
        "install_id_conflict"
    } else if raw.contains("L4") && (raw.contains("二次确认") || raw.contains("确认")) {
        "l4_confirmation_required"
    } else if raw.contains("人工核查") || raw.contains("人工处理") || raw.contains("未解决事务")
    {
        "manual_review_required"
    } else if raw.contains("Authenticode")
        || raw.contains("Gatekeeper")
        || raw.contains("codesign")
        || raw.contains("签名")
    {
        "signature_failed"
    } else if raw.contains("SHA-256")
        || raw.contains("摘要不匹配")
        || raw.contains("完整性校验失败")
    {
        "integrity_mismatch"
    } else if raw.contains("符号链接") || raw.contains("白名单") || raw.contains("路径越界")
    {
        "unsafe_path"
    } else if lower.contains("permission denied")
        || raw.contains("权限")
        || raw.contains("拒绝访问")
    {
        "permission"
    } else if lower.contains("timed out") || raw.contains("超时") {
        "timeout"
    } else if lower.contains("reqwest") || raw.contains("网络") || raw.contains("重定向被拦截")
    {
        "network"
    } else if raw.contains("前置条件") || raw.contains("已拒绝") || raw.contains("已阻止")
    {
        "precondition_failed"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_policy_blocks_only_committing_and_finishing_and_raii_resets_to_idle() {
        let tracker = OperationStateTracker::new();
        assert_eq!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Allow
        );
        assert_eq!(
            tracker.evaluate_quit_policy(false, true),
            QuitPolicy::Confirm
        );

        {
            let guard = tracker.enter("codex-localize", "tx-1", OperationPhase::Preparing);
            assert_eq!(
                tracker.evaluate_quit_policy(false, false),
                QuitPolicy::Allow
            );
            assert_eq!(
                tracker.evaluate_quit_policy(false, true),
                QuitPolicy::Confirm
            );

            guard.transition(OperationPhase::Committing);
            match tracker.evaluate_quit_policy(false, false) {
                QuitPolicy::Block {
                    phase,
                    reason_code,
                    operation_kind,
                    ..
                } => {
                    assert_eq!(phase, OperationPhase::Committing);
                    assert_eq!(reason_code, "committing");
                    assert_eq!(operation_kind.as_deref(), Some("codex-localize"));
                }
                other => panic!("expected QuitPolicy::Block during Committing, got {other:?}"),
            }

            guard.transition(OperationPhase::Finishing);
            assert!(matches!(
                tracker.evaluate_quit_policy(false, false),
                QuitPolicy::Block {
                    phase: OperationPhase::Finishing,
                    ..
                }
            ));
            // Explicit force-quit still overrides.
            assert_eq!(tracker.evaluate_quit_policy(true, true), QuitPolicy::Allow);
        }

        // Guard dropped -> tracker cleanly returns to Idle.
        let snap = tracker.snapshot();
        assert!(!snap.busy);
        assert_eq!(snap.phase, OperationPhase::Idle);
        assert_eq!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Allow
        );
    }

    #[test]
    fn error_code_classifier_maps_known_failure_classes_stably() {
        assert_eq!(
            classify_error_code("检测到 Codex.exe 正在运行，请先完全退出后再试"),
            "process_running"
        );
        assert_eq!(
            classify_error_code("安装标识 shared-id 已绑定到其他安装目录，拒绝复用"),
            "install_id_conflict"
        );
        assert_eq!(
            classify_error_code("需要二次确认后才能删除 L4 用户配置与聊天记录"),
            "l4_confirmation_required"
        );
        assert_eq!(
            classify_error_code("存在未解决事务 tx-9，已阻止操作，请人工核查"),
            "manual_review_required"
        );
        assert_eq!(
            classify_error_code("Windows Authenticode 签名未通过校验"),
            "signature_failed"
        );
        assert_eq!(
            classify_error_code("安装包 SHA-256 完整性校验失败"),
            "integrity_mismatch"
        );
        assert_eq!(
            classify_error_code("拒绝处理包含符号链接或重解析点的目录"),
            "unsafe_path"
        );
    }
}
