import { cleanDisplayPath } from "../../shared/format";
import { clientKeyForAppId } from "./clientUpdates";
import type {
  AllAppsScanReport,
  DeepCleanExecutionReport,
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

// Keep body IDs identical to Rust's to_ascii_lowercase, including non-ASCII profile names.
export function normalizeBodyGroupId(id: string): string {
  if (/^native:\/(?!\/)/.test(id)) return id;
  return id.trim().replace(/[A-Z]/g, (ch) => ch.toLowerCase());
}

function nativeBodyGroupId(rawPath: string): string {
  const norm = cleanDisplayPath(rawPath).replace(/\\/g, "/").replace(/\/+$/, "");
  return normalizeBodyGroupId(`native:${norm}`);
}

export function portableBodyGroupId(rawPath: string): string {
  const norm = cleanDisplayPath(rawPath).replace(/\\/g, "/").replace(/\/+$/, "");
  return normalizeBodyGroupId(`portable:${norm}`);
}

export function normalizeTargetList(list: string[] | undefined): string[] | undefined {
  if (list === undefined) return undefined;
  return Array.from(
    new Set(list.map(normalizeBodyGroupId).filter(Boolean)),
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

function portableBodies(
  app: TargetApp,
  info: AllAppsScanReport[TargetApp] | undefined,
  managedInstalls: ManagedInstallRecord[],
  privacyMode: boolean,
): DetectedAppBody[] {
  const copies = new Map<string, { path: string; version: string | null }>();
  for (const rec of managedInstalls) {
    if (clientKeyForAppId(rec.appId) !== app || rec.installMethod !== "portable-zip" || !rec.installRoot) continue;
    const groupId = portableBodyGroupId(rec.installRoot);
    if (!copies.has(groupId)) copies.set(groupId, { path: rec.installRoot, version: rec.version || null });
  }

  const activePath = info?.installKind === "portable" ? info.installRoot : null;
  const activeGroup = activePath && portableBodyGroupId(activePath);
  if (activeGroup && activePath) {
    copies.set(activeGroup, {
      path: activePath,
      version: info?.appVersion ?? copies.get(activeGroup)?.version ?? null,
    });
  }

  return Array.from(copies, ([groupId, { path, version }], index) => ({
    groupId,
    label: copies.size === 1
      ? "便携副本"
      : privacyMode ? `便携副本 ${index + 1}` : `便携副本（${folderTailName(path)}）`,
    version,
    path,
    isActive: groupId === activeGroup,
    isCli: false,
  }));
}

export function discoverClientBodies(
  app: TargetApp,
  scan: AllAppsScanReport | null | undefined,
  managedInstalls: ManagedInstallRecord[] = [],
  privacyMode = false,
  plan?: DeepCleanPlan | null,
): DetectedAppBody[] {
  const bodies: DetectedAppBody[] = [];
  const info = scan?.[app];
  if (scan?.os === "macos" || scan?.os === "darwin" || info?.installKind === "macos-app") {
    // The primary scan has at most one installation. Only preview can issue
    // identities for each physical bundle, including inactive copies.
    if (plan?.app !== app) return [];
    for (const item of plan.items) {
      if (item.category !== "l1-app-body" || !item.bodyGroup?.startsWith("macos:")) continue;
      const isActive = item.target === info?.installRoot;
      bodies.push({
        groupId: item.bodyGroup,
        label: item.label,
        path: item.target,
        version: isActive ? info.appVersion : null,
        isActive,
        isCli: false,
      });
    }
    return bodies;
  }
  if (app === "claude") {
    const official = scan?.claudeInstallOptions?.find((o) => o.track === "official");
    const active = info?.installKind === "official-installer";
    if (official || active) {
      bodies.push({
        groupId: "official",
        label: "官网安装版",
        version: official?.appVersion ?? (active ? info.appVersion : null),
        path: official?.installRoot ?? (active ? info.installRoot : null),
        isActive: active,
        isCli: false,
      });
    }
  }

  if (app !== "antigravity") {
    const storeRoot = scan?.[`${app}MsixInstallRoot`];
    const active = info?.installKind === "msix-store";
    if (storeRoot || active) {
      bodies.push({
        groupId: "store-msix",
        label: "微软商店版",
        version: scan?.[`${app}MsixPackageVersion`] ?? (active ? info.appVersion : null),
        path: storeRoot ?? (active ? info.installRoot : null),
        isActive: active,
        isCli: false,
      });
    }
  }

  if (app === "antigravity") {
    const activeRoot = info?.detected && info.installKind !== "portable" ? info.installRoot : null;
    const activeId = activeRoot && nativeBodyGroupId(activeRoot);
    const known = new Set<string>();
    for (const option of scan?.antigravityInstallOptions ?? []) {
      if (!option.installRoot || option.installKind === "portable") continue;
      const groupId = nativeBodyGroupId(option.installRoot);
      if (known.has(groupId)) continue;
      known.add(groupId);
      bodies.push({
        groupId,
        label: option.label,
        path: option.installRoot,
        version: option.appVersion ?? null,
        isActive: activeId === groupId,
        isCli: false,
      });
    }
    if (activeId && activeRoot && !known.has(activeId)) {
      bodies.push({
        groupId: activeId,
        label: "桌面端本体",
        path: activeRoot,
        version: info?.appVersion ?? null,
        isActive: true,
        isCli: false,
      });
    }
  } else if (app === "codex" && info?.detected && info.installKind !== "portable" && info.installKind !== "msix-store") {
    bodies.push({
      groupId: "official",
      label: "桌面端本体",
      version: info.appVersion ?? null,
      path: info.installRoot ?? null,
      isActive: true,
      isCli: false,
    });
  }
  bodies.push(...portableBodies(app, info, managedInstalls, privacyMode));
  if (app === "claude" && scan?.claude.cliDetected) {
    // The scan reports presence only. The preview lists the actual CLI targets.
    bodies.push({ groupId: "cli", label: "Claude Code CLI", version: null, path: null, isActive: false, isCli: true });
  }
  return bodies;
}

export function defaultSelectedL1Targets(
  bodies: DetectedAppBody[],
  scope: "active-only" | "all-desktop",
): string[] {
  // The IPC treats an absent allowlist as "all", including CLI and undiscovered bodies.
  const desktop = bodies.filter((b) => !b.isCli);
  if (scope === "all-desktop") {
    return normalizeTargetList(desktop.map((b) => b.groupId)) ?? [];
  }
  const active = desktop.find((b) => b.isActive);
  return active ? [active.groupId] : [];
}

export function defaultDeepCleanSelection(mode: DeepCleanMode): DeepCleanSelection {
  if (mode === "uninstall-and-clean") {
    return {
      mode: "uninstall-and-clean",
      includeL1AppBody: true,
      selectedL1Targets: [],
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

const DEEP_CLEAN_PRESETS = {
  slim: defaultDeepCleanSelection("clean-traces-only"),
  relogin: {
    ...defaultDeepCleanSelection("clean-traces-only"),
    includeL3SessionAndTraces: true,
    includeL3Credentials: true,
  },
  "full-traces": {
    ...defaultDeepCleanSelection("clean-traces-only"),
    includeL2ToolState: true,
    includeL3SessionAndTraces: true,
    includeL3RegistryAndShortcuts: true,
    includeL3Credentials: true,
  },
  uninstall: defaultDeepCleanSelection("uninstall-and-clean"),
} satisfies Record<string, DeepCleanSelection>;

export type DeepCleanPreset = keyof typeof DEEP_CLEAN_PRESETS;

export function selectionForPreset(preset: DeepCleanPreset, bodies: DetectedAppBody[], mac = false): DeepCleanSelection {
  if (mac) {
    // Require explicit selection from a fresh preview. Keep backups and all
    // shared data when moving an application to the Trash.
    return {
      ...DEEP_CLEAN_PRESETS[preset],
      includeL3Credentials: false,
      includeL3RegistryAndShortcuts: false,
      includeL2ToolState: false,
      includeL3SessionAndTraces: preset === "full-traces" || preset === "relogin",
      includeL3CachesAndVm: preset === "slim" || preset === "full-traces",
      selectedL1Targets: preset === "uninstall" ? [] : undefined,
    };
  }
  return {
    ...DEEP_CLEAN_PRESETS[preset],
    selectedL1Targets: preset === "uninstall" ? defaultSelectedL1Targets(bodies, "all-desktop") : undefined,
  };
}

export function activeDeepCleanPreset(selection: DeepCleanSelection, mac = false): DeepCleanPreset | undefined {
  // The selected copies can be customized independently of the cleanup tiers.
  return (Object.keys(DEEP_CLEAN_PRESETS) as DeepCleanPreset[]).find(
    (key) => sameDeepCleanTiers(selection, mac ? selectionForPreset(key, [], true) : DEEP_CLEAN_PRESETS[key]),
  );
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
    selection: defaultDeepCleanSelection("clean-traces-only"),
    plan: null,
    previewError: null,
    activeRequestSeq: prev.activeRequestSeq + 1,
    loading: false,
  };
}

function sameDeepCleanTiers(a: DeepCleanSelection, b: DeepCleanSelection): boolean {
  return a.mode === b.mode &&
    a.includeL1AppBody === b.includeL1AppBody &&
    a.includeL2ToolState === b.includeL2ToolState &&
    a.includeL3CachesAndVm === b.includeL3CachesAndVm &&
    a.includeL3SessionAndTraces === b.includeL3SessionAndTraces &&
    a.includeL3RegistryAndShortcuts === b.includeL3RegistryAndShortcuts &&
    a.includeL3Credentials === b.includeL3Credentials &&
    a.includeL4UserData === b.includeL4UserData;
}

function sameDeepCleanScope(a: DeepCleanSelection, b: DeepCleanSelection): boolean {
  return sameDeepCleanTiers(a, b) && sameTargetList(a.selectedL1Targets, b.selectedL1Targets);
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
  } else {
    merged.selectedL1Targets = normalizeTargetList(merged.selectedL1Targets) ?? [];
  }
  const onlyConfirmChanged = prev.plan !== null && sameDeepCleanScope(merged, prev.selection);
  if (!onlyConfirmChanged || !merged.includeL4UserData) {
    merged.confirmL4DataLoss = false;
  }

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
  const raw = nextSelection ?? (switchingApp ? defaultDeepCleanSelection("clean-traces-only") : prev.selection);
  const includeL1 = raw.mode === "clean-traces-only" ? false : raw.includeL1AppBody;
  const effectiveSelection: DeepCleanSelection = {
    ...raw,
    includeL1AppBody: includeL1,
    confirmL4DataLoss: false,
    selectedL1Targets: includeL1 ? normalizeTargetList(raw.selectedL1Targets) ?? [] : undefined,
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
  const selection = prev.selection;
  const unexpectedL4 = !selection.includeL4UserData && (
    plan.l4ConfirmationRequired || plan.items.some((item) => item.willRemove && item.category === "l4-user-data")
  );
  const unexpectedL1 = plan.items.some((item) =>
    item.willRemove && item.category === "l1-app-body" &&
    (!item.bodyGroup || !selection.selectedL1Targets?.includes(normalizeBodyGroupId(item.bodyGroup))),
  );
  if (plan.mode !== selection.mode || !sameDeepCleanScope(selection, plan.effectiveSelection) ||
      unexpectedL1 || unexpectedL4) {
    return applyDeepCleanPreviewError(prev, requestSeq, "清理清单与所选范围不符，请重新扫描。");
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
    selection: { ...prev.selection, includeL4UserData: false, confirmL4DataLoss: false },
    plan: null,
    previewError: null,
    activeRequestSeq: prev.activeRequestSeq + 1,
    loading: false,
  };
}

export function canExecuteDeepClean(
  state: DeepCleanPreviewState,
  busyAction: boolean,
  reviewUnresolved = false,
): boolean {
  if (busyAction || state.loading || !state.plan) {
    return false;
  }
  const plan = state.plan;
  if (plan.app !== state.selectedApp) {
    return false;
  }
  if ((plan.runningProcesses.length > 0 && (!reviewUnresolved || plan.runningInstallRoot)) || plan.blockingReasons?.length) {
    return false;
  }
  if (plan.removeItemCount === 0) {
    return false;
  }
  if (!sameDeepCleanScope(state.selection, plan.effectiveSelection)) {
    return false;
  }
  if (plan.mode === "uninstall-and-clean" && !plan.items.some((item) =>
    item.category === "l1-app-body" && item.willRemove)) {
    return false;
  }
  if (state.selection.includeL4UserData && !state.selection.confirmL4DataLoss) {
    return false;
  }
  return true;
}

export function deepCleanReportTitle(report: DeepCleanExecutionReport): string {
  const action = report.mode === "uninstall-and-clean" ? "卸载与清理" : "清理";
  if (report.failedItems.length) return `${action}有 ${report.failedItems.length} 项未完成`;
  if (report.launchedUninstallers.length) {
    return `已调用 ${report.launchedUninstallers.length} 个卸载程序，请核对卸载结果`;
  }
  return `${action}已完成`;
}
