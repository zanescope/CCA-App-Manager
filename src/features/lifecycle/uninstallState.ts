import type { UninstallPlan, UninstallSelection } from "../../shared/ipc";

export const DEFAULT_UNINSTALL_SELECTION: UninstallSelection = {
  includeL2ToolState: true,
  includeL3Caches: false,
  includeL4UserData: false,
  confirmL4DataLoss: false,
};

export interface UninstallPreviewState {
  selectedInstallId: string | null;
  selection: UninstallSelection;
  plan: UninstallPlan | null;
  previewError: string | null;
  activeRequestSeq: number;
  loading: boolean;
}

export function createInitialUninstallState(): UninstallPreviewState {
  return {
    selectedInstallId: null,
    selection: { ...DEFAULT_UNINSTALL_SELECTION },
    plan: null,
    previewError: null,
    activeRequestSeq: 0,
    loading: false,
  };
}

/**
 * Dismiss the active uninstall preview while incrementing `activeRequestSeq` so any
 * still in-flight preview response is cleanly discarded.
 */
export function clearUninstallPreview(prev: UninstallPreviewState): UninstallPreviewState {
  return {
    selectedInstallId: null,
    selection: { ...DEFAULT_UNINSTALL_SELECTION },
    plan: null,
    previewError: null,
    activeRequestSeq: prev.activeRequestSeq + 1,
    loading: false,
  };
}

/**
 * Start a preview request for `installId`.
 * - Switching to a different `installId` immediately clears any previous target's plan AND resets
 *   all tier toggles (including L4 selection and L4 second confirmation) to safe defaults.
 * - Changing L2/L3/L4 selection on the SAME target immediately invalidates `plan` (`plan = null`)
 *   so the confirm button stays disabled until the fresh preview matching the new selection returns.
 * - Second confirmation belongs only to a loaded plan. Never send old consent in a new preview.
 */
export function beginUninstallPreview(
  prev: UninstallPreviewState,
  installId: string,
  nextSelection?: UninstallSelection,
): { state: UninstallPreviewState; requestSeq: number; effectiveSelection: UninstallSelection } {
  const switchingTarget = prev.selectedInstallId !== installId;
  const effectiveSelection: UninstallSelection = switchingTarget
    ? { ...DEFAULT_UNINSTALL_SELECTION }
    : { ...(nextSelection ?? prev.selection), confirmL4DataLoss: false };

  const requestSeq = prev.activeRequestSeq + 1;
  return {
    state: {
      selectedInstallId: installId,
      selection: effectiveSelection,
      plan: null,
      previewError: null,
      activeRequestSeq: requestSeq,
      loading: true,
    },
    requestSeq,
    effectiveSelection,
  };
}

/**
 * Toggle L4 second confirmation checkbox without discarding the already-loaded matching L4 plan.
 */
export function setL4Confirmation(
  prev: UninstallPreviewState,
  confirmed: boolean,
): UninstallPreviewState {
  if (!prev.plan || prev.loading || !prev.selection.includeL4UserData) {
    return prev;
  }
  return {
    ...prev,
    selection: {
      ...prev.selection,
      confirmL4DataLoss: confirmed,
    },
  };
}

/**
 * Commit an async preview response ONLY if `requestSeq` matches the latest request AND
 * `plan.installId` matches `selectedInstallId` (discards out-of-order stale responses!).
 *
 * When the backend returns an interrupted transaction's persisted plan (`resumingInterruptedTx`),
 * synchronizes `selection` directly to `plan.effectiveSelection` with `confirmL4DataLoss = false`
 * so a restarted Tab 2 immediately displays the exact persisted plan & locked scope and asks the
 * user to explicitly re-confirm L4 (if applicable) before resuming.
 */
export function applyUninstallPreviewResult(
  prev: UninstallPreviewState,
  requestSeq: number,
  plan: UninstallPlan,
): UninstallPreviewState {
  if (requestSeq !== prev.activeRequestSeq || plan.installId !== prev.selectedInstallId) {
    return prev;
  }
  const scope = plan.effectiveSelection;
  const unexpectedL4 = !scope?.includeL4UserData && (
    plan.l4ConfirmationRequired || plan.items.some((item) => item.willRemove && item.tier === "l4-user-data-and-chats")
  );
  if (!scope || unexpectedL4 || (!plan.resumingInterruptedTx && !sameUninstallScope(prev.selection, scope))) {
    return applyUninstallPreviewError(prev, requestSeq, "卸载清单与所选范围不符，请重新预览。");
  }
  return {
    ...prev,
    selection: { ...scope, confirmL4DataLoss: false },
    plan,
    previewError: null,
    loading: false,
  };
}

function sameUninstallScope(a: UninstallSelection, b: UninstallSelection): boolean {
  return a.includeL2ToolState === b.includeL2ToolState &&
    a.includeL3Caches === b.includeL3Caches &&
    a.includeL4UserData === b.includeL4UserData;
}

export function applyUninstallPreviewError(
  prev: UninstallPreviewState,
  requestSeq: number,
  errorMessage?: string,
): UninstallPreviewState {
  if (requestSeq !== prev.activeRequestSeq) {
    return prev;
  }
  return {
    ...prev,
    plan: null,
    previewError: errorMessage ?? "生成卸载预览失败",
    loading: false,
  };
}

export function canExecuteUninstall(state: UninstallPreviewState, busyAction: boolean): boolean {
  if (busyAction || state.loading || !state.plan || !state.selectedInstallId) {
    return false;
  }
  if (state.plan.installId !== state.selectedInstallId) {
    return false;
  }
  if (!state.plan.effectiveSelection || !sameUninstallScope(state.selection, state.plan.effectiveSelection)) {
    return false;
  }
  if (state.selection.includeL4UserData && !state.selection.confirmL4DataLoss) {
    return false;
  }
  return true;
}
