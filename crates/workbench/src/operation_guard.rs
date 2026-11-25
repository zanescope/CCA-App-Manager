//! Operation lifecycle phase tracking, point-of-no-return quit gating (`QuitPolicy`),
//! and stable backend error-code classification for dual-layer UI messaging.
//!
//! Tracks ALL concurrently/nested active operations by unique `guard_id` so an inner operation
//! entering `Preparing` or dropping can NEVER mask or clear an outer operation's `Committing`
//! or `Finishing` quit protection.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// Lifecycle phase of an active mutating operation in this workbench process.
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

    fn severity_rank(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Preparing => 1,
            Self::Downloading => 2,
            Self::Verifying => 3,
            Self::Applying => 4,
            Self::Finishing => 5,
            Self::Committing => 6,
        }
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

/// Serializable snapshot of the highest-severity active operation (read-only query for UI / close).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActiveOperationSnapshot {
    pub busy: bool,
    pub phase: OperationPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_id: Option<String>,
    #[serde(default)]
    pub active_count: usize,
}

/// Backend decision for window close / app quit requests (`CloseRequested` & `ExitRequested`).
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

#[derive(Debug, Clone)]
struct TrackedOperation {
    guard_id: u64,
    phase: OperationPhase,
    operation_kind: String,
    tx_id: String,
}

type PhaseObserver = Arc<dyn Fn(&ActiveOperationSnapshot, &QuitPolicy) + Send + Sync>;

/// Thread-safe multi-entry tracker supporting nested and concurrent operations.
/// Every live `OperationPhaseGuard` owns a distinct slot; `snapshot()` and `evaluate_quit_policy()`
/// always evaluate ALL live operations and select the highest-severity phase.
#[derive(Default)]
pub struct OperationStateTracker {
    next_guard_id: AtomicU64,
    active: Mutex<Vec<TrackedOperation>>,
    observer: Mutex<Option<PhaseObserver>>,
}

impl std::fmt::Debug for OperationStateTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperationStateTracker")
            .field("snapshot", &self.snapshot())
            .finish()
    }
}

impl OperationStateTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach a read-only synchronous observer invoked after every phase entry, transition, or
    /// guard exit (used in integration tests to verify point-of-no-return quit gating across
    /// real WAL rollback/commit windows without timing races).
    pub fn set_phase_observer<F>(&self, observer: Option<F>)
    where
        F: Fn(&ActiveOperationSnapshot, &QuitPolicy) + Send + Sync + 'static,
    {
        let mut slot = self
            .observer
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *slot = observer.map(|f| Arc::new(f) as PhaseObserver);
    }

    fn notify_observer(&self) {
        let cb = self
            .observer
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        if let Some(cb) = cb {
            let snap = self.snapshot();
            let policy = QuitPolicy::evaluate(false, false, &snap);
            cb(&snap, &policy);
        }
    }

    /// Enter a tracked operation scope. The returned RAII guard tracks ONLY its own `guard_id`
    /// and removes ONLY its own entry on drop — never overwriting or clearing outer operations.
    pub fn enter<'a>(
        &'a self,
        operation_kind: impl Into<String>,
        tx_id: impl Into<String>,
        initial_phase: OperationPhase,
    ) -> OperationPhaseGuard<'a> {
        let guard_id = self.next_guard_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        active.push(TrackedOperation {
            guard_id,
            phase: initial_phase,
            operation_kind: operation_kind.into(),
            tx_id: tx_id.into(),
        });
        drop(active);
        self.notify_observer();
        OperationPhaseGuard {
            tracker: self,
            guard_id,
        }
    }

    pub fn snapshot(&self) -> ActiveOperationSnapshot {
        let active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(top) = active
            .iter()
            .max_by_key(|op| (op.phase.severity_rank(), op.guard_id))
        else {
            return ActiveOperationSnapshot::default();
        };
        ActiveOperationSnapshot {
            busy: top.phase != OperationPhase::Idle,
            phase: top.phase,
            operation_kind: Some(top.operation_kind.clone()),
            tx_id: Some(top.tx_id.clone()),
            active_count: active.len(),
        }
    }

    pub fn evaluate_quit_policy(&self, force_quit: bool, confirm_close: bool) -> QuitPolicy {
        let snap = self.snapshot();
        QuitPolicy::evaluate(force_quit, confirm_close, &snap)
    }

    fn set_phase_by_guard_id(&self, guard_id: u64, phase: OperationPhase) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(entry) = active.iter_mut().find(|op| op.guard_id == guard_id) {
            entry.phase = phase;
        }
        drop(active);
        self.notify_observer();
    }

    fn remove_by_guard_id(&self, guard_id: u64) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        active.retain(|op| op.guard_id != guard_id);
        drop(active);
        self.notify_observer();
    }
}

/// RAII scope guard for an active operation's lifecycle phase.
pub struct OperationPhaseGuard<'a> {
    tracker: &'a OperationStateTracker,
    guard_id: u64,
}

impl OperationPhaseGuard<'_> {
    pub fn transition(&self, phase: OperationPhase) {
        self.tracker.set_phase_by_guard_id(self.guard_id, phase);
    }
}

impl Drop for OperationPhaseGuard<'_> {
    fn drop(&mut self) {
        self.tracker.remove_by_guard_id(self.guard_id);
    }
}

