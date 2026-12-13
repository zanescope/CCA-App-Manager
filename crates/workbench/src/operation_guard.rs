//! Operation lifecycle phase tracking, cancellation arbitration, and point-of-no-return quit gating.
//!
//! Tracks ALL concurrently/nested active operations by unique `guard_id` so an inner operation
//! entering `Preparing` or dropping can NEVER mask or clear an outer operation's `Committing`
//! or `Finishing` quit protection.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const OPERATION_CANCELLED: &str = "操作已取消。";

/// Lifecycle phase of an active mutating operation in this workbench process.
#[derive(ts_rs::TS, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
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
#[derive(ts_rs::TS, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActiveOperationSnapshot {
    pub busy: bool,
    pub phase: OperationPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub operation_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tx_id: Option<String>,
    #[serde(default)]
    pub active_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub progress: Option<OperationProgress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<OperationProgress>,
}

/// Per-operation event. A final Idle closes only this ID. Revisions order
/// events observed from different worker threads.
#[derive(ts_rs::TS, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationProgress {
    pub operation_id: String,
    pub operation_kind: String,
    pub phase: OperationPhase,
    pub revision: u64,
    pub cancellable: bool,
    pub completed_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CancelOutcome {
    Accepted,
    PastBoundary,
    NotActive,
}

/// Backend decision for window close / app quit requests (`CloseRequested` & `ExitRequested`).
#[derive(ts_rs::TS, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        #[ts(optional)]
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
    progress: OperationProgress,
    token: CancellationToken,
    last_bytes_event: Option<std::time::Instant>,
    tx_id: String,
}

type PhaseObserver = Arc<dyn Fn(&ActiveOperationSnapshot, &QuitPolicy) + Send + Sync>;

type ProgressObserver = Arc<dyn Fn(OperationProgress) + Send + Sync>;

/// Thread-safe multi-entry tracker supporting nested and concurrent operations.
/// Every live `OperationPhaseGuard` owns a distinct slot; `snapshot()` and `evaluate_quit_policy()`
/// always evaluate ALL live operations and select the highest-severity phase.
#[derive(Default)]
pub struct OperationStateTracker {
    next_guard_id: AtomicU64,
    active: Mutex<Vec<TrackedOperation>>,
    observer: Mutex<Option<PhaseObserver>>,
    progress_observer: Mutex<Option<ProgressObserver>>,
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

