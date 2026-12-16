import type {
  AllAppsScanReport,
  DeepCleanMode,
  DeepCleanPlan,
  DeepCleanSelection,
  ManagedInstallRecord,
  TargetApp,
} from "../../shared/ipc";

export interface DetectedAppBody {
  groupId: string;
  label: string;
  version: string | null;
  path: string | null;
  isActive: boolean;
  isCli: boolean;
}

export function cleanDisplayPath(raw: string): string {
  if (raw.startsWith("\\\\?\\UNC\\")) {
    return `\\\\${raw.slice(8)}`;
  }
  if (raw.startsWith("\\\\?\\")) {
    return raw.slice(4);
  }
  return raw;
}

export function portableBodyGroupId(rawPath: string): string {
  const norm = cleanDisplayPath(rawPath).replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  return `portable:${norm}`;
}

export function normalizeTargetList(list: string[] | undefined): string[] | undefined {
  if (list === undefined) return undefined;
  return Array.from(
    new Set(list.map((s) => s.trim().toLowerCase()).filter(Boolean)),
  ).sort();
}

function sameTargetList(a: string[] | undefined, b: string[] | undefined): boolean {
  const na = normalizeTargetList(a);
  const nb = normalizeTargetList(b);
  if (na === undefined && nb === undefined) return true;
  if (na === undefined || nb === undefined || na.length !== nb.length) return false;
  return na.every((val, idx) => val === nb[idx]);
}

function folderTailName(rawPath: string): string {
  const clean = cleanDisplayPath(rawPath).replace(/\\/g, "/").replace(/\/+$/, "");
  const parts = clean.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? clean;
}

export function discoverClientBodies(
  app: TargetApp,
  scan: AllAppsScanReport | null | undefined,
  managedInstalls: ManagedInstallRecord[] = [],
): DetectedAppBody[] {
  const bodies: DetectedAppBody[] = [];
  const seen = new Set<string>();
  const add = (body: DetectedAppBody) => {
    const key = body.groupId.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    bodies.push({ ...body, groupId: key });
  };

  const appManaged = managedInstalls.filter((rec) =>
    rec.appId.toLowerCase().includes(app.toLowerCase()),
  );

  if (app === "claude") {
    const officialOpt = scan?.claudeInstallOptions?.find((o) => o.track === "official");
    if (officialOpt || scan?.claude.installKind === "official-installer") {
      add({
        groupId: "official",
        label: "官网安装版",
        version:
          officialOpt?.appVersion ??
          (scan?.claude.installKind === "official-installer" ? (scan.claude.appVersion ?? null) : null),
        path: officialOpt?.installRoot ?? scan?.claude.installRoot ?? null,
        isActive: scan?.claude.installKind === "official-installer",
        isCli: false,
      });
    }
    if (scan?.claudeMsixInstallRoot || scan?.claude.installKind === "msix-store") {
      add({
        groupId: "store-msix",
        label: "微软商店版",
        version:
          scan?.claudeMsixPackageVersion ??
          (scan?.claude.installKind === "msix-store" ? (scan.claude.appVersion ?? null) : null),
        path: scan?.claudeMsixInstallRoot ?? scan?.claude.installRoot ?? null,
        isActive: scan?.claude.installKind === "msix-store",
        isCli: false,
      });
    }
    const portableCandidates: Array<{ path: string; version: string | null }> = [];
    for (const rec of appManaged) {
      portableCandidates.push({ path: rec.installRoot, version: rec.version || null });
    }
    if (scan?.claude.installKind === "portable" && scan.claude.installRoot) {
      const activeGroup = portableBodyGroupId(scan.claude.installRoot);
      if (!portableCandidates.some((c) => portableBodyGroupId(c.path) === activeGroup)) {
        portableCandidates.push({
          path: scan.claude.installRoot,
          version: scan.claude.appVersion ?? null,
        });
      }
    }
    const activePortableGroup =
      scan?.claude.installKind === "portable" && scan.claude.installRoot
        ? portableBodyGroupId(scan.claude.installRoot)
        : null;
    for (const cand of portableCandidates) {
      const gid = portableBodyGroupId(cand.path);
      add({
        groupId: gid,
        label:
          portableCandidates.length > 1
            ? `便携副本（${folderTailName(cand.path)}）`
            : "便携副本",
        version: cand.version,
        path: cand.path,
        isActive: gid === activePortableGroup,
        isCli: false,
      });
    }
    if (scan?.claude.cliDetected) {
      add({
        groupId: "cli",
        label: "Claude Code CLI",
        version: null,
        path: "~/.local/bin/claude",
        isActive: false,
        isCli: true,
      });
    }
    return bodies;
  }

  if (app === "codex") {
    if (scan?.codexMsixInstallRoot || scan?.codex.installKind === "msix-store") {
      add({
        groupId: "store-msix",
        label: "微软商店版",
        version:
          scan?.codexMsixPackageVersion ??
          (scan?.codex.installKind === "msix-store" ? (scan.codex.appVersion ?? null) : null),
        path: scan?.codexMsixInstallRoot ?? scan?.codex.installRoot ?? null,
        isActive: scan?.codex.installKind === "msix-store",
        isCli: false,
      });
    }
    const portableCandidates: Array<{ path: string; version: string | null }> = [];
    for (const rec of appManaged) {
      portableCandidates.push({ path: rec.installRoot, version: rec.version || null });
    }
    if (scan?.codex.installKind === "portable" && scan.codex.installRoot) {
      const activeGroup = portableBodyGroupId(scan.codex.installRoot);
      if (!portableCandidates.some((c) => portableBodyGroupId(c.path) === activeGroup)) {
        portableCandidates.push({
          path: scan.codex.installRoot,
          version: scan.codex.appVersion ?? null,
        });
      }
    }
    const activePortableGroup =
      scan?.codex.installKind === "portable" && scan.codex.installRoot
        ? portableBodyGroupId(scan.codex.installRoot)
        : null;
    for (const cand of portableCandidates) {
      const gid = portableBodyGroupId(cand.path);
      add({
        groupId: gid,
        label:
          portableCandidates.length > 1
            ? `便携副本（${folderTailName(cand.path)}）`
            : "便携副本",
        version: cand.version,
        path: cand.path,
        isActive: gid === activePortableGroup,
        isCli: false,
      });
    }
    if (
      scan?.codex.detected &&
      scan.codex.installKind !== "portable" &&
      scan.codex.installKind !== "msix-store"
    ) {
      add({
        groupId: "official",
        label: "桌面端本体",
        version: scan.codex.appVersion ?? null,
        path: scan.codex.installRoot ?? null,
        isActive: true,
        isCli: false,
      });
    }
    return bodies;
  }

  // Antigravity
  if (scan?.antigravity.detected && scan.antigravity.installKind !== "portable") {
    add({
      groupId: "official",
      label: "桌面端本体",
      version: scan.antigravity.appVersion ?? null,
      path: scan.antigravity.installRoot ?? null,
      isActive: true,
      isCli: false,
    });
  }
  for (const rec of appManaged) {
    const gid = portableBodyGroupId(rec.installRoot);
    add({
      groupId: gid,
      label:
        appManaged.length > 1
          ? `便携副本（${folderTailName(rec.installRoot)}）`
          : "便携副本",
      version: rec.version || null,
      path: rec.installRoot,
      isActive: false,
      isCli: false,
    });
  }
  return bodies;
}

