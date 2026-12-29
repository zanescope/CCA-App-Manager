//! Operation lifecycle phase tracking, cancellation arbitration, and point-of-no-return quit gating.
//!
//! Tracks ALL concurrently/nested active operations by unique `guard_id` so an inner operation
//! entering `Preparing` or dropping can NEVER mask or clear an outer operation's `Committing`
//! or `Finishing` quit protection.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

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
    Queued,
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

    fn cancellable(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Preparing | Self::Verifying | Self::Downloading
        )
    }

    fn severity_rank(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Queued => 1,
            Self::Preparing => 2,
            Self::Downloading => 3,
            Self::Verifying => 4,
            Self::Applying => 5,
            Self::Finishing => 6,
            Self::Committing => 7,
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
            Self::Queued => format!("操作正在排队（{label}），退出将取消本次操作。"),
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

// Legacy identities remain observable to internal listeners and recovery.
// Normalize only the copies sent across the display boundary.
pub(crate) fn display_kind(kind: &mut String) {
    for prefix in ["claude-", "antigravity-"] {
        if kind
            .strip_prefix(prefix)
            .and_then(|s| s.strip_prefix(prefix))
            .is_some_and(|s| s.starts_with("portal-"))
        {
            kind.drain(..prefix.len());
            return;
        }
    }
}

impl ActiveOperationSnapshot {
    pub fn for_display(mut self) -> Self {
        if let Some(kind) = &mut self.operation_kind {
            display_kind(kind);
        }
        for event in self.progress.iter_mut().chain(self.operations.iter_mut()) {
            display_kind(&mut event.operation_kind);
        }
        self
    }
}

impl OperationProgress {
    pub fn for_display(mut self) -> Self {
        display_kind(&mut self.operation_kind);
        self
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub download_state: Option<String>,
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
    target_ids: Vec<String>,
    handoff_thread: Option<std::thread::ThreadId>,
    progress: OperationProgress,
    delivery: Arc<Mutex<ProgressQueue>>,
    token: CancellationToken,
    download_commands: Option<tokio::sync::mpsc::UnboundedSender<DownloadAction>>,
    last_bytes_event: Option<std::time::Instant>,
    tx_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DownloadAction {
    Pause,
    Resume,
    TryOthers,
    Restart,
    Keep,
}

impl TrackedOperation {
    fn conflicts_with(&self, targets: &[String]) -> bool {
        self.target_ids.iter().any(|id| targets.contains(id))
    }

    // Enqueue in the same critical section that assigned the revision. A
    // cancellation can wake a worker that drops its guard immediately.
    fn enqueue(&self) -> ProgressDrain {
        let mut queue = self.delivery.lock().unwrap_or_else(|p| p.into_inner());
        queue.pending.push_back(self.progress.clone());
        if queue.draining {
            return ProgressDrain(None);
        }
        queue.draining = true;
        ProgressDrain(Some(Arc::clone(&self.delivery)))
    }
}

#[derive(Debug, Default)]
struct ProgressQueue {
    pending: VecDeque<OperationProgress>,
    draining: bool,
}

// Only the first producer drains this operation's queue. It owns the queue
// through the terminal Idle, even after removal from the active set. Nested
// notifications append without waiting for a callback to return.
struct ProgressDrain(Option<Arc<Mutex<ProgressQueue>>>);

impl Iterator for ProgressDrain {
    type Item = OperationProgress;

    fn next(&mut self) -> Option<Self::Item> {
        let mut queue = self.0.as_ref()?.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(progress) = queue.pending.pop_front() {
            return Some(progress);
        }
        // Hand ownership back atomically with observing the queue empty.
        queue.draining = false;
        drop(queue);
        self.0 = None;
        None
    }
}

impl Drop for ProgressDrain {
    fn drop(&mut self) {
        // If an observer unwinds, a future producer can resume the queue.
        if let Some(queue) = self.0.take() {
            queue.lock().unwrap_or_else(|p| p.into_inner()).draining = false;
        }
    }
}

type PhaseObserver = Arc<dyn Fn(&ActiveOperationSnapshot, &QuitPolicy) + Send + Sync>;

type ProgressObserver = Arc<dyn Fn(OperationProgress) + Send + Sync>;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum UpdateExit {
    #[default]
    Open,
    Launching,
    Exiting,
}

/// Dropping a failed launch reopens admission. Once the installer accepts
/// handoff, no late IPC request may open a transaction before Tauri exits.
pub(crate) struct UpdateExitReservation<'a>(&'a OperationStateTracker);

impl UpdateExitReservation<'_> {
    pub(crate) fn handoff(self) {
        *self.0.update_exit.lock().unwrap_or_else(|p| p.into_inner()) = UpdateExit::Exiting;
    }
}

impl Drop for UpdateExitReservation<'_> {
    fn drop(&mut self) {
        let mut state = self.0.update_exit.lock().unwrap_or_else(|p| p.into_inner());
        if *state == UpdateExit::Launching {
            *state = UpdateExit::Open;
        }
    }
}

