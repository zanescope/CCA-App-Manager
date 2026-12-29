import type { AllAppsScanReport } from "../../shared/ipc";
import { activeInstallation, targetSlot } from "./activeInstallation";
import { CLIENT_ORDER, type ClientKey } from "../localization/clientMetadata";
import { detectCurrentPlatform, SHA256_RE, SUPPORTED_CATALOG_PLATFORMS } from "./catalogSources";
import { clientKeyForAppId, type CatalogInstallMode, type CatalogSelection } from "./clientUpdates";

export type SelectedTarget = CatalogSelection & { installMode: CatalogInstallMode };
// An unreadable saved choice blocks one-click actions until the user replaces
// or clears it. Absence alone means "follow latest".
export type SavedTargets = Partial<Record<ClientKey, SelectedTarget | null>>;

// The uninstalled client and each selected delivery track / instance own
// separate choices. The same scope also applies when storage is disabled.
export function catalogTargetKey(scan: AllAppsScanReport | null, client: ClientKey) {
  const slot = targetSlot(scan, client);
  return "cca.ui.catalogTarget.v1." + detectCurrentPlatform(scan) + "." + client + (slot ? "." + slot : "");
}

function decodeTarget(client: ClientKey, raw: string): SelectedTarget | null {
  try {
    const { id, platform, version, sha256, installMode } = JSON.parse(raw);
    if (typeof id !== "string" || clientKeyForAppId(id) !== client ||
        !SUPPORTED_CATALOG_PLATFORMS.includes(platform) ||
        typeof version !== "string" || !/^[a-zA-Z0-9][a-zA-Z0-9._+-]{0,127}$/.test(version) ||
        typeof sha256 !== "string" || !SHA256_RE.test(sha256) ||
        (installMode !== "system" && installMode !== "portable")) return null;
    return { id, platform, version, sha256, installMode };
  } catch {
    return null;
  }
}

export function loadCatalogTargets(scan: AllAppsScanReport | null): SavedTargets {
  const targets: SavedTargets = {};
  if (!scan) return targets;
  for (const client of CLIENT_ORDER) {
    try {
      const active = activeInstallation(scan, client);
      if (client === "claude" && active && active.channel !== "system") continue;
      const raw = window.localStorage.getItem(catalogTargetKey(scan, client));
      if (raw === null) continue;
      const target = decodeTarget(client, raw);
      targets[client] = target && target.platform === detectCurrentPlatform(scan) &&
        (!active || active.channel === target.installMode) ? target : null;
    } catch {
      // Storage can be disabled in the webview. In-memory choices still work.
    }
  }
  return targets;
}

export function saveCatalogTarget(client: ClientKey, target: SelectedTarget | undefined, scan: AllAppsScanReport | null): boolean {
  try {
    if (!scan) return false;
    const key = catalogTargetKey(scan, client);
    if (target) {
      const { id, platform, version, sha256, installMode } = target;
      window.localStorage.setItem(key, JSON.stringify({ id, platform, version, sha256, installMode }));
    } else {
      window.localStorage.removeItem(key);
    }
    return true;
  } catch {
    return false;
  }
}