/// Classify a backend error string (including native English `tx-engine` / `installer` /
/// `electron-state` errors as well as Chinese coordinator messages) into a stable machine code
/// for frontend dual-layer copy.
pub fn classify_error_code(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if raw.contains("正在运行")
        || raw.contains("请先完全退出")
        || (lower.contains("process") && raw.contains("退出"))
    {
        "process_running"
    } else if raw.contains("被占用")
        || raw.contains("目标目录已锁定")
        || lower.contains("target directory is locked")
        || lower.contains("locked by another process")
        || lower.contains("targetlocked")
    {
        "operation_busy"
    } else if raw.contains("安装标识") && (raw.contains("已绑定到其他") || raw.contains("复用"))
    {
        "install_id_conflict"
    } else if raw.contains("L4") && (raw.contains("二次确认") || raw.contains("确认")) {
        "l4_confirmation_required"
    } else if raw.contains("人工核查")
        || raw.contains("人工处理")
        || raw.contains("未解决事务")
        || lower.contains("recovery_blocked")
        || lower.contains("manualreview")
    {
        "manual_review_required"
    } else if raw.contains("Authenticode")
        || raw.contains("Gatekeeper")
        || raw.contains("codesign")
        || raw.contains("签名")
        || lower.contains("signature")
    {
        "signature_failed"
    } else if raw.contains("SHA-256")
        || raw.contains("摘要不匹配")
        || raw.contains("完整性校验失败")
        || lower.contains("integrity mismatch")
        || lower.contains("checksum")
    {
        "integrity_mismatch"
    } else if raw.contains("符号链接")
        || raw.contains("重解析点")
        || raw.contains("白名单")
        || raw.contains("路径越界")
        || lower.contains("unsafe path")
        || lower.contains("symlink")
    {
        "unsafe_path"
    } else if lower.contains("permission denied")
        || lower.contains("access is denied")
        || raw.contains("权限")
        || raw.contains("拒绝访问")
    {
        "permission"
    } else if lower.contains("timed out")
        || lower.contains("exceeded total timeout")
        || lower.contains("stalled")
        || raw.contains("超时")
    {
        "timeout"
    } else if lower.contains("reqwest")
        || lower.contains("redirect")
        || raw.contains("网络")
        || raw.contains("重定向被拦截")
    {
        "network"
    } else if raw.contains("前置条件")
        || raw.contains("已拒绝")
        || raw.contains("已阻止")
        || lower.contains("unverifiedversionchange")
        || lower.contains("baselineblocked")
    {
        "precondition_failed"
    } else {
        "unknown"
    }
}

/// Structured IPC failure payload carrying a stable machine `code` alongside the diagnostic `message`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: String,
    pub message: String,
}

impl IpcError {
    pub fn from_message(message: impl Into<String>) -> Self {
        let message = message.into();
        let code = classify_error_code(&message).to_string();
        Self { code, message }
    }
}

impl From<String> for IpcError {
    fn from(message: String) -> Self {
        Self::from_message(message)
    }
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_policy_preserves_outer_committing_block_across_nested_operations() {
        let tracker = OperationStateTracker::new();
        assert_eq!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Allow
        );

        let outer = tracker.enter(
            "codex-archive-install",
            "tx-outer",
            OperationPhase::Preparing,
        );
        outer.transition(OperationPhase::Committing);
        assert!(matches!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Block {
                phase: OperationPhase::Committing,
                ..
            }
        ));

        {
            // Nested inner operation entering Preparing MUST NOT relax outer Committing block!
            let inner = tracker.enter("codex-localize", "tx-inner", OperationPhase::Preparing);
            let snap = tracker.snapshot();
            assert_eq!(snap.phase, OperationPhase::Committing);
            assert_eq!(snap.active_count, 2);
            assert!(matches!(
                tracker.evaluate_quit_policy(false, false),
                QuitPolicy::Block {
                    phase: OperationPhase::Committing,
                    ..
                }
            ));
            inner.transition(OperationPhase::Finishing);
            assert!(matches!(
                tracker.evaluate_quit_policy(false, false),
                QuitPolicy::Block {
                    phase: OperationPhase::Committing,
                    ..
                }
            ));
        }

        // After inner drops, outer is STILL tracked; transitioning outer to Finishing stays Blocked!
        outer.transition(OperationPhase::Finishing);
        let snap_after_inner = tracker.snapshot();
        assert!(snap_after_inner.busy);
        assert_eq!(snap_after_inner.phase, OperationPhase::Finishing);
        assert_eq!(snap_after_inner.active_count, 1);
        assert!(matches!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Block {
                phase: OperationPhase::Finishing,
                ..
            }
        ));
        assert_eq!(tracker.evaluate_quit_policy(true, true), QuitPolicy::Allow);

        drop(outer);
        let final_snap = tracker.snapshot();
        assert!(!final_snap.busy);
        assert_eq!(final_snap.phase, OperationPhase::Idle);
        assert_eq!(final_snap.active_count, 0);
        assert_eq!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Allow
        );
    }

    #[test]
    fn error_code_classifier_maps_real_tx_engine_and_chinese_failure_classes_stably() {
        assert_eq!(
            classify_error_code(
                "target directory is locked by another process (flavor=community, tx=tx-1)"
            ),
            "operation_busy"
        );
        assert_eq!(
            classify_error_code("检测到 ChatGPT.exe 正在运行，请先完全退出后再试"),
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