/// Thread-safe multi-entry tracker supporting nested and concurrent operations.
/// Every live `OperationPhaseGuard` owns a distinct slot; `snapshot()` and `evaluate_quit_policy()`
/// always evaluate ALL live operations and select the highest-severity phase.
#[derive(Default)]
pub struct OperationStateTracker {
    next_guard_id: AtomicU64,
    active: Mutex<Vec<TrackedOperation>>,
    update_exit: Mutex<UpdateExit>,
    queue_changed: Condvar,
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

    pub(crate) fn reserve_update_exit(
        &self,
    ) -> Result<UpdateExitReservation<'_>, crate::WorkbenchError> {
        // Always take active before update_exit, exactly as in register and
        // snapshot. No mutex is held while auditing or invoking the OS.
        let active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let mut state = self.update_exit.lock().unwrap_or_else(|p| p.into_inner());
        if !active.is_empty() || *state != UpdateExit::Open {
            return Err(crate::WorkbenchError::precondition(
                "仍有操作正在进行，请等待完成后再启动管理器更新。",
            ));
        }
        *state = UpdateExit::Launching;
        Ok(UpdateExitReservation(self))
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

    fn emit(&self, events: ProgressDrain) {
        for progress in events {
            let observer = self
                .progress_observer
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(notify) = observer {
                notify(progress);
            }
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
        let queued = entry.progress.phase == OperationPhase::Queued;
        let event = entry.enqueue();
        drop(active);
        if queued {
            self.queue_changed.notify_all();
        }
        self.emit(event);
        CancelOutcome::Accepted
    }

    /// Commands are bound to a single live download. A delayed confirmation must
    /// never discard progress accumulated since its prompt was displayed.
    pub fn control_download(&self, id: &str, action: &str, revision: u64) -> bool {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = active.iter_mut().find(|e| e.progress.operation_id == id) else {
            return false;
        };
        let p = &mut entry.progress;
        if p.phase != OperationPhase::Downloading || !p.cancellable || entry.token.is_cancelled() {
            return false;
        }
        let command = match (p.download_state.as_deref(), action) {
            (
                Some(
                    "connecting" | "receiving" | "resuming" | "continued" | "switching"
                    | "restarting",
                ),
                "pause",
            ) if p.completed_bytes != p.total_bytes => DownloadAction::Pause,
            (Some("paused" | "retry"), "resume") => DownloadAction::Resume,
            (Some("confirm-switch"), "try-others") if p.revision == revision => {
                DownloadAction::TryOthers
            }
            (Some("confirm-restart"), "restart") if p.revision == revision => {
                DownloadAction::Restart
            }
            (Some("confirm-switch" | "confirm-restart" | "retry" | "paused"), "keep") => {
                DownloadAction::Keep
            }
            _ => return false,
        };
        if !entry
            .download_commands
            .as_ref()
            .is_some_and(|tx| tx.send(command).is_ok())
        {
            return false;
        }
        p.download_state = Some("changing".into());
        p.revision += 1;
        let event = entry.enqueue();
        drop(active);
        self.emit(event);
        true
    }

    fn notify_observer(&self) {
        let cb = self
            .observer
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        if let Some(cb) = cb {
            let snap = self.snapshot().for_display();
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
        // Preserve the public observer API for callers that do not mutate.
        // A rejected observer never owns an active slot or crosses a boundary.
        self.try_enter(operation_kind, tx_id, initial_phase)
            .unwrap_or_else(|_| {
                let token = CancellationToken::new();
                token.cancel();
                OperationPhaseGuard {
                    tracker: self,
                    guard_id: 0,
                    was_queued: false,
                    token,
                }
            })
    }

    pub(crate) fn try_enter<'a>(
        &'a self,
        operation_kind: impl Into<String>,
        tx_id: impl Into<String>,
        initial_phase: OperationPhase,
    ) -> Result<OperationPhaseGuard<'a>, crate::WorkbenchError> {
        self.register(operation_kind, tx_id, initial_phase, Vec::new())
    }