export function defaultSelectedL1Targets(
  bodies: DetectedAppBody[],
  scope: "active-only" | "all-desktop",
): string[] | undefined {
  if (bodies.length === 0) return undefined;
  const desktop = bodies.filter((b) => !b.isCli);
  if (scope === "all-desktop") {
    const chosen = desktop.length > 0 ? desktop : bodies;
    return normalizeTargetList(chosen.map((b) => b.groupId));
  }
  const active = bodies.find((b) => b.isActive && !b.isCli) ?? desktop[0] ?? bodies[0];
  return active ? [active.groupId] : undefined;
}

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
  if (merged.mode === "clean-traces-only" || !merged.includeL1AppBody) {
    merged.includeL1AppBody = false;
    merged.selectedL1Targets = undefined;
  } else if (merged.selectedL1Targets !== undefined) {
    merged.selectedL1Targets = normalizeTargetList(merged.selectedL1Targets);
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
    merged.includeL4UserData === prev.selection.includeL4UserData &&
    sameTargetList(merged.selectedL1Targets, prev.selection.selectedL1Targets);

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
  const includeL1 = raw.mode === "clean-traces-only" ? false : raw.includeL1AppBody;
  const effectiveSelection: DeepCleanSelection = {
    ...raw,
    includeL1AppBody: includeL1,
    confirmL4DataLoss: raw.includeL4UserData ? raw.confirmL4DataLoss : false,
    selectedL1Targets: includeL1 ? normalizeTargetList(raw.selectedL1Targets) : undefined,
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
    state.selection.includeL4UserData !== eff.includeL4UserData ||
    !sameTargetList(state.selection.selectedL1Targets, eff.selectedL1Targets)
  ) {
    return false;
  }
  if (state.selection.includeL4UserData && !state.selection.confirmL4DataLoss) {
    return false;
  }
  return true;
}
