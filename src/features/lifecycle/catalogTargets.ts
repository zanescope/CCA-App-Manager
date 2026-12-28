import type { AllAppsScanReport } from "../../shared/ipc";
import { activeInstallation, isPortableTrack, targetSlot } from "./activeInstallation";
import { CLIENT_ORDER, type ClientKey } from "../localization/clientMetadata";
import { SHA256_RE, SUPPORTED_CATALOG_PLATFORMS } from "./catalogSources";
import { clientKeyForAppId, type CatalogInstallMode, type CatalogSelection } from "./clientUpdates";

export type SelectedTarget = CatalogSelection & { installMode: CatalogInstallMode };
// An unreadable saved choice blocks one-click actions until the user replaces
// or clears it. Absence alone means "follow latest".
export type SavedTargets = Partial<Record<ClientKey, SelectedTarget | null>>;

function storageKey(client: ClientKey, slot = "") {
  return slot ? "cca.ui.catalogTarget.v2." + client + "." + slot : "cca.ui.catalogTarget.v1." + client;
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

export function loadCatalogTargets(scan: AllAppsScanReport | null = null): SavedTargets {
  const targets: SavedTargets = {};
  for (const client of CLIENT_ORDER) {
    try {
      const active = activeInstallation(scan, client);
      if (client === "claude" && active && active.channel !== "system") continue;
      const slot = targetSlot(scan, client);
      const scoped = window.localStorage.getItem(storageKey(client, slot));
      if (scoped !== null) {
        if (scoped !== "latest") {
          const target = decodeTarget(client, scoped);
          targets[client] = active && target && active.channel !== target.installMode ? null : target;
        }
        continue;
      }
      // A legacy pin is eligible only for its own delivery method.
      if (slot.includes(".") || (active && isPortableTrack(active.track))) continue;
      const raw = window.localStorage.getItem(storageKey(client));
      if (raw === null) continue;
      const target = decodeTarget(client, raw);
      if (!active || !target || (target.installMode === active.channel && !active.ambiguousInstaller)) targets[client] = target;
    } catch {
      // Storage can be disabled in the webview. In-memory choices still work.
    }
  }
  return targets;
}

export function saveCatalogTarget(client: ClientKey, target?: SelectedTarget, slot = ""): boolean {
  try {
    const key = storageKey(client, slot);
    if (target) {
      const { id, platform, version, sha256, installMode } = target;
      window.localStorage.setItem(key, JSON.stringify({ id, platform, version, sha256, installMode }));
    } else if (slot) {
      window.localStorage.setItem(key, "latest");
    } else {
      window.localStorage.removeItem(key);
    }
    return true;
  } catch {
    return false;
  }
}