    /// Reserve all matching lock targets together, before acquiring any OS locks.
    /// The active list is also the FIFO: a later writer cannot bypass an earlier
    /// waiter on a shared target, but unrelated directories can proceed immediately.
    pub(crate) fn enter_for_targets(
        &self,
        operation_kind: &str,
        tx_id: &str,
        target_ids: Vec<String>,
    ) -> Result<OperationPhaseGuard<'_>, crate::WorkbenchError> {
        let guard = self.register(operation_kind, tx_id, OperationPhase::Preparing, target_ids)?;
        if guard.was_queued {
            // Synchronous desktop commands may run on the async worker pool.
            // Let the runtime replace a waiting worker so other commands can run.
            if tokio::runtime::Handle::try_current().is_ok_and(|handle| {
                handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
            }) {
                tokio::task::block_in_place(|| guard.wait_for_turn())?;
            } else {
                guard.wait_for_turn()?;
            }
            guard.transition(OperationPhase::Preparing)?;
        }
        guard.checkpoint()?;
        Ok(guard)
    }

    fn register(
        &self,
        operation_kind: impl Into<String>,
        tx_id: impl Into<String>,
        initial_phase: OperationPhase,
        target_ids: Vec<String>,
    ) -> Result<OperationPhaseGuard<'_>, crate::WorkbenchError> {
        let guard_id = self.next_guard_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if *self.update_exit.lock().unwrap_or_else(|p| p.into_inner()) != UpdateExit::Open {
            return Err(crate::WorkbenchError::precondition(
                "管理器正在启动更新，已暂停接收新操作。",
            ));
        }
        // Admission and the emptiness check share the same critical section.
        // A clear cannot race a new transaction, even one without target IDs.
        let operation_kind = operation_kind.into();
        if (operation_kind == "audit-clear" && !active.is_empty())
            || active
                .iter()
                .any(|op| op.progress.operation_kind == "audit-clear")
        {
            return Err(crate::WorkbenchError::new(
                crate::ErrorCode::OperationBusy,
                "操作尚未结束，暂时无法清空审计或开始新的写入。",
            ));
        }
        let queued = !target_ids.is_empty()
            && active.iter().any(|op| op.conflicts_with(&target_ids))
            && !active.iter().any(|op| {
                op.handoff_thread == Some(std::thread::current().id())
                    && op.target_ids == target_ids
            });
        let phase = if queued {
            OperationPhase::Queued
        } else {
            initial_phase
        };
        let progress = OperationProgress {
            operation_id: Uuid::new_v4().to_string(),
            operation_kind,
            phase,
            revision: 1,
            cancellable: phase.cancellable(),
            completed_bytes: None,
            total_bytes: None,
            download_state: None,
        };
        let token = CancellationToken::new();
        let entry = TrackedOperation {
            guard_id,
            target_ids,
            handoff_thread: None,
            progress,
            delivery: Arc::default(),
            token: token.clone(),
            download_commands: None,
            last_bytes_event: None,
            tx_id: tx_id.into(),
        };
        let event = entry.enqueue();
        active.push(entry);
        drop(active);
        let guard = OperationPhaseGuard {
            tracker: self,
            guard_id,
            was_queued: queued,
            token,
        };
        self.emit(event);
        self.notify_observer();
        Ok(guard)
    }

    pub fn snapshot(&self) -> ActiveOperationSnapshot {
        let active = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if *self.update_exit.lock().unwrap_or_else(|p| p.into_inner()) == UpdateExit::Launching {
            return ActiveOperationSnapshot {
                busy: true,
                phase: OperationPhase::Finishing,
                operation_kind: Some("manager-update-launch".into()),
                active_count: 1,
                ..Default::default()
            };
        }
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
        let snap = self.snapshot().for_display();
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
        if phase != OperationPhase::Downloading {
            entry.progress.download_state = None;
            entry.download_commands = None;
        }
        entry.progress.cancellable &= phase.cancellable();
        entry.progress.completed_bytes = None;
        entry.progress.total_bytes = None;
        entry.progress.revision += 1;
        let event = entry.enqueue();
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
        let mut removed = active.remove(index);
        removed.progress.phase = OperationPhase::Idle;
        removed.progress.cancellable = false;
        removed.progress.revision += 1;
        let event = removed.enqueue();
        drop(active);
        if !removed.target_ids.is_empty() {
            self.queue_changed.notify_all();
        }
        self.emit(event);
        self.notify_observer();
    }
}

