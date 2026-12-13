import type {
  DeepCleanMode,
  DeepCleanPlan,
  DeepCleanSelection,
  TargetApp,
} from "../../shared/ipc";

export function defaultDeepCleanSelection(mode: DeepCleanMode): DeepCleanSelection {
  if (mode === "uninstall-and-clean") {
    return {
      mode: "uninstall-and-clean",
      includeL1AppBody: true,
      includeL2ToolState: true,
      includeL3CachesAndVm: true,
      includeL3SessionAndTraces: true,
      includeL3RegistryAndShortcuts: true,
      includeL3Credentials: false,
      includeL4UserData: false,
      confirmL4DataLoss: false,
    };
  }
  return {
    mode: "clean-traces-only",
    includeL1AppBody: false,
    includeL2ToolState: false,
    includeL3CachesAndVm: true,
    includeL3SessionAndTraces: false,
    includeL3RegistryAndShortcuts: false,
    includeL3Credentials: false,
    includeL4UserData: false,
    confirmL4DataLoss: false,
  };
}

export interface DeepCleanPreviewState {
  selectedApp: TargetApp;
  selection: DeepCleanSelection;
  plan: DeepCleanPlan | null;
  previewError: string | null;
  activeRequestSeq: number;
  loading: boolean;
}

export function createInitialDeepCleanState(
  initialApp: TargetApp = "claude",
  initialMode: DeepCleanMode = "clean-traces-only",
): DeepCleanPreviewState {
  return {
    selectedApp: initialApp,
    selection: defaultDeepCleanSelection(initialMode),
    plan: null,
    previewError: null,
    activeRequestSeq: 0,
    loading: false,
  };
}

export function switchDeepCleanApp(
  prev: DeepCleanPreviewState,
  nextApp: TargetApp,
): DeepCleanPreviewState {
  if (prev.selectedApp === nextApp) return prev;
  return {
    selectedApp: nextApp,
    selection: defaultDeepCleanSelection(prev.selection.mode),
    plan: null,
    previewError: null,
    activeRequestSeq: prev.activeRequestSeq + 1,
    loading: false,
  };
}

export function switchDeepCleanMode(
  prev: DeepCleanPreviewState,
  nextMode: DeepCleanMode,
): DeepCleanPreviewState {
  if (prev.selection.mode === nextMode) return prev;
  return {
    ...prev,
    selection: defaultDeepCleanSelection(nextMode),
    plan: null,
    previewError: null,
    activeRequestSeq: prev.activeRequestSeq + 1,
    loading: false,
  };
}

export function updateDeepCleanSelection(
  prev: DeepCleanPreviewState,
  patch: Partial<DeepCleanSelection>,
): DeepCleanPreviewState {
  const merged: DeepCleanSelection = {
    ...prev.selection,
    ...patch,
  };
  if (merged.mode === "clean-traces-only") {
    merged.includeL1AppBody = false;
  }
  if (!merged.includeL4UserData) {
    merged.confirmL4DataLoss = false;
  }
  // Changing ONLY confirmL4DataLoss keeps an already-loaded matching L4 plan valid.
  const onlyConfirmChanged =
    prev.plan !== null &&
    merged.mode === prev.selection.mode &&
    merged.includeL1AppBody === prev.selection.includeL1AppBody &&
    merged.includeL2ToolState === prev.selection.includeL2ToolState &&
    merged.includeL3CachesAndVm === prev.selection.includeL3CachesAndVm &&
    merged.includeL3SessionAndTraces === prev.selection.includeL3SessionAndTraces &&
    merged.includeL3RegistryAndShortcuts === prev.selection.includeL3RegistryAndShortcuts &&
    merged.includeL3Credentials === prev.selection.includeL3Credentials &&
    merged.includeL4UserData === prev.selection.includeL4UserData;

  return {
    ...prev,
    selection: merged,
    plan: onlyConfirmChanged ? prev.plan : null,
    previewError: onlyConfirmChanged ? prev.previewError : null,
    activeRequestSeq: onlyConfirmChanged ? prev.activeRequestSeq : prev.activeRequestSeq + 1,
    loading: false,
  };
}