    pub fn set_progress_observer(
        &self,
        observer: impl Fn(OperationProgress) + Send + Sync + 'static,
    ) {
        *self
            .progress_observer
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(observer));
    }

    fn emit(&self, progress: OperationProgress) {
        let observer = self
            .progress_observer
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(notify) = observer {
            notify(progress);
        }
    }

    /// Cancellation and the transition across the durable-write boundary share one lock.
    pub fn cancel(&self, operation_id: &str) -> CancelOutcome {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = active
            .iter_mut()
            .find(|op| op.progress.operation_id == operation_id)
        else {
            return CancelOutcome::NotActive;
        };
        if entry.token.is_cancelled() {
            return CancelOutcome::Accepted;
        }
        if !entry.progress.cancellable {
            return CancelOutcome::PastBoundary;
        }
        entry.token.cancel();
        entry.progress.cancellable = false;
        entry.progress.revision += 1;
        let event = entry.progress.clone();
        drop(active);
        self.emit(event);
        CancelOutcome::Accepted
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
        let progress = OperationProgress {
            operation_id: Uuid::new_v4().to_string(),
            operation_kind: operation_kind.into(),
            phase: initial_phase,
            revision: 1,
            cancellable: matches!(
                initial_phase,
                OperationPhase::Preparing | OperationPhase::Verifying | OperationPhase::Downloading
            ),
            completed_bytes: None,
            total_bytes: None,
        };
        let token = CancellationToken::new();
        active.push(TrackedOperation {
            guard_id,
            progress: progress.clone(),
            token: token.clone(),
            last_bytes_event: None,
            tx_id: tx_id.into(),
        });
        drop(active);
        self.emit(progress);
        self.notify_observer();
        OperationPhaseGuard {
            tracker: self,
            guard_id,
            token,
        }
    }

    pub fn snapshot(&self) -> ActiveOperationSnapshot {
        let active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(top) = active
            .iter()
            .max_by_key(|op| (op.progress.phase.severity_rank(), op.guard_id))
        else {
            return ActiveOperationSnapshot::default();
        };
        let operations = active.iter().map(|op| op.progress.clone()).collect();
        ActiveOperationSnapshot {
            busy: top.progress.phase != OperationPhase::Idle,
            phase: top.progress.phase,
            operation_kind: Some(top.progress.operation_kind.clone()),
            progress: Some(top.progress.clone()),
            operations,
            tx_id: (!top.tx_id.is_empty()).then(|| top.tx_id.clone()),
            active_count: active.len(),
        }
    }

    pub fn evaluate_quit_policy(&self, force_quit: bool, confirm_close: bool) -> QuitPolicy {
        let snap = self.snapshot();
        QuitPolicy::evaluate(force_quit, confirm_close, &snap)
    }

    fn set_phase_by_guard_id(
        &self,
        guard_id: u64,
        phase: OperationPhase,
    ) -> Result<(), crate::WorkbenchError> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = active
            .iter_mut()
            .find(|op| op.guard_id == guard_id)
            .expect("live guard");
        if entry.token.is_cancelled() {
            return Err(crate::WorkbenchError::cancelled());
        }
        if entry.progress.phase == phase {
            return Ok(());
        }
        if phase == OperationPhase::Idle
            || (entry.progress.phase.is_point_of_no_return() && !phase.is_point_of_no_return())
        {
            return Err(crate::WorkbenchError::precondition(
                "操作越过提交边界后必须完成收尾，Idle 由作用域退出时发布。",
            ));
        }
        entry.progress.phase = phase;
        entry.progress.cancellable &= matches!(
            phase,
            OperationPhase::Preparing | OperationPhase::Verifying | OperationPhase::Downloading
        );
        entry.progress.completed_bytes = None;
        entry.progress.total_bytes = None;
        entry.progress.revision += 1;
        let event = entry.progress.clone();
        drop(active);
        self.emit(event);
        self.notify_observer();
        Ok(())
    }

    fn remove_by_guard_id(&self, guard_id: u64) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(index) = active.iter().position(|op| op.guard_id == guard_id) else {
            return;
        };
        let mut event = active.remove(index).progress;
        event.phase = OperationPhase::Idle;
        event.cancellable = false;
        event.revision += 1;
        drop(active);
        self.emit(event);
        self.notify_observer();
    }
}

/// RAII scope guard for an active operation's lifecycle phase.
pub struct OperationPhaseGuard<'a> {
    tracker: &'a OperationStateTracker,
    guard_id: u64,
    token: CancellationToken,
}

impl OperationPhaseGuard<'_> {
    pub fn transition(&self, phase: OperationPhase) -> Result<(), crate::WorkbenchError> {
        self.tracker.set_phase_by_guard_id(self.guard_id, phase)
    }

    pub(crate) fn token(&self) -> &CancellationToken {
        &self.token
    }

    pub(crate) fn checkpoint(&self) -> Result<(), crate::WorkbenchError> {
        if self.token.is_cancelled() {
            Err(crate::WorkbenchError::cancelled())
        } else {
            Ok(())
        }
    }

    pub(crate) fn report_bytes(&self, completed: u64, total: u64) {
        let mut active = self
            .tracker
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(entry) = active.iter_mut().find(|op| op.guard_id == self.guard_id) else {
            return;
        };
        if entry.token.is_cancelled() || entry.progress.phase != OperationPhase::Downloading {
            return;
        }
        entry.progress.completed_bytes = Some(completed);
        entry.progress.total_bytes = Some(total);
        // Snapshot queries always receive the latest counts. Bound IPC fanout for small chunks.
        if completed != total
            && entry
                .last_bytes_event
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(100))
        {
            return;
        }
        entry.last_bytes_event = Some(std::time::Instant::now());
        entry.progress.revision += 1;
        let event = entry.progress.clone();
        drop(active);
        self.tracker.emit(event);
    }
}