/// RAII scope guard for an active operation's lifecycle phase.
pub struct OperationPhaseGuard<'a> {
    tracker: &'a OperationStateTracker,
    guard_id: u64,
    pub(crate) was_queued: bool,
    token: CancellationToken,
}

impl OperationPhaseGuard<'_> {
    /// After publication releases its OS locks, synchronous sub-operations on
    /// the same targets inherit this turn. Other writers still wait for Drop.
    pub(crate) fn begin_synchronous_handoff(&self) {
        let mut active = self
            .tracker
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = active
            .iter_mut()
            .find(|op| op.guard_id == self.guard_id)
            .expect("live guard");
        debug_assert_eq!(entry.progress.phase, OperationPhase::Finishing);
        entry.handoff_thread = Some(std::thread::current().id());
    }

    fn wait_for_turn(&self) -> Result<(), crate::WorkbenchError> {
        let mut active = self
            .tracker
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        loop {
            self.checkpoint()?;
            let index = active
                .iter()
                .position(|op| op.guard_id == self.guard_id)
                .expect("live guard");
            if !active[..index]
                .iter()
                .any(|op| op.conflicts_with(&active[index].target_ids))
            {
                return Ok(());
            }
            active = self
                .tracker
                .queue_changed
                .wait(active)
                .unwrap_or_else(|p| p.into_inner());
        }
    }

    pub fn transition(&self, phase: OperationPhase) -> Result<(), crate::WorkbenchError> {
        self.checkpoint()?;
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

    pub(crate) fn download_controls(&self) -> tokio::sync::mpsc::UnboundedReceiver<DownloadAction> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut active = self
            .tracker
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = active
            .iter_mut()
            .find(|op| op.guard_id == self.guard_id)
            .expect("live guard");
        entry.download_commands = Some(tx);
        rx
    }

    pub(crate) fn download_status(&self, state: &str, completed: u64, total: u64) {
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
        let p = &mut entry.progress;
        p.download_state = Some(state.into());
        p.completed_bytes = Some(completed);
        p.total_bytes = Some(total);
        p.revision += 1;
        let event = entry.enqueue();
        drop(active);
        self.tracker.emit(event);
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
        let event = entry.enqueue();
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
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn progress_preserves_cancel_before_idle_without_blocking_other_operations() {
        let tracker = Arc::new(OperationStateTracker::new());
        let weak = Arc::downgrade(&tracker);
        let (started, blocked) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let (events, received) = mpsc::channel();
        tracker.set_progress_observer(move |op| {
            if op.operation_kind == "old" && op.revision == 2 {
                let snapshot = weak.upgrade().unwrap().snapshot();
                assert_eq!(snapshot.progress.as_ref(), Some(&op));
                started.send(()).unwrap();
                wait.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
            events
                .send((op.operation_kind, op.phase, op.revision, op.cancellable))
                .unwrap();
        });
        let old = tracker.enter("old", "", OperationPhase::Verifying);
        let id = tracker.snapshot().progress.unwrap().operation_id;
        std::thread::scope(|scope| {
            let cancel = scope.spawn(|| tracker.cancel(&id));
            blocked.recv_timeout(Duration::from_secs(10)).unwrap();
            drop(old);
            assert!(!tracker.snapshot().busy);
            let next = tracker.enter("next", "", OperationPhase::Verifying);
            drop(next);
            resume.send(()).unwrap();
            assert_eq!(cancel.join().unwrap(), CancelOutcome::Accepted);
        });
        let events = received.try_iter().collect::<Vec<_>>();
        assert_eq!(
            events,
            [
                ("old".into(), OperationPhase::Verifying, 1, true),
                ("next".into(), OperationPhase::Verifying, 1, true),
                ("next".into(), OperationPhase::Idle, 2, false),
                ("old".into(), OperationPhase::Verifying, 2, false),
                ("old".into(), OperationPhase::Idle, 3, false),
            ]
        );
    }

    #[test]
    fn progress_observer_can_cancel_its_own_operation_without_reversing_revisions() {
        let tracker = Arc::new(OperationStateTracker::new());
        let weak = Arc::downgrade(&tracker);
        let (events, received) = mpsc::channel();
        tracker.set_progress_observer(move |op| {
            if op.revision == 1 {
                assert_eq!(
                    weak.upgrade().unwrap().cancel(&op.operation_id),
                    CancelOutcome::Accepted
                );
            }
            events.send(op.revision).unwrap();
        });
        let guard = tracker.enter("verify", "", OperationPhase::Verifying);
        assert!(guard.checkpoint().is_err());
        drop(guard);
        assert_eq!(received.try_iter().collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn update_exit_reservation_and_new_operations_are_mutually_exclusive() {
        let tracker = OperationStateTracker::new();
        for phase in [
            OperationPhase::Preparing,
            OperationPhase::Committing,
            OperationPhase::Finishing,
        ] {
            let _writer = tracker.enter("writer", "", phase);
            assert!(tracker.reserve_update_exit().is_err());
        }
        let reservation = tracker.reserve_update_exit().unwrap();
        assert!(matches!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Block { .. }
        ));
        assert!(tracker.reserve_update_exit().is_err());
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    assert!(tracker
                        .try_enter("another", "", OperationPhase::Applying)
                        .is_err());
                    assert!(tracker
                        .enter_for_targets("another", "", vec!["home".into()])
                        .is_err());
                })
                .join()
                .unwrap();
        });
        drop(reservation);
        assert!(tracker
            .try_enter("retry", "", OperationPhase::Preparing)
            .is_ok());
        tracker.reserve_update_exit().unwrap().handoff();
        assert_eq!(
            tracker.evaluate_quit_policy(false, false),
            QuitPolicy::Allow
        );
        assert!(tracker
            .try_enter("late", "", OperationPhase::Committing)
            .is_err());
    }

    #[test]
    fn writers_queue_in_order_across_shared_targets_and_continue_after_failure() {
        let tracker = OperationStateTracker::new();
        let (events, received) = mpsc::channel();
        tracker.set_progress_observer(move |op| {
            if matches!(op.phase, OperationPhase::Preparing | OperationPhase::Queued) {
                events.send((op.operation_kind, op.phase)).unwrap();
            }
        });
        let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
        std::thread::scope(|scope| {
            let first = tracker
                .enter_for_targets("first", "", vec!["home".into()])
                .unwrap();
            assert_eq!(next(), ("first".into(), OperationPhase::Preparing));
            let second = scope.spawn(|| -> Result<(), crate::WorkbenchError> {
                let _guard =
                    tracker.enter_for_targets("second", "", vec!["home".into(), "app".into()])?;
                Err(crate::WorkbenchError::precondition("write failed"))
            });
            assert_eq!(next(), ("second".into(), OperationPhase::Queued));
            let third = scope.spawn(|| {
                let _guard = tracker
                    .enter_for_targets("third", "", vec!["app".into()])
                    .unwrap();
            });
            assert_eq!(next(), ("third".into(), OperationPhase::Queued));
            assert_eq!(tracker.snapshot().operation_kind.as_deref(), Some("first"));
            let other = scope.spawn(|| {
                let _guard = tracker
                    .enter_for_targets("other", "", vec!["elsewhere".into()])
                    .unwrap();
            });
            assert_eq!(next(), ("other".into(), OperationPhase::Preparing));
            other.join().unwrap();
            drop(first);
            assert_eq!(next(), ("second".into(), OperationPhase::Preparing));
            assert_eq!(next(), ("third".into(), OperationPhase::Preparing));
            assert!(second.join().unwrap().is_err());
            third.join().unwrap();
        });
        assert!(!tracker.snapshot().busy);
    }

    #[test]
    fn cancelling_a_waiter_removes_it_immediately_without_releasing_the_running_writer() {
        let tracker = OperationStateTracker::new();
        let (events, received) = mpsc::channel();
        tracker.set_progress_observer(move |op| {
            if op.phase == OperationPhase::Queued && op.cancellable {
                events.send(op.operation_id).unwrap();
            }
        });
        let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
        std::thread::scope(|scope| {
            let first = tracker
                .enter_for_targets("first", "", vec!["root".into()])
                .unwrap();
            let first_id = tracker.snapshot().progress.unwrap().operation_id;
            let (done, cancelled) = mpsc::channel();
            let tracker = &tracker;
            scope.spawn(move || {
                let result = tracker.enter_for_targets("cancel", "", vec!["root".into()]);
                done.send(result.err().map(|err| err.code)).unwrap();
            });
            let id = next();
            let last = scope.spawn(move || {
                let _guard = tracker
                    .enter_for_targets("last", "", vec!["root".into()])
                    .unwrap();
            });
            let last_id = next();
            assert_eq!(tracker.cancel(&id), CancelOutcome::Accepted);
            assert_eq!(
                cancelled.recv_timeout(Duration::from_secs(5)).unwrap(),
                Some(crate::ErrorCode::OperationCancelled)
            );
            assert_eq!(tracker.cancel(&id), CancelOutcome::NotActive);
            let active = tracker.snapshot().operations;
            assert_eq!(active.len(), 2);
            assert_eq!(active[1].operation_id, last_id);
            assert_eq!(active[1].phase, OperationPhase::Queued);
            assert_eq!(tracker.cancel(&first_id), CancelOutcome::Accepted);
            assert!(first.checkpoint().is_err());
            drop(first);
            last.join().unwrap();
        });
        assert!(!tracker.snapshot().busy);
    }

    #[test]
    fn synchronous_install_handoff_keeps_the_turn_until_the_outer_guard_drops() {
        let tracker = OperationStateTracker::new();
        let (events, received) = mpsc::channel();
        tracker.set_progress_observer(move |op| {
            if op.operation_kind == "next" {
                events.send(op.phase).unwrap();
            }
        });
        let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
        std::thread::scope(|scope| {
            let outer = tracker
                .enter_for_targets("install", "", vec!["root".into()])
                .unwrap();
            outer.transition(OperationPhase::Finishing).unwrap();
            outer.begin_synchronous_handoff();
            let other = scope.spawn(|| {
                let _guard = tracker
                    .enter_for_targets("next", "", vec!["root".into()])
                    .unwrap();
            });
            assert_eq!(next(), OperationPhase::Queued);
            for kind in ["accept-local-baseline", "codex-localize"] {
                let inner = tracker
                    .enter_for_targets(kind, "", vec!["root".into()])
                    .unwrap();
                assert!(!inner.was_queued);
                assert_eq!(tracker.snapshot().phase, OperationPhase::Finishing);
            }
            assert_eq!(
                tracker.snapshot().operations[1].phase,
                OperationPhase::Queued
            );
            drop(outer);
            assert_eq!(next(), OperationPhase::Preparing);
            other.join().unwrap();
        });
    }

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
        let codex = tracker.enter("codex-store-upgrade", "tx-codex", OperationPhase::Preparing);

        let snap = tracker.snapshot();
        assert!(snap.busy);
        assert_eq!(snap.active_count, 2);
        assert_eq!(snap.operations.len(), 2);
        assert_eq!(
            snap.operations[0].operation_kind,
            "catalog-download:antigravity"
        );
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