export function beginDeepCleanPreview(
  prev: DeepCleanPreviewState,
  app?: TargetApp,
  nextSelection?: DeepCleanSelection,
): {
  state: DeepCleanPreviewState;
  requestSeq: number;
  targetApp: TargetApp;
  effectiveSelection: DeepCleanSelection;
} {
  const targetApp = app ?? prev.selectedApp;
  const switchingApp = targetApp !== prev.selectedApp;
  const raw = nextSelection ?? (switchingApp ? defaultDeepCleanSelection(prev.selection.mode) : prev.selection);
  const effectiveSelection: DeepCleanSelection = {
    ...raw,
    includeL1AppBody: raw.mode === "clean-traces-only" ? false : raw.includeL1AppBody,
    confirmL4DataLoss: raw.includeL4UserData ? raw.confirmL4DataLoss : false,
  };
  const requestSeq = prev.activeRequestSeq + 1;
  return {
    state: {
      selectedApp: targetApp,
      selection: effectiveSelection,
      plan: null,
      previewError: null,
      activeRequestSeq: requestSeq,
      loading: true,
    },
    requestSeq,
    targetApp,
    effectiveSelection,
  };
}

export function applyDeepCleanPreviewResult(
  prev: DeepCleanPreviewState,
  requestSeq: number,
  plan: DeepCleanPlan,
): DeepCleanPreviewState {
  if (requestSeq !== prev.activeRequestSeq || plan.app !== prev.selectedApp) {
    return prev;
  }
  return {
    ...prev,
    selection: {
      ...plan.effectiveSelection,
      // Always require fresh explicit confirmation after every new L4 preview!
      confirmL4DataLoss: false,
    },
    plan,
    previewError: null,
    loading: false,
  };
}

export function applyDeepCleanPreviewError(
  prev: DeepCleanPreviewState,
  requestSeq: number,
  errorMessage?: string,
): DeepCleanPreviewState {
  if (requestSeq !== prev.activeRequestSeq) {
    return prev;
  }
  return {
    ...prev,
    plan: null,
    previewError: errorMessage ?? "扫描与预览清理清单失败",
    loading: false,
  };
}

export function clearDeepCleanPreview(prev: DeepCleanPreviewState): DeepCleanPreviewState {
  return {
    ...prev,
    plan: null,
    previewError: null,
    activeRequestSeq: prev.activeRequestSeq + 1,
    loading: false,
  };
}

export function canExecuteDeepClean(
  state: DeepCleanPreviewState,
  busyAction: boolean,
): boolean {
  if (busyAction || state.loading || !state.plan) {
    return false;
  }
  const plan = state.plan;
  if (plan.app !== state.selectedApp) {
    return false;
  }
  if (plan.runningProcesses.length > 0) {
    return false;
  }
  if (plan.removeItemCount === 0) {
    return false;
  }
  const eff = plan.effectiveSelection;
  if (
    state.selection.mode !== eff.mode ||
    state.selection.includeL1AppBody !== eff.includeL1AppBody ||
    state.selection.includeL2ToolState !== eff.includeL2ToolState ||
    state.selection.includeL3CachesAndVm !== eff.includeL3CachesAndVm ||
    state.selection.includeL3SessionAndTraces !== eff.includeL3SessionAndTraces ||
    state.selection.includeL3RegistryAndShortcuts !== eff.includeL3RegistryAndShortcuts ||
    state.selection.includeL3Credentials !== eff.includeL3Credentials ||
    state.selection.includeL4UserData !== eff.includeL4UserData
  ) {
    return false;
  }
  if (state.selection.includeL4UserData && !state.selection.confirmL4DataLoss) {
    return false;
  }
  return true;
}