impl Drop for OperationPhaseGuard<'_> {
    fn drop(&mut self) {
        self.tracker.remove_by_guard_id(self.guard_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_and_commit_have_exactly_one_winner_and_stale_ids_are_inert() {
        use std::sync::Barrier;
        let tracker = OperationStateTracker::new();
        for _ in 0..48 {
            let guard = tracker.enter("test", "same-wal-label", OperationPhase::Preparing);
            let id = tracker.snapshot().progress.unwrap().operation_id;
            let start = Barrier::new(2);
            let (cancel, crossed) = std::thread::scope(|scope| {
                let cancel = scope.spawn(|| {
                    start.wait();
                    tracker.cancel(&id)
                });
                start.wait();
                let crossed = guard.transition(OperationPhase::Committing).is_ok();
                (cancel.join().unwrap(), crossed)
            });
            match cancel {
                CancelOutcome::Accepted => {
                    assert!(!crossed);
                    assert!(guard.checkpoint().is_err());
                }
                CancelOutcome::PastBoundary => {
                    assert!(crossed);
                    guard.transition(OperationPhase::Finishing).unwrap();
                    assert!(guard.transition(OperationPhase::Preparing).is_err());
                    assert!(guard.transition(OperationPhase::Idle).is_err());
                    assert_eq!(tracker.snapshot().phase, OperationPhase::Finishing);
                    assert_eq!(tracker.cancel(&id), CancelOutcome::PastBoundary);
                }
                CancelOutcome::NotActive => panic!("live guard missing"),
            }
            drop(guard);
            let newer = tracker.enter("test", "same-wal-label", OperationPhase::Downloading);
            assert_eq!(tracker.cancel(&id), CancelOutcome::NotActive);
            assert!(newer.checkpoint().is_ok());
        }
    }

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
        outer.transition(OperationPhase::Committing).unwrap();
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
            inner.transition(OperationPhase::Finishing).unwrap();
            assert!(matches!(
                tracker.evaluate_quit_policy(false, false),
                QuitPolicy::Block {
                    phase: OperationPhase::Committing,
                    ..
                }
            ));
        }

        // After inner drops, outer is STILL tracked; transitioning outer to Finishing stays Blocked!
        outer.transition(OperationPhase::Finishing).unwrap();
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
    fn snapshot_exposes_all_concurrent_operations_and_cancels_independently() {
        let tracker = OperationStateTracker::new();
        assert!(tracker.snapshot().operations.is_empty());

        let ag = tracker.enter(
            "catalog-download:antigravity",
            "tx-ag",
            OperationPhase::Downloading,
        );
        ag.report_bytes(40, 100);
        let codex = tracker.enter(
            "codex-store-upgrade",
            "tx-codex",
            OperationPhase::Preparing,
        );

        let snap = tracker.snapshot();
        assert!(snap.busy);
        assert_eq!(snap.active_count, 2);
        assert_eq!(snap.operations.len(), 2);
        assert_eq!(snap.operations[0].operation_kind, "catalog-download:antigravity");
        assert_eq!(snap.operations[0].completed_bytes, Some(40));
        assert_eq!(snap.operations[0].total_bytes, Some(100));
        assert_eq!(snap.operations[1].operation_kind, "codex-store-upgrade");

        let ag_id = snap.operations[0].operation_id.clone();
        assert_eq!(tracker.cancel(&ag_id), CancelOutcome::Accepted);
        assert!(ag.checkpoint().is_err());
        assert!(codex.checkpoint().is_ok());

        drop(ag);
        let after_ag = tracker.snapshot();
        assert!(after_ag.busy);
        assert_eq!(after_ag.active_count, 1);
        assert_eq!(after_ag.operations.len(), 1);
        assert_eq!(after_ag.operations[0].operation_kind, "codex-store-upgrade");

        drop(codex);
        let idle = tracker.snapshot();
        assert!(!idle.busy);
        assert_eq!(idle.active_count, 0);
        assert!(idle.operations.is_empty());
    }
}