#[test]
fn display_labels_preserve_internal_operation_identity() {
    for (input, expected) in [
        ("claude-claude-portal-install", "claude-portal-install"),
        (
            "antigravity-antigravity-portal-remove",
            "antigravity-portal-remove",
        ),
        ("claude-localize", "claude-localize"),
        ("claude-claude-other", "claude-claude-other"),
    ] {
        let progress = OperationProgress {
            operation_id: "opaque-identity".into(),
            operation_kind: input.into(),
            phase: OperationPhase::Committing,
            revision: 4,
            cancellable: false,
            completed_bytes: None,
            total_bytes: None,
            download_state: None,
        };
        let snapshot = ActiveOperationSnapshot {
            busy: true,
            phase: progress.phase,
            operation_kind: Some(input.into()),
            tx_id: Some("test".into()),
            active_count: 1,
            progress: Some(progress.clone()),
            operations: vec![progress.clone()],
        };
        let display = snapshot.clone().for_display();
        assert_eq!(display.operation_kind.as_deref(), Some(expected));
        assert_eq!(display.progress.as_ref().unwrap().operation_kind, expected);
        assert_eq!(display.operations[0].operation_kind, expected);
        assert_eq!(display.operations[0].operation_id, progress.operation_id);
        assert_eq!(snapshot.progress.as_ref().unwrap().operation_kind, input);
    }
}
