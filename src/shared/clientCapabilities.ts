import type { AllAppsScanReport, TargetApp } from "./ipc";

/** Never borrow action flags from another copy or a previous build. */
export function clientCapabilities(scan: AllAppsScanReport | null, app: TargetApp) {
  const copy = scan?.[app];
  if (!copy) return;
  return scan?.capabilities?.find(entry => entry.app === app &&
    entry.installKind === copy.installKind &&
    entry.installRoot === copy.installRoot &&
    entry.version === copy.appVersion);
}
