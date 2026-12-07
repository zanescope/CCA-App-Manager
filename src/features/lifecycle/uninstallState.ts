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
 * - Toggling ONLY `confirmL4DataLoss` on an already-loaded L4 plan keeps `plan` bound while still
 *   updating confirmation state safely.
 */
export function beginUninstallPreview(
  prev: UninstallPreviewState,
  installId: string,
  nextSelection?: UninstallSelection,
): { state: UninstallPreviewState; requestSeq: number; effectiveSelection: UninstallSelection } {
  const switchingTarget = prev.selectedInstallId !== installId;
  const effectiveSelection: UninstallSelection = switchingTarget
    ? { ...DEFAULT_UNINSTALL_SELECTION }
    : {
        ...(nextSelection ?? prev.selection),
        confirmL4DataLoss: (nextSelection ?? prev.selection).includeL4UserData
          ? (nextSelection ?? prev.selection).confirmL4DataLoss
          : false,
      };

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
  if (!prev.selection.includeL4UserData) {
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
  const syncedSelection: UninstallSelection = plan.effectiveSelection
    ? {
        includeL2ToolState: plan.effectiveSelection.includeL2ToolState,
        includeL3Caches: plan.effectiveSelection.includeL3Caches,
        includeL4UserData: plan.effectiveSelection.includeL4UserData,
        confirmL4DataLoss: plan.resumingInterruptedTx
          ? false
          : plan.effectiveSelection.includeL4UserData
            ? prev.selection.confirmL4DataLoss && !plan.l4ConfirmationRequired
            : false,
      }
    : prev.selection;
  return {
    ...prev,
    selection: syncedSelection,
    plan,
    previewError: null,
    loading: false,
  };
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
  if (state.plan.effectiveSelection) {
    const eff = state.plan.effectiveSelection;
    if (
      state.selection.includeL2ToolState !== eff.includeL2ToolState ||
      state.selection.includeL3Caches !== eff.includeL3Caches ||
      state.selection.includeL4UserData !== eff.includeL4UserData
    ) {
      return false;
    }
  }
  if (state.selection.includeL4UserData && !state.selection.confirmL4DataLoss) {
    return false;
  }
  return true;
}
